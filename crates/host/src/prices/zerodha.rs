//! Zerodha's prices, through the ticker of its official SDK.
//!
//! Every instrument is streamed in Kite's `full` mode, whatever detail is
//! wanted: only that says when the last trade was, and a price of unknown age
//! fills no Practice order. Kite gives no Greeks.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use flinttrade_core::codes::Exchange;
use flinttrade_core::ist::IstDateTime;
use flinttrade_feed::model::{DepthLevel, Detail, InstrumentId, Quote};
use flinttrade_feed::price;
use kiteconnect::ticker::DepthEntry;
use kiteconnect::{AccessToken, CloseReason, KiteConnect, Mode, Tick, TickerEvent, TickerEvents};
use reqwest::Url;
use tokio::sync::watch;
use tokio::time::{Instant, interval_at};

use super::hub::Clock;
use super::keys::FeedNames;
use super::socket::Fresh;
use super::source::{EventSink, FeedConnection, FeedConnector, SourceEvent, Unfit, Wants};
use crate::link::FeedCredential;

/// The most instruments Kite streams on one connection.
const MOST: usize = 3_000;
/// How often an instrument with no name yet is looked up again.
const LOOK_AGAIN: Duration = Duration::from_secs(3);

/// Kite's ticker.
pub struct ZerodhaFeed {
    names: FeedNames,
    clock: Arc<dyn Clock>,
    /// Another address than Kite's own.
    address: Option<Url>,
}

impl ZerodhaFeed {
    /// At Kite's own address, naming instruments by `names`.
    #[must_use]
    pub fn new(names: FeedNames, clock: Arc<dyn Clock>) -> Self {
        Self {
            names,
            clock,
            address: None,
        }
    }

    /// At `address` instead.
    #[must_use]
    pub fn at(mut self, address: Url) -> Self {
        self.address = Some(address);
        self
    }
}

struct Connection {
    wants: watch::Sender<Wants>,
    stop: watch::Sender<bool>,
}

impl FeedConnection for Connection {
    fn hold(&self, wants: &Wants) -> Vec<InstrumentId> {
        let before = self.wants.send_replace(wants.clone());
        before
            .into_keys()
            .filter(|instrument| !wants.contains_key(instrument))
            .collect()
    }

    fn close(&self) {
        let _ = self.stop.send(true);
    }
}

impl FeedConnector for ZerodhaFeed {
    fn fits(&self, wants: &Wants) -> Result<(), Unfit> {
        let served = |exchange| {
            matches!(
                exchange,
                Exchange::Nse
                    | Exchange::Bse
                    | Exchange::Nfo
                    | Exchange::Bfo
                    | Exchange::Mcx
                    | Exchange::Cds
                    | Exchange::Bcd
                    | Exchange::NseIndex
                    | Exchange::BseIndex
            )
        };
        match wants.keys().find(|id| !served(id.exchange())) {
            Some(other) => Err(Unfit::Unsupported(other.clone())),
            None if wants.len() > MOST => Err(Unfit::OverLimit),
            None => Ok(()),
        }
    }

    fn gives_greeks(&self) -> bool {
        false
    }

    fn open(&self, credential: &FeedCredential, sink: EventSink) -> Box<dyn FeedConnection> {
        let (wants, wanted) = watch::channel(Wants::new());
        let (stop, mut stopped) = watch::channel(false);
        // The app's key and its token are kept as one, joined by a `:`.
        let client = credential
            .token
            .expose()
            .split_once(':')
            .and_then(|(key, token)| {
                let token = AccessToken::new(token).ok()?;
                KiteConnect::builder(key).access_token(token).build().ok()
            });
        let Some(client) = client else {
            sink.send(SourceEvent::Rejected);
            return Box::new(Connection { wants, stop });
        };
        let mut ticker = client.ticker();
        if let Some(address) = &self.address {
            ticker = ticker.url(address.clone());
        }
        let Ok((ticker, events)) = ticker.spawn() else {
            sink.send(SourceEvent::Stopped);
            return Box::new(Connection { wants, stop });
        };
        let line = Line {
            names: Arc::clone(&self.names),
            clock: Arc::clone(&self.clock),
            ticker: ticker.clone(),
            sink,
            held: HashMap::new(),
            fresh: Fresh::default(),
            unnamed: false,
        };
        tokio::spawn(async move {
            tokio::select! {
                _ = stopped.wait_for(|stopped| *stopped) => {}
                () = line.keep(wanted, events) => {}
            }
            ticker.close();
        });
        Box::new(Connection { wants, stop })
    }
}

struct Line {
    names: FeedNames,
    clock: Arc<dyn Clock>,
    ticker: kiteconnect::KiteTicker,
    sink: EventSink,
    /// What is streamed, by Kite's tokens.
    held: HashMap<u32, (InstrumentId, Detail)>,
    fresh: Fresh,
    unnamed: bool,
}

impl Line {
    async fn keep(mut self, mut wanted: watch::Receiver<Wants>, mut events: TickerEvents) {
        let mut look = interval_at(Instant::now() + LOOK_AGAIN, LOOK_AGAIN);
        loop {
            tokio::select! {
                changed = wanted.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    self.ask(&wanted.borrow_and_update().clone());
                }
                _ = look.tick(), if self.unnamed => self.ask(&wanted.borrow().clone()),
                event = events.recv() => match event {
                    Some(event) => {
                        if !self.hears(event) {
                            return;
                        }
                    }
                    None => return self.sink.send(SourceEvent::Stopped),
                }
            }
        }
    }

    /// Streams `wants`, each by the name known for it now.
    fn ask(&mut self, wants: &Wants) {
        let now = self.clock.now();
        let before = std::mem::take(&mut self.held);
        self.unnamed = false;
        for (instrument, detail) in wants {
            let token = (self.names)(instrument, now).and_then(|name| name.parse().ok());
            match token {
                Some(token) => {
                    self.held.insert(token, (instrument.clone(), *detail));
                }
                None => self.unnamed = true,
            }
        }
        for (token, (instrument, _)) in &before {
            if !self.held.contains_key(token) {
                self.fresh.forget(instrument);
            }
        }
        if before.len() == self.held.len()
            && before.keys().all(|token| self.held.contains_key(token))
        {
            return;
        }
        let all = self.held.keys().map(|token| (*token, Mode::Full)).collect();
        let _ = self.ticker.set_subscriptions(all);
    }

    /// Passes one event on; false once the ticker is done.
    fn hears(&mut self, event: TickerEvent) -> bool {
        match event {
            TickerEvent::Connected => self.sink.send(SourceEvent::Open),
            TickerEvent::Ticks(ticks) => {
                let quotes = ticks
                    .iter()
                    .filter_map(|tick| {
                        let (instrument, detail) = self.held.get(&tick.instrument_token)?;
                        Some(quote(tick, instrument, *detail))
                    })
                    .collect();
                for frame in self.fresh.frames(quotes) {
                    self.sink.send(SourceEvent::Frame(Box::new(frame)));
                }
            }
            TickerEvent::Reconnecting { attempt, .. } => {
                self.sink.send(SourceEvent::Reconnecting { attempt });
            }
            TickerEvent::Closed(CloseReason::AuthRejected(_)) => {
                self.sink.send(SourceEvent::Rejected);
                return false;
            }
            TickerEvent::Closed(_) => {
                self.sink.send(SourceEvent::Stopped);
                return false;
            }
            _ => {}
        }
        true
    }
}

/// A time in whole seconds since 1970; `None` for none, which Kite sends as 0.
fn at(seconds: Option<u32>) -> Option<IstDateTime> {
    let seconds = seconds.filter(|seconds| *seconds > 0)?;
    time::OffsetDateTime::from_unix_timestamp(seconds.into())
        .ok()
        .map(IstDateTime::from_offset)
}

fn quote(tick: &Tick, instrument: &InstrumentId, detail: Detail) -> Quote {
    let trade = if tick.is_index {
        // An index does not trade: its time is when it was worked out.
        tick.exchange_time
    } else {
        tick.last_trade_time
    };
    Quote {
        instrument: instrument.clone(),
        detail: Some(detail),
        last_price: tick.last_price.and_then(price::read),
        last_quantity: tick.last_quantity.map(u64::from),
        last_traded_at: at(trade),
        previous_close: tick.close.and_then(price::read),
        volume: tick.volume,
        open_interest: tick.oi,
        greeks: None,
        depth: depth(tick),
    }
}

fn depth(tick: &Tick) -> Vec<DepthLevel> {
    let Some(depth) = &tick.depth else {
        return Vec::new();
    };
    let side = |levels: &[DepthEntry], at: usize| {
        levels.get(at).map_or((None, 0), |level| {
            (price::read(level.price), u64::from(level.quantity))
        })
    };
    (0..depth.buy.len().max(depth.sell.len()))
        .map(|level| {
            let (bid_price, bid_quantity) = side(&depth.buy, level);
            let (ask_price, ask_quantity) = side(&depth.sell, level);
            DepthLevel {
                bid_price,
                bid_quantity,
                ask_price,
                ask_quantity,
            }
        })
        .collect()
}
