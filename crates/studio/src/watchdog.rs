//! Keeping Studio running: a pure state machine.
//!
//! The [`Watchdog`] decides; the desk acts. The desk tells it what happened
//! ([`Event`]) with the time on a steady clock in milliseconds, and asks it
//! on each tick what to do next ([`Action`]): start Studio, probe its
//! liveness route, stop it, or nothing. Nothing here starts a process or
//! reads a clock, so every path is tested with made-up times.
//!
//! The rules:
//!
//! - After a start, Studio has [`Policy::start_grace_ms`] to answer its
//!   liveness probe. While running it is probed every
//!   [`Policy::probe_every_ms`]; [`Policy::misses_to_restart`] failed probes
//!   in a row, or the process exiting, mean a restart.
//! - Restarts wait longer each time ([`Policy::backoff_ms`]), and after
//!   [`Policy::max_restarts`] restarts within [`Policy::restart_window_ms`]
//!   the watchdog gives up and says so, instead of restarting for ever.
//! - If the port answers but not as Studio, another program has it. The
//!   desk stops only the process it started itself (which could not take
//!   the port), and the watchdog stops restarting and says so; the other
//!   program is never touched.

/// How the watchdog behaves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Policy {
    /// How long a new Studio has to answer its first probe.
    pub start_grace_ms: u64,
    /// How often a running Studio is probed.
    pub probe_every_ms: u64,
    /// Failed probes in a row that mean Studio is stuck.
    pub misses_to_restart: u32,
    /// The waits before each restart; the last repeats.
    pub backoff_ms: Vec<u64>,
    /// Restarts allowed within [`Policy::restart_window_ms`].
    pub max_restarts: u32,
    /// The window restarts are counted in.
    pub restart_window_ms: u64,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            // A cold start loads Python and the backend; two minutes is
            // generous on a slow disk.
            start_grace_ms: 120_000,
            probe_every_ms: 10_000,
            misses_to_restart: 3,
            backoff_ms: vec![2_000, 5_000, 15_000, 60_000],
            max_restarts: 5,
            restart_window_ms: 30 * 60_000,
        }
    }
}

/// What a liveness probe saw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Probe {
    /// Studio answered alive.
    Alive,
    /// Something answered, but not as Studio.
    NotStudio,
    /// No answer: refused, timed out or failed.
    NoAnswer,
}

/// What happened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// The user, or the desk at start-up, wants Studio running.
    Wanted,
    /// The user wants Studio stopped.
    NotWanted,
    /// The desk started the process after [`Action::Start`].
    Started,
    /// The process could not be started.
    StartFailed,
    /// A probe's result.
    Probed(Probe),
    /// The process exited.
    Exited,
}

/// What the desk should do now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Nothing until the next tick.
    Wait,
    /// Start Studio's process.
    Start,
    /// Probe Studio's liveness route.
    Probe,
    /// Stop the Studio process the desk started; never any other.
    Stop,
}

/// Where Studio stands, for the desk to show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Not running and not wanted.
    Off,
    /// Waiting for the process to start.
    Launching,
    /// Started, waiting for its first answer.
    Starting {
        /// When it started.
        since_ms: u64,
    },
    /// Answering.
    Running {
        /// Failed probes in a row.
        misses: u32,
    },
    /// Waiting before a restart.
    Restarting {
        /// When to start again.
        at_ms: u64,
    },
    /// Too many restarts; the user has to start it again.
    GaveUp,
    /// Another program has Studio's port.
    PortTaken,
}

/// The watchdog for one Studio.
#[derive(Debug, Clone)]
pub struct Watchdog {
    policy: Policy,
    state: State,
    next_probe_ms: u64,
    probe_out: bool,
    restarts_ms: Vec<u64>,
}

impl Watchdog {
    /// A watchdog with Studio off.
    #[must_use]
    pub const fn new(policy: Policy) -> Self {
        Self {
            policy,
            state: State::Off,
            next_probe_ms: 0,
            probe_out: false,
            restarts_ms: Vec::new(),
        }
    }

    /// Where Studio stands.
    #[must_use]
    pub const fn state(&self) -> State {
        self.state
    }

    /// Takes what happened at `now_ms` and returns what to do.
    pub fn on(&mut self, now_ms: u64, event: Event) -> Action {
        match (self.state, event) {
            (_, Event::NotWanted) => {
                let running = matches!(self.state, State::Starting { .. } | State::Running { .. });
                self.state = State::Off;
                self.probe_out = false;
                if running { Action::Stop } else { Action::Wait }
            }
            (State::Off | State::GaveUp | State::PortTaken, Event::Wanted) => {
                self.restarts_ms.clear();
                self.state = State::Launching;
                Action::Start
            }
            (State::Launching, Event::Started) => {
                self.state = State::Starting { since_ms: now_ms };
                self.next_probe_ms = now_ms;
                self.probe_out = false;
                Action::Wait
            }
            (State::Launching, Event::StartFailed) => self.restart(now_ms),
            (State::Starting { .. } | State::Running { .. }, Event::Exited) => self.restart(now_ms),
            (State::Starting { .. } | State::Running { .. }, Event::Probed(probe)) => {
                self.probe_out = false;
                self.probed(now_ms, probe)
            }
            _ => Action::Wait,
        }
    }

    /// Returns what to do at `now_ms` when nothing new has happened.
    pub fn tick(&mut self, now_ms: u64) -> Action {
        match self.state {
            State::Starting { since_ms } => {
                if now_ms.saturating_sub(since_ms) > self.policy.start_grace_ms {
                    self.probe_out = false;
                    return self.restart_running(now_ms);
                }
                self.maybe_probe(now_ms)
            }
            State::Running { .. } => self.maybe_probe(now_ms),
            State::Restarting { at_ms } if now_ms >= at_ms => {
                self.state = State::Launching;
                Action::Start
            }
            _ => Action::Wait,
        }
    }

    fn maybe_probe(&mut self, now_ms: u64) -> Action {
        if self.probe_out || now_ms < self.next_probe_ms {
            return Action::Wait;
        }
        self.probe_out = true;
        self.next_probe_ms = now_ms + self.policy.probe_every_ms;
        Action::Probe
    }

    fn probed(&mut self, now_ms: u64, probe: Probe) -> Action {
        match (self.state, probe) {
            (_, Probe::Alive) => {
                self.state = State::Running { misses: 0 };
                Action::Wait
            }
            (_, Probe::NotStudio) => {
                // Stop our own process, which could not take the port, and
                // stop restarting. `Stop` means the desk's own child only.
                self.state = State::PortTaken;
                Action::Stop
            }
            (State::Running { misses }, Probe::NoAnswer) => {
                let misses = misses + 1;
                if misses >= self.policy.misses_to_restart {
                    self.restart_running(now_ms)
                } else {
                    self.state = State::Running { misses };
                    Action::Wait
                }
            }
            // Still starting: the grace period decides.
            _ => Action::Wait,
        }
    }

    /// A stuck Studio: stop it, then wait to start it again.
    fn restart_running(&mut self, now_ms: u64) -> Action {
        match self.restart(now_ms) {
            Action::Wait => Action::Stop,
            other => other,
        }
    }

    fn restart(&mut self, now_ms: u64) -> Action {
        let window = self.policy.restart_window_ms;
        self.restarts_ms
            .retain(|&at| now_ms.saturating_sub(at) < window);
        let count = u32::try_from(self.restarts_ms.len()).unwrap_or(u32::MAX);
        if count >= self.policy.max_restarts {
            self.state = State::GaveUp;
            return Action::Wait;
        }
        self.restarts_ms.push(now_ms);
        let step = usize::try_from(count).unwrap_or(usize::MAX);
        let wait = self
            .policy
            .backoff_ms
            .get(step)
            .or_else(|| self.policy.backoff_ms.last())
            .copied()
            .unwrap_or(0);
        self.state = State::Restarting {
            at_ms: now_ms + wait,
        };
        self.probe_out = false;
        Action::Wait
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn running() -> Watchdog {
        let mut dog = Watchdog::new(Policy::default());
        assert_eq!(dog.on(0, Event::Wanted), Action::Start);
        assert_eq!(dog.on(10, Event::Started), Action::Wait);
        assert_eq!(dog.tick(10), Action::Probe);
        assert_eq!(dog.tick(20), Action::Wait, "one probe at a time");
        assert_eq!(dog.on(30, Event::Probed(Probe::Alive)), Action::Wait);
        assert_eq!(dog.state(), State::Running { misses: 0 });
        dog
    }

    #[test]
    fn a_running_studio_is_probed_on_schedule() {
        let mut dog = running();
        assert_eq!(dog.tick(5_000), Action::Wait);
        assert_eq!(dog.tick(10_010), Action::Probe);
    }

    #[test]
    fn three_misses_restart_with_backoff() {
        let mut dog = running();
        let mut now = 10_010;
        for miss in 1..=3 {
            assert_eq!(dog.tick(now), Action::Probe);
            let action = dog.on(now + 1, Event::Probed(Probe::NoAnswer));
            if miss < 3 {
                assert_eq!(action, Action::Wait);
                assert_eq!(dog.state(), State::Running { misses: miss });
            } else {
                assert_eq!(action, Action::Stop);
            }
            now += 10_000;
        }
        let State::Restarting { at_ms } = dog.state() else {
            panic!("not restarting: {:?}", dog.state());
        };
        assert_eq!(at_ms, now - 10_000 + 1 + 2_000);
        assert_eq!(dog.tick(at_ms - 1), Action::Wait);
        assert_eq!(dog.tick(at_ms), Action::Start);
    }

    #[test]
    fn a_slow_start_is_restarted_after_its_grace() {
        let mut dog = Watchdog::new(Policy::default());
        dog.on(0, Event::Wanted);
        dog.on(0, Event::Started);
        assert_eq!(dog.tick(0), Action::Probe);
        assert_eq!(dog.on(1, Event::Probed(Probe::NoAnswer)), Action::Wait);
        assert!(matches!(dog.state(), State::Starting { .. }));
        assert_eq!(dog.tick(120_001), Action::Stop);
        assert!(matches!(dog.state(), State::Restarting { .. }));
    }

    #[test]
    fn the_watchdog_gives_up_after_too_many_restarts() {
        let mut dog = Watchdog::new(Policy::default());
        dog.on(0, Event::Wanted);
        let mut now = 0;
        for _ in 0..5 {
            dog.on(now, Event::Started);
            dog.on(now + 1, Event::Exited);
            let State::Restarting { at_ms } = dog.state() else {
                panic!("not restarting: {:?}", dog.state());
            };
            now = at_ms;
            assert_eq!(dog.tick(now), Action::Start);
        }
        dog.on(now, Event::Started);
        assert_eq!(dog.on(now + 1, Event::Exited), Action::Wait);
        assert_eq!(dog.state(), State::GaveUp);
        assert_eq!(dog.tick(now + 1_000_000), Action::Wait);
        assert_eq!(
            dog.on(now + 2, Event::Wanted),
            Action::Start,
            "the user can start it again"
        );
    }

    #[test]
    fn restarts_outside_the_window_are_forgotten() {
        let mut dog = Watchdog::new(Policy::default());
        dog.on(0, Event::Wanted);
        let mut now = 0;
        for _ in 0..20 {
            dog.on(now, Event::Started);
            dog.on(now + 1, Event::Exited);
            let State::Restarting { at_ms } = dog.state() else {
                panic!("gave up: {:?}", dog.state());
            };
            // An hour apart: never five in thirty minutes.
            now = at_ms.max(now + 3_600_000);
            assert_eq!(dog.tick(now), Action::Start);
        }
    }

    #[test]
    fn another_program_on_the_port_stops_the_restarts() {
        let mut dog = Watchdog::new(Policy::default());
        dog.on(0, Event::Wanted);
        dog.on(0, Event::Started);
        dog.tick(0);
        assert_eq!(dog.on(1, Event::Probed(Probe::NotStudio)), Action::Stop);
        assert_eq!(dog.state(), State::PortTaken);
        assert_eq!(dog.tick(1_000_000), Action::Wait);
        assert_eq!(dog.on(2, Event::NotWanted), Action::Wait);
    }

    #[test]
    fn stopping_stops_a_running_studio_only() {
        let mut dog = running();
        assert_eq!(dog.on(40, Event::NotWanted), Action::Stop);
        assert_eq!(dog.state(), State::Off);
        assert_eq!(dog.tick(1_000_000), Action::Wait);
        assert_eq!(dog.on(41, Event::NotWanted), Action::Wait);
    }

    #[test]
    fn a_failed_start_waits_and_tries_again() {
        let mut dog = Watchdog::new(Policy::default());
        dog.on(0, Event::Wanted);
        assert_eq!(dog.on(1, Event::StartFailed), Action::Wait);
        assert_eq!(dog.state(), State::Restarting { at_ms: 2_001 });
        assert_eq!(dog.tick(2_001), Action::Start);
    }
}
