//! The order limits' database: what it keeps through a restart, and that it
//! answers with an error, not a default, when it cannot be read.

use flinttrade_core::Decimal;
use flinttrade_core::ai_orders::AiSource;
use flinttrade_core::codes::Product;
use flinttrade_core::safety::daily::{Effect, Latch, State};
use flinttrade_core::safety::limits::OrderLimits;
use flinttrade_core::safety::overtrading::{GuardRecord, SymbolRecord};
use flinttrade_store::order_limits::{
    AiEnd, AiEnding, AiPermission, DB_NAME, ExitReached, ExitReason, GroupLeg, GroupReached,
    GroupReason, GroupStop, KillPress, OrderLimitsDb, OrderLimitsError, PositionExit, SavedLimits,
    USER_VERSION, ai_account,
};
use time::macros::date;

fn file() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join(DB_NAME);
    (dir, path)
}

#[test]
fn the_last_change_is_in_force() {
    let (_dir, path) = file();
    let db = OrderLimitsDb::open(&path).expect("open");
    let start = SavedLimits {
        limits: OrderLimits::START,
        changed_ms: None,
    };
    assert_eq!(db.limits().expect("read"), start);

    let mut limits = OrderLimits::START;
    limits.lots.user = 8;
    db.save_limits(&limits, 1, date!(2026 - 07 - 28))
        .expect("save");
    limits.loss_pause_pct = Decimal::new(25, 1);
    db.save_limits(&limits, 2, date!(2026 - 07 - 28))
        .expect("save");
    drop(db);

    let db = OrderLimitsDb::open(&path).expect("open again");
    let saved = SavedLimits {
        limits,
        changed_ms: Some(2),
    };
    assert_eq!(db.limits().expect("read"), saved);
}

#[test]
fn limits_that_do_not_read_are_an_error() {
    let (_dir, path) = file();
    let db = OrderLimitsDb::open(&path).expect("open");
    db.connection()
        .execute(
            "INSERT INTO limits_changes (limits, changed_ms) VALUES ('{\"lots_per_order\": 501}', 1)",
            [],
        )
        .expect("write");
    assert!(matches!(
        db.limits(),
        Err(OrderLimitsError::Unreadable("limit"))
    ));
}

#[test]
fn a_day_keeps_its_opening_money_and_its_latches() {
    let (_dir, path) = file();
    let db = OrderLimitsDb::open(&path).expect("open");
    let (monday, tuesday) = (date!(2026 - 12 - 28), date!(2026 - 12 - 29));
    let freeze = |capital: i64| Effect {
        freeze: Some(Decimal::from(capital)),
        latch: None,
    };
    let latch = |latch| Effect {
        freeze: None,
        latch: Some(latch),
    };
    assert_eq!(db.day("a", monday).expect("read"), None);
    // Nothing to set a latch on.
    assert!(db.apply_day("a", monday, latch(Latch::Pause)).is_err());

    db.apply_day("a", monday, freeze(200_000)).expect("freeze");
    db.apply_day("a", monday, freeze(1)).expect("kept");
    db.apply_day("a", monday, latch(Latch::Pause))
        .expect("pause");
    let mut state = State::frozen(Decimal::from(200_000));
    state.paused = true;
    assert_eq!(db.day("a", monday).expect("read"), Some(state.clone()));
    db.apply_day("a", monday, latch(Latch::HardStop))
        .expect("close");
    state.killed = true;
    drop(db);

    let db = OrderLimitsDb::open(&path).expect("open again");
    assert_eq!(db.day("a", monday).expect("read"), Some(state));
    assert_eq!(db.day("a", tuesday).expect("read"), None);
    assert_eq!(db.day("b", monday).expect("read"), None);
    db.clear_day("a", monday).expect("clear");
    assert_eq!(db.day("a", monday).expect("read"), None);
}

#[test]
fn each_accounts_guard_is_kept() {
    let (_dir, path) = file();
    let db = OrderLimitsDb::open(&path).expect("open");
    let mut record = GuardRecord {
        symbols: vec![SymbolRecord {
            symbol: "NIFTY29DEC26FUT".to_owned(),
            last_order_ms: Some(1_000),
            count: 1,
            counted_on: Some("2026-12-28".to_owned()),
        }],
        consecutive_losses: 2,
        pause_until_ms: None,
    };
    db.save_guard("a", &record).expect("save");
    record.consecutive_losses = 3;
    db.save_guard("a", &record).expect("save");
    db.save_guard("b", &record).expect("save");
    drop(db);

    let db = OrderLimitsDb::open(&path).expect("open again");
    let both = vec![("a".to_owned(), record.clone()), ("b".to_owned(), record)];
    assert_eq!(db.guards().expect("read"), both);
}

#[test]
fn a_groups_stop_is_kept_and_its_number_is_never_used_again() {
    let (_dir, path) = file();
    let db = OrderLimitsDb::open(&path).expect("open");
    let mut stop = GroupStop {
        name: "Pair".to_owned(),
        legs: vec![GroupLeg {
            exchange: "NSE".to_owned(),
            symbol: "TCS".to_owned(),
            product: Product::Mis,
            bought: true,
            realised_before: Decimal::new(1_005, 2),
            ended: None,
        }],
        loss: Some(Decimal::from(500)),
        profit: None,
        set_ms: 1,
        reached: None,
        finished_ms: None,
    };
    let id = db.add_group_stop(&stop).expect("add");
    stop.reached = Some(GroupReached {
        reason: GroupReason::Loss,
        pnl: Decimal::from(-501),
        at_ms: 2,
    });
    db.save_group_stop(id, Some(&stop)).expect("save");
    drop(db);

    let db = OrderLimitsDb::open(&path).expect("open again");
    assert_eq!(db.group_stops().expect("read"), vec![(id, stop.clone())]);
    db.save_group_stop(id, None).expect("remove");
    assert_eq!(db.group_stops().expect("read"), vec![]);
    assert!(db.add_group_stop(&stop).expect("add") > id);
}

#[test]
fn a_file_from_before_group_stops_opens() {
    let (_dir, path) = file();
    let db = OrderLimitsDb::open(&path).expect("open");
    db.connection()
        .execute_batch("DROP TABLE group_stops; PRAGMA user_version = 3")
        .expect("write");
    drop(db);
    let db = OrderLimitsDb::open(&path).expect("open again");
    assert_eq!(db.group_stops().expect("read"), vec![]);
}

#[test]
fn a_positions_exit_is_kept_and_its_number_is_never_used_again() {
    let (_dir, path) = file();
    let db = OrderLimitsDb::open(&path).expect("open");
    let mut exit = PositionExit {
        exchange: "NSE".to_owned(),
        symbol: "TCS".to_owned(),
        product: Product::Mis,
        bought: true,
        units: Some(5),
        entry: Some("SB-1".to_owned()),
        stop: None,
        target: Some(Decimal::from(3_200)),
        stop_gap: Some(Decimal::new(1_250, 2)),
        target_gap: None,
        at_ms: Some(1_000),
        set_ms: 1,
        reached: None,
        finished_ms: None,
    };
    let id = db.add_position_exit(&exit).expect("add");
    exit.reached = Some(ExitReached {
        reason: ExitReason::Time,
        price: None,
        at_ms: 1_001,
    });
    db.save_position_exit(id, Some(&exit)).expect("save");
    drop(db);

    let db = OrderLimitsDb::open(&path).expect("open again");
    assert_eq!(db.position_exits().expect("read"), vec![(id, exit.clone())]);
    db.save_position_exit(id, None).expect("remove");
    assert_eq!(db.position_exits().expect("read"), vec![]);
    assert!(db.add_position_exit(&exit).expect("add") > id);
}

#[test]
fn a_file_from_before_position_exits_opens() {
    let (_dir, path) = file();
    let db = OrderLimitsDb::open(&path).expect("open");
    db.connection()
        .execute_batch("DROP TABLE position_exits; PRAGMA user_version = 4")
        .expect("write");
    drop(db);
    let db = OrderLimitsDb::open(&path).expect("open again");
    assert_eq!(db.position_exits().expect("read"), vec![]);
}

#[test]
fn a_paused_account_stays_paused_until_it_is_let_in_again() {
    let (_dir, path) = file();
    let db = OrderLimitsDb::open(&path).expect("open");
    db.save_account_pause("upstox:B", Some(5)).expect("paused");
    db.save_account_pause("dhan:A", Some(6)).expect("paused");
    db.save_account_pause("upstox:B", Some(7)).expect("again");
    drop(db);
    let db = OrderLimitsDb::open(&path).expect("open");
    assert_eq!(db.account_pauses().expect("read"), ["dhan:A", "upstox:B"]);
    db.save_account_pause("dhan:A", None).expect("let in");
    assert_eq!(db.account_pauses().expect("read"), ["upstox:B"]);
}

#[test]
fn a_newer_file_is_refused() {
    let (_dir, path) = file();
    let db = OrderLimitsDb::open(&path).expect("open");
    db.connection()
        .execute_batch(&format!("PRAGMA user_version = {}", USER_VERSION + 1))
        .expect("write");
    drop(db);
    assert!(matches!(
        OrderLimitsDb::open(&path),
        Err(OrderLimitsError::Newer(newer)) if newer == USER_VERSION + 1
    ));
}

#[test]
fn a_close_that_is_not_finished_is_remembered_until_it_is() {
    let (_dir, path) = file();
    let db = OrderLimitsDb::open(&path).expect("open");
    let day = date!(2026 - 12 - 28);
    let closing = Effect {
        freeze: Some(Decimal::from(200_000)),
        latch: Some(Latch::HardStop),
    };
    db.apply_day("a", day, closing).expect("closing");
    drop(db);
    let db = OrderLimitsDb::open(&path).expect("open again");
    assert_eq!(db.unfinished_closes().expect("read"), ["a"]);
    db.close_finished("a").expect("finished");
    assert!(db.unfinished_closes().expect("read").is_empty());
    assert!(db.day("a", day).expect("read").expect("day").killed);
}

#[test]
fn a_press_of_the_kill_switch_is_kept_until_it_is_turned_off() {
    let (_dir, path) = file();
    let db = OrderLimitsDb::open(&path).expect("open");
    assert_eq!(db.kill_press().expect("read"), None);
    let mut press = KillPress {
        reason: "Pressed on the desk".to_owned(),
        pressed_ms: 1_800_000_000_000,
        closing: false,
        live: false,
        journalled: false,
    };
    db.save_kill_press(Some(&press)).expect("stop");
    press.closing = true;
    db.save_kill_press(Some(&press)).expect("close");
    drop(db);
    let db = OrderLimitsDb::open(&path).expect("open again");
    assert_eq!(db.kill_press().expect("read"), Some(press));
    db.save_kill_press(None).expect("off");
    assert_eq!(db.kill_press().expect("read"), None);
}

#[test]
fn the_ai_permission_is_the_last_one_given_until_it_is_ended() {
    let (_dir, path) = file();
    let mut db = OrderLimitsDb::open(&path).expect("open");
    assert_eq!(db.ai_permission().expect("read"), None);
    let mut given = AiPermission {
        ai: AiSource::Codex,
        account: "upstox:A1".to_owned(),
        until: date!(2026 - 12 - 31),
        given_ms: 1,
        presses: 7,
    };
    db.save_ai_permission(&given, "owner").expect("give");
    given.ai = AiSource::Studio;
    given.given_ms = 2;
    db.save_ai_permission(&given, "owner")
        .expect("give another");
    drop(db);
    let mut db = OrderLimitsDb::open(&path).expect("open again");
    assert_eq!(db.ai_permission().expect("read"), Some(given));
    let ending = AiEnding {
        end: AiEnd::Stopped,
        at_ms: Some(3),
        by: "owner".to_owned(),
    };
    db.end_ai_permission(&ending).expect("end");
    assert_eq!(db.ai_permission().expect("read"), None);
    // Ending what is not there leaves no line.
    db.end_ai_permission(&ending).expect("end again");

    let log = db.ai_permission_log(10).expect("log");
    let lines: Vec<_> = log
        .iter()
        .map(|line| (line.ended, line.ai, line.at_ms, line.by.as_str()))
        .collect();
    assert_eq!(
        lines,
        [
            (Some(AiEnd::Stopped), AiSource::Studio, Some(3), "owner"),
            (None, AiSource::Studio, Some(2), "owner"),
            (None, AiSource::Codex, Some(1), "owner"),
        ]
    );
    assert_eq!(db.ai_permission_log(1).expect("log"), log[..1]);
}

#[test]
fn a_file_from_before_the_ai_permission_is_brought_up_to_date() {
    let (_dir, path) = file();
    let db = OrderLimitsDb::open(&path).expect("open");
    let mut limits = OrderLimits::START;
    limits.lots.user = 8;
    db.save_limits(&limits, 1, date!(2026 - 07 - 28))
        .expect("save");
    db.connection()
        .execute_batch(
            "DROP TABLE ai_permission; DROP TABLE ai_permission_log; PRAGMA user_version = 1",
        )
        .expect("as it was");
    drop(db);
    let db = OrderLimitsDb::open(&path).expect("open again");
    assert_eq!(db.limits().expect("read").limits, limits);
    assert_eq!(db.ai_permission().expect("read"), None);
}

#[test]
fn a_loss_step_switched_off_is_lifted_for_that_day_and_kept_for_ai() {
    let db = OrderLimitsDb::in_memory().expect("open");
    let (today, before) = (date!(2026 - 07 - 28), date!(2026 - 07 - 27));
    let latch = |latch| Effect {
        freeze: Some(Decimal::ONE_HUNDRED),
        latch: Some(latch),
    };
    for account in ["practice:default", "upstox:A"] {
        db.apply_day(account, today, latch(Latch::Pause))
            .expect("ok");
        db.apply_day(account, today, latch(Latch::HardStop))
            .expect("ok");
    }
    db.apply_day("upstox:A", before, latch(Latch::Pause))
        .expect("ok");
    let state = |account: &str, day| {
        let state = db.day(account, day).expect("read");
        state.map(|state| (state.paused, state.killed))
    };

    let mut limits = OrderLimits::START;
    db.save_limits(&limits, 1, today).expect("save");
    assert_eq!(state("upstox:A", today), Some((true, true)));
    assert_eq!(state(&ai_account("upstox:A"), today), None);

    limits.loss_pause_pct = Decimal::ZERO;
    db.save_limits(&limits, 2, today).expect("save");
    for account in ["practice:default", "upstox:A"] {
        assert_eq!(state(account, today), Some((false, true)));
        assert_eq!(state(&ai_account(account), today), Some((true, false)));
    }
    limits.loss_close_pct = Decimal::ZERO;
    db.save_limits(&limits, 3, today).expect("save");
    assert_eq!(state("upstox:A", today), Some((false, true)));
    limits.loss_close_rupees = Decimal::ZERO;
    db.save_limits(&limits, 4, today).expect("save");
    assert_eq!(state("upstox:A", today), Some((false, false)));
    assert_eq!(state(&ai_account("upstox:A"), today), Some((true, false)));
    assert_eq!(state("upstox:A", before), Some((true, false)));
    // What is being closed is still being closed.
    let closing = db.unfinished_closes().expect("read");
    assert_eq!(closing, ["practice:default", "upstox:A"]);
}
