//! The stops and targets a broker keeps for days: which stop each open Live
//! position has, what the person is asked before one is left or cancelled,
//! and what the engine's answer means.
//!
//! The engine proves that one closes, and cuts it to what is open. It holds
//! what it left to the position while FlintTrade runs; while it is closed
//! nobody does, which the desk says before it quits.

use flinttrade_core::{Decimal, ist::IstDateTime};
use flinttrade_view::{
    en_in,
    live_orders::{CoveredPosition, Keeps, KeptExit, KeptExits, WaitingExit},
    words::kept_stops as w,
};
use serde::Deserialize;
use time::{Date, OffsetDateTime, macros::format_description};

use crate::engine::client::AccountId;
use crate::live_check::price_words;
use crate::loss_exit;
use crate::portfolio_view::{Cell, Tone};

/// The most positions the quit question names.
const NAMED: usize = 5;

/// One account's kept stops, or why they could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptAccount {
    /// The account.
    pub id: AccountId,
    /// What the person calls it.
    pub name: String,
    /// What was read, or why not.
    pub read: Result<KeptExits, String>,
    /// The broker's own daily loss exit.
    pub loss_exit: loss_exit::Told,
}

/// Every signed-in account's, as last read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeptCheck {
    /// The session is not a Live one, or this engine keeps no such list.
    NotLive,
    /// Each account; none when no account is signed in.
    Accounts(Vec<KeptAccount>),
}

/// Units in the Indian way.
fn units(count: i64) -> String {
    en_in::number(Decimal::from(count), 0)
}

/// What tells a position from every other one of its account.
#[must_use]
pub fn key(symbol: &str, exchange: &str, product: &str) -> String {
    format!("{exchange}:{symbol}:{product}")
}

/// How a position is covered, for its row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cover {
    /// In words: one kind of stop, or the units under each.
    pub words: String,
    /// Units have no stop.
    pub open: bool,
    /// A stop can be left for some of them now.
    pub can_add: bool,
}

/// How `position` is covered, at a broker that keeps what `can` says.
#[must_use]
pub fn cover(position: &CoveredPosition, can: Keeps) -> Cover {
    let parts: Vec<(i64, &str)> = [
        (position.stop_at_broker.unwrap_or_default(), w::AT_BROKER),
        (position.stop_for_the_day, w::TODAY),
        (position.without_stop, w::WITHOUT),
    ]
    .into_iter()
    .filter(|(count, _)| *count > 0)
    .collect();
    let words = match parts.as_slice() {
        [] => String::new(),
        [(_, kind)] => (*kind).to_owned(),
        several => {
            let each = several.iter().map(|(n, kind)| {
                let kind = if *kind == w::WITHOUT {
                    w::NO_STOP
                } else {
                    kind
                };
                w::some(&units(*n), kind)
            });
            each.collect::<Vec<_>>().join(", ")
        }
    };
    Cover {
        words,
        open: position.without_stop > 0,
        // An intraday position ends today, so nothing is kept for it.
        can_add: position.without_stop > 0 && can.one && position.product != "MIS",
    }
}

/// What a position's stop button posts, before its [`key`].
pub const PRESS: &str = "stop:";

/// The Stop cell of the open position `named`: which stop it has, as a
/// button that leaves one where some of it has none and the broker keeps
/// them. Empty for one the engine did not tell of.
#[must_use]
pub fn cell(cover: Option<&Cover>, named: &str) -> Cell {
    let Some(cover) = cover else {
        return Cell::default();
    };
    if cover.can_add {
        let whole = cover.words == w::WITHOUT;
        return Cell {
            text: w::ADD.to_owned(),
            note: (!whole).then(|| cover.words.clone()),
            press: Some(format!("{PRESS}{named}")),
            ..Cell::default()
        };
    }
    Cell {
        text: cover.words.clone(),
        tone: if cover.open { Tone::Down } else { Tone::Plain },
        ..Cell::default()
    }
}

/// The last day of one the broker keeps, as a date. A broker gives it as text
/// or as the time since 1970, in seconds or in some thousandth of them.
/// Anything else stands as it came.
#[must_use]
pub fn until(expires_at: &str) -> String {
    let Ok(since) = expires_at.parse::<i128>() else {
        let day = expires_at
            .get(..10)
            .and_then(|day| Date::parse(day, format_description!("[year]-[month]-[day]")).ok());
        return day.map_or_else(|| expires_at.to_owned(), en_in::date);
    };
    // Whole seconds have at most eleven digits until the year 5138.
    let mut seconds = since;
    while seconds.abs() >= 100_000_000_000 {
        seconds /= 1000;
    }
    i64::try_from(seconds)
        .ok()
        .and_then(|seconds| OffsetDateTime::from_unix_timestamp(seconds).ok())
        .map_or_else(
            || expires_at.to_owned(),
            |at| en_in::date(IstDateTime::from_offset(at).date()),
        )
}

impl KeptCheck {
    /// The accounts read, or that could not be.
    #[must_use]
    pub fn accounts(&self) -> &[KeptAccount] {
        match self {
            Self::NotLive => &[],
            Self::Accounts(all) => all,
        }
    }

    /// The account `id`'s, when it was read.
    #[must_use]
    pub fn of(&self, id: &AccountId) -> Option<&KeptExits> {
        self.accounts()
            .iter()
            .find(|account| account.id == *id)
            .and_then(|account| account.read.as_ref().ok())
    }

    /// The open position `named` ([`key`]) on the account `id`.
    #[must_use]
    pub fn position(&self, id: &AccountId, named: &str) -> Option<(&CoveredPosition, Keeps)> {
        let read = self.of(id)?;
        let position = read
            .positions
            .iter()
            .find(|p| key(&p.symbol, &p.exchange, &p.product) == named)?;
        Some((position, read.can))
    }

    /// What the quit question says of open positions: those with no stop,
    /// then those whose stop ends with the day. Empty when every one has a
    /// stop at the broker, or none is open.
    #[must_use]
    pub fn before_quitting(&self) -> Vec<String> {
        let mut without = Vec::new();
        let mut today = Vec::new();
        let mut unread = false;
        for account in self.accounts() {
            let Ok(read) = &account.read else {
                unread = true;
                continue;
            };
            for p in &read.positions {
                if p.without_stop > 0 {
                    let count = units(p.without_stop);
                    without.push(w::quit_open(&p.symbol, &account.name, &count));
                } else if p.stop_for_the_day > 0 && p.product != "MIS" {
                    let count = units(p.stop_for_the_day);
                    today.push(w::quit_today(&p.symbol, &account.name, &count));
                }
            }
        }
        without.append(&mut today);
        let more = without.len().saturating_sub(NAMED);
        without.truncate(NAMED);
        if !without.is_empty() {
            without.insert(0, w::QUIT.to_owned());
        }
        if more > 0 {
            without.push(w::quit_more(more));
        }
        if unread {
            without.push(w::QUIT_NOT_READ.to_owned());
        }
        without
    }
}

/// A stop, a target or both, in words: `Stop ₹90.00, target ₹130.00`.
fn prices(stop: Option<Decimal>, target: Option<Decimal>) -> Option<String> {
    let parts: Vec<String> = stop
        .map(|p| w::stop(&price_words(p)))
        .into_iter()
        .chain(target.map(|p| w::target(&price_words(p))))
        .collect();
    (!parts.is_empty()).then(|| parts.join(", "))
}

/// The prices that wake `kept`, in words.
#[must_use]
pub fn wakes(kept: &KeptExit) -> String {
    prices(kept.stoploss, kept.target).unwrap_or_else(|| {
        // Placed elsewhere: which of the two it is, nobody says.
        let each = kept.triggers.iter().map(|p| price_words(*p));
        each.collect::<Vec<_>>().join(", ")
    })
}

/// The prices that would wake `waiting`, in words.
#[must_use]
pub fn would_wake(waiting: &WaitingExit) -> String {
    prices(waiting.stoploss, waiting.target).unwrap_or_default()
}

/// What was typed for one position.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Form {
    /// The stop's price.
    pub stop: String,
    /// The target's price.
    pub target: String,
    /// Units.
    pub quantity: String,
}

/// What is wrong with a form, by box.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Faults {
    /// The stop's.
    pub stop: Option<String>,
    /// The target's.
    pub target: Option<String>,
    /// The units'.
    pub quantity: Option<String>,
}

/// A stop, a target or both, to be left with the broker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Leave {
    /// The account.
    pub account: AccountId,
    /// The contract or share.
    pub symbol: String,
    /// Its exchange.
    pub exchange: String,
    /// The position's product.
    pub product: String,
    /// It closes a long position.
    pub sell: bool,
    /// Units.
    pub quantity: i64,
    /// The stop.
    pub stop: Option<Decimal>,
    /// The target.
    pub target: Option<Decimal>,
}

fn price(text: &str) -> Result<Option<Decimal>, String> {
    let text = text.trim().replace(',', "");
    if text.is_empty() {
        return Ok(None);
    }
    text.parse::<Decimal>()
        .ok()
        .filter(|price| *price > Decimal::ZERO)
        .map(Some)
        .ok_or_else(|| w::NOT_A_PRICE.to_owned())
}

impl Form {
    /// Empty prices, for all that is open of `position` with no stop.
    #[must_use]
    pub fn of(position: &CoveredPosition) -> Self {
        Self {
            quantity: position.without_stop.max(0).to_string(),
            ..Self::default()
        }
    }

    /// What the form asks for, for `position` on `account`.
    ///
    /// # Errors
    ///
    /// What is wrong, by box.
    pub fn read(
        &self,
        account: &AccountId,
        position: &CoveredPosition,
        can: Keeps,
    ) -> Result<Leave, Faults> {
        let mut faults = Faults::default();
        let sell = position.exit_action == "SELL";
        let mut take = |text: &str, fault: fn(&mut Faults) -> &mut Option<String>| {
            price(text).unwrap_or_else(|why| {
                *fault(&mut faults) = Some(why);
                None
            })
        };
        let stop = take(&self.stop, |f| &mut f.stop);
        let target = take(&self.target, |f| &mut f.target);
        if faults == Faults::default() {
            match (stop, target) {
                (None, None) => faults.stop = Some(w::NEED_PRICE.to_owned()),
                (Some(_), Some(_)) if !can.pair => {
                    faults.target = Some(w::ONE_ONLY.to_owned());
                }
                (Some(stop), Some(target)) if stop == target || (stop < target) != sell => {
                    faults.stop = Some(w::wrong_way(sell).to_owned());
                }
                _ => {}
            }
        }
        let open = position.quantity.abs();
        let asked = self.quantity.trim().replace(',', "").parse::<i64>().ok();
        let quantity = asked.filter(|n| *n > 0 && Decimal::from(*n) <= open);
        if quantity.is_none() {
            faults.quantity = Some(w::bad_units(&en_in::number(open, 0)));
        }
        match quantity {
            Some(quantity) if faults == Faults::default() => Ok(Leave {
                account: account.clone(),
                symbol: position.symbol.clone(),
                exchange: position.exchange.clone(),
                product: position.product.clone(),
                sell,
                quantity,
                stop,
                target,
            }),
            _ => Err(faults),
        }
    }
}

impl Leave {
    /// What it would do, for the person to read before it goes.
    #[must_use]
    pub fn says(&self) -> String {
        w::leave_sure(
            self.sell,
            &units(self.quantity),
            &self.symbol,
            self.stop.map(price_words).as_deref(),
            self.target.map(price_words).as_deref(),
        )
    }

    /// The request's body.
    #[must_use]
    pub fn body(&self) -> Vec<u8> {
        let mut body = serde_json::json!({
            "broker": self.account.adapter,
            "account_id": self.account.account,
            "symbol": self.symbol,
            "exchange": self.exchange,
            "product": self.product,
            "action": if self.sell { "SELL" } else { "BUY" },
            "quantity": self.quantity,
        });
        for (name, price) in [("stoploss", self.stop), ("target", self.target)] {
            if let Some(price) = price {
                body[name] = price.normalize().to_string().into();
            }
        }
        body.to_string().into_bytes()
    }
}

/// What the engine did about a stop to be left with the broker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeaveAnswer {
    /// The broker keeps it. What the person is told, line by line.
    Left(Vec<String>),
    /// Refused, in the engine's words when it gave them.
    Refused(String),
    /// Nobody can say.
    Unknown,
}

#[derive(Deserialize)]
struct Told {
    #[serde(default)]
    status: String,
    #[serde(default)]
    message: String,
    #[serde(default)]
    quantity: Option<Decimal>,
    #[serde(default)]
    stoploss: Option<Decimal>,
    #[serde(default)]
    stoploss_limit: Option<Decimal>,
    #[serde(default)]
    approval: Option<String>,
    #[serde(default)]
    warning: Option<String>,
    #[serde(default)]
    order_outcome: Option<String>,
    #[serde(default)]
    dispatch_outcome: Option<String>,
}

/// What an answer with `status` and `body` means for `asked`. `None` when it
/// says the session has ended (401): nothing was sent.
#[must_use]
pub fn read_answer(asked: &Leave, status: u16, body: &[u8]) -> Option<LeaveAnswer> {
    if status == 401 {
        return None;
    }
    let Ok(told) = serde_json::from_slice::<Told>(body) else {
        return Some(LeaveAnswer::Unknown);
    };
    if status == 200 {
        if told.status != "success" {
            return Some(LeaveAnswer::Unknown);
        }
        // It is cut to what was open and free.
        let count = told
            .quantity
            .unwrap_or_else(|| Decimal::from(asked.quantity));
        let mut lines = vec![w::left(&en_in::number(count, 0), &asked.symbol)];
        if let (Some(trigger), Some(limit)) = (told.stoploss, told.stoploss_limit)
            && trigger != limit
        {
            lines.push(w::limit(
                asked.sell,
                &price_words(trigger),
                &price_words(limit),
            ));
        }
        lines.extend(told.approval);
        lines.extend(told.warning);
        return Some(LeaveAnswer::Left(lines));
    }
    if told.order_outcome.as_deref() == Some("unknown") {
        return Some(LeaveAnswer::Unknown);
    }
    let never_left = told.dispatch_outcome.as_deref() == Some("refused_before_dispatch");
    let refused = never_left
        || (400..500).contains(&status)
        || matches!(status, 501 | 503)
        || told.order_outcome.as_deref() == Some("rejected");
    // Any other 5xx can come after the broker was asked.
    Some(if refused {
        LeaveAnswer::Refused(crate::practice_order::plain(&told.message))
    } else {
        LeaveAnswer::Unknown
    })
}

/// One the broker keeps, to cancel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CancelKept {
    /// The account.
    pub account: AccountId,
    /// The broker's number, or FlintTrade's for one still to be placed.
    pub order_id: String,
}

impl CancelKept {
    /// The request's body.
    #[must_use]
    pub fn body(&self) -> Vec<u8> {
        serde_json::json!({
            "broker": self.account.adapter,
            "account_id": self.account.account,
            "order_id": self.order_id,
        })
        .to_string()
        .into_bytes()
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    /// The answer the engine gives, with a pair FlintTrade left, one placed
    /// elsewhere, and four positions.
    pub(crate) fn answer() -> serde_json::Value {
        let position =
            |symbol: &str, product: &str, quantity: &str, exit: &str, stops: [i64; 4]| {
                serde_json::json!({"symbol": symbol, "exchange": "NSE", "product": product,
                "quantity": quantity, "exit_action": exit, "stop_at_broker": stops[0],
                "stop_for_the_day": stops[1], "not_known": stops[2], "without_stop": stops[3]})
            };
        serde_json::json!({
            "status": "success",
            "can": {"one": true, "pair": true, "own_limit": true},
            "kept": [
                {"order_id": "G1", "symbol": "ITC", "exchange": "NSE", "product": "CNC",
                 "action": "SELL", "quantity": "10", "triggers": ["380", "450"],
                 "stoploss": "380", "target": "450", "expires_at": "2027-12-29",
                 "placed_here": true},
                {"order_id": "G2", "symbol": "SBIN", "exchange": "NSE", "product": "CNC",
                 "action": "SELL", "quantity": "5", "triggers": ["800"], "stoploss": null,
                 "target": null, "expires_at": null, "placed_here": false},
            ],
            "waiting": [{"order_id": "aa", "symbol": "TCS", "exchange": "NSE", "product": "CNC",
                "action": "SELL", "quantity": 3, "stoploss": "3000", "target": null,
                "state": "not_placed", "code": null}],
            "positions": [
                position("ITC", "CNC", "10", "SELL", [10, 0, 0, 0]),
                position("SBIN", "CNC", "20", "SELL", [0, 5, 5, 15]),
                position("INFY", "NRML", "-30", "BUY", [0, 30, 0, 0]),
                position("TCS", "MIS", "8", "SELL", [0, 0, 0, 8]),
            ],
        })
    }

    pub(crate) fn account() -> AccountId {
        AccountId {
            adapter: "zerodha".to_owned(),
            account: "A1".to_owned(),
        }
    }

    pub(crate) fn check(read: Result<serde_json::Value, String>) -> KeptCheck {
        KeptCheck::Accounts(vec![KeptAccount {
            id: account(),
            name: "Main".to_owned(),
            read: read.map(|read| serde_json::from_value(read).expect("kept")),
            loss_exit: loss_exit::Told::None,
        }])
    }
}

#[cfg(test)]
mod tests {
    use super::{
        testing::{account, answer, check},
        *,
    };
    use serde_json::json;

    fn position(symbol: &str) -> (CoveredPosition, Keeps) {
        let check = check(Ok(answer()));
        let read = check.of(&account()).expect("read");
        let found = read.positions.iter().find(|p| p.symbol == symbol);
        (found.expect("open").clone(), read.can)
    }

    #[test]
    fn each_position_says_which_stop_it_has() {
        let shown = |symbol: &str| {
            let (position, can) = position(symbol);
            cover(&position, can)
        };
        let itc = shown("ITC");
        assert_eq!((itc.words.as_str(), itc.open), ("At your broker", false));
        assert_eq!(shown("INFY").words, "Until today's close");
        let sbin = shown("SBIN");
        assert_eq!(sbin.words, "5 until today's close, 15 with no stop");
        assert!(sbin.open && sbin.can_add);
        // An intraday position has nothing to keep for days.
        let tcs = shown("TCS");
        assert_eq!((tcs.words.as_str(), tcs.can_add), ("None", false));
        let (sbin, _) = position("SBIN");
        assert!(!cover(&sbin, Keeps::default()).can_add);
        // A row's cell is a button only where a stop can be left.
        let button = cell(Some(&shown("SBIN")), "NSE:SBIN:CNC");
        assert_eq!(button.press.as_deref(), Some("stop:NSE:SBIN:CNC"));
        assert_eq!(
            button.note.as_deref(),
            Some("5 until today's close, 15 with no stop")
        );
        let none = cell(Some(&tcs), "NSE:TCS:MIS");
        assert_eq!((none.press, none.tone), (None, Tone::Down));
        assert_eq!(cell(None, "x"), Cell::default());
    }

    #[test]
    fn quitting_names_each_position_without_a_stop_at_the_broker() {
        assert_eq!(
            check(Ok(answer())).before_quitting(),
            [
                w::QUIT,
                "SBIN at Main: 15 units with no stop",
                "TCS at Main: 8 units with no stop",
                "INFY at Main: the stop on 30 units ends with today's market",
            ]
        );
        let mut covered = answer();
        covered["positions"] = json!([answer()["positions"][0]]);
        assert_eq!(check(Ok(covered)).before_quitting(), [""; 0]);
        assert_eq!(
            check(Err("no".to_owned())).before_quitting(),
            [w::QUIT_NOT_READ]
        );
        assert_eq!(KeptCheck::NotLive.before_quitting(), [""; 0]);
        let mut many = answer();
        many["positions"] = json!(vec![answer()["positions"][1].clone(); 7]);
        let said = check(Ok(many)).before_quitting();
        assert_eq!(said.len(), NAMED + 2);
        assert_eq!(said.last().map(String::as_str), Some("And 2 more."));
    }

    #[test]
    fn a_form_is_read_only_when_it_closes_what_is_open() {
        let (sbin, can) = position("SBIN");
        let read = |stop: &str, target: &str, quantity: &str, can: Keeps| {
            Form {
                stop: stop.to_owned(),
                target: target.to_owned(),
                quantity: quantity.to_owned(),
            }
            .read(&account(), &sbin, can)
        };
        let good = read("780", "1,900.50", "15", can).expect("read");
        assert_eq!(
            good.says(),
            "Sell 15 SBIN when the price falls to ₹780.00 or rises to ₹1,900.50."
        );
        let body: serde_json::Value = serde_json::from_slice(&good.body()).expect("json");
        assert_eq!(
            body,
            json!({"broker": "zerodha", "account_id": "A1", "symbol": "SBIN", "exchange": "NSE",
                "product": "CNC", "action": "SELL", "quantity": 15, "stoploss": "780",
                "target": "1900.5"})
        );
        let fault = |form: Result<Leave, Faults>| form.expect_err("refused");
        assert_eq!(
            fault(read("", "", "15", can)).stop.as_deref(),
            Some(w::NEED_PRICE)
        );
        assert_eq!(
            fault(read("900", "800", "15", can)).stop.as_deref(),
            Some(w::wrong_way(true))
        );
        let one = Keeps { pair: false, ..can };
        assert_eq!(
            fault(read("780", "900", "15", one)).target.as_deref(),
            Some(w::ONE_ONLY)
        );
        assert!(read("780", "", "15", one).is_ok());
        for bad in ["0", "21", "1.5", "", "-2"] {
            let why = fault(read("780", "", bad, can)).quantity;
            assert_eq!(why.as_deref(), Some("Give a whole number from 1 to 20."));
        }
        assert!(fault(read("-3", "x", "15", can)).target.is_some());
        // A short position is bought back, its stop above.
        let (infy, _) = position("INFY");
        let form = Form {
            stop: "1900".to_owned(),
            target: "1500".to_owned(),
            quantity: "30".to_owned(),
        };
        let short = form.read(&account(), &infy, can).expect("read");
        assert_eq!(
            short.says(),
            "Buy 30 INFY when the price rises to ₹1,900.00 or falls to ₹1,500.00."
        );
        assert_eq!(Form::of(&sbin).quantity, "15");
    }

    #[test]
    fn an_answer_is_told_as_the_broker_took_it_and_a_lost_one_is_unknown() {
        let (sbin, can) = position("SBIN");
        let asked = Form {
            stop: "780".to_owned(),
            quantity: "15".to_owned(),
            ..Form::default()
        }
        .read(&account(), &sbin, can)
        .expect("read");
        let told = |status: u16, body: serde_json::Value| {
            read_answer(&asked, status, body.to_string().as_bytes())
        };
        assert_eq!(
            told(
                200,
                json!({"status": "success", "order_id": "G", "quantity": 12, "stoploss": "780",
                    "stoploss_limit": "741", "target": null, "approval": "Approve it."})
            ),
            Some(LeaveAnswer::Left(vec![
                "Your broker keeps it for 12 SBIN.".to_owned(),
                "Once the price reaches ₹780.00, it trades at no less than ₹741.00.".to_owned(),
                "Approve it.".to_owned(),
            ]))
        );
        assert_eq!(
            told(
                501,
                json!({"status": "error", "code": "kept_unsupported", "message": "Not sent. No."})
            ),
            Some(LeaveAnswer::Refused("Not sent. No.".to_owned()))
        );
        assert_eq!(
            told(502, json!({"status": "error", "order_outcome": "unknown"})),
            Some(LeaveAnswer::Unknown)
        );
        assert_eq!(told(500, json!({})), Some(LeaveAnswer::Unknown));
        assert_eq!(told(401, json!({})), None);
    }

    #[test]
    fn one_placed_elsewhere_shows_its_price_and_claims_no_kind() {
        let check = check(Ok(answer()));
        let read = check.of(&account()).expect("read");
        let kept = read.kept.as_ref().expect("asked");
        assert_eq!(wakes(&kept[0]), "Stop ₹380.00, Target ₹450.00");
        assert_eq!(wakes(&kept[1]), "₹800.00");
        assert_eq!(would_wake(&read.waiting[0]), "Stop ₹3,000.00");
    }

    #[test]
    fn a_last_day_reads_as_a_date_however_the_broker_gives_it() {
        for given in [
            "1830153691",
            "1830153691978",
            "1830153691978000",
            "2027-12-30 00:00:00",
            "2027-12-30",
        ] {
            assert_eq!(until(given), "30 Dec 2027", "{given}");
        }
        assert_eq!(until("when cancelled"), "when cancelled");
    }
}
