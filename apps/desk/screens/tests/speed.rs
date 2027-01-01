//! How long the option chain takes to open and to show new prices, without a
//! window. Run by hand or by the nightly speed run
//! (`scripts/measure-desk.py`), in a release build:
//!
//! ```text
//! cargo test --release -p flinttrade-screens --test speed -- --ignored --nocapture
//! ```
//!
//! It covers what NSH does up to the picture: reading the screen, building
//! it and laying it out. Drawing the picture on the glass is not in it.

use std::time::{Duration, Instant};

use flinttrade_screens::tracking::{
    Choice, Choices, Dial, Figure, Group, SCREEN_EVENT, Screen, Shown, Stepper, Tone,
    chain::{Cell, Chain, ChainBody, ChainTable, Row, Side},
};
use nsh_core::{Size, prelude::px};
use nsh_engine::{EngineConfig, HostChannel};
use nsh_testing::Headless;

/// Ten strikes each side of the one nearest the price, as the chain opens.
const STRIKES: usize = 21;
const OPENINGS: usize = 20;
const TICKS: usize = 100;

/// A chain in which every price is made from `at`, so each call changes all.
fn chain(at: usize) -> Screen {
    let choices = |group: Group, label: &str| Choices {
        group,
        choices: vec![Choice {
            label: label.into(),
            chosen: true,
        }],
    };
    let side = |row: usize, itm: bool| Side {
        itm,
        cells: ["Price", "Change", "OI", "Volume"]
            .iter()
            .enumerate()
            .map(|(column, _)| Cell {
                text: format!("{}.{:02}", at * 100 + row, column),
                tone: if column == 1 { Tone::Up } else { Tone::Plain },
            })
            .collect(),
    };
    Screen::Chain(Box::new(Chain {
        banner: None,
        underlyings: Some(choices(Group::Underlying, "NIFTY")),
        views: choices(Group::Tab, "Chain"),
        expiries: choices(Group::Expiry, "5 Jan 2027"),
        flags: Vec::new(),
        strikes: Stepper {
            dial: Dial::Strikes,
            label: String::new(),
            value: "10 strikes each side".into(),
            down: true,
            up: true,
            names: None,
        },
        figures: vec![Figure::new("Synthetic future", format!("price {at}"))],
        body: ChainBody::Table(ChainTable {
            calls: "Calls (CE)".into(),
            puts: "Puts (PE)".into(),
            strike: "Strike".into(),
            columns: ["LTP", "Chg %", "OI", "Volume"].map(Into::into).to_vec(),
            price_column: 0,
            rows: (0..STRIKES)
                .map(|row| Row {
                    strike: (23_500 + 50 * row).to_string(),
                    atm: row == STRIKES / 2,
                    call: side(row, row < STRIKES / 2),
                    put: side(row, row > STRIKES / 2),
                })
                .collect(),
        }),
        notes: Vec::new(),
    }))
}

fn show(host: &HostChannel, screen: Option<Screen>) {
    let shown = Shown {
        key: String::new(),
        screen,
    };
    host.send(SCREEN_EVENT, serde_json::to_value(shown).expect("shown"))
        .expect("send the screen");
}

/// The time, in milliseconds, that 95 of 100 were within.
fn most(mut times: Vec<f64>) -> f64 {
    times.sort_by(f64::total_cmp);
    times[times.len() * 95 / 100 - 1]
}

#[test]
#[ignore = "a measurement, for a release build"]
fn how_long_the_option_chain_takes_to_open_and_to_change() {
    let host = HostChannel::new();
    let mut config = EngineConfig::new(flinttrade_screens::tracking::root());
    config.host = host.clone();
    config.viewport = Size::new(px(1100.0), px(1100.0));
    let mut app = Headless::start(config).expect("engine starts");
    app.first_render().expect("first render");

    let mut timed = |at: usize| {
        let begun = Instant::now();
        show(&host, Some(chain(at)));
        app.wait_for(&format!("text:price {at}"))
            .expect("the chain");
        let took = begun.elapsed().as_secs_f64() * 1000.0;
        assert!(app.screen().shows(&format!("{}.00", at * 100)));
        took
    };
    let changes: Vec<f64> = (1..=TICKS).map(&mut timed).collect();
    let openings = (1..=OPENINGS)
        .map(|turn| {
            show(&host, None);
            app.wait_for_gone("id:chain-table", Duration::from_secs(5))
                .expect("closed");
            let at = TICKS + turn;
            let begun = Instant::now();
            show(&host, Some(chain(at)));
            app.wait_for(&format!("text:price {at}"))
                .expect("the chain");
            begun.elapsed().as_secs_f64() * 1000.0
        })
        .collect();
    let figures = serde_json::json!({
        "chain_open_ms": most(openings),
        "chain_change_ms": most(changes),
    });
    eprintln!("{figures}");
    if let Some(file) = std::env::var_os("FLINTTRADE_SPEED_OUT") {
        std::fs::write(file, figures.to_string()).expect("written");
    }
}
