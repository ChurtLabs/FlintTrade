//! Live prices from the engine, for the chart, the watchlists, the option
//! chain, the open interest widget and the depth widget.
//!
//! The engine host runs the broker's market data feed itself (Upstox's
//! official SDK, with the account's access token, which never leaves the
//! engine) and streams FlintTrade's common price model to the desk:
//! `GET /api/v1/prices/stream`, server-sent events of quotes, the market
//! status and the feed's status, every price an exact decimal and every
//! time IST. The desk opens no connection to any broker.
//!
//! While the desk is in Practice or Live ([`crate::practice`]), [`LiveFeed`] runs
//! the stream on its own thread ([`source::run`]): it finds the connected
//! Upstox account in the engine's broker accounts, reads NIFTY's
//! instruments by FlintTrade's ids (`GET /api/v1/prices/instruments`),
//! and opens the stream over the desk's engine link
//! ([`crate::engine::stream`]) for the NIFTY index, the nearest NIFTY
//! future and the instruments the watchlists, the link colours, the
//! charts, the option chains, the open interest widgets and the depth
//! widgets show ([`desk_shows`]), each at its detail: the chains' and the
//! open interest widgets' strikes with their Greeks and open interest, the
//! depth widgets' instruments with five levels, the rest at the last price.
//! The quotes land on the UI thread in [`crate::market::Market::live`]
//! ([`prices::LivePrices`]).
//!
//! When the mode ends, the engine session ends or the desk locks, the
//! stream is closed and the live market cleared. Nothing here places,
//! changes or cancels an order, and nothing here holds a broker
//! credential: the only secret on the stream is the desk's own engine
//! session, sent as on every other read.

pub use flinttrade_desk_core::live::*;

use std::collections::BTreeSet;
use std::sync::mpsc;
use std::time::Duration;

use flinttrade_core::ist::IstDateTime;
use flinttrade_store::notices::Category;
use flinttrade_view::words::prices as w;
use gpui_kit::{App, Context, Entity, Subscription, Task};

use crate::{
    engine::{EngineLink, Reader, client::PastRead, now_ist},
    instrument::{Instrument, LinkBus},
    logbook,
    market::Market,
    notices::{self, Event as Notice, Tone},
    practice::PracticeDesk,
    watchlist::WatchStore,
};
use book::Shown;
use history::{Answered, Asks, candles_of};
use prices::LivePrices;
use source::{Control, Ended, Event, Pilot, Stage, Wake};

/// How often candles are closed and the top bar's staleness looked at
/// while the prices run.
const SWEEP: Duration = Duration::from_secs(5);

/// The least time between two batches of prices: one frame at 60 a second.
const FRAME: Duration = Duration::from_millis(16);

/// The live prices, one per desk.
pub struct LiveFeed {
    practice: Entity<PracticeDesk>,
    engine: Entity<EngineLink>,
    market: Entity<Market>,
    watch: Entity<WatchStore>,
    links: Entity<LinkBus>,
    running: Option<Running>,
    /// The engine session (by its generation) whose prices ended by itself:
    /// not started again for it, so a refusal does not repeat every poll.
    ended_for: Option<u64>,
    /// The instruments last sent to the thread.
    sent: Shown,
    /// The past candles asked for.
    asks: Asks,
    /// The past candles being read: one read at a time.
    reading: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

struct Running {
    control: mpsc::Sender<Control>,
    _events: Task<()>,
    _sweep: Task<()>,
}

impl LiveFeed {
    /// Follows Practice, the engine session, the watchlists and the link
    /// colours.
    pub fn new(
        practice: Entity<PracticeDesk>,
        engine: Entity<EngineLink>,
        market: Entity<Market>,
        watch: Entity<WatchStore>,
        links: Entity<LinkBus>,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let subs = vec![
            cx.observe(&practice, |this, _, cx| this.follow(cx)),
            cx.observe(&engine, |this, _, cx| this.follow(cx)),
            cx.observe(&watch, |this, _, cx| this.rewatch(cx)),
            cx.observe(&links, |this, _, cx| this.rewatch(cx)),
        ];
        Self {
            practice,
            engine,
            market,
            watch,
            links,
            running: None,
            ended_for: None,
            sent: Shown::default(),
            asks: Asks::default(),
            reading: None,
            _subs: subs,
        }
    }

    /// The instruments the desk shows ([`desk_shows`]).
    fn shown(&self, cx: &App) -> Shown {
        let watched = self
            .watch
            .read(cx)
            .lists
            .lists
            .iter()
            .flat_map(|list| list.items.iter().copied());
        desk_shows(watched, self.links.read(cx))
    }

    /// Starts in Practice or Live, stops while no mode is in effect.
    fn follow(&mut self, cx: &mut Context<'_, Self>) {
        let in_mode = self.practice.read(cx).mode().is_some();
        let reader = self.engine.read(cx).reader();
        if !in_mode {
            self.ended_for = None;
        }
        match (in_mode, reader, self.running.is_some()) {
            (true, Some(reader), false) if self.ended_for != Some(reader.generation) => {
                self.start(reader, cx);
            }
            (false, _, true) | (_, None, true) => self.stop(cx),
            _ => {}
        }
    }

    fn rewatch(&mut self, cx: &mut Context<'_, Self>) {
        self.read_past(cx);
        let shown = self.shown(cx);
        if shown == self.sent {
            return;
        }
        if let Some(running) = &self.running {
            let _ = running.control.send(Control::Watch(shown.clone()));
        }
        self.sent = shown;
    }

    /// Reads the next past candles the charts want, while the prices run.
    fn read_past(&mut self, cx: &mut Context<'_, Self>) {
        if self.running.is_none() || self.reading.is_some() {
            return;
        }
        let links = self.links.read(cx);
        let charts: Vec<Instrument> = links.charted.all().chain(links.history.all()).collect();
        let shown: Vec<_> = match self.market.read(cx).live.book() {
            Some(book) => charts.iter().filter_map(|i| book.id(*i).cloned()).collect(),
            None => return,
        };
        let Some(ask) = self.asks.due(&shown, now_ist()) else {
            return;
        };
        let Some(reader) = self.engine.read(cx).reader() else {
            return;
        };
        let read = cx.background_executor().spawn({
            let ask = ask.clone();
            async move {
                let id = ask.id.to_string();
                let code = ask.length.code();
                reader
                    .client
                    .price_history(&reader.session, &id, code, ask.from, ask.to)
                    .map(|read| match read {
                        PastRead::Read(history) => (Answered::Read, candles_of(&history)),
                        PastRead::Later => (Answered::Later, Vec::new()),
                        PastRead::Never => (Answered::Never, Vec::new()),
                    })
            }
        });
        self.reading = Some(cx.spawn(async move |this, cx| {
            let (answered, candles) = read.await.unwrap_or((Answered::Later, Vec::new()));
            let _ = this.update(cx, |this, cx| {
                this.reading = None;
                this.asks.answered(&ask, answered, now_ist());
                this.market.update(cx, |m, cx| {
                    m.live.take_past(&ask.id, ask.length, candles);
                    cx.notify();
                });
                this.read_past(cx);
            });
        }));
    }

    fn start(&mut self, reader: Reader, cx: &mut Context<'_, Self>) {
        let shown = self.shown(cx);
        self.sent = shown.clone();
        let generation = reader.generation;
        let (control, orders) = mpsc::channel();
        let (events, arrivals) = async_channel::bounded::<Event>(1024);
        let spawned = std::thread::Builder::new()
            .name("flinttrade-prices".to_owned())
            .spawn(move || {
                let mut pilot = ThreadPilot { orders, events };
                source::run(EngineReads { reader }, shown, &mut pilot);
            });
        if spawned.is_err() {
            logbook::note("prices: could not start the prices thread");
            return;
        }
        logbook::note("prices: started");
        let market = self.market.clone();
        let events_task = cx.spawn(async move |this, cx| {
            let mut held = None;
            while let Some(first) = match held.take() {
                Some(event) => Some(event),
                None => arrivals.recv().await.ok(),
            } {
                let (batch, rest) = source::together(first, || arrivals.try_recv().ok());
                held = rest;
                // One update, so the widgets draw once for all of it.
                let applied = this.update(cx, |this, cx| {
                    for event in batch {
                        this.take(event, &market, cx);
                    }
                });
                if applied.is_err() {
                    break;
                }
                // What comes meanwhile goes together.
                cx.background_executor().timer(FRAME).await;
            }
            let _ = this.update(cx, |this, cx| {
                // The thread ended by itself: a fresh start needs Practice
                // to be chosen again or a new engine session.
                if this.running.take().is_some() {
                    this.ended_for = Some(generation);
                }
                cx.notify();
            });
        });
        let market = self.market.downgrade();
        let sweep = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(SWEEP).await;
                let swept = market.update(cx, |m, cx| {
                    m.live.close_through(now_ist());
                    cx.notify();
                });
                let read = this.update(cx, |this, cx| this.read_past(cx));
                if swept.is_err() || read.is_err() {
                    break;
                }
            }
        });
        self.running = Some(Running {
            control,
            _events: events_task,
            _sweep: sweep,
        });
        cx.notify();
    }

    /// Closes the stream, ends the thread and clears the live market.
    pub fn stop(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(running) = self.running.take() {
            let _ = running.control.send(Control::Stop);
            logbook::note("prices: stopped");
        }
        self.asks = Asks::default();
        self.reading = None;
        // The day's first open interest figures are kept in memory, so a
        // lock or a pause does not restart the count of the change in open
        // interest; everything else is cleared.
        self.market.update(cx, |m, cx| {
            let baselines = m.live.take_oi_baselines();
            m.live = LivePrices::default();
            m.live.restore_oi_baselines(baselines);
            cx.notify();
        });
        cx.notify();
    }

    fn take(&mut self, event: Event, market: &Entity<Market>, cx: &mut Context<'_, Self>) {
        if self.running.is_none() {
            return;
        }
        let before = market.read(cx).live.stage();
        let had_prices = market.read(cx).live.has_prices();
        match event {
            Event::Book(book) => {
                market.update(cx, |m, _| m.live.set_book(book));
                self.read_past(cx);
            }
            Event::Quote(quote, at) => market.update(cx, |m, _| m.live.apply(&quote, at)),
            Event::Market(state) => market.update(cx, |m, _| m.live.set_market(&state)),
            Event::Stage(stage) => {
                market.update(cx, |m, _| m.live.set_stage(stage));
                if stage == Stage::Streaming && before != Some(Stage::Streaming) {
                    self.asks.stream_started(now_ist());
                    self.read_past(cx);
                }
                if let Some(notice) = stage_notice(before, stage) {
                    notices::announce(&notice, None, cx);
                }
            }
            Event::Ended(why) => {
                market.update(cx, |m, _| m.live.set_ended());
                logbook::note(&format!("prices: ended ({why:?})"));
                if let Some(notice) = ended_notice(why) {
                    notices::announce(&notice, None, cx);
                }
            }
        }
        if !had_prices && market.read(cx).live.has_prices() {
            notices::announce(
                &Notice::new(Category::System, Tone::Info, w::STARTED, w::STARTED_DETAIL),
                None,
                cx,
            );
        }
        market.update(cx, |_, cx| cx.notify());
    }
}

/// The instruments the desk shows: the future, the `watched` watchlist
/// symbols, what each link colour follows, what each chart shows (so a
/// chart that is not linked gets its own pick's prices too) and is compared
/// with, the calls and puts the option chains and the open interest widgets
/// show and what each depth widget shows. The charts', the depth widgets' and the chains' instruments are noted apart
/// as well: they are streamed first, the depth widgets' with five levels
/// and the chains' with their Greeks.
#[must_use]
pub fn desk_shows(watched: impl IntoIterator<Item = Instrument>, links: &LinkBus) -> Shown {
    let charts: BTreeSet<Instrument> = links.charted.all().collect();
    let depth = links.depths.all();
    let chains = links.chains.all();
    let mut all = BTreeSet::from([Instrument::NIFTY_FUT]);
    all.extend(watched);
    all.extend(links.links.all());
    all.extend(charts.iter().copied());
    all.extend(links.history.all());
    all.extend(depth.iter().copied());
    all.extend(chains.iter().copied());
    // A chain names its future too, so that its contracts are read before
    // any strike is known.
    let greeks = chains
        .into_iter()
        .filter(|instrument| instrument.as_option().is_some())
        .collect();
    Shown {
        charts,
        depth,
        greeks,
        all,
    }
}

/// The notice when the prices move from `before` to `stage`, if one is due.
#[must_use]
pub fn stage_notice(before: Option<Stage>, stage: Stage) -> Option<Notice> {
    if before == Some(stage) {
        return None;
    }
    let (tone, detail) = match stage {
        Stage::OtherBrokerOnly => (Tone::Warning, w::NO_PRICES_BROKER),
        Stage::NoBroker => (Tone::Warning, w::NO_BROKER),
        Stage::Retrying if before == Some(Stage::Streaming) => (Tone::Warning, w::RECONNECTING),
        Stage::Closed if before == Some(Stage::Streaming) => (Tone::Info, w::MARKET_CLOSED),
        _ => return None,
    };
    Some(Notice::new(Category::System, tone, w::STOPPED, detail))
}

/// The notice when the prices end by themselves, if one is due. An engine
/// that went away, or a desk session that ended, ends Practice, which has
/// its own notice.
#[must_use]
pub fn ended_notice(why: Ended) -> Option<Notice> {
    let detail = match why {
        Ended::SignInAgain => w::SIGN_IN_AGAIN,
        Ended::NotAllowed => w::ENGINE_REFUSED,
        Ended::EngineGone => return None,
    };
    Some(Notice::new(
        Category::System,
        Tone::Warning,
        w::STOPPED,
        detail,
    ))
}

/// The prices thread's side of the two channels.
struct ThreadPilot {
    orders: mpsc::Receiver<Control>,
    events: async_channel::Sender<Event>,
}

impl Pilot for ThreadPilot {
    fn now(&self) -> IstDateTime {
        now_ist()
    }

    fn wait(&mut self, wait: Duration) -> Wake {
        if self.events.is_closed() {
            return Wake::Gone;
        }
        match self.orders.recv_timeout(wait) {
            Ok(order) => Wake::Control(order),
            Err(mpsc::RecvTimeoutError::Timeout) => Wake::Timeout,
            Err(mpsc::RecvTimeoutError::Disconnected) => Wake::Gone,
        }
    }

    fn poll(&mut self) -> Option<Control> {
        match self.orders.try_recv() {
            Ok(order) => Some(order),
            Err(mpsc::TryRecvError::Empty) => None,
            // The desk dropped its side: stop.
            Err(mpsc::TryRecvError::Disconnected) => Some(Control::Stop),
        }
    }

    fn emit(&mut self, event: Event) {
        if matches!(event, Event::Quote(..)) {
            // A full queue means the UI is far behind: a quote may be
            // dropped rather than the thread held up.
            let _ = self.events.try_send(event);
        } else {
            let _ = self.events.send_blocking(event);
        }
    }
}

#[cfg(test)]
mod tests;
