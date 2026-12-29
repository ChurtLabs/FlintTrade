//! The heatmap widget: one tile per symbol, all the same size, coloured by
//! the change from the previous close in the theme's up and down colours,
//! with a legend of the steps. It shows every symbol in the market (the
//! future and the stocks) or any watchlist, a scan view's matches included.
//! Clicking a tile shows its symbol on the widget's link colour.
//!
//! Its figures are the market's: the live prices in Practice, the test
//! market in the tests. A symbol without a price (a share the engine does
//! not know, or a strike outside the nearest expiry's) shows dashes on the
//! flat step; no price is made up.
//! With no prices at all it shows its empty state. Its screen is NSH's
//! ([`crate::screen_host`]): a price tick changes each tile in place. The
//! steps' colours go to the screen as theme tokens
//! ([`crate::nsh_look::tokens`]). Nothing here places an order.

use std::cell::RefCell;

use flinttrade_screens::tracking::{
    Action, Screen,
    heatmap::{self as screen, Heatmap, Map},
};
use flinttrade_view::{theme::LinkColour, words::desk};
use gpui_kit::component::{
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    menu::PopupMenu,
};
use gpui_kit::*;
use serde_json::Value;

use super::WidgetHandles;
use crate::{
    heatmap_view::{self, Bucket, Source, saved_source},
    instrument::Instrument,
    market::Market,
    scan_view::ScanCache,
    screen_host::{self, Mount, ScreenPanel},
    watch_view,
    watchlist::Watchlists,
};

/// The name the layout knows this panel by.
pub const NAME: &str = "Heatmap";

/// The heatmap panel.
pub struct HeatmapPanel {
    h: WidgetHandles,
    link: LinkColour,
    source: Source,
    scans: RefCell<ScanCache>,
    mount: Option<Mount>,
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
            scans: RefCell::default(),
            mount: None,
            focus: cx.focus_handle(),
            _subs: subs,
        }
    }

    /// The symbols the source holds now, and the source's name; every
    /// symbol in the market when the watchlist is gone.
    fn symbols(&self, lists: &Watchlists, market: &Market) -> (Vec<Instrument>, String) {
        let Source::Watchlist { id } = self.source else {
            return (heatmap_view::market(lists), desk::ALL_SYMBOLS.to_owned());
        };
        let Some(list) = lists.list(id) else {
            return (heatmap_view::market(lists), desk::ALL_SYMBOLS.to_owned());
        };
        let symbols = match list.scan {
            None => list.items.clone(),
            Some(scan) => match (lists.scan(scan), market.feed.as_ref()) {
                (Some(scan), Some(feed)) => self
                    .scans
                    .borrow_mut()
                    .matches(scan, feed)
                    .iter()
                    .map(|m| m.instrument)
                    .collect(),
                _ => Vec::new(),
            },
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

/// The step of `bucket` as the screen counts them, fall to rise.
fn step(bucket: Bucket) -> usize {
    Bucket::ALL.iter().position(|&b| b == bucket).unwrap_or(3)
}

/// The heatmap of `symbols` (named `name`) from `source` on `market`, with
/// `linked` the instrument on the widget's colour `link`.
#[must_use]
pub fn screen(
    source: Source,
    lists: &Watchlists,
    (symbols, name): (&[Instrument], String),
    market: &Market,
    linked: Option<(Instrument, LinkColour)>,
) -> Heatmap {
    if !market.has_prices() {
        return Heatmap::NoData {
            heading: desk::NO_MARKET_DATA.to_owned(),
            detail: desk::NO_MARKET_DATA_DETAIL.to_owned(),
        };
    }
    let quotes: Vec<_> = symbols.iter().map(|&i| (i, market.quote(i))).collect();
    let sources = std::iter::once(screen::Source {
        label: desk::ALL_SYMBOLS.to_owned(),
        chosen: source == Source::Market,
    })
    .chain(lists.lists.iter().map(|l| screen::Source {
        label: l.name.clone(),
        chosen: source == Source::Watchlist { id: l.id },
    }))
    .collect();
    Heatmap::Map(Box::new(Map {
        source_label: desk::HEATMAP_SOURCE.to_owned(),
        source: name,
        sources,
        lists_heading: desk::WIDGET_WATCHLISTS.to_owned(),
        tiles: heatmap_view::tiles_of(&quotes)
            .into_iter()
            .map(|t| screen::Tile {
                key: watch_view::key(t.instrument),
                code: t.code,
                ltp: t.ltp,
                change_pct: t.change_pct,
                step: step(t.bucket),
            })
            .collect(),
        chosen: linked.map(|(i, _)| watch_view::key(i)),
        link: linked.and_then(|(_, colour)| screen_host::link_token(colour)),
        empty: desk::EMPTY_HEATMAP.to_owned(),
        legend_label: desk::LEGEND.to_owned(),
        legend: Bucket::ALL.iter().map(|b| b.label()).collect(),
        detail: desk::HEATMAP_DETAIL.to_owned(),
    }))
}

impl ScreenPanel for HeatmapPanel {
    fn screen(&self, cx: &App) -> Screen {
        let lists = &self.h.watch.read(cx).lists;
        let market = self.h.market.read(cx);
        let (symbols, name) = self.symbols(lists, market);
        let linked = (self.link != LinkColour::Unlinked).then(|| {
            let i = self
                .h
                .links
                .read(cx)
                .links
                .follow(self.link, Instrument::NIFTY_FUT);
            (i, self.link)
        });
        Screen::Heatmap(screen(self.source, lists, (&symbols, name), market, linked))
    }

    fn act(&mut self, action: Action, _: &mut Window, cx: &mut Context<'_, Self>) {
        match action {
            Action::Source { index: 0 } => self.set_source(Source::Market, cx),
            Action::Source { index } => {
                let id = self
                    .h
                    .watch
                    .read(cx)
                    .lists
                    .lists
                    .get(index - 1)
                    .map(|l| l.id);
                if let Some(id) = id {
                    self.set_source(Source::Watchlist { id }, cx);
                }
            }
            Action::Follow { key } => {
                if let Some(i) = watch_view::from_key(&key) {
                    self.follow(i, cx);
                }
            }
            _ => {}
        }
    }
}

impl EventEmitter<PanelEvent> for HeatmapPanel {}
impl Focusable for HeatmapPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let mut mount = self.mount.take();
        let shown = screen_host::mounted(
            self,
            &mut mount,
            &self.h.appearance,
            desk::WIDGET_HEATMAP,
            window,
            cx,
        );
        self.mount = mount;
        shown
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feed::Feed;

    fn market() -> Market {
        Market {
            feed: Some(Feed::test_market(
                5,
                time::Date::from_calendar_date(2026, time::Month::December, 14).expect("date"),
            )),
            ..Market::empty()
        }
    }

    fn map(h: Heatmap) -> Map {
        match h {
            Heatmap::Map(m) => *m,
            Heatmap::NoData { .. } => panic!("no data"),
        }
    }

    #[::core::prelude::v1::test]
    fn no_prices_shows_the_empty_state() {
        let lists = Watchlists::seeded();
        let symbols = heatmap_view::market(&lists);
        let shown = screen(
            Source::Market,
            &lists,
            (&symbols, desk::ALL_SYMBOLS.to_owned()),
            &Market::empty(),
            None,
        );
        assert!(matches!(shown, Heatmap::NoData { .. }));
    }

    #[::core::prelude::v1::test]
    fn the_market_shows_a_tile_per_symbol_with_its_step() {
        let mut lists = Watchlists::seeded();
        // The test market's shares in place of the real ones a new list
        // starts with, which it has no prices for.
        lists.lists[0].items.truncate(1);
        lists.lists[0]
            .items
            .extend((0..4).map(Instrument::test_share));
        let symbols = heatmap_view::market(&lists);
        let market = market();
        let m = map(screen(
            Source::Market,
            &lists,
            (&symbols, desk::ALL_SYMBOLS.to_owned()),
            &market,
            Some((Instrument::NIFTY_FUT, LinkColour::Blue)),
        ));
        assert_eq!(m.tiles.len(), symbols.len());
        let expected = heatmap_view::tiles(market.feed.as_ref().expect("feed"), &symbols);
        for (tile, want) in m.tiles.iter().zip(&expected) {
            assert_eq!(tile.ltp, want.ltp);
            assert_eq!(tile.change_pct, want.change_pct);
            assert_eq!(tile.step, step(want.bucket));
        }
        assert_eq!(m.chosen, Some(watch_view::key(Instrument::NIFTY_FUT)));
        assert_eq!(m.link.as_deref(), Some("link-blue"));
        assert_eq!(m.legend.len(), screen::STEPS);
        assert!(m.sources[0].chosen);
        assert_eq!(m.sources.len(), lists.lists.len() + 1);
    }

    #[::core::prelude::v1::test]
    fn a_watchlist_source_is_marked_in_the_menu() {
        let lists = Watchlists::seeded();
        let id = lists.lists[0].id;
        let m = map(screen(
            Source::Watchlist { id },
            &lists,
            (&[], lists.lists[0].name.clone()),
            &market(),
            None,
        ));
        assert!(!m.sources[0].chosen);
        assert!(m.sources[1].chosen);
        assert_eq!(m.source, lists.lists[0].name);
        assert!(m.tiles.is_empty());
        assert_eq!(m.chosen, None);
        assert_eq!(m.link, None);
    }

    #[::core::prelude::v1::test]
    fn steps_count_fall_to_rise() {
        assert_eq!(step(Bucket::Down3), 0);
        assert_eq!(step(Bucket::Flat), 3);
        assert_eq!(step(Bucket::Up3), 6);
    }
}
