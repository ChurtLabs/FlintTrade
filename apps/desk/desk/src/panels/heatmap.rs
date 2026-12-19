//! The heatmap widget: one tile per symbol, all the same size, coloured by
//! the change from the previous close in the theme's up and down colours,
//! with a legend of the steps. It shows every symbol in the market (the
//! future and the stocks) or any watchlist, a scan view's matches included.
//! Clicking a tile shows its symbol on the widget's link colour. The desk
//! has no broker price feed yet, so the widget shows its empty state until
//! the market has prices.

use flinttrade_ui::{colour::hsla, widgets::numbers_family};
use flinttrade_view::{theme::LinkColour, words::desk};
use gpui_kit::component::{
    ActiveTheme as _, IconName, Sizable as _,
    button::Button,
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    h_flex,
    menu::{DropdownMenu as _, PopupMenu, PopupMenuItem},
    v_flex,
};
use gpui_kit::*;
use serde_json::Value;

use super::WidgetHandles;
use crate::{
    heatmap_view::{self, Bucket, Source},
    instrument::Instrument,
    scan_view::ScanCache,
};

/// The name the layout knows this panel by.
pub const NAME: &str = "Heatmap";

/// Every tile's size.
const TILE_W: f32 = 128.;
const TILE_H: f32 = 64.;

/// The source a widget saved, or every symbol in the market.
fn saved_source(saved: Option<&Value>) -> Source {
    saved
        .and_then(|v| v.get("source"))
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default()
}

/// The heatmap panel.
pub struct HeatmapPanel {
    h: WidgetHandles,
    link: LinkColour,
    source: Source,
    scans: ScanCache,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl HeatmapPanel {
    /// A heatmap restored from `saved`, or a new one on `default_link`.
    pub fn new(
        h: &WidgetHandles,
        saved: Option<&Value>,
        default_link: LinkColour,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let subs = vec![
            cx.observe(&h.market, |_, _, cx| cx.notify()),
            cx.observe(&h.watch, |_, _, cx| cx.notify()),
            cx.observe(&h.links, |_, _, cx| cx.notify()),
            cx.observe(&h.appearance, |_, _, cx| cx.notify()),
        ];
        Self {
            h: h.clone(),
            link: super::saved_link(saved, default_link),
            source: saved_source(saved),
            scans: ScanCache::default(),
            focus: cx.focus_handle(),
            _subs: subs,
        }
    }

    /// The symbols the source holds now, and the source's name; every
    /// symbol in the market when the watchlist is gone.
    fn symbols(&mut self, cx: &App) -> (Vec<Instrument>, String) {
        let Source::Watchlist { id } = self.source else {
            return (heatmap_view::market(), desk::ALL_SYMBOLS.to_owned());
        };
        let lists = &self.h.watch.read(cx).lists;
        let Some(list) = lists.list(id) else {
            return (heatmap_view::market(), desk::ALL_SYMBOLS.to_owned());
        };
        let symbols = match list.scan.and_then(|s| lists.scan(s)) {
            Some(scan) => {
                let scan = scan.clone();
                match self.h.market.read(cx).feed.as_ref() {
                    Some(feed) => self
                        .scans
                        .matches(&scan, feed)
                        .iter()
                        .map(|m| m.instrument)
                        .collect(),
                    None => Vec::new(),
                }
            }
            None if list.scan.is_some() => Vec::new(),
            None => list.items.clone(),
        };
        (symbols, list.name.clone())
    }

    fn set_source(&mut self, source: Source, cx: &mut Context<'_, Self>) {
        if source != self.source {
            self.source = source;
            self.h.save.update(cx, |_, cx| cx.notify());
            cx.notify();
        }
    }

    /// Shows `instrument` on this widget's colour.
    fn follow(&self, instrument: Instrument, cx: &mut Context<'_, Self>) {
        let link = self.link;
        self.h.links.update(cx, |l, cx| l.set(link, instrument, cx));
    }

    fn set_link(&mut self, link: LinkColour, cx: &mut Context<'_, Self>) {
        if link != self.link {
            self.link = link;
            self.h.save.update(cx, |_, cx| cx.notify());
            cx.notify();
        }
    }
}

impl EventEmitter<PanelEvent> for HeatmapPanel {}
impl Focusable for HeatmapPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl BasePanel for HeatmapPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        let saved = super::with_link(serde_json::json!({ "source": self.source }), self.link);
        state.info = PanelInfo::panel(saved);
        state
    }
}
impl Panel for HeatmapPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(desk::WIDGET_HEATMAP, self.link, &self.h.appearance, cx)
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::WIDGET_HEATMAP.into())
    }
    fn dropdown_menu(
        &mut self,
        menu: PopupMenu,
        _: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> PopupMenu {
        let this = cx.entity().downgrade();
        super::link_menu(menu, self.link, move |link, cx| {
            let _ = this.update(cx, |p, cx| p.set_link(link, cx));
        })
    }
}

impl Render for HeatmapPanel {
    #[allow(clippy::too_many_lines)]
    fn render(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        if self.h.market.read(cx).feed.is_none() {
            return super::empty_state(desk::NO_MARKET_DATA, desk::NO_MARKET_DATA_DETAIL, cx)
                .into_any_element();
        }
        let theme = cx.theme().clone();
        let palette = self.h.appearance.read(cx).palette();
        let numbers = numbers_family(cx);
        let (symbols, source_name) = self.symbols(cx);
        let tiles = self
            .h
            .market
            .read(cx)
            .feed
            .as_ref()
            .map(|feed| heatmap_view::tiles(feed, &symbols))
            .unwrap_or_default();
        let linked = self
            .h
            .links
            .read(cx)
            .links
            .follow(self.link, Instrument::Future);
        let lists: Vec<(u32, String)> = self
            .h
            .watch
            .read(cx)
            .lists
            .lists
            .iter()
            .map(|l| (l.id, l.name.clone()))
            .collect();
        let current = self.source;
        let this = cx.entity().downgrade();
        let picker = Button::new("heatmap-source")
            .xsmall()
            .outline()
            .icon(IconName::ChevronDown)
            .label(source_name)
            .dropdown_menu(move |menu: PopupMenu, _, _| {
                let pick = |menu: PopupMenu, source: Source, label: String| {
                    let this = this.clone();
                    menu.item(
                        PopupMenuItem::new(label)
                            .checked(source == current)
                            .on_click(move |_, _, cx| {
                                let _ = this.update(cx, |p, cx| p.set_source(source, cx));
                            }),
                    )
                };
                let menu = pick(menu, Source::Market, desk::ALL_SYMBOLS.to_owned());
                lists.iter().fold(
                    menu.separator().label(desk::WIDGET_WATCHLISTS),
                    |menu, (id, name)| pick(menu, Source::Watchlist { id: *id }, name.clone()),
                )
            });
        let bar = h_flex()
            .flex_none()
            .px_2()
            .py_1()
            .gap_2()
            .items_center()
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(desk::HEATMAP_SOURCE),
            )
            .child(picker);
        let body = if tiles.is_empty() {
            v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .p_4()
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(desk::EMPTY_HEATMAP),
                )
                .into_any_element()
        } else {
            let cells = tiles.into_iter().enumerate().map(|(i, tile)| {
                let ground = tile.bucket.colour(&palette);
                let ink = tile.bucket.ink(&palette);
                let instrument = tile.instrument;
                let chosen = instrument == linked && self.link != LinkColour::Unlinked;
                v_flex()
                    .id(("heat-tile", i))
                    .w(px(TILE_W))
                    .h(px(TILE_H))
                    .flex_none()
                    .p_1p5()
                    .justify_between()
                    .rounded_md()
                    .border_1()
                    .border_color(if chosen {
                        hsla(palette.link(self.link))
                    } else {
                        theme.border
                    })
                    .bg(hsla(ground))
                    .text_color(hsla(ink))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.follow(instrument, cx);
                    }))
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .overflow_hidden()
                                    .child(tile.code),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .font_family(numbers.clone())
                                    .child(tile.change_pct),
                            ),
                    )
                    .child(div().text_xs().font_family(numbers.clone()).child(tile.ltp))
            });
            div()
                .id("heat-tiles")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p_2()
                .child(h_flex().flex_wrap().gap_1p5().children(cells))
                .into_any_element()
        };
        let legend = h_flex()
            .flex_none()
            .px_2()
            .py_1()
            .gap_x_3()
            .gap_y_1()
            .flex_wrap()
            .items_center()
            .border_t_1()
            .border_color(theme.border)
            .text_xs()
            .child(div().text_color(theme.muted_foreground).child(desk::LEGEND))
            .children(Bucket::ALL.iter().map(|b| {
                h_flex()
                    .gap_0p5()
                    .items_center()
                    .child(
                        div()
                            .size(px(10.))
                            .rounded_sm()
                            .border_1()
                            .border_color(theme.border)
                            .bg(hsla(b.colour(&palette))),
                    )
                    .child(div().font_family(numbers.clone()).child(b.label()))
            }));
        v_flex()
            .size_full()
            .child(bar)
            .child(body)
            .child(legend)
            .child(
                div()
                    .flex_none()
                    .px_2()
                    .pb_1()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(desk::HEATMAP_DETAIL),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[::core::prelude::v1::test]
    fn the_source_saves_and_old_state_loads() {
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
}
