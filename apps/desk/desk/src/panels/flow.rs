//! The Order flow widget: what was bought and sold at each price of the
//! instrument on its link colour, trade by trade, and the orders waiting at
//! the five best prices over time ([`flinttrade_view::flow`]).
//!
//! The engine counts it from the live prices for as long as the five levels
//! stream, which this widget asks for as Depth does. Nothing here places an
//! order.
//!
//! Its screen is NSH's ([`crate::screen_host`]): a page of blocks ([`page`]).

use std::time::{Duration, Instant};

use flinttrade_core::Decimal;
use flinttrade_desk_core::engine::client::CompanyRead;
use flinttrade_screens::tracking::{
    Action, Screen, Tone,
    board::{Cell, Table},
    page::{Page, Part, Shade, ShadeCell, ShadeHead, ShadeRow},
};
use flinttrade_view::flow::{self as read, FlowRead, Hurried, Traded};
use flinttrade_view::words::{desk, flow as w};
use flinttrade_view::{en_in, theme::LinkColour};
use gpui_kit::component::{
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    menu::PopupMenu,
};
use gpui_kit::*;
use serde_json::Value;

use super::{WidgetHandles, depth};
use crate::{
    engine::EngineLink,
    instrument::Instrument,
    page::{Builder, column, tab},
    screen_host::{self, Mount, OnShow, ScreenPanel},
};

/// The name the layout knows the widget by.
pub const NAME: &str = "OrderFlow";
/// How often the engine is asked while the widget shows.
const BEAT: Duration = Duration::from_secs(2);
/// The minutes one column may stand for.
const EVERY: [u8; 3] = [1, 5, 15];
/// The trades shown.
const TRADES: usize = 40;

mod press {
    pub const PICK: &str = "pick-";
    pub const PART: &str = "part-";
    pub const EVERY: &str = "every-";
}

const PARTS: [(read::Part, &str); 3] = [
    (read::Part::Prices, w::BY_PRICE),
    (read::Part::Trades, w::TRADES),
    (read::Part::Levels, w::WAITING_ORDERS),
];

/// The flow, `None` while it is read.
type Known = Option<CompanyRead<FlowRead>>;

/// What the page shows.
#[derive(Clone, Debug)]
pub struct Sight<'a> {
    /// The instrument, and its last price.
    pub shown: Instrument,
    /// Its last price.
    pub price: Option<Decimal>,
    /// Units in one lot; one for a share.
    pub lot: u32,
    /// The instruments on offer.
    pub offered: &'a [(Instrument, String)],
    /// The part looked at.
    pub part: read::Part,
    /// The minutes of one column.
    pub every: u8,
    /// The desk is signed in to the engine.
    pub signed_in: bool,
    /// The live prices know the instrument.
    pub named: bool,
    /// The flow.
    pub known: Option<&'a CompanyRead<FlowRead>>,
}

/// The Order flow widget's panel.
pub struct FlowPanel {
    h: WidgetHandles,
    engine: Entity<EngineLink>,
    link: LinkColour,
    /// The widget's own pick, kept for when it is not linked.
    own: Instrument,
    /// What it last showed.
    followed: Instrument,
    part: read::Part,
    every: u8,
    known: Known,
    generation: Option<u64>,
    asked: Option<Instant>,
    reading: Option<Task<()>>,
    on_show: OnShow,
    mount: Option<Mount>,
    focus: FocusHandle,
    _beat: Task<()>,
    _subs: Vec<Subscription>,
}

impl FlowPanel {
    /// A widget restored from `saved`, or a new one on `default_link`.
    pub fn new(
        h: &WidgetHandles,
        saved: Option<&Value>,
        default_link: LinkColour,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        // The live prices stop streaming its five levels once it closes.
        let id = cx.entity_id().as_u64();
        let bus = h.links.downgrade();
        cx.on_release(move |_, cx| {
            let _ = bus.update(cx, |l, cx| l.depth_shows(id, None, cx));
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
        let engine = h.practice.read(cx).engine().clone();
        let own = super::chart::saved_instrument(saved);
        let number = |name: &str| saved?.get(name)?.as_u64();
        let part = number("part").and_then(|at| PARTS.get(usize::try_from(at).ok()?));
        let every = number("every").and_then(|every| u8::try_from(every).ok());
        let mut panel = Self {
            h: h.clone(),
            link: super::saved_link(saved, default_link),
            own,
            followed: own,
            part: part.map_or(read::Part::Prices, |(part, _)| *part),
            every: every.filter(|every| EVERY.contains(every)).unwrap_or(5),
            known: None,
            generation: None,
            asked: None,
            reading: None,
            on_show: OnShow::default(),
            mount: None,
            focus: cx.focus_handle(),
            _beat: beat,
            _subs: vec![
                cx.observe(&h.appearance, |_, _, cx| cx.notify()),
                cx.observe(&h.market, |_, _, cx| cx.notify()),
                cx.observe(&h.links, |this, _, cx| this.follow(cx)),
                cx.observe(&engine, |this, _, cx| this.follow_engine(cx)),
            ],
            engine,
        };
        panel.follow_engine(cx);
        panel.follow(cx);
        panel
    }

    /// The instrument on its link colour.
    fn shown(&self, cx: &App) -> Instrument {
        self.h.links.read(cx).links.follow(self.link, self.own)
    }

    /// Has the five levels of what it shows streamed.
    fn follow(&mut self, cx: &mut Context<'_, Self>) {
        let shown = self.shown(cx);
        if shown != self.followed {
            self.followed = shown;
            self.forget();
        }
        let id = cx.entity_id().as_u64();
        self.h
            .links
            .update(cx, |l, cx| l.depth_shows(id, Some(shown), cx));
        self.ask(cx);
        cx.notify();
    }

    /// A new sign-in reads again.
    fn follow_engine(&mut self, cx: &mut Context<'_, Self>) {
        let now = self.engine.read(cx).reader().map(|r| r.generation);
        if now != self.generation {
            self.generation = now;
            self.forget();
        }
        self.ask(cx);
        cx.notify();
    }

    fn forget(&mut self) {
        self.known = None;
        self.asked = None;
        self.reading = None;
    }

    fn ask(&mut self, cx: &mut Context<'_, Self>) {
        if self.reading.is_some() || self.asked.is_some_and(|at| at.elapsed() < BEAT) {
            return;
        }
        let live = &self.h.market.read(cx).live;
        let id = live.book().and_then(|book| book.id(self.followed));
        let (Some(id), Some(reader)) = (id, self.engine.read(cx).reader()) else {
            return;
        };
        let (id, part, every) = (id.to_string(), self.part, self.every);
        let generation = reader.generation;
        self.asked = Some(Instant::now());
        let job = cx
            .background_executor()
            .spawn(async move { reader.client.price_flow(&reader.session, &id, part, every) });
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
                this.known = Some(read);
                cx.notify();
            });
        }));
    }

    fn pressed(&mut self, id: &str, cx: &mut Context<'_, Self>) {
        let place = |prefix: &str| id.strip_prefix(prefix)?.parse::<usize>().ok();
        if let Some(at) = place(press::PICK) {
            let offered = depth::choices(self.h.market.read(cx), self.shown(cx));
            let Some((one, _)) = offered.get(at) else {
                return;
            };
            self.own = *one;
            let link = self.link;
            self.h.links.update(cx, |l, cx| l.set(link, *one, cx));
            self.follow(cx);
        } else if let Some((part, _)) = place(press::PART).and_then(|at| PARTS.get(at)) {
            self.part = *part;
            self.forget();
        } else if let Some(every) = place(press::EVERY).and_then(|at| EVERY.get(at)) {
            self.every = *every;
            self.forget();
        } else {
            return;
        }
        self.ask(cx);
        self.h.save.update(cx, |_, cx| cx.notify());
        cx.notify();
    }

    fn set_link(&mut self, link: LinkColour, cx: &mut Context<'_, Self>) {
        if link != self.link {
            // Leaving a colour keeps what it showed as the widget's own.
            self.own = self.shown(cx);
            self.link = link;
            self.follow(cx);
            self.h.save.update(cx, |_, cx| cx.notify());
        }
    }
}

/// The widget's page.
#[must_use]
pub fn page(sight: &Sight<'_>) -> Page {
    let mut b = Builder::widget();
    let offered = sight.offered.iter().enumerate();
    b.controls(
        "pick",
        offered
            .map(|(at, (one, label))| {
                let id = format!("{}{at}", press::PICK);
                tab(&id, label, *one == sight.shown)
            })
            .collect(),
    );
    b.heading(
        "what",
        &sight.shown.symbol(),
        sight.price.map(|price| en_in::rupees(price, 2)),
    );
    let parts = PARTS.iter().enumerate();
    b.controls(
        "part",
        parts
            .map(|(at, (part, label))| {
                let id = format!("{}{at}", press::PART);
                tab(&id, label, *part == sight.part)
            })
            .collect(),
    );
    if sight.part == read::Part::Prices {
        let every = EVERY.iter().enumerate();
        b.controls(
            "every",
            every
                .map(|(at, every)| {
                    let id = format!("{}{at}", press::EVERY);
                    tab(&id, &w::minutes(*every), *every == sight.every)
                })
                .collect(),
        );
    }
    let nothing = if !sight.signed_in {
        Some((w::NEEDS_ENGINE, w::NEEDS_ENGINE_DETAIL))
    } else if sight.named {
        match sight.known {
            // A part of a second: nothing is said of it.
            None => return b.finish(),
            Some(CompanyRead::None) => Some((w::WAITING, w::WAITING_DETAIL)),
            Some(CompanyRead::Later | CompanyRead::SignIn) => Some((w::LATER, w::LATER_DETAIL)),
            Some(CompanyRead::Never) => Some((w::NEVER, w::NEVER_DETAIL)),
            Some(CompanyRead::Read(_)) => None,
        }
    } else {
        Some((w::NO_PRICES, w::NO_PRICES_DETAIL))
    };
    if let Some((heading, detail)) = nothing {
        b.empty("nothing", heading, detail);
        return b.finish();
    }
    let Some(CompanyRead::Read(flow)) = sight.known else {
        return b.finish();
    };
    let size = |units: u64| units / u64::from(sight.lot.max(1));
    match sight.part {
        read::Part::Prices => by_price(&mut b, flow, sight, size),
        read::Part::Trades => trades(&mut b, flow, sight, size),
        read::Part::Levels => levels(&mut b, flow, sight),
    }
    if sight.part != read::Part::Levels && counted(flow) {
        b.quiet("estimate", w::ESTIMATE);
    }
    b.quiet("since", w::since(&en_in::clock(flow.since)));
    if flow.missed > 0 {
        b.quiet("missed", w::missed(&sized(sight, size(flow.missed))));
    }
    b.finish()
}

fn counted(flow: &FlowRead) -> bool {
    !flow.stretches.is_empty() || !flow.trades.is_empty()
}

/// `size` with its unit: lots of a contract, shares of a share.
fn sized(sight: &Sight<'_>, size: u64) -> String {
    let count = en_in::quantity(i64::try_from(size).unwrap_or(i64::MAX));
    format!("{count} {}", unit(sight).to_lowercase())
}

const fn unit(sight: &Sight<'_>) -> &'static str {
    if sight.shown.as_share().is_some() {
        w::SHARES
    } else {
        w::LOTS
    }
}

/// How strong a shade `part` of `most` takes: 0 (none) to 3.
fn strength(part: u64, most: u64) -> u8 {
    if part == 0 || most == 0 {
        return 0;
    }
    match part.saturating_mul(3).div_ceil(most) {
        0 | 1 => 1,
        2 => 2,
        _ => 3,
    }
}

/// Whether `price` stands on the row that starts at `row`.
fn on_row(price: Option<Decimal>, row: Decimal, step: Decimal) -> bool {
    price.is_some_and(|price| row <= price && price < row + step)
}

fn signed(value: i64, size: impl Fn(u64) -> u64) -> Shade {
    let text = en_in::brief(size(value.unsigned_abs()));
    let (sign, tone) = match value {
        1.. => ("+", Tone::Up),
        0 => ("", Tone::Muted),
        _ => ("-", Tone::Down),
    };
    Shade {
        text: format!("{sign}{text}"),
        tone,
        strength: 0,
    }
}

fn by_price(b: &mut Builder, flow: &FlowRead, sight: &Sight<'_>, size: impl Fn(u64) -> u64 + Copy) {
    let shown: Vec<_> = flow
        .stretches
        .iter()
        .filter(|one| !one.at_prices.is_empty())
        .collect();
    if shown.is_empty() {
        b.empty("nothing", w::WAITING, w::WAITING_DETAIL);
        return;
    }
    let all = flow
        .stretches
        .iter()
        .fold(Traded::default(), |all, one| all.with(one.traded));
    let more = all.difference();
    let tone = if more < 0 { Tone::Down } else { Tone::Up };
    let brief = |units: u64| en_in::brief(size(units));
    b.figure(
        "more",
        &signed(more, size).text,
        &format!(
            "{} {}. {}",
            unit(sight),
            w::more(more >= 0, "").trim(),
            w::split(&brief(all.bought), &brief(all.sold))
        ),
        if more == 0 { Tone::Muted } else { tone },
    );
    let most = shown
        .iter()
        .flat_map(|one| &one.at_prices)
        .map(|one| one.bought.max(one.sold))
        .max()
        .unwrap_or(0);
    let ringed: Vec<Option<usize>> = shown
        .iter()
        .map(|one| {
            let cells = one.at_prices.iter().enumerate();
            cells
                .filter(|(_, cell)| cell.total() > 0)
                .max_by_key(|(_, cell)| cell.total())
                .map(|(row, _)| row)
        })
        .collect();
    let half = |units: u64, tone: Tone| Shade {
        text: if units == 0 {
            String::new()
        } else {
            brief(units)
        },
        tone,
        strength: strength(units, most),
    };
    let mut rows: Vec<ShadeRow> = flow
        .prices
        .iter()
        .enumerate()
        .map(|(row, price)| ShadeRow {
            label: en_in::price(*price),
            marked: on_row(sight.price, *price, flow.step),
            apart: false,
            cells: shown
                .iter()
                .zip(&ringed)
                .map(|(one, ring)| {
                    let cell = one.at_prices.get(row).copied().unwrap_or_default();
                    ShadeCell {
                        parts: vec![half(cell.sold, Tone::Down), half(cell.bought, Tone::Up)],
                        ringed: *ring == Some(row),
                    }
                })
                .collect(),
        })
        .collect();
    let total = |label: &str, apart: bool, of: fn(&read::Stretch) -> i64| ShadeRow {
        label: label.to_owned(),
        marked: false,
        apart,
        cells: shown
            .iter()
            .map(|one| ShadeCell {
                parts: vec![signed(of(one), size)],
                ringed: false,
            })
            .collect(),
    };
    rows.push(total(w::DIFFERENCE, true, |one| one.traded.difference()));
    rows.push(total(w::SO_FAR, false, |one| one.running));
    let heads = shown
        .iter()
        .map(|one| ShadeHead {
            text: one.from.get(..5).unwrap_or_default().to_owned(),
            over: 1,
        })
        .collect();
    b.add("grid", Part::Shades { heads, rows });
    b.quiet("how", w::HOW_BY_PRICE);
}

fn trades(b: &mut Builder, flow: &FlowRead, sight: &Sight<'_>, size: impl Fn(u64) -> u64) {
    if flow.trades.is_empty() {
        b.empty("nothing", w::WAITING, w::WAITING_DETAIL);
        return;
    }
    let rows = flow
        .trades
        .iter()
        .take(TRADES)
        .map(|one| {
            let (side, tone) = match one.hurried {
                Some(Hurried::Buyer) => (w::BOUGHT, Tone::Up),
                Some(Hurried::Seller) => (w::SOLD, Tone::Down),
                None => (w::UNSURE, Tone::Muted),
            };
            let units = i64::try_from(size(one.units)).unwrap_or(i64::MAX);
            vec![
                Cell::toned(en_in::time(one.at.time()), Tone::Muted),
                Cell::plain(en_in::price(one.price)),
                Cell::plain(en_in::quantity(units)),
                Cell::toned(side, tone),
            ]
        })
        .collect();
    b.table(
        "trades",
        Table {
            columns: vec![
                column(w::TIME, 76.0, false),
                column(w::PRICE, 84.0, false),
                column(unit(sight), 70.0, false),
                column(w::SIDE, 70.0, true),
            ],
            rows,
        },
    );
    b.quiet("how", w::HOW_TRADES);
}

fn levels(b: &mut Builder, flow: &FlowRead, sight: &Sight<'_>) {
    if flow.moments.is_empty() {
        b.empty("nothing", w::WAITING, w::WAITING_DETAIL);
        return;
    }
    let most = flow
        .moments
        .iter()
        .flat_map(|one| one.bids.iter().chain(&one.offers))
        .copied()
        .max()
        .unwrap_or(0);
    let rows = flow
        .prices
        .iter()
        .enumerate()
        .map(|(row, price)| ShadeRow {
            label: en_in::price(*price),
            marked: on_row(sight.price, *price, flow.step),
            apart: false,
            cells: flow
                .moments
                .iter()
                .map(|one| {
                    let at = |side: &[u64]| side.get(row).copied().unwrap_or(0);
                    let parts = [(at(&one.bids), Tone::Up), (at(&one.offers), Tone::Down)];
                    let found: Vec<Shade> = parts
                        .into_iter()
                        .filter(|(units, _)| *units > 0)
                        .map(|(units, tone)| Shade {
                            text: String::new(),
                            tone,
                            strength: strength(units, most),
                        })
                        .collect();
                    ShadeCell {
                        parts: if found.is_empty() {
                            vec![Shade::default()]
                        } else {
                            found
                        },
                        ringed: false,
                    }
                })
                .collect(),
        })
        .collect();
    // A time over every sixth: one minute.
    let heads = flow
        .moments
        .chunks(6)
        .map(|some| ShadeHead {
            text: some
                .first()
                .and_then(|one| one.from.get(..8))
                .unwrap_or_default()
                .to_owned(),
            over: u16::try_from(some.len()).unwrap_or(1),
        })
        .collect();
    b.add("grid", Part::Shades { heads, rows });
    b.quiet("how", w::HOW_LEVELS);
}

impl ScreenPanel for FlowPanel {
    fn on_show(&mut self) -> Option<&mut OnShow> {
        Some(&mut self.on_show)
    }

    fn screen(&self, cx: &App) -> Screen {
        let shown = self.shown(cx);
        let market = self.h.market.read(cx);
        let book = market.live.book();
        let contract = book.and_then(|book| book.contract(shown));
        let lot = if shown.as_share().is_some() {
            1
        } else {
            contract.map_or(1, |contract| contract.lot_size)
        };
        Screen::Page(Box::new(page(&Sight {
            shown,
            price: market.live.quote(shown).map(|quote| quote.last),
            lot,
            offered: &depth::choices(market, shown),
            part: self.part,
            every: self.every,
            signed_in: self.generation.is_some(),
            named: book.is_some_and(|book| book.id(shown).is_some()),
            known: self.known.as_ref(),
        })))
    }

    fn act(&mut self, action: Action, _: &mut Window, cx: &mut Context<'_, Self>) {
        if let Action::Press { id } = action {
            self.pressed(&id, cx);
        }
    }
}

impl EventEmitter<PanelEvent> for FlowPanel {}
impl Focusable for FlowPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}
impl BasePanel for FlowPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        let mut saved = super::with_link(Value::Null, self.link);
        if let Value::Object(map) = &mut saved {
            map.insert("instrument".to_owned(), serde_json::json!(self.own));
            let part = PARTS.iter().position(|(part, _)| *part == self.part);
            map.insert("part".to_owned(), serde_json::json!(part));
            map.insert("every".to_owned(), serde_json::json!(self.every));
        }
        state.info = PanelInfo::panel(saved);
        state
    }
}
impl Panel for FlowPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(
            format!("{} · {}", desk::WIDGET_FLOW, self.shown(cx).short()),
            self.link,
            &self.h.appearance,
            cx,
        )
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::WIDGET_FLOW.into())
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

impl Render for FlowPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        self.on_show.drawn();
        let mut mount = self.mount.take();
        let shown = screen_host::mounted(
            self,
            &mut mount,
            &self.h.appearance.clone(),
            desk::WIDGET_FLOW,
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
    use crate::share::{Listed, Share};
    use flinttrade_core::ist::IstDateTime;
    use time::macros::{date, time};

    fn d(text: &str) -> Decimal {
        text.parse().expect("price")
    }

    fn traded(bought: u64, sold: u64) -> Traded {
        Traded {
            bought,
            sold,
            unsure: 0,
        }
    }

    fn flow() -> FlowRead {
        let at = |time| IstDateTime::new(date!(2026 - 12 - 30), time);
        let stretch = |from: &str, running, cells: Vec<Traded>, all| read::Stretch {
            from: from.to_owned(),
            traded: all,
            running,
            at_prices: cells,
        };
        FlowRead {
            instrument: "NSE:INE002A01018".to_owned(),
            since: at(time!(10:12)),
            seen: at(time!(10:46)),
            missed: 0,
            prices: vec![d("1386"), d("1385.5"), d("1385")],
            step: d("0.5"),
            stretches: vec![
                stretch("10:10:00", 400, Vec::new(), traded(500, 100)),
                stretch(
                    "10:40:00",
                    -1_100,
                    vec![traded(0, 0), traded(1_500, 2_400), traded(0, 600)],
                    traded(1_500, 3_000),
                ),
            ],
            trades: vec![
                read::Trade {
                    at: at(time!(10:45:01)),
                    price: d("1385.7"),
                    units: 1_250,
                    hurried: Some(Hurried::Buyer),
                },
                read::Trade {
                    at: at(time!(10:45)),
                    price: d("1385.6"),
                    units: 5,
                    hurried: None,
                },
            ],
            moments: vec![read::Moment {
                from: "10:45:50".to_owned(),
                bids: vec![0, 0, 900],
                offers: vec![300, 0, 100],
            }],
        }
    }

    fn sight(part: read::Part, known: Option<&CompanyRead<FlowRead>>) -> Page {
        page(&Sight {
            shown: Instrument::Share(Share::new(Listed::Nse, "RELIANCE").expect("a code")),
            price: Some(d("1385.7")),
            lot: 1,
            offered: &[],
            part,
            every: 5,
            signed_in: true,
            named: true,
            known,
        })
    }

    fn grid(page: &Page) -> (&[ShadeHead], &[ShadeRow]) {
        page.blocks
            .iter()
            .find_map(|block| match &block.part {
                Part::Shades { heads, rows } => Some((heads.as_slice(), rows.as_slice())),
                _ => None,
            })
            .expect("a grid")
    }

    #[::core::prelude::v1::test]
    fn each_price_shows_what_was_sold_and_bought_there() {
        let known = CompanyRead::Read(flow());
        let page = sight(read::Part::Prices, Some(&known));
        let (heads, rows) = grid(&page);
        assert_eq!(heads.len(), 1, "older stretches have no prices");
        assert_eq!(heads[0].text, "10:40");
        let told: Vec<_> = rows
            .iter()
            .map(|row| {
                let parts = row.cells[0].parts.iter();
                let text: Vec<_> = parts.map(|part| part.text.as_str()).collect();
                (row.label.as_str(), text)
            })
            .collect();
        assert_eq!(
            told,
            [
                ("1,386.00", vec!["", ""]),
                ("1,385.50", vec!["2.4K", "1.5K"]),
                ("1,385.00", vec!["600", ""]),
                (w::DIFFERENCE, vec!["-1.5K"]),
                (w::SO_FAR, vec!["-1.1K"]),
            ]
        );
        assert!(rows[1].marked && !rows[2].marked, "the price now");
        assert!(rows[1].cells[0].ringed && !rows[2].cells[0].ringed);
        let strengths: Vec<_> = rows[1].cells[0].parts.iter().map(|p| p.strength).collect();
        assert_eq!(strengths, [3, 2]);
        let text = format!("{:?}", page.blocks);
        assert!(text.contains("Shares more sold than bought. Bought 2K · Sold 3.1K"));
        assert!(text.contains(w::ESTIMATE) && text.contains("Counted since 10:12:00 IST today."));
        assert!(!text.contains("more traded while"));
    }

    #[::core::prelude::v1::test]
    fn a_contract_is_told_in_lots_and_what_was_missed_is_named() {
        let mut read = flow();
        read.missed = 65_000;
        let known = CompanyRead::Read(read);
        let page = page(&Sight {
            shown: Instrument::NIFTY_FUT,
            price: None,
            lot: 65,
            offered: &[(Instrument::NIFTY_FUT, "FUT".to_owned())],
            part: read::Part::Trades,
            every: 5,
            signed_in: true,
            named: true,
            known: Some(&known),
        });
        let text = format!("{:?}", page.blocks);
        assert!(text.contains("1,000 lots more traded while no price came in"));
        let table = page.blocks.iter().find_map(|block| match &block.part {
            Part::Table { table } => Some(table),
            _ => None,
        });
        let rows = &table.expect("a table").rows;
        assert_eq!(rows[0][2].text, "19");
        assert_eq!(
            (rows[0][3].text.as_str(), rows[0][3].tone),
            (w::BOUGHT, Tone::Up)
        );
        assert_eq!(rows[1][3].text, w::UNSURE);
    }

    #[::core::prelude::v1::test]
    fn waiting_orders_are_shaded_by_size() {
        let known = CompanyRead::Read(flow());
        let page = sight(read::Part::Levels, Some(&known));
        let (heads, rows) = grid(&page);
        assert_eq!((heads[0].text.as_str(), heads[0].over), ("10:45:50", 1));
        let shades: Vec<Vec<_>> = rows
            .iter()
            .map(|row| {
                let parts = row.cells[0].parts.iter();
                parts.map(|part| (part.tone, part.strength)).collect()
            })
            .collect();
        assert_eq!(
            shades,
            [
                vec![(Tone::Down, 1)],
                vec![(Tone::default(), 0)],
                vec![(Tone::Up, 3), (Tone::Down, 1)],
            ]
        );
        assert!(!format!("{:?}", page.blocks).contains(w::ESTIMATE));
    }

    #[::core::prelude::v1::test]
    fn it_says_why_there_is_nothing() {
        let says = |known: CompanyRead<FlowRead>| {
            format!("{:?}", sight(read::Part::Prices, Some(&known)).blocks)
        };
        assert!(says(CompanyRead::None).contains(w::WAITING));
        assert!(says(CompanyRead::Later).contains(w::LATER));
        assert!(says(CompanyRead::Never).contains(w::NEVER));
        let mut empty = flow();
        empty.stretches.clear();
        empty.trades.clear();
        let text = says(CompanyRead::Read(empty));
        assert!(text.contains(w::WAITING) && !text.contains(w::ESTIMATE));
    }
}
