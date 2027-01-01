//! The Heatmap widget's figures: one tile per symbol, all the same size,
//! coloured by the change from the close before in the theme's up and down
//! colours, stronger as the move grows.

use std::collections::BTreeMap;

use flinttrade_core::Decimal;
use flinttrade_view::{
    company::{Companies, Placed},
    theme::{Palette, Rgba, rgb},
    words::desk,
};
use serde::{Deserialize, Serialize};

use crate::feed::Feed;
use crate::instrument::Instrument;
use crate::quotes::{self, Quote};
use crate::share::{Listed, Share};
use crate::watchlist::Watchlists;

/// How far a symbol has moved, in seven steps from a big fall to a big
/// rise. The edges are in percent of the close before.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Bucket {
    /// Down 2% or more.
    Down3,
    /// Down 1% to 2%.
    Down2,
    /// Down 0.1% to 1%.
    Down1,
    /// Within 0.1% either way, or no close before.
    Flat,
    /// Up 0.1% to 1%.
    Up1,
    /// Up 1% to 2%.
    Up2,
    /// Up 2% or more.
    Up3,
}

/// Where the steps change, in percent.
pub const EDGES: [&str; 3] = ["0.1", "1", "2"];

impl Bucket {
    /// Every step, fall to rise, as the legend lists them.
    pub const ALL: [Self; 7] = [
        Self::Down3,
        Self::Down2,
        Self::Down1,
        Self::Flat,
        Self::Up1,
        Self::Up2,
        Self::Up3,
    ];

    /// The step for a change of `pct` percent (`None`: no close before).
    #[must_use]
    pub fn of(pct: Option<Decimal>) -> Self {
        let Some(pct) = pct else {
            return Self::Flat;
        };
        let edge = |i: usize| EDGES[i].parse::<Decimal>().unwrap_or(Decimal::ZERO);
        let size = pct.abs();
        let step = if size < edge(0) {
            0
        } else if size < edge(1) {
            1
        } else if size < edge(2) {
            2
        } else {
            3
        };
        match (step, pct.is_sign_negative()) {
            (0, _) => Self::Flat,
            (1, false) => Self::Up1,
            (2, false) => Self::Up2,
            (_, false) => Self::Up3,
            (1, true) => Self::Down1,
            (2, true) => Self::Down2,
            (_, true) => Self::Down3,
        }
    }

    /// How strong the up or down colour is over the card, out of 100.
    #[must_use]
    pub const fn strength(self) -> u8 {
        match self {
            Self::Flat => 0,
            Self::Up1 | Self::Down1 => 35,
            Self::Up2 | Self::Down2 => 65,
            Self::Up3 | Self::Down3 => 100,
        }
    }

    /// Whether the step is a rise (`Some(true)`), a fall (`Some(false)`) or
    /// flat (`None`).
    #[must_use]
    pub const fn rising(self) -> Option<bool> {
        match self {
            Self::Flat => None,
            Self::Up1 | Self::Up2 | Self::Up3 => Some(true),
            Self::Down1 | Self::Down2 | Self::Down3 => Some(false),
        }
    }

    /// The tile colour in `palette`: the theme's raised ground (opaque in
    /// every theme) for flat, else that ground mixed toward the theme's up or
    /// down colour.
    #[must_use]
    pub fn colour(self, palette: &Palette) -> Rgba {
        match self.rising() {
            None => palette.base_2,
            Some(up) => {
                let toward = if up { palette.up } else { palette.down };
                mix(palette.base_2, toward, self.strength())
            }
        }
    }

    /// The text colour on the tile: white or black, whichever reads better
    /// (one of them always clears 4.5:1, which the theme's own inks do not
    /// on every step's colour).
    #[must_use]
    pub fn ink(self, palette: &Palette) -> Rgba {
        crate::contrast::readable_on(self.colour(palette), rgb(0xffffff), rgb(0x000000))
    }

    /// The legend's label for the step, as a range of changes.
    #[must_use]
    pub fn label(self) -> String {
        let pct = |text: &str, negative: bool| {
            let value = text.parse::<Decimal>().unwrap_or(Decimal::ZERO);
            let value = if negative { -value } else { value };
            quotes::pct_text(value, 1)
        };
        match self {
            Self::Flat => format!(
                "{} {} {}",
                pct(EDGES[0], true),
                desk::TO,
                pct(EDGES[0], false)
            ),
            Self::Up1 => format!(
                "{} {} {}",
                pct(EDGES[0], false),
                desk::TO,
                pct(EDGES[1], false)
            ),
            Self::Up2 => format!(
                "{} {} {}",
                pct(EDGES[1], false),
                desk::TO,
                pct(EDGES[2], false)
            ),
            Self::Up3 => format!("{} {}", desk::ABOVE, pct(EDGES[2], false)),
            Self::Down1 => format!(
                "{} {} {}",
                pct(EDGES[1], true),
                desk::TO,
                pct(EDGES[0], true)
            ),
            Self::Down2 => format!(
                "{} {} {}",
                pct(EDGES[2], true),
                desk::TO,
                pct(EDGES[1], true)
            ),
            Self::Down3 => format!("{} {}", desk::BELOW, pct(EDGES[2], true)),
        }
    }
}

/// `from` mixed toward `to` by `percent` out of 100, opaque.
#[must_use]
pub fn mix(from: Rgba, to: Rgba, percent: u8) -> Rgba {
    let p = u16::from(percent.min(100));
    let channel = |a: u8, b: u8| {
        let value = (u16::from(a) * (100 - p) + u16::from(b) * p + 50) / 100;
        u8::try_from(value).unwrap_or(u8::MAX)
    };
    Rgba {
        r: channel(from.r, to.r),
        g: channel(from.g, to.g),
        b: channel(from.b, to.b),
        a: 255,
    }
}

/// Which symbols the heatmap shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Source {
    /// Every symbol in the market: the future and the stocks. The
    /// default.
    #[default]
    Market,
    /// The [`LARGEST`] largest companies on NSE.
    Largest,
    /// A watchlist, by its id (a scan view shows its matches).
    Watchlist {
        /// The watchlist's id.
        id: u32,
    },
}

/// How many companies [`Source::Largest`] shows.
pub const LARGEST: usize = 100;

/// How the tiles are laid out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Arrange {
    /// Each tile as large as its company, not all the same.
    pub by_size: bool,
    /// The tiles of a sector together.
    pub by_sector: bool,
}

impl Arrange {
    /// Whether the companies' sizes and sectors are needed for it.
    #[must_use]
    pub const fn needs_companies(self) -> bool {
        self.by_size || self.by_sector
    }
}

/// What NSE's lists say of each company.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Known {
    /// The day the sizes are of, `2026-12-28`.
    pub as_of: Option<String>,
    by_code: BTreeMap<String, Placed>,
    largest: Vec<Instrument>,
}

impl Known {
    /// What was `read`, ready to be looked up.
    #[must_use]
    pub fn of(read: Companies) -> Self {
        let mut sized: Vec<(Decimal, &str)> = read
            .companies
            .iter()
            .filter_map(|company| Some((company.size?, company.symbol.as_str())))
            .collect();
        sized.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(b.1)));
        let largest = sized
            .into_iter()
            .filter_map(|(_, code)| Share::new(Listed::Nse, code).map(Instrument::Share))
            .take(LARGEST)
            .collect();
        Self {
            as_of: read.as_of,
            largest,
            by_code: read
                .companies
                .into_iter()
                .map(|company| (company.symbol.clone(), company))
                .collect(),
        }
    }

    /// The largest companies, the largest first.
    #[must_use]
    pub fn largest(&self) -> &[Instrument] {
        &self.largest
    }

    /// What is known of `instrument`, when it is a share. NSE's lists hold
    /// for the same company's shares on BSE where the code is the same.
    fn company(&self, instrument: Instrument) -> Option<&Placed> {
        self.by_code.get(instrument.as_share()?.symbol.as_str())
    }
}

/// Where the tiles go: each one's group and size, and the groups' names.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Places {
    /// The groups, the largest first; none when the tiles are not in any.
    pub groups: Vec<String>,
    /// For each tile in the order to draw them: which of the instruments it
    /// is, its group, and its size in crores of rupees, 1 or more (1 for all
    /// when they are the same size, 0 for one whose size is not known).
    pub tiles: Vec<(usize, usize, u32)>,
}

/// Where `instruments` go on a map laid out as `arrange` says. One NSE's
/// lists do not have goes into a group of its own that says so; neither its
/// sector nor its size is guessed.
#[must_use]
pub fn places(instruments: &[Instrument], arrange: Arrange, known: &Known) -> Places {
    let crore = Decimal::from(10_000_000);
    let crores = |size: Decimal| {
        let whole = (size / crore).ceil();
        u32::try_from(whole).unwrap_or(u32::MAX).max(1)
    };
    let mut groups: BTreeMap<Option<String>, Vec<(usize, u32)>> = BTreeMap::new();
    for (index, &instrument) in instruments.iter().enumerate() {
        let company = known.company(instrument);
        let size = if arrange.by_size {
            company.and_then(|c| c.size).map_or(0, crores)
        } else {
            1
        };
        let sector = if arrange.by_sector {
            company.and_then(|c| c.sector.clone())
        } else {
            Some(String::new())
        };
        let group = sector.filter(|_| size > 0);
        groups.entry(group).or_default().push((index, size));
    }
    let mut groups: Vec<_> = groups.into_iter().collect();
    for (_, tiles) in &mut groups {
        tiles.sort_by_key(|&(index, size)| (std::cmp::Reverse(size), index));
    }
    // Those not in the lists come last, whatever they are worth.
    groups.sort_by_cached_key(|(name, tiles)| {
        let worth: u64 = tiles.iter().map(|&(_, size)| u64::from(size)).sum();
        (name.is_none(), std::cmp::Reverse(worth), name.clone())
    });
    let named = arrange.by_sector || groups.iter().any(|(name, _)| name.is_none());
    Places {
        groups: groups
            .iter()
            .filter(|_| named)
            .map(|(name, _)| {
                name.clone()
                    .unwrap_or_else(|| desk::TILES_NOT_PLACED.to_owned())
            })
            .collect(),
        tiles: groups
            .iter()
            .enumerate()
            .flat_map(|(group, (_, tiles))| {
                tiles.iter().map(move |&(index, size)| (index, group, size))
            })
            .collect(),
    }
}

/// One tile.
#[derive(Clone, Debug, PartialEq)]
pub struct Tile {
    /// The symbol.
    pub instrument: Instrument,
    /// Its short code.
    pub code: String,
    /// Its last price.
    pub ltp: String,
    /// Its change, in percent, or a dash.
    pub change_pct: String,
    /// Its step.
    pub bucket: Bucket,
}

/// The tiles for `instruments` on `feed`, in the order given.
#[must_use]
pub fn tiles(feed: &Feed, instruments: &[Instrument]) -> Vec<Tile> {
    instruments
        .iter()
        .map(|&instrument| {
            let quote: Quote = quotes::quote(feed, instrument);
            Tile {
                instrument,
                code: instrument.short(),
                ltp: quote.last_text(),
                change_pct: quote.change_pct_text(),
                bucket: Bucket::of(quote.change_pct()),
            }
        })
        .collect()
}

/// The tiles for `quotes`, in the order given: from the test market or the
/// live prices, a symbol without a quote showing a dash for its price and
/// change, on the flat step. No price is made up.
#[must_use]
pub fn tiles_of(quotes: &[(Instrument, Option<Quote>)]) -> Vec<Tile> {
    quotes
        .iter()
        .map(|&(instrument, quote)| {
            let text = |f: fn(&Quote) -> String| {
                quote.as_ref().map_or_else(|| desk::NO_VALUE.to_owned(), f)
            };
            Tile {
                instrument,
                code: instrument.short(),
                ltp: text(Quote::last_text),
                change_pct: text(Quote::change_pct_text),
                bucket: Bucket::of(quote.as_ref().and_then(Quote::change_pct)),
            }
        })
        .collect()
}

/// The source a widget saved, or every symbol in the market.
#[must_use]
pub fn saved_source(saved: Option<&serde_json::Value>) -> Source {
    saved
        .and_then(|v| v.get("source"))
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default()
}

/// How a widget saved its tiles' layout, or all equal and together.
#[must_use]
pub fn saved_arrange(saved: Option<&serde_json::Value>) -> Arrange {
    saved
        .and_then(|v| v.get("arrange"))
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default()
}

/// Every symbol, as the heatmap lists them: the future and each share on
/// any of the watchlists, once.
#[must_use]
pub fn market(lists: &Watchlists) -> Vec<Instrument> {
    let mut symbols = vec![Instrument::NIFTY_FUT];
    for instrument in lists.lists.iter().flat_map(|list| &list.items) {
        if instrument.as_share().is_some() && !symbols.contains(instrument) {
            symbols.push(*instrument);
        }
    }
    symbols
}

#[cfg(test)]
mod tests {
    use super::*;
    use flinttrade_view::theme::{DayResult, ThemeId, palette};
    use time::{Date, Month};

    fn pct(text: &str) -> Option<Decimal> {
        Some(text.parse().expect("decimal"))
    }

    #[test]
    fn the_source_saves_and_old_state_loads() {
        use serde_json::json;
        assert_eq!(saved_source(None), Source::Market);
        assert_eq!(
            saved_source(Some(&json!({ "link": "blue" }))),
            Source::Market
        );
        assert_eq!(
            saved_source(Some(&json!({ "source": { "kind": "watchlist", "id": 2 } }))),
            Source::Watchlist { id: 2 }
        );
        assert_eq!(
            saved_source(Some(&json!({ "source": { "kind": "sector" } }))),
            Source::Market
        );
    }

    #[test]
    fn a_tile_without_a_quote_shows_dashes_on_the_flat_step() {
        let up = Quote {
            last: Decimal::new(10_250, 2),
            prev_close: Some(Decimal::new(10_000, 2)),
        };
        let tiles = tiles_of(&[
            (Instrument::NIFTY_FUT, Some(up)),
            (Instrument::test_share(0), None),
        ]);
        assert_eq!(tiles[0].ltp, "102.50");
        assert_eq!(tiles[0].change_pct, "+2.50%");
        assert_eq!(tiles[0].bucket, Bucket::Up3);
        assert_eq!(tiles[1].ltp, desk::NO_VALUE);
        assert_eq!(tiles[1].change_pct, desk::NO_VALUE);
        assert_eq!(tiles[1].bucket, Bucket::Flat);
    }

    fn known() -> Known {
        let company = |symbol: &str, sector: Option<&str>, crores: Option<i64>| Placed {
            symbol: symbol.to_owned(),
            sector: sector.map(str::to_owned),
            size: crores.map(|c| Decimal::from(c * 10_000_000)),
        };
        Known::of(Companies {
            as_of: Some("2026-12-28".to_owned()),
            companies: vec![
                company("ITC", Some("Consumer"), Some(500)),
                company("INFY", Some("Technology"), Some(700)),
                company("TCS", Some("Technology"), Some(1_200)),
                company("NEW", Some("Power"), None),
                company("TINY", None, Some(90)),
            ],
        })
    }

    fn share(code: &str) -> Instrument {
        Instrument::Share(Share::new(Listed::Nse, code).expect("a share"))
    }

    #[test]
    fn the_largest_companies_come_largest_first() {
        let largest = ["TCS", "INFY", "ITC", "TINY"].map(share);
        assert_eq!(known().largest(), largest);
    }

    #[test]
    fn tiles_go_by_sector_and_size_and_nothing_is_guessed() {
        let shown = ["ITC", "INFY", "NEW", "TINY", "TCS"].map(share);
        let mut shown = shown.to_vec();
        shown.push(Instrument::NIFTY_FUT);
        let at = |by_size, by_sector| {
            let arrange = Arrange { by_size, by_sector };
            places(&shown, arrange, &known())
        };
        let plain = at(false, false);
        assert!(plain.groups.is_empty());
        let order: Vec<_> = (0..6).map(|i| (i, 0, 1)).collect();
        assert_eq!(plain.tiles, order);

        let others = desk::TILES_NOT_PLACED;
        let sized = at(true, false);
        assert_eq!(sized.groups, ["", others]);
        assert_eq!(
            sized.tiles,
            [
                (4, 0, 1_200),
                (1, 0, 700),
                (0, 0, 500),
                (3, 0, 90),
                (2, 1, 0),
                (5, 1, 0)
            ]
        );

        let sectors = at(false, true);
        assert_eq!(sectors.groups, ["Technology", "Consumer", "Power", others]);
        assert_eq!(sectors.tiles[0], (1, 0, 1));

        // Known by its size alone, or its sector alone: with the others.
        let both = at(true, true);
        assert_eq!(both.groups, ["Technology", "Consumer", others]);
        assert_eq!(
            both.tiles,
            [
                (4, 0, 1_200),
                (1, 0, 700),
                (0, 1, 500),
                (3, 2, 90),
                (2, 2, 0),
                (5, 2, 0)
            ]
        );
    }

    #[test]
    fn the_layout_saves_and_old_state_loads() {
        use serde_json::json;
        assert_eq!(saved_arrange(None), Arrange::default());
        assert_eq!(
            saved_arrange(Some(&json!({"link": "blue"}))),
            Arrange::default()
        );
        let arrange = Arrange {
            by_size: true,
            by_sector: false,
        };
        let saved = json!({ "arrange": arrange });
        assert_eq!(saved_arrange(Some(&saved)), arrange);
        assert!(arrange.needs_companies() && !Arrange::default().needs_companies());
        let largest = serde_json::to_value(Source::Largest).expect("json");
        assert_eq!(largest, json!({"kind": "largest"}));
    }

    #[test]
    fn changes_fall_into_seven_steps() {
        assert_eq!(Bucket::of(None), Bucket::Flat);
        assert_eq!(Bucket::of(pct("0")), Bucket::Flat);
        assert_eq!(Bucket::of(pct("0.09")), Bucket::Flat);
        assert_eq!(Bucket::of(pct("-0.09")), Bucket::Flat);
        assert_eq!(Bucket::of(pct("0.1")), Bucket::Up1);
        assert_eq!(Bucket::of(pct("0.99")), Bucket::Up1);
        assert_eq!(Bucket::of(pct("1")), Bucket::Up2);
        assert_eq!(Bucket::of(pct("1.99")), Bucket::Up2);
        assert_eq!(Bucket::of(pct("2")), Bucket::Up3);
        assert_eq!(Bucket::of(pct("12.5")), Bucket::Up3);
        assert_eq!(Bucket::of(pct("-0.1")), Bucket::Down1);
        assert_eq!(Bucket::of(pct("-1")), Bucket::Down2);
        assert_eq!(Bucket::of(pct("-2")), Bucket::Down3);
        assert_eq!(Bucket::of(pct("-40")), Bucket::Down3);
        // Steps sort fall to rise, as the legend lists them.
        let mut sorted = Bucket::ALL;
        sorted.sort();
        assert_eq!(sorted, Bucket::ALL);
    }

    #[test]
    fn tiles_take_the_themes_colours() {
        for theme in [
            ThemeId::Matte,
            ThemeId::Glass,
            ThemeId::Dark,
            ThemeId::Light,
            ThemeId::PnlBased,
        ] {
            let p = palette(theme, DayResult::None);
            assert_eq!(Bucket::Flat.colour(&p), p.base_2);
            // Every tile's text reads on it.
            for b in Bucket::ALL {
                let contrast = b.ink(&p).contrast(b.colour(&p));
                assert!(contrast >= 4.5, "{theme:?} {b:?} {contrast}");
            }
            assert_eq!(Bucket::Up3.colour(&p), Rgba { a: 255, ..p.up });
            assert_eq!(Bucket::Down3.colour(&p), Rgba { a: 255, ..p.down });
            // Stronger steps sit nearer the up or down colour.
            let gap = |a: Rgba, b: Rgba| {
                (i32::from(a.r) - i32::from(b.r)).abs()
                    + (i32::from(a.g) - i32::from(b.g)).abs()
                    + (i32::from(a.b) - i32::from(b.b)).abs()
            };
            let ups: Vec<i32> = [Bucket::Up1, Bucket::Up2, Bucket::Up3]
                .iter()
                .map(|b| gap(b.colour(&p), p.up))
                .collect();
            assert!(ups.windows(2).all(|w| w[0] >= w[1]), "{theme:?} {ups:?}");
            let downs: Vec<i32> = [Bucket::Down1, Bucket::Down2, Bucket::Down3]
                .iter()
                .map(|b| gap(b.colour(&p), p.down))
                .collect();
            assert!(
                downs.windows(2).all(|w| w[0] >= w[1]),
                "{theme:?} {downs:?}"
            );
        }
    }

    #[test]
    fn mixing_runs_from_one_colour_to_the_other() {
        let black = Rgba {
            r: 0,
            g: 0,
            b: 0,
            a: 255,
        };
        let white = Rgba {
            r: 255,
            g: 255,
            b: 255,
            a: 128,
        };
        assert_eq!(mix(black, white, 0), black);
        assert_eq!(mix(black, white, 100), Rgba { a: 255, ..white });
        assert_eq!(
            mix(black, white, 50),
            Rgba {
                r: 128,
                g: 128,
                b: 128,
                a: 255
            }
        );
        assert_eq!(mix(black, white, 200), Rgba { a: 255, ..white });
    }

    #[test]
    fn the_legend_reads_in_en_in() {
        let labels: Vec<String> = Bucket::ALL.iter().map(|b| b.label()).collect();
        assert_eq!(
            labels,
            [
                "below -2.0%",
                "-2.0% to -1.0%",
                "-1.0% to -0.1%",
                "-0.1% to +0.1%",
                "+0.1% to +1.0%",
                "+1.0% to +2.0%",
                "above +2.0%",
            ]
        );
    }

    #[test]
    fn the_market_tiles_follow_the_quotes() {
        let monday = Date::from_calendar_date(2026, Month::December, 14).expect("date");
        let mut feed = Feed::test_market(5, monday);
        for _ in 0..600 {
            feed.step();
        }
        feed.reprice();
        let symbols = crate::scan_view::universe(&feed);
        let all = tiles(&feed, &symbols);
        assert_eq!(all.len(), symbols.len());
        for tile in &all {
            let quote = quotes::quote(&feed, tile.instrument);
            assert_eq!(tile.bucket, Bucket::of(quote.change_pct()));
            assert_eq!(tile.ltp, quote.last_text());
            assert_eq!(tile.code, tile.instrument.short());
        }
        assert!(tiles(&feed, &[]).is_empty());
    }

    #[test]
    fn every_symbol_is_the_future_and_the_watchlists_shares_once() {
        let mut lists = Watchlists::seeded();
        let id = lists.add_list().expect("a list");
        let (amber, dune) = (Instrument::test_share(0), Instrument::test_share(3));
        for instrument in [dune, amber, Instrument::nifty_call(24_000)] {
            lists.add_item(id, instrument).expect("added");
        }
        lists.add_item(1, amber).expect("added");
        let mut expected = lists.list(1).expect("the first").items.clone();
        expected.push(dune);
        assert_eq!(market(&lists), expected);
    }

    #[test]
    fn the_source_saves_by_kind() {
        let market = serde_json::to_value(Source::Market).expect("json");
        assert_eq!(market, serde_json::json!({"kind": "market"}));
        let list = serde_json::to_value(Source::Watchlist { id: 3 }).expect("json");
        assert_eq!(list, serde_json::json!({"kind": "watchlist", "id": 3}));
        let back: Source = serde_json::from_value(list).expect("source");
        assert_eq!(back, Source::Watchlist { id: 3 });
    }
}
