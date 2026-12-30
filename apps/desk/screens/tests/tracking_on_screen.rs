//! The tracking and utility widgets drawn by NSH's own engine, without a
//! window: the host sends what a widget shows, the screen shows it, and a
//! press the host acts on is posted with the widget's key.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use flinttrade_screens::tracking::{
    ACT_POST, Act, Action, SCREEN_EVENT, Screen, Shown, Tone,
    board::{Board, Body, Cell, Column, Heading, Table},
    calculator::{Calculator, KeyLook, PadKey},
    news::{News, Stories, Story},
    options::{Choice, Choices, Group},
    pomodoro::{FieldRow, Pomodoro, SettingsSection},
    safety::{Card, KillButton, KillPress, Line, Safety, Word},
};
use nsh_core::{Size, prelude::px};
use nsh_engine::{EngineConfig, HostChannel};
use nsh_testing::Headless;

/// Every act the screen posted, in order.
type Acts = Arc<Mutex<Vec<Act>>>;

/// The widget on a surface of its own, showing `screen`.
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
    let root = flinttrade_screens::tracking::root();
    let mut config = EngineConfig::new(root);
    config.host = host.clone();
    let viewport = Size::new(px(720.0), px(560.0));
    config.viewport = viewport;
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

/// Waits until the screen has posted `n` acts, and returns them.
fn acts_after(app: &mut Headless, acts: &Acts, n: usize) -> Vec<Act> {
    let deadline = Instant::now() + Duration::from_secs(5);
    while acts.lock().expect("acts").len() < n && Instant::now() < deadline {
        app.idle(Duration::from_millis(20)).expect("settle");
    }
    acts.lock().expect("acts").clone()
}

fn actions(acts: &[Act]) -> Vec<Action> {
    acts.iter().map(|a| a.action.clone()).collect()
}

fn column(title: &str, width: f32, grow: bool) -> Column {
    Column {
        title: title.into(),
        width,
        grow,
        ..Column::default()
    }
}

fn positions() -> Board {
    Board {
        heading: Some(Heading {
            title: "Practice positions".into(),
            read_at: Some("Read at 10:41:00 IST".into()),
        }),
        body: Body::Table(Table {
            columns: vec![
                column("Symbol", 140.0, true),
                column("Net", 64.0, false),
                column("Open P&L", 92.0, false),
            ],
            rows: vec![vec![
                Cell::plain("NIFTY26DEC24000CE · NFO"),
                Cell::plain("75"),
                Cell::toned("+1,250.00", Tone::Good),
            ]],
        }),
        foot: None,
        ..Board::default()
    }
}

#[test]
fn a_board_shows_its_heading_columns_and_rows() {
    let (mut app, host, _) = start(Screen::Board(positions()));
    for shown in [
        "Practice positions",
        "Read at 10:41:00 IST",
        "Symbol",
        "Open P&L",
        "NIFTY26DEC24000CE · NFO",
        "+1,250.00",
    ] {
        app.wait_for(&format!("text:{shown}"))
            .unwrap_or_else(|e| panic!("{shown}: {e}"));
    }
    // A new figure replaces the old one in place.
    let mut next = positions();
    if let Body::Table(t) = &mut next.body {
        t.rows[0][2] = Cell::toned("-310.50", Tone::Bad);
    }
    show(&host, Screen::Board(next));
    app.wait_for("text:-310.50").expect("the new figure");
}

/// The board in one shape: a `Close` press at the end of the row.
fn closable(profit: &str, wide: f32) -> Screen {
    let mut board = positions();
    if let Body::Table(t) = &mut board.body {
        t.columns[0].width = wide;
        t.columns.push(column("Close", 72.0, false));
        t.rows[0][2] = Cell::toned(profit, Tone::Good);
        t.rows[0].push(Cell {
            press: Some("close-1".into()),
            ..Cell::plain("Close")
        });
    }
    Screen::Board(board)
}

/// A press is a button going down and up again: a button replaced between
/// the two hears nothing, so what a price moves must leave it alone.
#[test]
fn a_moving_profit_leaves_the_close_button_where_it_is() {
    // As a table, and, wider than the surface, as rows of two lines.
    for wide in [140.0, 900.0] {
        let (mut app, host, _) = start(closable("+1,250.00", wide));
        app.wait_for("id:press-close-1").expect("the button");
        let before = app.screen().id("id:press-close-1").expect("the button");
        show(&host, closable("+1,300.00", wide));
        app.wait_for("text:+1,300.00").expect("the new figure");
        assert_eq!(app.screen().id("id:press-close-1"), Ok(before), "{wide}");
    }
}

#[test]
fn a_board_picks_its_view_and_its_account() {
    let choices = |group, labels: &[&str]| {
        Some(Choices {
            group,
            choices: labels
                .iter()
                .enumerate()
                .map(|(i, label)| Choice {
                    label: (*label).into(),
                    chosen: i == 0,
                })
                .collect(),
        })
    };
    let mut board = positions();
    board.tabs = choices(Group::Tab, &["Holdings (8)", "Margin"]);
    board.account = choices(Group::Account, &["Upstox ••••5678", "Zerodha ••••5432"]);
    if let Body::Table(table) = &mut board.body {
        // Wider than the surface, so each row is stacked and still keeps
        // the line under its first cell.
        table.columns[0].width = 900.0;
        table.rows[0][0].note = Some("150 pledged".into());
    }
    let (mut app, _, acts) = start(Screen::Board(board));
    app.wait_for("text:150 pledged")
        .expect("the first cell's line");
    app.press("text:Margin").expect("the other view");
    app.press("id:pick-account").expect("the accounts");
    app.wait_for("id:choice-account-1").expect("the menu");
    app.press("id:choice-account-1").expect("the other account");
    let choose = |group| Action::Choose { group, index: 1 };
    assert_eq!(
        actions(&acts_after(&mut app, &acts, 2)),
        vec![choose(Group::Tab), choose(Group::Account)]
    );
}

#[test]
fn an_empty_board_says_where_figures_come_from() {
    let board = Board {
        heading: None,
        body: Body::Empty {
            art: flinttrade_screens::tracking::Art::default(),
            heading: "No market data".into(),
            detail: "Connect a broker.".into(),
        },
        foot: Some("Orders go through the order gate.".into()),
        ..Board::default()
    };
    let (mut app, host, _) = start(Screen::Board(board));
    for shown in [
        "No market data",
        "Connect a broker.",
        "Orders go through the order gate.",
    ] {
        app.wait_for(&format!("text:{shown}"))
            .unwrap_or_else(|e| panic!("{shown}: {e}"));
    }
    show(
        &host,
        Screen::Board(Board {
            heading: None,
            body: Body::Note {
                text: "Not read yet".into(),
            },
            foot: None,
            ..Board::default()
        }),
    );
    app.wait_for("text:Not read yet").expect("the note");
}

fn kill_button(label: &str, press: KillPress) -> KillButton {
    KillButton {
        label: label.into(),
        press,
    }
}

fn safety(on: bool) -> Safety {
    Safety {
        practice: None,
        cards: vec![
            Card {
                title: "Kill switch".into(),
                alert: on,
                lines: vec![
                    Line::KillSwitch {
                        buttons: if on {
                            vec![kill_button("Turn off", KillPress::TurnOff)]
                        } else {
                            vec![
                                kill_button("Stop new orders", KillPress::Stop),
                                kill_button("Stop and close everything", KillPress::Close),
                            ]
                        },
                    },
                    Line::Note {
                        text: "Refuses every new order.".into(),
                        small: true,
                    },
                ],
                ..Card::default()
            },
            Card {
                title: "MTM breaker".into(),
                badge: Some(Word {
                    text: "Armed".into(),
                    tone: Tone::Up,
                }),
                lines: vec![
                    Line::Figure {
                        label: "Day MTM".into(),
                        value: "-10,625.00".into(),
                        tone: Tone::Down,
                        word: false,
                    },
                    Line::Bar {
                        share: 0.425,
                        tone: Tone::Down,
                    },
                ],
                ..Card::default()
            },
        ],
        detail: "Safety notices stay until closed.".into(),
    }
}

#[test]
fn the_safety_widget_asks_the_host_to_turn_the_kill_switch() {
    let (mut app, host, acts) = start(Screen::Safety(safety(false)));
    for shown in [
        "KILL SWITCH",
        "MTM BREAKER",
        "Armed",
        "-10,625.00",
        "Day MTM",
    ] {
        app.wait_for(&format!("text:{shown}"))
            .unwrap_or_else(|e| panic!("{shown}: {e}"));
    }
    app.press("label:Stop new orders").expect("press to stop");
    app.press("label:Stop and close everything")
        .expect("press to close");
    assert_eq!(
        actions(&acts_after(&mut app, &acts, 2)),
        [KillPress::Stop, KillPress::Close]
            .map(|press| Action::KillSwitch { press })
            .to_vec()
    );
    // The screen shows what the host says, not what was pressed.
    show(&host, Screen::Safety(safety(true)));
    app.wait_for("text:Turn off").expect("the host's word");
}

#[test]
fn a_moving_loss_leaves_the_kill_switch_where_it_is() {
    let (mut app, host, _) = start(Screen::Safety(safety(false)));
    app.wait_for("text:-10,625.00").expect("the loss");
    let before = app.screen().id("label:Stop new orders").expect("stop");
    let mut next = safety(false);
    if let Line::Figure { value, .. } = &mut next.cards[1].lines[0] {
        "-10,700.00".clone_into(value);
    }
    show(&host, Screen::Safety(next));
    app.wait_for("text:-10,700.00").expect("the new loss");
    assert_eq!(app.screen().id("label:Stop new orders"), Ok(before));
}

fn news(linked_only: bool) -> News {
    News {
        topics: vec!["All".into(), "Markets".into(), "Stocks".into()],
        topic: 0,
        linked_label: "Linked instrument only".into(),
        linked_only,
        body: Stories::Empty {
            title: "No news yet".into(),
            detail: "News comes from a news feed in Practice and Live.".into(),
        },
    }
}

#[test]
fn news_posts_its_topic_and_filter_and_shows_stories() {
    let (mut app, host, acts) = start(Screen::News(news(false)));
    app.wait_for("text:No news yet").expect("the empty state");
    app.press("text:Stocks").expect("a topic");
    app.press("label:Linked instrument only")
        .expect("the filter");
    assert_eq!(
        actions(&acts_after(&mut app, &acts, 2)),
        vec![Action::Topic { index: 2 }, Action::LinkedOnly { on: true }]
    );
    let mut next = news(true);
    next.body = Stories::Stories {
        rows: vec![Story {
            headline: "Index closes higher".into(),
            time: "15:31".into(),
            source: "Feed".into(),
            topic: "Markets".into(),
        }],
    };
    show(&host, Screen::News(next));
    app.wait_for("text:Index closes higher").expect("a story");
}

fn calculator(display: &str) -> Calculator {
    let key = |label: &str, look| PadKey {
        label: label.into(),
        look,
        wide: false,
        tip: None,
    };
    Calculator {
        display: display.into(),
        note: "12 +".into(),
        failed: false,
        keys: vec![
            key("7", KeyLook::Outline),
            key("8", KeyLook::Outline),
            key("9", KeyLook::Outline),
            key("%", KeyLook::Outline),
            PadKey {
                tip: Some("Delete the last digit".into()),
                ..key("\u{232B}", KeyLook::Outline)
            },
            key("C", KeyLook::Danger),
            key("=", KeyLook::Primary),
        ],
        detail: "Exact sums.".into(),
    }
}

#[test]
fn the_calculator_posts_its_keys_and_shows_the_hosts_sum() {
    let (mut app, host, acts) = start(Screen::Calculator(calculator("12")));
    app.wait_for("text:12 +").expect("the note");
    app.press("text:8").expect("a digit");
    app.press("label:Delete the last digit")
        .expect("the back key");
    let seen = actions(&acts_after(&mut app, &acts, 2));
    assert_eq!(
        seen[..2],
        [Action::Key { index: 1 }, Action::Key { index: 4 }]
    );
    // Typed keys are posted by the widget's key listener; NSH's headless
    // runner delivers a key to a focused view only on a Linux desktop,
    // which it does not lay out here, so the keys' meaning is tested in
    // the core (`calc_pad::key_for_web`).
    show(&host, Screen::Calculator(calculator("1,28,000")));
    app.wait_for("text:1,28,000").expect("the host's sum");
}

fn pomodoro(settings: bool) -> Pomodoro {
    Pomodoro {
        phases: vec!["Focus".into(), "Short break".into(), "Long break".into()],
        phase: 0,
        settings_label: "Timer settings".into(),
        settings: settings.then(|| SettingsSection {
            fields: vec![FieldRow {
                name: "Focus (minutes)".into(),
                value: 25,
                least: false,
                most: false,
            }],
            auto_breaks_label: "Start breaks by themselves".into(),
            auto_breaks: false,
            auto_focus_label: "Start focus by itself".into(),
            auto_focus: false,
            usual: "Usual times".into(),
        }),
        ink: "up".into(),
        share: 0.5,
        phase_word: "Focus".into(),
        clock: "12:30".into(),
        session: "Session 1 of 4".into(),
        reset_label: "Reset".into(),
        start_label: "Start".into(),
        running: false,
        skip_label: "Skip".into(),
        done: "Focus sessions done: 0".into(),
        detail: "Plays the timer sound.".into(),
    }
}

#[test]
fn the_pomodoro_posts_its_buttons_and_shows_the_hosts_clock() {
    let (mut app, host, acts) = start(Screen::Pomodoro(Box::new(pomodoro(false))));
    for shown in ["12:30", "FOCUS", "Session 1 of 4", "Focus sessions done: 0"] {
        app.wait_for(&format!("text:{shown}"))
            .unwrap_or_else(|e| panic!("{shown}: {e}"));
    }
    app.press("id:timer-start").expect("start");
    app.press("text:Short break").expect("a period");
    app.press("label:Timer settings").expect("settings");
    assert_eq!(
        actions(&acts_after(&mut app, &acts, 3)),
        vec![
            Action::StartPause,
            Action::Phase { index: 1 },
            Action::Settings
        ]
    );
    show(&host, Screen::Pomodoro(Box::new(pomodoro(true))));
    app.wait_for("text:Focus (minutes)").expect("the settings");
    app.press("id:more-0").expect("a plus");
    app.press("text:Usual times").expect("usual times");
    assert_eq!(
        actions(&acts_after(&mut app, &acts, 5))[3..],
        [Action::Step { field: 0, by: 1 }, Action::UsualTimes]
    );
    let mut later = pomodoro(true);
    later.clock = "12:29".into();
    show(&host, Screen::Pomodoro(Box::new(later)));
    app.wait_for("text:12:29").expect("the clock moves");
}

#[test]
fn a_widget_that_changes_kind_is_drawn_again() {
    let (mut app, host, _) = start(Screen::Calculator(calculator("0")));
    app.wait_for("text:Exact sums.").expect("the calculator");
    show(&host, Screen::Board(positions()));
    app.wait_for("text:Practice positions").expect("the board");
}
