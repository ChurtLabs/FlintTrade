//! The heatmap widget: one tile per symbol, coloured by the change from the
//! previous close in the theme's up and down colours, with a legend of the
//! steps. The tiles are all the same size or each as large as its company,
//! and together or by sector, by NSE's own lists; one they do not have
//! stands apart. It shows every symbol in the market (the future and the
//! stocks), NSE's largest companies or any watchlist, a scan view's matches
//! included.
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
use std::time::{Duration, Instant};

use flinttrade_desk_core::engine::client::CompanyRead;
use flinttrade_screens::tracking::{
    Action, Screen,
    heatmap::{self as screen, Heatmap, Map},
    options::Choice,
};
use flinttrade_view::{company, en_in, theme::LinkColour, words::desk};
use gpui_kit::component::{
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    menu::PopupMenu,
};
use gpui_kit::*;
use serde_json::Value;

use super::WidgetHandles;
use crate::{
    engine::EngineLink,
    heatmap_view::{self, Arrange, Bucket, Known, Source, saved_arrange, saved_source},
    instrument::Instrument,
    market::Market,
    scan_view::ScanCache,
    screen_host::{self, Mount, OnShow, ScreenPanel},
    watch_view,
    watchlist::Watchlists,
};

/// The name the layout knows this panel by.
pub const NAME: &str = "Heatmap";

/// How long the companies' sizes and sectors stand: they change once a day.
const FRESH: Duration = Duration::from_hours(1);
/// How long until a read that failed is tried again.
const AGAIN: Duration = Duration::from_mins(1);
/// How often the widget looks whether it is time to.
const BEAT: Duration = Duration::from_secs(10);

/// What is known of NSE's companies.
#[derive(Clone, Copy, Debug)]
pub enum Companies<'a> {
    /// They are being read.
    Reading,
    /// They could not be.
    None,
    /// They were.
    Read(&'a Known),
}

/// The heatmap panel.
pub struct HeatmapPanel {
    h: WidgetHandles,
    engine: Entity<EngineLink>,
    link: LinkColour,
    source: Source,
    arrange: Arrange,
    known: Option<Known>,
    generation: Option<u64>,
    /// When the companies were asked for, and whether they came.
    asked: Option<(Instant, bool)>,
    reading: Option<Task<()>>,
    on_show: OnShow,
    _beat: Task<()>,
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
        let engine = h.practice.read(cx).engine().clone();
        let id = cx.entity_id().as_u64();
        let bus = h.links.downgrade();
        cx.on_release(move |_, cx| {
            let _ = bus.update(cx, |l, cx| l.chain_shows(id, None, cx));
        })
        .detach();
        let beat = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(BEAT).await;
                let beaten = this.update(cx, |this, cx| {
                    // A hidden one does not read.
                    if this.on_show.seen() {
                        this.ask(cx);
                    }
                });
                if beaten.is_err() {
                    break;
                }
            }
        });
        let subs = vec![
            cx.observe(&engine, |this, _, cx| this.follow_engine(cx)),
            cx.observe(&h.market, |_, _, cx| cx.notify()),
            cx.observe(&h.watch, |_, _, cx| cx.notify()),
            cx.observe(&h.links, |_, _, cx| cx.notify()),
            cx.observe(&h.appearance, |_, _, cx| cx.notify()),
        ];
        let mut panel = Self {
            h: h.clone(),
            engine,
            link: super::saved_link(saved, default_link),
            source: saved_source(saved),
            arrange: saved_arrange(saved),
            known: None,
            generation: None,
            asked: None,
            reading: None,
            on_show: OnShow::default(),
            _beat: beat,
            scans: RefCell::default(),
            mount: None,
            focus: cx.focus_handle(),
            _subs: subs,
        };
        panel.follow_engine(cx);
        panel
    }

    /// A new sign-in reads the companies again.
    fn follow_engine(&mut self, cx: &mut Context<'_, Self>) {
        let now = self.engine.read(cx).reader().map(|r| r.generation);
        if now != self.generation {
            self.generation = now;
            self.known = None;
            self.asked = None;
            self.reading = None;
        }
        self.ask(cx);
        cx.notify();
    }

    /// Asks for the companies when something here needs them and they were
    /// not read lately.
    fn ask(&mut self, cx: &mut Context<'_, Self>) {
        let needed = self.arrange.needs_companies() || self.source == Source::Largest;
        let stands = self
            .asked
            .is_some_and(|(at, came)| at.elapsed() < if came { FRESH } else { AGAIN });
        if !needed || stands || self.reading.is_some() {
            return;
        }
        let Some(reader) = self.engine.read(cx).reader() else {
            return;
        };
        let generation = reader.generation;
        let job = cx
            .background_executor()
            .spawn(async move { reader.client.price_companies(&reader.session) });
        self.reading = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != Some(generation) {
                    return;
                }
                this.reading = None;
                let read = result.unwrap_or_else(|error| {
                    let engine = this.engine.clone();
                    engine.update(cx, |link, cx| link.read_failed(generation, &error, cx));
                    CompanyRead::Later
                });
                let came = matches!(read, CompanyRead::Read(_));
                // One that fails keeps what was read before.
                if let CompanyRead::Read(companies) = read {
                    this.known = Some(Known::of(companies));
                }
                this.asked = Some((Instant::now(), came));
                this.stream(cx);
                cx.notify();
            });
        }));
    }

    /// Tells the live prices which companies are shown, where no watchlist
    /// asks for theirs.
    fn stream(&self, cx: &mut Context<'_, Self>) {
        let shown = (self.source == Source::Largest)
            .then_some(self.known.as_ref())
            .flatten()
            .map(|known| known.largest().iter().copied().collect());
        let id = cx.entity_id().as_u64();
        self.h
            .links
            .update(cx, |l, cx| l.chain_shows(id, shown, cx));
    }

    fn set_arrange(&mut self, arrange: Arrange, cx: &mut Context<'_, Self>) {
        if arrange != self.arrange {
            self.arrange = arrange;
            self.h.save.update(cx, |_, cx| cx.notify());
            self.ask(cx);
            cx.notify();
        }
    }

    /// The symbols the source holds now, and the source's name; every
    /// symbol in the market when the watchlist is gone.
    fn symbols(&self, lists: &Watchlists, market: &Market) -> (Vec<Instrument>, String) {
        if self.source == Source::Largest {
            let largest = self.known.as_ref().map(|known| known.largest().to_vec());
            return (
                largest.unwrap_or_default(),
                desk::LARGEST_COMPANIES.to_owned(),
            );
        }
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
            self.stream(cx);
            self.ask(cx);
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

/// The note at the foot: what a tile is, and where its size is from.
fn detail(arrange: Arrange, companies: Companies<'_>) -> String {
    let mut words = vec![desk::HEATMAP_DETAIL.to_owned()];
    if arrange.needs_companies() {
        match companies {
            Companies::Reading => words.push(desk::COMPANIES_LATER.to_owned()),
            Companies::None => words.push(desk::COMPANIES_NONE.to_owned()),
            Companies::Read(known) if arrange.by_size => {
                words.push(desk::TILES_BY_SIZE_DETAIL.to_owned());
                if let Some(day) = known.as_of.as_deref().and_then(company::day) {
                    words.push(format!("{} {}.", desk::SIZES_OF, en_in::date(day)));
                }
            }
            Companies::Read(_) => {}
        }
    }
    words.join(" ")
}

/// The heatmap of `symbols` (named `name`) from `source` on `market`, laid
/// out as `arrange` says by what is known of the `companies`, with
/// `linked` the instrument on the widget's colour `link`.
#[must_use]
pub fn screen(
    source: Source,
    (arrange, companies): (Arrange, Companies<'_>),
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
    let one = |label: &str, of: Source, list: bool| screen::Source {
        label: label.to_owned(),
        chosen: source == of,
        list,
    };
    let sources = [
        one(desk::ALL_SYMBOLS, Source::Market, false),
        one(desk::LARGEST_COMPANIES, Source::Largest, false),
    ]
    .into_iter()
    .chain(
        lists
            .lists
            .iter()
            .map(|l| one(&l.name, Source::Watchlist { id: l.id }, true)),
    )
    .collect();
    // Until the companies are known the tiles are all the same, together.
    let (laid, known) = match companies {
        Companies::Read(known) => (arrange, known),
        _ => (Arrange::default(), &Known::default()),
    };
    let places = heatmap_view::places(symbols, laid, known);
    let tiles = heatmap_view::tiles_of(&quotes);
    let empty = match (source, companies) {
        (Source::Largest, Companies::Reading) => desk::COMPANIES_LATER,
        (Source::Largest, Companies::None) => desk::COMPANIES_NONE,
        _ => desk::EMPTY_HEATMAP,
    };
    Heatmap::Map(Box::new(Map {
        source_label: desk::HEATMAP_SOURCE.to_owned(),
        source: name,
        sources,
        lists_heading: desk::WIDGET_WATCHLISTS.to_owned(),
        sizes: [(desk::TILES_EQUAL, false), (desk::TILES_BY_SIZE, true)]
            .map(|(label, by_size)| Choice {
                label: label.to_owned(),
                chosen: arrange.by_size == by_size,
            })
            .into(),
        by_sector_label: desk::TILES_BY_SECTOR.to_owned(),
        by_sector: arrange.by_sector,
        groups: places.groups,
        sized: laid.by_size,
        tiles: places
            .tiles
            .into_iter()
            .filter_map(|(index, group, size)| {
                let t = tiles.get(index)?;
                Some(screen::Tile {
                    key: watch_view::key(t.instrument),
                    code: t.code.clone(),
                    ltp: t.ltp.clone(),
                    change_pct: t.change_pct.clone(),
                    step: step(t.bucket),
                    group,
                    size,
                })
            })
            .collect(),
        chosen: linked.map(|(i, _)| watch_view::key(i)),
        link: linked.and_then(|(_, colour)| screen_host::link_token(colour)),
        empty: empty.to_owned(),
        legend_label: desk::LEGEND.to_owned(),
        legend: Bucket::ALL.iter().map(|b| b.label()).collect(),
        detail: detail(arrange, companies),
    }))
}

impl ScreenPanel for HeatmapPanel {
    fn on_show(&mut self) -> Option<&mut OnShow> {
        Some(&mut self.on_show)
    }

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
        let companies = match &self.known {
            Some(known) => Companies::Read(known),
            None if self.asked.is_some_and(|(_, came)| !came) => Companies::None,
            None => Companies::Reading,
        };
        Screen::Heatmap(screen(
            self.source,
            (self.arrange, companies),
            lists,
            (&symbols, name),
            market,
            linked,
        ))
    }

    fn act(&mut self, action: Action, _: &mut Window, cx: &mut Context<'_, Self>) {
        match action {
            Action::Source { index: 0 } => self.set_source(Source::Market, cx),
            Action::Source { index: 1 } => self.set_source(Source::Largest, cx),
            Action::TileSize { by_size } => {
                let arrange = Arrange {
                    by_size,
                    ..self.arrange
                };
                self.set_arrange(arrange, cx);
            }
            Action::BySector { on } => {
                let arrange = Arrange {
                    by_sector: on,
                    ..self.arrange
                };
                self.set_arrange(arrange, cx);
            }
            Action::Source { index } => {
                let id = self
                    .h
                    .watch
                    .read(cx)
                    .lists
                    .lists
                    .get(index - 2)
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
        let saved = super::with_link(
            serde_json::json!({
                "source": self.source,
                "arrange": self.arrange,
            }),
            self.link,
        );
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
        self.on_show.drawn();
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
    use flinttrade_core::Decimal;

    const PLAIN: (Arrange, Companies<'static>) = (
        Arrange {
            by_size: false,
            by_sector: false,
        },
        Companies::Reading,
    );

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
            PLAIN,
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
            PLAIN,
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
        assert_eq!(m.sources.len(), lists.lists.len() + 2);
    }

    #[::core::prelude::v1::test]
    fn a_watchlist_source_is_marked_in_the_menu() {
        let lists = Watchlists::seeded();
        let id = lists.lists[0].id;
        let m = map(screen(
            Source::Watchlist { id },
            PLAIN,
            &lists,
            (&[], lists.lists[0].name.clone()),
            &market(),
            None,
        ));
        assert!(!m.sources[0].chosen);
        assert!(m.sources[2].chosen && m.sources[2].list);
        assert_eq!(m.source, lists.lists[0].name);
        assert!(m.tiles.is_empty());
        assert_eq!(m.chosen, None);
        assert_eq!(m.link, None);
    }

    #[::core::prelude::v1::test]
    fn the_largest_companies_stand_by_sector_and_size() {
        let company = |share: Instrument, sector: &str, crores: i64| company::Placed {
            symbol: share
                .as_share()
                .expect("a share")
                .symbol
                .as_str()
                .to_owned(),
            sector: Some(sector.to_owned()),
            size: Some(Decimal::from(crores * 10_000_000)),
        };
        let shares = [0, 1, 2].map(Instrument::test_share);
        let known = Known::of(company::Companies {
            as_of: Some("2026-12-28".to_owned()),
            companies: vec![
                company(shares[0], "Power", 400),
                company(shares[1], "Banks", 300),
                company(shares[2], "Banks", 200),
            ],
        });
        let arrange = Arrange {
            by_size: true,
            by_sector: true,
        };
        let shown = |arrange, companies, symbols: &[Instrument]| {
            map(screen(
                Source::Largest,
                (arrange, companies),
                &Watchlists::seeded(),
                (symbols, desk::LARGEST_COMPANIES.to_owned()),
                &market(),
                None,
            ))
        };
        let m = shown(arrange, Companies::Read(&known), known.largest());
        assert_eq!(m.groups, ["Banks", "Power"]);
        let sizes: Vec<_> = m.tiles.iter().map(|t| (t.group, t.size)).collect();
        assert_eq!(sizes, [(0, 300), (0, 200), (1, 400)]);
        assert_eq!(m.tiles[2].code, shares[0].short());
        assert!(m.sized && m.by_sector && m.sizes[1].chosen && m.sources[1].chosen);
        assert!(
            m.detail.ends_with("Sizes are NSE's of 28 Dec 2026."),
            "{}",
            m.detail
        );

        // Not read: the tiles are all alike and the note says why.
        let m = shown(arrange, Companies::None, &shares);
        assert!(!m.sized && m.groups.is_empty() && m.tiles.len() == 3);
        assert!(m.detail.contains(desk::COMPANIES_NONE));
        let m = shown(arrange, Companies::Reading, &[]);
        assert_eq!(m.empty, desk::COMPANIES_LATER);
        let m = shown(Arrange::default(), Companies::None, &shares);
        assert_eq!(m.detail, desk::HEATMAP_DETAIL);
    }

    #[::core::prelude::v1::test]
    fn steps_count_fall_to_rise() {
        assert_eq!(step(Bucket::Down3), 0);
        assert_eq!(step(Bucket::Flat), 3);
        assert_eq!(step(Bucket::Up3), 6);
    }
}
