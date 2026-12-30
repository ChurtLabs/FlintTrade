//! The Covered calls widget: the shares a broker account holds, and the
//! calls that could be sold against the one chosen, in whole lots of its
//! free shares ([`flinttrade_desk_core::covered_call`]).
//!
//! It reads a real account and changes nothing in it. **Add** puts a sold
//! call in the basket the options tools share; nothing here places an
//! order.
//!
//! Its screen is NSH's ([`crate::screen_host`]): a page of blocks
//! ([`page`]).

use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};

use flinttrade_core::{
    Decimal,
    codes::{OptionKind, Side},
};
use flinttrade_desk_core::{
    engine::client::{AccountId, PortfolioSnapshot},
    portfolio_view::{self as portfolio, Body, Tab},
};
use flinttrade_screens::tracking::{
    Action, Screen, Tone,
    board::{Cell, Column, Table},
    page::Page,
};
use flinttrade_view::words::{covered as w, portfolio as pw};
use flinttrade_view::{en_in, theme::LinkColour, words::desk};
use gpui_kit::component::{
    WindowExt as _,
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    menu::PopupMenu,
};
use gpui_kit::*;
use serde_json::Value;

use super::WidgetHandles;
use super::payoff::Following;
use crate::{
    basket::Basket,
    chain_view::{self, ChainView},
    covered_call::{Call, Owned, calls, lots, owned, sold_calls},
    engine::{EngineLink, now_ist},
    instrument::Instrument,
    page::{Builder, column, noted, tab},
    screen_host::{self, Mount, OnShow, ScreenPanel},
    underlying::{Strike, Underlying},
};

/// The name the layout knows this panel by.
pub const NAME: &str = "CoveredCalls";

/// How often the account is read. The engine asks the broker each time.
const POLL: Duration = Duration::from_mins(1);
/// How often the widget looks whether it is time to.
const BEAT: Duration = Duration::from_secs(5);
/// Strikes either side of the money.
const NEAR: usize = 10;
/// How many expiries are offered.
const EXPIRIES: usize = 3;

mod press {
    pub const ACCOUNT: &str = "account-";
    pub const SHARE: &str = "share-";
    pub const EXPIRY: &str = "expiry-";
    pub const ADD: &str = "add-";
}

/// The calls of the share chosen.
#[derive(Clone, Debug, PartialEq)]
pub struct Offered {
    /// The expiries to choose from, and the one shown.
    pub expiries: Vec<time::Date>,
    /// Which of them is shown.
    pub at: usize,
    /// Shares in one lot.
    pub lot: u32,
    /// The share's price.
    pub spot: Decimal,
    /// The chain there.
    pub view: ChainView,
}

/// What the account holds.
#[derive(Clone, Debug, PartialEq)]
pub enum Shares {
    /// Why there is nothing to show: a heading and what to do.
    Not(String, String),
    /// Its shares.
    Held(Vec<Owned>),
}

/// What the widget has to show.
#[derive(Clone, Debug, PartialEq)]
pub struct Sight {
    /// The accounts, and whether each is the one shown.
    pub accounts: Vec<(String, bool)>,
    /// What it holds.
    pub shares: Shares,
    /// The share chosen.
    pub on: Option<Underlying>,
    /// Units of its calls the account has sold; `None` when its positions
    /// can't be read.
    pub sold: Option<u64>,
    /// Lots of its calls the basket sells.
    pub waiting: u32,
    /// Its calls; `None` while they are read or when it has none.
    pub offered: Option<Offered>,
}

/// The covered calls panel.
pub struct CoveredCallsPanel {
    h: WidgetHandles,
    engine: Entity<EngineLink>,
    link: LinkColour,
    /// The share chosen, kept while the widget is not linked.
    on: Option<Underlying>,
    expiry: usize,
    read: Option<(u64, PortfolioSnapshot)>,
    picked: Option<AccountId>,
    asked: Option<Instant>,
    reading: Option<Task<()>>,
    streamed: BTreeSet<Strike>,
    on_show: OnShow,
    mount: Option<Mount>,
    focus: FocusHandle,
    _beat: Task<()>,
    _subs: Vec<Subscription>,
}

impl CoveredCallsPanel {
    /// A widget restored from `saved`, or a new one on `default_link`.
    pub fn new(
        h: &WidgetHandles,
        saved: Option<&Value>,
        default_link: LinkColour,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let engine = h.practice.read(cx).engine().clone();
        Following::until_closed(h, cx);
        let beat = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(BEAT).await;
                let beaten = this.update(cx, |this, cx| {
                    // A hidden one does not read.
                    if this.on_show.seen() {
                        this.refresh(false, cx);
                        this.stream(cx);
                        cx.notify();
                    }
                });
                if beaten.is_err() {
                    break;
                }
            }
        });
        let mut panel = Self {
            h: h.clone(),
            link: super::saved_link(saved, default_link),
            on: saved
                .and_then(|saved| serde_json::from_value(saved.get("on")?.clone()).ok())
                .flatten(),
            expiry: 0,
            read: None,
            picked: None,
            asked: None,
            reading: None,
            streamed: BTreeSet::new(),
            on_show: OnShow::default(),
            mount: None,
            focus: cx.focus_handle(),
            _beat: beat,
            _subs: vec![
                cx.observe(&h.links, |this, _, cx| this.follow(cx)),
                cx.observe(&h.appearance, |_, _, cx| cx.notify()),
                cx.observe(&h.basket, |_, _, cx| cx.notify()),
                cx.observe(&h.market, |this, _, cx| {
                    // Its contracts may have just been named.
                    if this.streamed.is_empty() {
                        this.stream(cx);
                    }
                    cx.notify();
                }),
                cx.observe(&engine, |this, _, cx| this.follow_engine(cx)),
            ],
            engine,
        };
        panel.follow(cx);
        panel.stream(cx);
        panel.refresh(true, cx);
        panel
    }

    /// Follows the share on the link colour; an index changes nothing.
    fn follow(&mut self, cx: &mut Context<'_, Self>) {
        if self.link == LinkColour::Unlinked {
            return;
        }
        let links = &self.h.links.read(cx).links;
        let shown = links.follow(self.link, Instrument::NIFTY_FUT);
        let on = super::company::share_of(shown).and_then(Underlying::of_share);
        if on.is_some() && on != self.on {
            self.look_at(on, cx);
        }
    }

    fn look_at(&mut self, on: Option<Underlying>, cx: &mut Context<'_, Self>) {
        self.on = on;
        self.expiry = 0;
        self.streamed.clear();
        self.stream(cx);
        self.h.save.update(cx, |_, cx| cx.notify());
        cx.notify();
    }

    /// Reads at once with a new session, and forgets the account when there
    /// is none, so a signed-out desk shows no holding.
    fn follow_engine(&mut self, cx: &mut Context<'_, Self>) {
        let now = self.engine.read(cx).reader().map(|r| r.generation);
        if now.is_none() {
            self.read = None;
            self.reading = None;
            self.picked = None;
        } else if self.read.as_ref().map(|(g, _)| *g) != now {
            self.refresh(true, cx);
        }
        cx.notify();
    }

    /// Reads the account when it is time to, or at once.
    fn refresh(&mut self, at_once: bool, cx: &mut Context<'_, Self>) {
        if self.reading.is_some() || !at_once && self.asked.is_some_and(|at| at.elapsed() < POLL) {
            return;
        }
        let Some(reader) = self.engine.read(cx).reader() else {
            return;
        };
        self.asked = Some(Instant::now());
        let generation = reader.generation;
        let (now, picked) = (now_ist(), self.picked.clone());
        let job = cx.background_executor().spawn(async move {
            reader
                .client
                .portfolio(&reader.session, picked.as_ref(), now)
        });
        self.reading = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.reading = None;
                let current = this.engine.read(cx).reader().map(|r| r.generation);
                if current != Some(generation) {
                    return;
                }
                match result {
                    Ok(read) => this.read = Some((generation, read)),
                    Err(error) => {
                        let engine = this.engine.clone();
                        engine.update(cx, |link, cx| link.read_failed(generation, &error, cx));
                    }
                }
                cx.notify();
            });
        }));
    }

    /// The share's expiry shown, as the market names it; `None` for the
    /// nearest.
    fn named(&self, on: Underlying, cx: &App) -> Option<time::Date> {
        let live = &self.h.market.read(cx).live;
        let chain = live.book()?.chain(on)?;
        chain.named(*chain.expiries().get(self.expiry)?)
    }

    /// Has the strikes near the money streamed.
    fn stream(&mut self, cx: &mut Context<'_, Self>) {
        let wanted = self.on.map(|on| {
            let expiry = self.named(on, cx);
            let live = &self.h.market.read(cx).live;
            self.streamed = chain_view::near_money(live, on, expiry, NEAR, &self.streamed);
            chain_view::wanted(on, expiry, &self.streamed)
        });
        let id = cx.entity_id().as_u64();
        self.h
            .links
            .update(cx, |l, cx| l.chain_shows(id, wanted, cx));
    }

    fn offered(&self, cx: &App) -> Option<Offered> {
        let on = self.on?;
        let expiry = self.named(on, cx);
        let live = &self.h.market.read(cx).live;
        let chain = live.book()?.chain(on)?;
        let spot = on
            .share()
            .and_then(|share| live.live_quote(Instrument::Share(share)))
            .or_else(|| live.live_quote(Instrument::future(on)))?;
        Some(Offered {
            expiries: chain.expiries().into_iter().take(EXPIRIES).collect(),
            at: self.expiry,
            lot: chain.lot_on(expiry)?,
            spot: spot.last,
            view: chain_view::build_live(live, on, expiry, NEAR, now_ist())?,
        })
    }

    fn sight(&self, cx: &App) -> Sight {
        let (accounts, shares) = held(
            self.engine.read(cx).reader().is_some(),
            self.read.as_ref().map(|(_, read)| read),
            self.picked.as_ref(),
        );
        Sight {
            accounts,
            shares,
            on: self.on,
            sold: self.on.and_then(|on| {
                let held = self.read.as_ref()?.1.held.as_ref()?;
                Some(sold_calls(held.positions.read()?, on))
            }),
            waiting: self
                .on
                .map_or(0, |on| waiting(&self.h.basket.read(cx).basket, on)),
            offered: self.offered(cx),
        }
    }

    fn pressed(&mut self, id: &str, window: &mut Window, cx: &mut Context<'_, Self>) {
        if let Some(index) = id.strip_prefix(press::ACCOUNT) {
            let picked = index.parse().ok().and_then(|index| {
                portfolio::account_at(self.read.as_ref().map(|(_, read)| read)?, index)
            });
            if picked.is_some() && picked != self.picked {
                self.picked = picked;
                self.reading = None;
                self.refresh(true, cx);
                cx.notify();
            }
        } else if let Some(on) = id.strip_prefix(press::SHARE).and_then(Underlying::new) {
            self.look_at(Some(on), cx);
            if let Some(share) = on.share() {
                super::share_box::share_on_link(&self.h, self.link, share, cx);
            }
        } else if let Some(at) = id.strip_prefix(press::EXPIRY).and_then(|n| n.parse().ok()) {
            self.expiry = at;
            self.streamed.clear();
            self.stream(cx);
            cx.notify();
        } else if let Some(paise) = id.strip_prefix(press::ADD) {
            self.add(paise, window, cx);
        }
    }

    /// Puts the call at the strike pressed in the basket, sold, for the lots
    /// the free shares cover (one when they cover none).
    fn add(&self, paise: &str, window: &mut Window, cx: &mut Context<'_, Self>) {
        let sight = self.sight(cx);
        let (Some(on), Some(offered)) = (sight.on, &sight.offered) else {
            return;
        };
        let covered = covered(&sight, offered);
        let Some(call) = calls(&offered.view, offered.spot, 1)
            .into_iter()
            .find(|call| call.strike.paise().to_string() == paise)
        else {
            return;
        };
        let mut leg = chain_view::leg_for(
            on,
            Side::Sell,
            OptionKind::Call,
            call.strike,
            offered.view.expiry,
        );
        leg.lots = covered.max(1);
        let added = self.h.basket.update(cx, |b, cx| b.add(leg, cx));
        window.push_notification(super::basket::added_notice(added), cx);
    }

    fn set_link(&mut self, link: LinkColour, cx: &mut Context<'_, Self>) {
        if link != self.link {
            self.link = link;
            self.follow(cx);
            self.h.save.update(cx, |_, cx| cx.notify());
            cx.notify();
        }
    }
}

/// The accounts, and the shares of the one shown or why there are none.
fn held(
    signed_in: bool,
    read: Option<&PortfolioSnapshot>,
    picked: Option<&AccountId>,
) -> (Vec<(String, bool)>, Shares) {
    if !signed_in {
        let why = Shares::Not(
            pw::NEEDS_ENGINE.to_owned(),
            w::NEEDS_ENGINE_DETAIL.to_owned(),
        );
        return (Vec::new(), why);
    }
    // The portfolio already says why an account can't be read.
    let shown = portfolio::view(read, picked, Tab::Holdings);
    let list = read
        .and_then(|read| read.held.as_ref())
        .and_then(|held| held.holdings.read());
    let shares = match (shown.sheet.body, list) {
        (Body::Table { .. }, Some(list)) => Shares::Held(owned(list)),
        (Body::Note(words), _) => Shares::Not(words, String::new()),
        (Body::Empty { .. }, Some(_)) | (Body::Table { .. }, None) => Shares::Held(Vec::new()),
        (Body::Empty { heading, detail }, None) => Shares::Not(heading, detail),
    };
    (shown.accounts, shares)
}

/// The holding of the share chosen.
fn chosen(sight: &Sight) -> Option<&Owned> {
    let Shares::Held(all) = &sight.shares else {
        return None;
    };
    all.iter().find(|one| Some(one.on) == sight.on)
}

/// How many more lots of it the free shares cover, past the calls already
/// sold and those in the basket.
fn covered(sight: &Sight, offered: &Offered) -> u32 {
    let sold = sight.sold.unwrap_or(0);
    chosen(sight).map_or(0, |one| {
        lots(one.free.saturating_sub(sold), offered.lot).saturating_sub(sight.waiting)
    })
}

/// The lots of `on`'s calls that `basket` sells.
fn waiting(basket: &Basket, on: Underlying) -> u32 {
    basket
        .legs()
        .iter()
        .filter(|leg| {
            leg.underlying == on
                && leg.side == Side::Sell
                && leg.kind.option_kind() == Some(OptionKind::Call)
        })
        .map(|leg| basket.order_lots(leg))
        .fold(0, u32::saturating_add)
}

fn whole(value: u64) -> String {
    en_in::number(Decimal::from(value), 0)
}

fn figure(title: &str, width: f32) -> Column {
    let mut c = column(title, width, false);
    c.end = true;
    c.numbers = true;
    c
}

/// The widget's page.
#[must_use]
pub fn page(sight: &Sight) -> Page {
    let mut b = Builder::widget();
    if sight.accounts.len() > 1 {
        b.controls(
            "accounts",
            sight
                .accounts
                .iter()
                .enumerate()
                .map(|(n, (label, on))| tab(&format!("{}{n}", press::ACCOUNT), label, *on))
                .collect(),
        );
    }
    let all = match &sight.shares {
        Shares::Not(heading, detail) => {
            b.empty("nothing", heading, detail);
            return b.finish();
        }
        Shares::Held(all) => all,
    };
    if all.is_empty() {
        b.empty("nothing", w::NO_SHARES, w::NO_SHARES_DETAIL);
        return b.finish();
    }
    if let Some(on) = sight.on {
        against(&mut b, sight, on);
    } else {
        b.quiet("pick", w::PICK);
    }
    b.heading("shares", w::HOLDINGS, None);
    b.table(
        "holdings",
        Table {
            columns: vec![
                column(w::SHARE, 120.0, true),
                figure(w::HELD, 84.0),
                figure(w::FREE, 84.0),
            ],
            rows: all
                .iter()
                .map(|one| {
                    let code = one.on.as_str();
                    vec![
                        Cell::press(code, format!("{}{code}", press::SHARE)),
                        Cell::plain(whole(one.held)),
                        Cell::plain(whole(one.free)),
                    ]
                })
                .collect(),
        },
    );
    b.finish()
}

/// The calls that could be sold against the share chosen.
fn against(b: &mut Builder, sight: &Sight, on: Underlying) {
    let name = on.as_str();
    b.place(name);
    let Some(offered) = &sight.offered else {
        b.heading("who", name, None);
        b.text("none", w::NO_OPTIONS, Tone::Plain);
        b.quiet("none-detail", w::NO_OPTIONS_DETAIL);
        return;
    };
    let fits = covered(sight, offered);
    let lot = whole(offered.lot.into());
    b.heading(
        "who",
        &format!("{name} {}", en_in::rupees(offered.spot, 2)),
        (fits > 0).then(|| w::against(&whole(fits.into()), &lot)),
    );
    if fits == 0 {
        b.warning(
            "uncovered",
            match chosen(sight) {
                Some(one) if one.free >= u64::from(offered.lot) => w::ALL_COVERED.to_owned(),
                Some(one) => {
                    let short = u64::from(offered.lot).saturating_sub(one.free);
                    w::too_few(&lot, &whole(short))
                }
                None => w::not_held(name, &lot),
            },
        );
    }
    let sold = sight.sold.unwrap_or(0) + u64::from(sight.waiting) * u64::from(offered.lot);
    if chosen(sight).is_some() && sight.sold.is_none() {
        b.warning("positions", w::NO_POSITIONS);
    } else if fits > 0 && sold > 0 {
        b.quiet("sold", w::already(&whole(sold)));
    }
    b.controls(
        "expiries",
        offered
            .expiries
            .iter()
            .enumerate()
            .map(|(n, day)| {
                tab(
                    &format!("{}{n}", press::EXPIRY),
                    &en_in::day_month(*day),
                    n == offered.at,
                )
            })
            .collect(),
    );
    let units = u64::from(offered.lot) * u64::from(fits.max(1));
    let all = calls(&offered.view, offered.spot, units);
    if all.is_empty() {
        let any = offered.view.rows.iter().any(|row| row.call.last.is_some());
        b.quiet("no-calls", if any { w::NO_CALLS } else { w::NO_PRICES });
    } else {
        b.table("calls", table(&all));
        b.quiet("means", w::MEANS);
    }
    b.quiet("risk", w::RISK);
    b.quiet("margin", w::MARGIN);
}

fn table(all: &[Call]) -> Table {
    let percent = |part: Decimal| en_in::percent(part * Decimal::ONE_HUNDRED, 2);
    Table {
        columns: vec![
            figure(w::STRIKE, 66.0),
            figure(w::PRICE, 66.0),
            figure(w::YOU_GET, 76.0),
            figure(w::IF_SOLD, 84.0),
            column(w::BASKET, 52.0, true),
        ],
        rows: all
            .iter()
            .map(|call| {
                vec![
                    Cell::plain(call.strike.label()),
                    noted(
                        en_in::number(call.price, 2),
                        (!call.bid).then(|| w::LAST_TRADE.to_owned()),
                        if call.bid { Tone::Plain } else { Tone::Muted },
                    ),
                    noted(
                        en_in::rupees(call.premium, 0),
                        Some(percent(call.kept)),
                        Tone::Plain,
                    ),
                    noted(
                        percent(call.called),
                        Some(
                            call.above
                                .and_then(|above| Decimal::try_from(above * 100.0).ok())
                                .map_or_else(
                                    || w::NOT_KNOWN.to_owned(),
                                    |above| w::likely(&en_in::percent(above, 0)),
                                ),
                        ),
                        Tone::Plain,
                    ),
                    Cell::press(w::ADD, format!("{}{}", press::ADD, call.strike.paise())),
                ]
            })
            .collect(),
    }
}

impl ScreenPanel for CoveredCallsPanel {
    fn on_show(&mut self) -> Option<&mut OnShow> {
        Some(&mut self.on_show)
    }

    fn screen(&self, cx: &App) -> Screen {
        Screen::Page(Box::new(page(&self.sight(cx))))
    }

    fn act(&mut self, action: Action, window: &mut Window, cx: &mut Context<'_, Self>) {
        if let Action::Press { id } = action {
            self.pressed(&id, window, cx);
        }
    }
}

impl EventEmitter<PanelEvent> for CoveredCallsPanel {}
impl Focusable for CoveredCallsPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}
impl BasePanel for CoveredCallsPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        let saved = serde_json::json!({ "on": self.on });
        state.info = PanelInfo::panel(super::with_link(saved, self.link));
        state
    }
}
impl Panel for CoveredCallsPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(desk::WIDGET_COVERED, self.link, &self.h.appearance, cx)
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::WIDGET_COVERED.into())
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

impl Render for CoveredCallsPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        self.on_show.drawn();
        let mut mount = self.mount.take();
        let shown = screen_host::mounted(
            self,
            &mut mount,
            &self.h.appearance.clone(),
            desk::WIDGET_COVERED,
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
    use flinttrade_screens::tracking::page::Part as Block;

    fn on() -> Underlying {
        Underlying::new("RELIANCE").expect("share")
    }

    fn sight(free: u64) -> Sight {
        let feed = Feed::test_market(5, time::macros::date!(2026 - 12 - 14));
        let view = chain_view::build(&feed, feed.expiry, 5);
        let spot = Decimal::try_from(view.atm).expect("spot");
        Sight {
            accounts: Vec::new(),
            shares: Shares::Held(vec![Owned {
                on: on(),
                held: free + 5,
                free,
            }]),
            on: Some(on()),
            sold: Some(0),
            waiting: 0,
            offered: Some(Offered {
                expiries: vec![feed.expiry.date()],
                at: 0,
                lot: 500,
                spot,
                view,
            }),
        }
    }

    fn part<'a>(page: &'a Page, id: &str) -> Option<&'a Block> {
        page.blocks.iter().find(|b| b.id == id).map(|b| &b.part)
    }

    #[::core::prelude::v1::test]
    fn whole_lots_of_the_free_shares_are_covered() {
        let page = page(&sight(1_400));
        let Some(Block::Heading { aside, .. }) = part(&page, "who") else {
            panic!("no heading");
        };
        assert_eq!(aside.as_deref(), Some("Covers 2 lots of 500"));
        assert!(part(&page, "uncovered").is_none());
        let Some(Block::Table { table }) = part(&page, "calls") else {
            panic!("no calls");
        };
        for row in &table.rows {
            assert_eq!(row.len(), table.columns.len());
            let press = row.last().and_then(|cell| cell.press.as_deref());
            assert!(press.is_some_and(|p| p.starts_with("add-")));
        }
    }

    /// The narrowest group of a new layout is 344 points wide: with a wider
    /// table the Add buttons are off its edge.
    #[::core::prelude::v1::test]
    fn the_calls_fit_a_narrow_panel() {
        let page = page(&sight(1_400));
        let Some(Block::Table { table }) = part(&page, "calls") else {
            panic!("no calls");
        };
        let wide: f32 = table.columns.iter().map(|c| c.width).sum();
        assert!(wide <= 344.0, "{wide} points");
    }

    #[::core::prelude::v1::test]
    fn shares_cover_a_call_once() {
        let lots = |sold, waiting| {
            let mut sight = sight(1_400);
            (sight.sold, sight.waiting) = (sold, waiting);
            let offered = sight.offered.clone().expect("calls");
            let shown = page(&sight);
            let warned = part(&shown, "uncovered").is_some();
            let said = part(&shown, "sold").is_some() || part(&shown, "positions").is_some();
            (covered(&sight, &offered), warned, said)
        };
        assert_eq!(lots(Some(0), 0), (2, false, false));
        assert_eq!(lots(Some(500), 0), (1, false, true));
        assert_eq!(lots(Some(0), 1), (1, false, true));
        assert_eq!(lots(Some(500), 1), (0, true, false));
        assert_eq!(lots(None, 0), (2, false, true));
    }

    #[::core::prelude::v1::test]
    fn the_basket_s_sold_calls_are_waiting() {
        let mut basket = Basket::default();
        let expiry = Feed::test_market(5, time::macros::date!(2026 - 12 - 14)).expiry;
        let strike = Strike::new(Decimal::from(1_400)).expect("strike");
        for (side, kind) in [
            (Side::Sell, OptionKind::Call),
            (Side::Buy, OptionKind::Call),
            (Side::Sell, OptionKind::Put),
        ] {
            let mut leg = chain_view::leg_for(on(), side, kind, strike, expiry);
            leg.lots = 3;
            basket.add(leg).expect("added");
        }
        assert_eq!(waiting(&basket, on()), 3);
        assert_eq!(waiting(&basket, Underlying::new("TCS").expect("share")), 0);
    }

    #[::core::prelude::v1::test]
    fn too_few_shares_or_none_is_a_warning() {
        let short = page(&sight(499));
        assert!(matches!(part(&short, "uncovered"),
            Some(Block::Text { text, .. }) if text.contains("1 more free")));
        let mut other = sight(499);
        other.on = Underlying::new("TCS");
        assert!(matches!(part(&page(&other), "uncovered"),
            Some(Block::Text { text, .. }) if text.contains("holds no TCS")));
    }

    #[::core::prelude::v1::test]
    fn what_is_missing_is_said_and_the_shares_stay() {
        let mut none = sight(500);
        none.offered = None;
        let shown = page(&none);
        assert!(part(&shown, "none").is_some() && part(&shown, "holdings").is_some());
        none.on = None;
        assert!(part(&page(&none), "pick").is_some());
        none.shares = Shares::Held(Vec::new());
        assert!(matches!(part(&page(&none), "nothing"),
            Some(Block::Empty { heading, .. }) if heading == w::NO_SHARES));
        let (_, out) = held(false, None, None);
        assert!(matches!(out, Shares::Not(heading, _) if heading == pw::NEEDS_ENGINE));
        let (_, waiting) = held(true, None, None);
        assert!(matches!(waiting, Shares::Not(words, _) if words == pw::READING));
    }
}
