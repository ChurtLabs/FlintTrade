//! Live prices from the engine, without the GPUI model that runs them (the
//! desk's `LiveFeed`).
//!
//! - [`book`]: the engine's instruments by FlintTrade's ids, and what the
//!   desk asks to stream.
//! - [`history`]: the past candles a chart opens with.
//! - [`prices`]: the streamed quotes, candles and depth, as the widgets
//!   read them.
//! - [`source`]: the prices thread: it finds the account, reads the
//!   instruments, opens the stream and follows its status.
//! - [`baseline`]: the day's first open interest per contract.
//! - [`EngineReads`]: the thread's engine side, over the desk's engine
//!   link ([`crate::engine`]).

pub mod baseline;
pub mod book;
pub mod history;
pub mod prices;
pub mod source;

use std::collections::BTreeMap;
use std::time::Duration;

use flinttrade_core::ist::IstDateTime;
use flinttrade_feed::model::{Detail, InstrumentId};
use flinttrade_view::engine::{
    PriceEvent, PriceInstruments, PriceShares, VaultAccount, VaultAccounts,
};

use crate::underlying::Underlying;
use crate::{
    engine::{
        Reader,
        client::{BrokerRead, LinkError, Part},
        now_ist,
        stream::{EventStream, Next},
    },
    logbook,
    share::Share,
};
use source::{Account, Accounts, EngineFailure, EngineSide, Incoming, PriceStream};

/// The brokers Indian prices come from, in the order they are picked where
/// the user's first account is at none of them. Delta Exchange's are of
/// crypto alone, which is shown without an account.
pub const PRICE_BROKERS: [&str; 7] = [
    "upstox",
    "zerodha",
    "tradesmart",
    "dhan",
    "groww",
    "indmoney",
    "kotakneo",
];

/// What the engine's broker accounts say about live prices: of the accounts
/// with a session, the primary one, then by [`PRICE_BROKERS`].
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
    let place = |a: &VaultAccount| PRICE_BROKERS.iter().position(|code| *code == a.adapter_id);
    let priced: Vec<(usize, &VaultAccount)> = accounts
        .accounts
        .iter()
        .filter_map(|a| Some((place(a)?, a)))
        .collect();
    let first = priced
        .iter()
        .filter(|(_, a)| live(a))
        .min_by_key(|(place, a)| (!a.is_primary, *place));
    if let Some((_, account)) = first {
        return Accounts::Ready(Account {
            adapter: account.adapter_id.clone(),
            account: account.account_id.clone(),
            session: account.expires_at.as_ref().map(ToString::to_string),
        });
    }
    if !priced.is_empty() {
        return Accounts::SignedOut;
    }
    if accounts.accounts.iter().any(live) {
        Accounts::OtherBrokerOnly
    } else {
        Accounts::NoBroker
    }
}

/// The engine's reads, with the desk's session.
pub struct EngineReads {
    /// The desk's engine link, as another screen reads with it.
    pub reader: Reader,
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
pub struct EngineStream {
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

    fn instruments(
        &mut self,
        account: &Account,
        underlying: Underlying,
        expiry: Option<time::Date>,
    ) -> Result<PriceInstruments, EngineFailure> {
        let Reader {
            client, session, ..
        } = &self.reader;
        match client
            .price_instruments(
                session,
                &account.adapter,
                &account.account,
                underlying.as_str(),
                expiry,
            )
            .map_err(|e| link_failure(&e))?
        {
            BrokerRead::Read(read) => Ok(read),
            BrokerRead::NotAllowed => Err(EngineFailure::NotAllowed),
            BrokerRead::Unavailable => Err(EngineFailure::Unavailable),
        }
    }

    fn shares(&mut self, shares: &[Share]) -> Result<PriceShares, EngineFailure> {
        let Reader {
            client, session, ..
        } = &self.reader;
        let names: Vec<String> = shares.iter().map(Share::key).collect();
        match client
            .price_shares(session, &names)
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
/// one, and those raised to the Greeks or to depth.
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

    /// Those wanted with depth.
    #[must_use]
    pub fn depth(&self) -> Vec<&str> {
        self.depth.iter().map(String::as_str).collect()
    }
}

#[cfg(test)]
mod tests;
