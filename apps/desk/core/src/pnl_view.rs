//! The P&L dashboard's figures: how the Practice account's P&L moved while
//! the desk was open today, and the open positions told apart by what each
//! has made or lost. Drawn from what the desk read; nothing here places an
//! order or fills in a figure that was not read.

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_view::practice as view;

use crate::engine::client::PracticeSnapshot;

/// Seconds one point of the line stands for.
pub const STEP_S: i64 = 15;

/// The account's P&L through one IST day, one point for each quarter of a
/// minute it was read in. A stretch it was not read in stays empty.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DayLine {
    from: Option<IstDateTime>,
    points: Vec<Option<Decimal>>,
}

impl DayLine {
    /// Adds what `book` says, when its funds and positions were both read.
    pub fn add(&mut self, book: &PracticeSnapshot) {
        if let (Some(funds), Some(positions)) = (book.funds.read(), book.positions.read()) {
            self.push(book.read_at, view::mtm(&funds.funds, positions));
        }
    }

    /// Adds `total` as read at `at`. The first of a new day starts the line
    /// again, and so does a clock that went back.
    pub fn push(&mut self, at: IstDateTime, total: Decimal) {
        let from = match self.from {
            Some(from) if from.date() == at.date() && from <= at => from,
            _ => {
                self.points.clear();
                self.from = Some(at);
                at
            }
        };
        let slot = (at.unix_millis() - from.unix_millis()) / (STEP_S * 1000);
        let slot = usize::try_from(slot).unwrap_or(0);
        if self.points.len() <= slot {
            self.points.resize(slot + 1, None);
        }
        self.points[slot] = Some(total);
    }

    /// The points, first to last: empty until there are two to join.
    #[must_use]
    pub fn points(&self) -> &[Option<Decimal>] {
        if self.points.iter().flatten().nth(1).is_some() {
            &self.points
        } else {
            &[]
        }
    }

    /// When the line starts and ends.
    #[must_use]
    pub fn ends(&self) -> Option<(IstDateTime, IstDateTime)> {
        let from = self.from?;
        let steps = i64::try_from(self.points.len().saturating_sub(1)).ok()?;
        let to = IstDateTime::from_unix_millis(from.unix_millis() + steps * STEP_S * 1000)?;
        Some((from, to))
    }

    /// The highest and the lowest it has been.
    #[must_use]
    pub fn extremes(&self) -> Option<(Decimal, Decimal)> {
        let read = || self.points.iter().flatten().copied();
        read().max().zip(read().min())
    }
}

/// One contract's part of the P&L.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Share {
    /// Its symbol, and its product when it is held in several.
    pub name: String,
    /// Booked and open together.
    pub amount: Decimal,
}

/// The account's figures, in rupees.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Figures {
    /// Booked and open together, since the account was last reset.
    pub total: Decimal,
    /// On the open positions.
    pub open: Decimal,
    /// Booked.
    pub booked: Decimal,
    /// Estimated charges on the fills, not taken off the others.
    pub charges: Decimal,
    /// What each position made or lost, the largest gain first.
    pub shares: Vec<Share>,
}

impl Figures {
    /// The figures in `book`, once its funds and positions are read.
    #[must_use]
    pub fn of(book: &PracticeSnapshot) -> Option<Self> {
        let funds = &book.funds.read()?.funds;
        let positions = book.positions.read()?;
        let held = &positions.positions;
        let mut shares: Vec<Share> = held
            .iter()
            .map(|p| Share {
                name: if held
                    .iter()
                    .filter(|o| o.symbol == p.symbol && o.exchange == p.exchange)
                    .count()
                    > 1
                {
                    format!("{} {}", p.symbol, p.product)
                } else {
                    p.symbol.clone()
                },
                amount: (p.realised_pnl + p.unrealised_pnl).round_dp(2),
            })
            .collect();
        shares.sort_by_key(|share| std::cmp::Reverse(share.amount));
        let open: Decimal = held.iter().map(|p| p.unrealised_pnl).sum();
        Some(Self {
            total: view::mtm(funds, positions),
            open: open.round_dp(2),
            booked: funds.realized_pnl.round_dp(2),
            charges: funds.estimated_charges.round_dp(2),
            shares,
        })
    }

    /// The P&L with the estimated charges taken off.
    #[must_use]
    pub fn after_charges(&self) -> Decimal {
        self.total - self.charges
    }

    /// How many positions are up, and how many down.
    #[must_use]
    pub fn up_and_down(&self) -> (usize, usize) {
        let count = |up: bool| {
            let side = |s: &&Share| !s.amount.is_zero() && s.amount.is_sign_positive() == up;
            self.shares.iter().filter(side).count()
        };
        (count(true), count(false))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use time::macros::{date, time};

    use crate::engine::client::Part;

    fn d(text: &str) -> Decimal {
        text.parse().expect("a decimal")
    }

    fn at(clock: time::Time) -> IstDateTime {
        IstDateTime::new(date!(2026 - 12 - 30), clock)
    }

    fn book(positions: &serde_json::Value) -> PracticeSnapshot {
        PracticeSnapshot {
            funds: Part::Read(
                serde_json::from_value(json!({"funds": {
                    "starting_capital": 1_000_000.0, "used_margin": 0.0,
                    "realized_pnl": 6240.0, "available_balance": 0.0,
                    "current_balance": 0.0, "ledger_balance": 0.0,
                    "futures_mtm_in_ledger": false, "estimated_charges": 312.4,
                    "total_equity": 0.0
                }}))
                .expect("funds"),
            ),
            positions: Part::Read(
                serde_json::from_value(json!({ "positions": positions })).expect("positions"),
            ),
            orders: Part::NotOpen,
            groups: Part::NotOpen,
            exits: Part::NotOpen,
            read_at: at(time!(10:00)),
        }
    }

    fn held(symbol: &str, product: &str, booked: f64, open: f64) -> serde_json::Value {
        json!({"symbol": symbol, "exchange": "NFO", "product": product, "net_qty": 65,
            "avg_price": 100.0, "realised_pnl": booked, "unrealised_pnl": open,
            "updated_at": "2026-12-30T05:12:00Z"})
    }

    #[::core::prelude::v1::test]
    fn the_line_keeps_a_point_a_quarter_minute_and_leaves_gaps_empty() {
        let mut line = DayLine::default();
        line.push(at(time!(10:00)), d("10"));
        assert!(line.points().is_empty(), "one point draws no line");
        line.push(at(time!(10:00:05)), d("20"));
        assert!(line.points().is_empty(), "still the first quarter minute");
        line.push(at(time!(10:01)), d("-5"));
        assert_eq!(
            line.points(),
            [Some(d("20")), None, None, None, Some(d("-5"))]
        );
        assert_eq!(line.ends(), Some((at(time!(10:00)), at(time!(10:01)))));
        assert_eq!(line.extremes(), Some((d("20"), d("-5"))));
    }

    #[::core::prelude::v1::test]
    fn a_new_day_starts_the_line_again() {
        let mut line = DayLine::default();
        line.push(at(time!(23:59:30)), d("1"));
        line.push(at(time!(23:59:59)), d("2"));
        assert_eq!(line.points().len(), 2);
        let next = IstDateTime::new(date!(2026 - 12 - 31), time!(0:00:04));
        line.push(next, d("3"));
        assert!(line.points().is_empty());
        assert_eq!(line.extremes(), Some((d("3"), d("3"))));
    }

    #[::core::prelude::v1::test]
    fn an_account_not_read_adds_nothing() {
        let mut line = DayLine::default();
        let mut unread = book(&json!([]));
        unread.positions = Part::NotAllowed;
        line.add(&unread);
        assert_eq!(line, DayLine::default());
        assert_eq!(Figures::of(&unread), None);
    }

    #[::core::prelude::v1::test]
    fn the_positions_rank_by_what_they_made() {
        let figures = Figures::of(&book(&json!([
            held("A", "NRML", 100.0, -400.0),
            held("B", "NRML", 0.0, 0.0),
            held("C", "MIS", 0.0, 50.0),
            held("C", "NRML", 0.0, 900.0),
        ])))
        .expect("read");
        assert_eq!(figures.total, d("6790"));
        assert_eq!(figures.open, d("550"));
        assert_eq!(figures.booked, d("6240"));
        assert_eq!(figures.after_charges(), d("6477.6"));
        assert_eq!(figures.up_and_down(), (2, 1));
        let shares: Vec<(&str, Decimal)> = figures
            .shares
            .iter()
            .map(|s| (s.name.as_str(), s.amount))
            .collect();
        assert_eq!(
            shares,
            [
                ("C NRML", d("900")),
                ("C MIS", d("50")),
                ("B", d("0")),
                ("A", d("-300"))
            ]
        );
    }
}
