//! What a widget follows: the made-up future or one of its options, and
//! the link colours that make widgets follow the same one.
//!
//! Widgets on the same [`LinkColour`] share one [`Instrument`] through
//! [`Links`]: when a chart on Blue switches to a call, every chart on Blue
//! shows that call. A widget that is not linked keeps its own instrument.
//! In Demo there is one underlying, so the option chain and the scalper,
//! which follow the underlying, read the same on every colour.

use flinttrade_core::Decimal;
use flinttrade_core::codes::OptionKind;
use flinttrade_view::{
    en_in,
    theme::LinkColour,
    words::{self, desk},
};
use gpui_kit::*;
use serde::{Deserialize, Serialize};

/// The made-up future, or an option on it at a strike in whole rupees.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Instrument {
    /// The made-up NIFTY future, which also stands in for spot.
    #[default]
    Future,
    /// A call on the future.
    Call {
        /// The strike, in rupees.
        strike: u32,
    },
    /// A put on the future.
    Put {
        /// The strike, in rupees.
        strike: u32,
    },
}

impl Instrument {
    /// An option of `kind` at `strike`.
    #[must_use]
    pub const fn option(kind: OptionKind, strike: u32) -> Self {
        match kind {
            OptionKind::Call => Self::Call { strike },
            OptionKind::Put => Self::Put { strike },
        }
    }

    /// The option's kind and strike, or `None` for the future.
    #[must_use]
    pub const fn as_option(self) -> Option<(OptionKind, u32)> {
        match self {
            Self::Future => None,
            Self::Call { strike } => Some((OptionKind::Call, strike)),
            Self::Put { strike } => Some((OptionKind::Put, strike)),
        }
    }

    /// The symbol as orders and titles show it: `NIFTY FUT (made-up)`,
    /// `NIFTY 24,000 CE (made-up)`.
    #[must_use]
    pub fn symbol(self) -> String {
        match self.as_option() {
            None => desk::DEMO_INSTRUMENT.to_owned(),
            Some((kind, strike)) => format!(
                "{} {} {} {}",
                desk::DEMO_UNDERLYING,
                en_in::number(Decimal::from(strike), 0),
                words::option_kind(kind),
                desk::MADE_UP
            ),
        }
    }

    /// The short name, without the underlying: `FUT`, `24,000 CE`.
    #[must_use]
    pub fn short(self) -> String {
        match self.as_option() {
            None => desk::FUTURE.to_owned(),
            Some((kind, strike)) => format!(
                "{} {}",
                en_in::number(Decimal::from(strike), 0),
                words::option_kind(kind)
            ),
        }
    }
}

/// The linked colours, in [`LinkColour::ALL`]'s order, without Not linked.
pub const LINKED: [LinkColour; 5] = [
    LinkColour::Blue,
    LinkColour::Orange,
    LinkColour::Purple,
    LinkColour::Green,
    LinkColour::Yellow,
];

/// The instrument each link colour follows. Kept for the session only.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Links {
    instruments: [Instrument; 5],
}

impl Links {
    /// The instrument a widget on `colour` shows, given its own for when it
    /// is not linked.
    #[must_use]
    pub fn follow(&self, colour: LinkColour, own: Instrument) -> Instrument {
        slot(colour).map_or(own, |i| self.instruments[i])
    }

    /// Sets what `colour` follows. Returns whether anything changed; Not
    /// linked changes nothing here.
    pub fn set(&mut self, colour: LinkColour, instrument: Instrument) -> bool {
        match slot(colour) {
            Some(i) if self.instruments[i] != instrument => {
                self.instruments[i] = instrument;
                true
            }
            _ => false,
        }
    }
}

fn slot(colour: LinkColour) -> Option<usize> {
    LINKED.iter().position(|&c| c == colour)
}

/// The shared links, as a GPUI model every linked widget observes.
pub struct LinkBus {
    /// The instruments per colour.
    pub links: Links,
}

impl LinkBus {
    /// Sets what `colour` follows and tells every widget watching.
    pub fn set(&mut self, colour: LinkColour, instrument: Instrument, cx: &mut Context<'_, Self>) {
        if self.links.set(colour, instrument) {
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn symbols_read_in_en_in() {
        assert_eq!(Instrument::Future.symbol(), "NIFTY FUT (made-up)");
        assert_eq!(
            Instrument::Call { strike: 24_000 }.symbol(),
            "NIFTY 24,000 CE (made-up)"
        );
        assert_eq!(Instrument::Put { strike: 23_950 }.short(), "23,950 PE");
        assert_eq!(Instrument::Future.short(), "FUT");
        assert_eq!(
            Instrument::option(OptionKind::Put, 100).as_option(),
            Some((OptionKind::Put, 100))
        );
    }

    #[::core::prelude::v1::test]
    fn widgets_on_one_colour_follow_one_instrument() {
        let mut links = Links::default();
        let call = Instrument::Call { strike: 24_000 };
        let own = Instrument::Put { strike: 23_000 };
        assert!(links.set(LinkColour::Blue, call));
        assert!(!links.set(LinkColour::Blue, call));
        assert_eq!(links.follow(LinkColour::Blue, own), call);
        // Another colour is untouched; Not linked keeps the widget's own.
        assert_eq!(links.follow(LinkColour::Orange, own), Instrument::Future);
        assert_eq!(links.follow(LinkColour::Unlinked, own), own);
        assert!(!links.set(LinkColour::Unlinked, call));
        assert_eq!(LINKED.len(), LinkColour::ALL.len() - 1);
        assert!(!LINKED.contains(&LinkColour::Unlinked));
    }

    #[::core::prelude::v1::test]
    fn instruments_save_as_tagged_json() {
        let text = serde_json::to_string(&Instrument::Call { strike: 24_050 }).expect("json");
        assert_eq!(text, r#"{"kind":"call","strike":24050}"#);
        let back: Instrument = serde_json::from_str(r#"{"kind":"future"}"#).expect("json");
        assert_eq!(back, Instrument::Future);
    }
}
