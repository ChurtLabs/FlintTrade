//! Rebalancing: a list of shares and the part of the money each should
//! have, against what is held, and the orders that bring the two together.
//!
//! The list is read as typed or pasted ([`read_list`]): a share's code and
//! its percent on each line, or codes alone for equal parts. [`plan`] works
//! in whole shares, rounds down and holds back a share whose
//! last order may not show in what is held yet, so that pressing twice never
//! trades it twice.

use std::collections::BTreeMap;

use flinttrade_core::Decimal;
use flinttrade_core::codes::Side;
use flinttrade_view::engine::{
    AccountHolding, AccountList, AccountOrder, AccountPosition, PracticeOrder, PracticePosition,
};
use flinttrade_view::words::rebalance as w;

use crate::{
    order_gate::{MOST_SHARES, Outcome},
    practice_order::DELIVERY,
    share::{Listed, Share, typed},
};

/// The most shares a list names.
pub const MOST: usize = 50;

/// One share of the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Target {
    /// The share.
    pub share: Share,
    /// Its part, in percent.
    pub percent: Decimal,
}

/// Why a list can't be read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Wrong {
    /// This line, counted from 1, is not a code and a percent.
    Line(usize),
    /// This share is on it twice.
    Twice(String),
    /// Some lines have a percent and some have none.
    Mixed,
    /// The percents come to this, which is over 100.
    Over(Decimal),
    /// It names more than [`MOST`] shares.
    TooMany,
}

impl Wrong {
    /// It in words.
    #[must_use]
    pub fn words(&self) -> String {
        match self {
            Self::Line(at) => w::wrong_line(*at),
            Self::Twice(code) => w::twice(code),
            Self::Mixed => w::MIXED.to_owned(),
            Self::Over(sum) => w::over(&sum.normalize().to_string()),
            Self::TooMany => w::too_many(MOST),
        }
    }
}

/// The list `text` holds, one share a line; empty lines are passed over.
///
/// # Errors
///
/// The first thing wrong with it.
pub fn read_list(text: &str) -> Result<Vec<Target>, Wrong> {
    let mut all: Vec<(Share, Option<Decimal>)> = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let parts: Vec<&str> = line
            .split([' ', '\t', ',', ';'])
            .map(str::trim)
            .filter(|part| !part.is_empty() && *part != "%")
            .collect();
        let wrong = || Wrong::Line(n + 1);
        let (code, percent) = match parts.as_slice() {
            [] => continue,
            [code] => (code, None),
            [code, percent] => {
                let percent: Decimal =
                    percent.trim_end_matches('%').parse().map_err(|_| wrong())?;
                if percent <= Decimal::ZERO {
                    return Err(wrong());
                }
                (code, Some(percent))
            }
            _ => return Err(wrong()),
        };
        // A number alone is a percent that lost its share.
        if percent.is_none() && code.trim_end_matches('%').parse::<Decimal>().is_ok() {
            return Err(wrong());
        }
        let share = typed(code).ok_or_else(wrong)?;
        if all.iter().any(|(one, _)| *one == share) {
            return Err(Wrong::Twice(share.label()));
        }
        all.push((share, percent));
    }
    if all.len() > MOST {
        return Err(Wrong::TooMany);
    }
    let equal = Decimal::ONE_HUNDRED / Decimal::from(all.len().max(1));
    if all.iter().all(|(_, percent)| percent.is_none()) {
        return Ok(all
            .into_iter()
            .map(|(share, _)| Target {
                share,
                percent: equal,
            })
            .collect());
    }
    let list: Vec<Target> = all
        .iter()
        .filter_map(|(share, percent)| {
            Some(Target {
                share: *share,
                percent: (*percent)?,
            })
        })
        .collect();
    if list.len() < all.len() {
        return Err(Wrong::Mixed);
    }
    let sum: Decimal = list.iter().map(|one| one.percent).sum();
    if sum > Decimal::ONE_HUNDRED {
        return Err(Wrong::Over(sum));
    }
    Ok(list)
}

/// Why a share is not traded until something else has happened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Busy {
    /// An order for it is open.
    Open,
    /// It was traded today, and the broker's list of holdings may not show
    /// that before tomorrow.
    Today,
}

/// Shares of one company held.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Have {
    /// How many.
    pub held: u64,
    /// Those that can be sold now.
    pub free: u64,
}

/// What is held, and which shares wait.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Book {
    /// The shares held.
    pub held: BTreeMap<Share, Have>,
    /// Those that wait, and why.
    pub busy: BTreeMap<Share, Busy>,
}

fn share_of(exchange: &str, symbol: &str) -> Option<Share> {
    let code = symbol.strip_suffix("-EQ").unwrap_or(symbol);
    Share::new(Listed::from_code(exchange)?, code)
}

fn whole(value: Decimal) -> u64 {
    u64::try_from(value.max(Decimal::ZERO).floor()).unwrap_or(0)
}

impl Book {
    /// The Practice account's delivery shares and its open orders.
    #[must_use]
    pub fn practice(positions: &[PracticePosition], orders: &[PracticeOrder]) -> Self {
        let mut book = Self::default();
        for row in positions
            .iter()
            .filter(|row| row.product == DELIVERY.code())
        {
            let (Some(share), Ok(held @ 1..)) = (
                share_of(&row.exchange, &row.symbol),
                u64::try_from(row.net_qty),
            ) else {
                continue;
            };
            let have = book.held.entry(share).or_default();
            have.held += held;
            have.free += held;
        }
        for row in orders.iter().filter(|row| row.product == DELIVERY.code()) {
            if !matches!(row.status.as_str(), "COMPLETE" | "CANCELLED" | "REJECTED")
                && let Some(share) = share_of(&row.exchange, &row.symbol)
            {
                book.busy.insert(share, Busy::Open);
            }
        }
        book
    }

    /// A broker account's holdings. A share traded today waits: brokers
    /// differ in when a day's trades show among the holdings, and counting
    /// one of them twice would sell or buy too much. `None` when the engine
    /// could not read a row, since what is held is not known then.
    #[must_use]
    pub fn broker(
        holdings: &AccountList<AccountHolding>,
        positions: &AccountList<AccountPosition>,
        orders: &AccountList<AccountOrder>,
    ) -> Option<Self> {
        let unread = [&holdings.unread, &positions.unread, &orders.unread];
        if unread.iter().any(|rows| !rows.is_empty()) {
            return None;
        }
        let mut book = Self::default();
        for row in &holdings.rows {
            let held = whole(row.quantity);
            if let (Some(share), 1..) = (share_of(&row.exchange, &row.symbol), held) {
                let have = book.held.entry(share).or_default();
                have.held += held;
                have.free += whole(row.quantity - row.pledged - row.awaiting_delivery);
            }
        }
        for row in positions
            .rows
            .iter()
            .filter(|row| row.product == DELIVERY.code())
        {
            if let Some(share) = share_of(&row.exchange, &row.symbol) {
                book.busy.insert(share, Busy::Today);
            }
        }
        for row in orders
            .rows
            .iter()
            .filter(|row| row.product == DELIVERY.code())
        {
            let Some(share) = share_of(&row.exchange, &row.symbol) else {
                continue;
            };
            let ended = matches!(
                row.status.as_deref(),
                Some("COMPLETE" | "CANCELLED" | "REJECTED")
            );
            if !ended {
                book.busy.insert(share, Busy::Open);
            } else if row.filled > Decimal::ZERO {
                book.busy.entry(share).or_insert(Busy::Today);
            }
        }
        Some(book)
    }
}

/// What the person chose beside the list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Asked {
    /// What all the shares should be worth together; `None` for what they
    /// are worth now.
    pub total: Option<Decimal>,
    /// Orders for less than this are left out.
    pub least: Decimal,
    /// Shares held that are not on the list are sold.
    pub sell_others: bool,
}

/// Why a row has no order, or a smaller one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stand {
    /// It has what the list asks.
    Fine,
    /// No live price.
    NoPrice,
    /// It waits.
    Busy(Busy),
    /// The order would be for less than asked.
    Small,
    /// Only this many can be sold: the rest is pledged or on its way.
    Only(u64),
    /// Cut to the most one order may carry.
    Most,
}

/// One share of the plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row {
    /// The share.
    pub share: Share,
    /// Its part, in percent; `None` when it is not on the list.
    pub percent: Option<Decimal>,
    /// How many are held.
    pub held: u64,
    /// Its live price.
    pub price: Option<Decimal>,
    /// How many the list asks for; `None` with no price.
    pub want: Option<u64>,
    /// The order: which side, and how many.
    pub order: Option<(Side, u32)>,
    /// What there is to say about it.
    pub stand: Stand,
}

impl Row {
    /// What its order comes to.
    #[must_use]
    pub fn value(&self) -> Option<Decimal> {
        let (_, count) = self.order?;
        Some(self.price? * Decimal::from(count))
    }
}

/// The list against what is held.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    /// Every share, in the list's order, then those not on it.
    pub rows: Vec<Row>,
    /// What all of them should be worth; `None` when a price it needs is
    /// missing.
    pub total: Option<Decimal>,
    /// What the orders to sell come to.
    pub sells: Decimal,
    /// What the orders to buy come to.
    pub buys: Decimal,
}

impl Plan {
    /// What the buys need beyond what the sells bring.
    #[must_use]
    pub fn needs(&self) -> Decimal {
        (self.buys - self.sells).max(Decimal::ZERO)
    }

    /// How many orders it has.
    #[must_use]
    pub fn orders(&self) -> usize {
        self.rows.iter().filter(|row| row.order.is_some()).count()
    }
}

/// The shares the plan needs a price of: none with an empty list, so that
/// nothing is sold for a list not typed yet.
#[must_use]
pub fn priced(list: &[Target], book: &Book, sell_others: bool) -> Vec<Share> {
    let mut all: Vec<Share> = list.iter().map(|one| one.share).collect();
    if sell_others && !list.is_empty() {
        all.extend(book.held.keys().filter(|share| !on(list, **share)));
    }
    all
}

fn on(list: &[Target], share: Share) -> bool {
    list.iter().any(|one| one.share == share)
}

/// `list` against `book`, at the prices `price` gives.
#[must_use]
pub fn plan(
    list: &[Target],
    book: &Book,
    asked: Asked,
    price: impl Fn(Share) -> Option<Decimal>,
) -> Plan {
    let price = |share| price(share).filter(|p| *p > Decimal::ZERO);
    let held = |share: &Share| book.held.get(share).copied().unwrap_or_default();
    let all = priced(list, book, asked.sell_others);
    let total = asked.total.or_else(|| {
        all.iter()
            .map(|share| match held(share).held {
                0 => Some(Decimal::ZERO),
                count => price(*share).map(|p| p * Decimal::from(count)),
            })
            .sum()
    });
    let rows: Vec<Row> = all
        .iter()
        .map(|share| {
            let percent = list.iter().find(|t| t.share == *share).map(|t| t.percent);
            let have = held(share);
            let at = price(*share);
            let want = match percent {
                None => Some(0),
                Some(percent) => total
                    .zip(at)
                    .map(|(total, at)| whole(total * percent / Decimal::ONE_HUNDRED / at)),
            };
            let (order, stand) = order(have, at, want, book.busy.get(share).copied(), asked.least);
            Row {
                share: *share,
                percent,
                held: have.held,
                price: at,
                want,
                order,
                stand,
            }
        })
        .collect();
    let sum = |side| {
        rows.iter()
            .filter(|row| row.order.is_some_and(|(s, _)| s == side))
            .filter_map(Row::value)
            .sum()
    };
    Plan {
        total,
        sells: sum(Side::Sell),
        buys: sum(Side::Buy),
        rows,
    }
}

fn order(
    have: Have,
    price: Option<Decimal>,
    want: Option<u64>,
    busy: Option<Busy>,
    least: Decimal,
) -> (Option<(Side, u32)>, Stand) {
    if let Some(busy) = busy {
        return (None, Stand::Busy(busy));
    }
    let (Some(want), Some(price)) = (want, price) else {
        return (None, Stand::NoPrice);
    };
    let (side, asked, most) = if want < have.held {
        (Side::Sell, have.held - want, have.free)
    } else {
        (Side::Buy, want - have.held, u64::MAX)
    };
    if asked == 0 {
        return (None, Stand::Fine);
    }
    let cut = asked.min(most).min(MOST_SHARES.into());
    if cut == 0 {
        return (None, Stand::Only(0));
    }
    if price * Decimal::from(cut) < least {
        return (None, Stand::Small);
    }
    let stand = if cut == asked {
        Stand::Fine
    } else if cut == most {
        Stand::Only(cut)
    } else {
        Stand::Most
    };
    (u32::try_from(cut).ok().map(|cut| (side, cut)), stand)
}

/// Why the shares to buy wait, given what became of each sold: the first
/// that has not filled, by name. `None` when they all have, or none was
/// to be sold.
#[must_use]
pub fn buys_wait<'a>(sold: impl IntoIterator<Item = (&'a str, &'a Outcome)>) -> Option<String> {
    sold.into_iter().find_map(|(name, outcome)| {
        let why = match outcome {
            Outcome::Filled { .. } => return None,
            Outcome::EngineRefused(why) if !why.is_empty() => {
                return Some(format!("{name}: {why} {}", w::NONE_BOUGHT));
            }
            Outcome::Resting { .. } | Outcome::Accepted { .. } | Outcome::Sent => w::SELL_OPEN,
            Outcome::Refused(_) | Outcome::EngineRefused(_) => w::SELL_REFUSED,
            Outcome::Unknown => w::SELL_UNKNOWN,
        };
        Some(format!("{name}: {why}"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(text: &str) -> Decimal {
        text.parse().expect("a number")
    }

    fn nse(code: &str) -> Share {
        Share::new(Listed::Nse, code).expect("a code")
    }

    fn have(all: &[(&str, u64, u64)]) -> Book {
        Book {
            held: all
                .iter()
                .map(|(code, held, free)| {
                    let have = Have {
                        held: *held,
                        free: *free,
                    };
                    (nse(code), have)
                })
                .collect(),
            busy: BTreeMap::new(),
        }
    }

    fn at_100(_: Share) -> Option<Decimal> {
        Some(Decimal::ONE_HUNDRED)
    }

    /// Each order: the code, the side and how many.
    fn orders(plan: &Plan) -> Vec<(String, Side, u32)> {
        plan.rows
            .iter()
            .filter_map(|row| {
                let (side, count) = row.order?;
                Some((row.share.label(), side, count))
            })
            .collect()
    }

    #[test]
    fn a_list_is_read_as_people_paste_it() {
        let list = read_list("TCS 40\n\n infy,\t30.5%\nBSE:ITC;20 %\n").expect("a list");
        let read: Vec<_> = list.iter().map(|t| (t.share.key(), t.percent)).collect();
        assert_eq!(
            read,
            [
                ("NSE:TCS".to_owned(), d("40")),
                ("NSE:INFY".to_owned(), d("30.5")),
                ("BSE:ITC".to_owned(), d("20")),
            ]
        );
        let equal = read_list("TCS\nINFY\nITC\nSBIN").expect("codes alone");
        assert!(equal.iter().all(|t| t.percent == d("25")));
        assert_eq!(read_list("\n \n"), Ok(Vec::new()));
    }

    #[test]
    fn a_wrong_list_says_what_is_wrong() {
        for (text, wrong) in [
            ("TCS 40\nINFY x", Wrong::Line(2)),
            ("TCS 40 INFY 60", Wrong::Line(1)),
            ("TCS -4", Wrong::Line(1)),
            ("TCS 0", Wrong::Line(1)),
            ("40", Wrong::Line(1)),
            ("TCS 40\nINFY", Wrong::Mixed),
            ("TCS 40\ntcs 5", Wrong::Twice("TCS".to_owned())),
            ("TCS 60\nINFY 40.5", Wrong::Over(d("100.5"))),
        ] {
            assert_eq!(read_list(text), Err(wrong), "{text}");
        }
        let many: String = (0..=MOST).map(|n| format!("A{n}\n")).collect();
        assert_eq!(read_list(&many), Err(Wrong::TooMany));
    }

    #[test]
    fn whole_shares_are_rounded_down() {
        let list = read_list("TCS 50\nINFY 50").expect("a list");
        let book = have(&[("INFY", 15, 15), ("SBIN", 4, 4)]);
        let plan = plan(&list, &book, Asked::default(), at_100);
        // 1,500 in all, 750 each: 7 shares. SBIN is not on the list.
        assert_eq!(plan.total, Some(d("1500")));
        assert_eq!(
            orders(&plan),
            [
                ("TCS".to_owned(), Side::Buy, 7),
                ("INFY".to_owned(), Side::Sell, 8)
            ]
        );
        assert_eq!(plan.needs(), Decimal::ZERO);
        assert_eq!((plan.sells, plan.buys), (d("800"), d("700")));
    }

    #[test]
    fn the_total_asked_for_and_the_others_change_the_plan() {
        let list = read_list("TCS 50").expect("a list");
        let book = have(&[("SBIN", 4, 4)]);
        let asked = Asked {
            total: Some(d("1000")),
            least: d("500"),
            sell_others: true,
        };
        let plan = plan(&list, &book, asked, at_100);
        // Half stays as cash; SBIN's 400 is under the least.
        assert_eq!(orders(&plan), [("TCS".to_owned(), Side::Buy, 5)]);
        assert_eq!(plan.rows[1].stand, Stand::Small);
        assert_eq!(plan.needs(), d("500"));
    }

    #[test]
    fn a_share_that_waits_or_has_no_price_gets_no_order() {
        let list = read_list("TCS 50\nINFY 50").expect("a list");
        let mut book = have(&[("INFY", 10, 10)]);
        book.busy.insert(nse("TCS"), Busy::Open);
        let waits = plan(&list, &book, Asked::default(), at_100);
        assert_eq!(orders(&waits), [("INFY".to_owned(), Side::Sell, 5)]);
        // With no price of a share held, what it all is worth is not known.
        let none = plan(&list, &have(&[("INFY", 10, 10)]), Asked::default(), |s| {
            (s != nse("INFY")).then_some(Decimal::ONE_HUNDRED)
        });
        assert_eq!((none.total, none.orders()), (None, 0));
        assert!(none.rows.iter().all(|row| row.stand == Stand::NoPrice));
    }

    #[test]
    fn an_empty_list_sells_nothing() {
        let asked = Asked {
            sell_others: true,
            ..Asked::default()
        };
        let plan = plan(&[], &have(&[("INFY", 10, 10)]), asked, at_100);
        assert!(plan.rows.is_empty());
    }

    #[test]
    fn a_pledged_share_is_not_sold() {
        let list = read_list("TCS 100").expect("a list");
        let sold = |free| {
            let asked = Asked {
                sell_others: true,
                ..Asked::default()
            };
            let plan = plan(&list, &have(&[("INFY", 10, free)]), asked, at_100);
            let row = *plan.rows.iter().find(|r| r.percent.is_none()).expect("it");
            (row.order.map(|(_, count)| count), row.stand)
        };
        assert_eq!(sold(10), (Some(10), Stand::Fine));
        assert_eq!(sold(4), (Some(4), Stand::Only(4)));
        assert_eq!(sold(0), (None, Stand::Only(0)));
    }

    #[test]
    fn one_order_carries_no_more_than_the_most() {
        let list = read_list("TCS").expect("a list");
        let asked = Asked {
            total: Some(d("10000000")),
            ..Asked::default()
        };
        let plan = plan(&list, &Book::default(), asked, at_100);
        assert_eq!(plan.rows[0].order, Some((Side::Buy, MOST_SHARES)));
        assert_eq!(plan.rows[0].stand, Stand::Most);
    }

    #[test]
    fn buys_go_only_once_every_sell_has_filled() {
        let filled = Outcome::Filled {
            order_id: "1".to_owned(),
            warning: String::new(),
        };
        let resting = Outcome::Resting {
            order_id: "2".to_owned(),
            warning: String::new(),
        };
        assert_eq!(buys_wait([]), None);
        assert_eq!(buys_wait([("TCS", &filled)]), None);
        let waits = buys_wait([("TCS", &filled), ("INFY", &resting)]).expect("a reason");
        assert!(waits.starts_with("INFY: "));
        assert!(buys_wait([("TCS", &Outcome::Unknown)]).is_some());
        let refused = Outcome::EngineRefused("No shares.".to_owned());
        assert_eq!(
            buys_wait([("TCS", &refused)]),
            Some(format!("TCS: No shares. {}", w::NONE_BOUGHT))
        );
    }

    #[test]
    fn the_practice_book_is_its_delivery_shares() {
        let position = |symbol: &str, product: &str, qty: i64| PracticePosition {
            symbol: symbol.to_owned(),
            exchange: "NSE".to_owned(),
            product: product.to_owned(),
            net_qty: qty,
            avg_price: Decimal::ONE,
            realised_pnl: Decimal::ZERO,
            unrealised_pnl: Decimal::ZERO,
            updated_at: String::new(),
            restored: false,
            expiry_date: None,
            expired: None,
            unit_margin: None,
        };
        let order = |symbol: &str, status: &str| PracticeOrder {
            order_id: String::new(),
            symbol: symbol.to_owned(),
            exchange: "NSE".to_owned(),
            action: "BUY".to_owned(),
            quantity: 1,
            price: Decimal::ZERO,
            trigger_price: Decimal::ZERO,
            order_type: "MARKET".to_owned(),
            product: "CNC".to_owned(),
            status: status.to_owned(),
            filled_qty: 0,
            avg_fill_px: None,
            strategy: String::new(),
            created_at: String::new(),
        };
        let book = Book::practice(
            &[
                position("TCS", "CNC", 7),
                position("INFY", "MIS", 5),
                position("SBIN", "CNC", 0),
            ],
            &[order("ITC", "PENDING"), order("TCS", "COMPLETE")],
        );
        assert_eq!(
            (book.held, book.busy),
            (
                have(&[("TCS", 7, 7)]).held,
                BTreeMap::from([(nse("ITC"), Busy::Open)])
            )
        );
    }

    #[test]
    fn a_share_traded_today_at_the_broker_waits() {
        fn list<T: serde::de::DeserializeOwned>(rows: serde_json::Value) -> AccountList<T> {
            serde_json::from_value(serde_json::json!({ "rows": rows, "unread": [] }))
                .expect("a list")
        }
        let mut holdings = list(serde_json::json!([{
            "symbol": "TCS-EQ", "exchange": "NSE", "quantity": "10",
            "awaiting_delivery": "1", "pledged": "2"
        }]));
        let order = |symbol: &str, status: Option<&str>, filled: &str| {
            serde_json::json!({
                "order_id": "1", "symbol": symbol, "exchange": "NSE", "side": "SELL",
                "product": "CNC", "order_type": "LIMIT", "quantity": "5",
                "filled": filled, "status": status
            })
        };
        let orders = list(serde_json::json!([
            order("TCS", Some("COMPLETE"), "5"),
            order("INFY", Some("CANCELLED"), "0"),
            order("SBIN", None, "0"),
        ]));
        let none = list(serde_json::json!([]));
        let book = Book::broker(&holdings, &none, &orders).expect("all read");
        assert_eq!(book.held[&nse("TCS")], Have { held: 10, free: 7 });
        assert_eq!(
            book.busy,
            BTreeMap::from([(nse("TCS"), Busy::Today), (nse("SBIN"), Busy::Open)])
        );
        holdings.unread.push(serde_json::Value::Null);
        assert_eq!(Book::broker(&holdings, &none, &orders), None);
    }
}
