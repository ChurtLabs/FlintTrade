//! Replay drawn by NSH's own engine, without a window: the days alone
//! before one plays, then the chart beside the page, or over it when
//! narrow; a press is posted for the host, and a button stays the same
//! button while the day plays on under it.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use flinttrade_screens::tracking::{
    ACT_POST, Act, Action, CandleWidget, Replay, SCREEN_EVENT, Screen, Shown, Tone,
    candles::{Bar, CandleChart, Frame, Menu, Toolbar},
    page::{Block, Control, Look, Page, Part},
};
use nsh_core::{Size, prelude::px};
use nsh_engine::{EngineConfig, HostChannel};
use nsh_testing::{Headless, LayoutNode};

type Acts = Arc<Mutex<Vec<Act>>>;

fn start(width: f32, screen: Screen) -> (Headless, HostChannel, Acts) {
    let host = HostChannel::new();
    let acts: Acts = Arc::default();
    let seen = Arc::clone(&acts);
    host.handle(ACT_POST, move |call| {
        if let Ok(act) = serde_json::from_value::<Act>(call.data().clone()) {
            seen.lock().expect("acts").push(act);
        }
    });
    let mut config = EngineConfig::new(flinttrade_screens::tracking::root());
    config.host = host.clone();
    config.viewport = Size::new(px(width), px(700.0));
    let mut app = Headless::start(config).expect("engine starts");
    app.first_render().expect("first render");
    show(&host, screen);
    until(&mut app, |app| at(app, "press-play").is_some());
    (app, host, acts)
}

/// Lets the engine work until `done`, or for five seconds: a busy computer
/// can take longer over a screen than any fixed wait.
fn until(app: &mut Headless, done: impl Fn(&Headless) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !done(app) && Instant::now() < deadline {
        app.idle(Duration::from_millis(20)).expect("settle");
    }
}

fn show(host: &HostChannel, screen: Screen) {
    let shown = Shown {
        key: String::new(),
        screen: Some(screen),
    };
    host.send(SCREEN_EVENT, serde_json::to_value(shown).expect("shown"))
        .expect("send the screen");
}

fn at(app: &Headless, id: &str) -> Option<LayoutNode> {
    app.screen()
        .layout_nodes()
        .into_iter()
        .find(|n| n.test_id.as_deref() == Some(id))
}

fn page(clock: &str) -> Page {
    Page {
        dense: true,
        blocks: vec![
            Block::new(
                "clock",
                Part::Figure {
                    value: clock.to_owned(),
                    text: "minute 2 of 375".to_owned(),
                    tone: Tone::Plain,
                },
            ),
            Block::new(
                "run",
                Part::Controls {
                    controls: vec![Control::Button {
                        id: "play".to_owned(),
                        label: "Play".to_owned(),
                        look: Look::Primary,
                        disabled: false,
                    }],
                },
            ),
        ],
        ..Page::default()
    }
}

fn playing(clock: &str) -> Screen {
    let menu = |label: &str| Menu {
        label: label.to_owned(),
        rows: Vec::new(),
    };
    Screen::Replay(Box::new(Replay {
        chart: Some(CandleWidget {
            bar: Toolbar {
                interval: menu("Candle length"),
                style: menu("Chart style"),
                studies: menu("Indicators"),
                ..Toolbar::default()
            },
            chart: Some(CandleChart {
                frame: Frame {
                    w: 300.0,
                    h: 200.0,
                    first: 0.0,
                    bar_w: 7.0,
                    lo: 90.0,
                    hi: 110.0,
                    axis_w: 70.0,
                    time_h: 26.0,
                    label_px: 12.0,
                },
                bars: vec![Bar {
                    at: 0.0,
                    open: 100.0,
                    high: 101.0,
                    low: 99.0,
                    close: 100.5,
                    ..Bar::default()
                }],
                ..CandleChart::default()
            }),
            no_price: String::new(),
        }),
        page: page(clock),
    }))
}

#[test]
fn before_a_day_plays_there_is_only_the_page() {
    let choosing = Screen::Replay(Box::new(Replay {
        chart: None,
        page: page("none"),
    }));
    let (app, _, _) = start(1000.0, choosing);
    assert!(at(&app, "press-play").is_some());
    assert!(at(&app, "chart-plot").is_none());
}

#[test]
fn the_page_is_beside_the_chart_and_below_it_when_narrow() {
    for (width, beside) in [(1000.0, true), (600.0, false)] {
        let (app, _, _) = start(width, playing("09:17"));
        let plot = at(&app, "chart-plot").expect("the chart").bounds;
        let play = at(&app, "press-play").expect("the button").bounds;
        assert!(plot.size.width > px(200.0) && plot.size.height > px(150.0));
        let right_of = play.left() >= plot.right();
        let below = play.top() >= plot.bottom();
        assert_eq!((right_of, below), (beside, !beside), "{width}");
    }
}

#[test]
fn play_stays_the_same_button_as_the_clock_moves() {
    let (mut app, host, acts) = start(1000.0, playing("09:17"));
    let before = at(&app, "press-play").expect("play").id;
    show(&host, playing("09:18"));
    until(&mut app, |app| app.screen().shows("09:18"));
    assert!(app.screen().shows("09:18"));
    assert_eq!(at(&app, "press-play").map(|n| n.id), Some(before));
    app.press("id:press-play").expect("pressed");
    until(&mut app, |_| !acts.lock().expect("acts").is_empty());
    let acts = acts.lock().expect("acts");
    assert_eq!(
        acts[acts.len() - 1].action,
        Action::Press {
            id: "play".to_owned()
        }
    );
}
