//! The Watchlists widget's figures and choices, worded: a row per symbol
//! with its last price, change and change %, the Add symbol menu's
//! choices, and what a widget saved. Nothing here draws, and no price is
//! made up: a symbol without a quote shows dashes.

use flinttrade_core::codes::OptionKind;
use flinttrade_view::words::desk;
use serde_json::Value;

use crate::feed::STRIKE_STEP;
use crate::instrument::Instrument;
use crate::quotes::Quote;
use crate::share_find::Found;
use crate::watchlist::{MAX_ITEMS, Watchlist};

/// How many strikes either side of the money the Add symbol menu offers.
pub const STRIKES_EACH_SIDE: i64 = 2;

/// The list a widget saved, if any.
#[must_use]
pub fn saved_list(saved: Option<&Value>) -> Option<u32> {
    saved
        .and_then(|v| v.get("list"))
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
}

/// The options the Add symbol menu offers: calls and puts at the money and
/// [`STRIKES_EACH_SIDE`] strikes either side of it.
#[must_use]
pub fn option_choices(atm: f64) -> Vec<Instrument> {
    #[allow(clippy::cast_possible_truncation)]
    let step_size = STRIKE_STEP as i64;
    #[allow(clippy::cast_possible_truncation)]
    let atm = (atm / STRIKE_STEP).round() as i64 * step_size;
    (-STRIKES_EACH_SIDE..=STRIKES_EACH_SIDE)
        .filter_map(|step| u32::try_from(atm + step * step_size).ok())
        .filter(|&strike| strike > 0)
        .flat_map(|strike| {
            [
                Instrument::option(OptionKind::Call, strike),
                Instrument::option(OptionKind::Put, strike),
            ]
        })
        .collect()
}

/// An instrument as a screen names it in a press: its saved form, as
/// text. [`from_key`] reads it back.
#[must_use]
pub fn key(instrument: Instrument) -> String {
    serde_json::to_string(&instrument).unwrap_or_default()
}

/// The instrument a screen's press names, if it names one the market has.
#[must_use]
pub fn from_key(key: &str) -> Option<Instrument> {
    serde_json::from_str::<Instrument>(key)
        .ok()
        .filter(|i| i.known())
}

/// One choice of a menu: the symbol, its label, and whether it can be
/// chosen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    /// The symbol.
    pub instrument: Instrument,
    /// What the menu shows.
    pub label: String,
    /// It can be chosen: not on the list already.
    pub enabled: bool,
}

/// One heading of the Add symbol menu and its choices.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChoiceGroup {
    /// The heading.
    pub heading: &'static str,
    /// The choices under it.
    pub choices: Vec<Choice>,
}

/// The Add symbol menu for `list`: the future and the options around the
/// money at `atm`, those on the list already greyed. Shares are found by
/// typing ([`found_choices`]).
#[must_use]
pub fn add_choices(list: &Watchlist, atm: f64) -> Vec<ChoiceGroup> {
    let choice = |instrument: Instrument, label: String| Choice {
        instrument,
        label,
        enabled: !list.items.contains(&instrument),
    };
    vec![
        ChoiceGroup {
            heading: desk::FUTURE,
            choices: vec![choice(Instrument::Future, Instrument::Future.symbol())],
        },
        ChoiceGroup {
            heading: desk::OPTIONS,
            choices: option_choices(atm)
                .into_iter()
                .map(|o| choice(o, o.symbol()))
                .collect(),
        },
    ]
}

/// The shares a search found, as choices for `list`: each one's code and
/// company, those on the list already greyed.
#[must_use]
pub fn found_choices(list: &Watchlist, found: &[Found]) -> Vec<Choice> {
    found
        .iter()
        .map(|f| {
            let instrument = Instrument::Share(f.share);
            Choice {
                instrument,
                label: if f.company.is_empty() {
                    f.share.label()
                } else {
                    format!("{}  {}", f.share.label(), f.company)
                },
                enabled: !list.items.contains(&instrument),
            }
        })
        .collect()
}

/// Whether `list` can take another symbol.
#[must_use]
pub fn has_room(list: &Watchlist) -> bool {
    list.items.len() < MAX_ITEMS
}

/// One symbol's row, worded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// The symbol.
    pub instrument: Instrument,
    /// Its short name: `24,000 CE`, `AMBER`.
    pub symbol: String,
    /// Its longer name, under the short one.
    pub name: String,
    /// The last price, or a dash without a quote.
    pub last: String,
    /// The change from the previous close, signed, or a dash.
    pub change: String,
    /// The change in percent, signed, or a dash.
    pub change_pct: String,
    /// The day is up (`Some(true)`), down, or flat or unknown.
    pub up: Option<bool>,
    /// It has a quote at all.
    pub priced: bool,
}

/// The row for `instrument` at `quote`: dashes without one. `company` is
/// shown under a share's code; without it the exchange is.
#[must_use]
pub fn row(instrument: Instrument, company: Option<&str>, quote: Option<Quote>) -> Row {
    let text =
        |f: fn(&Quote) -> String| quote.as_ref().map_or_else(|| desk::NO_VALUE.to_owned(), f);
    Row {
        instrument,
        symbol: instrument.short(),
        name: match (company, instrument.as_share()) {
            (Some(company), _) => company.to_owned(),
            (None, Some(share)) => share.exchange.code().to_owned(),
            (None, None) => instrument.symbol(),
        },
        last: text(Quote::last_text),
        change: text(Quote::change_text),
        change_pct: text(Quote::change_pct_text),
        up: quote.as_ref().and_then(Quote::up),
        priced: quote.is_some(),
    }
}

/// The open list's tab label: a scan view says so.
#[must_use]
pub fn tab_label(list: &Watchlist) -> String {
    if list.scan.is_some() {
        format!("{} · {}", list.name, desk::SCAN)
    } else {
        list.name.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flinttrade_core::Decimal;
    use serde_json::json;

    #[test]
    fn the_open_list_saves_and_old_state_loads() {
        assert_eq!(saved_list(None), None);
        assert_eq!(saved_list(Some(&json!({ "link": "blue" }))), None);
        assert_eq!(
            saved_list(Some(&json!({ "list": 3, "link": "blue" }))),
            Some(3)
        );
        assert_eq!(saved_list(Some(&json!({ "list": "3" }))), None);
        assert_eq!(saved_list(Some(&json!({ "list": -1 }))), None);
    }

    #[test]
    fn the_add_menu_offers_options_around_the_money() {
        let choices = option_choices(24_012.4);
        assert_eq!(choices.len(), 10);
        assert_eq!(choices[0], Instrument::option(OptionKind::Call, 23_900));
        assert_eq!(choices[1], Instrument::option(OptionKind::Put, 23_900));
        assert_eq!(choices[9], Instrument::option(OptionKind::Put, 24_100));
        assert!(choices.iter().all(|c| c.known()));
        // Far down, no strike at or below zero is offered.
        assert!(option_choices(40.0).iter().all(|c| c.known()));
    }

    #[test]
    fn symbols_on_the_list_are_greyed_in_the_add_menu() {
        let list = Watchlist {
            id: 1,
            name: "Main".into(),
            items: vec![Instrument::Future],
            scan: None,
        };
        let groups = add_choices(&list, 24_000.0);
        assert_eq!(
            groups.iter().map(|g| g.heading).collect::<Vec<_>>(),
            [desk::FUTURE, desk::OPTIONS]
        );
        assert!(!groups[0].choices[0].enabled);
        assert!(groups[1].choices.iter().all(|c| c.enabled));
        assert_eq!(groups[1].choices.len(), 10);
    }

    #[test]
    fn a_key_names_its_instrument_and_nothing_else() {
        for instrument in [
            Instrument::Future,
            Instrument::option(OptionKind::Put, 24_050),
            Instrument::test_share(0),
        ] {
            assert_eq!(from_key(&key(instrument)), Some(instrument));
        }
        assert_eq!(from_key("nonsense"), None);
        // A strike off the chain's step is not one the market has.
        assert_eq!(from_key(&key(Instrument::Call { strike: 24_001 })), None);
    }

    #[test]
    fn a_symbol_without_a_quote_shows_dashes_not_a_price() {
        let row = row(Instrument::Future, None, None);
        assert_eq!(row.last, desk::NO_VALUE);
        assert_eq!(row.change, desk::NO_VALUE);
        assert_eq!(row.change_pct, desk::NO_VALUE);
        assert_eq!(row.up, None);
        assert!(!row.priced);
    }

    #[test]
    fn a_quote_is_worded_exactly() {
        let quote = Quote {
            last: Decimal::new(2_401_235, 2),
            prev_close: Some(Decimal::new(2_400_000, 2)),
        };
        let row = row(Instrument::Future, None, Some(quote));
        assert_eq!(row.last, "24,012.35");
        assert_eq!(row.change, "+12.35");
        assert_eq!(row.change_pct, "+0.05%");
        assert_eq!(row.up, Some(true));
        assert!(row.priced);
    }
}
