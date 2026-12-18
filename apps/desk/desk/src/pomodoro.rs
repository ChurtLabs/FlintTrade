//! The pomodoro timer's rules: work periods and breaks, counted down, as a
//! state machine with no clock of its own.
//!
//! Every step that needs the time takes `now`, the milliseconds on some
//! steady clock (the widget passes the time since it was made), so the
//! timer follows that clock rather than counting its own ticks: a busy or
//! hidden window cannot make it drift. After a focus period comes a short
//! break, and after [`Settings::rounds`] of them a long break; a break
//! starts by itself only when its switch is on, and so does the next focus
//! period. [`Timer::tick`] says when a period ended, for the timer sound.

use flinttrade_view::words::desk;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A period of the timer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    /// Work.
    Focus,
    /// A short break after a focus period.
    ShortBreak,
    /// A long break after a round of focus periods.
    LongBreak,
}

impl Phase {
    /// Every period, in the widget's tab order.
    pub const ALL: [Self; 3] = [Self::Focus, Self::ShortBreak, Self::LongBreak];

    /// The period's name.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Focus => desk::POMODORO_FOCUS,
            Self::ShortBreak => desk::POMODORO_SHORT_BREAK,
            Self::LongBreak => desk::POMODORO_LONG_BREAK,
        }
    }
}

/// One of the timer's number settings, with its bounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    /// The focus period, in minutes.
    Focus,
    /// The short break, in minutes.
    ShortBreak,
    /// The long break, in minutes.
    LongBreak,
    /// Focus periods before a long break.
    Rounds,
}

impl Field {
    /// Every field, in the settings menu's order.
    pub const ALL: [Self; 4] = [Self::Focus, Self::ShortBreak, Self::LongBreak, Self::Rounds];

    /// The least and the most it takes.
    #[must_use]
    pub const fn bounds(self) -> (u32, u32) {
        match self {
            Self::Focus => (1, 180),
            Self::ShortBreak => (1, 60),
            Self::LongBreak => (1, 120),
            Self::Rounds => (1, 12),
        }
    }

    /// Its label.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Focus => desk::FOCUS_MINUTES,
            Self::ShortBreak => desk::SHORT_BREAK_MINUTES,
            Self::LongBreak => desk::LONG_BREAK_MINUTES,
            Self::Rounds => desk::ROUNDS_BEFORE_LONG_BREAK,
        }
    }
}

/// The timer's settings, saved with the layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    /// The focus period, in minutes.
    pub focus: u32,
    /// The short break, in minutes.
    pub short_break: u32,
    /// The long break, in minutes.
    pub long_break: u32,
    /// Focus periods before a long break.
    pub rounds: u32,
    /// Breaks start by themselves.
    pub auto_breaks: bool,
    /// Focus periods start by themselves after a break.
    pub auto_focus: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            focus: 25,
            short_break: 5,
            long_break: 15,
            rounds: 4,
            auto_breaks: false,
            auto_focus: false,
        }
    }
}

impl Settings {
    /// The settings in `saved`, each one that is missing or out of bounds
    /// taken from the defaults.
    #[must_use]
    pub fn from_value(saved: Option<&Value>) -> Self {
        let mut s = Self::default();
        let Some(saved) = saved else {
            return s;
        };
        for field in Field::ALL {
            let key = match field {
                Field::Focus => "focus",
                Field::ShortBreak => "short_break",
                Field::LongBreak => "long_break",
                Field::Rounds => "rounds",
            };
            if let Some(v) = saved.get(key).and_then(Value::as_u64)
                && let Ok(v) = u32::try_from(v)
            {
                s = s.with(field, v).unwrap_or(s);
            }
        }
        if let Some(on) = saved.get("auto_breaks").and_then(Value::as_bool) {
            s.auto_breaks = on;
        }
        if let Some(on) = saved.get("auto_focus").and_then(Value::as_bool) {
            s.auto_focus = on;
        }
        s
    }

    /// The value of `field`.
    #[must_use]
    pub const fn get(&self, field: Field) -> u32 {
        match field {
            Field::Focus => self.focus,
            Field::ShortBreak => self.short_break,
            Field::LongBreak => self.long_break,
            Field::Rounds => self.rounds,
        }
    }

    /// These settings with `field` set to `value`; `None` when `value` is
    /// outside the field's bounds.
    #[must_use]
    pub const fn with(mut self, field: Field, value: u32) -> Option<Self> {
        let (least, most) = field.bounds();
        if value < least || value > most {
            return None;
        }
        match field {
            Field::Focus => self.focus = value,
            Field::ShortBreak => self.short_break = value,
            Field::LongBreak => self.long_break = value,
            Field::Rounds => self.rounds = value,
        }
        Some(self)
    }

    /// How long `phase` lasts, in milliseconds.
    #[must_use]
    pub const fn length_ms(&self, phase: Phase) -> u64 {
        let minutes = match phase {
            Phase::Focus => self.focus,
            Phase::ShortBreak => self.short_break,
            Phase::LongBreak => self.long_break,
        };
        minutes as u64 * 60_000
    }
}

/// The timer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timer {
    /// Its settings.
    pub settings: Settings,
    /// The period shown.
    pub phase: Phase,
    /// Which focus period of the round this is, from 1 to the rounds.
    pub round: u32,
    /// Milliseconds left when paused, or when the period started.
    left_ms: u64,
    /// When the running period ends, on the caller's clock.
    ends_at: Option<u64>,
    /// Focus periods finished, by running out or by skipping.
    pub completed: u32,
}

impl Timer {
    /// A stopped timer at the start of a focus period.
    #[must_use]
    pub const fn new(settings: Settings) -> Self {
        Self {
            settings,
            phase: Phase::Focus,
            round: 1,
            left_ms: settings.length_ms(Phase::Focus),
            ends_at: None,
            completed: 0,
        }
    }

    /// Whether it is counting down.
    #[must_use]
    pub const fn running(&self) -> bool {
        self.ends_at.is_some()
    }

    /// Milliseconds left in the period at `now`.
    #[must_use]
    pub const fn left_ms(&self, now: u64) -> u64 {
        match self.ends_at {
            Some(end) => end.saturating_sub(now),
            None => self.left_ms,
        }
    }

    /// Whole seconds left at `now`, rounded up, as the clock face shows.
    #[must_use]
    pub const fn left_seconds(&self, now: u64) -> u64 {
        self.left_ms(now).div_ceil(1000)
    }

    /// The share of the period still to run at `now`, from 0 to 1.
    #[must_use]
    pub fn share_left(&self, now: u64) -> f32 {
        let total = self.settings.length_ms(self.phase);
        if total == 0 {
            return 0.0;
        }
        #[allow(clippy::cast_precision_loss)]
        let share = self.left_ms(now) as f32 / total as f32;
        share.clamp(0.0, 1.0)
    }

    /// Starts or resumes the countdown.
    pub const fn start(&mut self, now: u64) {
        if self.ends_at.is_some() {
            return;
        }
        if self.left_ms == 0 {
            self.left_ms = self.settings.length_ms(self.phase);
        }
        self.ends_at = Some(now + self.left_ms);
    }

    /// Pauses the countdown, keeping what is left.
    pub const fn pause(&mut self, now: u64) {
        if let Some(end) = self.ends_at {
            self.left_ms = end.saturating_sub(now);
            self.ends_at = None;
        }
    }

    /// Stops the timer and puts the period back to its full length.
    pub const fn reset(&mut self) {
        self.ends_at = None;
        self.left_ms = self.settings.length_ms(self.phase);
    }

    /// Shows `phase`, stopped and full.
    pub const fn pick(&mut self, phase: Phase) {
        if phase as u8 == self.phase as u8 {
            return;
        }
        self.phase = phase;
        self.reset();
    }

    /// Moves on to the next period now; it runs if this one was running and
    /// its switch says it starts by itself.
    pub const fn skip(&mut self, now: u64) {
        let running = self.running();
        self.advance(now, running);
    }

    /// Follows the clock to `now`. Returns `true` when the period ended
    /// then, which plays the timer sound; the next one runs only if its
    /// switch says it starts by itself.
    pub const fn tick(&mut self, now: u64) -> bool {
        match self.ends_at {
            Some(end) if now >= end => {
                self.advance(end, true);
                true
            }
            _ => false,
        }
    }

    /// Changes the settings. A period that has not been started yet takes
    /// its new length; the round stays within the new number of rounds.
    pub const fn set_settings(&mut self, settings: Settings) {
        let untouched =
            self.ends_at.is_none() && self.left_ms == self.settings.length_ms(self.phase);
        self.settings = settings;
        if untouched {
            self.left_ms = settings.length_ms(self.phase);
        }
        if self.round > settings.rounds {
            self.round = settings.rounds;
        }
    }

    const fn advance(&mut self, at: u64, keep_going: bool) {
        let (phase, round) = match self.phase {
            Phase::Focus => {
                self.completed = self.completed.saturating_add(1);
                if self.round >= self.settings.rounds {
                    (Phase::LongBreak, self.round)
                } else {
                    (Phase::ShortBreak, self.round)
                }
            }
            Phase::ShortBreak => {
                let next = self.round + 1;
                let round = if next > self.settings.rounds {
                    self.settings.rounds
                } else {
                    next
                };
                (Phase::Focus, round)
            }
            Phase::LongBreak => (Phase::Focus, 1),
        };
        self.phase = phase;
        self.round = round;
        self.left_ms = self.settings.length_ms(phase);
        let by_itself = match phase {
            Phase::Focus => self.settings.auto_focus,
            Phase::ShortBreak | Phase::LongBreak => self.settings.auto_breaks,
        };
        self.ends_at = if keep_going && by_itself {
            Some(at + self.left_ms)
        } else {
            None
        };
    }
}

/// `seconds` as the clock face shows them: `25:00`, `4:05`... minutes are
/// not padded past two digits (`180:00`).
#[must_use]
pub fn clock(seconds: u64) -> String {
    format!("{:02}:{:02}", seconds / 60, seconds % 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const MIN: u64 = 60_000;

    fn quick() -> Settings {
        Settings {
            focus: 2,
            short_break: 1,
            long_break: 3,
            rounds: 2,
            auto_breaks: false,
            auto_focus: false,
        }
    }

    #[::core::prelude::v1::test]
    fn it_counts_down_pauses_and_resets_on_the_callers_clock() {
        let mut t = Timer::new(Settings::default());
        assert!(!t.running());
        assert_eq!(t.left_seconds(0), 25 * 60);
        assert_eq!(clock(t.left_seconds(0)), "25:00");
        t.start(1_000);
        assert!(t.running());
        // A second and a bit gone: the face still shows the second it is in.
        assert_eq!(t.left_seconds(2_500), 25 * 60 - 1);
        assert_eq!(clock(t.left_seconds(2_500)), "24:59");
        assert!(!t.tick(2_500));
        // Starting again changes nothing.
        t.start(5_000);
        assert_eq!(t.left_ms(5_000), 25 * MIN - 4_000);
        t.pause(61_000);
        assert!(!t.running());
        assert_eq!(t.left_ms(10_000_000), 24 * MIN);
        assert!((t.share_left(0) - 0.96).abs() < 1e-6);
        // Paused, time does not pass; resumed, it runs from where it was.
        t.start(100_000);
        assert_eq!(t.left_ms(100_000 + MIN), 23 * MIN);
        t.reset();
        assert!(!t.running());
        assert_eq!(t.left_ms(0), 25 * MIN);
        assert_eq!(t.phase, Phase::Focus);
        assert_eq!(clock(4 * 60 + 5), "04:05");
        assert_eq!(clock(180 * 60), "180:00");
    }

    #[::core::prelude::v1::test]
    fn periods_follow_one_another_and_count_the_sessions() {
        let mut t = Timer::new(quick());
        t.start(0);
        // Not yet.
        assert!(!t.tick(2 * MIN - 1));
        // Focus ends: the sound, then a short break that waits for a click.
        assert!(t.tick(2 * MIN));
        assert_eq!((t.phase, t.round, t.completed), (Phase::ShortBreak, 1, 1));
        assert!(!t.running());
        assert_eq!(t.left_ms(10 * MIN), MIN);
        assert!(!t.tick(100 * MIN));
        t.start(10 * MIN);
        assert!(t.tick(11 * MIN));
        assert_eq!((t.phase, t.round), (Phase::Focus, 2));
        t.start(20 * MIN);
        assert!(t.tick(25 * MIN));
        // The last focus of the round: a long break.
        assert_eq!((t.phase, t.round, t.completed), (Phase::LongBreak, 2, 2));
        assert_eq!(t.left_ms(0), 3 * MIN);
        t.start(30 * MIN);
        assert!(t.tick(33 * MIN));
        // And round one again.
        assert_eq!((t.phase, t.round, t.completed), (Phase::Focus, 1, 2));
        assert!(!t.running());
    }

    #[::core::prelude::v1::test]
    fn periods_start_by_themselves_only_when_switched_on() {
        let settings = Settings {
            auto_breaks: true,
            ..quick()
        };
        let mut t = Timer::new(settings);
        t.start(0);
        assert!(t.tick(2 * MIN + 500));
        // The break runs from the moment focus ended, not from the tick.
        assert!(t.running());
        assert_eq!(t.phase, Phase::ShortBreak);
        assert_eq!(t.left_ms(2 * MIN + 500), MIN - 500);
        // But focus after it waits.
        assert!(t.tick(3 * MIN));
        assert_eq!(t.phase, Phase::Focus);
        assert!(!t.running());
        let both = Settings {
            auto_focus: true,
            ..settings
        };
        let mut t = Timer::new(both);
        t.start(0);
        assert!(t.tick(2 * MIN));
        assert!(t.tick(3 * MIN));
        assert!(t.running());
        assert_eq!((t.phase, t.round), (Phase::Focus, 2));
        // One tick long after several periods' ends rings once, for the
        // first; the next ends on a later tick.
        assert!(t.tick(100 * MIN));
        assert_eq!(t.phase, Phase::LongBreak);
        assert!(t.tick(100 * MIN));
        assert_eq!(t.phase, Phase::Focus);
    }

    #[::core::prelude::v1::test]
    fn skipping_and_picking_move_between_periods() {
        let mut t = Timer::new(quick());
        // Skipping a stopped focus counts it and stops on the break.
        t.skip(0);
        assert_eq!((t.phase, t.completed), (Phase::ShortBreak, 1));
        assert!(!t.running());
        // Skipping a running break moves on, and runs on only if switched.
        t.start(0);
        t.skip(1_000);
        assert_eq!((t.phase, t.round), (Phase::Focus, 2));
        assert!(!t.running());
        t.pick(Phase::LongBreak);
        assert_eq!(t.phase, Phase::LongBreak);
        assert_eq!(t.left_ms(0), 3 * MIN);
        assert!(!t.running());
        // Picking the period shown keeps it as it is.
        t.start(0);
        t.pick(Phase::LongBreak);
        assert!(t.running());
        let names: Vec<&str> = Phase::ALL.iter().map(|p| p.name()).collect();
        assert_eq!(names, vec!["Focus", "Short break", "Long break"]);
    }

    #[::core::prelude::v1::test]
    fn settings_are_bounded_and_saved() {
        let s = Settings::default();
        assert_eq!(s.with(Field::Focus, 0), None);
        assert_eq!(s.with(Field::Focus, 181), None);
        assert_eq!(s.with(Field::Rounds, 13), None);
        assert_eq!(s.with(Field::Focus, 50).map(|s| s.focus), Some(50));
        assert_eq!(
            s.with(Field::LongBreak, 120)
                .map(|s| s.get(Field::LongBreak)),
            Some(120)
        );
        // A saved file: kept where sensible, the default elsewhere.
        let saved = json!({
            "focus": 45, "short_break": 0, "long_break": "x", "rounds": 6,
            "auto_breaks": true, "auto_focus": "yes", "link": "none"
        });
        let read = Settings::from_value(Some(&saved));
        assert_eq!(read.focus, 45);
        assert_eq!(read.short_break, 5);
        assert_eq!(read.long_break, 15);
        assert_eq!(read.rounds, 6);
        assert!(read.auto_breaks && !read.auto_focus);
        assert_eq!(Settings::from_value(None), Settings::default());
        assert_eq!(
            Settings::from_value(Some(&json!({ "focus": 4_294_967_296_u64 }))).focus,
            25
        );
        // Through JSON and back.
        let text = serde_json::to_value(read).expect("json");
        assert_eq!(Settings::from_value(Some(&text)), read);
        // A period not yet started takes its new length; one under way keeps
        // what is left; the round stays within the new rounds.
        let mut t = Timer::new(Settings::default());
        t.set_settings(s.with(Field::Focus, 50).expect("focus"));
        assert_eq!(t.left_ms(0), 50 * MIN);
        t.start(0);
        t.pause(MIN);
        t.set_settings(s.with(Field::Focus, 10).expect("focus"));
        assert_eq!(t.left_ms(0), 49 * MIN);
        let mut t = Timer::new(quick());
        t.skip(0);
        t.skip(0);
        assert_eq!(t.round, 2);
        t.set_settings(quick().with(Field::Rounds, 1).expect("rounds"));
        assert_eq!(t.round, 1);
    }
}
