//! The open positions the desk last read, whatever the mode: whether one of
//! them is in a market that is open, so the computer must not sleep, and what
//! the quit question says of the Practice ones.

use flinttrade_core::ist::IstDateTime;
use flinttrade_core::session::{Calendar, Instrument, Venue, is_market_open};
use flinttrade_view::words::practice as w;

use crate::engine::client::{Held, LiveBook, Part, PracticeSnapshot};

/// Where the open positions are.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OpenNow {
    practice: Vec<Option<Venue>>,
    live: Vec<Option<Venue>>,
}

impl OpenNow {
    /// Takes what was read last. A book that could not be read, as while the
    /// desk is locked, leaves what it held before: the positions are still
    /// there, and the engine still watches them.
    pub fn read(&mut self, practice: Option<&PracticeSnapshot>, live: Option<&LiveBook>) {
        if let Some(Part::Read(held)) = practice.map(|book| &book.positions) {
            let open = held.positions.iter().filter(|p| p.net_qty != 0);
            self.practice = open.map(|p| venue(&p.exchange)).collect();
        }
        if let Some(Held::Read(held)) = live.map(|book| &book.positions) {
            let open = held.rows.iter().filter(|p| !p.quantity.is_zero());
            self.live = open.map(|p| venue(&p.exchange)).collect();
        }
    }

    /// Whether a position's market is open at `now`. One whose exchange the
    /// desk does not know counts as open only while shares trade.
    #[must_use]
    pub fn needs_watching(&self, now: IstDateTime) -> bool {
        let calendar = Calendar::default();
        self.practice.iter().chain(&self.live).any(|venue| {
            is_market_open(
                &calendar,
                venue.unwrap_or(Venue::Nfo),
                now,
                &Instrument::SEGMENT,
            )
        })
    }

    /// The quit question's line on the Practice positions, when there are
    /// any. What it says of Live ones comes from the stops kept at the
    /// broker.
    #[must_use]
    pub fn before_quitting(&self) -> Option<String> {
        match self.practice.len() {
            0 => None,
            count => Some(w::quit_with_open(count)),
        }
    }
}

fn venue(exchange: &str) -> Option<Venue> {
    match exchange {
        "CRYPTO" => Some(Venue::Delta),
        known => Venue::parse(known),
    }
}

#[cfg(test)]
mod tests {
    use time::macros::{date, time};

    use super::*;

    fn held(venues: &[Option<Venue>]) -> OpenNow {
        OpenNow {
            practice: venues.to_vec(),
            live: Vec::new(),
        }
    }

    #[test]
    fn the_computer_stays_awake_only_while_a_position_can_move() {
        // A Wednesday.
        let noon = IstDateTime::new(date!(2026 - 12 - 30), time!(12:00));
        let evening = IstDateTime::new(date!(2026 - 12 - 30), time!(20:00));
        let sunday = IstDateTime::new(date!(2027 - 01 - 03), time!(12:00));
        assert!(!held(&[]).needs_watching(noon));
        for (exchange, at_noon, at_night, on_sunday) in [
            ("NFO", true, false, false),
            ("NSE", true, false, false),
            ("MCX", true, true, false),
            ("CRYPTO", true, true, true),
            ("SOMEWHERE", true, false, false),
        ] {
            let open = held(&[venue(exchange)]);
            assert_eq!(open.needs_watching(noon), at_noon, "{exchange}");
            assert_eq!(open.needs_watching(evening), at_night, "{exchange}");
            assert_eq!(open.needs_watching(sunday), on_sunday, "{exchange}");
        }
    }

    #[test]
    fn a_book_not_read_leaves_what_was_open() {
        let mut open = held(&[Some(Venue::Nfo), Some(Venue::Nse)]);
        open.read(None, None);
        assert_eq!(open, held(&[Some(Venue::Nfo), Some(Venue::Nse)]));
        assert_eq!(
            open.before_quitting().as_deref(),
            Some(
                "2 Practice positions are open. While FlintTrade is closed, nothing watches \
                 their stops and targets."
            )
        );
        assert_eq!(OpenNow::default().before_quitting(), None);
    }
}
