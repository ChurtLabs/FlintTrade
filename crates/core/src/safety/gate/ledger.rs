//! The one-shot ledger: a gate id is consumed once.
//!
//! The engine's `SafetyGate` remembers each consumed gate id until a marker
//! time (60 seconds by default, longer than a context lives) and then lets
//! it go; once more than 256 markers are held, the expired ones are dropped
//! before the next look-up. A context older than its marker has expired
//! anyway, so dropping it opens no replay.

use std::collections::BTreeMap;

use time::{Duration, OffsetDateTime};

use crate::ist::IstDateTime;

/// How long a consumed gate id is remembered unless the caller says
/// otherwise: the engine's 60 seconds.
pub const DEFAULT_MARKER_TTL: Duration = Duration::seconds(60);

/// Markers held before expired ones are dropped.
const PRUNE_ABOVE: usize = 256;

/// The consumed gate ids, each with the instant its marker lapses.
///
/// The caller keeps one ledger for every broker write in the process and
/// passes the wall clock in.
#[derive(Debug, Default)]
pub struct GateLedger {
    consumed: BTreeMap<String, OffsetDateTime>,
}

impl GateLedger {
    /// An empty ledger.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            consumed: BTreeMap::new(),
        }
    }

    /// Consumes `gate_id`: `true` the first time, `false` while its marker
    /// is held (a replay). The marker lapses `ttl` after `now`.
    pub fn consume(&mut self, gate_id: &str, now: IstDateTime, ttl: Duration) -> bool {
        let now = now.as_offset();
        if self.consumed.len() > PRUNE_ABOVE {
            self.consumed.retain(|_, lapses| *lapses > now);
        }
        if self
            .consumed
            .get(gate_id)
            .is_some_and(|lapses| *lapses > now)
        {
            return false;
        }
        self.consumed
            .insert(gate_id.to_owned(), now.saturating_add(ttl));
        true
    }

    /// How many markers are held.
    #[must_use]
    pub fn len(&self) -> usize {
        self.consumed.len()
    }

    /// Whether no marker is held.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.consumed.is_empty()
    }
}
