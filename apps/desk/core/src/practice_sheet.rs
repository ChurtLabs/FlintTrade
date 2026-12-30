//! What the Positions, Orders and Safety widgets show in Practice: the
//! engine's Practice account as the desk last read it, ready to draw. The
//! rows and words are [`flinttrade_view::practice`]'s; this module only
//! picks the part each widget shows and says why a part is missing (not
//! read yet, not allowed, not open), so every screen that draws it, the
//! GPUI Kit desk's or an NSH screen's, says the same. Read only: nothing
//! here places an order.

use flinttrade_core::ist::IstDateTime;
use flinttrade_view::{
    en_in,
    practice::{self as view, Figure, ModeReading, OrderRow, PositionRow},
    words::practice as w,
};

use crate::cancel_order::Cancel;
use crate::engine::client::{Part, PracticeSnapshot};

/// One part of the Practice account, ready to draw.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sheet<R> {
    /// The heading: Practice positions, Practice orders.
    pub title: &'static str,
    /// When the account was read: `Read at 10:41:00 IST`.
    pub read_at: Option<String>,
    /// The rows, or why there are none to show.
    pub body: Result<Vec<R>, &'static str>,
}

/// What was read, or the words for why there is nothing to show.
fn shown<T>(part: Option<&Part<T>>) -> Result<&T, &'static str> {
    match part {
        None => Err(w::NOT_READ),
        Some(Part::Read(value)) => Ok(value),
        Some(Part::NotAllowed) => Err(w::NOT_ALLOWED),
        Some(Part::NotOpen) => Err(w::NOT_OPEN),
    }
}

/// When the account was read, in words.
fn read_at(book: Option<&PracticeSnapshot>) -> Option<String> {
    book.map(|b| at(b.read_at))
}

fn at(at: IstDateTime) -> String {
    w::read_at(&format!("{} IST", en_in::time(at.time())))
}

/// The Positions widget in Practice: the open Practice positions.
#[must_use]
pub fn positions(book: Option<&PracticeSnapshot>) -> Sheet<PositionRow> {
    let body = match shown(book.map(|b| &b.positions)) {
        Err(why) => Err(why),
        Ok(p) if p.positions.is_empty() => Err(w::NO_POSITIONS),
        Ok(p) => Ok(view::position_rows(p)),
    };
    Sheet {
        title: w::POSITIONS,
        read_at: read_at(book),
        body,
    }
}

/// The Practice account's P&L, in its parts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pnl {
    /// How many positions are open.
    pub open_positions: usize,
    /// Booked and open together.
    pub total: Figure,
    /// On the open positions.
    pub open: Figure,
    /// Booked.
    pub booked: Figure,
}

/// The Practice account's P&L, once its funds and its positions are read.
#[must_use]
pub fn pnl(book: Option<&PracticeSnapshot>) -> Option<Pnl> {
    let funds = shown(book.map(|b| &b.funds)).ok()?;
    let positions = shown(book.map(|b| &b.positions)).ok()?;
    let figures = view::figures(&funds.funds, positions);
    let find = |label| figures.iter().find(|f| f.label == label).cloned();
    Some(Pnl {
        open_positions: positions.positions.len(),
        total: find(w::MTM)?,
        open: find(w::OPEN)?,
        booked: find(w::BOOKED)?,
    })
}

/// `sheet` with only the orders that may still fill.
#[must_use]
pub fn open_only(mut sheet: Sheet<OrderRow>) -> Sheet<OrderRow> {
    if let Ok(rows) = &mut sheet.body {
        rows.retain(|r| r.open);
        if rows.is_empty() {
            sheet.body = Err(w::NO_OPEN_ORDERS);
        }
    }
    sheet
}

/// The Orders widget in Practice: today's Practice orders.
#[must_use]
pub fn orders(book: Option<&PracticeSnapshot>) -> Sheet<OrderRow> {
    let body = match shown(book.map(|b| &b.orders)) {
        Err(why) => Err(why),
        Ok(o) if o.orders.is_empty() => Err(w::NO_ORDERS),
        Ok(o) => Ok(view::order_rows(o)),
    };
    Sheet {
        title: w::ORDERS,
        read_at: read_at(book),
        body,
    }
}

/// The Practice order `id`, as the cancel to ask for, while it may still
/// fill.
#[must_use]
pub fn cancel_of(book: &PracticeSnapshot, id: &str) -> Option<Cancel> {
    view::order_rows(book.orders.read()?)
        .into_iter()
        .find(|row| row.id == id && row.open)
        .map(|row| Cancel {
            order_id: row.id,
            symbol: row.symbol,
            account: None,
        })
}

/// The Safety widget's Practice card: the account's figures, the engine's
/// own kill switch and what the card is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SafetyCard {
    /// The card's figures (as a [`Sheet`] of figures).
    pub figures: Sheet<Figure>,
    /// The engine's own kill switch.
    pub engine_kill_switch: Figure,
    /// What the card is for.
    pub detail: &'static str,
}

/// The Safety widget's Practice card from what was read.
#[must_use]
pub fn safety_card(book: Option<&PracticeSnapshot>, reading: Option<&ModeReading>) -> SafetyCard {
    let funds = shown(book.map(|b| &b.funds));
    let positions = shown(book.map(|b| &b.positions));
    let body = match (funds, positions) {
        (Ok(f), Ok(p)) => Ok(view::figures(&f.funds, p)),
        (Err(why), _) | (_, Err(why)) => Err(why),
    };
    SafetyCard {
        figures: Sheet {
            title: w::ENTERED_PRACTICE,
            read_at: read_at(book),
            body,
        },
        engine_kill_switch: view::engine_kill_switch(reading),
        detail: w::SAFETY_DETAIL,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flinttrade_view::system::Tone;

    #[::core::prelude::v1::test]
    fn nothing_read_says_so_and_makes_up_no_row() {
        let p = positions(None);
        assert_eq!(p.title, w::POSITIONS);
        assert_eq!(p.read_at, None);
        assert_eq!(p.body, Err(w::NOT_READ));
        assert_eq!(orders(None).body, Err(w::NOT_READ));
        let card = safety_card(None, None);
        assert_eq!(card.figures.body, Err(w::NOT_READ));
        assert_eq!(card.engine_kill_switch.tone, Tone::Warn);
        assert_eq!(card.detail, w::SAFETY_DETAIL);
    }

    #[::core::prelude::v1::test]
    fn a_refused_part_says_why() {
        assert_eq!(shown::<()>(Some(&Part::NotAllowed)), Err(w::NOT_ALLOWED));
        assert_eq!(shown::<()>(Some(&Part::NotOpen)), Err(w::NOT_OPEN));
        assert_eq!(shown(Some(&Part::Read(3))), Ok(&3));
    }

    #[::core::prelude::v1::test]
    fn the_read_time_is_in_ist() {
        let t = IstDateTime::new(
            time::macros::date!(2026 - 12 - 21),
            time::macros::time!(10:41),
        );
        assert_eq!(at(t), w::read_at("10:41:00 IST"));
    }
}
