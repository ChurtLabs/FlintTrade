//! The heatmap widget: one tile per symbol, together filling the widget, all
//! the same size or each as large as its company, and by sector where asked,
//! coloured by its change from the previous close in seven steps of the theme's rise
//! and fall colours, with a legend of the steps, under a menu of which
//! symbols it shows.
//!
//! The tiles are kept by their symbol's key: a price tick changes a tile's
//! figures and step in place, and only a symbol that comes or goes makes or
//! drops a tile. The steps' colours are the host's theme tokens
//! ([`crate::theme::heat_token`]), so a theme change needs no new tiles. A
//! press on a tile asks the host to show that symbol on the widget's link
//! colour. Nothing here places an order.

use nsh_base::{menu, menu_item, menu_separator, theme};
use nsh_core::prelude::*;
use serde::{Deserialize, Serialize};

use super::options::{Choice, pill_words, segmented, toggle_pill};
use super::{Action, empty_state, numbers, post};
use crate::chrome::token;
use crate::icons::{Glyph, icon_in};
use crate::look::{LOOK_TOKENS, size};
use crate::theme::{heat_ink_token, heat_token};

/// How many steps a change falls into, fall to rise.
pub const STEPS: usize = 7;

/// The least a tile may measure; with no room for that, the tiles scroll.
const LEAST_W: f32 = 72.0;
const LEAST_H: f32 = 44.0;

/// The gap between two tiles.
const GAP: f32 = 2.0;

/// How many columns and rows of tiles fill a room `w` by `h` with `n`
/// tiles nearest to three wide for every two high.
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
fn grid(n: usize, w: f32, h: f32) -> (usize, usize) {
    let n = n.max(1);
    if w <= 0.0 || h <= 0.0 {
        return (1, n);
    }
    let most = ((w / LEAST_W) as usize).clamp(1, n);
    let shape = |columns: usize| {
        let rows = n.div_ceil(columns);
        let ratio = (w / columns as f32) / (h / rows as f32) / 1.5;
        let empty = (columns * rows - n) as f32 / n as f32;
        ratio.max(1.0 / ratio) + empty
    };
    let columns = (1..=most)
        .min_by(|&a, &b| shape(a).total_cmp(&shape(b)))
        .unwrap_or(1);
    (columns, n.div_ceil(columns))
}

/// What the widget draws.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "shows", rename_all = "snake_case")]
pub enum Heatmap {
    /// No prices at all: a heading and where prices come from, in place of
    /// the whole widget.
    NoData {
        /// The heading.
        heading: String,
        /// Where prices come from.
        detail: String,
    },
    /// The tiles (boxed: the larger).
    Map(Box<Map>),
}

impl Default for Heatmap {
    fn default() -> Self {
        Self::Map(Box::default())
    }
}

/// The tiles, their source and the legend.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Map {
    /// The words before the source's menu.
    pub source_label: String,
    /// The source's name, on its menu's button.
    pub source: String,
    /// The sources the menu offers: every symbol and the largest companies,
    /// then each watchlist under [`Map::lists_heading`].
    pub sources: Vec<Source>,
    /// The heading over the watchlists in the menu.
    pub lists_heading: String,
    /// The sizes offered: all equal, then by company.
    pub sizes: Vec<Choice>,
    /// The words on the switch that puts a sector's tiles together.
    pub by_sector_label: String,
    /// That switch is on.
    pub by_sector: bool,
    /// The groups the tiles are in, the first at the top left; none when
    /// they are not in any.
    pub groups: Vec<String>,
    /// The tiles are as large as [`Tile::size`] says, not all the same.
    pub sized: bool,
    /// The tiles, in order, those of a group together.
    pub tiles: Vec<Tile>,
    /// The key of the tile on the widget's link colour.
    pub chosen: Option<String>,
    /// The link colour's token, for the chosen tile's border.
    pub link: Option<String>,
    /// What shows when there are no tiles.
    pub empty: String,
    /// The legend's heading.
    pub legend_label: String,
    /// The steps' ranges, fall to rise ([`STEPS`] of them).
    pub legend: Vec<String>,
    /// The note at the foot.
    pub detail: String,
}

/// One source of the menu.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    /// Its name.
    pub label: String,
    /// It is the one shown.
    pub chosen: bool,
    /// It is a watchlist, under [`Map::lists_heading`].
    #[serde(default)]
    pub list: bool,
}

/// One tile.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tile {
    /// What a press names to the host, and what keeps the tile.
    pub key: String,
    /// The symbol's short code.
    pub code: String,
    /// The last price, or a dash.
    pub ltp: String,
    /// The change %, or a dash.
    pub change_pct: String,
    /// Its step, 0 (a big fall) to 6 (a big rise); 3 is flat.
    pub step: usize,
    /// Its place in [`Map::groups`].
    #[serde(default)]
    pub group: usize,
    /// How large it is beside the others, in any unit; 0 when not known.
    #[serde(default)]
    pub size: u32,
}

/// The colour of step `step`'s ground, or its ink.
fn step_colour(step: usize, ink: bool) -> AdaptiveColor {
    let t = theme();
    let name = if ink {
        heat_ink_token(step.min(STEPS - 1))
    } else {
        heat_token(step.min(STEPS - 1))
    };
    t.color(&name)
        .unwrap_or(if ink { t.foreground } else { t.muted })
}

/// The heatmap `heat` holds, for the widget `key`.
pub(super) fn draw(key: String, heat: Memo<Heatmap>) -> AnyElement {
    let no_data = computed(move || heat.with(|h| matches!(h, Heatmap::NoData { .. })));
    let map = computed(move || match heat.with(Clone::clone) {
        Heatmap::Map(m) => *m,
        Heatmap::NoData { .. } => Map::default(),
    });
    dynamic(move || {
        if no_data.get() {
            let words = move || match heat.with(Clone::clone) {
                Heatmap::NoData { heading, detail } => (heading, detail),
                Heatmap::Map(_) => (String::new(), String::new()),
            };
            return empty_state(move || words().0, move || words().1)
                .test_id("heat-no-data")
                .into_element();
        }
        let (k1, k2) = (key.clone(), key.clone());
        let menu = computed(move || {
            map.with(|m| {
                (
                    m.source_label.clone(),
                    m.source.clone(),
                    m.sources.clone(),
                    m.lists_heading.clone(),
                    m.sizes.clone(),
                    (m.by_sector_label.clone(), m.by_sector),
                )
            })
        });
        let empty = computed(move || map.with(|m| m.tiles.is_empty()));
        let tiles = computed(move || map.with(|m| m.tiles.clone()));
        let chosen = computed(move || map.with(|m| (m.chosen.clone(), m.link.clone())));
        let legend = computed(move || map.with(|m| (m.legend_label.clone(), m.legend.clone())));
        view()
            .size_full()
            .flex_col()
            .child(dynamic(move || {
                let (label, source, sources, heading, sizes, sector) = menu.get();
                source_bar(k1.clone(), label, source, sources, heading, sizes, sector)
            }))
            .child(dynamic(move || {
                if empty.get() {
                    return text(move || map.with(|m| m.empty.clone()))
                        .flex_1()
                        .p_4()
                        .self_center()
                        .text_center()
                        .text_xs()
                        .text_color(move || theme().muted_foreground)
                        .into_element();
                }
                let key = k2.clone();
                let room = signal((0.0_f32, 0.0_f32));
                // A tick changes none of this, so the tiles stay where they are.
                let placed = computed(move || {
                    map.with(|m| {
                        let tiles: Vec<_> = m.tiles.iter().map(|t| (t.group, t.size)).collect();
                        (tiles, m.groups.clone(), m.sized)
                    })
                });
                let fit = computed(move || {
                    let (w, h) = room.get();
                    placed.with(|(tiles, groups, sized)| lay_out(tiles, groups, *sized, w, h))
                });
                let heads = computed(move || fit.with(|f| f.heads.clone()));
                view()
                    .flex_1()
                    .min_h_0()
                    .p_1()
                    .child(
                        scroll()
                            .test_id("heat-tiles")
                            .flex_1()
                            .min_h_0()
                            .on_layout(move |b: &Bounds<Points>| {
                                room.set((b.size.width.0, b.size.height.0));
                            })
                            .child(
                                view()
                                    .relative()
                                    .w_full()
                                    .h(move || px(fit.with(|f| f.height)))
                                    .child(each(
                                        move || tiles.get(),
                                        |t: &Tile| t.key.clone(),
                                        move |tile, at| {
                                            let key = key.clone();
                                            tile_view(key, tile, at, fit, chosen)
                                        },
                                    ))
                                    .child(each(
                                        move || heads.get(),
                                        |(name, _): &(String, Spot)| name.clone(),
                                        |head, _| head_view(head),
                                    )),
                            ),
                    )
                    .into_element()
            }))
            .child(dynamic(move || {
                let (label, steps) = legend.get();
                legend_bar(label, steps)
            }))
            .child(super::foot_note(move || map.with(|m| m.detail.clone())))
            .into_element()
    })
}

/// A place on the map, in points from its top left.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Spot {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

/// Where everything goes.
#[derive(Clone, Debug, Default, PartialEq)]
struct Fit {
    /// The tiles, in their order.
    spots: Vec<Spot>,
    /// The groups' names with room for them.
    heads: Vec<(String, Spot)>,
    /// How tall the map is; taller than the room, it scrolls.
    height: f32,
}

/// How tall the line with a group's name is.
const HEAD: f32 = 18.0;
/// The least room a tile by size takes, in square points.
const LEAST_AREA: f32 = 700.0;

/// Where `tiles` (each its group and size) go in a room `w` by `h`.
#[allow(clippy::cast_precision_loss)]
fn lay_out(tiles: &[(usize, u32)], groups: &[String], sized: bool, w: f32, h: f32) -> Fit {
    if groups.is_empty() && !sized {
        return rows_of(tiles.len(), w, h);
    }
    if w <= 0.0 || h <= 0.0 || tiles.is_empty() {
        return Fit {
            spots: vec![Spot::default(); tiles.len()],
            ..Fit::default()
        };
    }
    let least = if sized { LEAST_AREA } else { LEAST_W * LEAST_H };
    // Half as much again: tiles seldom come out in the best shape.
    let heads = groups.len() as f32 * HEAD * LEAST_W;
    let height = h.max((tiles.len() as f32 * least * 1.5 + heads) / w);
    let sum: f32 = tiles.iter().map(|&(_, size)| size as f32).sum();
    let floor = if sized {
        (sum * least / (w * height)).max(f32::MIN_POSITIVE)
    } else {
        1.0
    };
    let weight = |&(_, size): &(usize, u32)| {
        if sized { (size as f32).max(floor) } else { 1.0 }
    };
    let whole = Spot {
        x: 0.0,
        y: 0.0,
        w,
        h: height,
    };
    let parts: Vec<&[(usize, u32)]> = tiles.chunk_by(|a, b| a.0 == b.0).collect();
    let weights: Vec<f32> = parts.iter().map(|p| p.iter().map(weight).sum()).collect();
    let mut fit = Fit {
        height,
        ..Fit::default()
    };
    for (part, mut spot) in parts.iter().zip(treemap(&weights, whole)) {
        let name = part.first().and_then(|&(group, _)| groups.get(group));
        if let Some(name) = name.filter(|n| !n.is_empty() && spot.w >= 48.0 && spot.h >= HEAD * 2.0)
        {
            fit.heads.push((name.clone(), Spot { h: HEAD, ..spot }));
            spot.y += HEAD;
            spot.h -= HEAD;
        }
        let weights: Vec<f32> = part.iter().map(weight).collect();
        fit.spots.extend(treemap(&weights, spot));
    }
    fit
}

/// `n` tiles of one size in rows that fill a room `w` by `h`: the first
/// rows hold one more when they don't divide evenly.
#[allow(clippy::cast_precision_loss)]
fn rows_of(n: usize, w: f32, h: f32) -> Fit {
    let (_, rows) = grid(n, w, h);
    let row = (h / rows as f32).max(LEAST_H);
    let (least, over) = (n / rows, n % rows);
    let spots = (0..rows).flat_map(|at| {
        let across = least + usize::from(at < over);
        let part = w / across.max(1) as f32;
        (0..across).map(move |column| Spot {
            x: column as f32 * part,
            y: at as f32 * row,
            w: part,
            h: row,
        })
    });
    Fit {
        spots: spots.collect(),
        heads: Vec::new(),
        height: row * rows as f32,
    }
}

/// `room` shared out by `weights` (each above 0, the largest first), every
/// part as near to a square as it comes: a line of parts along the shorter
/// side, for as long as one more makes the worst of them better.
fn treemap(weights: &[f32], mut room: Spot) -> Vec<Spot> {
    let mut left: f32 = weights.iter().sum();
    let mut spots = Vec::with_capacity(weights.len());
    let mut rest = weights;
    while let Some(&largest) = rest.first() {
        let side = room.w.min(room.h);
        let scale = room.w * room.h / left.max(f32::MIN_POSITIVE);
        // The longest shape in a line that weighs `sum`, its parts from
        // `least` to `largest`.
        let worst = |sum: f32, least: f32| {
            let deep = sum * scale / side;
            let longest = |part: f32| {
                let long = part * scale / deep;
                (long / deep).max(deep / long)
            };
            longest(largest).max(longest(least))
        };
        let (mut count, mut sum) = (1, largest);
        while let Some(&next) = rest.get(count) {
            if worst(sum + next, next) > worst(sum, rest[count - 1]) {
                break;
            }
            sum += next;
            count += 1;
        }
        let (line, after) = rest.split_at(count);
        let deep = if after.is_empty() {
            room.w.max(room.h)
        } else {
            sum * scale / side
        };
        let down = room.w >= room.h;
        let mut along = 0.0;
        for part in line {
            let long = side * part / sum;
            spots.push(if down {
                Spot {
                    x: room.x,
                    y: room.y + along,
                    w: deep,
                    h: long,
                }
            } else {
                Spot {
                    x: room.x + along,
                    y: room.y,
                    w: long,
                    h: deep,
                }
            });
            along += long;
        }
        if down {
            room.x += deep;
            room.w = (room.w - deep).max(0.0);
        } else {
            room.y += deep;
            room.h = (room.h - deep).max(0.0);
        }
        left -= sum;
        rest = after;
    }
    spots
}

/// A group's name over its tiles.
fn head_view(head: ReadSignal<(String, Spot)>) -> AnyElement {
    view()
        .absolute()
        .left(move || px(head.with(|(_, s)| s.x)))
        .top(move || px(head.with(|(_, s)| s.y)))
        .w(move || px(head.with(|(_, s)| s.w)))
        .h(move || px(head.with(|(_, s)| s.h)))
        .px_1p5()
        .justify_center()
        .child(
            text(move || head.with(|(name, _)| name.clone()))
                .text_xs()
                .number_of_lines(1)
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || theme().muted_foreground),
        )
        .into_element()
}

/// The words before the source's menu, and the menu.
fn source_bar(
    key: String,
    label: String,
    source: String,
    sources: Vec<Source>,
    lists_heading: String,
    sizes: Vec<Choice>,
    (sector_label, by_sector): (String, bool),
) -> AnyElement {
    let (size_key, sector_key) = (key.clone(), key.clone());
    let mut children = Vec::new();
    let mut listed = false;
    for (index, s) in sources.into_iter().enumerate() {
        if s.list && !listed {
            listed = true;
            children.push(menu_separator().into_element());
            children.push(
                text(lists_heading.clone())
                    .px_2()
                    .pt_1()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(move || theme().muted_foreground)
                    .into_element(),
            );
        }
        let key = key.clone();
        let chosen = s.chosen;
        children.push(
            menu_item()
                .role(AccessibilityRole::MenuItemRadio)
                .checked(Some(chosen))
                .accessibility_label(s.label.clone())
                .rounded_sm()
                .px_2()
                .py_1()
                .hover(|st| st.bg(move || theme().accent))
                .on_select(move || post(&key, Action::Source { index }))
                .child(
                    text(if chosen {
                        format!("\u{2713} {}", s.label)
                    } else {
                        s.label
                    })
                    .text_xs()
                    .text_color(move || theme().foreground),
                )
                .into_element(),
        );
    }
    view()
        .flex_none()
        .flex_row()
        .items_center()
        .flex_wrap()
        .gap_2()
        .px_2()
        .pt_3()
        .pb_1()
        .label(SharedString::from(label))
        .child(
            menu()
                .popup_class("bg-popover border border-border rounded-md p-1 min-w-44 shadow-md")
                .trigger(
                    view()
                        .test_id("heat-source")
                        .label(source.clone())
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .h(px(size::PILL))
                        .px_3()
                        .rounded_full()
                        .bg(move || token(LOOK_TOKENS.pill))
                        .hover(|s| s.bg(move || token(LOOK_TOKENS.pill_hover)))
                        .child(pill_words(source, move || theme().foreground))
                        .child(icon_in(Glyph::Down, 12.0, move || theme().foreground)),
                )
                .children(children),
        )
        .child(segmented(sizes, move |index| {
            post(
                &size_key,
                Action::TileSize {
                    by_size: index == 1,
                },
            );
        }))
        .child(toggle_pill(
            "heat-by-sector",
            sector_label,
            by_sector,
            move || {
                post(&sector_key, Action::BySector { on: !by_sector });
            },
        ))
        .into_element()
}

/// One tile, following its symbol's figures and step.
fn tile_view(
    key: String,
    tile: ReadSignal<Tile>,
    at: ReadSignal<usize>,
    fit: Memo<Fit>,
    chosen: Memo<(Option<String>, Option<String>)>,
) -> AnyElement {
    let step = computed(move || tile.with(|t| t.step));
    let is_chosen = computed(move || {
        let (chosen, link) = chosen.get();
        link.is_some() && chosen.is_some_and(|c| tile.with(|t| t.key == c))
    });
    let link = computed(move || chosen.with(|(_, link)| link.clone()));
    let spot = computed(move || fit.with(|f| f.spots.get(at.get()).copied().unwrap_or_default()));
    // What there is room for: the code, the change, the price.
    let shows = computed(move || {
        let Spot { w, h, .. } = spot.get();
        (
            w >= 30.0 && h >= 18.0,
            w >= 52.0 && h >= 38.0,
            w >= 64.0 && h >= 64.0,
        )
    });
    let small = computed(move || spot.with(|s| s.w < 64.0 || s.h < 30.0));
    let narrow = computed(move || spot.with(|s| s.w < 110.0));
    view()
        .test_id(&format!(
            "heat-tile-{}",
            tile.with_untracked(|t| t.code.clone())
        ))
        .absolute()
        .left(move || px(spot.get().x))
        .top(move || px(spot.get().y))
        .w(move || px(spot.get().w))
        .h(move || px(spot.get().h))
        .p(px(GAP / 2.0))
        // The smallest have no room for their own words.
        .tooltip(text(move || {
            tile.with(|t| format!("{}  {}  {}", t.code, t.ltp, t.change_pct))
        }))
        .on_press(move || {
            post(
                &key,
                Action::Follow {
                    key: tile.with_untracked(|t| t.key.clone()),
                },
            )
        })
        .child(
            view()
                .size_full()
                .items_center()
                .justify_center()
                .overflow_hidden()
                .rounded(px(3.0))
                .border_1()
                .border_color(move || match link.get() {
                    Some(token) if is_chosen.get() => {
                        let t = theme();
                        t.color(&token).unwrap_or(t.primary)
                    }
                    // A flat tile is the widget's own white in a light theme.
                    _ if step.get() == STEPS / 2 => theme().border,
                    _ => step_colour(step.get(), false),
                })
                .bg(move || step_colour(step.get(), false))
                .hover(|s| s.opacity(0.88))
                .child(dynamic(move || {
                    shows.get().0.then(|| {
                        let letters = tile.with_untracked(|t| t.code.chars().count());
                        let points = if small.get() {
                            10.0
                        } else if letters > 8 && narrow.get() {
                            11.0
                        } else {
                            13.0
                        };
                        text(move || tile.with(|t| t.code.clone()))
                            .text_size(px(points))
                            .max_w_full()
                            .number_of_lines(1)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(move || step_colour(step.get(), true))
                    })
                }))
                .child(dynamic(move || {
                    shows.get().1.then(|| {
                        text(move || tile.with(|t| t.change_pct.clone()))
                            .text_xs()
                            .font_family(numbers)
                            .tabular_nums()
                            .text_color(move || step_colour(step.get(), true))
                    })
                }))
                .child(dynamic(move || {
                    shows.get().2.then(|| {
                        text(move || tile.with(|t| t.ltp.clone()))
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .font_family(numbers)
                            .tabular_nums()
                            .text_color(move || step_colour(step.get(), true))
                    })
                })),
        )
        .into_element()
}

/// The legend: one bar in the steps' colours, each with its range.
fn legend_bar(label: String, steps: Vec<String>) -> AnyElement {
    view()
        .test_id("heat-legend")
        .label(SharedString::from(label))
        .flex_none()
        .flex_row()
        .mx_1p5()
        .mt_0p5()
        .mb_1()
        .h(px(20.0))
        .rounded(px(3.0))
        .overflow_hidden()
        .children(steps.into_iter().enumerate().map(|(i, range)| {
            view()
                .flex_1()
                .min_w_0()
                .items_center()
                .justify_center()
                .bg(move || step_colour(i, false))
                .child(
                    text(range)
                        .text_size(px(10.0))
                        .number_of_lines(1)
                        .font_family(numbers)
                        .tabular_nums()
                        .text_color(move || step_colour(i, true)),
                )
        }))
        .into_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tiles_fill_the_room_and_share_a_short_last_row() {
        let (columns, rows) = grid(14, 700.0, 640.0);
        assert!(columns * rows >= 14 && (3..=4).contains(&columns));
        // No room yet, or none at all: one under another.
        assert_eq!(grid(3, 0.0, 0.0), (1, 3));
        assert_eq!(grid(0, 100.0, 100.0), (1, 1));
        let fit = rows_of(5, 420.0, 200.0);
        let at = |x, y, w| Spot { x, y, w, h: 100.0 };
        assert_eq!(fit.spots[1], at(140.0, 0.0, 140.0));
        assert_eq!(fit.spots[4], at(210.0, 100.0, 210.0));
        assert_eq!((fit.spots.len(), fit.height), (5, 200.0));
        // Short of room, a tile keeps its least height and the rest scroll.
        assert!(rows_of(5, 420.0, 20.0).height >= LEAST_H);
        assert!(rows_of(0, 300.0, 20.0).spots.is_empty());
    }

    /// The spots fill `area` with none over another.
    fn fills(spots: &[Spot], area: f32) {
        let sum: f32 = spots.iter().map(|s| s.w * s.h).sum();
        assert!((sum - area).abs() < area * 0.001, "{sum} of {area}");
        for (i, a) in spots.iter().enumerate() {
            for b in &spots[i + 1..] {
                let over = |a: f32, aw: f32, b: f32, bw: f32| (a + aw).min(b + bw) - a.max(b);
                let both = over(a.x, a.w, b.x, b.w).min(over(a.y, a.h, b.y, b.h));
                assert!(both < 0.05, "{a:?} is over {b:?}");
            }
        }
    }

    #[test]
    fn a_tile_by_size_is_as_large_as_its_company() {
        let room = Spot {
            x: 0.0,
            y: 0.0,
            w: 600.0,
            h: 400.0,
        };
        let weights = [6.0, 6.0, 4.0, 3.0, 2.0, 2.0, 1.0];
        let spots = treemap(&weights, room);
        fills(&spots, 240_000.0);
        for (spot, weight) in spots.iter().zip(weights) {
            assert!((spot.w * spot.h - weight * 10_000.0).abs() < 10.0);
            assert!(spot.w / spot.h < 3.0 && spot.h / spot.w < 3.0, "{spot:?}");
        }
        assert!(treemap(&[], room).is_empty());
    }

    #[test]
    fn a_sectors_tiles_stand_together_under_its_name() {
        let groups = ["Banks".to_owned(), "Power".to_owned()];
        let tiles = [(0, 2_000_000), (0, 900), (1, 400_000), (1, 0)];
        let fit = lay_out(&tiles, &groups, true, 800.0, 500.0);
        assert_eq!((fit.spots.len(), fit.height), (4, 500.0));
        assert_eq!(fit.heads[0].0, "Banks");
        let heads: Vec<Spot> = fit.heads.iter().map(|(_, s)| *s).collect();
        fills(&[&fit.spots[..], &heads[..]].concat(), 400_000.0);
        // The smallest, and one of no known size, can still be seen.
        for spot in [fit.spots[1], fit.spots[3]] {
            assert!(spot.w * spot.h > LEAST_AREA * 0.8, "{spot:?}");
        }
        // The same size for all, in more room than there is: it scrolls.
        let many = vec![(0, 1); 90];
        let fit = lay_out(&many, &groups, false, 400.0, 300.0);
        assert!(fit.height > 300.0);
        let (first, last) = (fit.spots[0], fit.spots[89]);
        assert!((first.w * first.h - last.w * last.h).abs() < 5.0);
        // All of no known size share the room.
        let none = lay_out(&[(0, 0), (0, 0)], &groups, true, 400.0, 300.0);
        fills(&none.spots, 400.0 * (300.0 - HEAD));
        // Before the room is known.
        assert_eq!(lay_out(&tiles, &groups, true, 0.0, 0.0).spots.len(), 4);
    }

    #[test]
    fn a_heatmap_round_trips_through_json() {
        let heat = Heatmap::Map(Box::new(Map {
            source: "Every symbol".into(),
            sources: vec![Source {
                label: "Every symbol".into(),
                chosen: true,
                list: false,
            }],
            tiles: vec![Tile {
                key: "{\"kind\":\"future\"}".into(),
                code: "FUT".into(),
                ltp: "24,012.35".into(),
                change_pct: "+0.05%".into(),
                step: 3,
                ..Tile::default()
            }],
            ..Map::default()
        }));
        let json = serde_json::to_value(&heat).unwrap();
        assert_eq!(json["shows"], "map");
        assert_eq!(serde_json::from_value::<Heatmap>(json).unwrap(), heat);
        let none = Heatmap::NoData {
            heading: "No market data. Connect a broker.".into(),
            detail: String::new(),
        };
        let json = serde_json::to_value(&none).unwrap();
        assert_eq!(serde_json::from_value::<Heatmap>(json).unwrap(), none);
    }
}
