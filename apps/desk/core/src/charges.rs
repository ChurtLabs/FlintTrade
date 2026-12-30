//! What orders not sent yet will cost, as the ticket and the basket show it.
//!
//! The engine works it out ([`flinttrade_view::charges`]). Here is what it
//! is asked ([`question`]), when it is asked again ([`Estimate`]) and what
//! its answer says on the screen ([`Shown`]). It holds no order back.

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::tick::{TickRounding, round_to_tick};
use flinttrade_core::{codes::Mode, codes::Side};
use flinttrade_view::charges::{
    AccountBrokerage, BrokerageFrom, BrokerageInUse, BrokeragePrice, ChargeAnswer, ChargeEstimate,
    ChargeLeg, ChargeQuestion, MOST_LEGS, PRACTICE, SegmentBrokerage,
};
use flinttrade_view::evaluation::day_words;
use flinttrade_view::words::charges as w;
use flinttrade_view::{en_in, words::desk};

use crate::engine::client::AccountId;
use crate::live::prices::LivePrices;
use crate::order_gate::{self, DeskOrder};
use crate::practice_order::Ticket;

/// The name the engine's charge routes know `account` by.
#[must_use]
pub fn selector(account: &AccountId) -> String {
    format!("{}:{}", account.adapter, account.account)
}

/// What to ask of `orders` in `mode`, and the tickets they make at the live
/// prices of `now`: at their limits, or at the last price. `None` with
/// nothing to ask: no mode, no account in Live, or an order with no price.
#[must_use]
pub fn question(
    live: &LivePrices,
    orders: &[DeskOrder],
    mode: Option<Mode>,
    account: Option<&AccountId>,
    now: IstDateTime,
) -> Option<(ChargeQuestion, Vec<Ticket>)> {
    let (to, account) = match mode? {
        Mode::Practice => (PRACTICE.to_owned(), None),
        Mode::Live => (selector(account?), account),
    };
    if orders.is_empty() || orders.len() > MOST_LEGS {
        return None;
    }
    let tickets = orders
        .iter()
        .map(|order| {
            // An order at the market fills near the last price, not at its
            // limit past the best one.
            let order = order.clone().at_market(false);
            order_gate::live_ticket_of(live, &order, account, now).ok()
        })
        .collect::<Option<Vec<_>>>()?;
    let legs = tickets.iter().map(leg).collect();
    Some((ChargeQuestion { account: to, legs }, tickets))
}

fn leg(ticket: &Ticket) -> ChargeLeg {
    ChargeLeg {
        symbol: ticket.symbol.clone(),
        exchange: ticket.exchange.to_owned(),
        product: ticket.product.code().to_owned(),
        side: ticket.side,
        quantity: ticket.quantity(),
        price: ticket.price,
        lot_size: Some(u64::from(ticket.lot_size)),
    }
}

/// Whether `a` and `b` ask of the same orders, at whatever prices.
fn same_orders(a: &ChargeQuestion, b: &ChargeQuestion) -> bool {
    a.account == b.account
        && a.legs.len() == b.legs.len()
        && a.legs.iter().zip(&b.legs).all(|(a, b)| {
            ChargeLeg {
                price: b.price,
                ..a.clone()
            } == *b
        })
}

/// The last answer, and what was last asked. As prices move, the answer of a
/// moment ago stays until the next comes; as soon as the orders are others
/// it goes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Estimate {
    asked: Option<ChargeQuestion>,
    known: Option<(ChargeQuestion, Result<ChargeAnswer, String>)>,
}

impl Estimate {
    /// Drops an answer that is not about `wanted`'s orders; whether it did.
    pub fn follow(&mut self, wanted: Option<&ChargeQuestion>) -> bool {
        let kept = self
            .known
            .as_ref()
            .is_some_and(|(of, _)| wanted.is_some_and(|wanted| same_orders(of, wanted)));
        if wanted.is_none() {
            self.asked = None;
        }
        !kept && self.known.take().is_some()
    }

    /// `wanted`, when it was not the last thing asked.
    pub fn next(&mut self, wanted: Option<&ChargeQuestion>) -> Option<ChargeQuestion> {
        let wanted = wanted.filter(|wanted| self.asked.as_ref() != Some(*wanted))?;
        self.asked = Some(wanted.clone());
        Some(wanted.clone())
    }

    /// Takes the engine's answer to `of`, or its words when it gave none.
    pub fn take(&mut self, of: ChargeQuestion, answer: Result<ChargeAnswer, String>) {
        self.known = Some((of, answer));
    }

    /// The last answer, as `tickets` stand now, or that it is on its way.
    #[must_use]
    pub fn shown(&self, tickets: &[Ticket]) -> Shown {
        self.known
            .as_ref()
            .map_or_else(Shown::waiting, |(of, answer)| {
                Shown::of(of, answer, tickets)
            })
    }
}

/// The charges as a screen shows them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Shown {
    /// The total: `₹26.10`, or that it is not known.
    pub total: String,
    /// What it is made of: `Brokerage ₹20.00 · GST ₹3.61`. Empty when there
    /// is no estimate.
    pub parts: String,
    /// The price at which one order gives back what it costs, on the
    /// contract's price step.
    pub break_even: Option<String>,
    /// What to know about it: what is left out, whose brokerage it is, or
    /// why there is no estimate.
    pub notes: Vec<String>,
}

impl Shown {
    /// `answer` to `asked`, for `tickets`: the same orders at the prices of
    /// now.
    #[must_use]
    pub fn of(
        asked: &ChargeQuestion,
        answer: &Result<ChargeAnswer, String>,
        tickets: &[Ticket],
    ) -> Self {
        let answer = match answer {
            Ok(answer) => answer,
            Err(why) => return Self::unknown([why.clone()]),
        };
        if answer.legs.is_empty() || answer.legs.len() != tickets.len() {
            return Self::unknown([]);
        }
        let Some(total) = answer.total else {
            return Self::unknown(answer.legs.iter().filter_map(|leg| leg.reason.clone()));
        };
        let estimates: Vec<&ChargeEstimate> = answer
            .legs
            .iter()
            .filter_map(|leg| leg.estimate.as_ref())
            .collect();
        let break_even = match (estimates.as_slice(), tickets) {
            // The price may have moved since it was asked, and the break-even
            // moves with it: what an order costs hardly changes.
            ([one], [ticket]) => one
                .break_even
                .zip(asked.legs.first())
                .map(|(at, leg)| break_even(at + ticket.price - leg.price, ticket)),
            _ => None,
        };
        let practice = estimates
            .iter()
            .any(|e| e.brokerage_from == Some(BrokerageFrom::Practice));
        let own = estimates
            .iter()
            .any(|e| e.brokerage_from == Some(BrokerageFrom::Own));
        let left_out = estimates.iter().flat_map(|e| {
            // What only the way out costs matters where the break-even shows.
            let way_out = break_even.iter().flat_map(|_| &e.break_even_left_out);
            e.left_out
                .iter()
                .chain(way_out)
                .map(|left| left.message.clone())
        });
        let said = [
            practice.then(|| w::PRACTICE_BROKERAGE.to_owned()),
            own.then(|| w::OWN_BROKERAGE.to_owned()),
        ];
        Self {
            total: en_in::rupees(total, 2),
            parts: parts(&estimates),
            notes: once_each(said.into_iter().flatten().chain(left_out)),
            break_even,
        }
    }

    fn unknown(why: impl IntoIterator<Item = String>) -> Self {
        Self {
            total: w::NOT_KNOWN.to_owned(),
            notes: once_each(why),
            ..Self::default()
        }
    }

    /// Shown while the engine has not answered.
    #[must_use]
    pub fn waiting() -> Self {
        Self {
            total: desk::NO_VALUE.to_owned(),
            ..Self::default()
        }
    }
}

/// A brokerage in words: `₹20.00 an order or 0.05% of its value, the lower`.
#[must_use]
pub fn rate_words(rate: &BrokeragePrice) -> String {
    let rupees = |amount| en_in::rupees(amount, 2);
    let flat = rate.flat.map(|flat| w::an_order(&rupees(flat)));
    let share = rate
        .pct
        .map(|pct| w::of_value(&format!("{}%", pct.normalize())));
    let order = match (flat, share) {
        (Some(flat), Some(share)) => Some(w::the_lower(&flat, &share)),
        (one, other) => one.or(other),
    };
    let order = match (order, rate.minimum) {
        (Some(order), Some(least)) if !least.is_zero() => Some(w::at_least(&order, &rupees(least))),
        (order, _) => order,
    };
    let lot = rate.per_lot.map(|lot| w::a_lot(&rupees(lot)));
    let nothing = [rate.flat, rate.pct, rate.minimum, rate.per_lot]
        .into_iter()
        .flatten()
        .all(|part| part.is_zero());
    match (order, lot) {
        _ if nothing => w::FREE.to_owned(),
        (Some(order), Some(lot)) => w::plus(&order, &lot),
        (one, other) => one.or(other).unwrap_or_default(),
    }
}

/// One kind of trade's brokerage at `broker`: the rate in use, and whose it
/// is.
#[must_use]
pub fn segment_words(row: &SegmentBrokerage, broker: &str) -> (String, String) {
    let published = row.broker.as_ref();
    match (row.in_use, &row.own, published) {
        (BrokerageInUse::Own, Some(own), Some(theirs)) => (
            rate_words(own),
            w::broker_publishes(broker, &rate_words(&theirs.price)),
        ),
        (BrokerageInUse::Own, Some(own), None) => (rate_words(own), w::YOURS.to_owned()),
        (BrokerageInUse::Broker, _, Some(theirs)) => {
            let from = w::published(broker, &day_words(&theirs.read_on));
            (rate_words(&theirs.price), from)
        }
        _ => (w::UNKNOWN.to_owned(), w::UNKNOWN_DETAIL.to_owned()),
    }
}

/// What to know about the broker's rates in use, each thing once with the
/// kinds of trade it is about.
#[must_use]
pub fn rate_notes(known: &AccountBrokerage) -> Vec<String> {
    let mut notes: Vec<(&str, Vec<&str>)> = Vec::new();
    for row in &known.segments {
        let note = match (&row.broker, row.in_use) {
            (Some(rate), BrokerageInUse::Broker) if !rate.note.is_empty() => rate.note.as_str(),
            _ => continue,
        };
        match notes.iter_mut().find(|(kept, _)| *kept == note) {
            Some((_, names)) => names.push(&row.name),
            None => notes.push((note, vec![&row.name])),
        }
    }
    notes
        .into_iter()
        .map(|(note, names)| {
            if names.len() == known.segments.len() {
                note.to_owned()
            } else {
                format!("{}: {note}", names.join("; "))
            }
        })
        .collect()
}

/// A rate as it is typed, a box for each part.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TypedRate {
    /// Rupees an order.
    pub flat: String,
    /// A percentage of its value.
    pub pct: String,
    /// The least taken.
    pub minimum: String,
    /// Rupees a lot.
    pub per_lot: String,
}

impl TypedRate {
    /// The boxes holding `rate`, or empty.
    #[must_use]
    pub fn of(rate: Option<&BrokeragePrice>) -> Self {
        let text = |part: Option<Decimal>| part.map(|p| p.normalize().to_string());
        let text = |part| text(part).unwrap_or_default();
        rate.map_or_else(Self::default, |rate| Self {
            flat: text(rate.flat),
            pct: text(rate.pct),
            minimum: text(rate.minimum),
            per_lot: text(rate.per_lot),
        })
    }

    /// Whether there is a rate to send.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        [&self.flat, &self.pct, &self.per_lot]
            .iter()
            .all(|text| text.trim().is_empty())
    }

    /// What the engine is sent to keep it. The engine checks each part and
    /// says what is wrong.
    #[must_use]
    pub fn body(&self, account: &str, segment: &str) -> Vec<u8> {
        serde_json::json!({
            "account": account,
            "segment": segment,
            "flat": self.flat.trim(),
            "pct": self.pct.trim(),
            "minimum": self.minimum.trim(),
            "per_lot": self.per_lot.trim(),
        })
        .to_string()
        .into_bytes()
    }
}

fn once_each(all: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut kept: Vec<String> = Vec::new();
    for one in all {
        if !kept.contains(&one) {
            kept.push(one);
        }
    }
    kept
}

/// Each charge summed over the orders, in the engine's order.
fn parts(estimates: &[&ChargeEstimate]) -> String {
    let mut sums: Vec<(&str, &str, Decimal)> = Vec::new();
    for charge in estimates.iter().flat_map(|e| &e.charges) {
        // By name: one basket can pay two exchanges.
        match sums.iter_mut().find(|(_, name, _)| *name == charge.name) {
            Some((_, _, sum)) => *sum += charge.amount,
            None => sums.push((&charge.code, &charge.name, charge.amount)),
        }
    }
    sums.iter()
        .map(|(_, name, sum)| format!("{name} {}", en_in::rupees(*sum, 2)))
        .collect::<Vec<_>>()
        .join(" · ")
}

/// The first price a contract can trade at that gives the charges back: up
/// for an order that bought, down for one that sold.
fn break_even(at: Decimal, ticket: &Ticket) -> String {
    let way = match ticket.side {
        Side::Buy => TickRounding::Up,
        Side::Sell => TickRounding::Down,
    };
    let on_step = ticket
        .price_step
        .and_then(|step| round_to_tick(at, step, way).ok());
    let at = on_step.unwrap_or(at);
    let places = if ticket
        .price_step
        .is_some_and(|step| step.normalize().scale() > 2)
    {
        4
    } else {
        2
    };
    en_in::rupees(at, places)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instrument::Instrument;
    use crate::live::book::{IdBook, testing::engine_answer};
    use crate::live::source::Stage;
    use crate::order_gate::{Intent, Source};
    use flinttrade_view::engine::PriceQuote;

    fn at(second: u8) -> IstDateTime {
        let time = time::Time::from_hms(10, 20, second).expect("time");
        IstDateTime::new(time::macros::date!(2026 - 12 - 15), time)
    }

    fn live(last: &str) -> LivePrices {
        let mut live = LivePrices::default();
        live.set_book(IdBook::from_engine(&engine_answer()));
        live.set_stage(Stage::Streaming);
        live.apply(
            &PriceQuote {
                instrument: "NFO:50112".to_owned(),
                detail: Some("last".to_owned()),
                snapshot: true,
                last_price: Some(last.parse().expect("price")),
                last_quantity: None,
                last_traded_at: Some(at(1)),
                previous_close: None,
                volume: None,
                open_interest: None,
                greeks: None,
                depth: Vec::new(),
            },
            at(1),
        );
        live
    }

    fn buy(lots: u32) -> DeskOrder {
        DeskOrder::new(
            Intent::Trade {
                instrument: Instrument::nifty_call(26_000),
                side: Side::Buy,
                lots,
            },
            Source::Button,
        )
    }

    fn asked(order: &DeskOrder, last: &str) -> (ChargeQuestion, Vec<Ticket>) {
        question(
            &live(last),
            std::slice::from_ref(order),
            Some(Mode::Practice),
            None,
            at(2),
        )
        .expect("a question")
    }

    fn answer(text: &str) -> Result<ChargeAnswer, String> {
        Ok(serde_json::from_str(text).expect("reads"))
    }

    #[test]
    fn an_order_is_asked_at_the_last_price_in_units() {
        let order = buy(2).at_market(true);
        let (question, _) = asked(&order, "181.10");
        assert_eq!(question.account, "practice");
        let [leg] = question.legs.as_slice() else {
            panic!("one leg")
        };
        assert_eq!(
            (leg.symbol.as_str(), leg.quantity),
            ("NIFTY22DEC2626000CE", 130)
        );
        assert_eq!(
            (leg.exchange.as_str(), leg.product.as_str()),
            ("NFO", "MIS")
        );
        assert_eq!(
            (leg.price, leg.lot_size),
            ("181.10".parse().expect("price"), Some(65))
        );
    }

    #[test]
    fn live_asks_for_its_account_at_the_typed_limit_and_nothing_without_one() {
        let id = AccountId {
            adapter: "upstox".to_owned(),
            account: "main".to_owned(),
        };
        let order = buy(1).at_limit("170.05".parse().ok());
        let ask = |mode, account| {
            question(
                &live("181.10"),
                std::slice::from_ref(&order),
                mode,
                account,
                at(2),
            )
        };
        let (asked, _) = ask(Some(Mode::Live), Some(&id)).expect("a question");
        assert_eq!(asked.account, "upstox:main");
        assert_eq!(asked.legs[0].price, "170.05".parse().expect("price"));
        assert_eq!(ask(Some(Mode::Live), None), None);
        assert_eq!(ask(None, Some(&id)), None);
        assert_eq!(
            question(&live("181.10"), &[], Some(Mode::Practice), None, at(2)),
            None
        );
    }

    #[test]
    fn an_answer_stays_while_the_price_moves_and_goes_with_its_orders() {
        let mut estimate = Estimate::default();
        let (first, _) = asked(&buy(1), "181.10");
        assert_eq!(estimate.next(Some(&first)), Some(first.clone()));
        assert_eq!(estimate.next(Some(&first)), None, "asked once");
        estimate.take(first.clone(), Err("No.".to_owned()));

        let (moved, _) = asked(&buy(1), "182.00");
        assert!(!estimate.follow(Some(&moved)));
        assert_ne!(estimate.shown(&[]), Shown::waiting());
        assert_eq!(estimate.next(Some(&moved)), Some(moved));

        let (more, _) = asked(&buy(2), "182.00");
        assert!(estimate.follow(Some(&more)));
        assert_eq!(estimate.shown(&[]), Shown::waiting());

        // Gone and back: it is asked again.
        assert_eq!(estimate.next(Some(&more)), Some(more.clone()));
        estimate.follow(None);
        assert_eq!(estimate.next(Some(&more)), Some(more));
    }

    #[test]
    fn an_estimate_shows_its_parts_and_a_break_even_that_can_trade() {
        let told = answer(
            r#"{"legs":[{"estimate":{"charges":[{"code":"brokerage","name":"Brokerage","amount":"20"},
            {"code":"gst","name":"GST","amount":"3.61"}],"total":"23.61","brokerage_from":"own",
            "left_out":[],"break_even":"181.71","break_even_left_out":
            [{"code":"demat_sale","message":"Left out."}]},"reason":null}],"total":"23.61"}"#,
        );
        let (of, mut tickets) = asked(&buy(1), "181.10");
        tickets[0].price_step = "0.05".parse().ok();
        let shown = Shown::of(&of, &told, &tickets);
        assert_eq!(shown.total, "₹23.61");
        assert_eq!(shown.parts, "Brokerage ₹20.00 · GST ₹3.61");
        assert_eq!(shown.break_even.as_deref(), Some("₹181.75"));
        assert_eq!(shown.notes, [w::OWN_BROKERAGE, "Left out."]);
        tickets[0].side = Side::Sell;
        let sold = Shown::of(&of, &told, &tickets);
        assert_eq!(sold.break_even.as_deref(), Some("₹181.70"));
        tickets[0].price_step = "0.0025".parse().ok();
        let currency = Shown::of(&of, &told, &tickets);
        assert_eq!(currency.break_even.as_deref(), Some("₹181.7100"));
        tickets[0].price_step = "0.05".parse().ok();
        // The price moved on before the next answer: it is never behind it.
        tickets[0].side = Side::Buy;
        tickets[0].price += Decimal::TEN;
        let moved = Shown::of(&of, &told, &tickets);
        assert_eq!(moved.break_even.as_deref(), Some("₹191.75"));
    }

    #[test]
    fn orders_together_sum_each_charge_and_say_each_thing_once() {
        let leg = r#"{"estimate":{"charges":[{"code":"gst","name":"GST","amount":"1.25"}],
            "total":"1.25","brokerage_from":"practice","left_out":
            [{"code":"mtf_interest","message":"Interest."}],"break_even":"9",
            "break_even_left_out":[{"code":"demat_sale","message":"Demat."}]},"reason":null}"#;
        let (of, ticket) = asked(&buy(1), "181.10");
        let two = [ticket[0].clone(), ticket[0].clone()];
        let shown = Shown::of(
            &of,
            &answer(&format!(r#"{{"legs":[{leg},{leg}],"total":"2.50"}}"#)),
            &two,
        );
        assert_eq!(
            (shown.total.as_str(), shown.parts.as_str()),
            ("₹2.50", "GST ₹2.50")
        );
        assert_eq!(shown.break_even, None);
        assert_eq!(shown.notes, [w::PRACTICE_BROKERAGE, "Interest."]);
    }

    fn rate(parts: [Option<&str>; 4]) -> BrokeragePrice {
        let [flat, pct, minimum, per_lot] = parts.map(|part| part.and_then(|p| p.parse().ok()));
        BrokeragePrice {
            flat,
            pct,
            minimum,
            per_lot,
        }
    }

    #[test]
    fn a_rate_reads_as_it_is_charged() {
        for (parts, words) in [
            ([Some("20"), None, None, None], "₹20.00 an order"),
            ([Some("0"), None, None, None], "Free"),
            ([None, Some("0.050"), None, None], "0.05% of its value"),
            (
                [Some("20"), Some("0.1"), Some("5"), None],
                "₹20.00 an order or 0.1% of its value, the lower, at least ₹5.00",
            ),
            ([None, None, None, Some("10")], "₹10.00 a lot"),
            (
                [Some("0"), None, None, Some("10")],
                "₹0.00 an order, plus ₹10.00 a lot",
            ),
        ] {
            assert_eq!(rate_words(&rate(parts)), words);
        }
    }

    #[test]
    fn each_kind_of_trade_says_whose_rate_is_used() {
        let row = |in_use: &str, own: &str, broker: &str| -> SegmentBrokerage {
            serde_json::from_str(&format!(
                r#"{{"segment":"equity_options","name":"Options","in_use":"{in_use}",
                "own":{own},"broker":{broker}}}"#
            ))
            .expect("reads")
        };
        let ten = r#"{"flat":"10","pct":null,"minimum":null,"per_lot":null}"#;
        let twenty = r#"{"flat":"20","pct":null,"minimum":null,"per_lot":null,
            "source":"https://upstox.com/","read_on":"2026-12-29","note":""}"#;
        let said = |row: &SegmentBrokerage| segment_words(row, "Upstox");
        let (rate, whose) = said(&row("broker", "null", twenty));
        assert_eq!(rate, "₹20.00 an order");
        assert!(
            whose.starts_with("Upstox's own price list, read on 29 Dec"),
            "{whose}"
        );
        assert_eq!(
            said(&row("own", ten, twenty)),
            (
                "₹10.00 an order".to_owned(),
                "Yours. Upstox publishes ₹20.00 an order".to_owned()
            )
        );
        assert_eq!(said(&row("own", ten, "null")).1, w::YOURS);
        assert_eq!(said(&row("unknown", "null", "null")).0, w::UNKNOWN);
    }

    #[test]
    fn a_note_is_said_once_for_all_it_is_about() {
        let row = |name: &str, in_use: &str, note: &str| {
            serde_json::json!({"segment": name, "name": name, "in_use": in_use, "own": null,
                "broker": {"flat": "20", "pct": null, "minimum": null, "per_lot": null,
                "source": "", "read_on": "2026-12-29", "note": note}})
        };
        let known = |rows: Vec<serde_json::Value>| -> AccountBrokerage {
            serde_json::from_value(serde_json::json!({
                "account": "upstox:main", "broker": "Upstox", "segments": rows}))
            .expect("reads")
        };
        let some = known(vec![
            row("Futures", "broker", "Until March."),
            row("Options", "broker", "Until March."),
            row("Shares", "own", "Not in use."),
        ]);
        assert_eq!(rate_notes(&some), ["Futures; Options: Until March."]);
        let all = known(vec![row("Futures", "broker", "Until March.")]);
        assert_eq!(rate_notes(&all), ["Until March."]);
    }

    #[test]
    fn a_typed_rate_is_sent_as_typed_and_waits_for_a_price() {
        let mut typed = TypedRate::of(Some(&rate([Some("20.00"), Some("0.050"), None, None])));
        assert_eq!((typed.flat.as_str(), typed.pct.as_str()), ("20", "0.05"));
        let sent: serde_json::Value =
            serde_json::from_slice(&typed.body("upstox:main", "equity_options")).expect("json");
        assert_eq!(sent["account"], "upstox:main");
        assert_eq!(
            (&sent["pct"], &sent["minimum"]),
            (&"0.05".into(), &"".into())
        );
        typed = TypedRate {
            minimum: "5".to_owned(),
            ..TypedRate::default()
        };
        assert!(typed.is_empty(), "a least alone is no rate");
    }

    #[test]
    fn what_is_not_known_is_said_and_never_a_zero() {
        let (of, tickets) = asked(&buy(1), "181.10");
        let none = answer(r#"{"legs":[{"estimate":null,"reason":"Not yet."}],"total":null}"#);
        for (answer, why) in [
            (none, vec!["Not yet."]),
            (Err("Refused.".to_owned()), vec!["Refused."]),
            (answer(r#"{"legs":[],"total":"0"}"#), vec![]),
        ] {
            let shown = Shown::of(&of, &answer, &tickets);
            assert_eq!(shown.total, w::NOT_KNOWN);
            assert_eq!(shown.notes, why);
            assert!(shown.parts.is_empty() && shown.break_even.is_none());
        }
    }
}
