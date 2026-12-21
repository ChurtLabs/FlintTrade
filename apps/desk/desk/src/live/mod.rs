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
//! While the desk is in Practice ([`crate::practice`]), [`LiveFeed`] runs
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
//! When Practice ends, the engine session ends or the desk locks, the
//! stream is closed and the live market cleared. Nothing here places,
//! changes or cancels an order, and nothing here holds a broker
//! credential: the only secret on the stream is the desk's own engine
//! session, sent as on every other read.

pub mod baseline;
pub mod book;
pub mod prices;
pub mod source;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::mpsc;
use std::time::Duration;

use flinttrade_core::ist::IstDateTime;
use flinttrade_feed::model::{Detail, InstrumentId};
use flinttrade_store::notices::Category;
use flinttrade_view::engine::{PriceEvent, PriceInstruments, VaultAccount, VaultAccounts};
use flinttrade_view::words::prices as w;
use gpui_kit::{App, Context, Entity, Subscription, Task};

use crate::{
    engine::{
        EngineLink, Reader,
        client::{BrokerRead, LinkError, Part},
        now_ist,
        stream::{EventStream, Next},
    },
    instrument::{Instrument, LinkBus},
    logbook,
    market::Market,
    notices::{self, Event as Notice, Tone},
    practice::PracticeDesk,
    watchlist::WatchStore,
};
use book::Shown;
use prices::LivePrices;
use source::{
    Account, Accounts, Control, Ended, EngineFailure, EngineSide, Event, Incoming, Pilot,
    PriceStream, Stage, Wake,
};

/// The broker whose prices the desk reads. Only Upstox for now.
pub const ADAPTER: &str = "upstox";
/// The index the desk follows.
pub const UNDERLYING: &str = "NIFTY";
/// How often candles are closed and the top bar's staleness looked at
/// while the prices run.
const SWEEP: Duration = Duration::from_secs(5);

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

    /// Starts in Practice, stops outside it.
    fn follow(&mut self, cx: &mut Context<'_, Self>) {
        let in_practice = self.practice.read(cx).in_practice();
        let reader = self.engine.read(cx).reader();
        if !in_practice {
            self.ended_for = None;
        }
        match (in_practice, reader, self.running.is_some()) {
            (true, Some(reader), false) if self.ended_for != Some(reader.generation) => {
                self.start(reader, cx);
            }
            (false, _, true) | (_, None, true) => self.stop(cx),
            _ => {}
        }
    }

    fn rewatch(&mut self, cx: &mut Context<'_, Self>) {
        let shown = self.shown(cx);
        if shown == self.sent {
            return;
        }
        if let Some(running) = &self.running {
            let _ = running.control.send(Control::Watch(shown.clone()));
        }
        self.sent = shown;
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
            while let Ok(event) = arrivals.recv().await {
                let applied = this.update(cx, |this, cx| this.take(event, &market, cx));
                if applied.is_err() {
                    break;
                }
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
        let sweep = cx.spawn(async move |_, cx| {
            loop {
                cx.background_executor().timer(SWEEP).await;
                let swept = market.update(cx, |m, cx| {
                    m.live.close_through(now_ist());
                    cx.notify();
                });
                if swept.is_err() {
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
            Event::Book(book) => market.update(cx, |m, _| m.live.set_book(book)),
            Event::Quote(quote, at) => market.update(cx, |m, _| m.live.apply(&quote, at)),
            Event::Market(state) => market.update(cx, |m, _| m.live.set_market(&state)),
            Event::Stage(stage) => {
                market.update(cx, |m, _| m.live.set_stage(stage));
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
/// chart that is not linked gets its own pick's prices too), the calls and
/// puts the option chains and the open interest widgets show and what each
/// depth widget shows. The
/// charts', the depth widgets' and the chains' instruments are noted apart
/// as well: they are streamed first, the depth widgets' with five levels
/// and the chains' with their Greeks.
#[must_use]
pub fn desk_shows(watched: impl IntoIterator<Item = Instrument>, links: &LinkBus) -> Shown {
    let charts: BTreeSet<Instrument> = links.charted.all().collect();
    let depth = links.depths.all();
    let greeks = links.chains.all();
    let mut all = BTreeSet::from([Instrument::Future]);
    all.extend(watched);
    all.extend(links.links.all());
    all.extend(charts.iter().copied());
    all.extend(depth.iter().copied());
    all.extend(greeks.iter().copied());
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
        Stage::OtherBrokerOnly => (Tone::Warning, w::UPSTOX_ONLY),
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

/// What the engine's broker accounts say about live prices: the primary
/// Upstox account with a session first, then any Upstox account with one.
#[must_use]
pub fn pick_account(accounts: &VaultAccounts, now: IstDateTime) -> Accounts {
    let now_unix = now.unix_millis().div_euclid(1000);
    // The engine writes the end in Unix seconds, often with a fraction.
    let ends_later = |at: &serde_json::Number| {
        at.as_i64().map_or_else(
            || at.as_f64().is_none_or(|at| at > now_unix as f64),
            |at| at > now_unix,
        )
    };
    let live = |a: &VaultAccount| {
        a.has_session == Some(true)
            && a.needs_relogin != Some(true)
            && a.expires_at.as_ref().is_none_or(ends_later)
    };
    let upstox: Vec<&VaultAccount> = accounts
        .accounts
        .iter()
        .filter(|a| a.adapter_id == ADAPTER)
        .collect();
    let mut signed_in: Vec<&VaultAccount> = upstox.iter().copied().filter(|a| live(a)).collect();
    signed_in.sort_by_key(|a| !a.is_primary);
    if let Some(account) = signed_in.first() {
        return Accounts::Upstox(Account {
            adapter: account.adapter_id.clone(),
            account: account.account_id.clone(),
            session: account.expires_at.as_ref().map(ToString::to_string),
        });
    }
    if !upstox.is_empty() {
        return Accounts::UpstoxSignedOut;
    }
    if accounts.accounts.iter().any(live) {
        Accounts::OtherBrokerOnly
    } else {
        Accounts::NoBroker
    }
}

/// The engine's reads, with the desk's session.
struct EngineReads {
    reader: Reader,
}

fn link_failure(error: &LinkError) -> EngineFailure {
    match error {
        LinkError::SessionEnded | LinkError::NotRunning => EngineFailure::Gone,
        LinkError::Unreadable(why) => {
            logbook::note(&format!("prices: {why}"));
            EngineFailure::Failed
        }
    }
}

/// The engine's price stream, read event by event.
struct EngineStream {
    events: EventStream,
}

impl PriceStream for EngineStream {
    fn next(&mut self, wait: Duration) -> Incoming {
        match self.events.next(wait) {
            Next::Data(data) => match PriceEvent::read(&data) {
                Ok(event) => Incoming::event(event),
                Err(e) => {
                    // Its kind and place only: serde's message could quote
                    // the event.
                    logbook::note(&format!(
                        "prices: an event could not be read (line {}, column {})",
                        e.line(),
                        e.column()
                    ));
                    Incoming::Quiet
                }
            },
            Next::Quiet => Incoming::Quiet,
            Next::Ended => Incoming::Closed,
            Next::Broken(why) => {
                logbook::note(&format!("prices: the stream broke ({why})"));
                Incoming::Failed
            }
        }
    }
}

impl EngineSide for EngineReads {
    type Stream = EngineStream;

    fn accounts(&mut self) -> Result<Accounts, EngineFailure> {
        let Reader {
            client, session, ..
        } = &self.reader;
        match client
            .broker_accounts(session)
            .map_err(|e| link_failure(&e))?
        {
            Part::Read(accounts) => Ok(pick_account(&accounts, now_ist())),
            Part::NotAllowed => Err(EngineFailure::NotAllowed),
            Part::NotOpen => Err(EngineFailure::Unavailable),
        }
    }

    fn instruments(&mut self, account: &Account) -> Result<PriceInstruments, EngineFailure> {
        let Reader {
            client, session, ..
        } = &self.reader;
        match client
            .price_instruments(session, &account.adapter, &account.account, UNDERLYING)
            .map_err(|e| link_failure(&e))?
        {
            BrokerRead::Read(read) => Ok(read),
            BrokerRead::NotAllowed => Err(EngineFailure::NotAllowed),
            BrokerRead::Unavailable => Err(EngineFailure::Unavailable),
        }
    }

    fn open(
        &mut self,
        account: &Account,
        instruments: &BTreeMap<InstrumentId, Detail>,
    ) -> Result<EngineStream, EngineFailure> {
        let Reader {
            client, session, ..
        } = &self.reader;
        let lists = StreamLists::of(instruments);
        match client
            .price_stream(
                session,
                &account.adapter,
                &account.account,
                &lists.all(),
                &lists.greeks(),
                &lists.depth(),
            )
            .map_err(|e| link_failure(&e))?
        {
            BrokerRead::Read(events) => Ok(EngineStream { events }),
            BrokerRead::NotAllowed => Err(EngineFailure::NotAllowed),
            BrokerRead::Unavailable => Err(EngineFailure::Unavailable),
        }
    }
}

/// The instruments of one stream as the engine's query names them: every
/// one, and those raised to the Greeks or to five levels.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StreamLists {
    all: Vec<String>,
    greeks: Vec<String>,
    depth: Vec<String>,
}

impl StreamLists {
    /// The lists for `instruments`, each at its detail.
    #[must_use]
    pub fn of(instruments: &BTreeMap<InstrumentId, Detail>) -> Self {
        let mut lists = Self::default();
        for (id, detail) in instruments {
            let id = id.to_string();
            match detail {
                Detail::Last => {}
                Detail::Greeks => lists.greeks.push(id.clone()),
                Detail::Depth => lists.depth.push(id.clone()),
            }
            lists.all.push(id);
        }
        lists
    }

    /// Every instrument.
    #[must_use]
    pub fn all(&self) -> Vec<&str> {
        self.all.iter().map(String::as_str).collect()
    }

    /// Those wanted with their Greeks.
    #[must_use]
    pub fn greeks(&self) -> Vec<&str> {
        self.greeks.iter().map(String::as_str).collect()
    }

    /// Those wanted with five levels.
    #[must_use]
    pub fn depth(&self) -> Vec<&str> {
        self.depth.iter().map(String::as_str).collect()
    }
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
