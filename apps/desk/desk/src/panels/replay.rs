//! Replay: a past day played again minute by minute, and traded in an
//! account that exists only here.
//!
//! The widget reads a month of one-minute candles of what its link colour
//! shows, offers the days in it, and plays the one chosen
//! ([`flinttrade_desk_core::replay`]). Its orders go to that replay's own
//! account in memory: never to the engine, the Practice account, the order
//! gate or a broker. Closing the widget, or choosing another day, forgets
//! them.
//!
//! Nothing says how a day went before it is played: the days are named by
//! their date, and by whether contracts expired on them.

use std::time::{Duration, Instant};

use flinttrade_core::Decimal;
use flinttrade_core::codes::{OrderType, Side};
use flinttrade_core::practice::{PracticeOrder, Refusal};
use flinttrade_desk_core::chart_orders;
use flinttrade_desk_core::replay::{self, How, Refused, Replay, Traded};
use flinttrade_screens::tracking::{
    Action, CandleWidget, Replay as ReplayScreen, Screen, Tone,
    board::{Cell, Table},
    candles::OrderLine,
    page::{Choice, Field, Look, NotedField, Page, Part, Tile},
};
use flinttrade_view::engine::PastCandle;
use flinttrade_view::journal::parse_day;
use flinttrade_view::words::{chart_orders as order_words, desk, replay as w, study};
use flinttrade_view::{en_in, theme::LinkColour};
use gpui_kit::component::{
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    menu::PopupMenu,
};
use gpui_kit::*;
use rust_decimal::prelude::ToPrimitive;
use serde_json::Value;
use time::{Date, Time};

use super::WidgetHandles;
use crate::{
    chart_screen::LiveChart,
    engine::{EngineLink, client::PastRead, now_ist},
    instrument::Instrument,
    page::{Builder, button, column, tab},
    screen_host::{self, Mount, OnShow, ScreenPanel},
};

/// The name the layout knows this panel by.
pub const NAME: &str = "Replay";

/// How long until a read that failed is tried again.
const AGAIN: Duration = Duration::from_mins(1);
/// How often the widget looks whether it is time to.
const BEAT: Duration = Duration::from_secs(20);
/// How long a day goes on playing once nobody sees it.
const UNSEEN: Duration = Duration::from_secs(3);
/// The days one read covers, the most the engine gives of minutes.
const DAYS: i64 = 31;
/// A day under way is not a past one: today counts once its newest candle
/// is this old.
const SETTLED: i64 = 20 * 60_000;
/// The fills shown.
const MOST_FILLS: usize = 12;

/// How long a minute takes at each speed, and the speed's words.
const SPEEDS: [(&str, u64); 6] = [
    (w::REAL, 60_000),
    ("1", 1_000),
    ("2", 500),
    ("5", 200),
    ("10", 100),
    ("30", 33),
];

mod press {
    pub const DAY: &str = "day-";
    pub const SHOW_DAY: &str = "older-go";
    pub const PLAY: &str = "play";
    pub const NEXT: &str = "next";
    pub const SPEED: &str = "speed-";
    pub const GO: &str = "to-go";
    pub const MARKET: &str = "how-market";
    pub const LIMIT: &str = "how-limit";
    pub const STOP: &str = "how-stop";
    pub const BUY: &str = "buy";
    pub const SELL: &str = "sell";
    pub const CLOSE: &str = "close";
    pub const CANCEL: &str = "cancel-";
    pub const END: &str = "end";
    pub const AGAIN: &str = "again";
    pub const ANOTHER: &str = "another";
}

const OLDER: &str = "older";
const TO: &str = "to";
const LOTS: &str = "lots";
const PRICE: &str = "price";

/// The past month, as far as it was read.
#[derive(Clone, Debug, Default)]
enum Month {
    #[default]
    Reading,
    Later,
    Never,
    Read {
        candles: Vec<PastCandle>,
        days: Vec<Date>,
        expiries: Vec<Date>,
    },
}

/// A box, what was typed in it and what is wrong with that.
#[derive(Clone, Debug, Default)]
struct TextBox {
    text: String,
    wrong: Option<String>,
    reset: u64,
}

impl TextBox {
    fn put(&mut self, text: String) {
        self.text = text;
        self.wrong = None;
        self.reset += 1;
    }

    fn shown(&self, id: &str, label: &str, hint: &str, submit: Option<&str>) -> NotedField {
        NotedField {
            id: id.to_owned(),
            field: Field {
                label: Some(label.to_owned()),
                hint: hint.to_owned(),
                value: Some(self.text.clone()),
                numeric: id != OLDER && id != TO,
                error: self.wrong.clone(),
                submit: submit.map(ToOwned::to_owned),
                reset: self.reset,
                ..Field::default()
            },
            note: None,
        }
    }
}

/// How the next order is priced.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Way {
    #[default]
    Market,
    Limit,
    Stop,
}

/// What a press did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Did {
    /// Nothing but what is shown.
    Shown,
    /// Play was pressed, or Pause.
    Play,
    /// A speed was chosen.
    Speed,
    /// The same day is wanted again.
    Again,
    /// The days are wanted back.
    Another,
}

/// A day being played, and what is typed beside it.
struct Playing {
    replay: Replay,
    name: String,
    chart: LiveChart,
    running: bool,
    speed: usize,
    to: TextBox,
    lots: TextBox,
    way: Way,
    price: TextBox,
    /// Why the last order was not taken.
    refused: Option<String>,
}

impl Playing {
    fn new(replay: Replay, name: String, chart: LiveChart, speed: usize) -> Self {
        let mut playing = Self {
            replay,
            name,
            chart,
            running: false,
            speed,
            to: TextBox::default(),
            lots: TextBox {
                text: "1".to_owned(),
                ..TextBox::default()
            },
            way: Way::default(),
            price: TextBox::default(),
            refused: None,
        };
        playing.draw();
        playing
    }

    /// Gives the chart the candles played so far.
    fn draw(&mut self) {
        let last = self.replay.last().to_f64().unwrap_or_default();
        self.chart
            .show_past(&self.name, self.replay.candles(), last);
    }

    /// Plays one minute more.
    fn step(&mut self) {
        self.replay.step();
        self.running &= !self.replay.ended();
        self.draw();
    }

    fn typed(&mut self, id: &str, text: &str) {
        let of = match id {
            TO => &mut self.to,
            LOTS => &mut self.lots,
            PRICE => &mut self.price,
            _ => return,
        };
        text.clone_into(&mut of.text);
        of.wrong = None;
        self.refused = None;
    }

    fn press(&mut self, id: &str) -> Did {
        match id {
            press::PLAY if !self.replay.ended() => {
                self.running = !self.running;
                return Did::Play;
            }
            press::NEXT => self.step(),
            press::GO => self.play_to(),
            press::MARKET => self.price_as(Way::Market),
            press::LIMIT => self.price_as(Way::Limit),
            press::STOP => self.price_as(Way::Stop),
            press::BUY => self.place(Side::Buy),
            press::SELL => self.place(Side::Sell),
            press::CLOSE => self.refused = self.replay.close().err().map(|why| refusal(&why)),
            press::END => {
                self.replay.finish();
                self.running = false;
            }
            press::AGAIN => return Did::Again,
            press::ANOTHER => return Did::Another,
            _ => {
                if let Some(speed) = id.strip_prefix(press::SPEED) {
                    let speed = speed.parse().ok().filter(|speed| *speed < SPEEDS.len());
                    self.speed = speed.unwrap_or(self.speed);
                    return Did::Speed;
                }
                if let Some(order) = id
                    .strip_prefix(press::CANCEL)
                    .and_then(|order| order.parse().ok())
                {
                    // One that filled in between is simply gone.
                    let _ = self.replay.cancel(order);
                }
            }
        }
        Did::Shown
    }

    fn play_to(&mut self) {
        let wanted = time_of(&self.to.text).filter(|time| *time > self.replay.clock().time());
        if let Some(time) = wanted {
            self.replay.run_to(time);
            self.running &= !self.replay.ended();
            self.to.put(String::new());
            self.draw();
        } else {
            self.to.wrong = Some(w::NOT_A_TIME.to_owned());
        }
    }

    fn price_as(&mut self, way: Way) {
        if way == self.way {
            return;
        }
        self.way = way;
        self.refused = None;
        if way != Way::Market {
            self.price.put(self.replay.last().normalize().to_string());
        }
    }

    fn place(&mut self, side: Side) {
        self.refused = None;
        let lots = plain(&self.lots.text)
            .parse::<u32>()
            .ok()
            .filter(|lots| *lots > 0);
        if lots.is_none() {
            self.lots.wrong = Some(w::NOT_LOTS.to_owned());
        }
        let how = if self.way == Way::Market {
            Some(How::Market)
        } else {
            let price = plain(&self.price.text)
                .parse::<Decimal>()
                .ok()
                .filter(|price| *price > Decimal::ZERO);
            if price.is_none() {
                self.price.wrong = Some(w::NOT_A_PRICE.to_owned());
            }
            price.map(if self.way == Way::Limit {
                How::Limit
            } else {
                How::Stop
            })
        };
        if let (Some(lots), Some(how)) = (lots, how) {
            let placed = self.replay.place(side, lots, how);
            self.refused = placed.err().map(|why| refusal(&why));
        }
    }

    /// The clock, the account and the orders.
    fn page(&self) -> Page {
        let mut b = Builder::widget();
        let replay = &self.replay;
        let over = replay.ended();
        b.place(format!("{}{over}", replay.day()));
        b.heading("day", &self.name, Some(en_in::date(replay.day())));
        b.quiet("apart", w::APART);
        if over {
            b.heading("over", w::OVER, None);
            b.quiet("over-why", w::OVER_DETAIL);
        } else {
            let (shown, all) = replay.shown();
            b.figure(
                "clock",
                &en_in::time_hm(replay.clock().time()),
                &w::through(&shown.to_string(), &all.to_string()),
                Tone::Plain,
            );
            let play = if self.running { w::PAUSE } else { w::PLAY };
            b.controls(
                "run",
                vec![
                    button(press::PLAY, play, Look::Primary, false),
                    button(press::NEXT, w::NEXT, Look::Outline, self.running),
                ],
            );
            let speeds = SPEEDS.iter().enumerate().map(|(k, (label, _))| {
                tab(&format!("{}{k}", press::SPEED), label, k == self.speed)
            });
            b.quiet("speed-name", w::SPEED);
            b.controls("speed", speeds.collect());
            b.pair(
                "to-box",
                vec![self.to.shown(TO, w::PLAY_TO, w::TIME_HINT, Some(press::GO))],
            );
            b.controls(
                "to-buttons",
                vec![button(press::GO, w::GO, Look::Outline, false)],
            );
        }
        if over {
            self.account(&mut b);
            b.controls(
                "after",
                vec![
                    button(press::AGAIN, w::AGAIN, Look::Primary, false),
                    button(press::ANOTHER, w::ANOTHER, Look::Outline, false),
                ],
            );
        } else {
            self.ticket(&mut b);
            self.waiting(&mut b);
            self.account(&mut b);
        }
        self.fills(&mut b);
        if !over {
            b.rule("end-rule");
            b.controls(
                "end-row",
                vec![
                    button(press::END, w::END, Look::Outline, false),
                    button(press::ANOTHER, w::ANOTHER, Look::Ghost, false),
                ],
            );
        }
        b.finish()
    }

    fn account(&self, b: &mut Builder) {
        let replay = &self.replay;
        let sum = replay.summary();
        b.rule("account-rule");
        b.figure(
            "result",
            &money(sum.net),
            &format!("{}, {}", w::RESULT, w::trades(sum.trades, sum.won)),
            of_money(sum.net),
        );
        let held = replay.position();
        let open = held.map_or(Decimal::ZERO, |p| p.unrealised_pnl);
        let funds = replay.book().capital_view();
        let tile = |label: &str, value: String, tone: Tone, detail: Option<String>| Tile {
            label: label.to_owned(),
            value,
            tone,
            detail,
        };
        let plain = Tone::Plain;
        b.add(
            "account",
            Part::Tiles {
                tiles: vec![
                    tile(
                        w::HELD,
                        held.map_or_else(
                            || w::FLAT.to_owned(),
                            |p| w::held(p.net_qty > 0, &units(p.net_qty.unsigned_abs())),
                        ),
                        plain,
                        held.map(|p| w::at(&en_in::price(p.avg_price.round_dp(2)))),
                    ),
                    tile(w::OPEN, money(open), of_money(open), None),
                    tile(
                        w::CHARGES,
                        en_in::rupees(sum.charges, 2),
                        plain,
                        Some(w::ESTIMATED.to_owned()),
                    ),
                    tile(
                        w::FREE,
                        en_in::rupees(funds.available, 0),
                        plain,
                        Some(if funds.used_margin > Decimal::ZERO {
                            w::blocked(&en_in::rupees(funds.used_margin, 0))
                        } else {
                            w::BEFORE_CHARGES.to_owned()
                        }),
                    ),
                ],
            },
        );
    }

    fn ticket(&self, b: &mut Builder) {
        let traded = self.replay.traded();
        b.rule("ticket-rule");
        b.controls(
            "how",
            vec![
                tab(press::MARKET, w::MARKET, self.way == Way::Market),
                tab(press::LIMIT, w::LIMIT, self.way == Way::Limit),
                tab(press::STOP, w::STOP, self.way == Way::Stop),
            ],
        );
        let share = traded.lot_size == 1;
        let name = if share { w::SHARES } else { w::LOTS };
        let mut lots = self.lots.shown(LOTS, name, "1", None);
        lots.note = (!share).then(|| w::a_lot(&units(u64::from(traded.lot_size))));
        let mut boxes = vec![lots];
        if self.way != Way::Market {
            boxes.push(self.price.shown(PRICE, w::PRICE, "", None));
        }
        // Its own id for each way, so the boxes are made again with it.
        b.pair(&format!("order-boxes-{:?}", self.way), boxes);
        b.controls(
            "send",
            vec![
                button(press::BUY, w::BUY, Look::Primary, false),
                button(press::SELL, w::SELL, Look::Outline, false),
            ],
        );
        if let Some(why) = &self.refused {
            b.small("refused", why.clone(), Tone::Down);
        }
        if traded.estimated(Side::Sell) {
            b.quiet("margin", w::MARGIN);
        }
        if self.replay.position().is_some() {
            b.controls(
                "close-row",
                vec![button(press::CLOSE, w::CLOSE, Look::Outline, false)],
            );
        }
    }

    /// The day's waiting orders and open position, as lines on the chart.
    fn own_lines(&self) -> Vec<OrderLine> {
        let places = self
            .replay
            .traded()
            .price_step
            .map_or(2, en_in::price_places);
        let orders = self.replay.resting().into_iter().map(|order| {
            let (way, price) = priced(order);
            let buy = order.side == Side::Buy;
            chart_orders::Line {
                price,
                words: order_words::waits(buy, &units(order.quantity), way == w::STOP),
                tag: en_in::number(price, places),
                buy,
                held: false,
            }
        });
        let held = self.replay.position().map(|held| chart_orders::Line {
            price: held.avg_price,
            words: order_words::held(held.net_qty > 0, &units(held.net_qty.unsigned_abs())),
            tag: en_in::number(held.avg_price, 2),
            buy: held.net_qty > 0,
            held: true,
        });
        super::chart::order_lines(orders.chain(held).collect())
    }

    fn waiting(&self, b: &mut Builder) {
        let resting = self.replay.resting();
        if resting.is_empty() {
            return;
        }
        b.heading("waiting-head", w::WAITING, Some(resting.len().to_string()));
        let rows = resting
            .iter()
            .map(|order| {
                let (way, price) = priced(order);
                vec![
                    Cell::toned(
                        w::order(order.side == Side::Buy, &units(order.quantity)),
                        of_side(order.side),
                    ),
                    Cell::plain(format!("{way} {}", en_in::price(price))),
                    Cell {
                        press: Some(format!("{}{}", press::CANCEL, order.id)),
                        ..Cell::plain(w::CANCEL)
                    },
                ]
            })
            .collect();
        b.table(
            "waiting",
            Table {
                columns: vec![
                    column("", 90.0, true),
                    column("", 120.0, false),
                    column("", 84.0, false),
                ],
                rows,
            },
        );
    }

    fn fills(&self, b: &mut Builder) {
        let trades = &self.replay.book().trades;
        b.heading("fills-head", w::FILLS, Some(trades.len().to_string()));
        b.quiet("fills-how", w::HOW_FILLS);
        if trades.is_empty() {
            return;
        }
        let rows = trades
            .iter()
            .rev()
            .take(MOST_FILLS)
            .map(|trade| {
                vec![
                    Cell::plain(en_in::time_hm(trade.traded_at.time())),
                    Cell::toned(
                        w::order(trade.side == Side::Buy, &units(trade.quantity)),
                        of_side(trade.side),
                    ),
                    Cell::plain(en_in::price(trade.price)),
                ]
            })
            .collect();
        b.table(
            "fills",
            Table {
                columns: vec![
                    column("", 60.0, false),
                    column("", 90.0, true),
                    column("", 100.0, false),
                ],
                rows,
            },
        );
    }
}

/// `text` without grouping commas and spaces.
fn plain(text: &str) -> String {
    text.chars()
        .filter(|c| *c != ',' && !c.is_whitespace())
        .collect()
}

/// A time of day typed as `10:30`.
fn time_of(text: &str) -> Option<Time> {
    let (hour, minute) = text.trim().split_once(':')?;
    Time::from_hms(hour.parse().ok()?, minute.parse().ok()?, 0).ok()
}

fn units(count: u64) -> String {
    en_in::quantity(i64::try_from(count).unwrap_or(i64::MAX))
}

/// An amount with its sign, in rupees.
fn money(value: Decimal) -> String {
    let text = en_in::rupees(value.abs(), 2);
    if value > Decimal::ZERO {
        format!("+{text}")
    } else if value < Decimal::ZERO {
        format!("-{text}")
    } else {
        text
    }
}

fn of_money(value: Decimal) -> Tone {
    if value > Decimal::ZERO {
        Tone::Up
    } else if value < Decimal::ZERO {
        Tone::Down
    } else {
        Tone::Plain
    }
}

const fn of_side(side: Side) -> Tone {
    match side {
        Side::Buy => Tone::Up,
        Side::Sell => Tone::Down,
    }
}

/// What a resting order waits for.
fn priced(order: &PracticeOrder) -> (&'static str, Decimal) {
    match order.order_type {
        OrderType::StopLimit | OrderType::StopMarket => (w::STOP, order.trigger_price),
        OrderType::Limit | OrderType::Market => (w::LIMIT, order.price),
    }
}

fn refusal(why: &Refused) -> String {
    match why {
        Refused::Ended => w::OVER.to_owned(),
        Refused::NoLots => w::NOT_LOTS.to_owned(),
        Refused::StopSide(Side::Buy) => w::BUY_STOP.to_owned(),
        Refused::StopSide(Side::Sell) => w::SELL_STOP.to_owned(),
        Refused::Book(Refusal::InsufficientCapital { need, available }) => {
            w::short_of(&en_in::rupees(*need, 0), &en_in::rupees(*available, 0))
        }
        Refused::Book(_) => w::REFUSED.to_owned(),
    }
}

/// The exchange whose expiry days `instrument`'s follow, and the code its
/// contracts are written on.
fn expiring(instrument: Instrument) -> Option<(String, &'static str)> {
    let on = instrument.written_on()?;
    let bse = matches!(on.as_str(), "SENSEX" | "BANKEX");
    Some((on.as_str().to_owned(), if bse { "BFO" } else { "NFO" }))
}

/// The days of `candles` that are over by `now`, in milliseconds.
fn past_days(candles: &[PastCandle], now: i64) -> Vec<Date> {
    let mut days = replay::days(candles);
    let today = candles
        .last()
        .filter(|last| now - last.0.unix_millis() < SETTLED);
    if let Some(today) = today {
        days.retain(|day| *day != today.0.date());
    }
    days
}

/// The widget that plays a past day again.
pub struct ReplayPanel {
    h: WidgetHandles,
    engine: Entity<EngineLink>,
    link: LinkColour,
    /// Its own instrument, kept for when it is not linked.
    own: Instrument,
    /// What the month is of.
    read_for: Option<Traded>,
    key: String,
    generation: Option<u64>,
    month: Month,
    /// The last day of the month asked for; today's otherwise.
    until: Option<Date>,
    older: TextBox,
    asked: Option<Instant>,
    reading: Option<Task<()>>,
    playing: Option<Playing>,
    speed: usize,
    clock: Option<Task<()>>,
    /// The chart's look, as last saved.
    chart: Option<Value>,
    seen: Instant,
    on_show: OnShow,
    mount: Option<Mount>,
    focus: FocusHandle,
    _beat: Task<()>,
    _subs: Vec<Subscription>,
}

impl ReplayPanel {
    /// A widget restored from `saved`, or a new one on `default_link`.
    pub fn new(
        h: &WidgetHandles,
        saved: Option<&Value>,
        default_link: LinkColour,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let engine = h.practice.read(cx).engine().clone();
        let beat = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(BEAT).await;
                let beaten = this.update(cx, |this, cx| {
                    // A hidden one does not read.
                    if this.on_show.seen() {
                        this.seen = Instant::now();
                        this.ask(cx);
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
            own: super::chart::saved_instrument(saved),
            read_for: None,
            key: String::new(),
            generation: None,
            month: Month::default(),
            until: None,
            older: TextBox::default(),
            asked: None,
            reading: None,
            playing: None,
            speed: saved
                .and_then(|saved| usize::try_from(saved.get("speed")?.as_u64()?).ok())
                .filter(|speed| *speed < SPEEDS.len())
                .unwrap_or(1),
            clock: None,
            chart: saved.and_then(|saved| saved.get("chart").cloned()),
            seen: Instant::now(),
            on_show: OnShow::default(),
            mount: None,
            focus: cx.focus_handle(),
            _beat: beat,
            _subs: vec![
                cx.observe(&h.links, |this, _, cx| this.follow(cx)),
                cx.observe(&h.appearance, |this, appearance, cx| {
                    let scale = appearance.read(cx).text_scale();
                    if let Some(playing) = &mut this.playing {
                        playing.chart.set_scale(scale);
                    }
                    cx.notify();
                }),
                cx.observe(&h.market, |this, _, cx| {
                    // Its contract may have just been named.
                    if this.read_for.is_none() {
                        this.follow(cx);
                    }
                }),
                cx.observe(&engine, |this, _, cx| this.follow(cx)),
            ],
            engine,
        };
        panel.follow(cx);
        panel
    }

    fn instrument(&self, cx: &App) -> Instrument {
        self.h.links.read(cx).links.follow(self.link, self.own)
    }

    /// Follows the colour and the engine: another instrument, or a new
    /// sign-in, forgets the month. A day being played goes on.
    fn follow(&mut self, cx: &mut Context<'_, Self>) {
        let instrument = self.instrument(cx);
        let contract = {
            let live = &self.h.market.read(cx).live;
            live.book().and_then(|book| book.contract(instrument))
        };
        let strike = instrument.as_option().map(|(_, strike)| strike.price());
        let traded = contract.as_ref().map(|c| Traded::new(c, strike));
        let generation = self.engine.read(cx).reader().map(|r| r.generation);
        if traded != self.read_for || generation != self.generation {
            if traded != self.read_for {
                self.until = None;
            }
            self.read_for = traded;
            self.key = contract.map_or_else(String::new, |c| c.instrument.to_string());
            self.generation = generation;
            self.forget();
        }
        self.ask(cx);
        cx.notify();
    }

    fn forget(&mut self) {
        self.month = Month::Reading;
        self.asked = None;
        self.reading = None;
    }

    /// Reads the month when it is time to.
    fn ask(&mut self, cx: &mut Context<'_, Self>) {
        let whole = matches!(self.month, Month::Read { .. } | Month::Never);
        if whole
            || self.reading.is_some()
            || self.key.is_empty()
            || self.asked.is_some_and(|at| at.elapsed() < AGAIN)
        {
            return;
        }
        let Some(reader) = self.engine.read(cx).reader() else {
            return;
        };
        let generation = reader.generation;
        self.asked = Some(Instant::now());
        let (key, until) = (self.key.clone(), self.until);
        let written = expiring(self.instrument(cx));
        let job = cx.background_executor().spawn(async move {
            let now = now_ist();
            let to = until.unwrap_or_else(|| now.date());
            let from = to.saturating_sub(time::Duration::days(DAYS - 1));
            let answer = reader
                .client
                .price_history(&reader.session, &key, "1m", from, to)?;
            Ok(match answer {
                PastRead::Later => Month::Later,
                PastRead::Never => Month::Never,
                PastRead::Read(read) => {
                    let days = past_days(&read.candles, now.unix_millis());
                    let expiries = written
                        .map_or_else(Vec::new, |(on, at)| replay::expiry_days(&days, &on, at));
                    Month::Read {
                        candles: read.candles,
                        days,
                        expiries,
                    }
                }
            })
        });
        self.reading = Some(cx.spawn(async move |this, cx| {
            let read = job.await;
            let _ = this.update(cx, |this, cx| {
                this.reading = None;
                this.month = read.unwrap_or_else(|error| {
                    let engine = this.engine.clone();
                    engine.update(cx, |link, cx| link.read_failed(generation, &error, cx));
                    Month::Later
                });
                cx.notify();
            });
        }));
    }

    /// Starts `day` from its first minute.
    fn start(&mut self, day: Date, cx: &mut Context<'_, Self>) {
        let (Month::Read { candles, .. }, Some(traded)) = (&self.month, &self.read_for) else {
            return;
        };
        let Some(replay) = Replay::new(traded.clone(), candles, day) else {
            return;
        };
        let scale = self.h.appearance.read(cx).text_scale();
        let chart = LiveChart::new(self.chart.as_ref(), scale);
        let name = self.instrument(cx).symbol();
        self.clock = None;
        self.playing = Some(Playing::new(replay, name, chart, self.speed));
        cx.notify();
    }

    /// Runs the clock at the speed chosen, or stops it.
    fn run(&mut self, cx: &mut Context<'_, Self>) {
        self.seen = Instant::now();
        let running = self.playing.as_ref().is_some_and(|p| p.running);
        let wait = Duration::from_millis(SPEEDS[self.speed].1);
        self.clock = running.then(|| {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(wait).await;
                    let goes_on = this.update(cx, |this, cx| this.tick(wait, cx));
                    if !matches!(goes_on, Ok(true)) {
                        break;
                    }
                }
            })
        });
    }

    /// One minute of the clock; whether it goes on. It stops when nobody
    /// sees the widget, so that no order fills unseen.
    fn tick(&mut self, wait: Duration, cx: &mut Context<'_, Self>) -> bool {
        if self.on_show.seen() {
            self.seen = Instant::now();
        }
        let unseen = self.seen.elapsed() > UNSEEN + wait;
        let Some(playing) = &mut self.playing else {
            return false;
        };
        if unseen {
            playing.running = false;
        }
        if playing.running {
            playing.step();
        }
        cx.notify();
        playing.running
    }

    fn set_link(&mut self, link: LinkColour, cx: &mut Context<'_, Self>) {
        if link != self.link {
            self.own = self.instrument(cx);
            self.link = link;
            self.h.save.update(cx, |_, cx| cx.notify());
            self.follow(cx);
        }
    }

    fn press(&mut self, id: &str, cx: &mut Context<'_, Self>) {
        if let Some(day) = id.strip_prefix(press::DAY).and_then(parse_day) {
            self.start(day, cx);
            return;
        }
        if id == press::SHOW_DAY {
            let day = parse_day(&self.older.text).filter(|day| *day < now_ist().date());
            if let Some(day) = day {
                self.older.put(String::new());
                self.until = Some(day);
                self.forget();
                self.ask(cx);
            } else {
                self.older.wrong = Some(w::NOT_A_DAY.to_owned());
            }
            return;
        }
        let Some(playing) = &mut self.playing else {
            return;
        };
        match playing.press(id) {
            Did::Shown => {}
            Did::Play => self.run(cx),
            Did::Speed => {
                self.speed = playing.speed;
                self.h.save.update(cx, |_, cx| cx.notify());
                self.run(cx);
            }
            Did::Again => {
                let again = playing.replay.again();
                let name = playing.name.clone();
                let scale = self.h.appearance.read(cx).text_scale();
                let chart = LiveChart::new(self.chart.as_ref(), scale);
                self.clock = None;
                self.playing = Some(Playing::new(again, name, chart, self.speed));
            }
            Did::Another => {
                self.clock = None;
                self.playing = None;
            }
        }
    }

    /// The days to choose from, or why there are none.
    fn choosing(&self, cx: &App) -> Page {
        let mut b = Builder::widget();
        if self.engine.read(cx).reader().is_none() {
            b.empty("nothing", w::NEEDS_ENGINE, w::NEEDS_ENGINE_DETAIL);
            return b.finish();
        }
        b.place(format!("days{:?}", self.until));
        b.heading("who", &self.instrument(cx).symbol(), None);
        if self.read_for.is_none() {
            b.empty("nothing", w::NO_CONTRACT, w::NO_CONTRACT_DETAIL);
            return b.finish();
        }
        b.text("what", w::WHAT, Tone::Plain);
        b.quiet("apart", w::APART);
        match &self.month {
            Month::Reading => {
                b.empty("why", w::READING, w::READING_DETAIL);
            }
            Month::Later => {
                b.empty("why", w::LATER, w::LATER_DETAIL);
            }
            Month::Read { days, expiries, .. } if !days.is_empty() => {
                b.heading("pick", w::PICK_DAY, None);
                b.choices("days", days_shown(days, expiries));
            }
            Month::Never | Month::Read { .. } => {
                b.empty("why", w::NONE, w::NONE_DETAIL);
            }
        }
        b.pair(
            "older-box",
            vec![
                self.older
                    .shown(OLDER, w::OLDER, w::DAY_HINT, Some(press::SHOW_DAY)),
            ],
        );
        b.controls(
            "older-row",
            vec![button(press::SHOW_DAY, w::SHOW_DAY, Look::Outline, false)],
        );
        b.finish()
    }
}

/// The days as cards, the newest first.
fn days_shown(days: &[Date], expiries: &[Date]) -> Vec<Choice> {
    let weekday = |day: &Date| {
        let at = usize::from(day.weekday().number_days_from_monday());
        // A special session can fall on a weekend.
        study::WEEKDAYS.get(at).copied().unwrap_or_default()
    };
    days.iter()
        .rev()
        .map(|day| Choice {
            id: format!("{}{day}", press::DAY),
            title: en_in::date(*day),
            detail: if expiries.contains(day) {
                format!("{} \u{b7} {}", weekday(day), w::EXPIRY_DAY)
            } else {
                weekday(day).to_owned()
            },
            chosen: false,
        })
        .collect()
}

impl ScreenPanel for ReplayPanel {
    fn on_show(&mut self) -> Option<&mut OnShow> {
        Some(&mut self.on_show)
    }

    fn screen(&self, cx: &App) -> Screen {
        Screen::Replay(Box::new(match &self.playing {
            Some(playing) => ReplayScreen {
                chart: Some(CandleWidget {
                    bar: playing.chart.toolbar(None),
                    chart: playing.chart.screen(0, None).map(|mut chart| {
                        chart.orders = playing.own_lines();
                        chart
                    }),
                    no_price: String::new(),
                }),
                page: playing.page(),
            },
            None => ReplayScreen {
                chart: None,
                page: self.choosing(cx),
            },
        }))
    }

    fn act(&mut self, action: Action, _: &mut Window, cx: &mut Context<'_, Self>) {
        match action {
            Action::Chart { chart: 0, input } => {
                let Some(playing) = &mut self.playing else {
                    return;
                };
                let changed = playing.chart.input(input);
                if changed.saved {
                    self.chart = Some(playing.chart.saved_state());
                    self.h.save.update(cx, |_, cx| cx.notify());
                }
                if !changed.shown {
                    return;
                }
            }
            Action::Field { id, text } if id == OLDER => {
                self.older.text = text;
                self.older.wrong = None;
            }
            Action::Field { id, text } => {
                if let Some(playing) = &mut self.playing {
                    playing.typed(&id, &text);
                }
            }
            Action::Press { id } => self.press(&id, cx),
            _ => return,
        }
        cx.notify();
    }
}

impl EventEmitter<PanelEvent> for ReplayPanel {}
impl Focusable for ReplayPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}
impl BasePanel for ReplayPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, cx: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        let saved = serde_json::json!({
            "instrument": self.instrument(cx), "speed": self.speed, "chart": self.chart,
        });
        state.info = PanelInfo::panel(super::with_link(saved, self.link));
        state
    }
}
impl Panel for ReplayPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(desk::WIDGET_REPLAY, self.link, &self.h.appearance, cx)
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::WIDGET_REPLAY.into())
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

impl Render for ReplayPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        self.on_show.drawn();
        let mut mount = self.mount.take();
        let shown = screen_host::mounted(
            self,
            &mut mount,
            &self.h.appearance.clone(),
            desk::WIDGET_REPLAY,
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
    use flinttrade_core::ist::IstDateTime;
    use flinttrade_screens::tracking::page::Control;
    use time::macros::date;

    fn day(on: Date, closes: &[i64]) -> Vec<PastCandle> {
        let open = IstDateTime::new(on, Time::from_hms(9, 15, 0).expect("time")).unix_millis();
        (0_i64..)
            .zip(closes)
            .map(|(k, close)| {
                let at = IstDateTime::from_unix_millis(open + k * 60_000).expect("time");
                let p = Decimal::from(*close);
                PastCandle(at, p, p, p, p, Decimal::ONE, Decimal::ZERO)
            })
            .collect()
    }

    fn playing(closes: &[i64]) -> Playing {
        let traded = Traded {
            symbol: "NIFTY29DEC26FUT".to_owned(),
            exchange: "NFO",
            lot_size: 65,
            strike: None,
            price_step: None,
        };
        let on = date!(2026 - 12 - 28);
        let replay = Replay::new(traded, &day(on, closes), on).expect("a day");
        Playing::new(replay, "NIFTY".to_owned(), LiveChart::new(None, 1.0), 1)
    }

    fn ids(page: &Page) -> Vec<&str> {
        let controls = page.blocks.iter().filter_map(|b| match &b.part {
            Part::Controls { controls } => Some(controls),
            _ => None,
        });
        controls
            .flatten()
            .filter_map(|c| match c {
                Control::Button { id, .. } | Control::Tab { id, .. } => Some(id.as_str()),
                _ => None,
            })
            .collect()
    }

    fn words(page: &Page) -> String {
        serde_json::to_string(page).expect("json")
    }

    #[::core::prelude::v1::test]
    fn a_day_is_traded_from_its_own_buttons() {
        let mut p = playing(&[24_000, 24_100, 24_200]);
        assert!(words(&p.page()).contains("09:16"));
        assert!(words(&p.page()).contains(w::APART), "it says it is apart");
        p.typed(LOTS, "2");
        assert_eq!(p.press(press::BUY), Did::Shown);
        assert_eq!(p.replay.position().map(|p| p.net_qty), Some(130));
        assert!(words(&p.page()).contains("Bought 130"));
        let held = &p.own_lines()[0];
        assert!(held.held && held.buy && held.words.contains("130"));
        p.press(press::NEXT);
        p.press(press::CLOSE);
        assert!(p.replay.position().is_none());
        // The last minute ends the day, and the page with it.
        p.press(press::NEXT);
        let page = p.page();
        assert!(words(&page).contains(w::OVER));
        assert!(words(&page).contains("1 trade, 1 made money"));
        assert_eq!(ids(&page), [press::AGAIN, press::ANOTHER]);
    }

    #[::core::prelude::v1::test]
    fn what_is_typed_wrong_is_said_and_nothing_is_placed() {
        let mut p = playing(&[24_000, 24_100, 24_200]);
        p.typed(LOTS, "0");
        p.press(press::BUY);
        assert_eq!(p.lots.wrong.as_deref(), Some(w::NOT_LOTS));
        p.typed(LOTS, "1");
        p.press(press::STOP);
        p.typed(PRICE, "23,900");
        p.press(press::BUY);
        assert_eq!(p.refused.as_deref(), Some(w::BUY_STOP));
        p.typed(PRICE, "nothing");
        p.press(press::SELL);
        assert_eq!(p.price.wrong.as_deref(), Some(w::NOT_A_PRICE));
        p.typed(LOTS, "100");
        p.press(press::MARKET);
        p.press(press::BUY);
        assert!(
            p.refused
                .as_ref()
                .is_some_and(|why| why.contains("is free"))
        );
        assert!(p.replay.book().orders.is_empty());
        p.typed(TO, "09:10");
        p.press(press::GO);
        assert_eq!(p.to.wrong.as_deref(), Some(w::NOT_A_TIME));
    }

    #[::core::prelude::v1::test]
    fn a_waiting_order_is_listed_and_cancelled() {
        let mut p = playing(&[24_000, 24_100, 24_200]);
        p.press(press::LIMIT);
        assert_eq!(p.price.text, "24000", "the last price to start from");
        p.typed(PRICE, "23,000");
        p.press(press::BUY);
        assert!(words(&p.page()).contains("Limit 23,000.00"));
        let line = &p.own_lines()[0];
        assert_eq!(line.tag.text, "23,000.00");
        assert!(line.words.starts_with("Buy ") && line.words.ends_with(", limit"));
        p.press("cancel-1");
        assert!(p.own_lines().is_empty());
        assert!(p.replay.resting().is_empty());
        assert!(!words(&p.page()).contains(w::WAITING));
    }

    #[::core::prelude::v1::test]
    fn the_clock_runs_pauses_and_stops_with_the_day() {
        let mut p = playing(&[24_000, 24_100, 24_200]);
        assert_eq!(p.press(press::PLAY), Did::Play);
        assert!(p.running);
        p.step();
        assert!(p.running);
        p.step();
        assert!(!p.running && p.replay.ended());
        assert_eq!(p.press(press::PLAY), Did::Shown, "the day is over");
        assert_eq!(p.press("speed-4"), Did::Speed);
        assert_eq!(p.speed, 4);
        p.press("speed-99");
        assert_eq!(p.speed, 4);
    }

    #[::core::prelude::v1::test]
    fn a_days_buttons_do_not_change_as_it_plays() {
        let mut p = playing(&[24_000; 9]);
        p.press(press::BUY);
        let before = p.page();
        p.press(press::NEXT);
        let after = p.page();
        let controls = |page: &Page| -> Vec<_> {
            let blocks = page.blocks.iter();
            blocks
                .filter(|b| matches!(b.part, Part::Controls { .. } | Part::Pair { .. }))
                .cloned()
                .collect()
        };
        assert_eq!(controls(&before), controls(&after));
    }

    #[::core::prelude::v1::test]
    fn a_day_under_way_is_not_offered_and_no_day_tells_how_it_went() {
        let mut all = day(date!(2026 - 12 - 28), &[100, 101]);
        all.extend(day(date!(2026 - 12 - 29), &[200, 300]));
        let last = all.last().expect("candles").0.unix_millis();
        assert_eq!(past_days(&all, last + 60_000), [date!(2026 - 12 - 28)]);
        let days = past_days(&all, last + SETTLED);
        assert_eq!(days.len(), 2);
        let shown = days_shown(&days, &[date!(2026 - 12 - 29)]);
        assert_eq!(shown[0].id, "day-2026-12-29");
        assert_eq!(shown[0].detail, "Tuesday \u{b7} Expiry day");
        assert_eq!(shown[1].detail, "Monday");
    }
}
