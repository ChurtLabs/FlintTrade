//! The candle chart and the Scalper drawn by NSH's own engine, without a
//! window, as on a Linux desktop (a mouse, a wheel and a keyboard): the
//! host sends what they show, the screen shows it, each press, wheel, drag
//! and hover is posted for the host, a tick redraws only the live canvas,
//! and the Scalper's orders only ask the host.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use flinttrade_screens::tracking::{
    ACT_POST, Act, Action, Choice, Choices, Group, SCREEN_EVENT, Screen, Shown,
    candles::{
        Bar, Call, CandleChart, CandleWidget, ChartInput, Frame, Legend, Menu, OrderLine,
        OrderMenu, PatternMark, Press, Quotes, Readout, SignalMark, SignalSwitch, Switch, Tag,
        Tool, Toolbar, Zone,
    },
    scalper::{Card, Leg, Scalper, ScalperChart, Side},
};
use nsh_core::platform::Os;
use nsh_core::{MountItem, NodeId, Size, prelude::px};
use nsh_engine::{EngineConfig, HostChannel};
use nsh_testing::{DragOptions, Headless};

/// The desk's own windows: the screen is drawn inline in one, so the
/// engine opens none.
struct HostWindows;

impl nsh_core::desktop::WindowBackend for HostWindows {
    fn command(&self, _: NodeId, _: &nsh_core::desktop::DesktopCommand) {}
}

/// Every act the screen posted, in order.
type Acts = Arc<Mutex<Vec<Act>>>;
/// Every canvas that recorded a drawing, in order.
type Drawn = Arc<Mutex<Vec<NodeId>>>;

fn start(screen: Screen) -> (Headless, HostChannel, Acts, Drawn) {
    let host = HostChannel::new();
    let acts: Acts = Arc::default();
    let seen = Arc::clone(&acts);
    host.handle(ACT_POST, move |call| {
        if let Ok(act) = serde_json::from_value::<Act>(call.data().clone()) {
            seen.lock().expect("acts").push(act);
        }
    });
    // A Linux desktop, which hands a focused view its keys, with the root
    // drawn inline as the desk embeds it: the host keeps the windows.
    let mut config = EngineConfig::new(flinttrade_screens::tracking::root());
    config.windows = Some(Arc::new(HostWindows));
    config.host = host.clone();
    config.viewport = Size::new(px(1000.0), px(600.0));
    config.environment.os = Os::Linux;
    let mut app = Headless::start(config).expect("engine starts");
    let drawn: Drawn = Arc::default();
    let canvases = Arc::clone(&drawn);
    app.observe(move |_, batch| {
        for item in &batch.items {
            if let MountItem::Canvas { id, .. } = item {
                canvases.lock().expect("drawn").push(*id);
            }
        }
    });
    app.first_render().expect("first render");
    show(&host, screen);
    (app, host, acts, drawn)
}

fn show(host: &HostChannel, screen: Screen) {
    let shown = Shown {
        key: String::new(),
        screen: Some(screen),
    };
    host.send(SCREEN_EVENT, serde_json::to_value(shown).expect("shown"))
        .expect("send the screen");
}

/// Waits until the screen has posted acts that `done` accepts, and
/// returns every action posted.
fn acts_until(app: &mut Headless, acts: &Acts, done: impl Fn(&[Action]) -> bool) -> Vec<Action> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let now: Vec<Action> = acts
            .lock()
            .expect("acts")
            .iter()
            .map(|a| a.action.clone())
            .collect();
        if done(&now) || Instant::now() > deadline {
            return now;
        }
        app.idle(Duration::from_millis(20)).expect("settle");
    }
}

/// The chart inputs among `actions`, for chart `chart`.
fn inputs(actions: &[Action], chart: usize) -> Vec<ChartInput> {
    actions
        .iter()
        .filter_map(|a| match a {
            Action::Chart { chart: c, input } if *c == chart => Some(input.clone()),
            _ => None,
        })
        .collect()
}

fn bar(at: f64, close: f64) -> Bar {
    Bar {
        at,
        open: 24_000.0,
        high: 24_012.0,
        low: 23_996.0,
        close,
        volume: 750.0,
    }
}

/// A chart of four closed candles and the newest at `close`.
fn chart(id: usize, close: f64) -> CandleChart {
    CandleChart {
        chart: id,
        legend: Legend {
            title: "NIFTY FUT \u{b7} 1m".into(),
            figures: vec![
                ("O".into(), "24,000.00".into()),
                ("H".into(), "24,012.00".into()),
            ],
            change: "+6.00 (+0.03%)".into(),
            up: true,
            studies: vec![(0, "VWAP".into(), "24,003.10".into())],
        },
        frame: Frame {
            w: 860.0,
            h: 480.0,
            first: 0.0,
            bar_w: 8.0,
            lo: 23_990.0,
            hi: 24_020.0,
            axis_w: 70.0,
            time_h: 20.0,
            label_px: 11.0,
        },
        bars: (0..4).map(|i| bar(f64::from(i), 24_004.0)).collect(),
        volume_top: 750.0,
        live: Some(bar(4.0, close)),
        last: Tag {
            at: close,
            text: format!("{close:.2}").replacen("24", "24,", 1),
        },
        grid: vec![
            Tag {
                at: 24_000.0,
                text: "24,000.00".into(),
            },
            Tag {
                at: 24_010.0,
                text: "24,010.00".into(),
            },
        ],
        times: vec![Tag {
            at: 3.0,
            text: "10:03".into(),
        }],
        levels: vec![Tag {
            at: 23_995.0,
            text: "23,995.00".into(),
        }],
        lines: vec![[(1.0, 24_000.0), (3.0, 24_008.0)]],
        ..CandleChart::default()
    }
}

/// The strips around the charts, with `signals` among them.
fn bar_of(signals: Option<SignalSwitch>) -> Toolbar {
    let menu = |label: &str, rows: &[&str]| Menu {
        label: label.into(),
        rows: rows
            .iter()
            .enumerate()
            .map(|(i, l)| Choice {
                label: (*l).into(),
                chosen: i == 0,
            })
            .collect(),
    };
    let switch = |label: &str| Switch {
        label: label.into(),
        on: false,
    };
    let press = |label: &str| Press {
        label: label.into(),
        enabled: true,
    };
    Toolbar {
        picker: None,
        interval: menu("Candle length", &["1m", "5m"]),
        style: menu("Chart style", &["Candles", "Line"]),
        studies: menu("Indicators", &["VWAP", "EMA 9"]),
        compare: Some(menu("Compare with", &["Nothing", "BANKNIFTY FUT"])),
        tool: Tool::Pan,
        tools: vec![
            (Tool::Pan, "Crosshair".into()),
            (Tool::Trend, "Trend line".into()),
        ],
        magnet: switch("Magnet"),
        hidden: switch("Hide drawings"),
        percent: switch("Percentages"),
        undo: press("Undo"),
        redo: press("Redo"),
        clear: press("Clear drawings"),
        latest: press("Latest"),
        spans: vec!["15m".into(), "All".into()],
        signals,
        overlay: None,
    }
}

fn widget(chart: Option<CandleChart>) -> Screen {
    widget_with(chart, None)
}

fn widget_with(chart: Option<CandleChart>, signals: Option<SignalSwitch>) -> Screen {
    let mut bar = bar_of(signals);
    bar.picker = Some(Choices {
        group: Group::Instrument,
        choices: ["Future", "ATM CE", "ATM PE"]
            .iter()
            .enumerate()
            .map(|(i, l)| Choice {
                label: (*l).into(),
                chosen: i == 0,
            })
            .collect(),
    });
    Screen::Candles(Box::new(CandleWidget {
        bar,
        chart,
        no_price: "No live price".into(),
    }))
}

#[test]
fn the_chart_widget_shows_its_labels_tools_and_picker() {
    let (mut app, _, acts, _) = start(widget(Some(chart(0, 24_006.0))));
    for words in [
        "NIFTY FUT \u{b7} 1m",
        "+6.00 (+0.03%)",
        "24,003.10",
        "24,000.00",
        "10:03",
        "23,995.00",
        "24,006.00",
    ] {
        app.wait_for(&format!("text:{words}"))
            .unwrap_or_else(|e| panic!("{words}: {e}"));
    }
    // The chart tells the host its size first.
    let seen = acts_until(&mut app, &acts, |a| !inputs(a, 0).is_empty());
    assert!(
        matches!(inputs(&seen, 0)[0], ChartInput::Area { w, h } if w > 100.0 && h > 100.0),
        "{seen:?}"
    );
    app.press("id:pick-instrument").expect("the instruments");
    app.wait_for("id:choice-instrument-1").expect("the call");
    app.press("id:choice-instrument-1").expect("the call");
    app.press("label:Trend line").expect("the trend tool");
    app.press("label:Clear drawings").expect("clear");
    app.press("label:Magnet").expect("the magnet");
    app.press("id:chart-latest").expect("latest");
    app.press("id:chart-span-1").expect("every candle");
    app.press("id:chart-percent").expect("percentages");
    // The candles' length is a list that opens and closes again.
    app.press("id:chart-interval").expect("the length");
    app.press("id:chart-interval-1").expect("five minutes");
    let seen = acts_until(&mut app, &acts, |a| {
        inputs(a, 0).contains(&ChartInput::Interval { index: 1 })
    });
    assert!(seen.contains(&Action::Choose {
        group: Group::Instrument,
        index: 1
    }));
    let chart_inputs = inputs(&seen, 0);
    for wanted in [
        ChartInput::Tool { tool: Tool::Trend },
        ChartInput::Clear,
        ChartInput::Magnet,
        ChartInput::Latest,
        ChartInput::Span { index: 1 },
        ChartInput::Percent,
        ChartInput::Interval { index: 1 },
    ] {
        assert!(chart_inputs.contains(&wanted), "{wanted:?} in {seen:?}");
    }
}

fn order_menu() -> OrderMenu {
    OrderMenu {
        at: (880.0, 470.0),
        title: "Practice order at \u{20b9}24,005.00, intraday".into(),
        count: "1 lot".into(),
        can: (false, true),
        names: ("Fewer".into(), "More".into()),
        rows: vec![
            ("Buy 1 lot at \u{20b9}24,005.00, limit".into(), Some(true)),
            ("Sell 1 lot if it falls, stop".into(), Some(false)),
            ("Cancel buy of 1 lot".into(), None),
        ],
        ..OrderMenu::default()
    }
}

#[test]
fn a_right_clicks_menu_stays_in_the_chart_and_hears_a_press_while_prices_move() {
    let of = |close: f64| {
        let mut c = chart(0, close);
        c.menu = Some(order_menu());
        c.orders = vec![OrderLine {
            tag: Tag {
                at: 24_003.0,
                text: "24,003.00".into(),
            },
            words: "Buy 1 lot, limit".into(),
            buy: true,
            held: false,
        }];
        widget(Some(c))
    };
    let (mut app, host, acts, _) = start(of(24_006.0));
    app.wait_for("id:chart-order-2").expect("the menu");
    app.wait_for("text:Buy 1 lot, limit").expect("the line");
    let at = |app: &Headless, id: &str| {
        let nodes = app.screen().layout_nodes();
        nodes
            .into_iter()
            .find(|n| n.test_id.as_deref() == Some(id))
            .unwrap_or_else(|| panic!("{id}"))
    };
    let (menu, plot) = (at(&app, "chart-menu"), at(&app, "chart-plot"));
    assert!(menu.bounds.right() <= plot.bounds.right());
    assert!(menu.bounds.bottom() <= plot.bounds.bottom());
    let row = at(&app, "chart-order-1").id;
    show(&host, of(24_009.0));
    app.idle(Duration::from_millis(60)).expect("settle");
    assert_eq!(at(&app, "chart-order-1").id, row);
    app.press("id:chart-more").expect("more");
    app.press("id:chart-order-1").expect("the row");
    let seen = acts_until(&mut app, &acts, |a| {
        inputs(a, 0).contains(&ChartInput::Order { index: 1 })
    });
    let seen = inputs(&seen, 0);
    assert!(seen.contains(&ChartInput::Lots { by: 1 }), "{seen:?}");
    assert!(seen.contains(&ChartInput::Order { index: 1 }), "{seen:?}");
    // A press on the menu is not one on the chart under it.
    assert!(
        !seen.iter().any(|i| matches!(i, ChartInput::Grab { .. })),
        "{seen:?}"
    );
}

#[test]
fn the_corner_prices_ask_the_host_only_where_they_can_be_pressed() {
    let quotes = |press: bool| Quotes {
        sell: ("112.30".into(), "Sell".into()),
        buy: ("112.45".into(), "Buy".into()),
        gap: "0.15".into(),
        press: press.then(|| ("Add a sell leg".into(), "Add a buy leg".into())),
    };
    let quoted = |press: bool| {
        let mut c = chart(0, 24_006.0);
        c.quotes = Some(quotes(press));
        widget(Some(c))
    };
    // Prices only: a press on one is the chart's.
    let (mut app, host, acts, _) = start(quoted(false));
    app.wait_for("text:112.30").expect("the bid");
    app.wait_for("text:0.15").expect("the spread");
    assert!(app.press("id:chart-sell").is_err(), "not a button");
    app.idle(Duration::from_millis(100)).expect("settle");
    let seen = acts_until(&mut app, &acts, |_| true);
    assert!(
        !inputs(&seen, 0)
            .iter()
            .any(|i| matches!(i, ChartInput::Quote { .. })),
        "{seen:?}"
    );
    show(&host, quoted(true));
    app.wait_for("label:Add a buy leg").expect("a button");
    // A price that moves leaves both where they are: one replaced under a
    // press would never hear it.
    let sides = |app: &Headless| {
        ["id:chart-sell", "id:chart-buy"].map(|id| app.screen().id(id).expect("a button"))
    };
    let before = sides(&app);
    let mut moved = chart(0, 24_006.0);
    moved.quotes = Some(Quotes {
        sell: ("112.80".into(), "Sell".into()),
        buy: ("112.95".into(), "Buy".into()),
        ..quotes(true)
    });
    show(&host, widget(Some(moved)));
    app.wait_for("text:112.80").expect("the new bid");
    assert_eq!(sides(&app), before);
    app.press("id:chart-buy").expect("the ask");
    let seen = acts_until(&mut app, &acts, |a| {
        inputs(a, 0).contains(&ChartInput::Quote { sell: false })
    });
    assert!(
        inputs(&seen, 0).contains(&ChartInput::Quote { sell: false }),
        "{seen:?}"
    );
}

#[test]
fn the_model_signals_switch_asks_the_host_and_its_calls_redraw_the_still_canvas() {
    let switch = |on: bool, available: bool, note: Option<&str>| SignalSwitch {
        label: "Model signals".into(),
        on,
        available,
        note: note.map(str::to_owned),
    };
    // No adopted model: the switch is there but quiet, with its note, and
    // a press asks nothing.
    let off = switch(false, false, Some("No adopted model"));
    let (mut app, host, acts, drawn) = start(widget_with(Some(chart(0, 24_006.0)), Some(off)));
    app.wait_for("label:Model signals. No adopted model")
        .expect("the note");
    let _ = app.press("id:chart-signals");
    app.press("id:chart-latest").expect("latest");
    let seen = acts_until(&mut app, &acts, |a| {
        inputs(a, 0).contains(&ChartInput::Latest)
    });
    assert!(!inputs(&seen, 0).contains(&ChartInput::Signals), "{seen:?}");

    // A model: a press asks the host to turn the calls on.
    let ready = chart(0, 24_006.0);
    show(
        &host,
        widget_with(Some(ready.clone()), Some(switch(false, true, None))),
    );
    app.wait_for("label:Model signals").expect("the note goes");
    app.press("id:chart-signals").expect("the switch");
    let seen = acts_until(&mut app, &acts, |a| {
        inputs(a, 0).contains(&ChartInput::Signals)
    });
    assert!(inputs(&seen, 0).contains(&ChartInput::Signals), "{seen:?}");

    // On: the calls are drawn on the still canvas, in the same node.
    app.idle(Duration::from_millis(100)).expect("settle");
    let still = app.screen().id("id:chart-still").expect("the still canvas");
    drawn.lock().expect("drawn").clear();
    let mut on = ready;
    on.signals = vec![
        SignalMark {
            at: 1.0,
            call: Call::Long,
            anchor: 23_996.0,
        },
        SignalMark {
            at: 2.0,
            call: Call::Short,
            anchor: 24_012.0,
        },
        SignalMark {
            at: 3.0,
            call: Call::Flat,
            anchor: 23_996.0,
        },
    ];
    show(&host, widget_with(Some(on), Some(switch(true, true, None))));
    app.idle(Duration::from_millis(200)).expect("settle");
    assert!(drawn.lock().expect("drawn").contains(&still));
    assert_eq!(app.screen().id("id:chart-still").unwrap(), still);
}

#[test]
fn a_second_instrument_is_asked_for_and_gaps_and_patterns_redraw_the_still_canvas() {
    let (mut app, host, acts, drawn) = start(widget(Some(chart(0, 24_006.0))));
    app.wait_for("label:Compare with").expect("the menu");
    app.press("id:chart-compare").expect("the menu");
    app.press("id:chart-compare-1").expect("another instrument");
    let wanted = ChartInput::Compare { index: 1 };
    let seen = acts_until(&mut app, &acts, |a| inputs(a, 0).contains(&wanted));
    assert!(inputs(&seen, 0).contains(&wanted), "{seen:?}");

    app.idle(Duration::from_millis(100)).expect("settle");
    let still = app.screen().id("id:chart-still").expect("the still canvas");
    drawn.lock().expect("drawn").clear();
    let mut marked = chart(0, 24_006.0);
    marked.zones = vec![Zone {
        from: 0.5,
        to: 3.0,
        low: 24_000.0,
        high: 24_004.0,
        up: true,
    }];
    marked.patterns = vec![
        PatternMark {
            at: 1.0,
            up: Some(true),
            anchor: 23_996.0,
        },
        PatternMark {
            at: 2.0,
            up: None,
            anchor: 24_012.0,
        },
    ];
    show(&host, widget(Some(marked)));
    app.idle(Duration::from_millis(200)).expect("settle");
    assert!(drawn.lock().expect("drawn").contains(&still));
}

#[test]
fn without_a_price_the_widget_says_so_and_draws_no_chart() {
    let (mut app, _, _, _) = start(widget(None));
    app.wait_for("text:No live price").expect("the note");
    assert!(!app.screen().matches("id:chart-still").unwrap());
}

#[test]
fn a_tick_redraws_only_the_live_canvas() {
    let (mut app, host, _, drawn) = start(widget(Some(chart(0, 24_006.0))));
    app.wait_for("text:24,006.00").expect("the last price");
    app.idle(Duration::from_millis(100)).expect("settle");
    let still = app.screen().id("id:chart-still").expect("the still canvas");
    let live = app.screen().id("id:chart-live").expect("the live canvas");
    drawn.lock().expect("drawn").clear();
    // The newest candle moves; nothing closes.
    show(&host, widget(Some(chart(0, 24_009.5))));
    app.wait_for("text:24,009.50").expect("the new last price");
    app.idle(Duration::from_millis(100)).expect("settle");
    {
        let drawn = drawn.lock().expect("drawn");
        assert!(drawn.contains(&live), "the live canvas drew again");
        assert!(!drawn.contains(&still), "the still canvas kept its drawing");
    }
    assert_eq!(app.screen().id("id:chart-still").unwrap(), still);
    assert_eq!(app.screen().id("id:chart-live").unwrap(), live);
    assert!(!app.screen().shows("24,006.00"), "no old tag is left");
    // A candle closes: the still canvas draws it, in the same node.
    drawn.lock().expect("drawn").clear();
    let mut closed = chart(0, 24_009.5);
    closed.bars.push(bar(4.0, 24_009.5));
    closed.live = Some(bar(5.0, 24_009.5));
    show(&host, widget(Some(closed)));
    app.idle(Duration::from_millis(200)).expect("settle");
    assert!(drawn.lock().expect("drawn").contains(&still));
    assert_eq!(app.screen().id("id:chart-still").unwrap(), still);
}

#[test]
fn the_wheel_and_a_drag_ask_the_host_to_zoom_and_pan() {
    let (mut app, _, acts, _) = start(widget(Some(chart(0, 24_006.0))));
    app.wait_for("text:24,006.00").expect("the chart");
    app.wheel(
        "id:chart-plot",
        nsh_core::prelude::point(px(0.0), px(-40.0)),
    )
    .expect("a wheel");
    let seen = acts_until(&mut app, &acts, |a| {
        inputs(a, 0)
            .iter()
            .any(|i| matches!(i, ChartInput::Wheel { .. }))
    });
    assert!(
        inputs(&seen, 0).contains(&ChartInput::Wheel { dx: 0.0, dy: -40.0 }),
        "{seen:?}"
    );
    app.drag(
        "id:chart-plot",
        nsh_core::prelude::point(px(80.0), px(0.0)),
        DragOptions::default(),
    )
    .expect("a drag");
    let seen = acts_until(&mut app, &acts, |a| {
        inputs(a, 0).contains(&ChartInput::Release)
    });
    let chart_inputs = inputs(&seen, 0);
    let grab = chart_inputs
        .iter()
        .position(|i| matches!(i, ChartInput::Grab { .. }))
        .expect("a grab");
    let dragged: Vec<f32> = chart_inputs[grab..]
        .iter()
        .filter_map(|i| match i {
            ChartInput::Drag { dx } => Some(*dx),
            _ => None,
        })
        .collect();
    assert!(!dragged.is_empty(), "{chart_inputs:?}");
    // Each drag says how far from the grab, not from the last move.
    assert!(dragged.windows(2).all(|w| w[1] >= w[0]), "{dragged:?}");
    assert!(dragged.last().is_some_and(|dx| *dx > 40.0), "{dragged:?}");
}

#[test]
fn the_crosshair_follows_the_pointer_and_shows_what_the_host_reads() {
    let (mut app, host, acts, drawn) = start(widget(Some(chart(0, 24_006.0))));
    app.wait_for("text:24,006.00").expect("the chart");
    app.idle(Duration::from_millis(100)).expect("settle");
    let pointer = app.screen().id("id:chart-pointer").expect("the pointer");
    let still = app.screen().id("id:chart-still").expect("the still canvas");
    drawn.lock().expect("drawn").clear();
    app.hover("id:chart-plot")
        .expect("the mouse over the chart");
    let seen = acts_until(&mut app, &acts, |a| {
        inputs(a, 0)
            .iter()
            .any(|i| matches!(i, ChartInput::Hover { .. }))
    });
    assert!(
        inputs(&seen, 0)
            .iter()
            .any(|i| matches!(i, ChartInput::Hover { x, y } if *x > 0.0 && *y > 0.0)),
        "{seen:?}"
    );
    // The crosshair is drawn at once, on its own canvas.
    app.idle(Duration::from_millis(100)).expect("settle");
    {
        let drawn = drawn.lock().expect("drawn");
        assert!(drawn.contains(&pointer));
        assert!(!drawn.contains(&still));
    }
    // The host reads the price and the candle there.
    let mut read = chart(0, 24_006.0);
    read.readout = Some(Readout {
        price: "24,004.25".into(),
        time: Some("14 Dec 2026, 10:02 IST".into()),
    });
    show(&host, widget(Some(read)));
    app.wait_for("text:24,004.25")
        .expect("the crosshair's price");
    app.wait_for("text:14 Dec 2026, 10:02 IST")
        .expect("the crosshair's time");
    // Away from the chart: the host hears it left.
    app.hover("id:chart-percent").expect("the mouse elsewhere");
    let seen = acts_until(&mut app, &acts, |a| {
        inputs(a, 0).contains(&ChartInput::Leave)
    });
    assert!(inputs(&seen, 0).contains(&ChartInput::Leave), "{seen:?}");
    app.wait_for_gone("text:24,004.25", Duration::from_secs(2))
        .expect("no crosshair off the chart");
}

fn card(leg: Leg, name: &str) -> Card {
    Card {
        leg,
        name: name.into(),
        price: "₹112.35".into(),
        buy: format!("Buy {name}"),
        sell: format!("Sell {name}"),
        buy_keys: None,
        sell_keys: None,
        strike_names: [
            "Strike down".into(),
            "Strike to the money".into(),
            "Strike up".into(),
        ],
        atm: "ATM".into(),
        lots: "2".into(),
        lots_name: "Lots".into(),
        fewer: true,
        more: true,
        lots_line: "Lots (Lot size 75)".into(),
        value: "Value ₹16,852.50".into(),
    }
}

fn scalper(hotkeys: bool) -> Screen {
    Screen::Scalper(Box::new(Scalper {
        banner: Some("Practice: orders go to the engine's Practice account.".into()),
        expiry: "Expiry 30 Dec 2026".into(),
        bar: bar_of(None),
        charts: vec![
            ScalperChart {
                label: "24000 CE · ₹112.35".into(),
                side: "Call".into(),
                chart: Some(chart(0, 24_006.0)),
                no_price: "No live price".into(),
            },
            ScalperChart {
                label: "Spot · NIFTY FUT · ₹24,006.00".into(),
                side: "Spot".into(),
                chart: Some(chart(1, 24_006.0)),
                no_price: "No live price".into(),
            },
            ScalperChart {
                label: "24000 PE · Not available".into(),
                side: "Put".into(),
                chart: None,
                no_price: "No live price".into(),
            },
        ],
        cards: vec![card(Leg::Call, "24000 CE"), card(Leg::Put, "24000 PE")],
        mode: "Practice".into(),
        mode_detail: "Orders go to the Practice account.".into(),
        hotkeys,
        hotkeys_line: if hotkeys {
            "Hotkeys on".into()
        } else {
            "Hotkeys off".into()
        },
        note: flinttrade_screens::tracking::order_note::OrderNote {
            label: "Note for the decision model".into(),
            hint: "Why you are placing it".into(),
            ..flinttrade_screens::tracking::order_note::OrderNote::default()
        },
        stop: Some(flinttrade_screens::tracking::order_note::OrderNote {
            label: "Stop, rupees from the fill".into(),
            hint: "None".into(),
            ..flinttrade_screens::tracking::order_note::OrderNote::default()
        }),
        foot: "Every order goes through the order gate.".into(),
    }))
}

#[test]
fn the_past_shows_its_charts_cards_and_mode() {
    let (mut app, _, _, _) = start(scalper(false));
    for words in [
        "Practice: orders go to the engine's Practice account.",
        "Expiry 30 Dec 2026",
        "24000 CE",
        "24000 PE · Not available",
        "No live price",
        "Stop, rupees from the fill",
        "Value ₹16,852.50",
        "Lots (Lot size 75)",
        "Hotkeys off",
        "Every order goes through the order gate.",
    ] {
        app.wait_for(&format!("text:{words}"))
            .unwrap_or_else(|e| panic!("{words}: {e}"));
    }
    // Two charts, one note in place of the put's.
    assert_eq!(app.screen().count("id:chart-still").unwrap(), 2);
    // One strip of tools for all three, and each chart can be put away,
    // down to the last one.
    assert_eq!(app.screen().count("id:chart-interval").unwrap(), 1);
    app.press("id:scalper-chart-2").expect("the put's chart");
    app.wait_for_gone("text:No live price", Duration::from_secs(5))
        .expect("it goes");
    app.press("id:scalper-chart-0").expect("the call's chart");
    app.press("id:scalper-chart-1").expect("the last one stays");
    app.idle(Duration::from_millis(100)).expect("settle");
    assert_eq!(app.screen().count("id:chart-still").unwrap(), 1);
}

#[test]
fn the_scalpers_presses_only_ask_the_host() {
    let (mut app, host, acts, _) = start(scalper(false));
    app.wait_for("text:Buy 24000 CE").expect("the call's card");
    app.press("id:scalper-call-buy").expect("buy the call");
    app.press("id:scalper-put-sell").expect("sell the put");
    app.press("label:Strike up >> nth=0")
        .expect("the call's strike up");
    app.press("label:Strike to the money >> nth=1")
        .expect("the put to the money");
    app.press("label:Lots + >> nth=0").expect("a lot more");
    let seen = acts_until(&mut app, &acts, |a| a.len() >= 5);
    for wanted in [
        Action::Trade {
            leg: Leg::Call,
            side: Side::Buy,
            hotkey: false,
        },
        Action::Trade {
            leg: Leg::Put,
            side: Side::Sell,
            hotkey: false,
        },
        Action::Strike {
            leg: Leg::Call,
            steps: 1,
        },
        Action::Strike {
            leg: Leg::Put,
            steps: 0,
        },
        Action::LotsBy {
            leg: Leg::Call,
            by: 1,
        },
    ] {
        assert!(seen.contains(&wanted), "{wanted:?} in {seen:?}");
    }
    // The host's figures replace the card's in place.
    let mut next = scalper(false);
    if let Screen::Scalper(s) = &mut next {
        s.cards[0].lots = "3".into();
        s.cards[0].value = "Value ₹25,278.75".into();
    }
    show(&host, next);
    app.wait_for("text:Value ₹25,278.75")
        .expect("the host's value");
    assert_eq!(
        app.screen().input_text("id:scalper-call-lots").unwrap(),
        Some("3")
    );
}

#[test]
fn hotkeys_send_nothing_while_off_and_ask_the_host_while_on() {
    let (mut app, host, acts, _) = start(scalper(false));
    app.wait_for("text:Hotkeys off").expect("off");
    app.press("text:Expiry 30 Dec 2026")
        .expect("the widget takes the keyboard");
    app.press_key("shift+ArrowUp").expect("a hotkey");
    app.idle(Duration::from_millis(200)).expect("settle");
    assert!(
        !acts
            .lock()
            .expect("acts")
            .iter()
            .any(|a| matches!(a.action, Action::Trade { .. })),
        "off by default: no order"
    );
    show(&host, scalper(true));
    app.wait_for("text:Hotkeys on").expect("on");
    app.press("text:Expiry 30 Dec 2026")
        .expect("the widget takes the keyboard");
    app.press_key("shift+ArrowDown").expect("a hotkey");
    let seen = acts_until(&mut app, &acts, |a| {
        a.iter().any(|a| matches!(a, Action::Trade { .. }))
    });
    assert!(
        seen.contains(&Action::Trade {
            leg: Leg::Put,
            side: Side::Buy,
            hotkey: true
        }),
        "{seen:?}"
    );
}

#[test]
fn the_scalpers_note_goes_to_the_host_and_its_keys_place_nothing() {
    let (mut app, _host, acts, _) = start(scalper(true));
    app.wait_for("text:Note for the decision model")
        .expect("the note");
    let note = "id:field-order-note";
    app.press(note).expect("the note takes the keyboard");
    app.type_text(note, "Momentum scalp.").expect("type");
    // Shift with an arrow selects text here; it is no hotkey.
    for key in [
        "shift+ArrowUp",
        "shift+ArrowLeft",
        "shift+ArrowDown",
        "shift+ArrowRight",
    ] {
        app.press_key(key).expect(key);
    }
    app.idle(Duration::from_millis(200)).expect("settle");
    let seen: Vec<Action> = acts
        .lock()
        .expect("acts")
        .iter()
        .map(|a| a.action.clone())
        .collect();
    assert!(
        seen.contains(&Action::Field {
            id: "order-note".into(),
            text: "Momentum scalp.".into()
        }),
        "{seen:?}"
    );
    assert!(
        !seen.iter().any(|a| matches!(a, Action::Trade { .. })),
        "{seen:?}"
    );
}
