//! What the automation widget shows of its own: the saved scans' alerts,
//! each usable saved scan's matches on the market's candles now, worked out
//! by [`crate::scan_view`]. Nothing here places, changes or cancels an
//! order.

use crate::instrument::Instrument;
use crate::watchlist::SavedScan;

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
    use flinttrade_view::words::desk;

    #[::core::prelude::v1::test]
    fn scan_alerts_list_the_usable_scans_that_match() {
        let mut scans = ready_made_scans();
        // A scan the core cannot read is never asked about.
        scans[1].rules.clear();
        let stock = Instrument::test_share(3);
        let mut asked = Vec::new();
        let alerts = scan_alerts(&scans, |s| {
            asked.push(s.id);
            match s.id {
                1 => vec![Instrument::NIFTY_FUT, stock],
                4 => vec![stock],
                _ => Vec::new(),
            }
        });
        assert!(!asked.contains(&2));
        assert_eq!(asked.len(), scans.len() - 1);
        let ids: Vec<u32> = alerts.iter().map(|a| a.id).collect();
        assert_eq!(ids, vec![1, 4]);
        assert_eq!(alerts[0].name, desk::SCAN_RSI_STRONG);
        assert_eq!(alerts[0].matches, vec![Instrument::NIFTY_FUT, stock]);
        assert!(scan_alerts(&scans, |_| Vec::new()).is_empty());
    }
}
