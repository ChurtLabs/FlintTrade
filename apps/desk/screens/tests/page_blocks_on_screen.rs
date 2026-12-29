//! The page's blocks for the Journal and the Studio window, drawn by NSH's
//! own engine without a window: named figures with their bars, months of
//! days shaded by what each made or lost with the shades' key, a box of
//! several lines where Return adds a line and presses nothing, and a
//! masked box that takes no paste.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use flinttrade_screens::tracking::{
    ACT_POST, Act, Action, SCREEN_EVENT, Screen, Shown, Tone,
    page::{BarRow, Block, Day, Field, Month, Page, Part},
};
use nsh_core::{Size, prelude::px};
use nsh_engine::{EngineConfig, HostChannel};
use nsh_testing::Headless;

type Acts = Arc<Mutex<Vec<Act>>>;

fn start(page: Page) -> (Headless, HostChannel, Acts) {
    let host = HostChannel::new();
    let acts: Acts = Arc::default();
    let seen = Arc::clone(&acts);
    host.handle(ACT_POST, move |call| {
        if let Ok(act) = serde_json::from_value::<Act>(call.data().clone()) {
            seen.lock().expect("acts").push(act);
        }
    });
    show(&host, page);
    let mut config = EngineConfig::new(flinttrade_screens::tracking::root());
    config.host = host.clone();
    config.viewport = Size::new(px(900.0), px(900.0));
    let mut app = Headless::start(config).expect("engine starts");
    app.first_render().expect("first render");
    (app, host, acts)
}

fn show(host: &HostChannel, page: Page) {
    let shown = Shown {
        key: String::new(),
        screen: Some(Screen::Page(Box::new(page))),
    };
    host.send(SCREEN_EVENT, serde_json::to_value(shown).expect("shown"))
        .expect("send the page");
}

fn settle(app: &mut Headless) {
    app.idle(Duration::from_millis(60)).expect("settle");
}

fn day(n: u8, value: Option<&str>, tone: Tone, strength: u8) -> Option<Day> {
    Some(Day {
        day: n.to_string(),
        value: value.map(str::to_owned),
        tone,
        strength,
        today: n == 3,
        faint: n > 3,
        detail: format!("{n} December 2026"),
    })
}

fn page(note_reset: u64) -> Page {
    Page {
        blocks: vec![
            Block::new(
                "by-strategy",
                Part::Bars {
                    rows: vec![
                        BarRow {
                            label: "Iron fly".into(),
                            share: 1.0,
                            value: "₹12,500.00".into(),
                            tone: Tone::Up,
                            note: Some("4 fills".into()),
                        },
                        BarRow {
                            label: "Strangle".into(),
                            share: 0.4,
                            value: "-₹5,000.00".into(),
                            tone: Tone::Down,
                            note: None,
                        },
                    ],
                },
            ),
            Block::new(
                "progress",
                Part::Bars {
                    rows: vec![BarRow {
                        share: 0.25,
                        value: "Step 25 of 100".into(),
                        ..BarRow::default()
                    }],
                },
            ),
            Block::new(
                "calendar",
                Part::Calendar {
                    months: vec![Month {
                        title: "December 2026".into(),
                        total: "₹7,500.00".into(),
                        tone: Tone::Up,
                        heads: ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]
                            .map(str::to_owned)
                            .to_vec(),
                        weeks: vec![vec![
                            None,
                            day(1, Some("₹2,500"), Tone::Up, 3),
                            day(2, Some("-₹1,000"), Tone::Down, 1),
                            day(3, None, Tone::Plain, 0),
                            day(4, None, Tone::Plain, 0),
                            None,
                            None,
                        ]],
                    }],
                    legend: Some(("Loss".into(), "Gain".into())),
                },
            ),
            Block::new(
                "note",
                Part::Field {
                    field: Field {
                        hint: "What went well today".into(),
                        value: Some("First line".into()),
                        lines: Some(8),
                        submit: Some("save".into()),
                        reset: note_reset,
                        ..Field::default()
                    },
                },
            ),
        ],
        dense: false,
        place: String::new(),
    }
}

#[test]
fn bars_show_each_name_figure_and_count() {
    let (mut app, _host, _acts) = start(page(0));
    for shown in [
        "Iron fly",
        "₹12,500.00",
        "4 fills",
        "Strangle",
        "-₹5,000.00",
    ] {
        app.wait_for(&format!("text:{shown}"))
            .unwrap_or_else(|e| panic!("{shown}: {e}"));
    }
    // A row without a name is a bar and its figure: a run's progress.
    app.wait_for("text:Step 25 of 100").expect("the progress");
}

#[test]
fn a_calendar_shows_its_month_days_figures_and_key() {
    let (mut app, _host, _acts) = start(page(0));
    for shown in [
        "December 2026",
        "₹7,500.00",
        "Mon",
        "Sun",
        "1",
        "₹2,500",
        "-₹1,000",
        "4",
        "Loss",
        "Gain",
    ] {
        app.wait_for(&format!("text:{shown}"))
            .unwrap_or_else(|e| panic!("{shown}: {e}"));
    }
}

#[test]
fn a_box_of_several_lines_takes_return_as_a_line_and_keeps_its_text() {
    let (mut app, host, acts) = start(page(0));
    app.wait_for("id:field-note").expect("the note");
    app.type_text("id:field-note", " and more").expect("type");
    app.submit("id:field-note").expect("return");
    settle(&mut app);
    let posted: Vec<Action> = acts
        .lock()
        .expect("acts")
        .iter()
        .map(|a| a.action.clone())
        .collect();
    assert!(
        !posted.contains(&Action::Press { id: "save".into() }),
        "Return presses nothing in a box of several lines"
    );
    assert!(posted.iter().any(|a| matches!(
        a,
        Action::Field { id, text } if id == "note" && text.starts_with("First line and more")
    )));
    // The page sent again with the same reset keeps what was typed.
    show(&host, page(0));
    settle(&mut app);
    let typed = app
        .screen()
        .input_text("id:field-note")
        .unwrap()
        .map(str::to_owned)
        .unwrap_or_default();
    assert!(typed.starts_with("First line and more"), "{typed}");
}

#[test]
fn a_box_that_takes_no_paste_keeps_only_what_is_typed() {
    let mut p = page(0);
    p.blocks.push(Block::new(
        "password",
        Part::Field {
            field: Field {
                hint: "Password".into(),
                masked: true,
                no_paste: true,
                ..Field::default()
            },
        },
    ));
    p.blocks.push(Block::new(
        "key",
        Part::Field {
            field: Field {
                hint: "API key".into(),
                masked: true,
                ..Field::default()
            },
        },
    ));
    let (mut app, _host, _acts) = start(p);
    app.wait_for("id:field-password").expect("the password box");
    app.paste(
        "id:field-password",
        &nsh_core::PasteEvent::new("from-the-clipboard"),
    )
    .expect("paste");
    app.type_text("id:field-password", "typed").expect("type");
    // Another masked box takes a paste as usual.
    app.paste("id:field-key", &nsh_core::PasteEvent::new("sk-pasted"))
        .expect("paste");
    settle(&mut app);
    let screen = app.screen();
    assert_eq!(
        screen.input_text("id:field-password").unwrap(),
        Some("typed")
    );
    assert_eq!(
        screen.input_text("id:field-key").unwrap(),
        Some("sk-pasted")
    );
}
