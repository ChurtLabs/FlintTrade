//! The exchanges' holidays and special sessions for the year, from Upstox.
//!
//! Upstox's `GET /v2/market/holidays` lists the current year's dates and the
//! exchanges closed or open on each. It is read when the host starts, every
//! six hours, and as soon as a new year begins. An answer that does not read
//! whole, is empty or is another year's is refused. A list that cannot be
//! read again lasts a day; after that nothing is known, and what depends on
//! it counts the market as shut.
//!
//! The list goes to three places: the engine's market calendar
//! ([`crate::engine::calendar`]), the live feed, which opens for a special
//! session it announces ([`PriceService::set_announced`]), and the
//! workspace, which keeps each version with the day it was read
//! ([`flinttrade_store::calendars`]).
//!
//! Upstox's SDK describes the call as open to anyone and its pages show it
//! with a token. It is sent without one, as the Python backend sends it.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::{Arc, PoisonError, RwLock};
use std::time::Duration;

use flinttrade_core::ist::IstDateTime;
use flinttrade_core::session::payload::{
    holiday_dates, is_authoritative, normalise, scheduler_days,
};
use flinttrade_core::session::{Calendar, SpecialSession, Venue, announced_sessions};
use flinttrade_store::calendars::Calendars;
use http::StatusCode;
use serde_json::Value;
use time::Date;
use time::format_description::well_known::Iso8601;
use tokio::sync::watch;

use crate::prices::PriceService;
use crate::prices::hub::Clock;

const PATH: &str = "/v2/market/holidays";
/// How often the list is read again.
const REFRESH: time::Duration = time::Duration::hours(6);
/// How soon a list that could not be read is tried again.
const RETRY: time::Duration = time::Duration::minutes(5);
/// How long a list lasts without being read again.
const LASTS: time::Duration = time::Duration::days(1);
/// How often the clock is looked at. The time is compared, not counted, so a
/// computer that slept reads the list as soon as it wakes.
pub(crate) const LOOK: Duration = Duration::from_secs(30);
/// How long one ask may take.
const CALL_LIMIT: Duration = Duration::from_secs(30);
/// The most bytes read of an answer.
const ANSWER_LIMIT: usize = 1 << 20;

#[derive(Debug)]
struct Held {
    read_at: IstDateTime,
    year: i32,
    list: Value,
}

/// The year's list; see the module docs.
pub struct Holidays {
    url: String,
    http: reqwest::Client,
    clock: Arc<dyn Clock>,
    kept: Calendars,
    held: RwLock<Option<Held>>,
    read: watch::Sender<()>,
}

impl std::fmt::Debug for Holidays {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Holidays").finish_non_exhaustive()
    }
}

impl Holidays {
    /// The list served under `base`, each version kept in the workspace at
    /// `workspace`. Nothing is read yet.
    ///
    /// # Errors
    ///
    /// When the secure connection cannot be set up on this computer.
    pub fn new(base: &str, clock: Arc<dyn Clock>, workspace: &Path) -> anyhow::Result<Self> {
        Ok(Self {
            url: format!("{}{PATH}", base.trim_end_matches('/')),
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(CALL_LIMIT)
                .build()?,
            clock,
            kept: Calendars::of_workspace(workspace),
            held: RwLock::default(),
            read: watch::Sender::new(()),
        })
    }

    /// The dates of `year` that `exchange` does not trade at all; `None`
    /// when no list for that year is held.
    #[must_use]
    pub fn days(&self, exchange: &str, year: i32) -> Option<BTreeSet<Date>> {
        let held = self.held.read().unwrap_or_else(PoisonError::into_inner);
        let held = held.as_ref().filter(|held| {
            held.year == year && self.clock.now().as_offset() - held.read_at.as_offset() < LASTS
        })?;
        let days = holiday_dates(&held.list, exchange)
            .ok()?
            .iter()
            .map(|day| Date::parse(day, &Iso8601::DATE).ok())
            .collect::<Option<BTreeSet<Date>>>()?;
        // The list can run into the next year's first days.
        Some(days.into_iter().filter(|day| day.year() == year).collect())
    }

    /// Wakes when a list has been read.
    #[must_use]
    pub fn when_read(&self) -> watch::Receiver<()> {
        self.read.subscribe()
    }

    async fn ask(&self) -> Option<Vec<u8>> {
        let request = self
            .http
            .get(&self.url)
            .header(http::header::ACCEPT, "application/json");
        let mut response = request.send().await.ok()?;
        if response.status() != StatusCode::OK {
            return None;
        }
        let mut answer = Vec::new();
        while let Some(chunk) = response.chunk().await.ok()? {
            if answer.len() + chunk.len() > ANSWER_LIMIT {
                return None;
            }
            answer.extend_from_slice(&chunk);
        }
        Some(answer)
    }

    /// Reads the list once. `false` when it was not taken; the one held
    /// then stays until it is a day old.
    pub async fn refresh(&self) -> bool {
        let read_at = self.clock.now();
        let year = read_at.date().year();
        let Some(answer) = self.ask().await else {
            return false;
        };
        let Some(list) = serde_json::from_slice::<Value>(&answer)
            .ok()
            .filter(|list| matches!(is_authoritative(list, Some(year.into())), Ok(true)))
        else {
            return false;
        };
        let kept = self.kept.clone();
        let day = read_at.date();
        let saved = tokio::task::spawn_blocking(move || kept.save(day, &answer)).await;
        if !matches!(saved, Ok(Ok(_))) {
            eprintln!("flinttrade-host: the holiday list could not be kept on disk");
        }
        *self.held.write().unwrap_or_else(PoisonError::into_inner) = Some(Held {
            read_at,
            year,
            list,
        });
        self.read.send_replace(());
        true
    }

    /// Reads the list whenever it is due and tells `prices` the special
    /// sessions it announces, forever.
    pub async fn keep_loaded(self: Arc<Self>, prices: Arc<PriceService>) {
        let mut due = self.clock.now().as_offset();
        let mut year = None;
        let mut failing = false;
        loop {
            let now = self.clock.now();
            if now.as_offset() >= due || year.is_some_and(|year| year != now.date().year()) {
                let read = self.refresh().await;
                if read {
                    year = Some(now.date().year());
                    prices.set_announced(&self.announced());
                } else if !failing {
                    eprintln!("flinttrade-host: the exchanges' holiday list could not be read");
                }
                failing = !read;
                due = now.as_offset() + if read { REFRESH } else { RETRY };
            }
            tokio::time::sleep(LOOK).await;
        }
    }

    /// The calendar of `venue` on `exchange` for `year`: its whole holidays
    /// and its announced sessions. `None` when no list for that year is held.
    #[must_use]
    pub fn calendar(&self, exchange: &str, venue: Venue, year: i32) -> Option<Calendar> {
        let mut calendar = Calendar::default();
        for day in self.days(exchange, year)? {
            calendar.add_holiday(day);
        }
        for session in self.announced_for(venue) {
            calendar.add_special(session);
        }
        Some(calendar)
    }

    /// The sessions the list announces for `venue`.
    #[must_use]
    pub fn announced_for(&self, venue: Venue) -> Vec<SpecialSession> {
        let mut sessions = self.announced();
        sessions.retain(|session| session.applies_to(venue));
        sessions
    }

    fn announced(&self) -> Vec<SpecialSession> {
        let held = self.held.read().unwrap_or_else(PoisonError::into_inner);
        held.as_ref()
            .and_then(|held| scheduler_days(&normalise(&held.list).ok()?).ok())
            .map(|days| announced_sessions(&days))
            .unwrap_or_default()
    }
}
