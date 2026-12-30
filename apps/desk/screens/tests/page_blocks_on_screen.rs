//! The page's blocks for the Journal and the Studio window, drawn by NSH's
//! own engine without a window: named figures with their bars, months of
//! days shaded by what each made or lost with the shades' key, a box of
//! several lines where Return adds a line and presses nothing, and a
//! masked box that takes no paste. And a window gone through in order: its
//! steps, its cards to choose from, its large figure and its buttons.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use flinttrade_screens::tracking::{
    ACT_POST, Act, Action, SCREEN_EVENT, Screen, Shown, Tone,
    page::{
        BarRow, Block, Choice, Control, Day, Field, Guide, Look, MenuGroup, MenuItem, Month,
        NotedField, Page, Part, Shade, ShadeCell, ShadeHead, ShadeRow, StoryEntry,
    },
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
        ..Page::default()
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

#[test]
fn a_guide_keeps_its_steps_and_buttons_around_the_page() {
    let button = |id: &str, label: &str, look: Look| Control::Button {
        id: id.into(),
        label: label.into(),
        look,
        disabled: false,
    };
    let choice = |id: &str, title: &str, chosen: bool| Choice {
        id: id.into(),
        title: title.into(),
        detail: String::new(),
        chosen,
    };
    let noted = |id: &str, note: &str| NotedField {
        id: id.into(),
        note: Some(note.into()),
        field: Field::default(),
    };
    let (mut app, _host, acts) = start(Page {
        blocks: vec![
            Block::new(
                "figure",
                Part::Figure {
                    value: "87.7%".into(),
                    text: "lost money".into(),
                    tone: Tone::Warn,
                },
            ),
            Block::new(
                "kinds",
                Part::Choices {
                    choices: vec![
                        choice("buy", "I buy options", false),
                        choice("sell", "I sell options", true),
                    ],
                },
            ),
            Block::new(
                "boxes",
                Part::Pair {
                    boxes: vec![noted("one", "Too short."), noted("two", "Not the same.")],
                },
            ),
        ],
        guide: Some(Guide {
            steps: vec!["Welcome".into(), "Account".into(), "Ready".into()],
            at: 1,
            back: vec![button("back", "Back", Look::Ghost)],
            go: vec![button("next", "Continue", Look::Primary)],
        }),
        ..Page::default()
    });
    for shown in [
        "87.7%",
        "lost money",
        "I buy options",
        "I sell options",
        "Too short.",
        "Not the same.",
        "Welcome",
        "Account",
        "Ready",
        // The step being done and the one after it have numbers; the one
        // before has a tick.
        "2",
        "3",
    ] {
        app.wait_for(&format!("text:{shown}"))
            .unwrap_or_else(|e| panic!("{shown}: {e}"));
    }
    app.press("text:I buy options").expect("choose");
    app.press("text:Back").expect("back");
    app.press("text:Continue").expect("continue");
    settle(&mut app);
    let posted: Vec<Action> = acts
        .lock()
        .expect("acts")
        .iter()
        .map(|a| a.action.clone())
        .collect();
    for id in ["buy", "back", "next"] {
        assert!(
            posted.contains(&Action::Press { id: id.into() }),
            "{id}: {posted:?}"
        );
    }
}

#[test]
fn a_story_entry_that_opens_wraps_and_posts_its_press() {
    let long = "Cigarette duty may rise in the budget, says a ministry source. ".repeat(6);
    let (mut app, _host, acts) = start(Page {
        blocks: vec![Block::new(
            "story",
            Part::Story {
                entries: vec![StoryEntry {
                    what: long.clone(),
                    press: Some("source-n1".into()),
                    ..StoryEntry::default()
                }],
            },
        )],
        dense: true,
        ..Page::default()
    });
    let words = app
        .screen()
        .layout(&format!("text:{long}"))
        .expect("a selector")
        .expect("on the screen")
        .bounds;
    assert!(words.bottom() - words.top() > px(40.0), "{words:?}");
    app.press(&format!("text:{long}")).expect("open");
    settle(&mut app);
    let posted = acts.lock().expect("acts");
    let id = "source-n1".to_owned();
    assert_eq!(
        posted.last().map(|a| &a.action),
        Some(&Action::Press { id })
    );
}

#[test]
fn a_story_wraps_its_reasons_and_keeps_its_times_in_line() {
    let entry = |time: &str, what: &str, why: &str| StoryEntry {
        time: time.into(),
        what: what.into(),
        why: why.into(),
        ..StoryEntry::default()
    };
    let long = "It needs live prices from your broker, and does not trade without them. ".repeat(8);
    let (app, _host, _acts) = start(Page {
        blocks: vec![Block::new(
            "story",
            Part::Story {
                entries: vec![
                    entry("10:31", "Had no price for TCS", &long),
                    StoryEntry {
                        note: Some("40 times".into()),
                        ..entry("10:30", "Left INFY alone", "No trade was chosen.")
                    },
                ],
            },
        )],
        dense: true,
        ..Page::default()
    });
    let at = |words: &str| {
        app.screen()
            .layout(&format!("text:{words}"))
            .expect("a selector")
            .unwrap_or_else(|| panic!("{words} is not on the screen"))
            .bounds
    };
    let (what, why, next) = (at("Had no price for TCS"), at(&long), at("Left INFY alone"));
    // The reason stands under what happened, on lines of its own, and
    // pushes the next entry down rather than being cut.
    assert!(why.top() >= what.bottom() && next.top() >= why.bottom());
    assert!(why.size.height > what.size.height * 2.0);
    assert!((at("10:31").right() - at("10:30").right()).abs() < px(1.0));
    assert!(at("40 times").right() <= px(900.0));
}

#[test]
fn a_windows_parts_stay_beside_the_part_shown_and_open_with_a_press() {
    let item = |id: &str, label: &str, chosen| MenuItem {
        id: id.into(),
        label: label.into(),
        chosen,
    };
    let (mut app, _host, acts) = start(Page {
        blocks: vec![Block::new(
            "title",
            Part::Title {
                text: "Window sounds".into(),
            },
        )],
        menu: vec![
            MenuGroup {
                title: "Preferences".into(),
                items: vec![
                    item("part:0", "Sounds", true),
                    item("part:1", "Shortcuts", false),
                ],
            },
            MenuGroup {
                title: "Trading".into(),
                items: vec![item("part:2", "Brokers", false)],
            },
        ],
        ..Page::default()
    });
    let at = |app: &Headless, words: &str| {
        app.screen()
            .layout(&format!("text:{words}"))
            .expect("a selector")
            .unwrap_or_else(|| panic!("{words} is not on the screen"))
            .bounds
    };
    let title = at(&app, "Window sounds");
    let mut above = px(0.0);
    for name in ["Preferences", "Sounds", "Shortcuts", "Trading", "Brokers"] {
        let name = at(&app, name);
        assert!(name.right() < title.left() && name.top() >= above);
        above = name.bottom();
    }
    app.press("text:Brokers").expect("open Brokers");
    assert!(
        acts.lock()
            .expect("acts")
            .iter()
            .any(|act| matches!(&act.action, Action::Press { id } if id == "part:2"))
    );
}

#[test]
fn a_shaded_grid_keeps_its_cells_under_their_heads() {
    let cell = |parts: &[(&str, u8)]| ShadeCell {
        parts: parts
            .iter()
            .map(|(text, strength)| Shade {
                text: (*text).into(),
                tone: Tone::Up,
                strength: *strength,
            })
            .collect(),
        ringed: false,
    };
    let row = |label: &str, cells| ShadeRow {
        label: label.into(),
        marked: false,
        apart: false,
        cells,
    };
    let head = |text: &str, over| ShadeHead {
        text: text.into(),
        over,
    };
    let (app, _host, _acts) = start(Page {
        blocks: vec![Block::new(
            "grid",
            Part::Shades {
                heads: vec![head("10:40", 2), head("10:45", 1)],
                rows: vec![
                    row(
                        "1,386.00",
                        vec![cell(&[("11", 1), ("12", 3)]), cell(&[]), cell(&[("13", 2)])],
                    ),
                    row(
                        "1,385.50",
                        vec![cell(&[("21", 1), ("", 0)]), cell(&[]), cell(&[("23", 2)])],
                    ),
                ],
            },
        )],
        ..Page::default()
    });
    let at = |words: &str| {
        app.screen()
            .layout(&format!("text:{words}"))
            .expect("a selector")
            .unwrap_or_else(|| panic!("{words} is not on the screen"))
            .bounds
    };
    // An empty part keeps its room, so a figure stays in its column.
    assert!((at("11").center().x - at("21").center().x).abs() < px(1.0));
    assert!((at("13").center().x - at("23").center().x).abs() < px(1.0));
    assert!(at("12").left() > at("11").right() && at("12").right() < at("10:45").left());
    assert!(at("13").left() >= at("10:45").left());
    assert!(at("21").top() >= at("11").bottom());
}
