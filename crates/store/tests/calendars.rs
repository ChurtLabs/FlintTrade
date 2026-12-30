//! The holiday lists kept as they were published.

use flinttrade_store::calendars::Calendars;
use time::macros::date;

#[test]
fn each_changed_list_is_kept_with_the_day_it_was_known() {
    let dir = tempfile::tempdir().expect("dir");
    let lists = Calendars::of_workspace(dir.path());
    assert_eq!(lists.known_on(date!(2026 - 12 - 01)).expect("none"), None);
    assert!(lists.save(date!(2026 - 12 - 01), b"one").expect("save"));
    assert!(!lists.save(date!(2026 - 12 - 05), b"one").expect("same"));
    assert!(lists.save(date!(2026 - 12 - 10), b"two").expect("save"));

    let known = |day| lists.known_on(day).expect("read").map(|(_, list)| list);
    assert_eq!(known(date!(2026 - 11 - 30)), None);
    assert_eq!(known(date!(2026 - 12 - 09)).as_deref(), Some(&b"one"[..]));
    assert_eq!(known(date!(2026 - 12 - 10)).as_deref(), Some(&b"two"[..]));
}

#[test]
fn a_second_change_on_one_day_replaces_the_first() {
    let dir = tempfile::tempdir().expect("dir");
    let lists = Calendars::of_workspace(dir.path());
    let day = date!(2026 - 12 - 01);
    assert!(lists.save(day, b"one").expect("save"));
    assert!(lists.save(day, b"two").expect("save"));
    assert_eq!(
        lists.known_on(day).expect("read"),
        Some((day, b"two".to_vec()))
    );
}
