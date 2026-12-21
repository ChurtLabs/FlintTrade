//! Replays the golden vectors recorded from the Python account service
//! (`scripts/record_core_vectors/accounts.py`) against
//! `flinttrade_core::accounts`.
//!
//! The core answers in codes and numbers; the Python answered in sentences.
//! Each refusal and alert is worded here the way the Python worded it, from
//! the core's own values, and compared with the recorded sentence. Money is
//! read through the money wire, exactly. A vector carrying the register
//! entry `accounts-exact` is one where the Python's float arithmetic landed
//! on another whole number, paisa or side of a limit than the exact answer;
//! `accounts-plain-values` is input the Python read and the Rust refuses.
//! There the Rust must give the recorded `rust` answer instead.

use std::collections::BTreeMap;

use flinttrade_core::Decimal;
use flinttrade_core::accounts::mirror::{
    self, AllocationMode, Leg, LegOutcome, Multipliers, PauseReason, SizingInputs, Verdict,
};
use flinttrade_core::accounts::positions::{self, PositionRow, SnapshotRefusal, SourceBook};
use flinttrade_core::accounts::risk::{Alert, RiskBook, RiskConfig};
use flinttrade_core::accounts::session::{
    self, RiskState, StartRefusal, StartRequest, TargetRefusal,
};
use flinttrade_core::accounts::trailing::{
    self, Bars, Tracker, TrailMode, TrailParams, TrailingBook,
};
use flinttrade_core::accounts::{self, Account};
use flinttrade_core::codes::Mode;
use rust_decimal::RoundingStrategy;
use serde::Deserialize;
use serde_json::Value;

const EXACT: &str = "accounts-exact";
const PLAIN: &str = "accounts-plain-values";

fn load(text: &str) -> Value {
    serde_json::from_str(text).expect("vector file")
}

fn s(value: &Value) -> &str {
    value.as_str().unwrap_or_else(|| panic!("string: {value}"))
}

fn list<'a>(value: &'a Value, key: &str) -> &'a Vec<Value> {
    value[key]
        .as_array()
        .unwrap_or_else(|| panic!("list {key}"))
}

#[derive(Deserialize)]
struct Money(#[serde(with = "flinttrade_core::journal::money::wire")] Decimal);

/// A recorded float, int or decimal text, read exactly.
fn money(value: &Value) -> Decimal {
    serde_json::from_value::<Money>(value.clone())
        .unwrap_or_else(|_| panic!("amount: {value}"))
        .0
}

fn i(value: &Value) -> i64 {
    value.as_i64().unwrap_or_else(|| panic!("int: {value}"))
}

fn register(case: &Value) -> Option<&str> {
    case.get("register").and_then(Value::as_str)
}

/// The answer the Rust must give: `rust` where a register row applies,
/// else the Python's.
fn expected(case: &Value) -> &Value {
    match register(case) {
        Some(row) => {
            assert!(row == EXACT || row == PLAIN, "unknown register row {row}");
            &case["rust"]
        }
        None => &case["python"],
    }
}

fn account(value: &Value) -> Account {
    Account {
        account_id: s(&value["account_id"]).to_owned(),
        adapter_id: s(&value["adapter_id"]).to_owned(),
        name: s(&value["name"]).to_owned(),
        enabled: value["enabled"].as_bool().expect("enabled"),
        allocation_weight: money(&value["allocation_weight"]),
        group: s(&value["group"]).to_owned(),
        max_loss_daily: money(&value["max_loss_daily"]),
        is_master: value["is_master"].as_bool().expect("is_master"),
    }
}

fn accounts_of(value: &Value) -> Vec<Account> {
    value
        .as_array()
        .expect("accounts")
        .iter()
        .map(account)
        .collect()
}

fn lots(file: &Value) -> Vec<(String, u64)> {
    list(file, "lots")
        .iter()
        .map(|pair| (s(&pair[0]).to_owned(), pair[1].as_u64().expect("lot")))
        .collect()
}

fn mode(code: &str) -> AllocationMode {
    *AllocationMode::ALL
        .iter()
        .find(|mode| mode.code() == code)
        .unwrap_or_else(|| panic!("mode {code}"))
}

fn money_map(value: &Value) -> BTreeMap<String, Decimal> {
    value
        .as_object()
        .map(|map| map.iter().map(|(k, v)| (k.clone(), money(v))).collect())
        .unwrap_or_default()
}

fn qty_map(value: &Value) -> BTreeMap<String, i64> {
    value
        .as_object()
        .expect("allocation")
        .iter()
        .map(|(k, v)| (k.clone(), i(v)))
        .collect()
}

// ---------------------------------------------------------------------------
// Python's number formatting
// ---------------------------------------------------------------------------

/// Python's `repr(float)` of a recorded value.
fn py_float(value: Decimal) -> String {
    let float = flinttrade_core::journal::money::to_f64(value);
    let text = format!("{float}");
    if text.contains('.') || text.contains('e') {
        text
    } else {
        format!("{text}.0")
    }
}

/// Python's `format(x, "[+][,].0f")` of the exact value.
fn py_whole(value: Decimal, sign: bool, grouped: bool) -> String {
    let rounded = value.round_dp_with_strategy(0, RoundingStrategy::MidpointNearestEven);
    let digits = rounded.abs().trunc().to_string();
    let body = if grouped {
        let bytes = digits.as_bytes();
        let mut out = String::new();
        for (index, digit) in bytes.iter().enumerate() {
            if index > 0 && (bytes.len() - index).is_multiple_of(3) {
                out.push(',');
            }
            out.push(char::from(*digit));
        }
        out
    } else {
        digits
    };
    if value.is_sign_negative() && !rounded.is_zero() {
        format!("-{body}")
    } else if sign {
        format!("+{body}")
    } else {
        body
    }
}

// ---------------------------------------------------------------------------
// Accounts
// ---------------------------------------------------------------------------

fn pairs(accounts: &[&Account]) -> Vec<(String, String)> {
    accounts
        .iter()
        .map(|a| (a.adapter_id.clone(), a.account_id.clone()))
        .collect()
}

fn recorded_pairs(value: &Value) -> Vec<(String, String)> {
    value
        .as_array()
        .expect("pairs")
        .iter()
        .map(|pair| (s(&pair[0]).to_owned(), s(&pair[1]).to_owned()))
        .collect()
}

#[test]
fn account_selection() {
    let file = load(include_str!("vectors/accounts/accounts.json"));
    let builtin: Vec<String> = list(&file, "builtin")
        .iter()
        .map(|v| s(v).to_owned())
        .collect();
    let is_builtin = |adapter: &str| builtin.iter().any(|b| b == adapter);
    let mut checked = 0;
    for case in list(&file, "cases") {
        let accounts = accounts_of(&case["accounts"]);
        assert_eq!(
            pairs(&accounts::listed(&accounts)),
            recorded_pairs(&case["listed"])
        );
        assert_eq!(
            pairs(&accounts::enabled(&accounts)),
            recorded_pairs(&case["enabled"])
        );
        for (group, expected) in case["groups"].as_object().expect("groups") {
            assert_eq!(
                pairs(&accounts::in_group(&accounts, group)),
                recorded_pairs(expected),
                "group {group}"
            );
        }
        let master =
            accounts::master(&accounts).map(|a| (a.adapter_id.clone(), a.account_id.clone()));
        let expected_master = case["master"]
            .as_array()
            .map(|pair| (s(&pair[0]).to_owned(), s(&pair[1]).to_owned()));
        assert_eq!(master, expected_master);
        for find in list(case, "finds") {
            let answer = accounts::find(
                &accounts,
                s(&find["account_id"]),
                find["adapter_id"].as_str(),
                is_builtin,
            );
            let got = match answer {
                Err(refusal) => Value::from(if refusal.code() == "ambiguous_account" {
                    "ambiguous"
                } else {
                    "?"
                }),
                Ok(None) => Value::Null,
                Ok(Some(a)) => serde_json::json!([a.adapter_id, a.account_id]),
            };
            assert_eq!(got, find["found"], "{find}");
            checked += 1;
        }
    }
    assert!(checked >= 40);
}

// ---------------------------------------------------------------------------
// Allocation and plans
// ---------------------------------------------------------------------------

#[test]
fn allocation() {
    let file = load(include_str!("vectors/accounts/allocation.json"));
    let lot_table = lots(&file);
    let (mut cases, mut registered) = (0, 0);
    for case in list(&file, "cases") {
        let accounts = accounts_of(&case["accounts"]);
        let refs: Vec<&Account> = accounts.iter().collect();
        let qty = i(&case["master_qty"]);
        let got = if s(&case["kind"]) == "multiplier" {
            let multipliers = Multipliers {
                default: money(&case["default"]),
                per_account: money_map(&case["per_account"]),
            };
            mirror::allocate_by_multiplier(qty, &refs, &multipliers)
        } else {
            let margins = money_map(&case["margins"]);
            let inputs = SizingInputs {
                symbol: s(&case["symbol"]),
                margins: &margins,
                price: money(&case["price"]),
                lots: &lot_table,
            };
            mirror::allocate(qty, &refs, mode(s(&case["mode"])), inputs)
        }
        .expect("allocation");
        assert_eq!(got, qty_map(expected(case)), "{case}");
        cases += 1;
        registered += usize::from(register(case).is_some());
    }
    assert!(cases > 2000);
    assert!(
        registered > 0,
        "the exact sizing should differ from the floats somewhere"
    );
}

#[test]
fn plans() {
    let file = load(include_str!("vectors/accounts/plans.json"));
    let lot_table = lots(&file);
    for case in list(&file, "cases") {
        let accounts = accounts_of(&case["accounts"]);
        let margins = money_map(&case["margins"]);
        let inputs = SizingInputs {
            symbol: s(&case["symbol"]),
            margins: &margins,
            price: money(&case["price"]),
            lots: &lot_table,
        };
        let multipliers = case["default"].as_f64().map(|_| Multipliers {
            default: money(&case["default"]),
            per_account: money_map(&case["per_account"]),
        });
        let mode = mode(s(&case["mode"]));
        let plan = mirror::plan(
            i(&case["qty"]),
            &accounts,
            mode,
            multipliers.as_ref(),
            inputs,
        )
        .expect("plan");
        assert_eq!(plan.mode.code(), s(&case["allocation_mode"]));
        assert_eq!(
            plan.total_accounts() as u64,
            case["total_accounts"].as_u64().unwrap()
        );
        assert_eq!(plan.skipped() as u64, case["skipped"].as_u64().unwrap());
        let legs = list(case, "legs");
        assert_eq!(plan.legs.len(), legs.len());
        for ((id, leg), recorded) in plan.legs.iter().zip(legs) {
            assert_eq!(id, s(&recorded["account_id"]));
            match leg {
                Leg::Send(qty) => assert_eq!(*qty, i(&recorded["send"]), "{case}"),
                Leg::Skip(reason) => {
                    assert_eq!(reason.code(), s(&recorded["skip"]), "{case}");
                    let text = s(&recorded["text"]);
                    match reason.code() {
                        "zero_allocation" => assert_eq!(text, "Allocation is zero. Not mirrored."),
                        _ => assert!(text.starts_with("Not placed. The lot size for ")),
                    }
                }
            }
        }
    }
    for recorded in list(&file, "modes") {
        let mode = Mode::from_code(s(&recorded["mode"])).expect("mode");
        assert_eq!(
            mirror::admit_mode(mode).is_err(),
            recorded["refused"].as_bool().unwrap(),
            "{recorded}"
        );
    }
}

// ---------------------------------------------------------------------------
// Positions
// ---------------------------------------------------------------------------

fn row_json(row: &PositionRow) -> Value {
    serde_json::json!({
        "symbol": row.symbol,
        "exchange": row.exchange,
        "product": row.product,
        "quantity": row.quantity,
    })
}

fn snapshot_message(refusal: SnapshotRefusal) -> &'static str {
    match refusal {
        SnapshotRefusal::InvalidResponse => "source position reader returned an invalid response",
        SnapshotRefusal::IncompleteResponse => {
            "source position reader returned an incomplete response"
        }
        SnapshotRefusal::InvalidData => "source position reader returned an invalid data envelope",
        SnapshotRefusal::MalformedRow => "source positionbook returned a malformed position row",
        SnapshotRefusal::DuplicateRow => "source position reader returned duplicate position rows",
    }
}

fn rows_of(value: &Value) -> Vec<PositionRow> {
    value
        .as_array()
        .expect("rows")
        .iter()
        .map(|row| positions::read_row(row).expect("row"))
        .collect()
}

#[test]
fn position_rows_snapshots_and_changes() {
    let file = load(include_str!("vectors/accounts/positions.json"));
    for case in list(&file, "rows") {
        let got = match positions::read_row(&case["input"]) {
            Ok(row) => row_json(&row),
            Err(refusal) => {
                assert_eq!(refusal, SnapshotRefusal::MalformedRow);
                Value::from("malformed")
            }
        };
        assert_eq!(&got, expected(case), "{case}");
    }
    for case in list(&file, "snapshots") {
        let got = match positions::read_snapshot(&case["input"]) {
            Ok(rows) => Value::Array(rows.iter().map(row_json).collect()),
            Err(refusal) => serde_json::json!({"error": snapshot_message(refusal)}),
        };
        assert_eq!(got, case["python"], "{case}");
    }
    for case in list(&file, "sequences") {
        let snapshots: Vec<Vec<PositionRow>> =
            list(case, "snapshots").iter().map(rows_of).collect();
        for (step, recorded) in list(case, "changes").iter().enumerate() {
            let got: Vec<Value> = positions::changes(&snapshots[step], &snapshots[step + 1])
                .iter()
                .map(row_json)
                .collect();
            assert_eq!(&Value::Array(got), recorded, "{case} step {step}");
        }
    }
}

// ---------------------------------------------------------------------------
// Sessions
// ---------------------------------------------------------------------------

/// Python's `float()` of a broker value, where the admission needs a finite
/// number: a bool or anything unreadable is missing.
fn required(value: &Value) -> Option<Decimal> {
    match value {
        Value::Number(_) => Some(money(value)),
        Value::String(text) => float_text(text),
        _ => None,
    }
}

/// The snapshot's lenient reading: a bool counts as 1 or 0.
fn lenient(value: &Value) -> Option<Decimal> {
    match value {
        Value::Bool(flag) => Some(Decimal::from(u8::from(*flag))),
        other => required(other),
    }
}

fn float_text(text: &str) -> Option<Decimal> {
    let text = text.trim();
    let lower = text.to_ascii_lowercase();
    if lower.contains("inf") || lower.contains("nan") {
        return None;
    }
    if lower.contains('e') {
        return Decimal::from_scientific(text).ok();
    }
    text.parse::<Decimal>().ok()
}

fn state_of(value: &Value, read: fn(&Value) -> Option<Decimal>) -> RiskState {
    let field = |key: &str| value.get(key).and_then(read);
    RiskState {
        available_balance: field("available_balance"),
        used_margin: field("used_margin"),
        total_balance: field("total_balance"),
        pnl_today: field("pnl_today"),
        positions: field("positions"),
    }
}

fn start_message(refusal: StartRefusal) -> &'static str {
    match refusal {
        StartRefusal::AccountsRequired => "source and target accounts are required",
        StartRefusal::NotDistinct => "Ditto source and target accounts must be distinct",
        StartRefusal::NoOperator => "authenticated operator identity is unavailable",
        StartRefusal::UnknownMode => "unsupported Ditto allocation mode",
        StartRefusal::NotFound => "one or more managed accounts were not found",
        StartRefusal::Disabled => "source and target accounts must be enabled",
        StartRefusal::MasterTarget => "master accounts cannot be selected as Ditto targets",
        StartRefusal::NoTargets => "no executable Ditto target accounts are available",
    }
}

fn pause_message(reason: PauseReason) -> &'static str {
    match reason {
        PauseReason::TargetRisk => {
            "Target-account risk state or daily loss limit blocked mirroring; stop Ditto, reconcile target positions, and restart"
        }
        PauseReason::Reconcile => {
            "Mirror dispatch did not complete; stop Ditto, reconcile target positions, and restart"
        }
    }
}

fn outcome(code: &str) -> LegOutcome {
    match code {
        "placed" => LegOutcome::Placed,
        "failed" => LegOutcome::Failed,
        "risk_blocked" => LegOutcome::RiskBlocked,
        "skipped" => LegOutcome::Skipped,
        other => panic!("outcome {other}"),
    }
}

#[test]
fn sessions() {
    let file = load(include_str!("vectors/accounts/sessions.json"));
    let mut steps_checked = 0;
    for case in list(&file, "cases") {
        let accounts = accounts_of(&case["accounts"]);
        let request = &case["request"];
        let targets: Vec<String> = list(request, "target_accounts")
            .iter()
            .map(|v| s(v).to_owned())
            .collect();
        let answer = session::check_start(
            StartRequest {
                source: s(&request["source_account"]),
                targets: &targets,
                mode: s(&request["mode"]),
                actor_id: s(&request["actor_id"]),
                jti: s(&request["jti"]),
            },
            &accounts,
        );
        let start = &case["start"];
        let plan = match answer {
            Err(refusal) => {
                assert_eq!(start_message(refusal), s(&start["error"]), "{case}");
                continue;
            }
            Ok(plan) => plan,
        };
        assert_eq!(plan.mode.api_code(), s(&start["mode"]));
        assert_eq!(plan.mode.code(), s(&start["mirror_mode"]));
        let ids: Vec<&str> = plan.targets.iter().map(|a| a.account_id.as_str()).collect();
        let recorded: Vec<&str> = list(start, "targets").iter().map(s).collect();
        assert_eq!(ids, recorded, "{case}");

        let mut book = SourceBook::primed(&rows_of(&case["primed"]));
        let mut states: BTreeMap<String, RiskState> = accounts
            .iter()
            .map(|a| {
                (
                    a.account_id.clone(),
                    state_of(
                        &serde_json::json!({
                            "available_balance": 100000.0, "used_margin": 0.0,
                            "total_balance": 100000.0, "pnl_today": 0.0, "positions": 0,
                        }),
                        required,
                    ),
                )
            })
            .collect();
        let (mut active, mut error, mut mirrored, mut synced) = (true, None::<&str>, 0_u64, false);
        for step in list(case, "steps") {
            for (id, state) in step["states"].as_object().expect("states") {
                states.insert(id.clone(), state_of(state, required));
            }
            let mut order = Value::Null;
            if active {
                match positions::read_row(&step["row"]) {
                    Err(_) => {
                        active = false;
                        error = Some(pause_message(PauseReason::Reconcile));
                    }
                    Ok(row) => {
                        if let Some(delta) = book.apply(&row).expect("delta") {
                            let targets: Vec<(Account, RiskState)> = plan
                                .targets
                                .iter()
                                .map(|a| (a.clone(), states[&a.account_id]))
                                .collect();
                            if session::admit_targets(&targets).is_err() {
                                active = false;
                                error = Some(pause_message(PauseReason::TargetRisk));
                            } else {
                                order = serde_json::json!({
                                    "symbol": delta.symbol,
                                    "exchange": delta.exchange,
                                    "product": delta.product,
                                    "side": delta.side.code(),
                                    "quantity": delta.quantity,
                                });
                                let outcomes: Vec<LegOutcome> = list(step, "outcomes")
                                    .iter()
                                    .map(|o| outcome(s(o)))
                                    .collect();
                                let (verdict, placed) = mirror::verdict(&outcomes);
                                mirrored += placed as u64;
                                match verdict {
                                    Verdict::Synced => synced = true,
                                    Verdict::Pause(reason) => {
                                        active = false;
                                        error = Some(pause_message(reason));
                                    }
                                }
                            }
                        }
                    }
                }
            }
            assert_eq!(order, step["order"], "{step}");
            assert_eq!(active, step["active"].as_bool().unwrap(), "{step}");
            assert_eq!(
                s(&step["lifecycle"]),
                if active {
                    "active"
                } else {
                    "reconciliation-needed"
                }
            );
            assert_eq!(error, step["error"].as_str(), "{step}");
            assert_eq!(mirrored, step["mirrored_positions"].as_u64().unwrap());
            assert_eq!(synced, step["synced"].as_bool().unwrap());
            steps_checked += 1;
        }
    }
    assert!(steps_checked >= 15);
}

#[test]
fn target_admission() {
    let file = load(include_str!("vectors/accounts/admission.json"));
    for case in list(&file, "cases") {
        let account = account(&case["account"]);
        let state = state_of(&case["state"], required);
        let got = match session::admit_target(&account, &state) {
            Ok(()) => "ok",
            Err(TargetRefusal::NoTargets | TargetRefusal::Unavailable(_)) => {
                "target-account risk state is unavailable"
            }
            Err(TargetRefusal::InvalidLimit) => "target-account risk configuration is invalid",
            Err(TargetRefusal::DailyLossReached) => {
                "target-account daily loss limit has been reached"
            }
        };
        assert_eq!(got, s(&case["python"]), "{case}");
    }
    assert_eq!(session::admit_targets(&[]), Err(TargetRefusal::NoTargets));
}

#[test]
fn risk_snapshot() {
    let file = load(include_str!("vectors/accounts/snapshot.json"));
    let mut registered = 0;
    for case in list(&file, "cases") {
        let accounts = accounts_of(&case["accounts"]);
        let python = &case["python"];
        let rows: Vec<_> = accounts
            .iter()
            .map(|a| session::risk_row(a, &state_of(&case["states"][&a.account_id], lenient)))
            .collect();
        let recorded = list(python, "accounts");
        assert_eq!(rows.len(), recorded.len());
        for (index, (row, py)) in rows.iter().zip(recorded).enumerate() {
            assert_eq!(row.id, s(&py["id"]));
            assert_eq!(row.name, s(&py["name"]));
            assert_eq!(row.pnl_today, money(&py["pnl_today"]));
            assert_eq!(row.positions, i(&py["positions"]));
            let (pct, status) = match register(case) {
                Some(EXACT) => (
                    money(&case["rust"][index]["margin_used_pct"]),
                    s(&case["rust"][index]["risk_status"]).to_owned(),
                ),
                _ => (
                    money(&py["margin_used_pct"]),
                    s(&py["risk_status"]).to_owned(),
                ),
            };
            assert_eq!(row.margin_used_pct, pct, "{case}");
            assert_eq!(row.status.code(), status, "{case}");
        }
        registered += usize::from(register(case).is_some());
        // The totals are exact sums of the rows; the Python added floats.
        let (pnl, capital) = session::risk_totals(&rows);
        let exact_pnl = recorded
            .iter()
            .fold(Decimal::ZERO, |sum, py| sum + money(&py["pnl_today"]));
        assert_eq!(pnl, exact_pnl);
        let tolerance = Decimal::new(1, 6);
        assert!((pnl - money(&python["aggregate_pnl"])).abs() < tolerance);
        assert!((capital - money(&python["aggregate_capital"])).abs() < tolerance);
    }
    assert!(registered > 0);
}

// ---------------------------------------------------------------------------
// Risk book
// ---------------------------------------------------------------------------

fn config(value: &Value) -> RiskConfig {
    RiskConfig {
        max_loss_daily: money(&value["max_loss_daily"]),
        max_loss_combined: money(&value["max_loss_combined"]),
        max_positions: i(&value["max_positions"]),
        margin_warn_pct: money(&value["margin_warn_pct"]),
        margin_block_pct: money(&value["margin_block_pct"]),
        max_single_trade_loss: money(&value["max_single_trade_loss"]),
    }
}

fn alert_text(alert: &Alert) -> String {
    match alert {
        Alert::DailyLossPaused { pnl, limit } => format!(
            "PAUSED: Daily loss {} exceeds limit {}",
            py_whole(*pnl, true, true),
            py_whole(-*limit, false, true)
        ),
        Alert::MarginCritical { utilisation, limit } => format!(
            "CRITICAL: Margin utilization {}% >= {}%",
            py_whole(*utilisation, false, false),
            py_float(*limit)
        ),
        Alert::MarginWarning { utilisation, limit } => format!(
            "WARNING: Margin utilization {}% >= {}%",
            py_whole(*utilisation, false, false),
            py_float(*limit)
        ),
        Alert::PositionLimit { count, limit } => {
            format!("WARNING: Position count {count} >= limit {limit}")
        }
        Alert::ManuallyPaused => "Manually paused".to_owned(),
    }
}

fn refusal_text(refusal: &flinttrade_core::accounts::risk::Refusal) -> String {
    use flinttrade_core::accounts::risk::Refusal;
    match refusal {
        Refusal::Paused => "Account is PAUSED due to daily loss limit".to_owned(),
        Refusal::MarginBlocked { utilisation, limit } => format!(
            "Margin utilization {}% exceeds block threshold {}%",
            py_whole(*utilisation, false, false),
            py_float(*limit)
        ),
        Refusal::PositionLimit { count, limit } => {
            format!("Position count {count} at limit {limit}")
        }
        Refusal::TradeLoss { potential, limit } => format!(
            "Potential loss {} exceeds single-trade limit {}",
            py_whole(*potential, false, true),
            py_whole(*limit, false, true)
        ),
    }
}

#[test]
fn risk_book() {
    let file = load(include_str!("vectors/accounts/risk.json"));
    let mut steps = 0;
    for sequence in list(&file, "sequences") {
        let default = config(&sequence["default"]);
        let mut book = RiskBook::new(default);
        for step in list(sequence, "steps") {
            let op = &step["op"];
            let id = op.get("account").and_then(Value::as_str).unwrap_or("");
            let result = &step["result"];
            match s(&op["op"]) {
                "config" => book.set_config(id, config(&op["config"])),
                "pnl" => book.update_pnl(id, money(&op["value"])),
                "positions" => book.update_positions(id, i(&op["value"])),
                "margin" => book.update_margin(id, money(&op["value"])),
                "trade" => book.record_trade(id, money(&op["value"])),
                "check" => {
                    let check = book.check_order(id, money(&op["value"]));
                    let (allowed, reason, status) = match &check {
                        Ok(status) => (true, String::new(), status.code()),
                        Err(refusal) => (false, refusal_text(refusal), refusal.status().code()),
                    };
                    assert_eq!(allowed, result["allowed"].as_bool().unwrap(), "{step}");
                    assert_eq!(reason, s(&result["reason"]), "{step}");
                    assert_eq!(status, s(&result["status"]), "{step}");
                }
                "pause" => book.pause(id),
                "resume" => book.resume(id),
                "reset" => book.reset_daily(),
                "combined" => {
                    let want = result
                        .get("rust")
                        .map_or_else(|| money(&result["python"]), money);
                    assert_eq!(book.combined_daily_pnl(), want, "{step}");
                }
                "within" => {
                    let limit = op.get("value").filter(|v| !v.is_null()).map(money);
                    let want = result.get("rust").unwrap_or(&result["python"]);
                    assert_eq!(
                        Value::from(book.combined_loss_within(limit)),
                        *want,
                        "{step}"
                    );
                }
                other => panic!("op {other}"),
            }
            if let Some(recorded) = step.get("state") {
                let state = book.state(id).clone();
                assert_eq!(state.status.code(), s(&recorded["status"]), "{step}");
                assert_eq!(state.daily_pnl, money(&recorded["daily_pnl"]), "{step}");
                assert_eq!(state.position_count, i(&recorded["position_count"]));
                assert_eq!(state.margin_utilisation_pct, money(&recorded["margin"]));
                assert_eq!(state.trade_count, recorded["trade_count"].as_u64().unwrap());
                assert_eq!(
                    state.winning_trades,
                    recorded["winning_trades"].as_u64().unwrap()
                );
                assert_eq!(
                    state.losing_trades,
                    recorded["losing_trades"].as_u64().unwrap()
                );
                assert_eq!(state.win_rate(), recorded["win_rate"].as_f64().unwrap());
                let alerts: Vec<String> = state.alerts.iter().map(alert_text).collect();
                let want: Vec<&str> = list(recorded, "alerts").iter().map(s).collect();
                assert_eq!(alerts, want, "{step}");
            }
            steps += 1;
        }
    }
    assert!(steps > 700);
}

// ---------------------------------------------------------------------------
// Trailing stop-losses
// ---------------------------------------------------------------------------

fn tracker(value: &Value) -> Tracker {
    Tracker {
        position_id: s(&value["position_id"]).to_owned(),
        symbol: s(&value["symbol"]).to_owned(),
        is_long: s(&value["side"]).to_uppercase() == "BUY",
        entry_price: money(&value["entry_price"]),
        current_sl: money(&value["current_sl"]),
        peak_price: money(&value["peak_price"]),
        trough_price: (!value["trough_price"].is_null()).then(|| money(&value["trough_price"])),
        mode: TrailMode::from_code(s(&value["trail_mode"])),
        trail_value: money(&value["trail_value"]),
        adjustments: value["adjustments"].as_u64().unwrap(),
    }
}

fn decimals(value: &Value) -> Vec<Decimal> {
    value.as_array().expect("list").iter().map(money).collect()
}

fn same_tracker(got: &Tracker, want: &Value) {
    let want = tracker(want);
    assert_eq!(got.current_sl, want.current_sl, "{}", got.position_id);
    assert_eq!(got.peak_price, want.peak_price, "{}", got.position_id);
    assert_eq!(got.trough_price, want.trough_price, "{}", got.position_id);
    assert_eq!(got.adjustments, want.adjustments, "{}", got.position_id);
}

#[test]
fn trailing_stops() {
    let file = load(include_str!("vectors/accounts/trailing.json"));
    let mut registered = 0;
    for sequence in list(&file, "sequences") {
        let mut book = TrailingBook::default();
        for recorded in list(sequence, "trackers") {
            book.add(tracker(recorded));
        }
        let mut diverged = false;
        for step in list(sequence, "steps") {
            let action = &step["step"];
            let moves = if let Some(prices) = action.get("prices") {
                book.update_all(&money_map(prices)).expect("update_all")
            } else if let Some(id) = action.get("remove") {
                book.remove(s(id));
                Vec::new()
            } else {
                let (highs, lows, closes) = match action.get("bars") {
                    Some(bars) => (
                        decimals(&bars["highs"]),
                        decimals(&bars["lows"]),
                        decimals(&bars["closes"]),
                    ),
                    None => (Vec::new(), Vec::new(), Vec::new()),
                };
                let bars = Bars {
                    highs: &highs,
                    lows: &lows,
                    closes: &closes,
                };
                book.update(s(&action["position_id"]), money(&action["price"]), bars)
                    .expect("update")
                    .into_iter()
                    .collect()
            };
            if register(step).is_some() {
                assert_eq!(register(step), Some(EXACT));
                registered += 1;
                diverged = true;
                let want = list(step, "rust");
                assert_eq!(moves.len(), want.len(), "{step}");
                for (got, want) in moves.iter().zip(want) {
                    assert_eq!(got.position_id, s(&want["position_id"]));
                    assert_eq!(got.old_sl, money(&want["old_sl"]), "{step}");
                    assert_eq!(got.new_sl, money(&want["new_sl"]), "{step}");
                }
                continue;
            }
            let want = list(step, "adjustments");
            assert_eq!(moves.len(), want.len(), "{step}");
            for (got, want) in moves.iter().zip(want) {
                assert_eq!(got.position_id, s(&want["position_id"]));
                assert_eq!(got.new_sl, money(&want["new_sl"]), "{step}");
                assert_eq!(got.trigger_price, money(&want["trigger_price"]));
                assert_eq!(
                    got.mode.map(TrailMode::code),
                    want["mode"]
                        .as_str()
                        .and_then(|m| TrailMode::from_code(m).map(TrailMode::code))
                );
                if !diverged {
                    assert_eq!(got.old_sl, money(&want["old_sl"]), "{step}");
                }
            }
            if !diverged {
                let trackers = list(step, "trackers");
                assert_eq!(book.trackers().len(), trackers.len());
                for (got, want) in book.trackers().iter().zip(trackers) {
                    same_tracker(got, want);
                }
            }
        }
    }
    assert!(registered > 0);

    for case in list(&file, "raw") {
        let mut t = tracker(&case["tracker"]);
        let got = trailing::trail(
            &mut t,
            money(&case["price"]),
            Bars::default(),
            TrailParams::default(),
        )
        .expect("trail");
        let want = expected(case);
        assert_eq!(got, (!want.is_null()).then(|| money(want)), "{case}");
        same_tracker(&t, &case["after"]);
    }

    let tiny = Decimal::new(1, 18);
    for case in list(&file, "series") {
        let bars = &case["bars"];
        let (highs, lows, closes) = (
            decimals(&bars["highs"]),
            decimals(&bars["lows"]),
            decimals(&bars["closes"]),
        );
        let bars = Bars {
            highs: &highs,
            lows: &lows,
            closes: &closes,
        };
        let period = usize::try_from(case["period"].as_u64().unwrap()).unwrap();
        let atr = trailing::atr(bars, period).expect("atr");
        let (line, up) =
            trailing::supertrend(bars, period, money(&case["multiplier"])).expect("supertrend");
        let close = |got: &[Decimal], exact: &Value, python: &Value| {
            let exact: Vec<Decimal> = exact
                .as_array()
                .unwrap()
                .iter()
                .map(|v| s(v).parse::<Decimal>().unwrap())
                .collect();
            let python = python.as_array().unwrap();
            assert_eq!(got.len(), exact.len());
            for ((g, e), p) in got.iter().zip(&exact).zip(python) {
                assert!((*g - *e).abs() < tiny, "exact {g} vs {e}");
                let float = flinttrade_core::journal::money::to_f64(*g);
                let py = p.as_f64().unwrap();
                assert!(
                    (float - py).abs() <= 1e-9 * py.abs().max(1.0),
                    "float {float} vs {py}"
                );
            }
        };
        close(&atr, &case["rust_atr"], &case["atr"]);
        close(&line, &case["rust_supertrend"], &case["supertrend"]);
        let want: Vec<bool> = list(case, "rust_uptrend")
            .iter()
            .map(|v| v.as_bool().unwrap())
            .collect();
        assert_eq!(up, want);
        let python: Vec<bool> = list(case, "uptrend")
            .iter()
            .map(|v| v.as_bool().unwrap())
            .collect();
        assert_eq!(up, python);
    }
}
