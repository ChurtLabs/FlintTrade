//! Which shares an index holds, from NSE's own lists.
//!
//! NSE publishes each index's shares as a file and changes them twice a
//! year, and now and then in between. Each is read once a day, when it is
//! first asked for, and kept in the workspace; the kept one serves while NSE
//! can't be reached, until it is [`OLDEST`].

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use flinttrade_store::files::{create_private_folders, save_whole};
use serde::{Deserialize, Serialize};
use time::{Date, Duration};

use super::kept::FOLDER;
use crate::nse_lists::NseArchive;

/// The oldest list used.
const OLDEST: Duration = Duration::days(45);
/// The fewest shares a list that reads can have.
const FEWEST: usize = 5;

/// The indices there are lists of: the scan alerts' code, and NSE's file.
const LISTS: [(&str, &str); 3] = [
    ("nifty50", "ind_nifty50list.csv"),
    ("niftybank", "ind_niftybanklist.csv"),
    ("nifty200", "ind_nifty200list.csv"),
];

time::serde::format_description!(ymd, Date, "[year]-[month]-[day]");

/// The shares of one index, by ISIN.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct List {
    #[serde(with = "ymd")]
    read: Date,
    isins: Vec<String>,
}

/// The lists, as last read.
pub struct Members {
    archive: NseArchive,
    folder: PathBuf,
    held: tokio::sync::Mutex<BTreeMap<&'static str, Arc<List>>>,
}

impl Members {
    /// The lists NSE serves under `base`, kept in `workspace`.
    pub fn new(base: &str, workspace: &Path) -> anyhow::Result<Self> {
        Ok(Self {
            archive: NseArchive::new(base)?,
            folder: workspace.join(FOLDER),
            held: tokio::sync::Mutex::default(),
        })
    }

    /// The ISINs of the shares in `index` on `today`; `None` when there is
    /// no list new enough, or no such index.
    pub async fn of(&self, index: &str, today: Date) -> Option<Vec<String>> {
        let (code, name) = *LISTS.iter().find(|(code, _)| *code == index)?;
        let mut held = self.held.lock().await;
        if let Some(list) = held.get(code).filter(|list| list.read == today) {
            return Some(list.isins.clone());
        }
        let list = match self.download(name, today).await {
            Ok(list) => {
                self.keep(code, &list);
                list
            }
            Err(why) => {
                eprintln!("flinttrade-host: NSE's list of {code}: {why}");
                let kept = held.get(code).map(|list| (**list).clone());
                kept.or_else(|| self.kept(code))
                    .filter(|list| today - list.read <= OLDEST)?
            }
        };
        let isins = list.isins.clone();
        held.insert(code, Arc::new(list));
        Some(isins)
    }

    async fn download(&self, name: &str, today: Date) -> Result<List, String> {
        let path = format!("content/indices/{name}");
        let file = self.archive.download(&path).await?.ok_or("not there")?;
        let isins = read(&String::from_utf8_lossy(&file)).ok_or("it does not read")?;
        Ok(List { read: today, isins })
    }

    fn file(&self, code: &str) -> PathBuf {
        self.folder.join(format!("{code}.json"))
    }

    fn kept(&self, code: &str) -> Option<List> {
        serde_json::from_slice(&std::fs::read(self.file(code)).ok()?).ok()
    }

    fn keep(&self, code: &str, list: &List) {
        let kept = create_private_folders(&self.folder)
            .and_then(|()| save_whole(&self.file(code), &serde_json::to_vec(list)?));
        if let Err(error) = kept {
            eprintln!("flinttrade-host: the list of {code} could not be kept: {error}");
        }
    }
}

/// The ISINs in one of NSE's files. A company's name can hold a comma, so
/// the columns are counted from the end.
fn read(text: &str) -> Option<Vec<String>> {
    let mut lines = text.trim_start_matches('\u{feff}').lines();
    let heads: Vec<&str> = lines.next()?.split(',').map(str::trim).collect();
    let from_end = heads.len() - heads.iter().position(|head| *head == "ISIN Code")?;
    let isins: Vec<String> = lines
        .filter_map(|line| line.rsplit(',').nth(from_end - 1))
        .map(|isin| isin.trim().trim_matches('"').to_owned())
        .filter(|isin| isin.len() == 12 && isin.bytes().all(|b| b.is_ascii_alphanumeric()))
        .collect();
    (isins.len() >= FEWEST).then_some(isins)
}

#[cfg(test)]
mod tests {
    use time::macros::date;

    use super::*;

    #[test]
    fn nses_file_is_read_by_its_columns() {
        let row = |n: usize| format!("\"One, {n} Ltd.\",Things,S{n},EQ,INE{n:04}01010");
        let rows: Vec<String> = (0..6).map(row).collect();
        let text = format!(
            "Company Name,Industry,Symbol,Series,ISIN Code\r\n{}\r\n",
            rows.join("\r\n")
        );
        let isins = read(&text).expect("read");
        assert_eq!((isins.len(), isins[5].as_str()), (6, "INE000501010"));
        assert_eq!(read("<html>Not found</html>"), None);
        assert_eq!(
            read("Company Name,Industry,Symbol,Series,ISIN Code\n"),
            None
        );
    }

    #[tokio::test]
    async fn a_kept_list_serves_while_nse_is_away_but_not_for_ever() {
        let dir = tempfile::tempdir().expect("dir");
        let members = Members::new("http://127.0.0.1:9", dir.path()).expect("members");
        let today = date!(2026 - 12 - 18);
        assert_eq!(members.of("nifty50", today).await, None);
        let isins = vec!["INE000101010".to_owned()];
        let list = List {
            read: today,
            isins: isins.clone(),
        };
        members.keep("nifty50", &list);
        let later = today + Duration::days(45);
        assert_eq!(members.of("nifty50", later).await, Some(isins));
        let too_late = today + Duration::days(46);
        assert_eq!(members.of("nifty50", too_late).await, None);
        assert_eq!(members.of("all", today).await, None);
    }
}
