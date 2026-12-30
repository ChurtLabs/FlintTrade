//! The Arbitrage widget: what each share's future stands above the share, and
//! what is left of it after charges and interest
//! ([`flinttrade_view::arbitrage`]). A press on a share shows how the figure
//! is made. In Practice both can be placed there as one, and a pair that is
//! held closed again; no broker takes two orders as one, so Live only looks.
//!
//! Its screen is NSH's ([`crate::screen_host`]): a page of blocks ([`page`]).

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_desk_core::arbitrage::{Held, Trade, held, orders, sending, sides, trade};
use flinttrade_desk_core::charges::selector;
use flinttrade_desk_core::engine::client::CompanyRead;
use flinttrade_screens::tracking::{
    Action, Screen, Tone,
    board::{Cell, Table},
    page::{Look, Page},
};
use flinttrade_view::arbitrage::{ArbitrageTable, Gap};
use flinttrade_view::charges::PRACTICE;
use flinttrade_view::dates::{Calendar, DatedEvent};
use flinttrade_view::engine::ListedDay;
use flinttrade_view::system::Line;
use flinttrade_view::words::arbitrage as w;
use flinttrade_view::{en_in, theme::LinkColour, words, words::desk};
use gpui_kit::component::{
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    menu::PopupMenu,
};
use gpui_kit::*;
use serde_json::Value;
use time::Date;

use super::WidgetHandles;
use super::payoff::Following;
use crate::{
    engine::{EngineLink, now_ist},
    page::{Builder, button, column, noted, tab},
    screen_host::{self, Mount, OnShow, ScreenPanel},
};

/// The name the layout knows the widget by.
pub const NAME: &str = "Arbitrage";
/// How long the prices stand: the engine reads them as often.
const FRESH: Duration = Duration::from_secs(15);
/// How long until a read that failed is tried again.
const AGAIN: Duration = Duration::from_mins(1);
/// How long the days to come stand.
const DAYS_FRESH: Duration = Duration::from_hours(1);
/// How often the widget looks whether it is time to.
const BEAT: Duration = Duration::from_secs(5);
/// The rows shown before the rest is asked for.
const ROWS: usize = 30;
/// The expiries offered.
const EXPIRIES: usize = 3;

mod press {
    pub const AGAIN: &str = "again";
    pub const BACK: &str = "back";
    pub const ALL: &str = "all";
    pub const OPEN: &str = "open";
    pub const CLOSE: &str = "close";
    pub const ONE: &str = "one-";
    pub const EXPIRY: &str = "expiry-";
}

/// The table, `None` while it is read.
type Known = Option<CompanyRead<ArbitrageTable>>;

/// Where a press on the button goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// The Practice account.
    Practice,
    /// Nowhere: a broker could fill one of the two alone.
    Live,
    /// Nowhere: no mode is chosen.
    None,
}

/// What the page shows besides the table.
#[derive(Clone, Debug)]
pub struct View<'a> {
    /// The code of the share looked at.
    pub on: Option<&'a str>,
    /// Where orders go.
    pub place: Place,
    /// The pairs held in Practice.
    pub held: &'a [Held],
    /// Whether the looked at pair can be opened, and the held one closed.
    pub open: Trade,
    /// As above.
    pub close: Trade,
    /// A pair is on its way to the engine.
    pub sending: bool,
    /// Every company's days to come.
    pub days: Option<&'a Calendar>,
    /// Every row, not only the first [`ROWS`].
    pub all: bool,
}

/// The Arbitrage widget's panel.
pub struct ArbitragePanel {
    h: WidgetHandles,
    engine: Entity<EngineLink>,
    link: LinkColour,
    /// The code of the share looked at.
    on: Option<String>,
    /// The expiry picked; `None` for the nearest.
    expiry: Option<Date>,
    all: bool,
    known: Known,
    days: Option<Calendar>,
    generation: Option<u64>,
    /// When the table was asked for, for whose charges, and whether it came.
    asked: Option<(Instant, String, bool)>,
    asked_days: Option<Instant>,
    reading: Option<Task<()>>,
    reading_days: Option<Task<()>>,
    on_show: OnShow,
    mount: Option<Mount>,
    focus: FocusHandle,
    _beat: Task<()>,
    _subs: Vec<Subscription>,
}

impl ArbitragePanel {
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
                        this.ask(cx);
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
            on: None,
            expiry: None,
            all: false,
            known: None,
            days: None,
            generation: None,
            asked: None,
            asked_days: None,
            reading: None,
            reading_days: None,
            on_show: OnShow::default(),
            mount: None,
            focus: cx.focus_handle(),
            _beat: beat,
            _subs: vec![
                cx.observe(&h.appearance, |_, _, cx| cx.notify()),
                cx.observe(&h.market, |_, _, cx| cx.notify()),
                cx.observe(&h.account, |_, _, cx| cx.notify()),
                cx.observe(&h.practice, |this, _, cx| {
                    this.ask(cx);
                    cx.notify();
                }),
                cx.observe(&engine, |this, _, cx| this.follow_engine(cx)),
            ],
            engine,
        };
        panel.follow_engine(cx);
        panel
    }

    /// A new sign-in reads everything again.
    fn follow_engine(&mut self, cx: &mut Context<'_, Self>) {
        let now = self.engine.read(cx).reader().map(|r| r.generation);
        if now != self.generation {
            self.generation = now;
            self.days = None;
            self.asked_days = None;
            self.reading_days = None;
            self.forget();
        }
        self.ask(cx);
        cx.notify();
    }

    /// Drops the table, to be read afresh.
    fn forget(&mut self) {
        self.known = None;
        self.asked = None;
        self.reading = None;
    }

    /// Whose charges are counted: the Live account's in Live, else Practice's.
    fn payer(&self, cx: &App) -> String {
        let practice = self.h.practice.read(cx);
        let live = practice.live_account().filter(|_| practice.in_live());
        live.map_or_else(|| PRACTICE.to_owned(), |account| selector(&account.id))
    }

    /// Asks for the table when it was not read lately, and for the days to
    /// come once a share is looked at.
    fn ask(&mut self, cx: &mut Context<'_, Self>) {
        if self.on.is_some() {
            self.ask_days(cx);
        }
        let payer = self.payer(cx);
        let stands = self.asked.as_ref().is_some_and(|(at, of, came)| {
            *of == payer && at.elapsed() < if *came { FRESH } else { AGAIN }
        });
        if stands || self.reading.is_some() {
            return;
        }
        let Some(reader) = self.engine.read(cx).reader() else {
            return;
        };
        let generation = reader.generation;
        let expiry = self.expiry;
        let job = cx.background_executor().spawn({
            let payer = payer.clone();
            async move {
                reader
                    .client
                    .price_arbitrage(&reader.session, &payer, expiry)
            }
        });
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
                // Futures of the picked expiry have ended: the nearest then.
                if read == CompanyRead::None && this.expiry.take().is_some() {
                    this.forget();
                    this.ask(cx);
                    return;
                }
                let came = matches!(read, CompanyRead::Read(_));
                // One that fails keeps the table read before, which says
                // when it is from.
                let kept = matches!(this.known, Some(CompanyRead::Read(_)))
                    && matches!(read, CompanyRead::Later);
                if !kept {
                    this.known = Some(read);
                }
                this.asked = Some((Instant::now(), payer, came));
                cx.notify();
            });
        }));
    }

    fn ask_days(&mut self, cx: &mut Context<'_, Self>) {
        if self.asked_days.is_some_and(|at| at.elapsed() < DAYS_FRESH)
            || self.reading_days.is_some()
        {
            return;
        }
        let Some(reader) = self.engine.read(cx).reader() else {
            return;
        };
        let generation = reader.generation;
        let from = now_ist().date();
        // The last of three months' futures.
        let to = from.saturating_add(time::Duration::days(91));
        let job = cx
            .background_executor()
            .spawn(async move { reader.client.price_calendar(&reader.session, from, to) });
        self.reading_days = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != Some(generation) {
                    return;
                }
                this.reading_days = None;
                this.asked_days = Some(Instant::now());
                if let Ok(CompanyRead::Read(days)) = result {
                    this.days = Some(days);
                }
                cx.notify();
            });
        }));
    }

    fn table(&self) -> Option<&ArbitrageTable> {
        match &self.known {
            Some(CompanyRead::Read(table)) => Some(table),
            _ => None,
        }
    }

    fn row(&self) -> Option<&Gap> {
        let on = self.on.as_deref()?;
        self.table()?.rows.iter().find(|row| row.symbol == on)
    }

    fn held(&self, cx: &App) -> Vec<Held> {
        held(self.h.practice.read(cx).positions())
    }

    /// Whether the looked at pair can be opened, and the held one closed.
    fn trades(&self, held: &[Held], cx: &App) -> [Trade; 2] {
        let Some(on) = self.on.as_deref() else {
            return [Trade::Preparing; 2];
        };
        let live = &self.h.market.read(cx).live;
        let book = live.book();
        let row = self.row();
        let mine = held.iter().find(|held| held.symbol == on);
        [
            trade(book, on, |id, _| row.is_some_and(|row| row.future == id)),
            trade(book, on, |_, symbol| {
                mine.is_some_and(|held| held.future == symbol)
            }),
        ]
        .map(|trade| {
            let now = now_ist();
            let priced = sides(on)
                .is_some_and(|both| both.iter().all(|one| live.order_price(*one, now).is_ok()));
            if trade == Trade::Ready && !priced {
                Trade::Preparing
            } else {
                trade
            }
        })
    }

    /// Has the share looked at and its future streamed, so they can be
    /// ordered.
    fn stream(&self, cx: &mut Context<'_, Self>) {
        let wanted = self.on.as_deref().and_then(sides).map(BTreeSet::from);
        let id = cx.entity_id().as_u64();
        self.h
            .links
            .update(cx, |l, cx| l.chain_shows(id, wanted, cx));
    }

    /// Looks at the share coded `code`, on the link colour too.
    fn look_at(&mut self, code: &str, cx: &mut Context<'_, Self>) {
        self.on = Some(code.to_owned());
        if self.link != LinkColour::Unlinked
            && let Some([share, _]) = sides(code)
        {
            let link = self.link;
            self.h.links.update(cx, |l, cx| l.set(link, share, cx));
        }
        self.stream(cx);
        self.ask(cx);
        cx.notify();
    }

    /// Places one lot of the pair looked at, or closes the one held.
    fn place(&self, close: bool, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(on) = self.on.as_deref() else {
            return;
        };
        if sending(self.h.account.read(cx)) {
            return;
        }
        let held = self.held(cx);
        if self.trades(&held, cx)[usize::from(close)] != Trade::Ready {
            return;
        }
        let units = held.iter().find(|held| held.symbol == on).map(|h| h.units);
        let lot = sides(on).and_then(|[_, future]| {
            let live = &self.h.market.read(cx).live;
            Some(live.book()?.contract(future)?.lot_size)
        });
        let pair = lot.and_then(|lot| {
            let lots = if close {
                u32::try_from(units?.checked_div(u64::from(lot))?).ok()?
            } else {
                1
            };
            orders(on, lots, lot, close)
        });
        if let Some(pair) = pair {
            crate::order_gate::submit_pair(&pair, window, cx);
            cx.notify();
        }
    }

    fn set_link(&mut self, link: LinkColour, cx: &mut Context<'_, Self>) {
        if link != self.link {
            self.link = link;
            self.h.save.update(cx, |_, cx| cx.notify());
            cx.notify();
        }
    }
}

/// The widget's page at `now`. `known` is `None` when the desk is not signed
/// in to the engine.
#[must_use]
pub fn page(known: Option<&Known>, view: &View<'_>, now: IstDateTime) -> Page {
    let mut b = Builder::widget();
    let Some(known) = known else {
        b.empty("nothing", w::NEEDS_ENGINE, w::NEEDS_ENGINE_DETAIL);
        return b.finish();
    };
    b.place(format!("{:?}", view.on));
    let why = match known {
        Some(CompanyRead::Read(table)) => {
            shown(&mut b, table, view, now);
            return b.finish();
        }
        None => {
            b.empty("why", w::READING, "");
            return b.finish();
        }
        Some(CompanyRead::SignIn) => (w::SIGN_IN, w::SIGN_IN_DETAIL),
        Some(CompanyRead::Later) => (w::LATER, w::LATER_DETAIL),
        Some(CompanyRead::None) => (w::NONE, w::NONE_DETAIL),
        Some(CompanyRead::Never) => {
            b.empty("why", w::NEVER, w::NEVER_DETAIL);
            return b.finish();
        }
    };
    b.empty("why", why.0, why.1);
    b.controls(
        "retry",
        vec![button(press::AGAIN, w::AGAIN, Look::Outline, false)],
    );
    b.finish()
}

fn shown(b: &mut Builder, table: &ArbitrageTable, view: &View<'_>, now: IstDateTime) {
    if let Some(on) = view.on {
        let row = table.rows.iter().find(|row| row.symbol == on);
        let held = view.held.iter().find(|held| held.symbol == on);
        if row.is_some() || held.is_some() {
            b.controls(
                "back",
                vec![button(press::BACK, w::BACK, Look::Outline, false)],
            );
            one(b, table, (row, held), view, now);
            return;
        }
    }
    let days = table.expiries.iter().take(EXPIRIES).map(|day| {
        let id = format!("{}{}", press::EXPIRY, day.0);
        tab(&id, &en_in::day_month(day.0), *day == table.expiry)
    });
    b.controls("expiries", days.collect());
    b.quiet("read", read_at(table, now));
    if table
        .charges_left_out
        .iter()
        .any(|code| code == "brokerage")
    {
        b.warning("uncounted", w::NO_BROKERAGE);
    }
    if !view.held.is_empty() {
        b.heading("held", w::HELD, None);
        let rows = view.held.iter().map(|held| {
            let mut name = Cell::plain(held.symbol.as_str());
            name.press = Some(format!("{}{}", press::ONE, held.symbol));
            vec![name, Cell::plain(count(held.units))]
        });
        let rows = Table {
            columns: vec![
                column(w::SHARE, 170.0, true),
                column(w::UNITS, 130.0, false),
            ],
            rows: rows.collect(),
        };
        b.table("held-list", rows);
    }
    if table.rows.is_empty() {
        b.empty("none", w::NONE, w::NONE_DETAIL);
        return;
    }
    let most = if view.all { usize::MAX } else { ROWS };
    let rows = table.rows.iter().take(most).map(|row| {
        let mut name = noted(
            row.symbol.as_str(),
            Some(price(row.share_price)),
            Tone::Plain,
        );
        name.press = Some(format!("{}{}", press::ONE, row.symbol));
        vec![
            name,
            noted(money(row.gap), Some(price(row.future_price)), Tone::Plain),
            noted(
                money(row.left),
                Some(w::a_year(&percent(row.yearly_percent))),
                sign(row.left),
            ),
        ]
    });
    let rows = Table {
        columns: vec![
            column(w::SHARE, 120.0, true),
            column(w::GAP, 96.0, false),
            column(w::LEFT, 116.0, false),
        ],
        rows: rows.collect(),
    };
    b.table("list", rows);
    if !view.all && table.rows.len() > ROWS {
        b.controls("more", vec![button(press::ALL, w::ALL, Look::Ghost, false)]);
    }
    if table.left_out.untraded > 0 {
        b.quiet("left-out", w::left_out(table.left_out.untraded));
    }
    b.quiet("note", w::LIST_NOTE);
}

fn count(units: u64) -> String {
    en_in::quantity(i64::try_from(units).unwrap_or(i64::MAX))
}

fn price(value: Decimal) -> String {
    en_in::rupees(value, 2)
}

fn money(value: Decimal) -> String {
    en_in::rupees(value, 0)
}

fn percent(value: Decimal) -> String {
    en_in::number(value, 1)
}

fn sign(value: Decimal) -> Tone {
    if value > Decimal::ZERO {
        Tone::Up
    } else {
        Tone::Down
    }
}

fn read_at(table: &ArbitrageTable, now: IstDateTime) -> String {
    let rate = en_in::number(table.money_rate.percent, 2);
    let from = en_in::day_month(table.money_rate.from.0);
    if table.day.0 == now.date() {
        w::read_at(&en_in::time_hm(table.as_of.time()), &rate, &from)
    } else {
        w::read_on(&en_in::day_month(table.day.0), &rate, &from)
    }
}

/// One share: what it leaves, how that is made, and the button.
fn one(
    b: &mut Builder,
    table: &ArbitrageTable,
    (row, held): (Option<&Gap>, Option<&Held>),
    view: &View<'_>,
    now: IstDateTime,
) {
    let name = row.map_or_else(
        || held.map_or("", |held| held.symbol.as_str()),
        |row| row.symbol.as_str(),
    );
    b.heading("who", name, row.map(|row| row.company.clone()));
    if let Some(row) = row {
        b.figure(
            "left",
            &money(row.left),
            &w::left_words(&percent(row.yearly_percent)),
            sign(row.left),
        );
    }
    if let Some(held) = held {
        b.heading("mine", w::HELD, Some(w::shares(&count(held.units))));
        let close = (press::CLOSE, w::CLOSE, Look::Primary);
        act(b, "close-both", close, view.close, view);
        if view.place == Place::Practice && view.close == Trade::OtherMonth {
            b.quiet("close-note", w::CLOSE_ELSEWHERE);
        }
    }
    let Some(row) = row else {
        return;
    };
    match view.place {
        Place::Practice => {
            // One button stands out: the one that ends what is held.
            let look = if held.is_some() {
                Look::Outline
            } else {
                Look::Primary
            };
            act(
                b,
                "open-both",
                (press::OPEN, w::OPEN, look),
                view.open,
                view,
            );
            b.quiet(
                "place",
                match view.open {
                    Trade::Ready => w::PRACTICE_NOTE,
                    Trade::Preparing => w::PREPARING,
                    Trade::OtherMonth => w::OTHER_MONTH,
                },
            );
        }
        Place::Live => {
            b.quiet("place", w::LIVE_NOTE);
        }
        Place::None => {
            b.quiet("place", w::NO_MODE_NOTE);
        }
    }
    b.heading("figures", w::FIGURES, None);
    let line = |label: &'static str, value: String| Line {
        label,
        value,
        detail: None,
        tone: Default::default(),
    };
    let until = w::until(&en_in::day_month(table.expiry.0), table.days);
    b.line_list(
        "lines",
        &[
            line(w::LOT, w::shares(&count(row.lot_size.into()))),
            line(w::BUY_AT, price(row.share_price)),
            line(w::SELL_AT, price(row.future_price)),
            line(w::MONEY, money(row.money)),
            line(w::GAP_LINE, money(row.gap)),
            line(w::CHARGES, money(-row.charges)),
            line(w::INTEREST, money(-row.interest)),
            line(w::LEFT, money(row.left)),
            line(w::UNTIL, until),
        ],
    );
    if !row.at_offers {
        b.warning("last", w::LAST_PRICES);
    }
    ex_days(b, table.expiry, &row.symbol, view.days, now);
    b.quiet("read", read_at(table, now));
    b.quiet("risk", w::RISK_NOTE);
}

/// The button, in Practice alone. It keeps its place while it can't be
/// pressed.
fn act(
    b: &mut Builder,
    id: &str,
    (action, label, look): (&str, &str, Look),
    trade: Trade,
    view: &View<'_>,
) {
    if view.place != Place::Practice || trade == Trade::OtherMonth {
        return;
    }
    let label = if view.sending { w::SENDING } else { label };
    let off = view.sending || trade != Trade::Ready;
    b.controls(id, vec![button(action, label, look, off)]);
}

/// The days before `end` that change the share itself or pay for holding it.
fn ex_days(
    b: &mut Builder,
    end: ListedDay,
    symbol: &str,
    days: Option<&Calendar>,
    now: IstDateTime,
) {
    let days = days.map_or(&[][..], |days| days.events.as_slice());
    let coming: Vec<&DatedEvent> = days
        .iter()
        .filter(|row| row.symbol == symbol && row.event.kind == "action")
        .filter(|row| {
            row.event
                .on()
                .is_some_and(|on| on > now.date() && on <= end.0)
        })
        .collect();
    if coming.is_empty() {
        return;
    }
    b.heading("before", w::EX_DAYS, None);
    for (at, row) in coming.into_iter().enumerate() {
        let day = row.event.on().map(en_in::day_month).unwrap_or_default();
        let what = super::dates::what(row);
        b.text(
            &format!("ex-{at}"),
            format!("{day}{}{what}", words::company::JOIN),
            Tone::Plain,
        );
    }
    b.quiet("ex-note", w::EX_NOTE);
}

impl ScreenPanel for ArbitragePanel {
    fn on_show(&mut self) -> Option<&mut OnShow> {
        Some(&mut self.on_show)
    }

    fn screen(&self, cx: &App) -> Screen {
        let signed_in = self.engine.read(cx).reader().is_some();
        let practice = self.h.practice.read(cx);
        let held = self.held(cx);
        let [open, close] = self.trades(&held, cx);
        let view = View {
            on: self.on.as_deref(),
            place: if practice.in_practice() {
                Place::Practice
            } else if practice.in_live() {
                Place::Live
            } else {
                Place::None
            },
            held: &held,
            open,
            close,
            sending: sending(self.h.account.read(cx)),
            days: self.days.as_ref(),
            all: self.all,
        };
        Screen::Page(Box::new(page(
            signed_in.then_some(&self.known),
            &view,
            now_ist(),
        )))
    }

    fn act(&mut self, action: Action, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Action::Press { id } = action else {
            return;
        };
        match id.as_str() {
            press::AGAIN => {
                self.forget();
                self.ask(cx);
            }
            press::BACK => {
                self.on = None;
                self.stream(cx);
            }
            press::ALL => self.all = true,
            press::OPEN => self.place(false, window, cx),
            press::CLOSE => self.place(true, window, cx),
            id => {
                if let Some(code) = id.strip_prefix(press::ONE) {
                    self.look_at(code, cx);
                } else if let Some(day) = id.strip_prefix(press::EXPIRY) {
                    let days = self.table().map_or(&[][..], |table| &table.expiries);
                    let day = days.iter().find(|one| one.0.to_string() == day);
                    if let Some(day) = day.map(|day| day.0) {
                        self.expiry = Some(day);
                        self.forget();
                        self.ask(cx);
                    }
                }
            }
        }
        cx.notify();
    }
}

impl EventEmitter<PanelEvent> for ArbitragePanel {}
impl Focusable for ArbitragePanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}
impl BasePanel for ArbitragePanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(NAME);
        let saved = serde_json::json!({});
        state.info = PanelInfo::panel(super::with_link(saved, self.link));
        state
    }
}
impl Panel for ArbitragePanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(desk::WIDGET_ARBITRAGE, self.link, &self.h.appearance, cx)
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::WIDGET_ARBITRAGE.into())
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

impl Render for ArbitragePanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        self.on_show.drawn();
        let mut mount = self.mount.take();
        let shown = screen_host::mounted(
            self,
            &mut mount,
            &self.h.appearance.clone(),
            desk::WIDGET_ARBITRAGE,
            window,
            cx,
        );
        self.mount = mount;
        shown
    }
}

#[cfg(test)]
mod tests {
    use flinttrade_screens::tracking::page::Part as Block;
    use time::macros::{date, time};

    use super::*;

    fn now() -> IstDateTime {
        IstDateTime::new(date!(2026 - 12 - 30), time!(10:30))
    }

    fn table() -> ArbitrageTable {
        let row = |symbol: &str, left: &str, at_offers: bool| {
            serde_json::json!({
                "symbol": symbol, "company": "Company", "share": "NSE:1", "future": "NFO:1",
                "lot_size": 500, "share_price": "1000", "future_price": "1020",
                "at_offers": at_offers, "money": "500000", "gap": "10000",
                "charges": "1200", "interest": "2357", "left": left, "yearly_percent": "22.94",
            })
        };
        serde_json::from_value(serde_json::json!({
            "day": "2026-12-30", "as_of": "2026-12-30T10:30:00+05:30", "account": "practice",
            "expiry": "2027-01-27", "days": 28, "expiries": ["2027-01-27", "2027-02-24"],
            "money_rate": {"percent": "6.1449", "from": "2026-12-09"},
            "charges_left_out": [],
            "rows": [row("RELIANCE", "6443", true), row("TCS", "-120", false)],
            "left_out": {"untraded": 2, "uncosted": 0},
        }))
        .expect("table")
    }

    fn known() -> Known {
        Some(CompanyRead::Read(table()))
    }

    const VIEW: View<'static> = View {
        on: None,
        place: Place::Practice,
        held: &[],
        open: Trade::Ready,
        close: Trade::Ready,
        sending: false,
        days: None,
        all: false,
    };

    fn text(known: &Known, view: &View<'_>) -> String {
        format!("{:?}", page(Some(known), view, now()))
    }

    fn has(page: &Page, id: &str) -> bool {
        page.blocks.iter().any(|block| block.id == id)
    }

    #[::core::prelude::v1::test]
    fn the_list_says_what_each_share_leaves() {
        let shown = page(Some(&known()), &VIEW, now());
        let list = shown.blocks.iter().find(|block| block.id == "list");
        let Some(Block::Table { table }) = list.map(|block| &block.part) else {
            panic!("no table");
        };
        assert_eq!(table.rows.len(), 2);
        assert_eq!(table.rows[0][0].press.as_deref(), Some("one-RELIANCE"));
        assert_eq!(table.rows[0][2].text, "₹6,443");
        assert_eq!(table.rows[0][2].note.as_deref(), Some("22.9% a year"));
        assert_eq!(
            (table.rows[0][2].tone, table.rows[1][2].tone),
            (Tone::Up, Tone::Down)
        );
        assert!(!has(&shown, "held") && !has(&shown, "more"));
        let text = format!("{shown:?}");
        assert!(text.contains("Prices at 10:30. Interest at 6.14% a year"));
        assert!(text.contains("2 shares are not shown"));
    }

    #[::core::prelude::v1::test]
    fn one_share_shows_how_the_figure_is_made_and_when_it_is_paid() {
        let calendar: Calendar = serde_json::from_value(serde_json::json!({"events": [
            {"symbol": "RELIANCE", "kind": "action", "day": "2027-01-08",
             "purpose": "Dividend", "does": ["dividend"], "pays": "8.5"},
            {"symbol": "RELIANCE", "kind": "action", "day": "2027-02-08",
             "purpose": "Dividend", "does": ["dividend"], "pays": "9.5"},
            {"symbol": "TCS", "kind": "action", "day": "2027-01-08",
             "purpose": "Dividend", "does": ["dividend"], "pays": "7.5"},
        ]}))
        .expect("calendar");
        let view = View {
            on: Some("RELIANCE"),
            days: Some(&calendar),
            ..VIEW
        };
        let shown = page(Some(&known()), &view, now());
        assert!(has(&shown, "open-both") && has(&shown, "ex-0"));
        assert!(!has(&shown, "ex-1") && !has(&shown, "last") && !has(&shown, "mine"));
        let words = format!("{shown:?}");
        assert!(words.contains("8 Jan") && words.contains("8.50"), "{words}");
        assert!(words.contains("27 Jan, 28 days"));
        // Its prices are not offers.
        let view = View {
            on: Some("TCS"),
            ..VIEW
        };
        assert!(has(&page(Some(&known()), &view, now()), "last"));
    }

    #[::core::prelude::v1::test]
    fn only_practice_has_a_button_and_only_for_the_nearest_future() {
        let on = View {
            on: Some("RELIANCE"),
            ..VIEW
        };
        for (place, words) in [(Place::Live, w::LIVE_NOTE), (Place::None, w::NO_MODE_NOTE)] {
            let view = View {
                place,
                ..on.clone()
            };
            assert!(!has(&page(Some(&known()), &view, now()), "open-both"));
            assert!(text(&known(), &view).contains(words));
        }
        let other = View {
            open: Trade::OtherMonth,
            ..on.clone()
        };
        assert!(!has(&page(Some(&known()), &other, now()), "open-both"));
        assert!(text(&known(), &other).contains(w::OTHER_MONTH));
        let sent = View {
            sending: true,
            ..on
        };
        assert!(text(&known(), &sent).contains(w::SENDING));
    }

    #[::core::prelude::v1::test]
    fn a_held_pair_closes_even_when_it_is_not_in_the_table() {
        let held = [Held {
            symbol: "SBIN".to_owned(),
            future: "SBIN27JAN27FUT".to_owned(),
            units: 750,
        }];
        let view = View {
            held: &held,
            ..VIEW
        };
        assert!(has(&page(Some(&known()), &view, now()), "held-list"));
        let view = View {
            on: Some("SBIN"),
            ..view
        };
        let shown = page(Some(&known()), &view, now());
        assert!(has(&shown, "close-both") && !has(&shown, "open-both"));
        let elsewhere = View {
            close: Trade::OtherMonth,
            ..view
        };
        let shown = page(Some(&known()), &elsewhere, now());
        assert!(!has(&shown, "close-both") && has(&shown, "close-note"));
    }

    #[::core::prelude::v1::test]
    fn a_table_that_is_not_there_says_why() {
        assert!(has(&page(None, &VIEW, now()), "nothing"));
        assert!(text(&None, &VIEW).contains(w::READING));
        for (read, words) in [
            (CompanyRead::SignIn, w::SIGN_IN),
            (CompanyRead::Later, w::LATER),
            (CompanyRead::None, w::NONE),
            (CompanyRead::Never, w::NEVER),
        ] {
            assert!(text(&Some(read), &VIEW).contains(words));
        }
    }
}
