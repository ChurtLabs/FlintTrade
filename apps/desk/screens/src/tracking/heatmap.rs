//! The heatmap widget: one tile per symbol, all the same size, coloured by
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

use super::{Action, empty_state, numbers, post};
use crate::theme::{heat_ink_token, heat_token};

/// How many steps a change falls into, fall to rise.
pub const STEPS: usize = 7;

/// Every tile's size.
const TILE_W: f32 = 128.0;
const TILE_H: f32 = 64.0;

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
                scroll()
                    .test_id("heat-tiles")
                    .flex_1()
                    .min_h_0()
                    .child(view().flex_row().flex_wrap().gap_1p5().p_2().child(each(
                        move || tiles.get(),
                        |t: &Tile| t.key.clone(),
                        move |tile, _| {
                            let key = key.clone();
                            tile_view(key, tile, chosen)
                        },
                    )))
                    .into_element()
            }))
            .child(dynamic(move || {
                let (label, steps) = legend.get();
                legend_bar(label, steps)
            }))
            .child(
                text(move || map.with(|m| m.detail.clone()))
                    .flex_none()
                    .px_2()
                    .pb_1()
                    .text_xs()
                    .text_color(move || theme().muted_foreground),
            )
            .into_element()
    })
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
        .py_1()
        .border_b_1()
        .border_color(move || theme().border)
        .child(
            text(label)
                .text_xs()
                .text_color(move || theme().muted_foreground),
        )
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
                        .rounded_md()
                        .px_2()
                        .py_0p5()
                        .border_1()
                        .border_color(move || theme().border)
                        .child(
                            text(source)
                                .text_xs()
                                .text_color(move || theme().foreground),
                        )
                        .child(
                            text("\u{25be}")
                                .text_xs()
                                .text_color(move || theme().muted_foreground),
                        ),
                )
                .children(children),
        )
        .into_element()
}

/// One tile, following its symbol's figures and step.
fn tile_view(
    key: String,
    tile: ReadSignal<Tile>,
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
        .w(px(TILE_W))
        .h(px(TILE_H))
        .flex_none()
        .p_1p5()
        .justify_between()
        .rounded_md()
        .border_1()
        .border_color(move || {
            let t = theme();
            match link.get() {
                Some(token) if is_chosen.get() => t.color(&token).unwrap_or(t.primary),
                _ => t.border,
            }
        })
        .bg(move || step_colour(step.get(), false))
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
                .flex_row()
                .justify_between()
                .items_center()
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
                ),
        )
        .child(
            text(move || tile.with(|t| t.ltp.clone()))
                .text_xs()
                .font_family(numbers)
                .tabular_nums()
                .text_color(move || step_colour(step.get(), true)),
        )
        .into_element()
}

/// The legend: its heading, then a swatch and range per step.
fn legend_bar(label: String, steps: Vec<String>) -> AnyElement {
    view()
        .test_id("heat-legend")
        .flex_none()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap_x_3()
        .gap_y_1()
        .px_2()
        .py_1()
        .border_t_1()
        .border_color(move || theme().border)
        .child(
            text(label)
                .text_xs()
                .text_color(move || theme().muted_foreground),
        )
        .children(steps.into_iter().enumerate().map(|(i, range)| {
            view()
                .flex_row()
                .items_center()
                .gap_0p5()
                .child(
                    view()
                        .size(px(10.0))
                        .rounded_sm()
                        .border_1()
                        .border_color(move || theme().border)
                        .bg(move || step_colour(i, false)),
                )
                .child(
                    text(range)
                        .text_xs()
                        .font_family(numbers)
                        .text_color(move || theme().foreground),
                )
        }))
        .into_element()
}

#[cfg(test)]
mod tests {
    use super::*;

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
