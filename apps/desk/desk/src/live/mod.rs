//! Live prices from Upstox, for the chart and the watchlists.
//!
//! While the desk is in Practice ([`crate::practice`]), [`LiveFeed`] runs
//! the feed on its own thread ([`source::run`]): it finds the connected
//! Upstox account in the engine's broker accounts, reads the instrument
//! keys from the engine, asks the engine for a one-time feed address for
//! every connection, opens the WebSocket ([`socket`]), subscribes in `ltpc`
//! mode to the NIFTY index, the nearest NIFTY future and the instruments
//! the watchlists and the link colours show, and decodes each frame with
//! `flinttrade-feed`. The frames land on the UI thread in
//! [`crate::market::Market::live`] ([`prices::LivePrices`]).
//!
//! When Practice ends, the engine session ends or the desk locks, the
//! socket is closed and the live market cleared. Nothing here places,
//! changes or cancels an order, and the only secret it touches is the
//! one-time address, used once and never logged. The Upstox access token
//! never leaves the engine.

pub mod book;
pub mod prices;
pub mod socket;
pub mod source;

use std::collections::BTreeSet;
use std::sync::mpsc;
use std::time::Duration;

use flinttrade_core::ist::IstDateTime;
use flinttrade_store::notices::Category;
use flinttrade_view::engine::{FeedInstruments, VaultAccount, VaultAccounts};
use flinttrade_view::words::prices as w;
use gpui_kit::{App, Context, Entity, Subscription, Task};
use zeroize::Zeroizing;

use crate::{
    engine::{
        EngineLink, Reader,
        client::{BrokerRead, LinkError, Part},
        now_ist,
    },
    instrument::{Instrument, LinkBus},
    logbook,
    market::Market,
    notices::{self, Event as Notice, Tone},
    practice::PracticeDesk,
    watchlist::WatchStore,
};
use prices::LivePrices;
use source::{
    Account, Accounts, Control, Ended, EngineFailure, EngineSide, Event, Pilot, Stage, Wake,
};

/// The broker whose feed the desk reads. Only Upstox for now.
pub const ADAPTER: &str = "upstox";
/// The index the desk follows.
pub const UNDERLYING: &str = "NIFTY";
/// How often candles are closed and the top bar's staleness looked at
/// while the feed runs.
const SWEEP: Duration = Duration::from_secs(5);

/// The live feed, one per desk.
pub struct LiveFeed {
    practice: Entity<PracticeDesk>,
    engine: Entity<EngineLink>,
    market: Entity<Market>,
    watch: Entity<WatchStore>,
    links: Entity<LinkBus>,
    running: Option<Running>,
    /// The engine session (by its generation) whose feed ended by itself:
    /// not started again for it, so a refusal does not repeat every poll.
    ended_for: Option<u64>,
    /// The instruments last sent to the feed.
    sent: BTreeSet<Instrument>,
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
            sent: BTreeSet::new(),
            _subs: subs,
        }
    }

    /// The instruments the desk shows: the future, every fixed watchlist's
    /// symbols and what each link colour follows.
    fn shown(&self, cx: &App) -> BTreeSet<Instrument> {
        let mut shown = BTreeSet::from([Instrument::Future]);
        for list in &self.watch.read(cx).lists.lists {
            shown.extend(list.items.iter().copied());
        }
        shown.extend(self.links.read(cx).links.all());
        shown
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
            .name("flinttrade-feed".to_owned())
            .spawn(move || {
                let mut pilot = ThreadPilot { orders, events };
                source::run(EngineReads { reader }, socket::Wss, shown, &mut pilot);
            });
        if spawned.is_err() {
            logbook::note("prices: could not start the feed thread");
            return;
        }
        logbook::note("prices: feed started");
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

    /// Closes the socket, ends the thread and clears the live market.
    pub fn stop(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(running) = self.running.take() {
            let _ = running.control.send(Control::Stop);
            logbook::note("prices: feed stopped");
        }
        self.market.update(cx, |m, cx| {
            m.live = LivePrices::default();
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
            Event::Frame(frame, at) => market.update(cx, |m, _| m.live.apply(&frame, at)),
            Event::Stage(stage) => {
                market.update(cx, |m, _| m.live.set_stage(stage));
                if let Some(notice) = stage_notice(before, stage) {
                    notices::announce(&notice, None, cx);
                }
            }
            Event::Ended(why) => {
                market.update(cx, |m, _| m.live.set_ended());
                logbook::note(&format!("prices: feed ended ({why:?})"));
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

/// The notice when the feed moves from `before` to `stage`, if one is due.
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

/// The notice when the feed ends by itself, if one is due. An engine that
/// went away ends Practice, which has its own notice.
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
    let live = |a: &VaultAccount| {
        a.has_session == Some(true)
            && a.needs_relogin != Some(true)
            && a.expires_at
                .as_ref()
                .and_then(serde_json::Number::as_i64)
                .is_none_or(|at| at > now_unix)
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

impl EngineSide for EngineReads {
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

    fn instruments(&mut self, account: &Account) -> Result<FeedInstruments, EngineFailure> {
        let Reader {
            client, session, ..
        } = &self.reader;
        match client
            .feed_instruments(session, &account.adapter, &account.account, UNDERLYING)
            .map_err(|e| link_failure(&e))?
        {
            BrokerRead::Read(book) => Ok(book),
            BrokerRead::NotAllowed => Err(EngineFailure::NotAllowed),
            BrokerRead::Unavailable => Err(EngineFailure::Unavailable),
        }
    }

    fn address(&mut self, account: &Account) -> Result<Zeroizing<String>, EngineFailure> {
        let Reader {
            client, session, ..
        } = &self.reader;
        match client
            .feed_address(session, &account.adapter, &account.account)
            .map_err(|e| link_failure(&e))?
        {
            BrokerRead::Read(address) => Ok(Zeroizing::new(address.authorized_redirect_uri)),
            BrokerRead::NotAllowed => Err(EngineFailure::NotAllowed),
            BrokerRead::Unavailable => Err(EngineFailure::Unavailable),
        }
    }
}

/// The feed thread's side of the two channels.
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
        if matches!(event, Event::Frame(..)) {
            // A full queue means the UI is far behind: a frame may be
            // dropped rather than the thread held up.
            let _ = self.events.try_send(event);
        } else {
            let _ = self.events.send_blocking(event);
        }
    }
}

#[cfg(test)]
mod tests;
