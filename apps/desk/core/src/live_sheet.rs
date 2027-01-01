//! What the Positions and Orders widgets show in Live: the broker account
//! Live orders go to, as the desk last read it, whichever app the orders
//! came from. Nothing here sends anything: a row's Cancel button is acted on
//! by the desk's order gate.

use flinttrade_core::{Decimal, orders::status::OrderStatus};
use flinttrade_view::{
    engine::{AccountList, AccountOrder},
    words::{self, desk, live_account as w, portfolio, practice},
};

use crate::cancel_order::{self, Cancel};
use crate::engine::client::{Held, LiveBook};
use crate::order_gate::Outcome;
use crate::portfolio_view::{self as view, Body, Cell, Sheet, Tone};

/// What was read through `show`, or why the account `name` gave nothing.
fn part<T>(read: Option<&Held<T>>, name: Option<&str>, show: impl FnOnce(&T) -> Sheet) -> Sheet {
    let Some(name) = name else {
        return Sheet::only(Body::empty(w::NO_ACCOUNT, w::NO_ACCOUNT_DETAIL));
    };
    Sheet::only(match read {
        None => Body::Note(portfolio::READING.to_owned()),
        Some(Held::Read(value)) => return show(value),
        Some(Held::SignInNeeded) => Body::empty(portfolio::sign_in(name), w::SIGN_IN_DETAIL),
        Some(Held::Closed) => Body::empty(portfolio::closed(name), w::ASKS_AGAIN),
        Some(Held::Unsupported) => {
            Body::empty(portfolio::unsupported(name), portfolio::UNSUPPORTED_DETAIL)
        }
        Some(Held::NotAllowed) => {
            Body::empty(portfolio::NOT_ALLOWED, portfolio::NOT_ALLOWED_DETAIL)
        }
        Some(Held::NoAnswer) => Body::empty(portfolio::no_answer(name), w::ASKS_AGAIN),
    })
}

/// When `book` was read, in words.
#[must_use]
pub fn read_at(book: Option<&LiveBook>) -> Option<String> {
    book.map(|b| view::read_at(b.read_at))
}

/// The positions at the broker, open ones first, under their profit or
/// loss. `name` is the account's, when there is one for Live, and `ends`
/// gives each row its stop and its Close button where the rows have them.
#[must_use]
pub fn positions(book: Option<&LiveBook>, name: Option<&str>, ends: view::RowEnds<'_>) -> Sheet {
    part(book.map(|b| &b.positions), name, |list| {
        let mut sheet = view::positions_with(list, ends);
        if list.rows.is_empty() {
            sheet.body = Body::empty(portfolio::NO_POSITIONS, w::NO_POSITIONS_DETAIL);
        }
        sheet
    })
}

/// The profit or loss of every position at the broker, as the top bar shows
/// it: only when each one gives its own, in one currency.
#[must_use]
pub fn day_pnl(book: &LiveBook) -> Option<Decimal> {
    let list = book.positions.read()?;
    if !list.unread.is_empty() {
        return None;
    }
    let rupees = |code: Option<&str>| code.is_none_or(|code| code == "INR");
    list.rows
        .iter()
        .map(|p| p.pnl.filter(|_| rupees(p.currency.as_deref())))
        .try_fold(Decimal::ZERO, |sum, pnl| sum.checked_add(pnl?))
}

/// The orders at the broker today, newest first: `all` of them, or those
/// that may still fill, each with its Cancel button. `asked` are the ids
/// whose cancel is on its way.
#[must_use]
pub fn orders(book: Option<&LiveBook>, name: Option<&str>, all: bool, asked: &[String]) -> Sheet {
    part(book.map(|b| &b.orders), name, |list| {
        order_sheet(list, all, asked)
    })
}

/// The order `id` of `book`, as the cancel to ask for, while it may still
/// fill.
#[must_use]
pub fn cancel_of(book: &LiveBook, id: &str) -> Option<Cancel> {
    let order = book
        .orders
        .read()?
        .rows
        .iter()
        .find(|order| order.order_id == id && is_open(order))?;
    Some(Cancel {
        order_id: order.order_id.clone(),
        symbol: order.symbol.clone(),
        account: Some(book.id.clone()),
    })
}

/// What has become of an order the broker took, as `book` lists it: filled
/// in full, refused or ended with nothing filled, or `outcome` as it was
/// while neither can be told.
#[must_use]
pub fn since(outcome: Outcome, book: &LiveBook) -> Outcome {
    let Outcome::Accepted { order_id, warning } = &outcome else {
        return outcome;
    };
    let listed = book.orders.read().and_then(|list| {
        list.rows
            .iter()
            .find(|order| order.order_id == *order_id && !order_id.is_empty())
    });
    let Some(order) = listed else {
        return outcome;
    };
    if status(order) == Some(OrderStatus::Complete) && order.filled >= order.quantity {
        return Outcome::Filled {
            order_id: order_id.clone(),
            warning: warning.clone(),
        };
    }
    if !is_open(order) && order.filled.is_zero() {
        let why = order.message.as_deref().unwrap_or(&order.broker_status);
        return Outcome::EngineRefused(why.trim().to_owned());
    }
    outcome
}

/// The order's status, when FlintTrade knows the broker's.
fn status(order: &AccountOrder) -> Option<OrderStatus> {
    order
        .status
        .as_deref()
        .and_then(|code| OrderStatus::from_code(code).ok())
        .filter(|status| *status != OrderStatus::Unknown)
}

/// Whether it may still fill. One whose status is not known may.
pub(crate) fn is_open(order: &AccountOrder) -> bool {
    !status(order).is_some_and(OrderStatus::is_terminal)
}

/// The time in what a broker wrote for when an order was placed:
/// `10:41:00` of `2026-12-29 10:41:00`.
fn time(order: &AccountOrder) -> Option<&str> {
    let written = order.placed_at.as_deref()?;
    written.split([' ', 'T']).find_map(|word| {
        let clock = word.get(..8)?;
        let good = clock.bytes().enumerate().all(|(i, b)| {
            if i % 3 == 2 {
                b == b':'
            } else {
                b.is_ascii_digit()
            }
        });
        good.then_some(clock)
    })
}

fn order_sheet(list: &AccountList<AccountOrder>, all: bool, asked: &[String]) -> Sheet {
    let foot = (!list.unread.is_empty()).then(|| portfolio::unread(list.unread.len()));
    let mut rows: Vec<&AccountOrder> = list.rows.iter().filter(|o| all || is_open(o)).collect();
    if rows.is_empty() {
        let (heading, detail) = if list.rows.is_empty() {
            (desk::NO_ORDERS, w::NO_ORDERS_DETAIL)
        } else {
            (w::NO_OPEN_ORDERS, w::NO_OPEN_ORDERS_DETAIL)
        };
        return Sheet {
            foot,
            ..Sheet::only(Body::empty(heading, detail))
        };
    }
    rows.sort_by(|a, b| time(b).cmp(&time(a)));
    Sheet {
        summary: None,
        body: Body::Table {
            columns: vec![
                (portfolio::INSTRUMENT, 160.0),
                (practice::SIDE, 48.0),
                (portfolio::QUANTITY, 76.0),
                (practice::PRICE, 92.0),
                (practice::FILLED_AT, 84.0),
                (practice::STATUS, 120.0),
                ("", 84.0),
            ],
            rows: rows.into_iter().map(|order| row(order, asked)).collect(),
        },
        foot,
    }
}

fn row(order: &AccountOrder, asked: &[String]) -> Vec<Cell> {
    let (cancel, press) = cancel_order::button(&order.order_id, is_open(order), asked);
    let known = status(order);
    let given = |price: Option<Decimal>| price.filter(|p| *p > Decimal::ZERO);
    let number = |price: Decimal| view::price_on(&order.exchange, Some(price)).text;
    let ordered = view::quantity(order.quantity);
    let under: Vec<&str> = [time(order), Some(&order.product), Some(&order.exchange)]
        .into_iter()
        .flatten()
        .collect();
    let part_filled = order.filled > Decimal::ZERO && order.filled < order.quantity;
    vec![
        Cell {
            text: order.symbol.clone(),
            note: Some(under.join(" ")),
            ..Cell::default()
        },
        Cell {
            text: order.side.clone(),
            ..Cell::default()
        },
        Cell {
            text: if part_filled {
                w::part_filled(&view::quantity(order.filled), &ordered)
            } else {
                ordered
            },
            ..Cell::default()
        },
        Cell {
            text: given(order.price).map_or_else(|| w::MARKET.to_owned(), number),
            note: given(order.trigger_price).map(|p| w::trigger(&number(p))),
            ..Cell::default()
        },
        Cell {
            text: given(order.average_price)
                .filter(|_| order.filled > Decimal::ZERO)
                .map(number)
                .unwrap_or_default(),
            ..Cell::default()
        },
        Cell {
            text: match known {
                None if !order.broker_status.trim().is_empty() => order.broker_status.clone(),
                known => words::order_status(known.unwrap_or(OrderStatus::Unknown)).to_owned(),
            },
            tone: match known {
                Some(OrderStatus::Complete) => Tone::Up,
                Some(OrderStatus::Rejected) => Tone::Down,
                Some(OrderStatus::Cancelled | OrderStatus::Expired) => Tone::Quiet,
                _ => Tone::Plain,
            },
            note: order.message.clone().filter(|m| !m.trim().is_empty()),
            press: None,
        },
        Cell {
            text: cancel.to_owned(),
            press,
            ..Cell::default()
        },
    ]
}

/// A Live account's orders, for tests.
#[cfg(test)]
pub(crate) mod tests_book {
    use super::{Held, LiveBook};
    use crate::engine::client::AccountId;
    use flinttrade_core::ist::IstDateTime;
    use serde_json::{Value, json};
    use time::macros::{date, time};

    /// An order as the engine's own reading writes it.
    pub fn order(id: &str, at: &str, status: Value, filled: &str) -> Value {
        json!({"order_id": id, "exchange_order_id": null, "symbol": id, "exchange": "NFO",
            "instrument": "x", "side": "BUY", "product": "MIS", "order_type": "LIMIT",
            "validity": "DAY", "quantity": "75", "filled": filled, "pending": "0",
            "price": "101.5", "trigger_price": "0", "average_price": "101.45",
            "status": status, "broker_status": "put order req received", "message": null,
            "tag": null, "placed_at": at})
    }

    /// A Live account with those orders.
    pub fn book(orders: Vec<Value>) -> LiveBook {
        LiveBook {
            id: AccountId {
                adapter: "upstox".to_owned(),
                account: "AB12".to_owned(),
            },
            positions: Held::NoAnswer,
            orders: Held::Read(
                serde_json::from_value(json!({"rows": orders, "unread": []})).expect("orders"),
            ),
            read_at: IstDateTime::new(date!(2026 - 12 - 29), time!(10:41)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::tests_book::{book, order};
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn the_day_is_totalled_only_when_every_position_gives_its_own() {
        let day = |rows: Vec<(Option<&str>, Option<&str>)>, unread: Value| {
            let rows: Vec<Value> = rows
                .into_iter()
                .map(|(pnl, currency)| {
                    json!({"symbol": "X", "exchange": "NFO", "product": "MIS",
                        "quantity": "65", "average_price": "100", "last_price": "110",
                        "realised": "0", "unrealised": pnl, "pnl": pnl, "currency": currency})
                })
                .collect();
            let mut book = book(Vec::new());
            book.positions = Held::Read(
                serde_json::from_value(json!({"rows": rows, "unread": unread})).expect("positions"),
            );
            day_pnl(&book)
        };
        assert_eq!(day(Vec::new(), json!([])), Some(Decimal::ZERO));
        assert_eq!(
            day(
                vec![(Some("650"), None), (Some("-50"), Some("INR"))],
                json!([])
            ),
            Some(Decimal::from(600))
        );
        assert_eq!(
            day(vec![(Some("650"), None), (None, None)], json!([])),
            None
        );
        assert_eq!(day(vec![(Some("5"), Some("USD"))], json!([])), None);
        assert_eq!(day_pnl(&book(Vec::new())), None, "not read");
    }

    fn column(sheet: &Sheet, n: usize) -> Vec<String> {
        let Body::Table { rows, .. } = &sheet.body else {
            panic!("a table, not {:?}", sheet.body);
        };
        rows.iter().map(|r| r[n].text.clone()).collect()
    }

    #[test]
    fn an_order_the_broker_took_is_followed_until_it_fills_or_ends() {
        let taken = |id: &str| Outcome::Accepted {
            order_id: id.to_owned(),
            warning: "w".to_owned(),
        };
        let at = "2026-12-29 09:20:00";
        let mut refused = order("NO", at, json!("REJECTED"), "0");
        refused["message"] = json!("Not enough shares.");
        let book = book(vec![
            order("DONE", at, json!("COMPLETE"), "75"),
            order("PART", at, json!("PARTIALLY_FILLED"), "25"),
            order("CUT", at, json!("CANCELLED"), "25"),
            order("ODD", at, Value::Null, "75"),
            refused,
        ]);
        assert_eq!(
            since(taken("DONE"), &book),
            Outcome::Filled {
                order_id: "DONE".to_owned(),
                warning: "w".to_owned()
            }
        );
        for id in ["PART", "CUT", "ODD", "GONE", ""] {
            assert_eq!(since(taken(id), &book), taken(id), "{id}");
        }
        assert_eq!(
            since(taken("NO"), &book),
            Outcome::EngineRefused("Not enough shares.".to_owned())
        );
        assert_eq!(since(Outcome::Unknown, &book), Outcome::Unknown);
    }

    #[test]
    fn open_orders_keep_one_whose_status_is_not_known() {
        let book = book(vec![
            order("DONE", "2026-12-29 09:20:00", json!("COMPLETE"), "75"),
            order("ODD", "2026-12-29 09:30:00", Value::Null, "0"),
            order(
                "PART",
                "2026-12-29T09:40:00+05:30",
                json!("PARTIALLY_FILLED"),
                "25",
            ),
            order("NO", "29-Dec-2026 09:50:00", json!("REJECTED"), "0"),
        ]);
        let all = orders(Some(&book), Some("Upstox"), true, &[]);
        assert_eq!(column(&all, 0), ["NO", "PART", "ODD", "DONE"]);
        assert_eq!(column(&all, 2), ["75", "25 of 75", "75", "75"]);
        assert_eq!(column(&all, 4), ["", "101.45", "", "101.45"]);
        let open = orders(Some(&book), Some("Upstox"), false, &[]);
        assert_eq!(column(&open, 0), ["PART", "ODD"]);
        assert_eq!(column(&open, 5), ["Part filled", "put order req received"]);
        // Only those can be cancelled, at the account they are at.
        assert_eq!(column(&all, 6), ["", "Cancel", "Cancel", ""]);
        assert_eq!(cancel_of(&book, "DONE"), None);
        let cancel = cancel_of(&book, "PART").expect("open");
        assert_eq!(cancel.account, Some(book.id));
    }

    #[test]
    fn a_read_that_failed_never_says_there_is_nothing() {
        let book = book(vec![order("DONE", "", json!("COMPLETE"), "75")]);
        let heading = |sheet: Sheet| match sheet.body {
            Body::Empty { heading, .. } | Body::Note(heading) => heading,
            Body::Table { .. } => panic!("a table"),
        };
        assert_eq!(
            heading(positions(
                Some(&book),
                Some("Upstox"),
                view::RowEnds::default()
            )),
            portfolio::no_answer("Upstox")
        );
        assert_eq!(
            heading(positions(None, Some("Upstox"), view::RowEnds::default())),
            portfolio::READING
        );
        assert_eq!(
            heading(positions(Some(&book), None, view::RowEnds::default())),
            w::NO_ACCOUNT
        );
        assert_eq!(
            heading(orders(Some(&book), Some("Upstox"), false, &[])),
            w::NO_OPEN_ORDERS
        );
    }
}
