//! Recorded prices: what is written is what is read back, whatever stops
//! the recorder part way.
#![allow(clippy::unwrap_used, clippy::expect_used, reason = "tests")]

use std::fs;
use std::io::Write as _;
use std::path::Path;

use flinttrade_core::ist::IstDateTime;
use flinttrade_feed::model::{DepthLevel, Detail, Greeks, Quote};
use flinttrade_recordings::{Event, NseList, Recorded, Recordings};
use tempfile::TempDir;
use time::Date;
use time::macros::{date, time};

const DAY: Date = date!(2026 - 12 - 29);

fn at(second: u8) -> IstDateTime {
    let clock = time!(10:30:00.250).replace_second(second).unwrap();
    IstDateTime::new(DAY, clock)
}

fn quote(instrument: &str, last: &str) -> Quote {
    Quote {
        instrument: instrument.parse().unwrap(),
        detail: Some(Detail::Last),
        last_price: Some(last.parse().unwrap()),
        last_quantity: Some(75),
        last_traded_at: Some(at(0)),
        previous_close: None,
        volume: None,
        open_interest: None,
        greeks: None,
        depth: Vec::new(),
    }
}

fn full_quote() -> Quote {
    let level = |bid: Option<&str>, ask: Option<&str>| DepthLevel {
        bid_price: bid.map(|p| p.parse().unwrap()),
        bid_quantity: 1500,
        ask_price: ask.map(|p| p.parse().unwrap()),
        ask_quantity: 0,
    };
    Quote {
        detail: Some(Detail::Depth),
        previous_close: Some("90.0975".parse().unwrap()),
        volume: Some(u64::from(u32::MAX) * 4),
        open_interest: Some(0),
        greeks: Some(Greeks {
            iv: 14.25,
            delta: -0.21,
            gamma: 0.000_000_12,
            theta: -11.4,
            vega: 0.1 + 0.2,
        }),
        depth: vec![
            level(Some("90.12"), Some("90.1275")),
            level(None, Some("90.13")),
            level(Some("90.11"), None),
        ],
        ..quote("CDS:1234", "90.1225")
    }
}

fn recorded(second: u8, event: Event) -> Recorded {
    Recorded {
        at: at(second),
        broker: "upstox".into(),
        feed: 1,
        event,
    }
}

fn seen(second: u8, quote: Quote) -> Recorded {
    let snapshot = false;
    recorded(second, Event::Quote { quote, snapshot })
}

fn write(store: &Recordings, day: Date, rows: &[Recorded]) -> std::path::PathBuf {
    let mut part = store.begin(day).unwrap();
    for row in rows {
        part.write(row).unwrap();
    }
    part.finish().unwrap()
}

fn read(store: &Recordings, day: Date) -> Vec<Recorded> {
    let mut rows = Vec::new();
    store.replay(day, None, |row| rows.push(row)).unwrap();
    rows
}

fn rig() -> (TempDir, Recordings) {
    let folder = TempDir::new().unwrap();
    let store = Recordings::of_workspace(folder.path());
    (folder, store)
}

#[test]
fn every_field_reads_back_as_it_was_written() {
    let (_folder, store) = rig();
    let rows = [
        recorded(1, Event::Connected),
        recorded(
            2,
            Event::Quote {
                quote: full_quote(),
                snapshot: true,
            },
        ),
        seen(3, quote("NSE_INDEX:Nifty 50", "24123.47")),
        seen(4, quote("NSE:INE669E01016", "7.43")),
        recorded(5, Event::Unsubscribed("NSE:INE669E01016".parse().unwrap())),
        recorded(6, Event::Lost),
        Recorded {
            broker: String::new(),
            feed: 0,
            ..recorded(7, Event::Missed)
        },
    ];
    let packed = store.pack(&write(&store, DAY, &rows)).unwrap().unwrap();
    assert_eq!((packed.rows, packed.skipped), (7, 0));
    let back = read(&store, DAY);
    assert_eq!(back, rows);
    // The text too: 7.43, not 7.4300.
    let Event::Quote { quote, .. } = &back[3].event else {
        panic!("a quote")
    };
    assert_eq!(quote.last_price.unwrap().to_string(), "7.43");
}

#[test]
fn parts_read_in_the_order_they_were_written() {
    let (_folder, store) = rig();
    for second in 1..=12 {
        let price = format!("{second}.05");
        let path = write(&store, DAY, &[seen(second, quote("NFO:1", &price))]);
        store.pack(&path).unwrap();
    }
    let order: Vec<_> = read(&store, DAY).iter().map(|row| row.at).collect();
    assert_eq!(order, (1..=12).map(at).collect::<Vec<_>>());
}

#[test]
fn one_instrument_reads_with_the_gaps_in_the_feed() {
    let (_folder, store) = rig();
    let rows = [
        seen(1, quote("NFO:1", "1.05")),
        seen(2, quote("NFO:2", "2.05")),
        recorded(3, Event::Lost),
        recorded(4, Event::Connected),
        seen(5, quote("NFO:1", "1.10")),
        recorded(6, Event::Unsubscribed("NFO:2".parse().unwrap())),
        recorded(7, Event::Unsubscribed("NFO:1".parse().unwrap())),
    ];
    store.pack(&write(&store, DAY, &rows)).unwrap();
    let mut back = Vec::new();
    let wanted = "NFO:1".parse().unwrap();
    store
        .replay(DAY, Some(&wanted), |row| back.push(row))
        .unwrap();
    assert_eq!(
        back,
        [&rows[0], &rows[2], &rows[3], &rows[4], &rows[6]].map(Clone::clone)
    );
}

#[test]
fn a_part_cut_off_by_a_crash_keeps_every_whole_line() {
    let (_folder, store) = rig();
    let rows = [
        seen(1, quote("NFO:1", "1.05")),
        seen(2, quote("NFO:1", "1.10")),
    ];
    let path = write(&store, DAY, &rows);
    let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
    file.write_all(b"quote,upstox,1,17975700").unwrap();
    drop(file);
    // What the next start finds.
    assert_eq!(store.unpacked().unwrap(), std::slice::from_ref(&path));
    store.pack(&path).unwrap();
    assert_eq!(read(&store, DAY), rows);
    assert!(store.unpacked().unwrap().is_empty());
}

#[test]
fn a_damaged_line_costs_only_itself() {
    let (_folder, store) = rig();
    let rows = [
        seen(1, quote("NFO:1", "1.05")),
        seen(2, quote("NFO:1", "1.10")),
    ];
    let path = write(&store, DAY, &rows);
    let text = fs::read_to_string(&path).unwrap();
    let (first, second) = text.split_once('\n').unwrap();
    fs::write(
        &path,
        format!("{first}\nquote,upstox,1,not-a-time\n{second}"),
    )
    .unwrap();
    let packed = store.pack(&path).unwrap().unwrap();
    assert_eq!((packed.rows, packed.skipped), (2, 1));
    assert_eq!(read(&store, DAY), rows);
}

#[test]
fn a_part_packed_just_before_a_crash_is_not_read_twice() {
    let (_folder, store) = rig();
    let path = write(&store, DAY, &[seen(1, quote("NFO:1", "1.05"))]);
    let text = fs::read(&path).unwrap();
    store.pack(&path).unwrap();
    // The crash came before the written lines were removed.
    fs::write(&path, text).unwrap();
    assert_eq!(store.pack(&path).unwrap().map(|p| p.rows), Some(1));
    assert_eq!(read(&store, DAY).len(), 1);
    assert!(!path.exists());
}

#[test]
fn an_empty_part_leaves_nothing() {
    let (_folder, store) = rig();
    let path = write(&store, DAY, &[]);
    assert!(store.pack(&path).unwrap().is_none());
    assert!(!path.exists());
    assert!(store.days().unwrap().is_empty());
}

#[test]
fn the_oldest_days_go_first_and_never_today() {
    let (_folder, store) = rig();
    let days = [
        date!(2026 - 12 - 24),
        date!(2026 - 12 - 28),
        date!(2026 - 12 - 29),
    ];
    for day in days {
        store
            .pack(&write(&store, day, &[seen(1, quote("NFO:1", "1.05"))]))
            .unwrap();
    }
    assert_eq!(store.days().unwrap(), days);
    let each = store.bytes().unwrap() / 3;
    assert!(each > 0);

    assert!(store.trim(each * 3, DAY).unwrap().is_empty());
    assert_eq!(store.trim(each * 2, DAY).unwrap(), [days[0]]);
    // Room for nothing: today still stays.
    assert_eq!(store.trim(0, DAY).unwrap(), [days[1]]);
    assert_eq!(store.days().unwrap(), [DAY]);
}

#[test]
fn trimming_removes_only_recorded_days() {
    let (folder, store) = rig();
    store
        .pack(&write(
            &store,
            date!(2026 - 12 - 24),
            &[seen(1, quote("NFO:1", "1.05"))],
        ))
        .unwrap();
    let root = folder.path().join("recordings");
    fs::create_dir(root.join("my notes")).unwrap();
    fs::write(root.join("my notes/2026-12-24.txt"), "keep").unwrap();
    store.trim(0, DAY).unwrap();
    assert!(root.join("my notes/2026-12-24.txt").exists());
    assert!(!root.join("2026-12-24").exists());
}

#[cfg(unix)]
#[test]
fn recordings_are_private_to_the_user() {
    use std::os::unix::fs::PermissionsExt as _;
    let (folder, store) = rig();
    let path = write(&store, DAY, &[seen(1, quote("NFO:1", "1.05"))]);
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&path), 0o600);
    assert_eq!(mode(&folder.path().join("recordings")), 0o700);
    let packed = store.pack(&path).unwrap().unwrap();
    assert_eq!(mode(&packed.path), 0o600);
}

#[test]
fn a_folder_name_is_never_read_as_a_pattern() {
    let folder = TempDir::new().unwrap();
    // Windows allows no `*` in a name.
    let star = if cfg!(windows) { "" } else { "*" };
    let name = format!("my [old] files{star} it's");
    let store = Recordings::of_workspace(&folder.path().join(name));
    let rows = [seen(1, quote("NFO:1", "1.05"))];
    store.pack(&write(&store, DAY, &rows)).unwrap();
    assert_eq!(read(&store, DAY), rows);
}

#[test]
fn a_broker_name_cannot_break_a_line() {
    let (_folder, store) = rig();
    let mut part = store.begin(DAY).unwrap();
    for name in ["", "a,b", "a\nb"] {
        let mut row = seen(1, quote("NFO:1", "1.05"));
        row.broker = name.into();
        assert!(part.write(&row).is_err(), "{name:?}");
    }
    assert_eq!(part.bytes(), 0);
}

#[test]
fn a_days_contract_files_are_kept_with_it_and_leave_with_it() {
    let (folder, store) = rig();
    let old = date!(2026 - 12 - 24);
    assert_eq!(store.newest_contracts("NSE").unwrap(), None);
    store.save_contracts(old, "NSE", b"first").unwrap();
    store.save_contracts(old, "NSE", b"corrected").unwrap();
    store.save_contracts(DAY, "NSE", b"today").unwrap();
    store.save_contracts(old, "BSE", b"bse").unwrap();
    assert_eq!(store.days().unwrap(), [old, DAY]);
    assert_eq!(
        store.newest_contracts("NSE").unwrap(),
        Some((DAY, b"today".to_vec()))
    );
    assert_eq!(
        store.newest_contracts("BSE").unwrap(),
        Some((old, b"bse".to_vec()))
    );
    // One cut short by a crash counts and leaves too; the user's own stays.
    let old_day = folder.path().join("recordings/2026-12-24");
    fs::write(old_day.join("contracts-NSE.json.gz.saving"), "cut").unwrap();
    fs::write(old_day.join("contracts-mine.json.gz"), "keep").unwrap();
    assert_eq!(store.bytes().unwrap(), 9 + 3 + 5 + 3);
    assert_eq!(store.trim(5, DAY).unwrap(), [old]);
    let left: Vec<_> = fs::read_dir(&old_day)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(left, ["contracts-mine.json.gz"]);
    assert_eq!(store.newest_contracts("BSE").unwrap(), None);
}

#[test]
fn nses_lists_are_kept_with_the_day_they_were_made() {
    let (_folder, store) = rig();
    let old = date!(2026 - 12 - 24);
    store.save_nse_list(old, NseList::Bands, b"old").unwrap();
    store
        .save_nse_list(DAY, NseList::Bands, b"tonight")
        .unwrap();
    store
        .save_nse_list(old, NseList::Surveillance, b"watch")
        .unwrap();
    // The evening's list is for the next session, not the day itself.
    assert_eq!(
        store.newest_nse_list(NseList::Bands, DAY).unwrap(),
        Some((old, b"old".to_vec()))
    );
    assert_eq!(store.newest_nse_list(NseList::Bands, old).unwrap(), None);
    assert_eq!(store.bytes().unwrap(), 3 + 7 + 5);
    assert_eq!(store.trim(7, DAY).unwrap(), [old]);
    assert_eq!(
        store.newest_nse_list(NseList::Surveillance, DAY).unwrap(),
        None
    );
}
