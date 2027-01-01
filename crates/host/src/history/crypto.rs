//! Past candles of crypto futures and options, from Delta Exchange India's
//! public prices. No account is needed and nothing is sent that names one.
//!
//! They are asked for each time and not kept: a coin's price can have more
//! decimals than the candle store holds, and a rounded one would be wrong.
//! Delta's day is one of UTC, so its daily candle opens at 05:30 in India.

use flinttrade_core::data::bar::{Bar, check_bar};
use flinttrade_core::history::chunks::date_chunks;
use flinttrade_core::instrument::PriceSign;
use flinttrade_core::ist::IstDateTime;
use flinttrade_feed::history::Length;
use flinttrade_store::candles::Kept;
use serde_json::Value;
use time::{Date, Time};

use super::{Ask, Fault, History, PACE};
use crate::upstox::number;

/// The most days of one-minute candles in one answer.
const MINUTE_DAYS: i64 = 7;
/// Days in one ask for daily candles; Delta gives 2,000 candles at most.
const DAILY_PART: i64 = 1_000;

/// One of Delta's rows; `None` when it can't be a candle.
fn candle(row: &Value, length: Length, now: IstDateTime) -> Option<Kept> {
    let amount = |name: &str| number(row.get(name)?).map(|amount| amount.normalize());
    let opened = row.get("time")?.as_i64()?;
    let seconds = i64::from(length.interval().seconds());
    let at = |unix: i64| IstDateTime::from_unix_millis(unix.checked_mul(1_000)?);
    let end_at = at(opened.checked_add(seconds)?)?;
    let bar = Bar {
        open: amount("open")?,
        high: amount("high")?,
        low: amount("low")?,
        close: amount("close")?,
        volume: Some(amount("volume")?),
        oi: None,
    };
    check_bar(&bar, PriceSign::Positive).ok()?;
    Some(Kept {
        open_at: at(opened)?,
        end_at,
        known_at: end_at,
        fetched_at: now,
        bar,
    })
}

fn read(answer: &[u8], length: Length, now: IstDateTime) -> Option<Vec<Kept>> {
    let answer: Value = serde_json::from_slice(answer).ok()?;
    if answer.get("success")? != true {
        return None;
    }
    let rows = answer.get("result")?.as_array()?;
    rows.iter().map(|row| candle(row, length, now)).collect()
}

impl History {
    /// The finished candles of the coin contract `ask` names.
    pub(super) async fn of_crypto(&self, ask: &Ask) -> Result<Vec<Kept>, Fault> {
        let base = self.crypto.as_deref().ok_or(Fault::Unknown)?;
        let symbol = ask.instrument.token();
        let plain = |byte: u8| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte);
        if !symbol.bytes().all(plain) {
            return Err(Fault::Unknown);
        }
        let (resolution, part) = match ask.length {
            Length::Minute if (ask.to - ask.from).whole_days() >= MINUTE_DAYS => {
                return Err(Fault::Invalid);
            }
            Length::Minute => ("1m", 1),
            Length::Day => ("1d", DAILY_PART),
        };
        let midnight = |day: Date| IstDateTime::new(day, Time::MIDNIGHT).unix_millis() / 1_000;
        let now = self.clock.now();
        let mut found = Vec::new();
        for (from, to) in date_chunks(ask.from, ask.to, part).unwrap_or_default() {
            let after = to.next_day().ok_or(Fault::Unknown)?;
            let url = format!(
                "{base}/v2/history/candles?resolution={resolution}&symbol={symbol}&start={}&end={}",
                midnight(from),
                midnight(after) - 1
            );
            let answer = self.ask(&url).await;
            tokio::time::sleep(PACE).await;
            found.extend(read(&answer?, ask.length, now).ok_or(Fault::Unavailable)?);
        }
        found.retain(|candle| {
            candle.end_at <= now && (ask.from..=ask.to).contains(&candle.open_at.date())
        });
        found.sort_by_key(|candle| candle.open_at);
        found.dedup_by_key(|candle| candle.open_at);
        if found.is_empty() {
            return Err(Fault::Unknown);
        }
        Ok(found)
    }
}
