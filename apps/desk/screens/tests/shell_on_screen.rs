//! The main window's shell drawn by NSH's own engine, without a window:
//! the host sends the layouts and a dock layout, the shell shows the
//! layout bar, the Practice band and a tab per widget, and tells the host
//! what the user did (a layout tab pressed, a widget closed, the dock
//! changed).

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use flinttrade_screens::shell::{
    Action, LAYOUT_EVENT, LAYOUT_POST, LayoutChanged, PANEL_EVENT, PanelAction, REMOVED_POST,
    Removed, STATE_EVENT, SWITCH_POST, ShellState, ShownLayout, Switch,
};
use flinttrade_screens::tracking::{
    ACT_POST, Act, Action as Pressed, SCREEN_EVENT, Screen, Shown,
    safety::{Card, Line, Safety},
};
use nsh_base::dock::{DockAreaLayout, DockLayout, PanelKeys};
use nsh_core::{Size, prelude::px};
use nsh_engine::{EngineConfig, HostChannel};
use nsh_testing::Headless;
use serde_json::Value;

fn state(band: Option<&str>) -> ShellState {
    ShellState {
        band: band.map(str::to_owned),
        frame_width: 3.0,
        top_bar_height: 32.0,
        layouts: vec!["Scalper Zone".into(), "Options Desk".into()],
        active: 0,
        can_add: true,
        add_label: "Add a layout".into(),
        close_label: "Close".into(),
        empty: false,
        font: String::new(),
    }
}

fn layout() -> ShownLayout {
    let layout = DockAreaLayout::new(
        DockLayout::h_split()
            .child(DockLayout::tabs().panel("w1").panel("w2"), None)
            .child(DockLayout::tabs().panel("w3"), None),
    );
    ShownLayout {
        serial: 1,
        state: layout.to_state(&PanelKeys),
    }
}

/// Every post the shell made, by name, in order.
type Posts = Arc<Mutex<Vec<(String, Value)>>>;

/// NSH's warnings, on the test's output.
struct Warnings;

impl log::Log for Warnings {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= log::Level::Warn
    }
    fn log(&self, record: &log::Record<'_>) {
        if self.enabled(record.metadata()) {
            eprintln!("{}: {}", record.target(), record.args());
        }
    }
    fn flush(&self) {}
}

fn start(host: &HostChannel) -> (Headless, Posts) {
    if log::set_logger(&Warnings).is_ok() {
        log::set_max_level(log::LevelFilter::Warn);
    }
    let posts: Posts = Arc::default();
    for name in [LAYOUT_POST, SWITCH_POST, REMOVED_POST, ACT_POST] {
        let seen = Arc::clone(&posts);
        host.handle(name, move |call| {
            seen.lock()
                .expect("posts")
                .push((name.to_owned(), call.data().clone()));
        });
    }
    let mut config = EngineConfig::new(flinttrade_screens::shell::root());
    config.host = host.clone();
    config.viewport = Size::new(px(1200.0), px(800.0));
    let mut app = Headless::start(config).expect("engine starts");
    app.first_render().expect("first render");
    (app, posts)
}

fn wait_for_post(app: &mut Headless, posts: &Posts, name: &str) -> Value {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some((_, data)) = posts
            .lock()
            .expect("posts")
            .iter()
            .rev()
            .find(|(n, _)| n == name)
        {
            return data.clone();
        }
        assert!(Instant::now() < deadline, "no {name} post");
        app.idle(Duration::from_millis(20)).expect("settle");
    }
}

fn keys(state: &nsh_base::dock::DockAreaState) -> Vec<String> {
    fn walk(node: &nsh_base::dock::PanelState, out: &mut Vec<String>) {
        if let Some(id) = node.panel_id() {
            out.push(id.to_string());
        }
        for child in &node.children {
            walk(child, out);
        }
    }
    let mut out = Vec::new();
    walk(&state.center, &mut out);
    out
}

#[test]
fn the_shell_shows_the_layouts_and_a_tab_per_widget() {
    let host = HostChannel::new();
    host.send(STATE_EVENT, serde_json::to_value(state(None)).unwrap())
        .unwrap();
    host.send(LAYOUT_EVENT, serde_json::to_value(layout()).unwrap())
        .unwrap();
    let (mut app, posts) = start(&host);

    for shown in ["Scalper Zone", "Options Desk", "+"] {
        app.wait_for(&format!("text:{shown}"))
            .unwrap_or_else(|e| panic!("{shown}: {e}"));
    }
    for id in [
        "top-bar", "tab-w1", "tab-w2", "tab-w3", "panel-w1", "panel-w3",
    ] {
        app.wait_for(&format!("id:{id}"))
            .unwrap_or_else(|e| panic!("{id}: {e}"));
    }
    // No Practice band without Practice.
    assert_eq!(app.screen().count("id:practice-band"), Ok(0));

    // A layout tab tells the host which.
    app.press("id:layout-1").expect("press the second layout");
    let switch: Switch =
        serde_json::from_value(wait_for_post(&mut app, &posts, SWITCH_POST)).unwrap();
    assert_eq!(switch, Switch { index: 1 });

    // Closing a tab removes the widget and reports the new layout.
    app.press("id:close-w2").expect("close the second widget");
    let removed: Removed =
        serde_json::from_value(wait_for_post(&mut app, &posts, REMOVED_POST)).unwrap();
    assert_eq!(removed.panel, "w2");
    let changed: LayoutChanged =
        serde_json::from_value(wait_for_post(&mut app, &posts, LAYOUT_POST)).unwrap();
    assert_eq!(changed.serial, 1);
    assert_eq!(keys(&changed.state), ["w1", "w3"]);
}

#[test]
fn practice_frames_the_window_and_the_host_adds_widgets() {
    let host = HostChannel::new();
    host.send(
        STATE_EVENT,
        serde_json::to_value(state(Some("Practice. Nothing reaches a broker."))).unwrap(),
    )
    .unwrap();
    host.send(LAYOUT_EVENT, serde_json::to_value(layout()).unwrap())
        .unwrap();
    let (mut app, posts) = start(&host);
    app.wait_for("text:Practice. Nothing reaches a broker.")
        .expect("the band");
    app.wait_for("id:tab-w3").expect("the dock");

    host.send(
        PANEL_EVENT,
        serde_json::to_value(PanelAction {
            action: Action::Add,
            panel: "w9".into(),
        })
        .unwrap(),
    )
    .unwrap();
    app.wait_for("id:tab-w9").expect("the added widget's tab");
    let changed: LayoutChanged =
        serde_json::from_value(wait_for_post(&mut app, &posts, LAYOUT_POST)).unwrap();
    assert!(keys(&changed.state).contains(&"w9".to_owned()));

    // An empty layout shows the picker in place of the dock.
    let mut empty = state(None);
    empty.empty = true;
    host.send(STATE_EVENT, serde_json::to_value(empty).unwrap())
        .unwrap();
    app.wait_for("id:picker").expect("the picker");
    assert_eq!(app.screen().count("id:tab-w3"), Ok(0));
    assert_eq!(app.screen().count("id:practice-band"), Ok(0));
}

fn kill_switch(on: bool) -> Screen {
    Screen::Safety(Safety {
        practice: None,
        cards: vec![Card {
            title: "Kill switch".into(),
            alert: on,
            lines: vec![Line::Switch {
                label: if on { "Turn off" } else { "Turn on" }.into(),
                on,
            }],
            ..Card::default()
        }],
        detail: "Safety notices stay until closed.".into(),
    })
}

#[test]
fn a_widget_sent_as_a_screen_is_drawn_by_the_shell_in_its_place() {
    let host = HostChannel::new();
    host.send(STATE_EVENT, serde_json::to_value(state(None)).unwrap())
        .unwrap();
    host.send(LAYOUT_EVENT, serde_json::to_value(layout()).unwrap())
        .unwrap();
    let shown = |on| Shown {
        key: "w3".into(),
        screen: Some(kill_switch(on)),
    };
    host.send(SCREEN_EVENT, serde_json::to_value(shown(false)).unwrap())
        .unwrap();
    let (mut app, posts) = start(&host);
    app.wait_for("id:panel-w3").expect("the widget's place");
    app.wait_for("text:KILL SWITCH")
        .expect("the screen, drawn by NSH");
    app.press("label:Turn on").expect("press the switch");
    let act: Act = serde_json::from_value(wait_for_post(&mut app, &posts, ACT_POST)).unwrap();
    assert_eq!(
        act,
        Act {
            key: "w3".into(),
            action: Pressed::KillSwitch { on: true },
        }
    );
    // What the host says next replaces it in place; once the widget is
    // gone, its place is the host's again.
    host.send(SCREEN_EVENT, serde_json::to_value(shown(true)).unwrap())
        .unwrap();
    app.wait_for("text:Turn off").expect("the host's word");
    host.send(
        SCREEN_EVENT,
        serde_json::to_value(Shown {
            key: "w3".into(),
            screen: None,
        })
        .unwrap(),
    )
    .unwrap();
    app.wait_for_gone("text:KILL SWITCH", Duration::from_secs(5))
        .expect("the screen leaves");
    // The other widgets stay the host's own.
    app.wait_for("id:panel-w1")
        .expect("a widget the host draws");
}

fn watchlist(last: &str) -> Screen {
    use flinttrade_screens::tracking::watchlists::{
        Lists, WatchBody, WatchRow, WatchTable, Watchlists,
    };
    Screen::Watchlists(Watchlists::Lists(Box::new(Lists {
        tabs: vec!["Main".into()],
        open: Some(0),
        body: WatchBody::Table(WatchTable {
            columns: vec![
                "Name".into(),
                "LTP".into(),
                "Change".into(),
                "Change %".into(),
            ],
            rows: vec![WatchRow {
                key: "fut".into(),
                symbol: "FUT".into(),
                name: "NIFTY FUT".into(),
                last: last.into(),
                change: "+12.35".into(),
                change_pct: "+0.05%".into(),
                priced: true,
                ..WatchRow::default()
            }],
            editable: false,
            chosen: None,
            buttons: Default::default(),
        }),
        ..Lists::default()
    })))
}

#[test]
fn a_watchlist_in_the_dock_follows_its_ticks_and_posts_its_presses() {
    let host = HostChannel::new();
    host.send(STATE_EVENT, serde_json::to_value(state(None)).unwrap())
        .unwrap();
    host.send(LAYOUT_EVENT, serde_json::to_value(layout()).unwrap())
        .unwrap();
    let send = |screen: Screen| {
        host.send(
            SCREEN_EVENT,
            serde_json::to_value(Shown {
                key: "w3".into(),
                screen: Some(screen),
            })
            .unwrap(),
        )
        .unwrap();
    };
    send(watchlist("24,012.35"));
    let (mut app, posts) = start(&host);
    app.wait_for("text:24,012.35")
        .expect("the watchlist, drawn by NSH");
    let table = app.screen().id("id:watch-table").expect("the table");
    send(watchlist("24,020.00"));
    app.wait_for("text:24,020.00").expect("the tick");
    assert_eq!(app.screen().id("id:watch-table").unwrap(), table);
    app.press("text:FUT").expect("a row");
    let act: Act = serde_json::from_value(wait_for_post(&mut app, &posts, ACT_POST)).unwrap();
    assert_eq!(
        act,
        Act {
            key: "w3".into(),
            action: Pressed::Follow { key: "fut".into() },
        }
    );
}
