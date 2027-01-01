//! The committed cassette's rules hold on any day the replay runs.

use std::path::Path;

use flinttrade_golden::normalize::Rules;
use serde_json::json;

fn rules() -> Rules {
    Rules::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("cassettes/golden.toml")).unwrap()
}

#[test]
fn market_timings_compare_the_same_on_a_weekend_and_a_trading_day() {
    let route = "/api/v1/market/timings";
    let weekend = json!({
        "close": null, "exchange": "NSE", "expiring_index_close": null, "open": "09:15",
        "order_entry": "closed", "phase": "closed", "pre_open": "09:00", "reason": "weekend",
        "special_sessions": [{"close": "19:15", "date": "2027-10-29", "name": "Muhurat Trading 2027", "open": "18:15"}],
        "status": "success"
    });
    let trading_day = json!({
        "close": "15:30", "exchange": "NSE", "expiring_index_close": "15:30", "open": "09:15",
        "order_entry": "open", "phase": "normal", "pre_open": "09:00", "reason": "holiday",
        "special_sessions": [], "status": "success"
    });
    let rules = rules();
    // An empty list keeps its kind once a later session is listed.
    let mut with_sessions = trading_day.clone();
    with_sessions["special_sessions"] = weekend["special_sessions"].clone();
    assert_eq!(
        rules.normalize("GET", route, &weekend),
        rules.normalize("GET", route, &with_sessions)
    );
    // The exchange is still compared.
    let mut bse = weekend.clone();
    bse["exchange"] = json!("BSE");
    assert_ne!(
        rules.normalize("GET", route, &weekend),
        rules.normalize("GET", route, &bse)
    );
}

#[test]
fn instrument_lots_compare_the_same_after_an_expiry_has_passed() {
    let route = "/api/v1/instrument-lots";
    let rows = json!([{"SEM_CUSTOM_SYMBOL": "SENSEX", "SEM_LOT_UNITS": "25"}]);
    let december = json!({"line": "SENSEX 20 · Dec expiry, 25 · Jan expiry", "rows": rows});
    let january = json!({"line": "SENSEX 25 (Jan expiry)", "rows": rows});
    let rules = rules();
    assert_eq!(
        rules.normalize("GET", route, &december),
        rules.normalize("GET", route, &january)
    );
    // The sizes themselves are still compared.
    let mut other = january.clone();
    other["rows"][0]["SEM_LOT_UNITS"] = json!("20");
    assert_ne!(
        rules.normalize("GET", route, &january),
        rules.normalize("GET", route, &other)
    );
}
