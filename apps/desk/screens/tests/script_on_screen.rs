//! A script beside what became of its lines, drawn by NSH's own engine
//! without a window: the lines that need reading stand in groups at the
//! side, a press on a group or a line only asks the host, and the line the
//! host shows is brought into view.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use flinttrade_screens::tracking::{
    ACT_POST, Act, Action, SCREEN_EVENT, Screen, Shown, Tone,
    page::{Block, Page, Part},
    script::{Finding, Findings, Line, Script},
};
use nsh_core::{Size, prelude::px};
use nsh_engine::{EngineConfig, HostChannel};
use nsh_testing::Headless;

type Acts = Arc<Mutex<Vec<Act>>>;

fn script(shown: Option<u32>) -> Script {
    Script {
        lines: (1..=400)
            .map(|n| Line {
                text: format!("plot(value{n})"),
                tone: if n == 380 { Tone::Bad } else { Tone::Plain },
            })
            .collect(),
        shown,
        groups: vec![
            Findings {
                id: "group:0".into(),
                title: "Not converted".into(),
                count: "1 line".into(),
                tone: Tone::Bad,
                open: true,
                items: vec![Finding {
                    id: "line:380".into(),
                    at: "Line 380".into(),
                    text: "the blocked line".into(),
                    why: vec!["There is no such order here".into()],
                    chosen: shown == Some(380),
                }],
                more: None,
            },
            Findings {
                id: "group:1".into(),
                title: "Converted".into(),
                count: "399 lines".into(),
                tone: Tone::Good,
                open: false,
                items: vec![Finding {
                    text: "hidden while folded".into(),
                    ..Finding::default()
                }],
                more: None,
            },
        ],
    }
}

fn show(host: &HostChannel, script: Script) {
    let page = Page {
        blocks: vec![Block::new(
            "script",
            Part::Script {
                script: Box::new(script),
                height: 400.0,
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

fn start(script: Script) -> (Headless, HostChannel, Acts) {
    let host = HostChannel::new();
    let acts: Acts = Arc::default();
    let seen = Arc::clone(&acts);
    host.handle(ACT_POST, move |call| {
        if let Ok(act) = serde_json::from_value::<Act>(call.data().clone()) {
            seen.lock().expect("acts").push(act);
        }
    });
    show(&host, script);
    let mut config = EngineConfig::new(flinttrade_screens::tracking::root());
    config.host = host.clone();
    config.viewport = Size::new(px(900.0), px(600.0));
    let mut app = Headless::start(config).expect("engine starts");
    app.first_render().expect("first render");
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

fn presses(acts: &Acts) -> Vec<String> {
    acts.lock()
        .expect("acts")
        .iter()
        .filter_map(|act| match &act.action {
            Action::Press { id } => Some(id.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn groups_and_lines_only_ask_the_host() {
    let (mut app, _host, acts) = start(script(None));
    assert!(on_screen(&app, "There is no such order here"));
    assert!(!on_screen(&app, "hidden while folded"));
    app.press("text:Converted").expect("open the group");
    app.press("text:the blocked line").expect("show the line");
    assert_eq!(presses(&acts), ["group:1", "line:380"]);
}

#[test]
fn the_line_shown_is_brought_into_view() {
    let (mut app, host, _acts) = start(script(None));
    assert!(shows_in_time(&mut app, "plot(value1)"));
    assert!(!on_screen(&app, "plot(value380)"));
    show(&host, script(Some(380)));
    assert!(shows_in_time(&mut app, "plot(value380)"));
}

#[test]
fn a_script_that_opens_at_a_line_starts_there() {
    let (mut app, _host, _acts) = start(script(Some(380)));
    assert!(shows_in_time(&mut app, "plot(value380)"));
}
