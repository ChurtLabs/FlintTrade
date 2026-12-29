//! The watchlists widget: the desk's watchlists as tabs, each row with its
//! last price, change and change %. A fixed list is edited here (add,
//! remove and move symbols; add, rename and remove lists); a scan view
//! lists the symbols that match a saved scan now, worked out with the
//! core's scan conditions on the market's candles. A share is found by its
//! code or company through the engine ([`crate::share_find`]). In Practice with Upstox
//! connected the prices are live ([`crate::live`]); a symbol with no live
//! price (a share the engine does not know, or a strike Upstox does not list for the nearest
//! expiry) shows dashes. Scan views need the test market's candle history,
//! so with live prices they list no matches yet. With no prices at all the
//! widget shows its empty state.
//!
//! Clicking a row shows its symbol on the widget's link colour. The
//! watchlists themselves live in the [`WatchStore`] every widget shares,
//! saved beside the layout; the widget keeps only which list is open, its
//! link colour and whether the open list is being renamed. Its screen is
//! NSH's ([`crate::screen_host`]): a price tick changes the rows' figures
//! in the table NSH keeps, so it keeps its scroll. Which instruments get
//! live prices is the live feed's ([`crate::live::desk_shows`]), unchanged
//! here. Nothing here places an order.
//!
//! [`WatchStore`]: crate::watchlist::WatchStore

use std::cell::RefCell;
use std::time::Duration;

use flinttrade_screens::tracking::{
    Action, Screen, Tone,
    watchlists::{
        AddMenu, Find, Group, Item, ListMenu, Lists, WatchBody, WatchRow, WatchTable, Watchlists,
    },
};
use flinttrade_view::{
    theme::LinkColour,
    words::{desk, glossary},
};
use gpui_kit::component::{
    WindowExt as _,
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    menu::PopupMenu,
    notification::Notification,
};
use gpui_kit::*;
use serde_json::Value;

use super::WidgetHandles;
use crate::{
    engine::client::{BrokerRead, LinkError},
    instrument::Instrument,
    market::Market,
    scan_view::ScanCache,
    screen_host::{self, Mount, ScreenPanel},
    share_find::{self, Stand},
    watch_view::{self, saved_list},
    watchlist::{self, Watchlist, Watchlists as AllLists},
};

/// The name the layout knows this panel by.
pub const NAME: &str = "Watchlists";

/// How long typing must pause before a share is looked up.
const TYPING_PAUSE: Duration = Duration::from_millis(250);

/// The watchlists panel.
pub struct WatchlistsPanel {
    h: WidgetHandles,
    link: LinkColour,
    /// The open list's id; the first list when it is gone.
    list: Option<u32>,
    /// The scan views' matches, worked out again only when a candle closed.
    scans: RefCell<ScanCache>,
    /// The open list is being renamed: its tab is a field.
    renaming: bool,
    /// What the share search shows.
    find: Stand,
    /// The search under way; a new one replaces it.
    finding: Option<Task<()>>,
    mount: Option<Mount>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl WatchlistsPanel {
    /// A watchlists widget restored from `saved`, or a new one on
    /// `default_link`.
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
            list: saved_list(saved),
            scans: RefCell::default(),
            renaming: false,
            find: Stand::Idle,
            finding: None,
            mount: None,
            focus: cx.focus_handle(),
            _subs: subs,
        }
    }

    /// The open list's id, as it stands now.
    fn open_id(&self, cx: &App) -> Option<u32> {
        self.h
            .watch
            .read(cx)
            .lists
            .list_or_first(self.list)
            .map(|l| l.id)
    }

    fn open(&mut self, id: u32, cx: &mut Context<'_, Self>) {
        if self.list != Some(id) {
            self.list = Some(id);
            self.renaming = false;
            self.h.save.update(cx, |_, cx| cx.notify());
            cx.notify();
        }
    }

    /// Changes the watchlists and saves them.
    fn change<R>(
        &self,
        change: impl FnOnce(&mut AllLists) -> R,
        changed: impl Fn(&R) -> bool,
        cx: &mut Context<'_, Self>,
    ) -> R {
        self.h
            .watch
            .update(cx, |w, cx| w.change(change, changed, cx))
    }

    fn add_list(&mut self, scan: Option<u32>, window: &mut Window, cx: &mut Context<'_, Self>) {
        let added = self.change(
            |w| match scan {
                Some(scan) => w.add_scan_view(scan),
                None => w.add_list(),
            },
            Option::is_some,
            cx,
        );
        match added {
            Some(id) => self.open(id, cx),
            None => window.push_notification(Notification::warning(desk::WATCHLIST_LIMIT), cx),
        }
    }

    fn remove_list(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(id) = self.open_id(cx) {
            self.change(|w| w.remove_list(id), |r| *r, cx);
            self.list = None;
            self.renaming = false;
            self.h.save.update(cx, |_, cx| cx.notify());
            cx.notify();
        }
    }

    fn start_rename(&mut self, cx: &mut Context<'_, Self>) {
        if self.open_id(cx).is_some() && !self.renaming {
            self.renaming = true;
            cx.notify();
        }
    }

    /// Keeps the name typed in the open tab, and ends the renaming.
    fn rename(&mut self, name: &str, cx: &mut Context<'_, Self>) {
        if !self.renaming {
            return;
        }
        if let Some(id) = self.open_id(cx) {
            self.change(|w| w.rename(id, name), |r| *r, cx);
        }
        self.renaming = false;
        cx.notify();
    }

    fn add_item(
        &mut self,
        instrument: Instrument,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(id) = self.open_id(cx) else {
            return;
        };
        let added = self.change(|w| w.add_item(id, instrument), Result::is_ok, cx);
        if let Err(refused) = added {
            window.push_notification(Notification::warning(refused.words()), cx);
        }
    }

    /// Looks up the shares `text` finds, once typing pauses. The test
    /// market answers itself, in the tests.
    fn find_share(&mut self, text: &str, cx: &mut Context<'_, Self>) {
        self.finding = None;
        cx.notify();
        let Some(text) = share_find::query(text) else {
            self.find = Stand::Idle;
            return;
        };
        if let Some(feed) = &self.h.market.read(cx).feed {
            self.find = Stand::Found(share_find::in_test_market(feed, &text));
            return;
        }
        let engine = self.h.practice.read(cx).engine().clone();
        let Some(reader) = engine.read(cx).reader() else {
            self.find = Stand::SignedOut;
            return;
        };
        self.find = Stand::Looking;
        self.finding = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TYPING_PAUSE).await;
            let generation = reader.generation;
            let answer = cx
                .background_executor()
                .spawn(async move { reader.client.find_shares(&reader.session, &text) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.find = match &answer {
                    Ok(BrokerRead::Read(shares)) => Stand::Found(share_find::read(shares)),
                    Ok(BrokerRead::NotAllowed | BrokerRead::Unavailable)
                    | Err(LinkError::Unreadable(_)) => Stand::Failed,
                    Err(LinkError::SessionEnded | LinkError::NotRunning) => Stand::SignedOut,
                };
                if let Err(error) = &answer {
                    engine.update(cx, |link, cx| link.read_failed(generation, error, cx));
                }
                cx.notify();
            });
        }));
    }

    fn remove_item(&mut self, instrument: Instrument, cx: &mut Context<'_, Self>) {
        if let Some(id) = self.open_id(cx) {
            self.change(|w| w.remove_item(id, instrument), |r| *r, cx);
        }
    }

    fn move_item(&mut self, instrument: Instrument, up: bool, cx: &mut Context<'_, Self>) {
        if let Some(id) = self.open_id(cx) {
            self.change(|w| w.move_item(id, instrument, up), |r| *r, cx);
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

    /// The open list's symbols: its own, or its scan's matches now.
    fn symbols(&self, lists: &AllLists, list: &Watchlist, market: &Market) -> Vec<Instrument> {
        match list.scan {
            None => list.items.clone(),
            Some(scan) => {
                let (Some(scan), Some(feed)) = (lists.scan(scan), market.feed.as_ref()) else {
                    return Vec::new();
                };
                self.scans
                    .borrow_mut()
                    .matches(scan, feed)
                    .iter()
                    .map(|m| m.instrument)
                    .collect()
            }
        }
    }

    /// The instrument on the widget's colour, when it is linked.
    fn linked(&self, cx: &App) -> Option<Instrument> {
        (self.link != LinkColour::Unlinked).then(|| {
            self.h
                .links
                .read(cx)
                .links
                .follow(self.link, Instrument::NIFTY_FUT)
        })
    }
}

/// The watchlist menu for `lists`, with `open` the open list.
fn list_menu(lists: &AllLists, open: Option<&Watchlist>) -> ListMenu {
    let can_add = lists.lists.len() < watchlist::MAX_LISTS;
    let item = |label: &str, enabled: bool| Item {
        key: String::new(),
        label: label.to_owned(),
        enabled,
    };
    ListMenu {
        label: desk::WATCHLIST_MENU.to_owned(),
        add_list: item(desk::ADD_WATCHLIST, can_add),
        scans_heading: desk::ADD_SCAN_VIEW.to_owned(),
        scans: lists
            .scans
            .iter()
            .filter(|s| s.usable())
            .map(|s| Item {
                key: s.id.to_string(),
                label: s.name.clone(),
                enabled: can_add,
            })
            .collect(),
        rename: item(desk::RENAME_WATCHLIST, open.is_some()),
        remove: item(desk::REMOVE_WATCHLIST, lists.lists.len() > 1),
    }
}

/// The Add symbol menu for `list`, with `atm` the strike at the money.
fn add_menu(list: &Watchlist, market: &Market, linked: Option<Instrument>) -> AddMenu {
    let underlying = linked
        .and_then(Instrument::underlying)
        .filter(|&on| market.has_chain(on))
        .unwrap_or_default();
    let strikes = market.strikes_near(underlying, watch_view::STRIKES_EACH_SIDE);
    AddMenu {
        label: desk::ADD_SYMBOL.to_owned(),
        full: if watch_view::has_room(list) {
            String::new()
        } else {
            desk::WATCHLIST_FULL.to_owned()
        },
        groups: watch_view::add_choices(list, underlying, &strikes)
            .into_iter()
            .map(|g| Group {
                heading: g.heading.to_owned(),
                items: g
                    .choices
                    .into_iter()
                    .map(|c| Item {
                        key: watch_view::key(c.instrument),
                        label: c.label,
                        enabled: c.enabled,
                    })
                    .collect(),
            })
            .collect(),
    }
}

/// The field that finds a share to add to `list`, with where the search
/// stands; none once the list is full.
fn find_field(list: &Watchlist, stand: &Stand) -> Option<Find> {
    watch_view::has_room(list).then(|| Find {
        hint: desk::FIND_SHARE.to_owned(),
        note: stand.note().to_owned(),
        found: watch_view::found_choices(list, stand.found())
            .into_iter()
            .map(|c| Item {
                key: watch_view::key(c.instrument),
                label: c.label,
                enabled: c.enabled,
            })
            .collect(),
    })
}

/// `instrument`'s row at the market's quote: dashes without one.
fn watch_row(instrument: Instrument, market: &Market) -> WatchRow {
    let row = watch_view::row(
        instrument,
        market.company(instrument),
        market.quote(instrument),
    );
    WatchRow {
        key: watch_view::key(instrument),
        symbol: row.symbol,
        name: row.name,
        last: row.last,
        change: row.change,
        change_pct: row.change_pct,
        tone: match row.up {
            Some(true) => Tone::Up,
            Some(false) => Tone::Down,
            None => Tone::Plain,
        },
        priced: row.priced,
    }
}

/// The screen for the open list `open` of `lists` on `market`, with
/// `symbols` its symbols now, `find` where the share search stands and
/// `linked` the instrument on the widget's
/// colour.
#[must_use]
pub fn screen(
    lists: &AllLists,
    open: Option<&Watchlist>,
    symbols: &[Instrument],
    market: &Market,
    linked: Option<Instrument>,
    renaming: bool,
    find: &Stand,
) -> Watchlists {
    if !market.has_prices() {
        return Watchlists::NoData {
            heading: desk::NO_MARKET_DATA.to_owned(),
            detail: desk::NO_MARKET_DATA_DETAIL.to_owned(),
        };
    }
    let tabs = lists.lists.iter().map(watch_view::tab_label).collect();
    let menu = list_menu(lists, open);
    let Some(list) = open else {
        return Watchlists::Lists(Box::new(Lists {
            tabs,
            open: None,
            menu,
            body: WatchBody::Empty {
                heading: desk::EMPTY_WATCHLIST.to_owned(),
                detail: desk::WATCHLIST_DETAIL.to_owned(),
            },
            ..Lists::default()
        }));
    };
    let is_scan = list.scan.is_some();
    let body = if symbols.is_empty() {
        let (heading, detail) = if is_scan {
            (desk::NO_MATCHES, desk::SCAN_DETAIL)
        } else {
            (desk::EMPTY_WATCHLIST, desk::WATCHLIST_DETAIL)
        };
        WatchBody::Empty {
            heading: heading.to_owned(),
            detail: detail.to_owned(),
        }
    } else {
        WatchBody::Table(WatchTable {
            columns: [desk::NAME, glossary::LTP, desk::CHANGE, desk::CHANGE_PCT]
                .map(str::to_owned)
                .to_vec(),
            rows: symbols.iter().map(|&i| watch_row(i, market)).collect(),
            editable: !is_scan,
            chosen: linked.map(watch_view::key),
            buttons: [desk::MOVE_UP, desk::MOVE_DOWN, desk::REMOVE_SYMBOL].map(str::to_owned),
        })
    };
    Watchlists::Lists(Box::new(Lists {
        tabs,
        open: lists.lists.iter().position(|l| l.id == list.id),
        menu,
        renaming: renaming.then(|| list.name.clone()),
        add: (!is_scan).then(|| add_menu(list, market, linked)),
        find: (!is_scan).then(|| find_field(list, find)).flatten(),
        scan: list
            .scan
            .and_then(|id| lists.scan(id))
            .map(|s| format!("{}: {}", desk::SCAN, watchlist::scan_text(s))),
        body,
    }))
}

impl ScreenPanel for WatchlistsPanel {
    fn screen(&self, cx: &App) -> Screen {
        let lists = &self.h.watch.read(cx).lists;
        let market = self.h.market.read(cx);
        let open = lists.list_or_first(self.list);
        let symbols = open.map_or_else(Vec::new, |l| self.symbols(lists, l, market));
        Screen::Watchlists(screen(
            lists,
            open,
            &symbols,
            market,
            self.linked(cx),
            self.renaming,
            &self.find,
        ))
    }

    fn act(&mut self, action: Action, window: &mut Window, cx: &mut Context<'_, Self>) {
        let symbol = |key: &str| watch_view::from_key(key);
        match action {
            Action::OpenList { index } => {
                let id = self.h.watch.read(cx).lists.lists.get(index).map(|l| l.id);
                if let Some(id) = id {
                    self.open(id, cx);
                }
            }
            Action::AddList => self.add_list(None, window, cx),
            Action::AddScanView { key } => {
                if let Ok(scan) = key.parse::<u32>() {
                    self.add_list(Some(scan), window, cx);
                }
            }
            Action::StartRename => self.start_rename(cx),
            Action::Rename { name } => self.rename(&name, cx),
            Action::RemoveList => self.remove_list(cx),
            Action::FindShare { text } => self.find_share(&text, cx),
            Action::AddSymbol { key } => {
                if let Some(i) = symbol(&key) {
                    self.add_item(i, window, cx);
                }
            }
            Action::Follow { key } => {
                if let Some(i) = symbol(&key) {
                    self.follow(i, cx);
                }
            }
            Action::MoveSymbol { key, up } => {
                if let Some(i) = symbol(&key) {
                    self.move_item(i, up, cx);
                }
            }
            Action::RemoveSymbol { key } => {
                if let Some(i) = symbol(&key) {
                    self.remove_item(i, cx);
                }
            }
            _ => {}
        }
    }
}

impl EventEmitter<PanelEvent> for WatchlistsPanel {}
impl Focusable for WatchlistsPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}
impl BasePanel for WatchlistsPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, cx: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        let saved = match self.open_id(cx) {
            Some(id) => serde_json::json!({ "list": id }),
            None => Value::Null,
        };
        state.info = PanelInfo::panel(super::with_link(saved, self.link));
        state
    }
}
impl Panel for WatchlistsPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(desk::WIDGET_WATCHLISTS, self.link, &self.h.appearance, cx)
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::WIDGET_WATCHLISTS.into())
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

impl Render for WatchlistsPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let mut mount = self.mount.take();
        let shown = screen_host::mounted(
            self,
            &mut mount,
            &self.h.appearance,
            desk::WIDGET_WATCHLISTS,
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

    fn first(lists: &AllLists) -> Watchlist {
        lists.list_or_first(None).cloned().expect("a list")
    }

    fn table(w: &Watchlists) -> &WatchTable {
        match w {
            Watchlists::Lists(l) => match &l.body {
                WatchBody::Table(t) => t,
                WatchBody::Empty { .. } => panic!("no rows"),
            },
            Watchlists::NoData { .. } => panic!("no data"),
        }
    }

    #[::core::prelude::v1::test]
    fn no_prices_shows_the_empty_state_alone() {
        let lists = AllLists::seeded();
        let open = first(&lists);
        let shown = screen(
            &lists,
            Some(&open),
            &open.items,
            &Market::empty(),
            None,
            false,
            &Stand::Idle,
        );
        assert_eq!(
            shown,
            Watchlists::NoData {
                heading: desk::NO_MARKET_DATA.to_owned(),
                detail: desk::NO_MARKET_DATA_DETAIL.to_owned(),
            }
        );
    }

    #[::core::prelude::v1::test]
    fn a_fixed_list_shows_its_rows_on_the_market_and_the_linked_row() {
        let lists = AllLists::seeded();
        let open = first(&lists);
        let market = market();
        let shown = screen(
            &lists,
            Some(&open),
            &open.items,
            &market,
            Some(open.items[0]),
            false,
            &Stand::Idle,
        );
        let rows = table(&shown);
        assert_eq!(rows.rows.len(), open.items.len());
        assert!(rows.editable);
        assert_eq!(rows.chosen, Some(watch_view::key(open.items[0])));
        let quote = market.quote(open.items[0]).expect("a quote");
        assert_eq!(rows.rows[0].last, quote.last_text());
        assert!(rows.rows[0].priced);
        let Watchlists::Lists(l) = &shown else {
            unreachable!()
        };
        assert!(l.add.is_some());
        assert_eq!(l.scan, None);
        assert_eq!(l.open, Some(0));
        assert_eq!(l.renaming, None);
    }

    #[::core::prelude::v1::test]
    fn a_symbol_without_a_price_shows_dashes() {
        let row = watch_row(Instrument::test_share(0), &Market::empty());
        assert_eq!(row.last, desk::NO_VALUE);
        assert_eq!(row.change, desk::NO_VALUE);
        assert_eq!(row.change_pct, desk::NO_VALUE);
        assert!(!row.priced);
        assert_eq!(row.tone, Tone::Plain);
    }

    #[::core::prelude::v1::test]
    fn renaming_shows_the_open_lists_name_in_its_tab() {
        let lists = AllLists::seeded();
        let open = first(&lists);
        let shown = screen(
            &lists,
            Some(&open),
            &open.items,
            &market(),
            None,
            true,
            &Stand::Idle,
        );
        let Watchlists::Lists(l) = shown else {
            panic!("lists")
        };
        assert_eq!(l.renaming, Some(open.name.clone()));
    }

    #[::core::prelude::v1::test]
    fn an_empty_list_says_how_to_fill_it() {
        let lists = AllLists::seeded();
        let open = first(&lists);
        let shown = screen(
            &lists,
            Some(&open),
            &[],
            &market(),
            None,
            false,
            &Stand::Idle,
        );
        let Watchlists::Lists(l) = shown else {
            panic!("lists")
        };
        assert_eq!(
            l.body,
            WatchBody::Empty {
                heading: desk::EMPTY_WATCHLIST.to_owned(),
                detail: desk::WATCHLIST_DETAIL.to_owned(),
            }
        );
    }

    #[::core::prelude::v1::test]
    fn the_add_menu_greys_listed_symbols_and_names_them_by_key() {
        let mut list = first(&AllLists::seeded());
        list.items = vec![Instrument::NIFTY_FUT];
        let market = market();
        let menu = add_menu(&list, &market, None);
        assert!(menu.full.is_empty());
        let future = &menu.groups[0].items[0];
        assert!(!future.enabled);
        assert_eq!(
            watch_view::from_key(&future.key),
            Some(Instrument::NIFTY_FUT)
        );
        let option = &menu.groups[1].items[0];
        assert_eq!(
            watch_view::from_key(&option.key),
            Some(Instrument::nifty_call(23_900))
        );
    }

    #[::core::prelude::v1::test]
    fn a_found_share_is_offered_with_its_company_unless_the_list_has_it() {
        let mut list = first(&AllLists::seeded());
        let feed = market().feed.expect("the test market");
        let found = Stand::Found(share_find::in_test_market(&feed, "am"));
        list.items = vec![Instrument::test_share(0)];
        let field = find_field(&list, &found).expect("a field");
        assert!(field.note.is_empty());
        let amber = &field.found[0];
        assert_eq!(
            (amber.label.as_str(), amber.enabled),
            ("AMBER  Amber Motors", false)
        );
        list.items.clear();
        let field = find_field(&list, &found).expect("a field");
        assert!(field.found[0].enabled);
        assert_eq!(
            watch_view::from_key(&field.found[0].key),
            Some(Instrument::test_share(0))
        );
        // A full list has no field: the Add button says it is full.
        list.items = vec![Instrument::NIFTY_FUT; watchlist::MAX_ITEMS];
        assert_eq!(find_field(&list, &found), None);
        // Its row shows the company under the code.
        let row = watch_row(Instrument::test_share(0), &market());
        assert_eq!(
            (row.symbol.as_str(), row.name.as_str()),
            ("AMBER", "Amber Motors")
        );
    }

    #[::core::prelude::v1::test]
    fn the_menu_keeps_at_least_one_list() {
        let lists = AllLists::seeded();
        let menu = list_menu(&lists, lists.list_or_first(None));
        assert_eq!(menu.remove.enabled, lists.lists.len() > 1);
        assert_eq!(
            menu.add_list.enabled,
            lists.lists.len() < watchlist::MAX_LISTS
        );
        assert!(menu.scans.iter().all(|s| s.key.parse::<u32>().is_ok()));
    }
}
