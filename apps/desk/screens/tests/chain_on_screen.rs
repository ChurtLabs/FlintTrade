//! The option chain drawn by NSH's own engine, without a window: the host
//! sends a table, the screen shows it, and a press on a price posts the
//! pick to the host's handler.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use flinttrade_screens::chain::{
    CHAIN_EVENT, Cell, ChainTable, OptionSide, PICK_POST, Pick, Row, Side, Tone,
};
use nsh_engine::{EngineConfig, HostChannel};
use nsh_testing::Headless;

fn side(price: &str, change: &str, tone: Tone, itm: bool) -> Side {
    Side {
        itm,
        cells: vec![
            Cell {
                text: price.into(),
                tone: Tone::Plain,
            },
            Cell {
                text: change.into(),
                tone,
            },
        ],
    }
}

fn table() -> ChainTable {
    ChainTable {
        calls: "Calls (CE)".into(),
        puts: "Puts (PE)".into(),
        strike: "Strike".into(),
        columns: vec!["LTP".into(), "Chg %".into()],
        price_column: 0,
        rows: vec![
            Row {
                strike: "23,950".into(),
                atm: false,
                call: side("248.10", "+2.4%", Tone::Up, true),
                put: side("61.35", "-4.8%", Tone::Down, false),
            },
            Row {
                strike: "24,000".into(),
                atm: true,
                call: side("212.40", "+3.1%", Tone::Up, true),
                put: side("74.90", "-3.6%", Tone::Down, false),
            },
        ],
    }
}

#[test]
fn the_chain_shows_the_hosts_table_and_posts_a_pick() {
    let host = HostChannel::new();
    let picks: Arc<Mutex<Vec<Pick>>> = Arc::default();
    let seen = Arc::clone(&picks);
    host.handle(PICK_POST, move |call| {
        if let Ok(pick) = serde_json::from_value::<Pick>(call.data().clone()) {
            seen.lock().expect("picks").push(pick);
        }
    });
    host.send(CHAIN_EVENT, serde_json::to_value(table()).expect("table"))
        .expect("send the table");

    let mut config = EngineConfig::new(flinttrade_screens::chain::root());
    config.host = host;
    let mut app = Headless::start(config).expect("engine starts");
    app.first_render().expect("first render");

    for shown in ["Calls (CE)", "Puts (PE)", "24,000", "212.40", "-3.6%"] {
        app.wait_for(&format!("text:{shown}"))
            .unwrap_or_else(|e| panic!("{shown}: {e}"));
    }

    app.press("role:button[74.90]")
        .expect("press the put's price");
    let deadline = Instant::now() + Duration::from_secs(5);
    while picks.lock().expect("picks").is_empty() && Instant::now() < deadline {
        app.idle(Duration::from_millis(20)).expect("settle");
    }
    assert_eq!(
        *picks.lock().expect("picks"),
        vec![Pick {
            row: 1,
            side: OptionSide::Put
        }]
    );
}
