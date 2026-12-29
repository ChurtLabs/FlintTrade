//! The heatmap widget: one tile per symbol, all the same size and together
//! filling the widget, coloured by
//! its change from the previous close in seven steps of the theme's rise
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

use super::options::pill_words;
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
    /// The sources the menu offers: every symbol first, then each
    /// watchlist under [`Map::lists_heading`].
    pub sources: Vec<Source>,
    /// The heading over the watchlists in the menu.
    pub lists_heading: String,
    /// The tiles, in order.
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
                let (label, source, sources, heading) = menu.get();
                source_bar(k1.clone(), label, source, sources, heading)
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
                let fit = computed(move || {
                    let (w, h) = room.get();
                    let n = tiles.with(Vec::len);
                    let (_, rows) = grid(n, w, h);
                    Fit { n, rows, h }
                });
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
                                    .h(move || px(fit.get().height()))
                                    .child(each(
                                        move || tiles.get(),
                                        |t: &Tile| t.key.clone(),
                                        move |tile, at| {
                                            let key = key.clone();
                                            tile_view(key, tile, at, fit, chosen)
                                        },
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

/// How the tiles share the room.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Fit {
    n: usize,
    rows: usize,
    h: f32,
}

#[allow(clippy::cast_precision_loss)]
impl Fit {
    /// One tile's height, its gap included.
    fn row(self) -> f32 {
        (self.h / self.rows as f32).max(LEAST_H)
    }

    fn height(self) -> f32 {
        self.row() * self.rows as f32
    }

    /// The row tile `i` is on, its place there, and how many share the row:
    /// the first rows hold one more when the tiles don't divide evenly.
    fn place(self, i: usize) -> (usize, usize, usize) {
        let rows = self.rows.max(1);
        let (least, over) = (self.n / rows, self.n % rows);
        let long = over * (least + 1);
        if i < long {
            (i / (least + 1), i % (least + 1), least + 1)
        } else {
            let (i, least) = (i - long, least.max(1));
            (over + i / least, i % least, least)
        }
    }

    /// Where tile `i` starts and how wide it is, as parts of the room.
    fn across(self, i: usize) -> (f32, f32) {
        let (_, column, across) = self.place(i);
        let part = 1.0 / across as f32;
        (column as f32 * part, part)
    }

    fn top(self, i: usize) -> f32 {
        self.place(i).0 as f32 * self.row()
    }
}

/// The words before the source's menu, and the menu.
fn source_bar(
    key: String,
    label: String,
    source: String,
    sources: Vec<Source>,
    lists_heading: String,
) -> AnyElement {
    let mut children = Vec::new();
    for (index, s) in sources.into_iter().enumerate() {
        if index == 1 {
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
    view()
        .test_id(&format!(
            "heat-tile-{}",
            tile.with_untracked(|t| t.code.clone())
        ))
        .absolute()
        .left(move || relative(fit.get().across(at.get()).0))
        .top(move || px(fit.get().top(at.get())))
        .w(move || relative(fit.get().across(at.get()).1))
        .h(move || px(fit.get().row()))
        .p(px(GAP / 2.0))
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
                    _ => step_colour(step.get(), false),
                })
                .bg(move || step_colour(step.get(), false))
                .hover(|s| s.opacity(0.88))
                .child(
                    text(move || tile.with(|t| t.code.clone()))
                        .text_sm()
                        .number_of_lines(1)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(move || step_colour(step.get(), true)),
                )
                .child(
                    text(move || tile.with(|t| t.change_pct.clone()))
                        .text_xs()
                        .font_family(numbers)
                        .tabular_nums()
                        .text_color(move || step_colour(step.get(), true)),
                )
                .child(dynamic(move || {
                    (fit.get().row() >= 64.0).then(|| {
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
        let fit = Fit {
            n: 5,
            rows: 2,
            h: 200.0,
        };
        assert_eq!(fit.across(1), (1.0 / 3.0, 1.0 / 3.0));
        assert_eq!(fit.across(4), (0.5, 0.5));
        assert_eq!((fit.top(4), fit.height()), (100.0, 200.0));
        // Short of room, a tile keeps its least height and the rest scroll.
        assert_eq!(Fit { h: 20.0, ..fit }.height(), LEAST_H * 2.0);
    }

    #[test]
    fn a_heatmap_round_trips_through_json() {
        let heat = Heatmap::Map(Box::new(Map {
            source: "Every symbol".into(),
            sources: vec![Source {
                label: "Every symbol".into(),
                chosen: true,
            }],
            tiles: vec![Tile {
                key: "{\"kind\":\"future\"}".into(),
                code: "FUT".into(),
                ltp: "24,012.35".into(),
                change_pct: "+0.05%".into(),
                step: 3,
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
