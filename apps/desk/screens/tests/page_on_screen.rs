//! A page of blocks drawn by NSH's own engine, without a window: the
//! words, tiles, tables and controls the host sends; a press, a switch and
//! what is typed posted to the host; a field keeping what is typed while
//! the page changes around it; and a masked field that never takes text
//! from the host and empties only when the host says.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use flinttrade_screens::tracking::{
    ACT_POST, Act, Action, SCREEN_EVENT, Screen, Shown, Tone,
    board::{Cell, Column, Table},
    page::{Block, Control, Field, LogLine, Look, Page, Part, Tile},
};
use nsh_core::{Size, geometry::point, platform::Os, prelude::px};
use nsh_engine::{EngineConfig, HostChannel};
use nsh_testing::Headless;

struct HostWindows;

impl nsh_core::desktop::WindowBackend for HostWindows {
    fn command(&self, _: nsh_core::NodeId, _: &nsh_core::desktop::DesktopCommand) {}
}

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
    // A Linux desktop, where a view can keep the wheel for itself, with the
    // root drawn inline as the desk embeds it.
    config.environment.os = Os::Linux;
    config.windows = Some(Arc::new(HostWindows));
    config.viewport = Size::new(px(720.0), px(900.0));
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

fn settle(app: &mut Headless) {
    app.idle(Duration::from_millis(60)).expect("settle");
}

fn field(id: &str, value: Option<&str>, masked: bool, reset: u64) -> Block {
    Block::new(
        id,
        Part::Field {
            field: Field {
                label: Some(format!("{id} label")),
                hint: format!("{id} hint"),
                value: value.map(str::to_owned),
                masked,
                submit: Some("connect".into()),
                reset,
                ..Field::default()
            },
        },
    )
}

fn page(status: &str, address: Option<&str>, key_reset: u64) -> Page {
    Page {
        blocks: vec![
            Block::new(
                "title",
                Part::Title {
                    text: "Automation".into(),
                },
            ),
            Block::new(
                "status",
                Part::Text {
                    text: status.into(),
                    tone: Tone::Good,
                    small: true,
                    mono: false,
                },
            ),
            Block::new(
                "tiles",
                Part::Tiles {
                    tiles: vec![Tile {
                        label: "Strategies".into(),
                        value: "3".into(),
                        tone: Tone::Plain,
                        detail: Some("2 running".into()),
                    }],
                },
            ),
            Block::new(
                "tabs",
                Part::Controls {
                    controls: vec![
                        Control::Tab {
                            id: "tab-0".into(),
                            label: "Strategies".into(),
                            chosen: true,
                        },
                        Control::Button {
                            id: "refresh".into(),
                            label: "Refresh".into(),
                            look: Look::Outline,
                            disabled: false,
                        },
                        Control::Button {
                            id: "more".into(),
                            label: "Load more".into(),
                            look: Look::Primary,
                            disabled: true,
                        },
                        Control::Switch {
                            id: "system".into(),
                            label: "System jobs".into(),
                            on: false,
                        },
                    ],
                },
            ),
            field("address", address, false, 0),
            field("key", None, true, key_reset),
            Block::new(
                "table",
                Part::Table {
                    table: Table {
                        columns: vec![
                            Column {
                                title: "Name".into(),
                                width: 200.0,
                                grow: true,
                                ..Column::default()
                            },
                            Column {
                                title: String::new(),
                                width: 90.0,
                                ..Column::default()
                            },
                        ],
                        rows: vec![vec![
                            Cell::plain("Iron fly"),
                            Cell::press("Show log", "log:s1"),
                        ]],
                    },
                },
            ),
            Block::new(
                "lines",
                Part::Lines {
                    lines: vec![LogLine {
                        time: Some("10:41:00".into()),
                        level: Some("ERROR".into()),
                        text: "Broker refused".into(),
                        tone: Tone::Bad,
                    }],
                },
            ),
        ],
        dense: false,
        place: String::new(),
        ..Page::default()
    }
}

#[test]
fn a_page_shows_its_blocks_and_posts_its_presses() {
    let (mut app, _host, acts) = start(page("Connected", Some("http://127.0.0.1:8888"), 0));
    for shown in [
        "Automation",
        "Connected",
        "Strategies",
        "3",
        "2 running",
        "Refresh",
        "Iron fly",
        "Broker refused",
        "address label",
    ] {
        app.wait_for(&format!("text:{shown}"))
            .unwrap_or_else(|e| panic!("{shown}: {e}"));
    }
    assert!(!app.screen().enabled("id:press-more").unwrap());
    app.press("id:press-refresh").expect("refresh");
    app.press("id:press-log:s1").expect("a cell that presses");
    app.press("id:press-tab-0").expect("a tab");
    app.press("label:System jobs").expect("a switch");
    assert_eq!(
        acts_after(&mut app, &acts, 4),
        [
            Action::Press {
                id: "refresh".into()
            },
            Action::Press {
                id: "log:s1".into()
            },
            Action::Press { id: "tab-0".into() },
            Action::Check {
                id: "system".into(),
                on: true
            },
        ]
    );
}

#[test]
fn a_field_keeps_what_is_typed_while_the_page_changes() {
    let (mut app, host, acts) = start(page("Connected", Some("http://127.0.0.1:8888"), 0));
    app.wait_for("text:address label").expect("the field");
    assert_eq!(
        app.screen().input_text("id:field-address").unwrap(),
        Some("http://127.0.0.1:8888")
    );
    let node = app.screen().id("id:field-address").expect("the box");
    app.type_text("id:field-address", "/v1").expect("type");
    let posted = acts_after(&mut app, &acts, 1);
    assert_eq!(
        posted.last(),
        Some(&Action::Field {
            id: "address".into(),
            text: "http://127.0.0.1:8888/v1".into()
        })
    );
    // An answer that lags behind the typing does not take it away.
    show(&host, page("Reading", Some("http://127.0.0.1:8888"), 0));
    app.wait_for("text:Reading").expect("the page changed");
    settle(&mut app);
    let screen = app.screen();
    assert_eq!(screen.id("id:field-address").unwrap(), node);
    assert_eq!(
        screen.input_text("id:field-address").unwrap(),
        Some("http://127.0.0.1:8888/v1")
    );
}

#[test]
fn a_masked_field_never_takes_text_from_the_host_and_empties_when_told() {
    let mut leaky = page("Connected", None, 0);
    // Even a page that wrongly carries a masked box's text shows none.
    if let Part::Field { field } = &mut leaky.blocks[5].part {
        field.value = Some("sk-leaked".into());
    }
    let (mut app, host, acts) = start(leaky);
    app.wait_for("text:key label").expect("the key box");
    assert_eq!(app.screen().input_text("id:field-key").unwrap(), Some(""));
    app.type_text("id:field-key", "sk-secret").expect("type");
    let posted = acts_after(&mut app, &acts, 1);
    assert_eq!(
        posted.last(),
        Some(&Action::Field {
            id: "key".into(),
            text: "sk-secret".into()
        })
    );
    // What is typed is no text on the page.
    assert!(!app.screen().texts().iter().any(|t| t.contains("sk-secret")));
    // A page without a reset keeps it; one that moves the reset empties it.
    show(&host, page("Connecting", None, 0));
    app.wait_for("text:Connecting").expect("changed");
    settle(&mut app);
    assert_eq!(
        app.screen().input_text("id:field-key").unwrap(),
        Some("sk-secret")
    );
    show(&host, page("Connected", None, 1));
    app.wait_for("text:Connected").expect("changed");
    settle(&mut app);
    assert_eq!(app.screen().input_text("id:field-key").unwrap(), Some(""));
    // The posted act names the box but a log line of it never the text.
    let quiet = Action::Field {
        id: "key".into(),
        text: "sk-secret".into(),
    }
    .quiet();
    assert!(!quiet.contains("sk-secret"));
}

#[test]
fn return_in_a_field_presses_its_submit() {
    let (mut app, _host, acts) = start(page("Connected", Some("x"), 0));
    app.wait_for("text:address label").expect("the field");
    app.type_text("id:field-address", "http://127.0.0.1:8888")
        .expect("type");
    app.submit("id:field-address").expect("return");
    let posted = acts_after(&mut app, &acts, 2);
    assert_eq!(
        posted.last(),
        Some(&Action::Press {
            id: "connect".into()
        })
    );
}

#[test]
fn a_wheel_over_a_table_scrolls_the_page() {
    let rows = 60;
    let table = Table {
        columns: vec![Column {
            title: "Name".into(),
            width: 200.0,
            grow: true,
            ..Column::default()
        }],
        rows: (0..rows)
            .map(|i| vec![Cell::plain(format!("Row {i}"))])
            .collect(),
    };
    let (mut app, _host, _acts) = start(Page {
        blocks: vec![Block::new("table", Part::Table { table })],
        ..Page::default()
    });
    app.wait_for("text:Row 3").expect("the rows");
    let top = |app: &Headless| {
        let nodes = app.screen().layout_nodes();
        nodes
            .iter()
            .find(|n| n.test_id.as_deref() == Some("page-table"))
            .expect("the table")
            .bounds
            .origin
            .y
    };
    let before = top(&app);
    app.wheel("text:Row 3", point(px(0.0), px(60.0)))
        .expect("a wheel");
    assert!(top(&app) < before);
}
