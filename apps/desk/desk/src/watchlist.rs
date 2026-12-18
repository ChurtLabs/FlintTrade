//! The desk's watchlists and saved scans, kept in `desk-watchlists.json`
//! beside the layout file, shared by every watchlists and heatmap widget.
//!
//! A watchlist is a named list of Demo instruments (the made-up future, its
//! options and the made-up stocks), or a scan view: a saved scan whose
//! matches on the made-up candles stand in for the list (see
//! [`crate::scan_view`]). The file is read leniently: an entry that cannot
//! be read is dropped and the rest kept, an instrument the Demo market does
//! not have is dropped, and a file saved before scans were added gets the
//! desk's ready-made scans. A missing or unreadable file starts from the
//! seeded watchlists.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use flinttrade_core::Decimal;
use flinttrade_core::scan::condition::{self, Condition, Threshold};
use flinttrade_view::{
    en_in,
    words::{self, desk},
};
use gpui_kit::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::instrument::Instrument;
use crate::logbook;
use crate::settings::{read_json, write_json};

/// The watchlists file's name, in the layout file's folder.
pub const WATCH_FILE: &str = "desk-watchlists.json";
/// The watchlists file's format.
pub const WATCH_VERSION: u32 = 1;
/// The most watchlists the desk keeps.
pub const MAX_LISTS: usize = 10;
/// The most symbols one watchlist holds.
pub const MAX_ITEMS: usize = 50;
/// The longest watchlist name, in characters.
pub const MAX_NAME: usize = 40;

/// One watchlist.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Watchlist {
    /// Its id, which the widgets save.
    pub id: u32,
    /// Its name.
    pub name: String,
    /// Its symbols, in the order shown.
    #[serde(default)]
    pub items: Vec<Instrument>,
    /// The saved scan whose matches it shows instead, for a scan view.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scan: Option<u32>,
}

/// One condition of a saved scan, in the scanner's own codes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ScanRule {
    /// The indicator's code, such as `rsi`.
    pub indicator: String,
    /// The operator's code, such as `above`.
    pub operator: String,
    /// The threshold: one number, or a low and a high.
    pub value: Vec<f64>,
    /// The indicator's parameters, such as `period`.
    #[serde(default)]
    pub params: BTreeMap<String, f64>,
}

impl ScanRule {
    fn new(indicator: &str, operator: &str, value: &[f64], params: &[(&str, f64)]) -> Self {
        Self {
            indicator: indicator.to_owned(),
            operator: operator.to_owned(),
            value: value.to_vec(),
            params: params.iter().map(|(k, v)| ((*k).to_owned(), *v)).collect(),
        }
    }

    /// The condition the core reads, when the codes are known and the
    /// threshold is one finite number, or a pair where the operator wants
    /// one.
    #[must_use]
    pub fn condition(&self) -> Option<Condition> {
        if !self.value.iter().all(|v| v.is_finite()) {
            return None;
        }
        let threshold = match self.value.as_slice() {
            [one] => Threshold::One(*one),
            [lo, hi] => Threshold::Pair(*lo, *hi),
            _ => return None,
        };
        let pair = matches!(threshold, Threshold::Pair(..));
        let (indicator, operator) =
            condition::check(Some(&self.indicator), Some(&self.operator), pair).ok()?;
        Some(Condition {
            indicator,
            operator,
            threshold,
        })
    }
}

/// A saved scan: every condition must hold.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedScan {
    /// Its id, which a scan view names.
    pub id: u32,
    /// Its name.
    pub name: String,
    /// Its conditions.
    pub rules: Vec<ScanRule>,
}

impl SavedScan {
    /// Whether the core can read every condition, and there is one.
    #[must_use]
    pub fn usable(&self) -> bool {
        !self.rules.is_empty() && self.rules.iter().all(|r| r.condition().is_some())
    }
}

/// The desk's ready-made scans.
#[must_use]
pub fn ready_made_scans() -> Vec<SavedScan> {
    let scan = |id, name: &str, rules| SavedScan {
        id,
        name: name.to_owned(),
        rules,
    };
    vec![
        scan(
            1,
            desk::SCAN_RSI_STRONG,
            vec![ScanRule::new("rsi", "above", &[60.0], &[("period", 14.0)])],
        ),
        scan(
            2,
            desk::SCAN_RSI_WEAK,
            vec![ScanRule::new("rsi", "below", &[40.0], &[("period", 14.0)])],
        ),
        scan(
            3,
            desk::SCAN_EMA_UP,
            vec![ScanRule::new(
                "ema_cross",
                "above",
                &[0.0],
                &[("fast", 9.0), ("slow", 21.0)],
            )],
        ),
        scan(
            4,
            desk::SCAN_MACD_UP,
            vec![ScanRule::new("macd_crossover", "above", &[0.0], &[])],
        ),
        scan(
            5,
            desk::SCAN_VOLUME,
            vec![ScanRule::new(
                "volume_spike",
                "above",
                &[1.5],
                &[("avg_period", 20.0)],
            )],
        ),
    ]
}

/// Why a symbol could not be added.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AddRefused {
    /// No such watchlist.
    NoList,
    /// The list is a scan view; its symbols come from the scan.
    ScanView,
    /// Already on the list.
    Listed,
    /// The list holds [`MAX_ITEMS`] already.
    Full,
    /// The Demo market has no such instrument.
    Unknown,
}

impl AddRefused {
    /// Why, in words.
    #[must_use]
    pub const fn words(self) -> &'static str {
        match self {
            Self::NoList | Self::Unknown => desk::NOT_AVAILABLE,
            Self::ScanView => desk::SCAN_VIEW_FIXED,
            Self::Listed => desk::ALREADY_LISTED,
            Self::Full => desk::WATCHLIST_FULL,
        }
    }
}

/// A scan rule in words, as a scan view shows it: `RSI above 60`,
/// `RSI between 40 and 60`. A rule the core cannot read shows as not
/// available.
#[must_use]
pub fn rule_text(rule: &ScanRule) -> String {
    let Some(condition) = rule.condition() else {
        return desk::NOT_AVAILABLE.to_owned();
    };
    let value = |v: f64| {
        let d = Decimal::try_from(v)
            .unwrap_or(Decimal::ZERO)
            .round_dp(2)
            .normalize();
        en_in::number(d, d.scale())
    };
    let threshold = match condition.threshold {
        Threshold::One(v) => value(v),
        Threshold::Pair(lo, hi) => format!("{} {} {}", value(lo), desk::AND, value(hi)),
    };
    format!(
        "{} {} {threshold}",
        words::scan_indicator(condition.indicator),
        words::scan_operator(condition.operator)
    )
}

/// A saved scan's rules in words, joined: `RSI above 60, Volume spike above
/// 1.5`.
#[must_use]
pub fn scan_text(scan: &SavedScan) -> String {
    scan.rules
        .iter()
        .map(rule_text)
        .collect::<Vec<_>>()
        .join(", ")
}

/// Every watchlist and saved scan.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Watchlists {
    /// The file's format.
    pub version: u32,
    /// The watchlists, in the widget's tab order.
    pub lists: Vec<Watchlist>,
    /// The saved scans.
    pub scans: Vec<SavedScan>,
}

impl Default for Watchlists {
    fn default() -> Self {
        Self::seeded()
    }
}

impl Watchlists {
    /// The watchlists a desk starts with: the future and some made-up
    /// stocks, a few options at the made-up market's first money, and a
    /// scan view.
    #[must_use]
    pub fn seeded() -> Self {
        let stock = |index| Instrument::Stock { index };
        Self {
            version: WATCH_VERSION,
            lists: vec![
                Watchlist {
                    id: 1,
                    name: desk::MY_WATCHLIST.to_owned(),
                    items: vec![
                        Instrument::Future,
                        stock(0),
                        stock(2),
                        stock(4),
                        stock(7),
                        stock(9),
                    ],
                    scan: None,
                },
                Watchlist {
                    id: 2,
                    name: desk::OPTIONS.to_owned(),
                    items: vec![
                        Instrument::Call { strike: 24_000 },
                        Instrument::Put { strike: 24_000 },
                        Instrument::Call { strike: 24_200 },
                        Instrument::Put { strike: 23_800 },
                    ],
                    scan: None,
                },
                Watchlist {
                    id: 3,
                    name: desk::SCAN_RSI_STRONG.to_owned(),
                    items: Vec::new(),
                    scan: Some(1),
                },
            ],
            scans: ready_made_scans(),
        }
    }

    /// The watchlists read from `value`, leniently (see the module's notes).
    /// `None` when nothing usable is in it.
    #[must_use]
    pub fn from_value(value: &Value) -> Option<Self> {
        let scans = match value.get("scans") {
            None => ready_made_scans(),
            Some(Value::Array(entries)) => {
                let mut scans: Vec<SavedScan> = Vec::new();
                for entry in entries {
                    let Ok(scan) = serde_json::from_value::<SavedScan>(entry.clone()) else {
                        continue;
                    };
                    if scan.usable() && !scans.iter().any(|s| s.id == scan.id) {
                        scans.push(scan);
                    }
                }
                scans
            }
            Some(_) => ready_made_scans(),
        };
        let mut lists: Vec<Watchlist> = Vec::new();
        for entry in value.get("lists").and_then(Value::as_array)? {
            if lists.len() == MAX_LISTS {
                break;
            }
            let (Some(id), Some(name)) = (
                entry
                    .get("id")
                    .and_then(Value::as_u64)
                    .and_then(|i| u32::try_from(i).ok()),
                entry
                    .get("name")
                    .and_then(Value::as_str)
                    .and_then(tidy_name),
            ) else {
                continue;
            };
            if lists.iter().any(|l| l.id == id) {
                continue;
            }
            let mut items: Vec<Instrument> = Vec::new();
            for item in entry
                .get("items")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or_default()
            {
                if let Ok(i) = serde_json::from_value::<Instrument>(item.clone())
                    && i.known()
                    && !items.contains(&i)
                    && items.len() < MAX_ITEMS
                {
                    items.push(i);
                }
            }
            let scan = entry
                .get("scan")
                .and_then(Value::as_u64)
                .and_then(|s| u32::try_from(s).ok())
                .filter(|s| scans.iter().any(|x| x.id == *s));
            lists.push(Watchlist {
                id,
                name,
                items,
                scan,
            });
        }
        (!lists.is_empty()).then_some(Self {
            version: WATCH_VERSION,
            lists,
            scans,
        })
    }

    /// The watchlist with `id`.
    #[must_use]
    pub fn list(&self, id: u32) -> Option<&Watchlist> {
        self.lists.iter().find(|l| l.id == id)
    }

    /// The watchlist with `id`, or the first when there is none.
    #[must_use]
    pub fn list_or_first(&self, id: Option<u32>) -> Option<&Watchlist> {
        id.and_then(|id| self.list(id))
            .or_else(|| self.lists.first())
    }

    /// The saved scan with `id`.
    #[must_use]
    pub fn scan(&self, id: u32) -> Option<&SavedScan> {
        self.scans.iter().find(|s| s.id == id)
    }

    fn list_mut(&mut self, id: u32) -> Option<&mut Watchlist> {
        self.lists.iter_mut().find(|l| l.id == id)
    }

    fn next_id(&self) -> u32 {
        self.lists.iter().map(|l| l.id).max().unwrap_or(0) + 1
    }

    /// `base`, or `base 2`, `base 3` and so on: the first no list has.
    #[must_use]
    pub fn unused_name(&self, base: &str) -> String {
        let taken = |name: &str| self.lists.iter().any(|l| l.name == name);
        if !taken(base) {
            return base.to_owned();
        }
        (2..)
            .map(|n| format!("{base} {n}"))
            .find(|name| !taken(name))
            .unwrap_or_else(|| base.to_owned())
    }

    /// Adds an empty watchlist named "Watchlist" and a number. Returns its
    /// id, or `None` at [`MAX_LISTS`].
    pub fn add_list(&mut self) -> Option<u32> {
        if self.lists.len() >= MAX_LISTS {
            return None;
        }
        let id = self.next_id();
        let number = self.lists.len() + 1;
        let name = self.unused_name(&format!("{} {number}", desk::NEW_WATCHLIST));
        self.lists.push(Watchlist {
            id,
            name,
            items: Vec::new(),
            scan: None,
        });
        Some(id)
    }

    /// Adds a scan view of saved scan `scan`, named after it. Returns its
    /// id, or `None` at [`MAX_LISTS`] or for a scan there is not.
    pub fn add_scan_view(&mut self, scan: u32) -> Option<u32> {
        if self.lists.len() >= MAX_LISTS {
            return None;
        }
        let name = self.unused_name(&self.scan(scan)?.name.clone());
        let id = self.next_id();
        self.lists.push(Watchlist {
            id,
            name,
            items: Vec::new(),
            scan: Some(scan),
        });
        Some(id)
    }

    /// Removes watchlist `id`; the last one is kept. Returns whether it
    /// went.
    pub fn remove_list(&mut self, id: u32) -> bool {
        if self.lists.len() <= 1 {
            return false;
        }
        let before = self.lists.len();
        self.lists.retain(|l| l.id != id);
        self.lists.len() != before
    }

    /// Renames watchlist `id` to `name`, trimmed and cut to [`MAX_NAME`]
    /// characters. A blank name changes nothing. Returns whether it
    /// changed.
    pub fn rename(&mut self, id: u32, name: &str) -> bool {
        let Some(name) = tidy_name(name) else {
            return false;
        };
        match self.list_mut(id) {
            Some(list) if list.name != name => {
                list.name = name;
                true
            }
            _ => false,
        }
    }

    /// Adds `instrument` at the end of watchlist `id`.
    ///
    /// # Errors
    ///
    /// Why it was not added; nothing changed.
    pub fn add_item(&mut self, id: u32, instrument: Instrument) -> Result<(), AddRefused> {
        if !instrument.known() {
            return Err(AddRefused::Unknown);
        }
        let list = self.list_mut(id).ok_or(AddRefused::NoList)?;
        if list.scan.is_some() {
            return Err(AddRefused::ScanView);
        }
        if list.items.contains(&instrument) {
            return Err(AddRefused::Listed);
        }
        if list.items.len() >= MAX_ITEMS {
            return Err(AddRefused::Full);
        }
        list.items.push(instrument);
        Ok(())
    }

    /// Takes `instrument` off watchlist `id`. Returns whether it was there.
    pub fn remove_item(&mut self, id: u32, instrument: Instrument) -> bool {
        let Some(list) = self.list_mut(id) else {
            return false;
        };
        let before = list.items.len();
        list.items.retain(|i| *i != instrument);
        list.items.len() != before
    }

    /// Moves `instrument` one row up (or down) on watchlist `id`. Returns
    /// whether it moved.
    pub fn move_item(&mut self, id: u32, instrument: Instrument, up: bool) -> bool {
        let Some(list) = self.list_mut(id) else {
            return false;
        };
        let Some(at) = list.items.iter().position(|i| *i == instrument) else {
            return false;
        };
        let to = if up { at.checked_sub(1) } else { Some(at + 1) };
        match to {
            Some(to) if to < list.items.len() => {
                list.items.swap(at, to);
                true
            }
            _ => false,
        }
    }
}

/// A name trimmed and cut to [`MAX_NAME`] characters; `None` when blank.
fn tidy_name(name: &str) -> Option<String> {
    let name: String = name.trim().chars().take(MAX_NAME).collect();
    let name = name.trim_end().to_owned();
    (!name.is_empty()).then_some(name)
}

/// The watchlists file that goes with the layout file `layout`.
#[must_use]
pub fn watch_path(layout: &Path) -> PathBuf {
    layout.with_file_name(WATCH_FILE)
}

/// The saved watchlists, or the seeded ones.
#[must_use]
pub fn read_watchlists(layout: &Path) -> Watchlists {
    read_json::<Value>(&watch_path(layout))
        .and_then(|v| Watchlists::from_value(&v))
        .unwrap_or_default()
}

/// The watchlists, as a GPUI model every watchlists and heatmap widget
/// observes. Every change is written to the file at once.
pub struct WatchStore {
    /// The watchlists and scans.
    pub lists: Watchlists,
    path: PathBuf,
}

impl WatchStore {
    /// The store for the layout file `layout`, read from its watchlists
    /// file.
    #[must_use]
    pub fn new(layout: &Path) -> Self {
        Self {
            lists: read_watchlists(layout),
            path: watch_path(layout),
        }
    }

    /// Applies `change`; when it says something changed, saves the file and
    /// tells every widget watching.
    pub fn change<R>(
        &mut self,
        change: impl FnOnce(&mut Watchlists) -> R,
        changed: impl Fn(&R) -> bool,
        cx: &mut Context<'_, Self>,
    ) -> R {
        let result = change(&mut self.lists);
        if changed(&result) {
            if let Err(e) = write_json(&self.path, &self.lists) {
                logbook::note(&format!(
                    "watchlists: could not save {}: {e}",
                    self.path.display()
                ));
            }
            cx.notify();
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "flinttrade-desk-watch-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[::core::prelude::v1::test]
    fn a_desk_starts_with_the_seeded_watchlists() {
        let w = Watchlists::seeded();
        assert_eq!(w.lists.len(), 3);
        assert_eq!(w.lists[0].name, desk::MY_WATCHLIST);
        assert!(w.lists[0].items.contains(&Instrument::Future));
        assert!(w.lists.iter().flat_map(|l| &l.items).all(|i| i.known()));
        assert_eq!(w.lists[2].scan, Some(1));
        assert_eq!(w.scans.len(), 5);
        assert!(w.scans.iter().all(SavedScan::usable));
        let ids: Vec<u32> = w.scans.iter().map(|s| s.id).collect();
        assert_eq!(ids, vec![1, 2, 3, 4, 5]);
        // No file, or one that cannot be read: the seeded ones.
        let dir = scratch("none");
        let layout = dir.join("desk-layout.json");
        assert_eq!(read_watchlists(&layout), w);
        std::fs::create_dir_all(&dir).expect("dir");
        std::fs::write(watch_path(&layout), "{ not json").expect("write");
        assert_eq!(read_watchlists(&layout), w);
        std::fs::write(watch_path(&layout), r#"{"lists": []}"#).expect("write");
        assert_eq!(read_watchlists(&layout), w);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[::core::prelude::v1::test]
    fn watchlists_survive_a_round_trip() {
        let dir = scratch("round-trip");
        let layout = dir.join("desk-layout.json");
        let mut w = Watchlists::seeded();
        let id = w.add_list().expect("added");
        w.add_item(id, Instrument::Stock { index: 5 })
            .expect("added");
        w.add_item(id, Instrument::Put { strike: 23_500 })
            .expect("added");
        w.rename(id, "  Swing picks ");
        let scan = w.add_scan_view(5).expect("scan view");
        write_json(&watch_path(&layout), &w).expect("write");
        let back = read_watchlists(&layout);
        assert_eq!(back, w);
        assert_eq!(back.list(id).expect("list").name, "Swing picks");
        assert_eq!(back.list(scan).expect("scan").scan, Some(5));
        assert_eq!(back.list(scan).expect("scan").name, desk::SCAN_VOLUME);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[::core::prelude::v1::test]
    fn a_file_saved_before_scan_views_still_loads() {
        // The first shape: lists of items, no version, no scans, no scan
        // field on a list.
        let old = json!({
            "lists": [
                { "id": 4, "name": "Mine", "items": [
                    { "kind": "future" },
                    { "kind": "call", "strike": 24000 },
                    { "kind": "put", "strike": 23950 }
                ] },
                { "id": 9, "name": "Empty" }
            ]
        });
        let w = Watchlists::from_value(&old).expect("loads");
        assert_eq!(w.version, WATCH_VERSION);
        assert_eq!(w.lists.len(), 2);
        assert_eq!(
            w.lists[0].items,
            vec![
                Instrument::Future,
                Instrument::Call { strike: 24_000 },
                Instrument::Put { strike: 23_950 }
            ]
        );
        assert!(w.lists[1].items.is_empty());
        assert!(w.lists.iter().all(|l| l.scan.is_none()));
        // It gets the ready-made scans.
        assert_eq!(w.scans, ready_made_scans());
    }

    #[::core::prelude::v1::test]
    fn damaged_entries_are_dropped_and_the_rest_kept() {
        let long = "x".repeat(60);
        let mut many = vec![json!({ "kind": "future" }); 3];
        for strike in 0..70 {
            many.push(json!({ "kind": "call", "strike": 20_000 + strike * 50 }));
        }
        let value = json!({
            "version": 1,
            "lists": [
                { "id": 1, "name": "Good", "items": [
                    { "kind": "future" },
                    { "kind": "future" },
                    { "kind": "stock", "index": 99 },
                    { "kind": "call", "strike": 24010 },
                    { "kind": "radar" },
                    "not an instrument",
                    { "kind": "stock", "index": 3 }
                ], "scan": 77 },
                { "id": 1, "name": "Same id" },
                { "name": "No id" },
                { "id": 2, "name": "   " },
                { "id": 3, "name": long, "items": many },
                { "id": 5, "name": "Scan", "scan": 2 },
                "garbage"
            ],
            "scans": [
                { "id": 2, "name": "Weak", "rules": [
                    { "indicator": "rsi", "operator": "below", "value": [40.0] }
                ] },
                { "id": 2, "name": "Same id", "rules": [
                    { "indicator": "rsi", "operator": "below", "value": [30.0] }
                ] },
                { "id": 6, "name": "Unknown", "rules": [
                    { "indicator": "astrology", "operator": "above", "value": [1.0] }
                ] },
                { "id": 7, "name": "Between one", "rules": [
                    { "indicator": "rsi", "operator": "between", "value": [1.0] }
                ] },
                { "id": 8, "name": "None", "rules": [] },
                { "id": 9 }
            ]
        });
        let w = Watchlists::from_value(&value).expect("loads");
        let ids: Vec<u32> = w.lists.iter().map(|l| l.id).collect();
        assert_eq!(ids, vec![1, 3, 5]);
        let good = &w.lists[0];
        assert_eq!(
            good.items,
            vec![Instrument::Future, Instrument::Stock { index: 3 }]
        );
        // A scan that is not saved: the list is a plain list.
        assert_eq!(good.scan, None);
        let long_list = &w.lists[1];
        assert_eq!(long_list.name.chars().count(), MAX_NAME);
        assert_eq!(long_list.items.len(), MAX_ITEMS);
        assert_eq!(w.lists[2].scan, Some(2));
        let scan_ids: Vec<u32> = w.scans.iter().map(|s| s.id).collect();
        assert_eq!(scan_ids, vec![2]);
        assert_eq!(w.scan(2).expect("scan").name, "Weak");
        // Only so many lists are kept.
        let lists: Vec<Value> = (1..=15)
            .map(|i| json!({ "id": i, "name": format!("L{i}") }))
            .collect();
        let w = Watchlists::from_value(&json!({ "lists": lists })).expect("loads");
        assert_eq!(w.lists.len(), MAX_LISTS);
    }

    #[::core::prelude::v1::test]
    fn watchlists_are_edited_within_their_limits() {
        let mut w = Watchlists::seeded();
        let id = w.add_list().expect("added");
        assert_eq!(w.list(id).expect("list").name, "Watchlist 4");
        let amber = Instrument::Stock { index: 0 };
        let dune = Instrument::Stock { index: 3 };
        assert_eq!(w.add_item(id, amber), Ok(()));
        assert_eq!(w.add_item(id, amber), Err(AddRefused::Listed));
        assert_eq!(w.add_item(id, dune), Ok(()));
        assert_eq!(
            w.add_item(id, Instrument::Stock { index: 50 }),
            Err(AddRefused::Unknown)
        );
        assert_eq!(w.add_item(999, amber), Err(AddRefused::NoList));
        assert_eq!(w.add_item(3, amber), Err(AddRefused::ScanView));
        // Moving and removing.
        assert!(w.move_item(id, dune, true));
        assert_eq!(w.list(id).expect("list").items, vec![dune, amber]);
        assert!(!w.move_item(id, dune, true));
        assert!(!w.move_item(id, amber, false));
        assert!(w.remove_item(id, dune));
        assert!(!w.remove_item(id, dune));
        // Renaming: trimmed, never blank.
        assert!(w.rename(id, "  Momentum "));
        assert_eq!(w.list(id).expect("list").name, "Momentum");
        assert!(!w.rename(id, "   "));
        assert!(!w.rename(id, "Momentum"));
        // Full lists.
        for strike in 0..MAX_ITEMS as u32 {
            let _ = w.add_item(
                id,
                Instrument::Call {
                    strike: 20_000 + strike * 50,
                },
            );
        }
        assert_eq!(w.list(id).expect("list").items.len(), MAX_ITEMS);
        assert_eq!(
            w.add_item(id, Instrument::Put { strike: 30_000 }),
            Err(AddRefused::Full)
        );
        // Up to ten lists, and the last one stays.
        while w.add_list().is_some() {}
        assert_eq!(w.lists.len(), MAX_LISTS);
        assert_eq!(w.add_scan_view(1), None);
        let ids: Vec<u32> = w.lists.iter().map(|l| l.id).collect();
        for id in &ids[1..] {
            assert!(w.remove_list(*id));
        }
        assert!(!w.remove_list(ids[0]));
        assert_eq!(w.lists.len(), 1);
        // Scan views take a scan's name, made unique.
        let a = w.add_scan_view(1).expect("view");
        let b = w.add_scan_view(1).expect("view");
        assert_eq!(w.list(a).expect("a").name, desk::SCAN_RSI_STRONG);
        assert_eq!(
            w.list(b).expect("b").name,
            format!("{} 2", desk::SCAN_RSI_STRONG)
        );
        assert_eq!(w.add_scan_view(99), None);
        assert_eq!(w.list_or_first(Some(12_345)).map(|l| l.id), Some(ids[0]));
    }

    #[::core::prelude::v1::test]
    fn scan_rules_read_as_the_cores_conditions() {
        let rule = |indicator: &str, operator: &str, value: &[f64]| {
            ScanRule::new(indicator, operator, value, &[])
        };
        assert!(rule("rsi", "above", &[60.0]).condition().is_some());
        assert!(rule("rsi", "between", &[40.0, 60.0]).condition().is_some());
        assert!(rule("rsi", "between", &[40.0]).condition().is_none());
        assert!(rule("rsi", "sideways", &[1.0]).condition().is_none());
        assert!(rule("RSI", "above", &[1.0]).condition().is_none());
        assert!(rule("rsi", "above", &[]).condition().is_none());
        assert!(rule("rsi", "above", &[1.0, 2.0, 3.0]).condition().is_none());
        assert!(rule("rsi", "above", &[f64::NAN]).condition().is_none());
    }

    #[::core::prelude::v1::test]
    fn scans_read_in_words() {
        let rule = |indicator: &str, operator: &str, value: &[f64]| {
            ScanRule::new(indicator, operator, value, &[])
        };
        assert_eq!(rule_text(&rule("rsi", "above", &[60.0])), "RSI above 60");
        assert_eq!(
            rule_text(&rule("rsi", "between", &[40.0, 60.5])),
            "RSI between 40 and 60.5"
        );
        assert_eq!(
            rule_text(&rule("volume_spike", "above", &[1.5])),
            "Volume spike above 1.5"
        );
        assert_eq!(
            rule_text(&rule("price_breakout", "above", &[125_000.0])),
            "Price breakout above 1,25,000"
        );
        assert_eq!(
            rule_text(&rule("odd", "above", &[1.0])),
            desk::NOT_AVAILABLE
        );
        let made = ready_made_scans();
        let texts: Vec<String> = made.iter().map(scan_text).collect();
        assert_eq!(
            texts,
            [
                "RSI above 60",
                "RSI below 40",
                "EMA cross above 0",
                "MACD crossover above 0",
                "Volume spike above 1.5",
            ]
        );
        // Every refusal reads as a sentence or a label from the word list.
        for refused in [
            AddRefused::NoList,
            AddRefused::ScanView,
            AddRefused::Listed,
            AddRefused::Full,
            AddRefused::Unknown,
        ] {
            assert!(!refused.words().is_empty());
        }
    }
}
