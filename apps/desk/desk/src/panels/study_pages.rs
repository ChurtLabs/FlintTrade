//! The pages of the widgets that study past prices ([`super::study`]):
//! Seasonality, Volatility, Pairs and Sector rotation. Each is made of what
//! [`flinttrade_core::study`] worked out; nothing here reads or keeps
//! anything.

use flinttrade_core::Decimal;
use flinttrade_core::study::{
    pair::Pair,
    rotation::{Place, Point},
    season::Season,
    swings::{self, Swings},
};
use flinttrade_screens::tracking::{
    Tone,
    board::{Cell, Table},
    page::{BarRow, Look, Part, Shade, ShadeCell, ShadeHead, ShadeRow, Tile},
    plot::{Ink, Mark, Series},
};
use flinttrade_view::en_in;
use flinttrade_view::words::study as w;
use rust_decimal::prelude::FromPrimitive as _;
use time::Date;

use crate::{
    page::{Builder, button, column, noted, tab},
    plot_screen::PlotSpec,
    surface_view::{LEAN_AT, Slice, Surface},
    underlying::strike_label,
};

/// How tall a plot is.
const PLOT_H: f32 = 190.0;
/// A gap from here on is worth a word.
const WIDE: f64 = 1.0;
/// Two that agree less than this say little about each other.
const LOOSE: f64 = 0.5;
/// Options are dear above this part of the past spans, and cheap below the
/// rest.
const DEAR: f64 = 0.8;
/// What a pair is balanced against, in rupees.
const BALANCED: f64 = 100_000.0;
/// The week a sector's place is held against.
const WEEKS_BEFORE: usize = 4;

/// What is pressed on the pages.
pub mod press {
    /// The options beside the past.
    pub const PAST: &str = "beside-past";
    /// The options by strike and expiry.
    pub const SURFACE: &str = "surface";
    /// The months of a price.
    pub const MONTHS: &str = "months";
    /// Its weekdays.
    pub const WEEKDAYS: &str = "weekdays";
    /// The month or the day before.
    pub const BEFORE: &str = "before";
    /// The one after.
    pub const AFTER: &str = "after";
    /// Back to every sector.
    pub const SECTORS: &str = "sectors";
    /// One pair, rather than a list.
    pub const TWO: &str = "two";
    /// A watchlist beside itself, by its id.
    pub const LIST: &str = "list-";
    /// A sector, by its code.
    pub const SECTOR: &str = "sector-";
}

/// The months and the weekdays of one price.
#[derive(Clone, Debug, PartialEq)]
pub struct Seasons {
    /// January to December.
    pub months: [Option<Season>; 12],
    /// Monday to Friday.
    pub weekdays: [Option<Season>; 5],
    /// The first day read.
    pub since: Date,
}

/// What options are priced for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Priced {
    /// Percent a year, at the money.
    pub iv: f64,
    /// The day they expire.
    pub expiry: Date,
    /// The trading days until then.
    pub days: usize,
}

/// `value` as the figure it is written from.
fn decimal(value: f64) -> Decimal {
    Decimal::from_f64(value).unwrap_or_default()
}

fn signed(value: f64) -> String {
    format!("{}%", en_in::signed(decimal(value), 1))
}

fn percent(value: f64) -> String {
    en_in::percent(decimal(value), 1)
}

fn number(value: f64, places: u32) -> String {
    en_in::number(decimal(value), places)
}

fn counted(value: usize) -> String {
    en_in::quantity(i64::try_from(value).unwrap_or(i64::MAX))
}

fn way(value: f64) -> Tone {
    if value > 0.0 {
        Tone::Up
    } else if value < 0.0 {
        Tone::Down
    } else {
        Tone::Plain
    }
}

fn tile(label: &str, value: String, tone: Tone, detail: impl Into<String>) -> Tile {
    Tile {
        label: label.to_owned(),
        value,
        tone,
        detail: Some(detail.into()),
    }
}

/// How a price did by month, or by weekday: the one at `at` in full, then
/// all of them beside each other.
pub fn seasons(b: &mut Builder, of: &Seasons, by_day: bool, at: usize) {
    b.controls(
        "by",
        vec![
            tab(press::MONTHS, w::BY_MONTH, !by_day),
            tab(press::WEEKDAYS, w::BY_WEEKDAY, by_day),
        ],
    );
    let (all, names): (&[Option<Season>], &[&str]) = if by_day {
        (&of.weekdays, &w::WEEKDAYS)
    } else {
        (&of.months, &w::MONTHS)
    };
    let at = at.min(names.len() - 1);
    let season = all[at].as_ref();
    b.heading("one", names[at], season.map(|s| w::rose(&share(s))));
    match season.and_then(|s| Some((s, s.best()?, s.worst()?))) {
        None => {
            b.quiet("none", w::NONE_WHOLE);
        }
        Some((season, best, worst)) => {
            let when = |day: Date| {
                if by_day {
                    en_in::date(day)
                } else {
                    day.year().to_string()
                }
            };
            let tiles = vec![
                tile(
                    w::USUAL,
                    fine(season.middle, by_day),
                    way(season.middle),
                    w::HALF_BETTER,
                ),
                tile(w::BEST, signed(best.1), way(best.1), when(best.0)),
                tile(w::WORST, signed(worst.1), way(worst.1), when(worst.0)),
            ];
            b.add("figures", Part::Tiles { tiles });
        }
    }
    b.controls(
        "step",
        vec![
            button(press::BEFORE, w::BEFORE, Look::Outline, at == 0),
            button(press::AFTER, w::AFTER, Look::Outline, at + 1 == names.len()),
        ],
    );
    b.heading(
        "all-heading",
        if by_day {
            w::ALL_WEEKDAYS
        } else {
            w::ALL_MONTHS
        },
        None,
    );
    let largest = all
        .iter()
        .flatten()
        .map(|s| s.middle.abs())
        .fold(0.0, f64::max);
    let rows = all
        .iter()
        .zip(names)
        .filter_map(|(season, name)| {
            let season = season.as_ref()?;
            #[expect(clippy::cast_possible_truncation, reason = "a bar's length")]
            let share_of = if largest > 0.0 {
                (season.middle.abs() / largest) as f32
            } else {
                0.0
            };
            Some(BarRow {
                label: (*name).to_owned(),
                share: share_of,
                value: fine(season.middle, by_day),
                tone: way(season.middle),
                note: Some(share(season)),
            })
        })
        .collect();
    b.add("all", Part::Bars { rows });
    b.quiet("since", w::since(&en_in::date(of.since)));
    if by_day {
        b.quiet("past", w::PAST_ONLY);
    } else {
        b.quiet("few", w::FEW_TIMES);
    }
}

/// How often it rose: `7 of 10`, or a percentage of many times.
fn share(season: &Season) -> String {
    let (rose, of) = (season.rose(), season.times.len());
    if of <= 50 {
        return w::times(rose, of);
    }
    #[expect(clippy::cast_precision_loss, reason = "a few thousand days")]
    let part = rose as f64 / of as f64;
    en_in::percent(decimal(part * 100.0), 0)
}

/// A middle change: a day's is small, so it has one more place.
fn fine(value: f64, by_day: bool) -> String {
    format!(
        "{}%",
        en_in::signed(decimal(value), if by_day { 2 } else { 1 })
    )
}

/// How much a price swings over each span, against the past and against its
/// options.
pub fn cone(b: &mut Builder, of: &[Swings], priced: Option<Priced>) {
    if of.is_empty() {
        b.empty("why", w::TOO_NEW, w::TOO_NEW_DETAIL);
        return;
    }
    if let Some((priced, beside)) = priced.and_then(|p| Some((p, swings::nearest(of, p.days)?))) {
        let under = beside.under(priced.iv);
        let (words, tone) = if under >= DEAR {
            (w::OPTIONS_DEAR, Tone::Warn)
        } else if under <= 1.0 - DEAR {
            (w::OPTIONS_CHEAP, Tone::Good)
        } else {
            (w::OPTIONS_USUAL, Tone::Plain)
        };
        b.text("read", words, tone);
        b.quiet(
            "read-why",
            w::options_beside(
                &en_in::day_month(priced.expiry),
                &percent(priced.iv),
                &en_in::percent(decimal(under * 100.0), 0),
                span_name(beside.days),
            ),
        );
        if under >= DEAR {
            b.quiet("reason", w::DEAR_FOR_A_REASON);
        }
    } else {
        b.quiet("read", w::NO_OPTIONS);
    }
    b.heading("cone-heading", w::CONE, None);
    let line = |value: &dyn Fn(&Swings) -> f64, ink: Ink, dashed: bool| Series {
        values: of.iter().map(|s| Some(value(s))).collect(),
        ink,
        dashed,
        ..Series::default()
    };
    let axis = |v: f64| en_in::percent(decimal(v), 0);
    let mut levels = Vec::new();
    if let Some(priced) = priced {
        levels.push(Mark {
            at: priced.iv,
            ink: Ink::Warn,
            label: w::options_at(&percent(priced.iv)),
            ..Mark::default()
        });
    }
    #[expect(clippy::cast_precision_loss, reason = "at most six")]
    let x_labels = of
        .iter()
        .enumerate()
        // The words at the very ends would be cut off.
        .filter(|(i, _)| *i > 0 && *i + 1 < of.len())
        .map(|(i, s)| (i as f64, span_name(s.days).to_owned()))
        .collect();
    let plot = PlotSpec::lines(
        of.len(),
        vec![
            line(&|s| s.at(0.0), Ink::Dim, false),
            line(&|s| s.at(0.5), Ink::Dim, true),
            line(&|s| s.at(1.0), Ink::Dim, false),
            line(&|s| s.now, Ink::Accent, false),
        ],
        &axis,
    )
    .levels(levels)
    .x_labels(x_labels)
    .finish();
    b.add(
        "cone",
        Part::Plot {
            plot: Box::new(plot),
            height: PLOT_H,
        },
    );
    b.quiet("lines", w::CONE_LINES);
    let rows = of
        .iter()
        .map(|s| {
            vec![
                Cell::plain(span_name(s.days)),
                Cell::plain(percent(s.now)),
                Cell::plain(percent(s.at(0.5))),
                Cell::plain(format!("{} – {}", percent(s.at(0.0)), percent(s.at(1.0)))),
            ]
        })
        .collect();
    b.table(
        "spans",
        Table {
            columns: vec![
                column(w::SPAN, 78.0, false),
                column(w::NOW, 62.0, false),
                column(w::MIDDLE, 62.0, false),
                column(w::RANGE, 116.0, true),
            ],
            rows,
        },
    );
    b.quiet("past", w::PAST_ONLY);
}

/// The two ways to look at a price's options.
pub fn volatility_tabs(b: &mut Builder, surface: bool) {
    b.controls(
        "ways",
        vec![
            tab(press::PAST, w::BESIDE_PAST, !surface),
            tab(press::SURFACE, w::SURFACE, surface),
        ],
    );
}

/// What the options are priced for at every strike and expiry shown; `None`
/// while none has a price.
pub fn surface(b: &mut Builder, of: Option<&Surface>) {
    let Some((of, [near, rest @ ..])) = of.map(|of| (of, of.slices.as_slice())) else {
        b.empty("why", w::NO_SURFACE, w::NO_SURFACE_DETAIL);
        return;
    };
    let day = |slice: &Slice| en_in::day_month(slice.day);
    let far = rest.last();
    if let (Some(far), Some(now)) = (far, near.at_money())
        && let Some(then) = far.at_money()
    {
        let (words, tone) = if now - then >= WIDE {
            (w::NEAR_DEARER, Tone::Warn)
        } else if then - now >= WIDE {
            (w::LATER_DEARER, Tone::Plain)
        } else {
            (w::EVEN, Tone::Plain)
        };
        b.text("read", words, tone);
        let mut why = w::near_and_far(&day(near), &percent(now), &day(far), &percent(then));
        if now - then >= WIDE {
            why.push(' ');
            why.push_str(w::NEAR_FOR_A_REASON);
        }
        b.quiet("read-why", why);
    }
    // The nearest expiry that reaches far enough either way.
    if let Some((slice, lean)) = of.slices.iter().find_map(|s| Some((s, s.lean()?))) {
        let (gap, away) = (
            number(lean.abs(), 1),
            en_in::percent(decimal(LEAN_AT * 100.0), 0),
        );
        b.quiet(
            "lean",
            if lean >= 0.0 {
                w::puts_dearer(&day(slice), &gap, &away)
            } else {
                w::calls_dearer(&day(slice), &gap, &away)
            },
        );
    }
    b.heading("grid-heading", w::SURFACE_GRID, None);
    b.add("grid", grid(of));
    b.quiet("grid-read", w::SURFACE_READ);
    let axis = |v: f64| en_in::percent(decimal(v), 0);
    #[expect(clippy::cast_precision_loss, reason = "at most thirteen")]
    let place = |i: usize| i as f64;
    if far.is_some() {
        b.heading("term-heading", w::SURFACE_TERM, None);
        let last = of.slices.len() - 1;
        let plot = PlotSpec::lines(
            of.slices.len(),
            vec![Series {
                values: of.slices.iter().map(Slice::at_money).collect(),
                ink: Ink::Accent,
                ..Series::default()
            }],
            &axis,
        )
        .min_span(WIDE * 2.0)
        .x_labels(
            of.slices
                .iter()
                .enumerate()
                // The words at the very ends would be cut off.
                .filter(|(i, _)| last < 2 || (*i > 0 && *i < last))
                .map(|(i, slice)| (place(i), day(slice)))
                .collect(),
        )
        .finish();
        b.add("term", plot_part(plot));
    }
    if of.strikes.len() > 1 {
        b.heading("strikes-heading", w::SURFACE_STRIKES, None);
        let line = |slice: &Slice, ink| Series {
            values: of.strikes.iter().map(|strike| slice.at(*strike)).collect(),
            ink,
            ..Series::default()
        };
        let plot = PlotSpec::lines(
            of.strikes.len(),
            far.map(|far| line(far, Ink::Dim))
                .into_iter()
                .chain([line(near, Ink::Accent)])
                .collect(),
            &axis,
        )
        .min_span(WIDE * 2.0)
        .x_labels(
            of.strikes
                .iter()
                .enumerate()
                .filter(|(i, _)| i % 3 == 0 && *i > 0 && *i + 1 < of.strikes.len())
                .map(|(i, strike)| (place(i), strike_label(*strike)))
                .collect(),
        )
        .finish();
        b.add("strikes", plot_part(plot));
        if let Some(far) = far {
            b.quiet("strikes-read", w::two_lines(&day(near), &day(far)));
        }
    }
}

fn plot_part(plot: flinttrade_screens::tracking::plot::Plot) -> Part {
    Part::Plot {
        plot: Box::new(plot),
        height: PLOT_H,
    }
}

/// Every strike down and every expiry across, the dearest the strongest.
fn grid(of: &Surface) -> Part {
    let all = || of.slices.iter().flat_map(|s| &s.points).map(|(_, iv)| *iv);
    let (low, high) = (
        all().fold(f64::INFINITY, f64::min),
        all().fold(f64::NEG_INFINITY, f64::max),
    );
    let strength = |iv: f64| {
        let part = (iv - low) / (high - low).max(WIDE);
        // One to nine, so that even the cheapest has a colour.
        (1..=8_u8)
            .rfind(|n| part >= f64::from(*n) / 8.0)
            .map_or(1, |n| n + 1)
    };
    Part::Shades {
        heads: of
            .slices
            .iter()
            .map(|slice| ShadeHead {
                text: en_in::day_month(slice.day),
                over: 1,
            })
            .collect(),
        rows: of
            .strikes
            .iter()
            .map(|strike| ShadeRow {
                label: strike_label(*strike),
                marked: (strike - of.centre).abs() < 1e-6,
                apart: false,
                cells: of
                    .slices
                    .iter()
                    .map(|slice| {
                        let iv = slice.at(*strike);
                        ShadeCell {
                            parts: vec![Shade {
                                text: iv.map(|iv| number(iv, 1)).unwrap_or_default(),
                                tone: Tone::Warn,
                                strength: iv.map_or(0, strength),
                            }],
                            ringed: false,
                        }
                    })
                    .collect(),
            })
            .collect(),
    }
}

fn span_name(days: usize) -> &'static str {
    let at = swings::SPANS.iter().position(|span| *span == days);
    at.map_or("", |at| w::SPANS[at])
}

/// How `one` and `other` moved beside each other, and the gap now.
pub fn pair(b: &mut Builder, one: &str, other: &str, of: &Pair) {
    let gap = of.gap();
    let loose = of.agree < LOOSE;
    if loose {
        b.text("read", w::LOOSE, Tone::Warn);
    } else if gap >= WIDE {
        b.text("read", w::dear(one, other), Tone::Plain);
    } else if gap <= -WIDE {
        b.text("read", w::cheap(one, other), Tone::Plain);
    } else {
        b.text("read", w::NEAR_USUAL, Tone::Plain);
    }
    let halves = of.halves_in.map_or_else(
        || (w::NOT_CLOSING.to_owned(), String::new()),
        |days| (number(days.max(1.0), 0), w::TRADING_DAYS.to_owned()),
    );
    let tiles = vec![
        tile(
            w::AGREE,
            number(of.agree, 2),
            if loose { Tone::Warn } else { Tone::Plain },
            w::AGREE_MEANS,
        ),
        tile(
            w::GAP,
            en_in::signed(decimal(gap), 1),
            Tone::Plain,
            w::GAP_MEANS,
        ),
        tile(w::HALVES, halves.0, Tone::Plain, halves.1),
    ];
    b.add("figures", Part::Tiles { tiles });
    b.heading("gap-heading", w::GAP_LINE, None);
    let axis = |v: f64| en_in::signed(decimal(v), 0);
    let level = |at: f64| Mark {
        at,
        ink: Ink::Dim,
        ..Mark::default()
    };
    let last = of.gaps.len().saturating_sub(1);
    let x_labels = [1, 2, 3]
        .into_iter()
        .filter_map(|quarter| {
            let at = last * quarter / 4;
            #[expect(clippy::cast_precision_loss, reason = "a few hundred days")]
            let slot = at as f64;
            Some((slot, en_in::date(of.gaps.get(at)?.0)))
        })
        .collect();
    let plot = PlotSpec::lines(
        of.gaps.len(),
        vec![Series {
            values: of.gaps.iter().map(|(_, gap)| Some(*gap)).collect(),
            ink: Ink::Accent,
            ..Series::default()
        }],
        &axis,
    )
    .levels(vec![level(-2.0), level(0.0), level(2.0)])
    .x_labels(x_labels)
    .finish();
    b.add(
        "gap",
        Part::Plot {
            plot: Box::new(plot),
            height: PLOT_H,
        },
    );
    if !loose && of.ratio > 0.0 {
        let amount = en_in::rupees(decimal(BALANCED * of.ratio), 0);
        b.quiet("balance", w::balance(one, other, &amount));
    }
    b.quiet("days", w::both_traded(&counted(of.gaps.len())));
    b.quiet("widen", w::CAN_WIDEN);
}

/// The shares of a list beside each other.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Together {
    /// Their codes.
    pub codes: Vec<String>,
    /// How closely each agrees with each, in the order of the codes; `None`
    /// on the diagonal and where too few days say.
    pub agree: Vec<Vec<Option<f64>>>,
    /// The codes with no figure at all.
    pub without: Vec<String>,
}

/// One pair, or one of the `lists`, `chosen` being a list's id.
pub fn pair_tabs(b: &mut Builder, lists: &[(u32, String)], chosen: Option<u32>) {
    let mut tabs = vec![tab(press::TWO, w::TWO, chosen.is_none())];
    tabs.extend(
        lists
            .iter()
            .map(|(id, name)| tab(&format!("{}{id}", press::LIST), name, chosen == Some(*id))),
    );
    b.controls("ways", tabs);
}

/// How closely the shares of a list move together, `of` being how many the
/// whole list has.
pub fn together(b: &mut Builder, all: &Together, of: usize) {
    let codes = &all.codes;
    let most = (0..codes.len())
        .flat_map(|i| (i + 1..codes.len()).map(move |j| (i, j)))
        .filter_map(|(i, j)| Some((all.agree[i][j]?, i, j)))
        .max_by(|a, b| a.0.total_cmp(&b.0));
    if let Some((_, i, j)) = most.filter(|(agree, ..)| *agree >= LOOSE) {
        b.text("read", w::most_alike(&codes[i], &codes[j]), Tone::Plain);
    }
    b.heading("together-heading", w::TOGETHER, None);
    b.add(
        "together",
        Part::Shades {
            // Numbers, as codes cut short would look alike.
            heads: (1..=codes.len())
                .map(|number| ShadeHead {
                    text: counted(number),
                    over: 1,
                })
                .collect(),
            rows: codes
                .iter()
                .zip(&all.agree)
                .zip(1_usize..)
                .map(|((code, agree), number)| ShadeRow {
                    label: format!("{number} {code}"),
                    cells: agree.iter().map(|agree| agreeing(*agree)).collect(),
                    ..ShadeRow::default()
                })
                .collect(),
        },
    );
    b.quiet("together-read", w::TOGETHER_READ);
    let shown = codes.len() + all.without.len();
    if of > shown {
        b.quiet("first", w::first_of(&counted(shown), &counted(of)));
    }
    if !all.without.is_empty() {
        b.quiet("without", w::without_prices(&all.without.join(", ")));
    }
    b.quiet("past", w::PAST_ONLY);
}

/// A figure from -1 to 1, the further from nothing the stronger.
fn agreeing(agree: Option<f64>) -> ShadeCell {
    let strength = match agree.map_or(0.0, f64::abs) {
        far if far >= 0.75 => 3,
        far if far >= 0.5 => 2,
        far if far >= 0.25 => 1,
        _ => 0,
    };
    ShadeCell {
        parts: vec![Shade {
            text: agree.map(|agree| number(agree, 2)).unwrap_or_default(),
            tone: agree.map_or(Tone::Plain, way),
            strength,
        }],
        ringed: false,
    }
}

/// One sector's weeks, oldest first.
#[derive(Clone, Debug, PartialEq)]
pub struct Sector {
    /// Its index's code.
    pub code: &'static str,
    /// Its name.
    pub name: &'static str,
    /// Its weeks; none when they could not be read.
    pub weeks: Vec<Point>,
}

const fn place_words(place: Place) -> (&'static str, &'static str) {
    match place {
        Place::Leading => (w::LEADING, w::LEADING_MEANS),
        Place::Weakening => (w::WEAKENING, w::WEAKENING_MEANS),
        Place::Improving => (w::IMPROVING, w::IMPROVING_MEANS),
        Place::Lagging => (w::LAGGING, w::LAGGING_MEANS),
    }
}

/// Every sector where it stands, or the weeks of the one coded `on`.
pub fn rotation(b: &mut Builder, sectors: &[Sector], on: Option<&str>) {
    let chosen = on.and_then(|on| sectors.iter().find(|s| s.code == on && s.weeks.len() > 1));
    if let Some(sector) = chosen {
        one_sector(b, sector);
        return;
    }
    for place in [
        Place::Leading,
        Place::Improving,
        Place::Weakening,
        Place::Lagging,
    ] {
        let mut here: Vec<(&Sector, Point)> = sectors
            .iter()
            .filter_map(|s| Some((s, *s.weeks.last()?)))
            .filter(|(_, now)| now.place() == place)
            .collect();
        if here.is_empty() {
            continue;
        }
        here.sort_by(|a, b| b.1.strength.total_cmp(&a.1.strength));
        let (name, means) = place_words(place);
        b.heading(name, name, Some(means.to_owned()));
        let rows = here
            .into_iter()
            .map(|(sector, now)| {
                let before = sector
                    .weeks
                    .len()
                    .checked_sub(WEEKS_BEFORE + 1)
                    .map(|at| sector.weeks[at].place());
                let was = before.map(|before| {
                    if before == place {
                        w::SINCE_BEFORE.to_owned()
                    } else {
                        w::was(&place_words(before).0.to_lowercase())
                    }
                });
                let mut name = noted(sector.name, was, Tone::Plain);
                name.press = Some(format!("{}{}", press::SECTOR, sector.code));
                vec![
                    name,
                    Cell::plain(number(now.strength, 1)),
                    Cell::plain(number(now.pace, 1)),
                ]
            })
            .collect();
        b.table(
            &format!("{name}-list"),
            Table {
                columns: vec![
                    column(w::SECTOR, 160.0, true),
                    column(w::STRENGTH, 78.0, false),
                    column(w::PACE, 64.0, false),
                ],
                rows,
            },
        );
    }
    let missing: Vec<&str> = sectors
        .iter()
        .filter(|s| s.weeks.is_empty())
        .map(|s| s.name)
        .collect();
    if !missing.is_empty() {
        b.warning("missing", w::left_out(&missing.join(", ")));
    }
    b.quiet("means", w::ROTATION_MEANS);
    b.quiet("past", w::PAST_ONLY);
}

fn one_sector(b: &mut Builder, sector: &Sector) {
    b.controls(
        "back",
        vec![button(press::SECTORS, w::ALL_SECTORS, Look::Outline, false)],
    );
    let Some(now) = sector.weeks.last() else {
        return;
    };
    let (place, means) = place_words(now.place());
    b.heading("one", sector.name, Some(place.to_owned()));
    let tiles = vec![
        tile(w::STRENGTH, number(now.strength, 1), Tone::Plain, means),
        tile(
            w::PACE,
            number(now.pace, 1),
            Tone::Plain,
            en_in::date(now.day),
        ),
    ];
    b.add("figures", Part::Tiles { tiles });
    let line = |value: fn(&Point) -> f64, ink: Ink| Series {
        values: sector.weeks.iter().map(|p| Some(value(p))).collect(),
        ink,
        ..Series::default()
    };
    let axis = |v: f64| number(v, 0);
    let middle = sector.weeks.len() / 2;
    #[expect(clippy::cast_precision_loss, reason = "a few weeks")]
    let x_labels = vec![(middle as f64, en_in::day_month(sector.weeks[middle].day))];
    let plot = PlotSpec::lines(
        sector.weeks.len(),
        vec![
            line(|p| p.pace, Ink::Dim),
            line(|p| p.strength, Ink::Accent),
        ],
        &axis,
    )
    .levels(vec![Mark {
        at: 100.0,
        ink: Ink::Dim,
        ..Mark::default()
    }])
    .x_labels(x_labels)
    .finish();
    b.add(
        "weeks",
        Part::Plot {
            plot: Box::new(plot),
            height: PLOT_H,
        },
    );
    b.quiet("lines", w::ROTATION_LINES);
    b.quiet("past", w::PAST_ONLY);
}

#[cfg(test)]
mod tests {
    use super::*;
    use flinttrade_screens::tracking::page::{Block, Page};
    use time::macros::date;

    fn made(fill: impl FnOnce(&mut Builder)) -> Vec<Block> {
        let mut b = Builder::widget();
        fill(&mut b);
        let page: Page = b.finish();
        page.blocks
    }

    fn part<'a>(blocks: &'a [Block], id: &str) -> Option<&'a Part> {
        blocks.iter().find(|b| b.id == id).map(|b| &b.part)
    }

    fn text(blocks: &[Block], id: &str) -> String {
        match part(blocks, id) {
            Some(Part::Text { text, .. }) => text.clone(),
            other => panic!("{id}: {other:?}"),
        }
    }

    fn tiles(blocks: &[Block]) -> Vec<String> {
        match part(blocks, "figures") {
            Some(Part::Tiles { tiles }) => tiles.iter().map(|t| t.value.clone()).collect(),
            other => panic!("{other:?}"),
        }
    }

    #[::core::prelude::v1::test]
    fn a_month_says_how_often_it_rose_and_all_stand_beside_it() {
        let season = |changes: &[f64], middle| Season {
            times: changes
                .iter()
                .zip(2020..)
                .map(|(c, y)| {
                    (
                        Date::from_calendar_date(y, time::Month::May, 31).expect("day"),
                        *c,
                    )
                })
                .collect(),
            middle,
        };
        let mut of = Seasons {
            months: std::array::from_fn(|_| None),
            weekdays: std::array::from_fn(|_| None),
            since: date!(2020 - 01 - 01),
        };
        of.months[4] = Some(season(&[4.0, -2.0, 1.0], 1.0));
        of.months[5] = Some(season(&[-2.0], -2.0));
        let may = made(|b| seasons(b, &of, false, 4));
        assert_eq!(tiles(&may), ["+1.0%", "+4.0%", "-2.0%"]);
        let Some(Part::Bars { rows }) = part(&may, "all") else {
            panic!("no bars");
        };
        // Only the months read, each against the largest.
        assert_eq!(rows.len(), 2);
        assert!((rows[0].share - 0.5).abs() < 1e-6 && (rows[1].share - 1.0).abs() < 1e-6);
        // One never seen whole says so.
        let january = made(|b| seasons(b, &of, false, 0));
        assert_eq!(text(&january, "none"), w::NONE_WHOLE);
        // A weekday counts in the hundreds, so it is a percentage.
        of.weekdays[4] = Some(season(&[1.0; 60], 0.04));
        let friday = made(|b| seasons(b, &of, true, 9));
        assert_eq!(tiles(&friday)[0], "+0.04%");
        assert!(matches!(part(&friday, "one"),
            Some(Part::Heading { aside: Some(aside), .. }) if aside == "rose 100%"));
    }

    #[::core::prelude::v1::test]
    fn the_surface_says_which_expiry_and_which_side_is_dear() {
        let slice = |day, points: [f64; 3]| Slice {
            day,
            money: 1_000.0,
            points: [950.0, 1_000.0, 1_050.0].into_iter().zip(points).collect(),
        };
        let near = slice(date!(2027 - 01 - 05), [22.0, 18.0, 17.0]);
        let far = slice(date!(2027 - 03 - 30), [15.0, 14.0, 14.0]);
        let of = |slices: &[&Slice]| Surface {
            strikes: vec![950.0, 1_000.0, 1_050.0],
            centre: 1_000.0,
            slices: slices.iter().map(|s| (*s).clone()).collect(),
        };
        let page = made(|b| surface(b, Some(&of(&[&near, &far]))));
        assert_eq!(text(&page, "read"), w::NEAR_DEARER);
        assert_eq!(text(&page, "lean"), w::puts_dearer("5 Jan", "3.0", "3%"));
        let Some(Part::Shades { heads, rows }) = part(&page, "grid") else {
            panic!("no grid");
        };
        assert_eq!((heads.len(), rows.len()), (2, 3));
        assert!(rows[1].marked && !rows[0].marked);
        let cell = |row: usize, at: usize| rows[row].cells[at].parts[0].clone();
        assert_eq!((cell(0, 0).text.as_str(), cell(0, 0).strength), ("22.0", 9));
        assert_eq!((cell(1, 1).text.as_str(), cell(1, 1).strength), ("14.0", 1));
        assert!(matches!(part(&page, "term"), Some(Part::Plot { .. })));
        let turned = made(|b| surface(b, Some(&of(&[&far, &near]))));
        assert_eq!(text(&turned, "read"), w::LATER_DEARER);
        // One expiry has nothing to be held against.
        let one = made(|b| surface(b, Some(&of(&[&near]))));
        assert!(part(&one, "read").is_none() && part(&one, "term").is_none());
        assert!(part(&one, "grid").is_some());
        assert!(matches!(part(&one, "strikes"), Some(Part::Plot { .. })));
        assert!(matches!(
            part(&made(|b| surface(b, None)), "why"),
            Some(Part::Empty { .. })
        ));
    }

    #[::core::prelude::v1::test]
    fn options_are_held_against_the_span_they_have_left() {
        let span = |days, low: f64| Swings {
            days,
            now: low + 5.0,
            sorted: (0..=10).map(|n| low + f64::from(n)).collect(),
        };
        let of = [span(5, 10.0), span(21, 30.0)];
        let priced = |iv, days| Priced {
            iv,
            expiry: date!(2027 - 01 - 07),
            days,
        };
        let read = |p| text(&made(|b| cone(b, &of, p)), "read");
        assert_eq!(read(Some(priced(25.0, 5))), w::OPTIONS_DEAR);
        assert_eq!(read(Some(priced(25.0, 20))), w::OPTIONS_CHEAP);
        assert_eq!(read(Some(priced(15.0, 5))), w::OPTIONS_USUAL);
        assert_eq!(read(None), w::NO_OPTIONS);
        assert!(matches!(
            part(&made(|b| cone(b, &[], None)), "why"),
            Some(Part::Empty { .. })
        ));
    }

    #[::core::prelude::v1::test]
    fn a_pair_says_which_is_dear_unless_they_hardly_agree() {
        let of = |agree, gap| Pair {
            agree,
            ratio: 0.8,
            gaps: vec![(date!(2026 - 12 - 29), 0.0), (date!(2026 - 12 - 30), gap)],
            halves_in: Some(6.2),
        };
        let read = |p: &Pair| text(&made(|b| pair(b, "ONE", "TWO", p)), "read");
        assert_eq!(read(&of(0.9, 2.1)), "ONE is dear beside TWO");
        assert_eq!(read(&of(0.9, -1.4)), "ONE is cheap beside TWO");
        assert_eq!(read(&of(0.9, 0.3)), w::NEAR_USUAL);
        let loose = made(|b| pair(b, "ONE", "TWO", &of(0.2, 3.0)));
        assert_eq!(text(&loose, "read"), w::LOOSE);
        assert!(part(&loose, "balance").is_none());
        let close = made(|b| pair(b, "ONE", "TWO", &of(0.9, 2.1)));
        assert_eq!(tiles(&close), ["0.90", "+2.1", "6"]);
        assert_eq!(
            text(&close, "balance"),
            "₹1,00,000 of ONE is balanced by ₹80,000 of TWO."
        );
    }

    #[::core::prelude::v1::test]
    fn sectors_are_grouped_by_where_they_stand_and_open_on_a_press() {
        let weeks = |last: (f64, f64), before: (f64, f64)| {
            (0..6)
                .map(|n| {
                    let (strength, pace) = if n < 3 { before } else { last };
                    Point {
                        day: date!(2026 - 11 - 20) + time::Duration::weeks(n),
                        strength,
                        pace,
                    }
                })
                .collect::<Vec<_>>()
        };
        let sector = |code, name, weeks| Sector { code, name, weeks };
        let all = [
            sector("NIFTYIT", "IT", weeks((102.0, 101.0), (98.0, 101.0))),
            sector("BANKNIFTY", "Banks", weeks((98.0, 99.0), (98.0, 99.0))),
            sector("NIFTYAUTO", "Autos", Vec::new()),
        ];
        let page = made(|b| rotation(b, &all, None));
        let first = |id: &str| match part(&page, id) {
            Some(Part::Table { table }) => table.rows[0][0].clone(),
            other => panic!("{other:?}"),
        };
        let leading = first("Leading-list");
        assert_eq!(leading.text, "IT");
        assert_eq!(leading.note.as_deref(), Some("4 weeks ago: improving"));
        assert_eq!(first("Lagging-list").note.as_deref(), Some(w::SINCE_BEFORE));
        assert_eq!(text(&page, "missing"), "Not read yet: Autos.");
        let press = leading.press.expect("a press");
        let code = press.strip_prefix(press::SECTOR);
        let it = made(|b| rotation(b, &all, code));
        assert!(part(&it, "weeks").is_some() && part(&it, "back").is_some());
        // One that could not be read shows them all.
        assert!(part(&made(|b| rotation(b, &all, Some("NIFTYAUTO"))), "means").is_some());
    }

    #[::core::prelude::v1::test]
    fn a_list_names_the_two_most_alike_and_shades_both_ways() {
        let all = Together {
            codes: ["TCS", "INFY", "GOLDBEES"].map(str::to_owned).to_vec(),
            agree: vec![
                vec![None, Some(0.81), Some(-0.3)],
                vec![Some(0.81), None, Some(0.1)],
                vec![Some(-0.3), Some(0.1), None],
            ],
            without: vec!["NEWCO".to_owned()],
        };
        let page = made(|b| together(b, &all, 12));
        assert_eq!(text(&page, "read"), w::most_alike("TCS", "INFY"));
        let Some(Part::Shades { heads, rows }) = part(&page, "together") else {
            panic!("no table");
        };
        assert_eq!((heads.len(), rows.len()), (3, 3));
        assert_eq!(
            (heads[2].text.as_str(), rows[2].label.as_str()),
            ("3", "3 GOLDBEES")
        );
        let cell = |row: usize, at: usize| rows[row].cells[at].parts[0].clone();
        assert_eq!((cell(0, 1).tone, cell(0, 1).strength), (Tone::Up, 3));
        assert_eq!((cell(0, 2).tone, cell(0, 2).strength), (Tone::Down, 1));
        assert_eq!((cell(0, 0).text.as_str(), cell(0, 0).strength), ("", 0));
        assert_eq!(cell(1, 2).strength, 0);
        assert!(part(&page, "first").is_some() && part(&page, "without").is_some());
        // All of a short list is shown, and loose ones are not called alike.
        let loose = Together {
            agree: vec![vec![None, Some(0.2)], vec![Some(0.2), None]],
            codes: ["TCS", "ITC"].map(str::to_owned).to_vec(),
            without: Vec::new(),
        };
        let page = made(|b| together(b, &loose, 2));
        assert!(part(&page, "read").is_none() && part(&page, "first").is_none());
    }
}
