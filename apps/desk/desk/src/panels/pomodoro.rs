//! The pomodoro widget: focus periods and breaks counted down around a
//! ring, with start or pause, reset and skip, the session of the round and
//! the focus sessions done, and its lengths and switches in a settings
//! section. When a period ends it plays the desk's timer sound, unless
//! sounds are off. The rules are [`crate::pomodoro`]'s; this only draws and
//! keeps the clock. Its settings are saved with the layout. Its screen is
//! NSH's ([`crate::screen_host`]), sent what it shows on every beat.

use std::time::{Duration, Instant};

use flinttrade_screens::theme::{UP_TOKEN, link_token};
use flinttrade_screens::tracking::{
    Action, Screen,
    pomodoro::{FieldRow, Pomodoro, SettingsSection},
};
use flinttrade_view::{theme::LinkColour, words::desk};
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState};
use gpui_kit::*;
use serde_json::Value;

use super::WidgetHandles;
use crate::{
    app::Desk,
    pomodoro::{Field, Phase, Settings, Timer, clock},
    screen_host::{self, Mount, ScreenPanel},
    sound::Cue,
};

/// The name the layout knows this panel by.
pub const NAME: &str = "Pomodoro";

/// How often the face is redrawn while the timer runs.
const BEAT: Duration = Duration::from_millis(250);

/// The pomodoro panel.
pub struct PomodoroPanel {
    h: WidgetHandles,
    timer: Timer,
    /// The steady clock the timer follows.
    origin: Instant,
    show_settings: bool,
    beat: Option<Task<()>>,
    mount: Option<Mount>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl PomodoroPanel {
    /// A pomodoro widget restored from `saved`, or a new one.
    pub fn new(h: &WidgetHandles, saved: Option<&Value>, cx: &mut Context<'_, Self>) -> Self {
        let on_look = cx.observe(&h.appearance, |_, _, cx| cx.notify());
        Self {
            h: h.clone(),
            timer: Timer::new(Settings::from_value(saved)),
            origin: Instant::now(),
            show_settings: false,
            beat: None,
            mount: None,
            focus: cx.focus_handle(),
            _subs: vec![on_look],
        }
    }

    fn now(&self) -> u64 {
        u64::try_from(self.origin.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    /// Keeps the beat going while the timer runs, and stops it when not.
    fn keep_beat(&mut self, cx: &mut Context<'_, Self>) {
        if !self.timer.running() {
            self.beat = None;
            return;
        }
        if self.beat.is_some() {
            return;
        }
        self.beat = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(BEAT).await;
                let Ok(()) = this.update(cx, |p, cx| p.tick(cx)) else {
                    break;
                };
            }
        }));
    }

    fn tick(&mut self, cx: &mut Context<'_, Self>) {
        if self.timer.tick(self.now()) {
            // The bell at the end of a period; Desk::play keeps quiet when
            // sounds are off.
            Desk::global(cx).read(cx).play(Cue::Timer);
        }
        self.keep_beat(cx);
        cx.notify();
    }

    fn toggle(&mut self, cx: &mut Context<'_, Self>) {
        let now = self.now();
        if self.timer.running() {
            self.timer.pause(now);
        } else {
            self.timer.start(now);
        }
        self.keep_beat(cx);
        cx.notify();
    }

    fn apply(&mut self, f: impl FnOnce(&mut Timer, u64), cx: &mut Context<'_, Self>) {
        let now = self.now();
        f(&mut self.timer, now);
        self.keep_beat(cx);
        cx.notify();
    }

    fn set(&mut self, settings: Settings, cx: &mut Context<'_, Self>) {
        if settings != self.timer.settings {
            self.timer.set_settings(settings);
            self.h.save.update(cx, |_, cx| cx.notify());
            cx.notify();
        }
    }

    fn step(&mut self, field: Field, by: i64, cx: &mut Context<'_, Self>) {
        let now = i64::from(self.timer.settings.get(field));
        if let Ok(next) = u32::try_from(now + by)
            && let Some(settings) = self.timer.settings.with(field, next)
        {
            self.set(settings, cx);
        }
    }
}

impl EventEmitter<PanelEvent> for PomodoroPanel {}
impl Focusable for PomodoroPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}
impl BasePanel for PomodoroPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        let settings = serde_json::to_value(self.timer.settings).unwrap_or(Value::Null);
        state.info = PanelInfo::panel(super::with_link(settings, LinkColour::Unlinked));
        state
    }
}
impl Panel for PomodoroPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(
            desk::WIDGET_POMODORO,
            LinkColour::Unlinked,
            &self.h.appearance,
            cx,
        )
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::WIDGET_POMODORO.into())
    }
}

/// The theme token of `phase`'s colour: a rise's for focus, the link
/// colours' purple and blue for the breaks.
fn ink(phase: Phase) -> String {
    let link = |c: LinkColour| {
        serde_json::to_value(c)
            .ok()
            .and_then(|v| v.as_str().map(link_token))
            .unwrap_or_else(|| UP_TOKEN.to_owned())
    };
    match phase {
        Phase::Focus => UP_TOKEN.to_owned(),
        Phase::ShortBreak => link(LinkColour::Purple),
        Phase::LongBreak => link(LinkColour::Blue),
    }
}

/// The pomodoro screen for `t` at `now`, with its settings section when
/// `show_settings`.
#[must_use]
pub fn screen(t: &Timer, now: u64, show_settings: bool) -> Pomodoro {
    let s = t.settings;
    let settings = show_settings.then(|| SettingsSection {
        fields: Field::ALL
            .into_iter()
            .map(|field| {
                let (least, most) = field.bounds();
                let value = s.get(field);
                FieldRow {
                    name: field.name().to_owned(),
                    value,
                    least: value <= least,
                    most: value >= most,
                }
            })
            .collect(),
        auto_breaks_label: desk::AUTO_START_BREAKS.to_owned(),
        auto_breaks: s.auto_breaks,
        auto_focus_label: desk::AUTO_START_FOCUS.to_owned(),
        auto_focus: s.auto_focus,
        usual: desk::USUAL_TIMES.to_owned(),
    });
    Pomodoro {
        phases: Phase::ALL.iter().map(|p| p.name().to_owned()).collect(),
        phase: Phase::ALL
            .iter()
            .position(|&p| p == t.phase)
            .unwrap_or_default(),
        settings_label: desk::TIMER_SETTINGS.to_owned(),
        settings,
        ink: ink(t.phase),
        share: t.share_left(now),
        phase_word: t.phase.name().to_owned(),
        clock: clock(t.left_seconds(now)),
        session: format!("{} {} {} {}", desk::SESSION, t.round, desk::OF, s.rounds),
        reset_label: desk::TIMER_RESET.to_owned(),
        running: t.running(),
        start_label: if t.running() {
            desk::TIMER_PAUSE
        } else {
            desk::TIMER_START
        }
        .to_owned(),
        skip_label: desk::TIMER_SKIP.to_owned(),
        done: format!("{}: {}", desk::SESSIONS_DONE, t.completed),
        detail: desk::POMODORO_DETAIL.to_owned(),
    }
}

impl ScreenPanel for PomodoroPanel {
    fn screen(&self, _: &App) -> Screen {
        Screen::Pomodoro(Box::new(screen(
            &self.timer,
            self.now(),
            self.show_settings,
        )))
    }

    fn act(&mut self, action: Action, _: &mut Window, cx: &mut Context<'_, Self>) {
        match action {
            Action::Phase { index } => {
                if let Some(&phase) = Phase::ALL.get(index) {
                    self.apply(|t, _| t.pick(phase), cx);
                }
            }
            Action::Settings => {
                self.show_settings = !self.show_settings;
                cx.notify();
            }
            Action::Step { field, by } => {
                if let Some(&field) = Field::ALL.get(field) {
                    self.step(field, i64::from(by.signum()), cx);
                }
            }
            Action::AutoBreaks { on } => {
                let mut s = self.timer.settings;
                s.auto_breaks = on;
                self.set(s, cx);
            }
            Action::AutoFocus { on } => {
                let mut s = self.timer.settings;
                s.auto_focus = on;
                self.set(s, cx);
            }
            Action::UsualTimes => self.set(Settings::default(), cx),
            Action::Reset => self.apply(|t, _| t.reset(), cx),
            Action::StartPause => self.toggle(cx),
            Action::Skip => self.apply(Timer::skip, cx),
            _ => {}
        }
    }
}

impl Render for PomodoroPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let mut mount = self.mount.take();
        let shown = screen_host::mounted(
            self,
            &mut mount,
            &self.h.appearance,
            desk::WIDGET_POMODORO,
            window,
            cx,
        );
        self.mount = mount;
        shown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn the_screen_follows_the_timer() {
        let mut t = Timer::new(Settings::default());
        let idle = screen(&t, 0, false);
        assert_eq!(idle.clock, "25:00");
        assert_eq!(idle.start_label, desk::TIMER_START);
        assert_eq!(idle.ink, UP_TOKEN);
        assert!(idle.settings.is_none());
        assert_eq!(idle.phases[idle.phase], Phase::Focus.name());
        t.start(0);
        let running = screen(&t, 60_000, true);
        assert_eq!(running.clock, "24:00");
        assert_eq!(running.start_label, desk::TIMER_PAUSE);
        let section = running.settings.expect("the settings section");
        assert_eq!(section.fields.len(), Field::ALL.len());
        assert_eq!(section.fields[0].value, 25);
        t.pick(Phase::ShortBreak);
        assert_eq!(screen(&t, 60_000, false).ink, link_token("purple"));
    }
}
