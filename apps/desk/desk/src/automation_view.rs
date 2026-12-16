//! What the automation widget shows: the strategies running, each with its
//! trigger and alert, and the saved scans' alerts.
//!
//! Demo runs no strategy, so the strategies are made up and say so; pausing
//! and resuming one only changes this list, in memory and in the saved
//! layout. Nothing here places, changes or cancels an order. The scan
//! alerts are real figures: each usable saved scan's matches on the
//! made-up candles now, worked out by [`crate::scan_view`].

use std::collections::BTreeSet;

use flinttrade_view::words::desk;
use serde_json::Value;

use crate::instrument::Instrument;
use crate::watchlist::SavedScan;

/// One strategy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Job {
    /// Its id, which the saved layout names.
    pub id: u32,
    /// Its name.
    pub name: &'static str,
    /// What starts it.
    pub trigger: &'static str,
    /// What it notifies on.
    pub alert: &'static str,
}

/// The made-up strategies Demo shows.
pub const DEMO_JOBS: [Job; 3] = [
    Job {
        id: 1,
        name: desk::JOB_STRADDLE,
        trigger: desk::JOB_STRADDLE_TRIGGER,
        alert: desk::JOB_STRADDLE_ALERT,
    },
    Job {
        id: 2,
        name: desk::JOB_BREAKOUT,
        trigger: desk::JOB_BREAKOUT_TRIGGER,
        alert: desk::JOB_BREAKOUT_ALERT,
    },
    Job {
        id: 3,
        name: desk::JOB_IRON_FLY,
        trigger: desk::JOB_IRON_FLY_TRIGGER,
        alert: desk::JOB_IRON_FLY_ALERT,
    },
];

/// Which strategies are paused.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Paused(BTreeSet<u32>);

impl Paused {
    /// The paused strategies in a saved layout: only ids that name one.
    #[must_use]
    pub fn from_value(saved: Option<&Value>) -> Self {
        Self(
            saved
                .and_then(|v| v.get("paused"))
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_u64)
                .filter_map(|id| u32::try_from(id).ok())
                .filter(|id| DEMO_JOBS.iter().any(|j| j.id == *id))
                .collect(),
        )
    }

    /// The ids, for the saved layout.
    #[must_use]
    pub fn to_value(&self) -> Value {
        serde_json::json!(self.0.iter().collect::<Vec<_>>())
    }

    /// Whether `id` is paused.
    #[must_use]
    pub fn is_paused(&self, id: u32) -> bool {
        self.0.contains(&id)
    }

    /// Pauses `id` if it runs, resumes it if it is paused. Returns whether
    /// it is paused now; an id that names no strategy changes nothing.
    pub fn toggle(&mut self, id: u32) -> bool {
        if !DEMO_JOBS.iter().any(|j| j.id == id) {
            return false;
        }
        if !self.0.remove(&id) {
            self.0.insert(id);
        }
        self.0.contains(&id)
    }

    /// How many strategies are running.
    #[must_use]
    pub fn running(&self) -> usize {
        DEMO_JOBS.iter().filter(|j| !self.is_paused(j.id)).count()
    }
}

/// One saved scan's alert: what matches it now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScanAlert {
    /// The scan's id.
    pub id: u32,
    /// Its name.
    pub name: String,
    /// The symbols that match it now, in the scanner's order.
    pub matches: Vec<Instrument>,
}

/// The alerts of every usable saved scan, in the scans' order, each with
/// its matches from `matches`. Scans that match nothing are left out.
pub fn scan_alerts(
    scans: &[SavedScan],
    mut matches: impl FnMut(&SavedScan) -> Vec<Instrument>,
) -> Vec<ScanAlert> {
    scans
        .iter()
        .filter(|s| s.usable())
        .filter_map(|s| {
            let found = matches(s);
            (!found.is_empty()).then(|| ScanAlert {
                id: s.id,
                name: s.name.clone(),
                matches: found,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::watchlist::ready_made_scans;
    use serde_json::json;

    #[::core::prelude::v1::test]
    fn the_made_up_strategies_say_so() {
        let ids: Vec<u32> = DEMO_JOBS.iter().map(|j| j.id).collect();
        assert_eq!(ids, vec![1, 2, 3]);
        for job in DEMO_JOBS {
            assert!(job.name.ends_with(desk::MADE_UP), "{}", job.name);
            assert!(!job.trigger.is_empty() && !job.alert.is_empty());
        }
    }

    #[::core::prelude::v1::test]
    fn strategies_pause_and_resume_in_memory() {
        let mut paused = Paused::default();
        assert_eq!(paused.running(), 3);
        assert!(paused.toggle(2));
        assert!(paused.is_paused(2));
        assert_eq!(paused.running(), 2);
        assert!(!paused.toggle(2));
        assert_eq!(paused.running(), 3);
        // An unknown id changes nothing.
        assert!(!paused.toggle(9));
        assert_eq!(paused, Paused::default());
        paused.toggle(3);
        paused.toggle(1);
        assert_eq!(paused.to_value(), json!([1, 3]));
        // Through the saved layout and back; unknown ids are dropped.
        let saved = json!({ "paused": paused.to_value(), "link": "none" });
        assert_eq!(Paused::from_value(Some(&saved)), paused);
        let odd = json!({ "paused": [3, 3, 7, "x", -1, 4_294_967_297_u64] });
        assert_eq!(Paused::from_value(Some(&odd)).to_value(), json!([3]));
        assert_eq!(Paused::from_value(None), Paused::default());
    }

    #[::core::prelude::v1::test]
    fn scan_alerts_list_the_usable_scans_that_match() {
        let mut scans = ready_made_scans();
        // A scan the core cannot read is never asked about.
        scans[1].rules.clear();
        let stock = Instrument::Stock { index: 3 };
        let mut asked = Vec::new();
        let alerts = scan_alerts(&scans, |s| {
            asked.push(s.id);
            match s.id {
                1 => vec![Instrument::Future, stock],
                4 => vec![stock],
                _ => Vec::new(),
            }
        });
        assert!(!asked.contains(&2));
        assert_eq!(asked.len(), scans.len() - 1);
        let ids: Vec<u32> = alerts.iter().map(|a| a.id).collect();
        assert_eq!(ids, vec![1, 4]);
        assert_eq!(alerts[0].name, desk::SCAN_RSI_STRONG);
        assert_eq!(alerts[0].matches, vec![Instrument::Future, stock]);
        assert!(scan_alerts(&scans, |_| Vec::new()).is_empty());
    }
}
