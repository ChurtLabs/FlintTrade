//! The workflow's orders in options, each picked by its distance from the
//! price and its expiry at the moment it is sent.

use flinttrade_strategy::file::{
    Action, Entry, Expiry, OptionPick, Protection, Right, Side, Size, Step,
};

use super::graph::{Flow, Node};
use super::orders::Order;
use super::position::Possible;
use super::{Read, Reader, Seen, seen, word};
use crate::Mark;
use crate::pine::value::num;

const INDICES: [(&str, &[&str]); 2] = [
    (
        "NSE_INDEX",
        &["NIFTY", "BANKNIFTY", "FINNIFTY", "MIDCPNIFTY", "NIFTYNXT50"],
    ),
    ("BSE_INDEX", &["SENSEX", "BANKEX", "SENSEX50"]),
];
const COMMODITIES: [&str; 11] = [
    "GOLD",
    "GOLDM",
    "SILVER",
    "SILVERM",
    "CRUDEOIL",
    "CRUDEOILM",
    "NATURALGAS",
    "NATGASMINI",
    "COPPER",
    "ZINC",
    "MCXBULLDEX",
];

fn is_option_order(node: &Node) -> bool {
    matches!(node.kind.as_str(), "optionsOrder" | "optionsMultiOrder")
}

/// Whether the workflow's orders are in options that it picks itself.
pub fn trades(flow: &Flow) -> bool {
    flow.nodes.iter().any(is_option_order)
}

/// What an option order is on, by symbol and exchange; `None` for any other
/// node. The name decides before the exchange, as in OpenAlgo.
pub fn underlying(node: &Node) -> Option<Read<(String, String)>> {
    is_option_order(node).then(|| {
        let symbol = word(node, "underlying").ok_or("it does not say what its options are on")?;
        if symbol.contains("{{") {
            return Err("what its options are on comes from outside the workflow".to_owned());
        }
        let symbol = symbol.to_uppercase();
        let named = INDICES
            .iter()
            .find(|(_, names)| names.contains(&symbol.as_str()));
        if let Some((exchange, _)) = named {
            return Ok((symbol, (*exchange).to_owned()));
        }
        if COMMODITIES.contains(&symbol.as_str()) {
            return Err(format!(
                "it trades options on {symbol}; a strategy here chooses options on an index or a share"
            ));
        }
        let exchange = word(node, "exchange").unwrap_or_default().to_uppercase();
        let exchange = match exchange.as_str() {
            "NSE" | "NFO" => "NSE",
            "BSE" | "BFO" => "BSE",
            _ => {
                return Err(format!(
                    "it does not say which exchange lists {symbol}; a strategy here chooses options on an index or a share"
                ));
            }
        };
        Ok((symbol, exchange.to_owned()))
    })
}

/// An option as an order picks it, and the way it trades it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Pick {
    right: Right,
    strikes: i32,
    expiry: Expiry,
    side: Side,
}

impl Pick {
    fn read(leg: &Node) -> Read<Self> {
        let right = word(leg, "optionType").unwrap_or_else(|| "CE".to_owned());
        let right = match right.to_uppercase().as_str() {
            "CE" => Right::Call,
            "PE" => Right::Put,
            _ => {
                return Err(
                    "whether it is a call or a put comes from outside the workflow".to_owned(),
                );
            }
        };
        let side = match word(leg, "action")
            .unwrap_or_default()
            .to_uppercase()
            .as_str()
        {
            "BUY" => Side::Buy,
            "SELL" => Side::Sell,
            _ => return Err("whether it buys or sells comes from outside the workflow".to_owned()),
        };
        let mode = word(leg, "strikeMode").unwrap_or_default();
        if mode.eq_ignore_ascii_case("STRIKE") || mode.is_empty() && leg.data.contains_key("strike")
        {
            return Err("it names one strike; here a strike is counted from the price, such as call(2, \"week\")".to_owned());
        }
        let expiry = word(leg, "expiryType").unwrap_or_else(|| "current_week".to_owned());
        let expiry = match expiry.as_str() {
            _ if word(leg, "expiryDate").is_some() || word(leg, "expiry").is_some() => None,
            "current_week" => Some(Expiry::Week),
            "next_week" => Some(Expiry::NextWeek),
            "current_month" => Some(Expiry::Month),
            "next_month" => Some(Expiry::NextMonth),
            _ => None,
        };
        let expiry = expiry.ok_or("it names one expiry day; here an expiry is this week's or next week's, or this month's or next month's")?;
        let offset =
            word(leg, "offset").ok_or("it does not say how far its strike is from the price")?;
        Ok(Self {
            right,
            strikes: strikes(&offset)?,
            expiry,
            side,
        })
    }

    /// Whether the two may be one contract, which OpenAlgo's account holds
    /// as one position.
    fn undoes(&self, other: &Self) -> bool {
        self.side != other.side
            && (self.right, self.strikes, self.expiry) == (other.right, other.strikes, other.expiry)
    }

    /// `buy ATM CE`.
    fn name(&self) -> String {
        let strike = match self.strikes {
            0 => "ATM".to_owned(),
            out @ 1.. => format!("OTM{out}"),
            within => format!("ITM{}", -within),
        };
        let right = match self.right {
            Right::Call => "CE",
            Right::Put => "PE",
        };
        format!("{} {strike} {right}", self.side.code())
    }
}

/// `ATM`, `ITM3` or `OTM2`, out of the money counted from zero.
fn strikes(offset: &str) -> Read<i32> {
    let offset = offset.to_uppercase();
    let count = |from: &str| from.parse().ok().filter(|count| (1..=50).contains(count));
    let found = match offset.as_str() {
        "ATM" => Some(0),
        _ => match offset.split_at_checked(3) {
            Some(("OTM", count_)) => count(count_),
            Some(("ITM", count_)) => count(count_).map(|count: i32| -count),
            _ => None,
        },
    };
    found.ok_or(format!("OpenAlgo does not know the strike {offset:?}"))
}

/// The orders a node sends, each with the fields of a single one.
fn legs(node: &Node) -> Read<Vec<Node>> {
    if node.kind == "optionsOrder" {
        return Ok(vec![node.clone()]);
    }
    let with = |more: &[(&str, &str)]| {
        let mut leg = node.clone();
        leg.data.entry("action").or_insert_with(|| "SELL".into());
        for (key, value) in more {
            leg.data.insert((*key).to_owned(), (*value).into());
        }
        leg
    };
    let both = |offset: &str| {
        vec![
            with(&[("offset", offset), ("optionType", "CE")]),
            with(&[("offset", offset), ("optionType", "PE")]),
        ]
    };
    let strategy = word(node, "strategy").unwrap_or_else(|| "custom".to_owned());
    let mut legs = match strategy.as_str() {
        "straddle" => both("ATM"),
        "strangle" => both(&word(node, "strangleWidth").unwrap_or_else(|| "OTM2".to_owned())),
        "custom" => {
            let own = node.data.get("legs").and_then(|legs| legs.as_array());
            let own = own.filter(|legs| !legs.is_empty());
            let own = own.ok_or("it has no legs")?;
            let mut read = Vec::new();
            for leg in own {
                let leg = leg.as_object().ok_or("one of its legs can't be read")?;
                let mut merged = node.clone();
                merged.data.remove("action");
                merged.data.remove("quantity");
                if leg.contains_key("expiryType") {
                    merged.data.remove("expiryDate");
                }
                for (key, value) in leg {
                    let key = if key == "pricetype" { "priceType" } else { key };
                    merged.data.insert(key.to_owned(), value.clone());
                }
                read.push(merged);
            }
            read
        }
        _ => {
            return Err(format!(
                "OpenAlgo does not say which strikes its {strategy} uses; write its legs out as a custom one there"
            ));
        }
    };
    // OpenAlgo buys before it sells.
    legs.sort_by_key(|leg| !word(leg, "action").is_some_and(|own| own.eq_ignore_ascii_case("BUY")));
    Ok(legs)
}

impl Reader<'_> {
    /// A question about a position in a workflow that picks its options.
    pub(super) fn asks_about_options(&mut self, node: &Node) -> Read<()> {
        let condition = word(node, "condition").unwrap_or_default();
        if node.kind == "positionCheck" && condition.starts_with("quantity") {
            return Err("it asks how much is held of the index or share itself, and the workflow trades options on it".to_owned());
        }
        let note = "OpenAlgo looks for a position in the index or share itself; here it asks about the options that the strategy has open";
        let at = self.flow.nodes.iter().position(|own| own.id == node.id);
        if let Some(at) = at {
            self.mark(at, Mark::Changed, Some(note));
        }
        Ok(())
    }

    /// An order in options that it picks as it is sent.
    pub(super) fn choose(&mut self, at: usize) -> Read<Vec<Step>> {
        let node = self.node(at);
        let others = self.flow.nodes.iter().filter(|node| {
            matches!(
                node.kind.as_str(),
                "placeOrder" | "smartOrder" | "splitOrder" | "basketOrder"
            )
        });
        if others.count() > 0 {
            return Err("the workflow also trades something else; make one strategy here for its options and one for the rest".to_owned());
        }
        let on = underlying(node).ok_or("it is not an order in options")??;
        if self.traded.as_ref() != Some(&on) {
            return Err(format!(
                "its options are on {}, while another order's are not; make one strategy here for each",
                on.0
            ));
        }
        self.check_product(node)?;
        if self.product.as_deref() == Some("CNC") {
            return Err("an option can't be held as delivery".to_owned());
        }
        let legs = legs(node)?;
        let mut picks = Vec::new();
        for leg in &legs {
            self.check_product(leg)?;
            picks.push((Pick::read(leg)?, self.order_fields(leg)?));
        }
        let all = self.flow.nodes.iter().filter(|node| is_option_order(node));
        let all: Vec<Pick> = all
            .filter_map(|node| self::legs(node).ok())
            .flatten()
            .filter_map(|leg| Pick::read(&leg).ok())
            .collect();
        if picks
            .iter()
            .any(|(pick, _)| all.iter().any(|other| pick.undoes(other)))
        {
            return Err("another order trades the same option the other way, and OpenAlgo's account nets the two; close it here with close_position and its name".to_owned());
        }
        let held = self.reach.within(&self.limits);
        if held.long || held.short {
            self.mark(at, Mark::Changed, Some("while its option is open it does not trade again; OpenAlgo would open one more on every run"));
        }
        let is_monthly = |pick: &Pick| matches!(pick.expiry, Expiry::Month | Expiry::NextMonth);
        if picks.iter().any(|(pick, _)| is_monthly(pick)) {
            self.mark(at, Mark::Changed, Some("after a month's last expiry, this month's option is the next month's here; OpenAlgo finds none until the month ends"));
        }
        let steps = picks
            .into_iter()
            .map(|(pick, order)| self.leg(pick, order))
            .collect();
        // The strategy counts every open option's units together.
        self.note_sent(at, |_| Some(Possible::signs(false, false, true)))?;
        Ok(steps)
    }

    fn leg(&mut self, pick: Pick, order: Order) -> Step {
        let name = pick.name();
        let (mut own, mut count) = (name.clone(), 2);
        while self
            .entries
            .iter()
            .any(|(path, known, ..)| *known == own && seen(path, &self.path) != Seen::Never)
        {
            own = format!("{name} {count}");
            count += 1;
        }
        self.entries.push((
            self.path.clone(),
            own.clone(),
            pick.side,
            order.units.clone(),
        ));
        Action::Enter(Box::new(Entry {
            side: pick.side,
            size: Size::Lots(order.units),
            limit: order.limit,
            trigger: order.trigger,
            id: Some(own),
            group: None,
            option: Some(OptionPick {
                right: pick.right,
                strikes: num(f64::from(pick.strikes)),
                expiry: pick.expiry,
            }),
            protection: Protection::default(),
        }))
        .into()
    }
}
