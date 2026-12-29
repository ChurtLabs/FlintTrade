//! The option chain drawn by NSH's own engine, without a window: the host
//! sends the widget, the screen shows its controls and the view chosen, a
//! press on a price or a control is posted with what it changes, and a
//! tick keeps the table's rows and the smile's canvases.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use flinttrade_screens::tracking::{
    ACT_POST, Act, Action, Chart, Choice, Choices, Dial, Figure, Group, Key, SCREEN_EVENT, Screen,
    Shown, Stepper, Swatch, Tone,
    chain::{
        Cell, Chain, ChainBody, ChainTable, Flag, FlagButton, HeatCell, HeatGrid, HeatRow,
        OptionSide, Row, Side,
    },
    plot::{Axis, Ink, Mark, Plot, Series, Tick},
};
use nsh_core::{Size, prelude::px};
use nsh_engine::{EngineConfig, HostChannel};
use nsh_testing::Headless;

/// Every act the screen posted, in order.
type Acts = Arc<Mutex<Vec<Act>>>;

fn start(screen: Screen) -> (Headless, HostChannel, Acts) {
    let host = HostChannel::new();
    let acts: Acts = Arc::default();
    let seen = Arc::clone(&acts);
    host.handle(ACT_POST, move |call| {
        if let Ok(act) = serde_json::from_value::<Act>(call.data().clone()) {
            seen.lock().expect("acts").push(act);
        }
    });
    show(&host, screen);
    let mut config = EngineConfig::new(flinttrade_screens::tracking::root());
    config.host = host.clone();
    config.viewport = Size::new(px(1100.0), px(620.0));
    let mut app = Headless::start(config).expect("engine starts");
    app.first_render().expect("first render");
    (app, host, acts)
}

fn show(host: &HostChannel, screen: Screen) {
    let shown = Shown {
        key: String::new(),
        screen: Some(screen),
    };
    host.send(SCREEN_EVENT, serde_json::to_value(shown).expect("shown"))
        .expect("send the screen");
}

/// Waits until the screen has posted `n` acts, and returns their actions.
fn acts_after(app: &mut Headless, acts: &Acts, n: usize) -> Vec<Action> {
    let deadline = Instant::now() + Duration::from_secs(5);
    while acts.lock().expect("acts").len() < n && Instant::now() < deadline {
        app.idle(Duration::from_millis(20)).expect("settle");
    }
    acts.lock()
        .expect("acts")
        .iter()
        .map(|a| a.action.clone())
        .collect()
}

fn wait_all(app: &mut Headless, words: &[&str]) {
    for shown in words {
        app.wait_for(&format!("text:{shown}"))
            .unwrap_or_else(|e| panic!("{shown}: {e}"));
    }
}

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

fn table(call_atm: &str) -> ChainBody {
    ChainBody::Table(ChainTable {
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
                call: side(call_atm, "+3.1%", Tone::Up, true),
                put: side("74.90", "-3.6%", Tone::Down, false),
            },
        ],
    })
}

fn smile(forward: f64, lift: f64) -> ChainBody {
    ChainBody::Smile {
        key: vec![
            Key {
                label: "Call IV".into(),
                ink: Ink::Down,
                swatch: Swatch::Line,
            },
            Key {
                label: "Put IV".into(),
                ink: Ink::Up,
                swatch: Swatch::Line,
            },
        ],
        chart: Chart::Plot(Box::new(Plot {
            slots: 3,
            lines: vec![
                Series {
                    values: vec![Some(14.0 + lift), Some(13.0), Some(13.5)],
                    ink: Ink::Down,
                    dots: true,
                    ..Series::default()
                },
                Series {
                    values: vec![Some(15.0), Some(13.2), Some(12.8)],
                    ink: Ink::Up,
                    dots: true,
                    ..Series::default()
                },
            ],
            left: Some(Axis {
                lo: 12.0,
                hi: 16.0,
                ticks: vec![Tick {
                    at: 14.0,
                    text: "14.0%".into(),
                }],
            }),
            x_labels: vec![Tick {
                at: 0.0,
                text: "23,950".into(),
            }],
            live: vec![Mark {
                at: forward,
                ink: Ink::Ink,
                label: format!("Synthetic future {:.2}", 23_950.0 + 50.0 * forward),
                ..Mark::default()
            }],
            ..Plot::default()
        })),
    }
}

fn heatmap(delta: &str) -> ChainBody {
    ChainBody::Heatmap(HeatGrid {
        strike: "Strike".into(),
        columns: vec!["CE Delta".into(), "PE Delta".into()],
        rows: vec![HeatRow {
            strike: "24,000".into(),
            atm: true,
            cells: vec![
                HeatCell {
                    text: delta.into(),
                    shade: Some(0.5),
                },
                HeatCell {
                    text: "—".into(),
                    shade: None,
                },
            ],
        }],
    })
}

fn chain(view: usize, body: ChainBody, forward: &str) -> Screen {
    let choices = |group: Group, labels: &[&str], chosen: usize| Choices {
        group,
        choices: labels
            .iter()
            .enumerate()
            .map(|(i, l)| Choice {
                label: (*l).into(),
                chosen: i == chosen,
            })
            .collect(),
    };
    Screen::Chain(Box::new(Chain {
        banner: Some("Practice: orders go to the engine's Practice account.".into()),
        underlyings: Some(choices(Group::Underlying, &["NIFTY", "BANKNIFTY"], 0)),
        views: choices(Group::Tab, &["Chain", "IV smile", "Greeks heatmap"], view),
        expiries: choices(Group::Expiry, &["15 Dec 2026"], 0),
        flags: vec![
            FlagButton {
                flag: Flag::Greeks,
                label: "Greeks".into(),
                on: false,
            },
            FlagButton {
                flag: Flag::OiUnit,
                label: "OI in lots".into(),
                on: false,
            },
            FlagButton {
                flag: Flag::ClickSells,
                label: "Click adds buy".into(),
                on: false,
            },
        ],
        strikes: Stepper {
            dial: Dial::Strikes,
            label: String::new(),
            value: "10 strikes each side".into(),
            down: true,
            up: true,
            names: Some(("Fewer strikes".into(), "More strikes".into())),
        },
        figures: vec![
            Figure::new("Synthetic future", forward),
            Figure::new("ATM IV", "13.3%"),
        ],
        body,
        notes: vec!["Prices from Upstox.".into()],
    }))
}

#[test]
fn the_table_shows_the_hosts_rows_and_posts_a_pick_and_the_controls() {
    let (mut app, _, acts) = start(chain(0, table("212.40"), "24,012.35"));
    wait_all(
        &mut app,
        &[
            "Practice: orders go to the engine's Practice account.",
            "Calls (CE)",
            "Puts (PE)",
            "24,000",
            "212.40",
            "-3.6%",
            "Synthetic future",
            "24,012.35",
            "10 strikes each side",
        ],
    );
    app.press("id:notes").expect("the notes");
    app.wait_for("text:Prices from Upstox.").expect("the notes");
    app.press_key("Escape").expect("close them");
    app.wait_for_gone("text:Prices from Upstox.", Duration::from_secs(5))
        .expect("closed");
    app.press("role:button[74.90]")
        .expect("press the put's price");
    app.press("id:chain-oi_unit").expect("the unit");
    app.press("text:IV smile").expect("the smile");
    app.press("role:button[More strikes]")
        .expect("more strikes");
    app.press("id:pick-underlying").expect("the indexes");
    app.wait_for("id:choice-underlying-1").expect("the indexes");
    app.press("id:choice-underlying-1").expect("another index");
    assert_eq!(
        acts_after(&mut app, &acts, 5),
        [
            Action::Pick {
                row: 1,
                side: OptionSide::Put
            },
            Action::Flip { flag: Flag::OiUnit },
            Action::Choose {
                group: Group::Tab,
                index: 1
            },
            Action::Nudge {
                dial: Dial::Strikes,
                by: 1
            },
            Action::Choose {
                group: Group::Underlying,
                index: 1
            },
        ]
    );
}

#[test]
fn a_chain_tick_keeps_the_tables_rows_and_cells() {
    let (mut app, host, _) = start(chain(0, table("212.40"), "24,012.35"));
    app.wait_for("text:212.40").expect("the call");
    let table_node = app.screen().id("id:chain-table").expect("the table");
    let rows: Vec<_> = (0..2)
        .map(|i| {
            app.screen()
                .id(&format!("id:chain-row-{i}"))
                .expect("a row")
        })
        .collect();
    let figure = app
        .screen()
        .id("id:figure-Synthetic future")
        .expect("a figure");
    show(&host, chain(0, table("213.05"), "24,013.10"));
    app.wait_for("text:213.05").expect("the new price");
    app.wait_for("text:24,013.10").expect("the new forward");
    let screen = app.screen();
    assert_eq!(
        screen.id("id:chain-table").unwrap(),
        table_node,
        "a tick keeps the table"
    );
    for (i, id) in rows.iter().enumerate() {
        assert_eq!(
            screen.id(&format!("id:chain-row-{i}")).unwrap(),
            *id,
            "a tick keeps row {i}"
        );
    }
    assert_eq!(screen.id("id:figure-Synthetic future").unwrap(), figure);
    assert!(!screen.shows("212.40"), "no old price is left");
}

#[test]
fn a_chain_tick_keeps_the_smiles_canvases_and_moves_the_forward() {
    let (mut app, host, _) = start(chain(1, smile(1.0, 0.0), "24,000.00"));
    wait_all(
        &mut app,
        &["Call IV", "Put IV", "14.0%", "Synthetic future 24000.00"],
    );
    let still = app.screen().id("id:chain-smile-still").expect("the lines");
    let live = app.screen().id("id:chain-smile-live").expect("the mark");
    // The forward moves; the lines stay.
    show(&host, chain(1, smile(1.2, 0.0), "24,010.00"));
    app.wait_for("text:Synthetic future 24010.00")
        .expect("the forward moved");
    // The IVs move too.
    show(&host, chain(1, smile(1.2, 0.4), "24,010.00"));
    app.idle(Duration::from_millis(100)).expect("settle");
    let screen = app.screen();
    assert_eq!(screen.id("id:chain-smile-still").unwrap(), still);
    assert_eq!(screen.id("id:chain-smile-live").unwrap(), live);
    assert!(
        !screen.shows("Synthetic future 24000.00"),
        "no old mark is left"
    );
}

#[test]
fn the_heatmap_shows_each_greek_and_keeps_its_rows_on_a_tick() {
    let (mut app, host, _) = start(chain(2, heatmap("0.52"), "24,000.00"));
    wait_all(&mut app, &["CE Delta", "PE Delta", "0.52", "—"]);
    let row = app.screen().id("id:chain-heat-row-0").expect("a row");
    show(&host, chain(2, heatmap("0.55"), "24,000.00"));
    app.wait_for("text:0.55").expect("the new delta");
    assert_eq!(app.screen().id("id:chain-heat-row-0").unwrap(), row);
    // Back to the table: the view changes, the controls stay.
    show(&host, chain(0, table("212.40"), "24,000.00"));
    wait_all(&mut app, &["Calls (CE)", "212.40", "10 strikes each side"]);
    assert!(!app.screen().shows("CE Delta"));
}

/// The chain with the adopted signal model's figure after the others.
fn with_model_signal(screen: Screen, value: &str, tone: Tone) -> Screen {
    let Screen::Chain(mut chain) = screen else {
        unreachable!("a chain")
    };
    chain.figures.push(Figure {
        tone,
        ..Figure::new("Model signal", value)
    });
    Screen::Chain(chain)
}

#[test]
fn the_model_signal_figure_shows_the_underlyings_call_and_follows_it() {
    let (mut app, host, _) = start(with_model_signal(
        chain(0, table("212.40"), "24,012.35"),
        "No adopted model",
        Tone::Muted,
    ));
    wait_all(
        &mut app,
        &["Model signal", "No adopted model", "Synthetic future"],
    );
    let figure = app
        .screen()
        .id("id:figure-Model signal")
        .expect("the figure");
    // A model is adopted and a candle closes: the call shows in its place.
    show(
        &host,
        with_model_signal(chain(0, table("212.40"), "24,012.35"), "Long", Tone::Up),
    );
    app.wait_for("text:Long").expect("the call");
    // A tick moves the prices; the call stays until a candle closes.
    show(
        &host,
        with_model_signal(chain(0, table("213.05"), "24,013.10"), "Long", Tone::Up),
    );
    app.wait_for("text:213.05").expect("the tick");
    // The next candle's call.
    show(
        &host,
        with_model_signal(chain(0, table("213.05"), "24,013.10"), "Short", Tone::Down),
    );
    app.wait_for("text:Short").expect("the new call");
    let screen = app.screen();
    assert_eq!(screen.id("id:figure-Model signal").unwrap(), figure);
    assert!(!screen.shows("Long") && !screen.shows("No adopted model"));
}
