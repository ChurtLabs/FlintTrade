//! The parts of the look that only FlintTrade needs, drawn without a window:
//! which broker a row belongs to when several are connected, a state's chip,
//! and the round controls of the full pages, which must still ask the desk
//! for the same things as before.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use flinttrade_screens::look::initials;
use flinttrade_screens::tracking::{
    ACT_POST, Act, Action, SCREEN_EVENT, Screen, Shown, Tone,
    board::{Cell, Column, Table},
    page::{Block, Control, Look, Page, Part},
    safety::{Card, Line, Safety, Word},
};
use nsh_core::{Size, prelude::px};
use nsh_engine::{EngineConfig, HostChannel};
use nsh_testing::Headless;

type Acts = Arc<Mutex<Vec<Act>>>;

/// One widget with `screen` on it, and what it asked for.
fn start(screen: Screen) -> (Headless, Acts) {
    let host = HostChannel::new();
    let acts: Acts = Arc::default();
    let seen = Arc::clone(&acts);
    host.handle(ACT_POST, move |call| {
        if let Ok(act) = serde_json::from_value::<Act>(call.data().clone()) {
            seen.lock().expect("acts").push(act);
        }
    });
    let shown = Shown {
        key: String::new(),
        screen: Some(screen),
    };
    host.send(SCREEN_EVENT, serde_json::to_value(shown).expect("shown"))
        .expect("send the screen");
    let mut config = EngineConfig::new(flinttrade_screens::tracking::root());
    config.host = host;
    config.viewport = Size::new(px(720.0), px(900.0));
    let mut app = Headless::start(config).expect("engine starts");
    app.first_render().expect("first render");
    (app, acts)
}

fn page(blocks: Vec<Block>) -> Screen {
    Screen::Page(Box::new(Page {
        blocks,
        ..Page::default()
    }))
}

fn acts_after(app: &mut Headless, acts: &Acts, n: usize) -> Vec<Action> {
    let deadline = Instant::now() + Duration::from_secs(5);
    while acts.lock().expect("acts").len() < n && Instant::now() < deadline {
        app.idle(Duration::from_millis(20)).expect("settle");
    }
    acts.lock()
        .expect("acts")
        .iter()
        .map(|act| act.action.clone())
        .collect()
}

/// A table of two columns, the first headed `heading`.
fn table(heading: &str, rows: Vec<Vec<Cell>>) -> Part {
    Part::Table {
        table: Table {
            columns: vec![
                Column {
                    title: heading.into(),
                    width: 200.0,
                    grow: true,
                    ..Column::default()
                },
                Column {
                    title: "State".into(),
                    width: 120.0,
                    ..Column::default()
                },
            ],
            rows,
        },
    }
}

fn noted(text: &str, note: &str) -> Cell {
    Cell {
        note: Some(note.into()),
        ..Cell::plain(text)
    }
}

#[test]
fn accounts_with_different_brokers_carry_their_brokers_badges() {
    let (dhan, kotak) = (initials("Dhan"), initials("Kotak Neo"));
    assert_ne!(dhan, kotak, "two brokers must not look the same");
    let (mut app, _) = start(page(vec![Block::new(
        "accounts-rows",
        table(
            "",
            vec![
                vec![
                    noted("Main account", "Dhan · ••••4821"),
                    Cell::toned("Can trade", Tone::Good),
                ],
                vec![
                    noted("Second account", "Kotak Neo · ••••0917"),
                    Cell::toned("Sign in again", Tone::Warn),
                ],
            ],
        ),
    )]));
    for shown in ["Main account", "Second account", "Sign in again"] {
        app.wait_for(&format!("text:{shown}"))
            .unwrap_or_else(|e| panic!("{shown}: {e}"));
    }
    for badge in [&dhan, &kotak] {
        app.wait_for(&format!("text:{badge}"))
            .unwrap_or_else(|e| panic!("the badge {badge}: {e}"));
    }
}

#[test]
fn a_list_of_brokers_carries_badges_and_other_tables_do_not() {
    let heading = flinttrade_view::words::system::BROKER;
    let row = |name: &str| vec![Cell::plain(name), Cell::plain("Known")];
    let (mut app, _) = start(page(vec![Block::new(
        "catalogue-rows",
        table(heading, vec![row("Zerodha"), row("Angel One")]),
    )]));
    for name in ["Zerodha", "Angel One"] {
        app.wait_for(&format!("text:{name}"))
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        let badge = initials(name);
        app.wait_for(&format!("text:{badge}"))
            .unwrap_or_else(|e| panic!("the badge {badge} of {name}: {e}"));
    }

    let (mut app, _) = start(page(vec![Block::new(
        "journal-rows",
        table("Symbol", vec![row("Zerodha"), row("Angel One")]),
    )]));
    app.wait_for("text:Angel One").expect("the plain table");
    for name in ["Zerodha", "Angel One"] {
        let badge = initials(name);
        assert!(
            !app.screen().shows(&badge),
            "a table about something else must not show {badge}"
        );
    }
}

#[test]
fn a_safety_card_says_its_state_in_words() {
    let (mut app, _) = start(Screen::Safety(Safety {
        practice: Some(Card {
            title: "Practice".into(),
            badge: Some(Word {
                text: "No real money".into(),
                tone: Tone::Warn,
            }),
            ..Card::default()
        }),
        cards: vec![Card {
            title: "Kill switch".into(),
            alert: true,
            badge: Some(Word {
                text: "On".into(),
                tone: Tone::Bad,
            }),
            lines: vec![Line::Note {
                text: "Every new order is refused.".into(),
                small: false,
            }],
            ..Card::default()
        }],
        detail: "Safety notices stay until closed.".into(),
    }));
    for shown in [
        "No real money",
        "On",
        "Every new order is refused.",
        "Safety notices stay until closed.",
    ] {
        app.wait_for(&format!("text:{shown}"))
            .unwrap_or_else(|e| panic!("{shown}: {e}"));
    }
}

#[test]
fn the_round_controls_still_ask_for_the_same_things() {
    let (mut app, acts) = start(page(vec![Block::new(
        "controls",
        Part::Controls {
            controls: vec![
                Control::Tab {
                    id: "tab-accounts".into(),
                    label: "Accounts".into(),
                    chosen: true,
                },
                Control::Tab {
                    id: "tab-limits".into(),
                    label: "Limits".into(),
                    chosen: false,
                },
                Control::Button {
                    id: "connect".into(),
                    label: "Connect a broker".into(),
                    look: Look::Primary,
                    disabled: false,
                },
                Control::Button {
                    id: "never".into(),
                    label: "Not yet".into(),
                    look: Look::Outline,
                    disabled: true,
                },
            ],
        },
    )]));
    app.press("text:Limits").expect("press the tab");
    app.press("text:Connect a broker")
        .expect("press the button");
    // A control that is off stays off: the press goes nowhere.
    let _ = app.press("text:Not yet");
    assert_eq!(
        acts_after(&mut app, &acts, 2),
        vec![
            Action::Press {
                id: "tab-limits".into()
            },
            Action::Press {
                id: "connect".into()
            },
        ]
    );
}
