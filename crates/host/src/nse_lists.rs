//! NSE's daily lists on shares: each share's price band and the surveillance
//! measures it is under, read by [`flinttrade_core::orders::nse_daily`].
//!
//! NSE makes both in the evening for its next session and names them by the
//! day they were made; there is none for a day it does not trade. So the list
//! in use is the newest made before today, at most a week old, and what is
//! given always carries its day. A list that is there and does not read is
//! never replaced by an older one just downloaded.
//!
//! They need no sign-in. Each is read when the host starts, on each new day
//! and again every [`REFRESH`], and kept beside the recorded prices of its
//! day; the last one kept serves until the download is in.

use std::fmt::{self, Display};
use std::sync::{Arc, PoisonError, RwLock};
use std::time::Duration;

use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::nse_daily::{
    Band, DailyFileError, Measures, PriceBands, Surveillance,
};
use flinttrade_recordings::NseList;
use http::StatusCode;
use serde_json::{Value, json};
use time::Date;

use crate::engine::contracts::{CALLER, REFRESH, RETRY};
use crate::holidays::LOOK;
use crate::prices::hub::Clock;
use crate::recorder::Recorder;

/// Where NSE publishes its daily files.
pub const NSE_ARCHIVES: &str = "https://nsearchives.nseindia.com";
/// The oldest list used, in days: longer than any run of holidays.
const AGE: i64 = 7;
/// How long one download may take.
const CALL_LIMIT: Duration = Duration::from_secs(60);
/// The most bytes read of a list.
const LIST_LIMIT: usize = 16 << 20;

/// A list, and the day it was made.
type Held<T> = RwLock<Option<(Date, Arc<T>)>>;

/// NSE's daily files.
#[derive(Debug)]
pub(crate) struct NseArchive {
    base: String,
    http: reqwest::Client,
}

impl NseArchive {
    /// The files served under `base`.
    pub(crate) fn new(base: &str) -> anyhow::Result<Self> {
        Ok(Self {
            base: base.trim_end_matches('/').to_owned(),
            http: reqwest::Client::builder()
                .user_agent(CALLER)
                .redirect(reqwest::redirect::Policy::none())
                .timeout(CALL_LIMIT)
                .build()?,
        })
    }

    /// The file at `path`; `None` when NSE has none there.
    pub(crate) async fn download(&self, path: &str) -> Result<Option<Vec<u8>>, String> {
        const UNREACHED: &str = "the server could not be reached";
        let ask = self.http.get(format!("{}/{path}", self.base)).send();
        let mut response = ask.await.map_err(|_| UNREACHED)?;
        match response.status() {
            StatusCode::OK => {}
            StatusCode::NOT_FOUND => return Ok(None),
            status => return Err(format!("the server answered {status}")),
        }
        let mut file = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| UNREACHED)? {
            if file.len() + chunk.len() > LIST_LIMIT {
                return Err("it is too large".to_owned());
            }
            file.extend_from_slice(&chunk);
        }
        Ok(Some(file))
    }
}

/// Both lists, as last read.
pub struct NseLists {
    archive: NseArchive,
    clock: Arc<dyn Clock>,
    bands: Held<PriceBands>,
    surveillance: Held<Surveillance>,
}

impl fmt::Debug for NseLists {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NseLists").finish_non_exhaustive()
    }
}

/// How one of the lists is named, read and held.
struct Kind<T> {
    list: NseList,
    path: fn(Date) -> String,
    read: fn(&str) -> Result<T, DailyFileError>,
    slot: fn(&NseLists) -> &Held<T>,
}

impl<T> Clone for Kind<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for Kind<T> {}

const BANDS: Kind<PriceBands> = Kind {
    list: NseList::Bands,
    path: |made| {
        let (year, month, day) = made.to_calendar_date();
        let month = u8::from(month);
        format!("content/equities/sec_list_{day:02}{month:02}{year:04}.csv")
    },
    read: PriceBands::from_nse,
    slot: |lists| &lists.bands,
};

const SURVEILLANCE: Kind<Surveillance> = Kind {
    list: NseList::Surveillance,
    path: |made| {
        let (year, month, day) = made.to_calendar_date();
        let (year, month) = (year.rem_euclid(100), u8::from(month));
        format!("content/cm/REG1_IND{day:02}{month:02}{year:02}.csv")
    },
    read: Surveillance::from_nse,
    slot: |lists| &lists.surveillance,
};

impl<T> Kind<T> {
    /// The list's text; a company's name may be in an older encoding.
    fn parse(&self, file: &[u8]) -> Result<T, String> {
        (self.read)(&String::from_utf8_lossy(file)).map_err(|error| {
            format!(
                "it does not read ({} on line {})",
                error.fault.code(),
                error.line
            )
        })
    }
}

/// Whether a list made on `made` is one for `today`.
fn in_use(made: Date, today: Date) -> bool {
    (1..=AGE).contains(&(today - made).whole_days())
}

impl NseLists {
    /// The lists served under `base`. Nothing is read yet.
    ///
    /// # Errors
    ///
    /// When the secure connection cannot be set up on this computer.
    pub fn new(base: &str, clock: Arc<dyn Clock>) -> anyhow::Result<Self> {
        Ok(Self {
            archive: NseArchive::new(base)?,
            clock,
            bands: RwLock::default(),
            surveillance: RwLock::default(),
        })
    }

    fn held<T>(&self, kind: Kind<T>) -> Option<(Date, Arc<T>)> {
        let today = self.clock.now().date();
        (kind.slot)(self)
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .filter(|(made, _)| in_use(*made, today))
    }

    fn hold<T>(&self, kind: Kind<T>, made: Date, list: T) {
        *(kind.slot)(self)
            .write()
            .unwrap_or_else(PoisonError::into_inner) = Some((made, Arc::new(list)));
    }

    /// The band of the NSE share `symbol` for today and the day of the list
    /// it is from: `{"day", "percent"}`, the percent null for a share with
    /// no band. Null when no list says.
    #[must_use]
    pub fn band(&self, symbol: &str) -> Value {
        let found = self
            .held(BANDS)
            .and_then(|(made, bands)| Some((made, bands.share(symbol)?)));
        found.map_or(Value::Null, |(made, band)| {
            let percent = match band {
                Band::Percent(percent) => Some(percent),
                Band::None => None,
            };
            json!({ "day": made.to_string(), "percent": percent })
        })
    }

    /// The measures the NSE share `symbol` is under today; `None` when no list
    /// says.
    #[must_use]
    pub fn measures(&self, symbol: &str) -> Option<Measures> {
        self.held(SURVEILLANCE)?.1.share(symbol).cloned()
    }

    /// The measures the NSE share `symbol` is under today and the day of the
    /// list they are from. Null when no list says.
    #[must_use]
    pub fn surveillance(&self, symbol: &str) -> Value {
        let Some((made, list)) = self.held(SURVEILLANCE) else {
            return Value::Null;
        };
        list.share(symbol).map_or(Value::Null, |measures| {
            json!({
                "day": made.to_string(),
                "gsm": measures.gsm,
                "long_term_asm": measures.long_term_asm,
                "short_term_asm": measures.short_term_asm,
                "esm": measures.esm,
                "insolvency": measures.insolvency,
                "delivery_only": measures.delivery_only,
            })
        })
    }

    /// Reads the last lists `recorder` kept, then downloads each new one and
    /// hands it to `recorder` to keep, forever.
    pub fn keep_loaded(self: &Arc<Self>, recorder: Option<&Arc<Recorder>>) {
        tokio::spawn(Arc::clone(self).keep(BANDS, recorder.cloned()));
        tokio::spawn(Arc::clone(self).keep(SURVEILLANCE, recorder.cloned()));
    }

    async fn keep<T: Send + Sync + 'static>(
        self: Arc<Self>,
        kind: Kind<T>,
        recorder: Option<Arc<Recorder>>,
    ) {
        if let Some(recorder) = recorder.clone() {
            let lists = Arc::clone(&self);
            let read = tokio::task::spawn_blocking(move || lists.load_kept(kind, &recorder));
            let _ = read.await;
        }
        let mut asked: Option<IstDateTime> = None;
        let mut failing: Option<String> = None;
        loop {
            let now = self.clock.now();
            let wait = if failing.is_some() { RETRY } else { REFRESH };
            if asked.is_none_or(|asked| {
                let passed = now.as_offset() - asked.as_offset();
                asked.date() != now.date() || passed.is_negative() || passed >= wait
            }) {
                asked = Some(now);
                let failed = match self.fetch(kind, now.date()).await {
                    Ok(Some((made, file, list))) => {
                        self.hold(kind, made, list);
                        if let Some(recorder) = recorder.clone() {
                            tokio::task::spawn_blocking(move || {
                                recorder.keep_nse_list(made, kind.list, &file);
                            });
                        }
                        None
                    }
                    Ok(None) => None,
                    Err(why) => Some(why),
                };
                if let Some(why) = failed.as_ref().filter(|why| failing.as_ref() != Some(why)) {
                    eprintln!("flinttrade-host: NSE's {why}; trying again");
                }
                failing = failed;
            }
            tokio::time::sleep(LOOK).await;
        }
    }

    fn load_kept<T>(&self, kind: Kind<T>, recorder: &Recorder) {
        let today = self.clock.now().date();
        let kept = match recorder.store().newest_nse_list(kind.list, today) {
            Ok(Some((made, file))) if in_use(made, today) => {
                kind.parse(&file).map(|list| self.hold(kind, made, list))
            }
            Ok(_) => Ok(()),
            Err(error) => Err(error.to_string()),
        };
        if let Err(why) = kept {
            eprintln!("flinttrade-host: kept NSE list not used: {why}");
        }
    }

    /// The newest list for `today`, its day and its text; `None` when it is
    /// the one held. An error names the file.
    async fn fetch<T: Send + 'static>(
        &self,
        kind: Kind<T>,
        today: Date,
    ) -> Result<Option<(Date, Vec<u8>, T)>, String> {
        let held = self.held(kind).map(|(made, _)| made);
        for made in std::iter::successors(today.previous_day(), |day| day.previous_day())
            .take_while(|made| in_use(*made, today))
        {
            if held == Some(made) {
                return Ok(None);
            }
            let path = (kind.path)(made);
            let failed = |why: &dyn Display| format!("{path} could not be read, {why}");
            let Some(file) = self
                .archive
                .download(&path)
                .await
                .map_err(|why| failed(&why))?
            else {
                continue;
            };
            let read = tokio::task::spawn_blocking(move || kind.parse(&file).map(|l| (file, l)));
            let (file, list) = read
                .await
                .map_err(|error| failed(&error))?
                .map_err(|why| failed(&why))?;
            return Ok(Some((made, file, list)));
        }
        Err("daily lists on shares are missing for the last week".to_owned())
    }
}

#[cfg(test)]
mod tests {
    use time::macros::date;

    use super::*;

    #[test]
    fn the_files_are_named_as_nse_names_them() {
        let made = date!(2027 - 01 - 05);
        assert_eq!((BANDS.path)(made), "content/equities/sec_list_05012027.csv");
        assert_eq!((SURVEILLANCE.path)(made), "content/cm/REG1_IND050127.csv");
    }

    #[test]
    fn a_list_is_for_the_days_after_it_for_a_week() {
        let made = date!(2026 - 12 - 18);
        let used = |today| in_use(made, today);
        assert!(!used(date!(2026 - 12 - 17)));
        assert!(!used(made), "the evening's list is for the next session");
        assert!(used(date!(2026 - 12 - 19)));
        assert!(used(date!(2026 - 12 - 25)));
        assert!(!used(date!(2026 - 12 - 26)));
    }
}
