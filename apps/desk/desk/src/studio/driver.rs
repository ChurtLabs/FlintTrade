//! The watchdog's driver: what the desk does with each of its actions, as
//! plain logic with no process, socket or timer, so the tests run it on a
//! made-up clock.
//!
//! [`Watchdog`] decides when to start, probe, restart or give up. The driver
//! adds three things the desk needs around it:
//!
//! - It counts restarts in the last 30 minutes, for the Engine tab.
//! - It remembers that another program answered on Studio's address before
//!   the desk started anything, so the tab says the port is taken and the
//!   desk starts nothing and stops nothing.
//! - It says once, each time Studio comes up, that the keys are due.

use flinttrade_studio::watchdog::{Action, Event, Policy, Probe, State, Watchdog};
use flinttrade_view::studio::Engine;

/// The window restarts are counted in, as the tab words it.
pub const RESTART_WINDOW_MS: u64 = 30 * 60_000;

/// The watchdog and what the desk keeps beside it.
#[derive(Debug, Clone)]
pub struct Driver {
    watchdog: Watchdog,
    restarts_ms: Vec<u64>,
    foreign: bool,
    running: bool,
    keys_due: bool,
}

impl Driver {
    /// Studio off.
    pub fn new(policy: Policy) -> Self {
        Self {
            watchdog: Watchdog::new(policy),
            restarts_ms: Vec::new(),
            foreign: false,
            running: false,
            keys_due: false,
        }
    }

    /// The user pressed Start.
    pub fn want(&mut self, now_ms: u64) -> Action {
        self.foreign = false;
        self.restarts_ms.clear();
        let action = self.watchdog.on(now_ms, Event::Wanted);
        self.settle();
        action
    }

    /// The user pressed Stop, or the desk is quitting.
    pub fn stop(&mut self, now_ms: u64) -> Action {
        self.foreign = false;
        let action = self.watchdog.on(now_ms, Event::NotWanted);
        self.settle();
        action
    }

    /// Before starting, the desk found another program answering on
    /// Studio's address. Nothing is started, and nothing is stopped.
    pub fn port_taken(&mut self, now_ms: u64) {
        let _ = self.watchdog.on(now_ms, Event::NotWanted);
        self.foreign = true;
        self.settle();
    }

    /// Whether the desk is waiting to start the process: a start that
    /// finishes when this is false is not wanted any more.
    pub fn launching(&self) -> bool {
        self.watchdog.state() == State::Launching
    }

    /// The process started, or could not.
    pub fn started(&mut self, now_ms: u64, ok: bool) -> Action {
        let event = if ok {
            Event::Started
        } else {
            Event::StartFailed
        };
        let action = self.watchdog.on(now_ms, event);
        self.settle();
        action
    }

    /// A probe came back.
    pub fn probed(&mut self, now_ms: u64, probe: Probe) -> Action {
        let action = self.watchdog.on(now_ms, Event::Probed(probe));
        self.settle();
        action
    }

    /// A tick: `exited` when the desk's own process has just exited.
    pub fn tick(&mut self, now_ms: u64, exited: bool) -> Action {
        let action = if exited {
            self.watchdog.on(now_ms, Event::Exited)
        } else {
            let action = self.watchdog.tick(now_ms);
            if action == Action::Start {
                // Only a restart starts from a tick; the user's Start comes
                // through `want`.
                self.restarts_ms.push(now_ms);
            }
            action
        };
        self.settle();
        action
    }

    fn settle(&mut self) {
        let running = matches!(self.watchdog.state(), State::Running { .. });
        if running && !self.running {
            self.keys_due = true;
        }
        if !running {
            self.keys_due = false;
        }
        self.running = running;
    }

    /// Whether Studio answers now.
    pub const fn running(&self) -> bool {
        self.running
    }

    /// True once each time Studio comes up: mint the keys.
    pub fn take_keys_due(&mut self) -> bool {
        std::mem::take(&mut self.keys_due)
    }

    /// Restarts in the last 30 minutes.
    pub fn restarts(&mut self, now_ms: u64) -> u32 {
        self.restarts_ms
            .retain(|&at| now_ms.saturating_sub(at) < RESTART_WINDOW_MS);
        u32::try_from(self.restarts_ms.len()).unwrap_or(u32::MAX)
    }

    /// Where Studio stands, for the tab.
    pub fn engine(&self) -> Engine {
        if self.foreign {
            return Engine::PortTaken;
        }
        match self.watchdog.state() {
            State::Off => Engine::Off,
            State::Launching => Engine::Launching,
            State::Starting { .. } => Engine::Starting,
            State::Running { misses } => Engine::Running { misses },
            State::Restarting { .. } => Engine::Restarting,
            State::GaveUp => Engine::GaveUp,
            State::PortTaken => Engine::PortTaken,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Brings a driver up to Running at `t` and returns the time after.
    fn up(driver: &mut Driver, t: u64) -> u64 {
        assert_eq!(driver.want(t), Action::Start);
        assert!(driver.launching());
        assert_eq!(driver.started(t, true), Action::Wait);
        assert_eq!(driver.engine(), Engine::Starting);
        assert_eq!(driver.tick(t + 1, false), Action::Probe);
        let _ = driver.probed(t + 2, Probe::Alive);
        assert_eq!(driver.engine(), Engine::Running { misses: 0 });
        t + 2
    }

    #[test]
    fn coming_up_makes_the_keys_due_once() {
        let mut driver = Driver::new(Policy::default());
        assert_eq!(driver.engine(), Engine::Off);
        assert!(!driver.take_keys_due());
        let t = up(&mut driver, 1_000);
        assert!(driver.running());
        assert!(driver.take_keys_due());
        assert!(!driver.take_keys_due());
        // Still running at the next probe: not due again.
        let t = t + Policy::default().probe_every_ms + 1;
        assert_eq!(driver.tick(t, false), Action::Probe);
        let _ = driver.probed(t, Probe::Alive);
        assert!(!driver.take_keys_due());
    }

    #[test]
    fn an_exit_restarts_after_the_backoff_and_is_counted() {
        let policy = Policy::default();
        let mut driver = Driver::new(policy.clone());
        let t = up(&mut driver, 0);
        assert!(driver.take_keys_due());
        assert_eq!(driver.tick(t + 10, true), Action::Wait);
        assert_eq!(driver.engine(), Engine::Restarting);
        assert!(!driver.running());
        assert_eq!(driver.restarts(t + 10), 0);
        // Not before the first backoff.
        assert_eq!(driver.tick(t + 11, false), Action::Wait);
        let at = t + 10 + policy.backoff_ms[0];
        assert_eq!(driver.tick(at, false), Action::Start);
        assert_eq!(driver.restarts(at), 1);
        // Up again: the keys are due again.
        assert_eq!(driver.started(at, true), Action::Wait);
        assert_eq!(driver.tick(at + 1, false), Action::Probe);
        let _ = driver.probed(at + 1, Probe::Alive);
        assert!(driver.take_keys_due());
        // The count leaves the window after 30 minutes.
        assert_eq!(driver.restarts(at + RESTART_WINDOW_MS), 0);
    }

    #[test]
    fn a_stuck_studio_is_stopped_then_restarted() {
        let policy = Policy::default();
        let mut driver = Driver::new(policy.clone());
        let mut t = up(&mut driver, 0);
        let mut stopped = false;
        for _ in 0..policy.misses_to_restart {
            t += policy.probe_every_ms + 1;
            assert_eq!(driver.tick(t, false), Action::Probe);
            if driver.probed(t, Probe::NoAnswer) == Action::Stop {
                stopped = true;
            }
        }
        assert!(stopped);
        assert_eq!(driver.engine(), Engine::Restarting);
    }

    #[test]
    fn too_many_restarts_give_up_until_started_again() {
        let policy = Policy::default();
        let mut driver = Driver::new(policy.clone());
        let mut t = 0;
        assert_eq!(driver.want(t), Action::Start);
        let mut starts = 0;
        for _ in 0..50 {
            if driver.launching() {
                let _ = driver.started(t, false);
            }
            t += 61_000;
            if driver.tick(t, false) == Action::Start {
                starts += 1;
            }
            if driver.engine() == Engine::GaveUp {
                break;
            }
        }
        assert_eq!(driver.engine(), Engine::GaveUp);
        assert!(starts >= 1);
        assert_eq!(driver.want(t), Action::Start);
        assert_eq!(driver.restarts(t), 0);
    }

    #[test]
    fn another_program_on_the_port_is_never_touched() {
        let mut driver = Driver::new(Policy::default());
        assert_eq!(driver.want(0), Action::Start);
        driver.port_taken(1);
        assert_eq!(driver.engine(), Engine::PortTaken);
        assert!(!driver.launching());
        // Nothing to stop and nothing to start on later ticks.
        for t in [2, 60_000, 3_600_000] {
            assert_eq!(driver.tick(t, false), Action::Wait);
        }
        // Start tries again.
        assert_eq!(driver.want(3_600_001), Action::Start);
        assert_eq!(driver.engine(), Engine::Launching);
    }

    #[test]
    fn something_else_answering_after_start_stops_the_desks_own_process() {
        let mut driver = Driver::new(Policy::default());
        assert_eq!(driver.want(0), Action::Start);
        let _ = driver.started(0, true);
        assert_eq!(driver.tick(1, false), Action::Probe);
        assert_eq!(driver.probed(1, Probe::NotStudio), Action::Stop);
        assert_eq!(driver.engine(), Engine::PortTaken);
    }

    #[test]
    fn stop_while_launching_leaves_nothing_wanted() {
        let mut driver = Driver::new(Policy::default());
        assert_eq!(driver.want(0), Action::Start);
        let _ = driver.stop(1);
        assert!(!driver.launching());
        assert_eq!(driver.engine(), Engine::Off);
        // A start that finishes now is not taken.
        assert_eq!(driver.started(2, true), Action::Wait);
        assert_eq!(driver.engine(), Engine::Off);
    }

    #[test]
    fn stop_while_running_stops_and_drops_the_keys_due() {
        let mut driver = Driver::new(Policy::default());
        let t = up(&mut driver, 0);
        assert_eq!(driver.stop(t + 1), Action::Stop);
        assert!(!driver.running());
        assert!(!driver.take_keys_due());
        assert_eq!(driver.engine(), Engine::Off);
    }
}
