//! How this computer's clock stands beside the true time.
//!
//! A computer with a wrong clock reads the market's hours, the minute of a
//! limit and the age of a price wrongly, and nothing else would say so. The
//! true time is the `Date` a large web server puts on every answer: one
//! request with nothing in it, every [`EVERY`], to a site FlintTrade already
//! gets its rules from ([`SERVICE`]). A `Date` is in whole seconds, so this
//! finds a gap of seconds, not of parts of one.
//!
//! What is not known is never a reason to hold an order: with no answer the
//! clock is "not known", and so it is from the moment the clock is changed,
//! or the computer wakes up, until the next answer.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use flinttrade_engine::ClockCheck;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc2822;

/// Asked for the time: the site the rules come from.
pub const SERVICE: &str = "https://raw.githubusercontent.com/";

/// How often it is asked.
const EVERY: Duration = Duration::from_secs(15 * 60);
/// How soon again when it did not answer.
const RETRY: Duration = Duration::from_secs(60);
/// How often the clock is looked at for a change.
const LOOK: Duration = Duration::from_secs(5);
/// How long an answer counts.
const KEEP: Duration = Duration::from_secs(60 * 60);
/// A slower answer says too little about when it was written.
const ANSWER_WITHIN: Duration = Duration::from_secs(3);
/// The clock and the time since the answer may part by this much: a clock
/// that is being put right slowly moves less.
const JUMP_SECONDS: f64 = 1.0;

/// One answer: how far ahead the clock was, and when.
#[derive(Debug, Clone, Copy)]
struct Reading {
    ahead: f64,
    at: Instant,
    clock: SystemTime,
}

impl Reading {
    /// How far ahead the clock is at `now`, when it shows `clock`: as it was,
    /// unless the answer is old or the clock was changed since.
    fn ahead_at(&self, now: Instant, clock: SystemTime) -> Option<f64> {
        let passed = now.saturating_duration_since(self.at);
        let moved = seconds_between(self.clock, clock) - passed.as_secs_f64();
        (passed < KEEP && moved.abs() <= JUMP_SECONDS).then_some(self.ahead)
    }
}

/// Compares the clock, and answers the order checks.
#[derive(Debug, Default)]
pub struct HostClockCheck {
    reading: Mutex<Option<Reading>>,
}

impl HostClockCheck {
    fn reading(&self) -> MutexGuard<'_, Option<Reading>> {
        self.reading.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Asks `service` for the time once.
    async fn look(&self, service: &str) -> bool {
        let reading = ask(service).await;
        let there = reading.is_some();
        *self.reading() = reading;
        there
    }

    /// Keeps comparing with `service`, and again at once after the clock was
    /// changed or the computer slept.
    pub async fn keep(self: Arc<Self>, service: String) {
        loop {
            let wait = if self.look(&service).await {
                EVERY
            } else {
                RETRY
            };
            let asked = Instant::now();
            while asked.elapsed() < wait {
                tokio::time::sleep(LOOK).await;
                if wait == EVERY && self.ahead().is_none() {
                    break;
                }
            }
        }
    }
}

impl ClockCheck for HostClockCheck {
    fn ahead(&self) -> Option<f64> {
        let reading = *self.reading();
        reading?.ahead_at(Instant::now(), SystemTime::now())
    }
}

async fn ask(service: &str) -> Option<Reading> {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(ANSWER_WITHIN)
        .build()
        .ok()?;
    let before = (Instant::now(), SystemTime::now());
    let answer = client.head(service).send().await.ok()?;
    let took = before.0.elapsed();
    let date = answer.headers().get(http::header::DATE)?.to_str().ok()?;
    let truth: SystemTime = OffsetDateTime::parse(date, &Rfc2822).ok()?.into();
    // Written half way through the wait, and half way through its second.
    let middle = before.1 + took / 2;
    Some(Reading {
        ahead: seconds_between(truth, middle) - 0.5,
        at: before.0,
        clock: before.1,
    })
}

/// How many seconds `later` is after `earlier`, below zero when before it.
fn seconds_between(earlier: SystemTime, later: SystemTime) -> f64 {
    later.duration_since(earlier).map_or_else(
        |before| -before.duration().as_secs_f64(),
        |after| after.as_secs_f64(),
    )
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::TcpListener;

    use super::*;

    /// A server whose clock is `ahead` seconds ahead of this computer's.
    async fn server(ahead: i64) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let address = listener.local_addr().expect("address");
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut asked = [0; 1024];
                let _ = stream.read(&mut asked).await;
                let date = OffsetDateTime::now_utc() + time::Duration::seconds(ahead);
                let date = date.format(&Rfc2822).expect("date").replace("+0000", "GMT");
                let answer = format!("HTTP/1.1 301 Moved\r\nDate: {date}\r\n\r\n");
                let _ = stream.write_all(answer.as_bytes()).await;
            }
        });
        format!("http://{address}/")
    }

    #[tokio::test]
    async fn it_finds_how_far_the_clock_is_from_a_servers() {
        let check = HostClockCheck::default();
        assert_eq!(check.ahead(), None, "not asked yet");
        for (server_ahead, clock_ahead) in [(0, 0.0), (30, -30.0), (-7200, 7200.0)] {
            assert!(check.look(&server(server_ahead).await).await);
            let found = check.ahead().expect("known");
            assert!((found - clock_ahead).abs() < 1.5, "{found} {clock_ahead}");
        }
    }

    #[tokio::test]
    async fn no_answer_is_not_known() {
        let check = HostClockCheck::default();
        assert!(check.look(&server(60).await).await);
        assert!(!check.look("http://127.0.0.1:9/").await);
        assert_eq!(check.ahead(), None);
    }

    #[test]
    fn a_changed_clock_or_an_old_answer_is_not_known() {
        let (at, clock) = (Instant::now(), SystemTime::now());
        let reading = Reading {
            ahead: -12.0,
            at,
            clock,
        };
        let after = |seconds: u64, clock_seconds: u64| {
            reading.ahead_at(
                at + Duration::from_secs(seconds),
                clock + Duration::from_secs(clock_seconds),
            )
        };
        assert_eq!(after(600, 600), Some(-12.0));
        assert_eq!(after(600, 612), None, "the clock was put right");
        assert_eq!(after(10, 30_000), None, "the computer slept");
        assert_eq!(after(3601, 3601), None, "too old");
    }
}
