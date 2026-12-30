//! Reports on this computer: what they hold, and the user's choice.

use std::fs;

use flinttrade_report::crash::record_crashes;
use flinttrade_report::{App, Broker, Choice, Facts, Mode, ReportError, Reports, Screen};

fn problem() -> Facts {
    Facts {
        screen: Some(Screen::Order),
        code: Some("order_rule_blocked".to_owned()),
        broker: Some(Broker::Dhan),
        broker_code: Some("DH-905".to_owned()),
        mode: Some(Mode::Practice),
        ..Facts::default()
    }
}

#[test]
fn a_report_holds_the_allowed_facts_and_the_cleaned_note() {
    let dir = tempfile::tempdir().expect("dir");
    let reports = Reports::at(dir.path().join("reports"));
    let report = reports
        .write(problem(), "Order for AB1234 never came back")
        .expect("report");
    let text = report.text();
    let mut lines = text.lines();
    assert_eq!(
        lines.next(),
        Some(format!("FlintTrade report: {}", report.number).as_str())
    );
    assert!(
        lines
            .next()
            .is_some_and(|line| line.starts_with("Version: "))
    );
    assert!(
        lines
            .next()
            .is_some_and(|line| line.starts_with("System: "))
    );
    assert_eq!(
        lines.collect::<Vec<_>>(),
        [
            "What: a problem",
            "Screen: Order",
            "Error: order_rule_blocked",
            "Broker: Dhan",
            "Broker's error: DH-905",
            "Mode: Practice",
            "",
            "Order for [number] never came back",
        ]
    );
    let link = report.github_issue();
    let form = format!("{}/issues/new?title=", flinttrade_core::repository::url());
    assert!(link.starts_with(&form), "{link}");
    assert!(!link.contains([' ', '\n', '#']), "{link}");

    let changed = reports.add_note(&report.number, "ask asha@example.com");
    assert!(changed.expect("note").text().ends_with("\nask [email]\n"));
}

#[test]
fn a_crash_says_where_and_never_the_message_and_never_twice() {
    let dir = tempfile::tempdir().expect("dir");
    let folder = dir.path().join("reports");
    record_crashes(App::Engine, folder.clone());
    for _ in 0..3 {
        let _ = std::thread::spawn(|| panic!("order for AB1234 at 25000")).join();
    }
    let _ = std::panic::take_hook();
    let reports = Reports::at(folder);
    let waiting = reports.waiting();
    assert_eq!(waiting.len(), 1);
    let text = waiting[0].text();
    assert!(text.contains("What: a crash in the engine\n"), "{text}");
    assert!(text.contains("Where in the code: "), "{text}");
    assert!(
        !text.contains("AB1234") && !text.contains("25000"),
        "{text}"
    );

    reports.choose(Choice::Never).expect("choose");
    assert!(
        reports.waiting().is_empty(),
        "turning reports off deletes them"
    );
    let refused = reports.crashed(Facts {
        crash: Some(App::Desk),
        ..Facts::default()
    });
    assert!(matches!(refused, Err(ReportError::Off)));
    assert!(
        reports.write(problem(), "").is_ok(),
        "the user can still write one"
    );
}

#[test]
fn the_user_asks_first_until_they_choose() {
    let dir = tempfile::tempdir().expect("dir");
    let reports = Reports::at(dir.path().to_owned());
    assert_eq!(reports.settings().choice, Choice::Ask);
    assert!(!reports.settings().chosen);
    reports.choose(Choice::Send).expect("choose");
    assert_eq!(reports.settings().choice, Choice::Send);
    assert!(reports.settings().chosen);
    fs::write(dir.path().join("settings.json"), "{").expect("damage");
    assert_eq!(reports.settings().choice, Choice::Ask);
}

#[test]
fn a_sent_report_is_kept_and_a_deleted_one_is_gone() {
    let dir = tempfile::tempdir().expect("dir");
    let reports = Reports::at(dir.path().to_owned());
    let sent = reports.write(problem(), "").expect("report");
    let deleted = reports.write(problem(), "").expect("report");
    assert_ne!(sent.number, deleted.number);
    reports.mark_sent(&sent.number).expect("sent");
    reports.delete(&deleted.number).expect("deleted");
    assert!(reports.waiting().is_empty());
    let kept = reports.find(&sent.number).expect("kept");
    assert!(kept.sent);
    assert_eq!(kept.report.text(), sent.text());
    for number in [deleted.number.as_str(), "../settings", ""] {
        assert!(matches!(reports.find(number), Err(ReportError::NotFound)));
        assert!(matches!(reports.delete(number), Err(ReportError::NotFound)));
    }
}

#[test]
fn only_so_many_can_wait() {
    let dir = tempfile::tempdir().expect("dir");
    let reports = Reports::at(dir.path().to_owned());
    for _ in 0..20 {
        reports.write(problem(), "").expect("report");
    }
    assert!(matches!(
        reports.write(problem(), ""),
        Err(ReportError::Full)
    ));
}
