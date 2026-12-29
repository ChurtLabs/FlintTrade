//! What a widget follows: the NIFTY future, one of its options or a
//! listed share, and the link colours that make widgets follow the same
//! one.
//!
//! Widgets on the same [`LinkColour`] share one [`Instrument`] through
//! [`Links`]: when a chart on Blue switches to a call, every chart on Blue
//! shows that call. A widget that is not linked keeps its own instrument.
//! There is one underlying, so the option chain and the scalper, which
//! follow the underlying, read the same on every colour.

use std::collections::{BTreeMap, BTreeSet};

use flinttrade_core::Decimal;
use flinttrade_core::codes::OptionKind;
use flinttrade_view::{
    en_in,
    theme::LinkColour,
    words::{self, desk},
};
use serde::{Deserialize, Serialize};

use crate::share::Share;

/// The future, an option on it at a strike in whole rupees, or a listed
/// share.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Instrument {
    /// The NIFTY future, which also stands in for spot.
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
    /// A share on NSE or BSE.
    Share(Share),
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

    /// The option's kind and strike, or `None` for the future and a share.
    #[must_use]
    pub const fn as_option(self) -> Option<(OptionKind, u32)> {
        match self {
            Self::Future | Self::Share(_) => None,
            Self::Call { strike } => Some((OptionKind::Call, strike)),
            Self::Put { strike } => Some((OptionKind::Put, strike)),
        }
    }

    /// The share, or `None` for the future and its options.
    #[must_use]
    pub const fn as_share(self) -> Option<Share> {
        match self {
            Self::Share(share) => Some(share),
            _ => None,
        }
    }

    /// The test market's share at `index`.
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn test_share(index: usize) -> Self {
        Self::Share(crate::feed::test_shares()[index])
    }

    /// Whether the desk can follow this: the future, any share, or an
    /// option at a strike on the chain's step.
    #[must_use]
    pub fn known(self) -> bool {
        match self {
            Self::Future | Self::Share(_) => true,
            Self::Call { strike } | Self::Put { strike } => {
                strike > 0 && f64::from(strike) % crate::feed::STRIKE_STEP == 0.0
            }
        }
    }

    /// The symbol as orders and titles show it: `NIFTY FUT`,
    /// `NIFTY 24,000 CE`, `RELIANCE`.
    #[must_use]
    pub fn symbol(self) -> String {
        match self {
            Self::Share(share) => share.label(),
            _ => format!("{} {}", desk::UNDERLYING, self.short()),
        }
    }

    /// The short name, without the underlying: `FUT`, `24,000 CE`,
    /// `RELIANCE`.
    #[must_use]
    pub fn short(self) -> String {
        match (self, self.as_option()) {
            (Self::Share(share), _) => share.label(),
            (_, Some((kind, strike))) => format!(
                "{} {}",
                en_in::number(Decimal::from(strike), 0),
                words::option_kind(kind)
            ),
            (_, None) => desk::FUTURE.to_owned(),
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

    /// What every colour follows.
    #[must_use]
    pub const fn all(&self) -> [Instrument; 5] {
        self.instruments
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

/// What each chart widget shows, by the chart's id, linked or not. The
/// live prices stream these too, so a chart that is not linked gets its
/// own pick's prices.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Charted {
    by_chart: BTreeMap<u64, Instrument>,
}

impl Charted {
    /// Notes that chart `chart` shows `shown`, or nothing once it has
    /// closed. Returns whether anything changed.
    pub fn set(&mut self, chart: u64, shown: Option<Instrument>) -> bool {
        match shown {
            Some(instrument) => self.by_chart.insert(chart, instrument) != Some(instrument),
            None => self.by_chart.remove(&chart).is_some(),
        }
    }

    /// What the open charts show.
    pub fn all(&self) -> impl Iterator<Item = Instrument> + '_ {
        self.by_chart.values().copied()
    }
}

/// What each widget of one kind shows, by the widget's id: the option
/// chain's or the open interest widget's strikes on show, or a depth
/// widget's instrument. The live prices
/// stream these at more detail than the rest: the chain's with their
/// Greeks, the depth widgets' with five levels.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WidgetShows {
    by_widget: BTreeMap<u64, BTreeSet<Instrument>>,
}

impl WidgetShows {
    /// Notes that widget `widget` shows `shown`, or nothing once it has
    /// closed. Returns whether anything changed.
    pub fn set(&mut self, widget: u64, shown: Option<BTreeSet<Instrument>>) -> bool {
        match shown {
            Some(shown) => self.by_widget.insert(widget, shown.clone()) != Some(shown),
            None => self.by_widget.remove(&widget).is_some(),
        }
    }

    /// What every open widget of the kind shows, each instrument once.
    #[must_use]
    pub fn all(&self) -> BTreeSet<Instrument> {
        self.by_widget.values().flatten().copied().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn symbols_read_in_en_in() {
        assert_eq!(Instrument::Future.symbol(), "NIFTY FUT");
        assert_eq!(
            Instrument::Call { strike: 24_000 }.symbol(),
            "NIFTY 24,000 CE"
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
    fn each_chart_notes_what_it_shows_until_it_closes() {
        let mut chains = WidgetShows::default();
        let (call, put) = (
            Instrument::Call { strike: 26_000 },
            Instrument::Put { strike: 26_000 },
        );
        assert!(chains.set(1, Some(BTreeSet::from([call, put]))));
        assert!(!chains.set(1, Some(BTreeSet::from([call, put]))));
        assert!(chains.set(2, Some(BTreeSet::from([put]))));
        assert_eq!(chains.all(), BTreeSet::from([call, put]));
        assert!(chains.set(1, None));
        assert_eq!(chains.all(), BTreeSet::from([put]));
        assert!(!chains.set(1, None));
        let mut charted = Charted::default();
        let put = Instrument::Put { strike: 25_950 };
        assert!(charted.set(7, Some(put)));
        assert!(!charted.set(7, Some(put)));
        assert!(charted.set(8, Some(Instrument::Future)));
        assert_eq!(charted.all().collect::<Vec<_>>(), [put, Instrument::Future]);
        assert!(charted.set(7, Some(Instrument::Call { strike: 26_000 })));
        assert!(charted.set(7, None));
        assert!(!charted.set(7, None));
        assert_eq!(charted.all().collect::<Vec<_>>(), [Instrument::Future]);
    }

    #[::core::prelude::v1::test]
    fn a_share_reads_by_its_code_and_saves_with_its_exchange() {
        let share = Share::new(crate::share::Listed::Nse, "RELIANCE").expect("share");
        let reliance = Instrument::Share(share);
        assert_eq!(reliance.symbol(), "RELIANCE");
        assert_eq!(reliance.short(), "RELIANCE");
        assert_eq!(reliance.as_option(), None);
        assert_eq!(reliance.as_share(), Some(share));
        assert_eq!(Instrument::Future.as_share(), None);
        assert!(reliance.known());
        assert!(Instrument::Call { strike: 24_050 }.known());
        assert!(!Instrument::Call { strike: 24_010 }.known());
        assert!(!Instrument::Put { strike: 0 }.known());
        let text = serde_json::to_string(&reliance).expect("json");
        assert_eq!(
            text,
            r#"{"kind":"share","exchange":"NSE","symbol":"RELIANCE"}"#
        );
        assert_eq!(
            serde_json::from_str::<Instrument>(&text).expect("share"),
            reliance
        );
        // A made-up stock an older desk saved is no longer read.
        assert!(serde_json::from_str::<Instrument>(r#"{"kind":"stock","index":0}"#).is_err());
    }

    #[::core::prelude::v1::test]
    fn instruments_save_as_tagged_json() {
        let text = serde_json::to_string(&Instrument::Call { strike: 24_050 }).expect("json");
        assert_eq!(text, r#"{"kind":"call","strike":24050}"#);
        let back: Instrument = serde_json::from_str(r#"{"kind":"future"}"#).expect("json");
        assert_eq!(back, Instrument::Future);
    }
}
