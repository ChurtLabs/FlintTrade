//! A strategy's blocks beside its boxes and its code, drawn by NSH's own
//! engine without a window: a press, a choice and typing only ask the host,
//! and what the host sends is what shows.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use flinttrade_screens::tracking::{
    ACT_POST, Act, Action, SCREEN_EVENT, Screen, Shown,
    page::{Block, Control, Field, Look, Page, Part},
    workbench::{
        BlockRow, BoxLine, CodeBox, CodeMistake, Inspector, Side, Slot, SlotKind, Word, Workbench,
    },
};
use nsh_core::{Size, prelude::px};
use nsh_engine::{EngineConfig, HostChannel};
use nsh_testing::Headless;

type Acts = Arc<Mutex<Vec<Act>>>;

fn bench(side: Side) -> Workbench {
    Workbench {
        blocks: vec![
            BlockRow {
                id: Some("block:/exits".into()),
                lead: "Exits".into(),
                heading: true,
                ..BlockRow::default()
            },
            BlockRow {
                id: Some("block:/rules/0".into()),
                depth: 1,
                lead: "If".into(),
                detail: "close is above open".into(),
                chosen: true,
                ..BlockRow::default()
            },
        ],
        add: vec![Control::Button {
            id: "add:buy".into(),
            label: "Buy".into(),
            look: Look::Outline,
            disabled: false,
        }],
        tabs: Vec::new(),
        side,
    }
}

fn boxes(op: &str) -> Side {
    let typed = |id: &str, value: &str| Slot {
        id: id.into(),
        note: None,
        share: 1.0,
        kind: SlotKind::Box {
            field: Field {
                value: Some(value.into()),
                code: true,
                ..Field::default()
            },
        },
    };
    Side::Block(Inspector {
        title: "If".into(),
        lines: vec![BoxLine {
            id: "0".into(),
            slots: vec![
                typed("left", "close"),
                Slot {
                    id: "op".into(),
                    note: None,
                    share: 1.0,
                    kind: SlotKind::Pick {
                        label: "How they compare".into(),
                        labelled: false,
                        options: vec![
                            (">".into(), "is above".into()),
                            ("<".into(), "is below".into()),
                        ],
                        value: op.into(),
                        disabled: false,
                    },
                },
                typed("right", "open"),
            ],
            remove: Some(("drop:0".into(), "Remove this condition".into())),
        }],
        words_title: "Words".into(),
        words: vec![Word {
            id: "word:ema".into(),
            name: "ema".into(),
            insert: "ema(".into(),
            help: "exponential moving average".into(),
        }],
        ..Inspector::default()
    })
}

fn code(shown: Option<u32>, mistakes: Vec<CodeMistake>) -> Side {
    let mut text: String = (1..=300).map(|n| format!("v{n} = close\n")).collect();
    text.push_str("last = open");
    Side::Code(CodeBox {
        id: "code".into(),
        text,
        shown,
        caret: "caret:".into(),
        mistakes,
        ..CodeBox::default()
    })
}

fn show(host: &HostChannel, side: Side) {
    let page = Page {
        blocks: vec![Block::new(
            "bench",
            Part::Workbench {
                bench: Box::new(bench(side)),
                height: 480.0,
            },
        )],
        ..Page::default()
    };
    let shown = Shown {
        key: String::new(),
        screen: Some(Screen::Page(Box::new(page))),
    };
    host.send(SCREEN_EVENT, serde_json::to_value(shown).expect("shown"))
        .expect("send the page");
}

fn start(side: Side) -> (Headless, HostChannel, Acts) {
    let host = HostChannel::new();
    let acts: Acts = Arc::default();
    let seen = Arc::clone(&acts);
    host.handle(ACT_POST, move |call| {
        if let Ok(act) = serde_json::from_value::<Act>(call.data().clone()) {
            seen.lock().expect("acts").push(act);
        }
    });
    show(&host, side);
    let mut config = EngineConfig::new(flinttrade_screens::tracking::root());
    config.host = host.clone();
    config.viewport = Size::new(px(1000.0), px(640.0));
    let mut app = Headless::start(config).expect("engine starts");
    app.first_render().expect("first render");
    app.idle(Duration::from_millis(60)).expect("settle");
    (app, host, acts)
}

fn on_screen(app: &Headless, words: &str) -> bool {
    app.screen()
        .layout(&format!("text:{words}"))
        .expect("a selector")
        .is_some()
}

/// Lets the engine work until `words` show, or for five seconds: a busy
/// computer can take longer over a screen than any fixed wait.
fn shows_in_time(app: &mut Headless, words: &str) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !on_screen(app, words) && Instant::now() < deadline {
        app.idle(Duration::from_millis(20)).expect("settle");
    }
    on_screen(app, words)
}

fn posted(acts: &Acts) -> Vec<String> {
    acts.lock()
        .expect("acts")
        .iter()
        .filter_map(|act| match &act.action {
            Action::Press { id } => Some(id.clone()),
            Action::Field { id, text } => Some(format!("{id}={text}")),
            _ => None,
        })
        .collect()
}

#[test]
fn presses_only_ask_the_host() {
    let (mut app, _host, acts) = start(boxes(">"));
    for press in [
        "press-block:/exits",
        "press-add:buy",
        "press-drop:0",
        "press-word:ema",
    ] {
        app.press(&format!("id:{press}")).expect(press);
    }
    assert_eq!(
        posted(&acts),
        ["block:/exits", "add:buy", "drop:0", "word:ema"]
    );
}

#[test]
fn a_choice_opens_posts_and_shows_what_the_host_answers() {
    let (mut app, host, acts) = start(boxes(">"));
    assert!(on_screen(&app, "is above") && !on_screen(&app, "is below"));
    app.press("text:is above").expect("open the choice");
    app.idle(Duration::from_millis(60)).expect("settle");
    app.press("text:is below").expect("choose");
    app.idle(Duration::from_millis(60)).expect("settle");
    assert_eq!(posted(&acts), ["op=<"]);
    show(&host, boxes("<"));
    app.idle(Duration::from_millis(60)).expect("settle");
    assert!(on_screen(&app, "is below") && !on_screen(&app, "is above"));
}

#[test]
fn the_code_shows_the_line_asked_for_and_what_is_wrong() {
    let (mut app, host, acts) = start(code(None, Vec::new()));
    assert!(shows_in_time(&mut app, "v1 = close"));
    assert!(!on_screen(&app, "last = open"));
    let wrong = CodeMistake {
        id: "mistake:0".into(),
        line: Some(301),
        at: "Line 301".into(),
        message: "there is nothing called open".into(),
    };
    show(&host, code(Some(301), vec![wrong]));
    assert!(shows_in_time(&mut app, "last = open"));
    assert!(shows_in_time(&mut app, "there is nothing called open"));
    assert!(posted(&acts).contains(&"caret:301".to_owned()));
}
