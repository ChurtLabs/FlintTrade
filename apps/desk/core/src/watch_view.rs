//! The Watchlists widget's figures and choices, worded: a row per symbol
//! with its last price, change and change %, the Add symbol menu's
//! choices, and what a widget saved. Nothing here draws, and no price is
//! made up: a symbol without a quote shows dashes.

use flinttrade_core::codes::OptionKind;
use flinttrade_view::words::desk;
use serde_json::Value;

use crate::instrument::Instrument;
use crate::quotes::Quote;
use crate::share_find::Found;
use crate::underlying::{Strike, Underlying, offered};
use crate::watchlist::{MAX_ITEMS, Watchlist};

/// How many strikes either side of the money the Add symbol menu offers.
pub const STRIKES_EACH_SIDE: usize = 2;

/// The list a widget saved, if any.
#[must_use]
pub fn saved_list(saved: Option<&Value>) -> Option<u32> {
    saved
        .and_then(|v| v.get("list"))
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
}

/// The options the Add symbol menu offers: `underlying`'s calls and puts
/// at `strikes`.
#[must_use]
pub fn option_choices(underlying: Underlying, strikes: &[Strike]) -> Vec<Instrument> {
    strikes
        .iter()
        .flat_map(|&strike| {
            [
                Instrument::option(underlying, OptionKind::Call, strike),
                Instrument::option(underlying, OptionKind::Put, strike),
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

/// The Add symbol menu for `list`: `underlying`'s and the indices' futures,
/// and `underlying`'s options at `strikes`, those on the list already
/// greyed. Shares are found by typing ([`found_choices`]).
#[must_use]
pub fn add_choices(
    list: &Watchlist,
    underlying: Underlying,
    strikes: &[Strike],
) -> Vec<ChoiceGroup> {
    let choice = |instrument: Instrument, label: String| Choice {
        instrument,
        label,
        enabled: !list.items.contains(&instrument),
    };
    vec![
        ChoiceGroup {
            heading: desk::FUTURE,
            choices: offered(underlying)
                .into_iter()
                .map(Instrument::future)
                .map(|f| choice(f, f.symbol()))
                .collect(),
        },
        ChoiceGroup {
            heading: desk::OPTIONS,
            choices: option_choices(underlying, strikes)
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
    use flinttrade_core::codes::OptionKind;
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
    fn the_add_menu_offers_a_call_and_a_put_at_each_strike() {
        let itc = Underlying::new("ITC").expect("share");
        let strikes = ["262.50", "265"].map(|at| Strike::new(at.parse().expect("price")));
        let strikes = strikes.map(|at| at.expect("strike"));
        assert_eq!(
            option_choices(itc, &strikes),
            strikes
                .iter()
                .flat_map(|&at| [OptionKind::Call, OptionKind::Put]
                    .map(|kind| Instrument::option(itc, kind, at)))
                .collect::<Vec<_>>()
        );
        // The futures: the share's own first, then the indices'.
        let list = Watchlist {
            id: 1,
            name: "Main".into(),
            items: Vec::new(),
            scan: None,
        };
        let groups = add_choices(&list, itc, &strikes);
        assert_eq!(groups[0].choices[0].instrument, Instrument::future(itc));
        assert_eq!(groups[0].choices[1].instrument, Instrument::NIFTY_FUT);
        assert_eq!(groups[0].choices.len(), 8);
        // No strike is known: no options.
        assert!(add_choices(&list, itc, &[])[1].choices.is_empty());
    }

    #[test]
    fn symbols_on_the_list_are_greyed_in_the_add_menu() {
        let list = Watchlist {
            id: 1,
            name: "Main".into(),
            items: vec![Instrument::NIFTY_FUT],
            scan: None,
        };
        let groups = add_choices(
            &list,
            Underlying::NIFTY,
            &[24_000, 24_050].map(Strike::rupees),
        );
        assert_eq!(
            groups.iter().map(|g| g.heading).collect::<Vec<_>>(),
            [desk::FUTURE, desk::OPTIONS]
        );
        assert!(!groups[0].choices[0].enabled);
        assert!(groups[1].choices.iter().all(|c| c.enabled));
        assert_eq!(groups[1].choices.len(), 4);
    }

    #[test]
    fn a_key_names_its_instrument_and_nothing_else() {
        for instrument in [
            Instrument::NIFTY_FUT,
            Instrument::nifty_put(24_050),
            Instrument::option(
                Underlying::new("ITC").expect("share"),
                OptionKind::Call,
                Strike::new("262.5".parse().expect("price")).expect("strike"),
            ),
            Instrument::test_share(0),
        ] {
            assert_eq!(from_key(&key(instrument)), Some(instrument));
        }
        assert_eq!(from_key("nonsense"), None);
        // A strike off the chain's step is not one the market has.
        assert_eq!(from_key(&key(Instrument::nifty_call(24_001))), None);
    }

    #[test]
    fn a_symbol_without_a_quote_shows_dashes_not_a_price() {
        let row = row(Instrument::NIFTY_FUT, None, None);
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
        let row = row(Instrument::NIFTY_FUT, None, Some(quote));
        assert_eq!(row.last, "24,012.35");
        assert_eq!(row.change, "+12.35");
        assert_eq!(row.change_pct, "+0.05%");
        assert_eq!(row.up, Some(true));
        assert!(row.priced);
    }
}
