//! What a widget follows: a future, an option on an index or a share, or a
//! listed share, and the link colours that make widgets follow the same
//! one.
//!
//! Widgets on the same [`LinkColour`] share one [`Instrument`] through
//! [`Links`]: when a chart on Blue switches to a call, every chart on Blue
//! shows that call. A widget that is not linked keeps its own instrument.
//! The option chain, open interest and depth follow its underlying.

use std::collections::{BTreeMap, BTreeSet};

use flinttrade_core::codes::OptionKind;
use flinttrade_view::{
    en_in,
    theme::LinkColour,
    words::{self, desk},
};
use serde::{Deserialize, Serialize};
use time::Date;

use crate::share::Share;
use crate::underlying::{Strike, Underlying};

/// A future, an option on one at a strike, or a listed share.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Instrument {
    /// The nearest future on an index or a share, which also stands in for
    /// its spot, or a later one.
    Future {
        /// What it is written on. An older desk saved none: NIFTY.
        #[serde(default, skip_serializing_if = "Underlying::is_nifty")]
        underlying: Underlying,
        /// The day it expires; `None` for whichever is the nearest.
        #[serde(default, skip_serializing_if = "Option::is_none", with = "iso_day")]
        expiry: Option<Date>,
    },
    /// A call of the nearest expiry, or of a later one.
    Call {
        /// What it is written on. An older desk saved none: NIFTY.
        #[serde(default, skip_serializing_if = "Underlying::is_nifty")]
        underlying: Underlying,
        /// The strike.
        strike: Strike,
        /// The day it expires; `None` for whichever expiry is the nearest.
        #[serde(default, skip_serializing_if = "Option::is_none", with = "iso_day")]
        expiry: Option<Date>,
    },
    /// A put of the nearest expiry, or of a later one.
    Put {
        /// What it is written on. An older desk saved none: NIFTY.
        #[serde(default, skip_serializing_if = "Underlying::is_nifty")]
        underlying: Underlying,
        /// The strike.
        strike: Strike,
        /// The day it expires; `None` for whichever expiry is the nearest.
        #[serde(default, skip_serializing_if = "Option::is_none", with = "iso_day")]
        expiry: Option<Date>,
    },
    /// A share on NSE or BSE.
    Share(Share),
}

/// An expiry as a saved layout writes it: `2026-12-29`.
mod iso_day {
    use flinttrade_view::engine::ListedDay;
    use serde::{Deserialize as _, Deserializer, Serialize as _, Serializer};
    use time::Date;

    #[expect(clippy::ref_option, reason = "serde passes the field by reference")]
    pub(super) fn serialize<S: Serializer>(day: &Option<Date>, s: S) -> Result<S::Ok, S::Error> {
        day.map(ListedDay).serialize(s)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Date>, D::Error> {
        Ok(Option::<ListedDay>::deserialize(d)?.map(|day| day.0))
    }
}

impl Default for Instrument {
    fn default() -> Self {
        Self::NIFTY_FUT
    }
}

impl Instrument {
    /// The NIFTY future, which the desk opens on.
    pub const NIFTY_FUT: Self = Self::future(Underlying::NIFTY);

    /// The nearest future on `underlying`.
    #[must_use]
    pub const fn future(underlying: Underlying) -> Self {
        Self::future_on(underlying, None)
    }

    /// The future on `underlying` that expires on `expiry`, or the nearest
    /// one where that is `None`.
    #[must_use]
    pub const fn future_on(underlying: Underlying, expiry: Option<Date>) -> Self {
        Self::Future { underlying, expiry }
    }

    /// An option of `kind` on `underlying` at `strike`, of the nearest
    /// expiry.
    #[must_use]
    pub const fn option(underlying: Underlying, kind: OptionKind, strike: Strike) -> Self {
        Self::option_on(underlying, kind, strike, None)
    }

    /// An option of `kind` on `underlying` at `strike` that expires on
    /// `expiry`, or on the nearest one's day where that is `None`.
    #[must_use]
    pub const fn option_on(
        underlying: Underlying,
        kind: OptionKind,
        strike: Strike,
        expiry: Option<Date>,
    ) -> Self {
        match kind {
            OptionKind::Call => Self::Call {
                underlying,
                strike,
                expiry,
            },
            OptionKind::Put => Self::Put {
                underlying,
                strike,
                expiry,
            },
        }
    }

    /// The day a future or an option names as its expiry; `None` for one of
    /// the nearest and for a share.
    #[must_use]
    pub const fn expiry(self) -> Option<Date> {
        match self {
            Self::Future { expiry, .. } | Self::Call { expiry, .. } | Self::Put { expiry, .. } => {
                expiry
            }
            Self::Share(_) => None,
        }
    }

    /// The same future or option of the nearest expiry; a share as it is.
    #[must_use]
    pub const fn nearest(self) -> Self {
        match self {
            Self::Call {
                underlying, strike, ..
            } => Self::option(underlying, OptionKind::Call, strike),
            Self::Put {
                underlying, strike, ..
            } => Self::option(underlying, OptionKind::Put, strike),
            Self::Future { underlying, .. } => Self::future(underlying),
            Self::Share(_) => self,
        }
    }

    /// A NIFTY option of `kind` at `strike` whole rupees.
    #[must_use]
    pub const fn nifty(kind: OptionKind, strike: u32) -> Self {
        Self::option(Underlying::NIFTY, kind, Strike::rupees(strike))
    }

    /// The NIFTY call at `strike` whole rupees.
    #[must_use]
    pub const fn nifty_call(strike: u32) -> Self {
        Self::nifty(OptionKind::Call, strike)
    }

    /// The NIFTY put at `strike` whole rupees.
    #[must_use]
    pub const fn nifty_put(strike: u32) -> Self {
        Self::nifty(OptionKind::Put, strike)
    }

    /// The option's kind and strike, or `None` for a future and a share.
    #[must_use]
    pub const fn as_option(self) -> Option<(OptionKind, Strike)> {
        match self {
            Self::Future { .. } | Self::Share(_) => None,
            Self::Call { strike, .. } => Some((OptionKind::Call, strike)),
            Self::Put { strike, .. } => Some((OptionKind::Put, strike)),
        }
    }

    /// The share, or `None` for a future and an option.
    #[must_use]
    pub const fn as_share(self) -> Option<Share> {
        match self {
            Self::Share(share) => Some(share),
            _ => None,
        }
    }

    /// What a future or an option is written on; `None` for a share.
    #[must_use]
    pub const fn written_on(self) -> Option<Underlying> {
        match self {
            Self::Future { underlying, .. }
            | Self::Call { underlying, .. }
            | Self::Put { underlying, .. } => Some(underlying),
            Self::Share(_) => None,
        }
    }

    /// The underlying a widget that follows this one shows: what it is
    /// written on, or the share's own futures and options. `None` for a
    /// share on BSE.
    #[must_use]
    pub fn underlying(self) -> Option<Underlying> {
        match self {
            Self::Share(share) => Underlying::of_share(share),
            _ => self.written_on(),
        }
    }

    /// Whether this is a future.
    #[must_use]
    pub const fn is_future(self) -> bool {
        matches!(self, Self::Future { .. })
    }

    /// The test market's share at `index`.
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn test_share(index: usize) -> Self {
        Self::Share(crate::feed::test_shares()[index])
    }

    /// Whether the desk can follow this: a future, a share, or an option at
    /// a strike above zero that its underlying can have: NIFTY's are 50
    /// points apart, and the engine names any other's.
    #[must_use]
    pub fn known(self) -> bool {
        match self {
            Self::Call {
                underlying, strike, ..
            }
            | Self::Put {
                underlying, strike, ..
            } => {
                strike.is_set()
                    && (!underlying.is_nifty()
                        || f64::from(strike) % crate::feed::STRIKE_STEP == 0.0)
            }
            Self::Future { .. } | Self::Share(_) => true,
        }
    }

    /// The symbol as orders and titles show it: `NIFTY FUT`,
    /// `NIFTY 24,000 CE`, `RELIANCE`.
    #[must_use]
    pub fn symbol(self) -> String {
        match self.written_on() {
            Some(underlying) => format!("{} {}", underlying.as_str(), self.leg()),
            None => self.short(),
        }
    }

    /// The short name: without the underlying for NIFTY (`FUT`,
    /// `24,000 CE`), with it for any other (`SENSEX FUT`), and a share's
    /// code.
    #[must_use]
    pub fn short(self) -> String {
        match self {
            Self::Share(share) => share.label(),
            _ if self.written_on() == Some(Underlying::NIFTY) => self.leg(),
            _ => self.symbol(),
        }
    }

    /// A future's or an option's name without its underlying: `FUT`,
    /// `24,000 CE`, `29 Dec 24,000 CE` and `29 Dec FUT` for an expiry it
    /// names.
    fn leg(self) -> String {
        let name = match self.as_option() {
            Some((kind, strike)) => format!("{} {}", strike.label(), words::option_kind(kind)),
            None => desk::FUTURE.to_owned(),
        };
        match self.expiry() {
            Some(day) => format!("{} {name}", en_in::day_month(day)),
            None => name,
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

/// What the pointer is on in the charts of each link colour, for the others
/// of that colour. Kept while it is there only.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pointing {
    on: [Option<(u64, crate::chart_view::Pointed)>; 5],
}

impl Pointing {
    /// Chart `chart` of `colour` has its pointer on `on`, or it left. Whether
    /// anything changed; a chart that is not linked tells nobody, and one
    /// whose pointer left takes away only its own.
    pub fn set(
        &mut self,
        colour: LinkColour,
        chart: u64,
        on: Option<crate::chart_view::Pointed>,
    ) -> bool {
        let Some(slot) = slot(colour).map(|i| &mut self.on[i]) else {
            return false;
        };
        if on.is_none() && slot.is_none_or(|(owner, _)| owner != chart) {
            return false;
        }
        let new = on.map(|on| (chart, on));
        let changed = *slot != new;
        *slot = new;
        changed
    }

    /// What another chart of `colour` than `chart` has its pointer on.
    #[must_use]
    pub fn follow(&self, colour: LinkColour, chart: u64) -> Option<crate::chart_view::Pointed> {
        let (owner, on) = self.on[slot(colour)?]?;
        (owner != chart).then_some(on)
    }
}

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
        assert_eq!(Instrument::NIFTY_FUT.symbol(), "NIFTY FUT");
        assert_eq!(Instrument::nifty_call(24_000).symbol(), "NIFTY 24,000 CE");
        assert_eq!(Instrument::nifty_put(23_950).short(), "23,950 PE");
        assert_eq!(Instrument::NIFTY_FUT.short(), "FUT");
        assert_eq!(
            Instrument::nifty_put(100).as_option(),
            Some((OptionKind::Put, Strike::rupees(100)))
        );
    }

    #[::core::prelude::v1::test]
    fn a_later_expiry_is_another_contract_and_is_saved() {
        let near = Instrument::nifty_call(24_000);
        let day = time::macros::date!(2026 - 12 - 29);
        let (kind, strike) = near.as_option().expect("option");
        let later = Instrument::option_on(Underlying::NIFTY, kind, strike, Some(day));
        assert_ne!(later, near);
        assert_eq!((later.nearest(), later.expiry()), (near, Some(day)));
        assert_eq!(later.symbol(), "NIFTY 29 Dec 24,000 CE");
        let saved = serde_json::to_value(later).expect("saved");
        assert_eq!(saved["expiry"], "2026-12-29");
        assert_eq!(
            serde_json::from_value::<Instrument>(saved).ok(),
            Some(later)
        );
        let future = Instrument::future_on(Underlying::NIFTY, Some(day));
        assert_eq!(future.nearest(), Instrument::NIFTY_FUT);
        assert_eq!(future.symbol(), "NIFTY 29 Dec FUT");
        let saved = serde_json::to_value(future).expect("saved");
        assert_eq!(
            serde_json::from_value::<Instrument>(saved).ok(),
            Some(future)
        );
        // An older desk saved no expiry.
        let saved = serde_json::to_value(near).expect("saved");
        assert_eq!(saved.get("expiry"), None);
        assert_eq!(serde_json::from_value::<Instrument>(saved).ok(), Some(near));
    }

    #[::core::prelude::v1::test]
    fn widgets_on_one_colour_follow_one_instrument() {
        let mut links = Links::default();
        let call = Instrument::nifty_call(24_000);
        let own = Instrument::nifty_put(23_000);
        assert!(links.set(LinkColour::Blue, call));
        assert!(!links.set(LinkColour::Blue, call));
        assert_eq!(links.follow(LinkColour::Blue, own), call);
        // Another colour is untouched; Not linked keeps the widget's own.
        assert_eq!(links.follow(LinkColour::Orange, own), Instrument::NIFTY_FUT);
        assert_eq!(links.follow(LinkColour::Unlinked, own), own);
        assert!(!links.set(LinkColour::Unlinked, call));
        assert_eq!(LINKED.len(), LinkColour::ALL.len() - 1);
        assert!(!LINKED.contains(&LinkColour::Unlinked));
    }

    #[::core::prelude::v1::test]
    fn each_chart_notes_what_it_shows_until_it_closes() {
        let mut chains = WidgetShows::default();
        let (call, put) = (
            Instrument::nifty_call(26_000),
            Instrument::nifty_put(26_000),
        );
        assert!(chains.set(1, Some(BTreeSet::from([call, put]))));
        assert!(!chains.set(1, Some(BTreeSet::from([call, put]))));
        assert!(chains.set(2, Some(BTreeSet::from([put]))));
        assert_eq!(chains.all(), BTreeSet::from([call, put]));
        assert!(chains.set(1, None));
        assert_eq!(chains.all(), BTreeSet::from([put]));
        assert!(!chains.set(1, None));
        let mut charted = Charted::default();
        let put = Instrument::nifty_put(25_950);
        assert!(charted.set(7, Some(put)));
        assert!(!charted.set(7, Some(put)));
        assert!(charted.set(8, Some(Instrument::NIFTY_FUT)));
        assert_eq!(
            charted.all().collect::<Vec<_>>(),
            [put, Instrument::NIFTY_FUT]
        );
        assert!(charted.set(7, Some(Instrument::nifty_call(26_000))));
        assert!(charted.set(7, None));
        assert!(!charted.set(7, None));
        assert_eq!(charted.all().collect::<Vec<_>>(), [Instrument::NIFTY_FUT]);
    }

    #[::core::prelude::v1::test]
    fn a_share_reads_by_its_code_and_saves_with_its_exchange() {
        let share = Share::new(crate::share::Listed::Nse, "RELIANCE").expect("share");
        let reliance = Instrument::Share(share);
        assert_eq!(reliance.symbol(), "RELIANCE");
        assert_eq!(reliance.short(), "RELIANCE");
        assert_eq!(reliance.as_option(), None);
        assert_eq!(reliance.as_share(), Some(share));
        assert_eq!(Instrument::NIFTY_FUT.as_share(), None);
        assert!(reliance.known());
        assert!(Instrument::nifty_call(24_050).known());
        assert!(!Instrument::nifty_call(24_010).known());
        assert!(!Instrument::nifty_put(0).known());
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
        let text = serde_json::to_string(&Instrument::nifty_call(24_050)).expect("json");
        assert_eq!(text, r#"{"kind":"call","strike":24050}"#);
        let back: Instrument = serde_json::from_str(r#"{"kind":"future"}"#).expect("json");
        assert_eq!(back, Instrument::NIFTY_FUT);
        // Another underlying is saved with it, and a strike keeps its paise.
        let itc = Underlying::new("ITC").expect("share");
        let half = Strike::new("262.50".parse().expect("price")).expect("strike");
        let call = Instrument::option(itc, OptionKind::Call, half);
        let text = serde_json::to_string(&call).expect("json");
        assert_eq!(
            text,
            r#"{"kind":"call","underlying":"ITC","strike":"262.5"}"#
        );
        assert_eq!(
            serde_json::from_str::<Instrument>(&text).expect("call"),
            call
        );
        assert_eq!(call.symbol(), "ITC 262.50 CE");
        assert_eq!(call.short(), "ITC 262.50 CE");
        assert_eq!(call.underlying(), Some(itc));
        let share = itc.share().expect("share");
        assert_eq!(Instrument::Share(share).underlying(), Some(itc));
        assert_eq!(Instrument::Share(share).written_on(), None);
    }
}
