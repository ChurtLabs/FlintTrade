//! Companies' events: what NSE said, and when.
#![allow(clippy::unwrap_used, reason = "tests")]

use flinttrade_core::data::nse_events::{Event, EventKind};
use flinttrade_core::ist::IstDateTime;
use flinttrade_store::events::{Events, Told};
use tempfile::TempDir;
use time::Date;
use time::macros::{date, time};

const MONDAY: Date = date!(2026 - 12 - 28);
const TUESDAY: Date = date!(2026 - 12 - 29);

fn action(day: Option<Date>) -> Event {
    Event {
        symbol: "IOC".to_owned(),
        kind: EventKind::Action,
        day,
        record_day: Some(date!(2026 - 12 - 30)),
        moved_from: None,
        purpose: "INT DIV - RS 3 PER SH".to_owned(),
    }
}

fn told(event: Event, first: Date, last: Date) -> Told {
    Told {
        event,
        first,
        last,
        replaced: false,
    }
}

#[test]
fn an_event_says_from_when_until_when_it_was_told() {
    let folder = TempDir::new().unwrap();
    let mut store = Events::open(folder.path()).unwrap();
    let dated = action(Some(date!(2026 - 12 - 30)));
    let undated = action(None);
    let noon = IstDateTime::new(date!(2026 - 12 - 30), time!(12:00));
    let monday = [dated.clone(), undated.clone()];
    store.save(MONDAY, noon, &monday).unwrap();
    // Read again, it is still one event.
    store.save(MONDAY, noon, &monday).unwrap();
    store
        .save(TUESDAY, noon, std::slice::from_ref(&dated))
        .unwrap();
    drop(store);

    let store = Events::open(folder.path()).unwrap();
    let days = (MONDAY, TUESDAY);
    let read = |symbol, days, as_of| store.read(symbol, days, as_of).unwrap();
    assert_eq!(
        read("IOC", days, noon),
        [
            told(dated.clone(), MONDAY, TUESDAY),
            Told {
                replaced: true,
                ..told(undated.clone(), MONDAY, MONDAY)
            },
        ]
    );
    // During Tuesday, Tuesday's file was not out.
    let tuesday = IstDateTime::new(TUESDAY, time!(12:00));
    assert_eq!(
        read("IOC", days, tuesday),
        [
            told(dated.clone(), MONDAY, MONDAY),
            told(undated, MONDAY, MONDAY),
        ]
    );
    assert_eq!(
        read("IOC", (TUESDAY, TUESDAY), noon),
        [told(dated, MONDAY, TUESDAY)]
    );
    assert_eq!(read("ITC", days, noon), []);
    assert_eq!(store.missing(days).unwrap(), []);
}

#[test]
fn what_is_coming_is_of_every_company_and_only_of_the_days_asked() {
    let folder = TempDir::new().unwrap();
    let mut store = Events::open(folder.path()).unwrap();
    let noon = IstDateTime::new(date!(2026 - 12 - 30), time!(12:00));
    let ioc = action(Some(date!(2026 - 12 - 30)));
    let bel = Event {
        symbol: "BEL".to_owned(),
        ..ioc.clone()
    };
    let later = action(Some(date!(2027 - 2 - 1)));
    let rows = [ioc.clone(), bel.clone(), later, action(None)];
    store.save(MONDAY, noon, &rows).unwrap();
    // On Tuesday only IOC's still stands.
    store
        .save(TUESDAY, noon, std::slice::from_ref(&ioc))
        .unwrap();
    let days = (TUESDAY, date!(2027 - 1 - 28));
    assert_eq!(
        store.coming(days, (MONDAY, TUESDAY), noon).unwrap(),
        [
            Told {
                replaced: true,
                ..told(bel, MONDAY, MONDAY)
            },
            told(ioc, MONDAY, TUESDAY),
        ]
    );
}

/// Whether each of IOC's events is replaced, by its purpose.
fn replaced(store: &Events, as_of: IstDateTime) -> Vec<(String, bool)> {
    let told = store.read("IOC", (MONDAY, MONDAY), as_of).unwrap();
    told.into_iter()
        .map(|told| (told.event.purpose, told.replaced))
        .collect()
}

#[test]
fn an_action_gone_before_its_day_is_replaced() {
    let folder = TempDir::new().unwrap();
    let mut store = Events::open(folder.path()).unwrap();
    let now = IstDateTime::new(date!(2027 - 1 - 5), time!(12:00));
    let named = |purpose: &str, day| Event {
        purpose: purpose.to_owned(),
        ..action(Some(day))
    };
    // Its correction is first listed on the ex-day itself.
    let corrected = named("DIV - RS 10", date!(2026 - 12 - 30));
    let done = named("DIV - RS 2", TUESDAY);
    store.save(MONDAY, now, &[corrected, done]).unwrap();
    let both = |first| {
        vec![
            ("DIV - RS 2".to_owned(), false),
            ("DIV - RS 10".to_owned(), first),
        ]
    };
    assert_eq!(replaced(&store, now), both(false));
    // A day NSE did not trade lists nothing, and replaces nothing.
    store.save(TUESDAY, now, &[]).unwrap();
    assert_eq!(replaced(&store, now), both(false));
    let correct = named("DIV - RS 1", date!(2026 - 12 - 30));
    store.save(date!(2026 - 12 - 30), now, &[correct]).unwrap();
    assert_eq!(replaced(&store, now), both(true));
    let before = IstDateTime::new(date!(2026 - 12 - 30), time!(12:00));
    assert_eq!(replaced(&store, before), both(false));
}

#[test]
fn a_moved_meeting_replaces_the_one_on_its_old_day() {
    let folder = TempDir::new().unwrap();
    let mut store = Events::open(folder.path()).unwrap();
    let now = IstDateTime::new(date!(2027 - 1 - 5), time!(12:00));
    let meeting = |day, moved_from, purpose: &str| Event {
        kind: EventKind::Meeting,
        record_day: None,
        moved_from,
        purpose: purpose.to_owned(),
        ..action(Some(day))
    };
    let old = date!(2027 - 1 - 2);
    let first = meeting(old, None, "first");
    store.save(MONDAY, now, &[first]).unwrap();
    let other = meeting(date!(2027 - 1 - 9), None, "other");
    store.save(TUESDAY, now, &[other]).unwrap();
    assert_eq!(replaced(&store, now), [("first".to_owned(), false)]);
    let moved = meeting(date!(2027 - 1 - 4), Some(old), "moved");
    store.save(date!(2026 - 12 - 30), now, &[moved]).unwrap();
    assert_eq!(replaced(&store, now), [("first".to_owned(), true)]);
}

#[test]
fn a_days_actions_are_of_every_company_and_unknown_when_nothing_was_told() {
    let folder = TempDir::new().unwrap();
    let mut store = Events::open(folder.path()).unwrap();
    let wednesday = date!(2026 - 12 - 30);
    let noon = IstDateTime::new(wednesday, time!(12:00));
    let itc = Event {
        symbol: "ITC".to_owned(),
        ..action(Some(date!(2026 - 12 - 31)))
    };
    let told = [action(Some(wednesday)), action(None), itc];
    store.save(MONDAY, noon, &told).unwrap();
    let days = (wednesday, wednesday);
    let ioc = || ("IOC".to_owned(), action(None).purpose);
    assert_eq!(
        store.actions(days, (MONDAY, TUESDAY)).unwrap(),
        Some(vec![ioc()])
    );
    let both = (wednesday, date!(2026 - 12 - 31));
    let found = store.actions(both, (MONDAY, MONDAY)).unwrap().unwrap();
    assert_eq!(found.len(), 2);
    let quiet = date!(2027 - 1 - 5);
    let none = store.actions((quiet, quiet), (MONDAY, MONDAY)).unwrap();
    assert_eq!(none, Some(vec![]));
    assert_eq!(store.actions(days, (TUESDAY, TUESDAY)).unwrap(), None);
}
