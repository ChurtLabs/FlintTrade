//! The main window's shell drawn by NSH's own engine, without a window:
//! the host sends the layouts and a dock layout, the shell shows the
//! layout bar, the Practice band and a tab per widget, and tells the host
//! what the user did (a layout tab pressed, a widget closed, the dock
//! changed).

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use flinttrade_screens::chrome::{
    Broker, Brokers, CHOICE_POST, Card as PickCard, Chrome, Menu, Pick, Picked, Row, Thumb,
};
use flinttrade_screens::look;
use flinttrade_screens::shell::{
    Action, LAYOUT_EVENT, LAYOUT_POST, LayoutChanged, PANEL_EVENT, PanelAction, REMOVED_POST,
    Removed, STATE_EVENT, SWITCH_POST, ShellState, ShownLayout, Switch,
};
use flinttrade_screens::tracking::{
    ACT_POST, Act, Action as Pressed, SCREEN_EVENT, Screen, Shown,
    safety::{Card, KillButton, KillPress, Line, Safety},
};
use nsh_base::dock::{DockAreaLayout, DockLayout, PanelKeys};
use nsh_core::{Bounds, Points, Size, prelude::px};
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
        ..ShellState::default()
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
    start_at(host, 1200.0, 800.0)
}

/// Starts the shell in a window of the given size, in points.
fn start_at(host: &HostChannel, width: f32, height: f32) -> (Headless, Posts) {
    if log::set_logger(&Warnings).is_ok() {
        log::set_max_level(log::LevelFilter::Warn);
    }
    let posts: Posts = Arc::default();
    for name in [
        LAYOUT_POST,
        SWITCH_POST,
        REMOVED_POST,
        CHOICE_POST,
        ACT_POST,
    ] {
        let seen = Arc::clone(&posts);
        host.handle(name, move |call| {
            seen.lock()
                .expect("posts")
                .push((name.to_owned(), call.data().clone()));
        });
    }
    let mut config = EngineConfig::new(flinttrade_screens::shell::root());
    config.host = host.clone();
    config.viewport = Size::new(px(width), px(height));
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
fn the_shell_shows_a_tab_per_widget_under_the_hosts_own_bar() {
    let host = HostChannel::new();
    host.send(STATE_EVENT, serde_json::to_value(state(None)).unwrap())
        .unwrap();
    host.send(LAYOUT_EVENT, serde_json::to_value(layout()).unwrap())
        .unwrap();
    let (mut app, posts) = start(&host);

    for id in [
        "top-bar", "tab-w1", "tab-w2", "tab-w3", "panel-w1", "panel-w3",
    ] {
        app.wait_for(&format!("id:{id}"))
            .unwrap_or_else(|e| panic!("{id}: {e}"));
    }
    // No Practice band without Practice.
    assert_eq!(app.screen().count("id:practice-band"), Ok(0));

    // The host's bar has the layouts, so the shell does not repeat them.
    assert_eq!(app.screen().count("id:layout-bar"), Ok(0));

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

/// The shell's own words, as a host without native views sends them.
fn filled() -> Chrome {
    let row = |id: &str, label: &str| Row {
        id: id.into(),
        label: label.into(),
        ..Row::default()
    };
    Chrome {
        app: "FlintTrade".into(),
        mode: "Practice".into(),
        clock: "09:41:07".into(),
        brokers: Brokers {
            label: "Brokers".into(),
            none: "No broker yet".into(),
            rows: vec![
                Broker {
                    name: "Dhan".into(),
                    account: "••••4821".into(),
                    state: "Connected".into(),
                    tone: flinttrade_screens::tracking::Tone::Good,
                },
                Broker {
                    name: "Kotak Neo".into(),
                    account: "••••0077".into(),
                    state: "Log in again".into(),
                    tone: flinttrade_screens::tracking::Tone::Warn,
                },
            ],
        },
        menus: vec![Menu {
            id: "view".into(),
            label: "View".into(),
            heading: Some("Theme".into()),
            rows: vec![
                Row {
                    chosen: true,
                    ..row("matte", "Matte")
                },
                row("light", "Light"),
            ],
        }],
        layout_menus: vec![Menu {
            id: "widgets".into(),
            label: "Widgets".into(),
            heading: None,
            rows: vec![row("chain", "Option chain")],
        }],
        panel_rows: vec![row("payoff", "Payoff")],
        panel_label: "Add a widget here".into(),
        titles: [("w1", "Scalper"), ("w2", "Orders"), ("w3", "Kill switch")]
            .into_iter()
            .map(|(key, title)| (key.to_owned(), title.to_owned()))
            .collect(),
        quiet: "No market data. Connect a broker.".into(),
        pick: Pick {
            heading: "Pick a layout".into(),
            note: "You can change it later.".into(),
            cards: vec![
                PickCard {
                    id: "scalper".into(),
                    name: "Scalper".into(),
                    detail: "Quick orders".into(),
                    tree: Thumb::split(1.0, vec![Thumb::pane(75.0), Thumb::pane(25.0)]),
                },
                PickCard {
                    id: "classic".into(),
                    name: "Classic".into(),
                    detail: "Chart and orders".into(),
                    tree: Thumb::split(
                        1.0,
                        vec![Thumb::pane(52.0), Thumb::pane(23.0), Thumb::pane(25.0)],
                    ),
                },
            ],
        },
        ..Chrome::default()
    }
}

/// The state of a host that has no native views of its own: the shell draws
/// its bars, its menus and its picker itself.
fn drawn_here() -> ShellState {
    let palette = flinttrade_view::theme::palette(
        flinttrade_view::theme::ThemeId::Matte,
        flinttrade_view::theme::DayResult::None,
    );
    ShellState {
        grounds: look::grounds(&palette),
        drawn_here: true,
        chrome: filled(),
        ..state(None)
    }
}

/// Starts a host that has no native views, `width` by `height` points.
fn start_drawn_here(state: &ShellState, width: f32, height: f32) -> (Headless, Posts) {
    let host = HostChannel::new();
    host.send(STATE_EVENT, serde_json::to_value(state).unwrap())
        .unwrap();
    host.send(LAYOUT_EVENT, serde_json::to_value(layout()).unwrap())
        .unwrap();
    start_at(&host, width, height)
}

/// Where the view `selector` names stands in the window.
fn place(app: &Headless, selector: &str) -> Bounds<Points> {
    app.screen()
        .layout(selector)
        .expect("a selector")
        .expect("on the screen")
        .bounds
}

/// The latest choice the host heard about.
fn picked(app: &mut Headless, posts: &Posts) -> Picked {
    serde_json::from_value(wait_for_post(app, posts, CHOICE_POST)).unwrap()
}

#[test]
fn a_host_without_views_gets_the_top_bar_and_its_menus() {
    let (mut app, posts) = start_drawn_here(&drawn_here(), 1200.0, 800.0);
    for words in ["FlintTrade", "Practice", "09:41:07", "2 Brokers", "View"] {
        app.wait_for(&format!("text:{words}")).unwrap();
    }
    // The bar is the look's 48 points high.
    let bar = place(&app, "id:top-bar");
    assert!(
        (bar.size.height.0 - look::size::TOP_BAR).abs() < 0.5,
        "{bar:?}"
    );

    // A menu opens over the desk, and a row tells the host.
    app.press("id:menu-button-view").unwrap();
    app.wait_for("text:Theme").unwrap();
    app.press("id:row-light").unwrap();
    let choice = picked(&mut app, &posts);
    assert_eq!(
        (choice.menu.as_str(), choice.row.as_str(), choice.panel),
        ("view", "light", None)
    );
    app.wait_for_gone("id:row-light", Duration::from_secs(5))
        .unwrap();
}

/// A press is heard only by the button it began on, and the clock moves each
/// second: it replaces no button and closes no menu.
#[test]
fn the_clock_replaces_no_button_and_closes_no_menu() {
    let state = drawn_here();
    let (mut app, _posts) = start_drawn_here(&state, 1200.0, 800.0);
    let buttons = [
        "id:brokers",
        "id:menu-button-view",
        "id:menu-button-widgets",
        "id:layout-1",
    ];
    for button in buttons {
        app.wait_for(button).unwrap();
    }
    let nodes = |app: &Headless| {
        buttons.map(|b| {
            let node = app.screen().press_target(b).expect(b);
            assert!(node.is_some(), "{b} takes a press");
            node
        })
    };
    let before = nodes(&app);
    let mut later = state;
    let mut tick = |app: &mut Headless, clock: &str| {
        later.chrome.clock = clock.into();
        app.send_host_event(STATE_EVENT, serde_json::to_value(&later).unwrap())
            .unwrap();
        app.wait_for(&format!("text:{clock}")).unwrap();
    };
    tick(&mut app, "09:41:08");
    assert_eq!(nodes(&app), before);

    app.press("id:menu-button-view").unwrap();
    app.wait_for("id:row-light").unwrap();
    let row = app.screen().press_target("id:row-light").unwrap();
    tick(&mut app, "09:41:09");
    assert_eq!(app.screen().press_target("id:row-light").unwrap(), row);
}

#[test]
fn a_layout_tab_tells_the_host_which() {
    let (mut app, posts) = start_drawn_here(&drawn_here(), 1200.0, 800.0);
    for shown in ["Scalper Zone", "Options Desk", "+"] {
        app.wait_for(&format!("text:{shown}"))
            .unwrap_or_else(|e| panic!("{shown}: {e}"));
    }
    app.press("id:layout-1").expect("press the second layout");
    let switch: Switch =
        serde_json::from_value(wait_for_post(&mut app, &posts, SWITCH_POST)).unwrap();
    assert_eq!(switch, Switch { index: 1 });
}

#[test]
fn the_layout_bars_own_menu_adds_a_widget() {
    let (mut app, posts) = start_drawn_here(&drawn_here(), 1200.0, 800.0);
    app.wait_for("id:menu-button-widgets").unwrap();
    app.press("id:menu-button-widgets").unwrap();
    app.wait_for("id:row-chain").unwrap();
    app.press("id:row-chain").unwrap();
    let choice = picked(&mut app, &posts);
    assert_eq!(
        (choice.menu.as_str(), choice.row.as_str()),
        ("widgets", "chain")
    );
}

#[test]
fn every_broker_account_is_listed_with_its_state() {
    let (mut app, _posts) = start_drawn_here(&drawn_here(), 1200.0, 800.0);
    app.wait_for("id:brokers").unwrap();
    app.press("id:brokers").unwrap();
    for words in [
        "Dhan",
        "••••4821",
        "Connected",
        "Kotak Neo",
        "••••0077",
        "Log in again",
    ] {
        app.wait_for(&format!("text:{words}")).unwrap();
    }

    // One broker is called by its name; none at all says so.
    let mut one = drawn_here();
    one.chrome.brokers.rows.truncate(1);
    let (mut app, _posts) = start_drawn_here(&one, 1200.0, 800.0);
    app.wait_for("text:Dhan").unwrap();
    let mut none = drawn_here();
    none.chrome.brokers.rows.clear();
    let (mut app, _posts) = start_drawn_here(&none, 1200.0, 800.0);
    app.wait_for("text:No broker yet").unwrap();
}

#[test]
fn a_widgets_own_menu_and_its_quiet_words_are_drawn_here_too() {
    let (mut app, posts) = start_drawn_here(&drawn_here(), 1200.0, 800.0);
    app.wait_for("text:Scalper").unwrap();
    app.wait_for("text:No market data. Connect a broker.")
        .unwrap();
    app.press("id:menu-w3").unwrap();
    app.wait_for("id:row-payoff").unwrap();
    app.press("id:row-payoff").unwrap();
    let choice = picked(&mut app, &posts);
    assert_eq!(choice.menu, flinttrade_screens::chrome::PANEL_MENU_NAME);
    assert_eq!(choice.row, "payoff");
    assert_eq!(choice.panel.as_deref(), Some("w3"));
}

#[test]
fn an_empty_desk_offers_the_templates_as_cards() {
    for (width, height) in [(1200.0, 800.0), (390.0, 844.0)] {
        let empty = ShellState {
            empty: true,
            ..drawn_here()
        };
        let (mut app, posts) = start_drawn_here(&empty, width, height);
        app.wait_for("text:Pick a layout").unwrap();
        app.wait_for("text:Chart and orders").unwrap();
        // Every card stands inside the window, on a phone too.
        for card in ["id:template-scalper", "id:template-classic"] {
            let at = place(&app, card);
            assert!(
                at.origin.x.0 >= 0.0 && at.origin.x.0 + at.size.width.0 <= width + 0.5,
                "{card} at {at:?} in {width}"
            );
        }
        app.press("id:template-classic").unwrap();
        let choice = picked(&mut app, &posts);
        assert_eq!(choice.menu, flinttrade_screens::chrome::TEMPLATE_MENU);
        assert_eq!(choice.row, "classic");
    }
}

#[test]
fn a_phone_shows_one_pane_at_a_time_and_nothing_wider_than_itself() {
    let (mut app, _posts) = start_drawn_here(&drawn_here(), 390.0, 844.0);
    app.wait_for("text:FlintTrade").unwrap();
    app.wait_for("id:tab-w1").unwrap();
    // The time steps aside, and the desk's bars keep to the screen.
    assert_eq!(app.screen().count("text:09:41:07"), Ok(0));
    for bar in ["id:top-bar", "id:layout-bar"] {
        let at = place(&app, bar);
        assert!(
            at.origin.x.0 >= -0.5 && at.origin.x.0 + at.size.width.0 <= 390.5,
            "{bar} at {at:?}"
        );
    }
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
            beside: None,
        })
        .unwrap(),
    )
    .unwrap();
    app.wait_for("id:tab-w9").expect("the added widget's tab");
    let changed: LayoutChanged =
        serde_json::from_value(wait_for_post(&mut app, &posts, LAYOUT_POST)).unwrap();
    assert!(keys(&changed.state).contains(&"w9".to_owned()));

    // One asked for beside a widget joins that widget's own tab group.
    host.send(
        PANEL_EVENT,
        serde_json::to_value(PanelAction {
            action: Action::Add,
            panel: "w10".into(),
            beside: Some("w3".into()),
        })
        .unwrap(),
    )
    .unwrap();
    app.wait_for("id:tab-w10").expect("the second widget's tab");
    let changed: LayoutChanged =
        serde_json::from_value(wait_for_post(&mut app, &posts, LAYOUT_POST)).unwrap();
    let all = keys(&changed.state);
    let at = |key: &str| all.iter().position(|k| k == key).expect("in the dock");
    assert_eq!(at("w10"), at("w3") + 1);

    // An empty layout shows the picker in place of the dock.
    let mut empty = state(None);
    empty.empty = true;
    host.send(STATE_EVENT, serde_json::to_value(empty).unwrap())
        .unwrap();
    app.wait_for("id:picker").expect("the picker");
    assert_eq!(app.screen().count("id:tab-w3"), Ok(0));
    assert_eq!(app.screen().count("id:practice-band"), Ok(0));
}

fn kill_button(on: bool) -> KillButton {
    KillButton {
        label: if on { "Turn off" } else { "Stop new orders" }.into(),
        press: if on {
            KillPress::TurnOff
        } else {
            KillPress::Stop
        },
    }
}

fn kill_switch(on: bool) -> Screen {
    Screen::Safety(Safety {
        practice: None,
        cards: vec![Card {
            title: "Kill switch".into(),
            alert: on,
            lines: vec![Line::KillSwitch {
                buttons: vec![kill_button(on)],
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
    app.press("label:Stop new orders")
        .expect("press the switch");
    let act: Act = serde_json::from_value(wait_for_post(&mut app, &posts, ACT_POST)).unwrap();
    assert_eq!(
        act,
        Act {
            key: "w3".into(),
            action: Pressed::KillSwitch {
                press: KillPress::Stop
            },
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

/// What a root in the same process heard, name and data, in order.
static HEARD: Mutex<Vec<(String, Value)>> = Mutex::new(Vec::new());

/// A root of the kind the phone, web, native and terminal builds use: it
/// runs the shell itself, with no host to send it anything.
mod here {
    use super::HEARD;
    use flinttrade_screens::shell::{desk_shell, show, show_layout};
    use nsh_core::prelude::*;

    /// Shows the shell its state and keeps what the shell says.
    #[component]
    pub fn SameProcess() -> impl IntoElement {
        flinttrade_screens::link::answer_here(|name, data| {
            HEARD
                .lock()
                .expect("the list of what was heard")
                .push((name.to_owned(), data));
        });
        show(super::drawn_here());
        show_layout(&super::layout());
        view().size_full().child(desk_shell())
    }
}

/// Waits until the root heard `name`, and gives back its data.
fn wait_until_heard(app: &mut Headless, name: &str) -> Value {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let heard = HEARD
            .lock()
            .expect("the list of what was heard")
            .iter()
            .find(|(heard, _)| heard == name)
            .map(|(_, data)| data.clone());
        if let Some(data) = heard {
            return data;
        }
        assert!(Instant::now() < deadline, "the root never heard {name}");
        app.wait(Duration::from_millis(20)).expect("a frame");
    }
}

#[test]
fn a_root_in_the_same_process_shows_the_shell_and_hears_its_presses() {
    let mut config = EngineConfig::new(nsh_core::element::Root::of::<here::SameProcess>());
    config.viewport = Size::new(px(1280.0), px(800.0));
    let mut app = Headless::start(config).expect("the root to load");
    app.first_render().expect("a first frame");

    app.wait_for("id:layout-1")
        .expect("the second layout's tab");
    app.press("id:layout-1").expect("a press on it");
    let switch: Switch =
        serde_json::from_value(wait_until_heard(&mut app, SWITCH_POST)).expect("a switch");
    assert_eq!(switch.index, 1);

    app.press("id:menu-button-view").expect("a press on View");
    app.wait_for("id:row-light").expect("the light theme's row");
    app.press("id:row-light").expect("a press on it");
    let chosen: Picked =
        serde_json::from_value(wait_until_heard(&mut app, CHOICE_POST)).expect("a choice");
    assert_eq!(
        (chosen.menu.as_str(), chosen.row.as_str()),
        ("view", "light")
    );
}
