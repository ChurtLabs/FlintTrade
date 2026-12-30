//! The overnight run: only while the markets are closed, only a few new
//! versions a week, and never past the user.

mod support;

use std::cell::{Cell, RefCell};

use flinttrade_agent::ProveError;
use flinttrade_agent::forecast::{Hours, Method as _, Weighted, questions};
use flinttrade_agent::night::{
    Challenger, Ending, Finding, Forecasters, Left, NEW_A_WEEK, Night, Playbooks, Report,
    StrategyChoosers, Week, Window, neighbours, run,
};
use flinttrade_backtest::playbooks::opening_range;
use flinttrade_backtest::proof::{self, FoldPlan, Marks, Seal, Version};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::tries::{TryHistory, TryRecord};
use flinttrade_strategy::code;
use flinttrade_strategy::file::{Clock, Setting, SettingKind, StrategyFile};
use support::{FIRST_DAY, Tries, at, market};
use time::macros::{date, time};
use time::{Date, Duration};

const NEXT: Date = date!(2024 - 01 - 02);
type Act = fn(&mut dyn TryRecord) -> Result<Finding, ProveError>;

struct Made {
    idea: &'static str,
    versions: Vec<String>,
    act: Act,
}

fn made(idea: &'static str, versions: &[&str], act: Act) -> Box<dyn Challenger> {
    Box::new(Made {
        idea,
        versions: versions.iter().map(|v| (*v).to_owned()).collect(),
        act,
    })
}

impl Challenger for Made {
    fn idea(&self) -> String {
        self.idea.into()
    }
    fn versions(&self) -> Vec<String> {
        self.versions.clone()
    }
    fn test(&self, record: &mut dyn TryRecord) -> Result<Finding, ProveError> {
        let names: Vec<&str> = self.versions.iter().map(String::as_str).collect();
        record.record(self.idea, &names)?;
        (self.act)(record)
    }
}

fn finding(passed: bool) -> Finding {
    Finding {
        version: "a".into(),
        checks: vec![("made money".into(), passed)],
    }
}

fn good(_: &mut dyn TryRecord) -> Result<Finding, ProveError> {
    Ok(finding(true))
}

fn bad(_: &mut dyn TryRecord) -> Result<Finding, ProveError> {
    Ok(finding(false))
}

fn window() -> Window {
    Window::between(at(FIRST_DAY, time!(23:55)), at(NEXT, time!(09:00))).expect("a night")
}

fn night(
    challengers: &[Box<dyn Challenger>],
    record: &mut dyn TryHistory,
    start: IstDateTime,
    stop_after: usize,
) -> (Report, Vec<Report>) {
    night_after(challengers, record, start, stop_after, &|_| None)
}

/// Runs with a clock that moves on an hour each time a test ends.
fn night_after(
    challengers: &[Box<dyn Challenger>],
    record: &mut dyn TryHistory,
    start: IstDateTime,
    stop_after: usize,
    last_tested: &dyn Fn(&str) -> Option<IstDateTime>,
) -> (Report, Vec<Report>) {
    let saved = RefCell::new(Vec::new());
    let done = Cell::new(0_usize);
    let now = || {
        let tested = saved.borrow().last().map_or(0, |r: &Report| r.tested.len());
        let hours = i64::try_from(tested).expect("few");
        IstDateTime::from_unix_millis(start.unix_millis() + hours * 3_600_000).expect("a time")
    };
    let report = run(
        challengers,
        record,
        Night {
            window: window(),
            new_a_week: NEW_A_WEEK,
            last_tested,
            now: &now,
            stopped: &|| done.get() >= stop_after,
            save: &mut |report| {
                done.set(report.tested.len());
                saved.borrow_mut().push(report.clone());
            },
        },
    )
    .expect("a report");
    (report, saved.into_inner())
}

#[test]
fn the_window_ends_at_seven_or_at_the_first_open() {
    let closed = at(FIRST_DAY, time!(23:55));
    let window = window();
    assert!(!window.holds(at(FIRST_DAY, time!(15:00))));
    assert!(window.holds(closed));
    assert!(window.holds(at(NEXT, time!(06:59))));
    assert!(!window.holds(at(NEXT, time!(07:00))));
    let early = Window::between(closed, at(NEXT, time!(06:00))).expect("a night");
    assert!(!early.holds(at(NEXT, time!(06:00))));
    // Closed at 08:00 for a 09:00 opening: the report was already due.
    assert_eq!(
        Window::between(at(NEXT, time!(08:00)), at(NEXT, time!(09:00))),
        None
    );
}

#[test]
fn each_test_is_reported_and_saved_and_nothing_starts_late() {
    let mut record = Tries::default();
    let list = [
        made("one", &["a"], good),
        made("two", &["a"], bad),
        made("three", &["a"], |_| Err(ProveError::NoVersions)),
        made("four", &["a"], good),
    ];
    // The clock reads 04:30, 05:30, 06:30 and then 07:30.
    let (report, saved) = night(&list, &mut record, at(NEXT, time!(04:30)), 99);
    assert_eq!(report.tested[0].ending, Ending::Ready(finding(true)));
    assert_eq!(report.tested[1].ending, Ending::Failed(finding(false)));
    assert!(matches!(report.tested[2].ending, Ending::Broken(_)));
    assert_eq!(report.left, [("four".to_owned(), Left::NoTime)]);
    assert!(report.finished);
    assert_eq!(saved.len(), 5);
    assert!(!saved[0].finished);
    assert!(!record.tried.contains_key("four"));
    let text = serde_json::to_string(&report).expect("json");
    assert_eq!(serde_json::from_str::<Report>(&text).expect("back"), report);
}

#[test]
fn nothing_runs_while_a_market_is_open_or_after_stop() {
    let mut record = Tries::default();
    let list = [made("one", &["a"], good), made("two", &["a"], good)];
    let (report, _) = night(&list, &mut record, at(FIRST_DAY, time!(14:00)), 99);
    assert!(report.tested.is_empty() && record.tried.is_empty());
    let (report, _) = night(&list, &mut record, at(NEXT, time!(01:00)), 1);
    assert_eq!(report.tested.len(), 1);
    assert_eq!(report.left, [("two".to_owned(), Left::Stopped)]);
}

#[test]
fn an_idea_gets_five_new_versions_a_week() {
    let start = at(NEXT, time!(01:00));
    let day = 24 * 3_600_000;
    let mut record = Tries {
        now_ms: start.unix_millis() - 3 * day,
        ..Tries::default()
    };
    record.record("one", &["a", "b", "c"]).expect("record");
    record.now_ms = start.unix_millis() - 8 * day;
    record.record("two", &["a", "b", "c"]).expect("record");
    record.now_ms = start.unix_millis();
    let new = ["d", "e", "f"];
    let list = [
        made("one", &new, good),
        made("one", &["a", "d", "e"], good),
        made("one", &["a", "b"], good),
        made("two", &new, good),
        made("three", &["a", "b", "c", "d", "e", "f"], good),
    ];
    let (report, _) = night(&list, &mut record, start, 99);
    let left = |idea: &str| (idea.to_owned(), Left::WeekFull);
    assert_eq!(report.left, [left("one"), left("three")]);
    assert_eq!(report.tested.len(), 3);
}

#[test]
fn an_idea_with_nothing_new_rests_for_a_week() {
    let start = at(NEXT, time!(01:00));
    let days = |days: i64| {
        IstDateTime::from_unix_millis(start.unix_millis() - days * 24 * 3_600_000).expect("a time")
    };
    let mut record = Tries {
        now_ms: days(6).unix_millis(),
        ..Tries::default()
    };
    for idea in ["one", "two", "three"] {
        record.record(idea, &["a"]).expect("record");
    }
    let list = [
        made("one", &["a"], good),
        made("two", &["a"], good),
        made("three", &["a", "b"], good),
    ];
    let last = |idea: &str| Some(days(if idea == "two" { 7 } else { 6 }));
    let (report, _) = night_after(&list, &mut record, start, 99, &last);
    assert_eq!(report.left, [("one".to_owned(), Left::NothingNew)]);
    assert_eq!(report.tested.len(), 2);
}

#[test]
fn only_the_new_versions_with_room_are_kept() {
    let now = at(NEXT, time!(01:00));
    let mut record = Tries {
        now_ms: now.unix_millis() - 3_600_000,
        ..Tries::default()
    };
    record.record("one", &["a", "b", "c"]).expect("record");
    let week = Week::of(&record, "one", now, NEW_A_WEEK).expect("read");
    let versions = ["d", "a", "e", "f", "c"].map(|name| (name.to_owned(), ()));
    let kept: Vec<_> = week.fit(versions.into()).into_iter().map(|v| v.0).collect();
    assert_eq!(kept, ["d", "a", "e", "c"]);
}

#[test]
fn a_test_cannot_open_the_sealed_dates_or_hide_a_try() {
    let mut record = Tries::default();
    let list = [
        made("one", &["a"], |record| {
            record.open_sealed("one", "a", NEXT)?;
            Ok(finding(true))
        }),
        made("two", &["a"], |record| {
            record.record("two", &["b"])?;
            Ok(finding(true))
        }),
        made("three", &["a"], |record| {
            record.record("one", &["a"])?;
            Ok(finding(true))
        }),
    ];
    let (report, _) = night(&list, &mut record, at(NEXT, time!(01:00)), 99);
    assert_eq!(report.tested.len(), 3);
    for tested in &report.tested {
        assert!(matches!(tested.ending, Ending::Broken(_)), "{tested:?}");
    }
    assert!(record.opened.is_empty());
    assert_eq!(record.tried["two"].len(), 1);
}

#[test]
fn a_real_forecaster_can_be_a_challenger() {
    let candles = market(260, 9, |day, _| if day % 30 < 15 { 0.0005 } else { 0.002 });
    let list: [Box<dyn Challenger>; 1] = [Box::new(Forecasters {
        name: "test".into(),
        questions: questions("A", &candles, &Hours::nse_cash(), None),
        versions: vec![Box::new(Weighted)],
        plan: FoldPlan {
            train_days: 150,
            gap_days: 5,
            test_days: 40,
            anchored: true,
        },
        sealed: FIRST_DAY + Duration::days(400),
    })];
    let mut record = Tries::default();
    let (report, _) = night(&list, &mut record, at(NEXT, time!(01:00)), 99);
    // An average can't beat itself.
    let Ending::Failed(found) = &report.tested[0].ending else {
        panic!("{:?}", report.tested[0]);
    };
    assert_eq!(found.version, Weighted.name());
    assert_eq!(record.tried["forecaster: test"].len(), 1);
}

#[test]
fn the_choosers_of_a_saved_strategy_are_tested_on_its_own_trades() {
    let candles = market(400, 9, |day, _| if day % 30 < 15 { 0.0005 } else { 0.002 });
    let file = opening_range().simple;
    let challenger = |file| StrategyChoosers {
        name: "saved strategy 3".into(),
        file,
        markets: vec![(support::share("A"), candles.clone().into())],
        questions: questions("A", &candles, &Hours::nse_cash(), None).into(),
        plan: FoldPlan {
            train_days: 100,
            gap_days: 5,
            test_days: 40,
            anchored: true,
        },
        sealed: FIRST_DAY + Duration::days(390),
    };
    let one = challenger(file.clone());
    assert_eq!(one.idea(), "chooser: saved strategy 3");
    let versions = one.versions();
    let mut other = file;
    other.exits.square_off = Clock::from_code("14:00");
    let changed = challenger(other).versions();
    // Other rules make other trades, so their choosers are new versions.
    assert!(versions.iter().all(|version| !changed.contains(version)));

    let mut record = Tries::default();
    let list: [Box<dyn Challenger>; 1] = [Box::new(one)];
    let (report, _) = night(&list, &mut record, at(NEXT, time!(01:00)), 99);
    // The prices are luck, so nothing can be learned from them.
    let Ending::Failed(found) = &report.tested[0].ending else {
        panic!("{:?}", report.tested[0]);
    };
    assert!(versions.contains(&found.version), "{found:?}");
    assert_eq!(found.checks.len(), 5);
    assert_eq!(report.tested[0].versions, versions);
    let tried = &record.tried["chooser: saved strategy 3"];
    assert_eq!(tried.len(), versions.len());
    assert_eq!(record.tried.len(), 1, "the averages are not a try");
}

#[test]
fn a_strategy_that_never_trades_is_reported_as_that() {
    let candles = market(400, 9, |_, _| 0.002);
    let mut file = opening_range().simple;
    let rules = "strategy(\"Never\", candle=\"5m\", holding=\"intraday\")\n\n\
                 def on_candle():\n    if close < 0:\n        buy(equity_percent=50)\n";
    let never = code::read(rules).expect("rules");
    let plan = FoldPlan {
        train_days: 100,
        gap_days: 5,
        test_days: 40,
        anchored: true,
    };
    let sealed = FIRST_DAY + Duration::days(390);
    let ends = |file: &StrategyFile| -> Vec<Finding> {
        let case = proof::Case {
            setup: support::share("A"),
            candles: candles.clone(),
        };
        let (cases, _) = Seal::close(vec![case], sealed);
        let list: [Box<dyn Challenger>; 2] = [
            Box::new(Playbooks {
                name: "saved strategy 3".into(),
                cases,
                versions: vec![Version::of_file("as saved", file.clone())],
                simple: Version::of_file("simple", opening_range().simple),
                plan,
                marks: Marks::default(),
            }),
            Box::new(StrategyChoosers {
                name: "saved strategy 3".into(),
                file: file.clone(),
                markets: vec![(support::share("A"), candles.clone().into())],
                questions: questions("A", &candles, &Hours::nse_cash(), None).into(),
                plan,
                sealed,
            }),
        ];
        let mut record = Tries::default();
        let (report, _) = night(&list, &mut record, at(NEXT, time!(01:00)), 99);
        let ended = report.tested.into_iter().map(|tested| match tested.ending {
            Ending::Failed(found) => found,
            other => panic!("{other:?}"),
        });
        ended.collect()
    };
    let only = [("made a trade".to_owned(), false)];
    let found = ends(&never);
    assert_eq!(found[0].version, "as saved");
    assert_eq!(found[0].checks, only);
    assert_eq!(found[1].version, "", "no chooser had anything to choose");
    assert_eq!(found[1].checks, only);

    // One that trades gets the checks themselves.
    file.name = "Trades".into();
    let found = ends(&file);
    assert_eq!((found[0].checks.len(), found[1].checks.len()), (9, 5));
}

#[test]
fn neighbours_are_one_step_away_and_inside_the_range() {
    let mut file = opening_range().simple;
    file.settings = vec![Setting {
        name: "length".into(),
        label: None,
        comment: None,
        kind: SettingKind::Whole {
            value: 10,
            min: Some(10),
            max: Some(20),
            step: Some(5),
        },
    }];
    let found = neighbours(&file);
    assert_eq!(found.len(), 1, "5 is below the lowest");
    let (name, changed) = &found[0];
    assert!(name.starts_with("length 15 ("), "{name}");
    assert_eq!(neighbours(&file), found, "the same rules keep their name");
    assert_ne!(changed, &file);
}
