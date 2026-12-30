//! The options widgets drawn by NSH's own engine, without a window: the
//! host sends what a widget shows, the screen shows it, each press is
//! posted with what it changes, and a tick keeps the tables, rows and plot
//! canvases it lands in.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use flinttrade_screens::tracking::{
    ACT_POST, Act, Action, Chart, Choice, Choices, Dial, Figure, Group, Key, LegEdit, Notice,
    SCREEN_EVENT, Screen, Shown, Stepper, Swatch, Tone,
    basket::{Basket, LegNames, LegRow},
    depth::{Depth, Level},
    open_interest::{OiBody, OpenInterest, Tracker, TrackerRow, TrackerSection},
    payoff::{Payoff, PayoffBody, Strategy},
    plot::{Axis, BarSet, Ink, Mark, Plot, Series, Tick},
    straddle::{Line, Straddle},
};
use nsh_core::{Size, prelude::px};
use nsh_engine::{EngineConfig, HostChannel};
use nsh_testing::Headless;

/// Every act the screen posted, in order.
type Acts = Arc<Mutex<Vec<Act>>>;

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
    let mut config = EngineConfig::new(flinttrade_screens::tracking::root());
    config.host = host.clone();
    config.viewport = Size::new(px(900.0), px(560.0));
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

/// Waits until the screen has posted `n` acts, and returns their actions.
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

fn wait_all(app: &mut Headless, words: &[&str]) {
    for shown in words {
        app.wait_for(&format!("text:{shown}"))
            .unwrap_or_else(|e| panic!("{shown}: {e}"));
    }
}

/// Opens the notes at the widget's foot, checks they say `words` and
/// closes them.
fn notes_say(app: &mut Headless, words: &str) {
    assert!(!app.screen().shows(words), "the notes wait to be asked for");
    app.press("id:notes").expect("the notes");
    wait_all(app, &[words]);
    app.press_key("Escape").expect("closed again");
    app.wait_for_gone(&format!("text:{words}"), Duration::from_secs(5))
        .expect("the notes closed");
}

/// Picks choice `index` from the list under the pill of `group`.
fn pick(app: &mut Headless, group: &str, index: usize) {
    app.press(&format!("id:pick-{group}")).expect("the list");
    app.wait_for(&format!("id:choice-{group}-{index}"))
        .expect("the choice");
    app.press(&format!("id:choice-{group}-{index}"))
        .expect("pick it");
}

fn stepper(dial: Dial, label: &str, value: &str, down: bool) -> Stepper {
    Stepper {
        dial,
        label: label.into(),
        value: value.into(),
        down,
        up: true,
        names: None,
    }
}

fn choices(group: Group, labels: &[&str], chosen: usize) -> Choices {
    Choices {
        group,
        choices: labels
            .iter()
            .enumerate()
            .map(|(i, l)| Choice {
                label: (*l).into(),
                chosen: i == chosen,
            })
            .collect(),
    }
}

/// A payoff plot with the forward at `forward`, its curves `lift` up.
fn plot(forward: f64, lift: f64) -> Plot {
    Plot {
        slots: 5,
        lines: vec![
            Series {
                values: [-200.0, -100.0, 0.0, 150.0, 300.0]
                    .map(|v| Some(v + lift))
                    .to_vec(),
                ink: Ink::Ink,
                ..Series::default()
            },
            Series {
                values: vec![Some(-150.0), Some(-60.0), None, Some(120.0), Some(250.0)],
                ink: Ink::Accent,
                dashed: true,
                ..Series::default()
            },
        ],
        left: Some(Axis {
            lo: -250.0,
            hi: 350.0,
            ticks: vec![
                Tick {
                    at: 0.0,
                    text: "₹0".into(),
                },
                Tick {
                    at: 200.0,
                    text: "₹200".into(),
                },
            ],
        }),
        x_labels: vec![
            Tick {
                at: 0.0,
                text: "23,800".into(),
            },
            Tick {
                at: 4.0,
                text: "24,200".into(),
            },
        ],
        levels: vec![Mark {
            at: 0.0,
            ink: Ink::Dim,
            ..Mark::default()
        }],
        upright: vec![Mark {
            at: 2.0,
            ink: Ink::Dim,
            label: String::new(),
            ..Mark::default()
        }],
        live: vec![Mark {
            at: forward,
            ink: Ink::Ink,
            label: format!("LTP {:.2}", 24_000.0 + forward),
            ..Mark::default()
        }],
        ..Plot::default()
    }
}

fn payoff(forward: f64, lift: f64, target: &str) -> Screen {
    Screen::Payoff(Box::new(Payoff {
        steppers: vec![
            stepper(Dial::TargetDay, "Target day", target, false),
            stepper(Dial::IvChange, "IV change", "+0", true),
        ],
        body: PayoffBody {
            figures: vec![
                Figure::new("Max profit", "₹4,250.00").toned(Tone::Up),
                Figure::new("Max loss", "₹1,800.00").toned(Tone::Down),
                Figure::new("Breakevens", "23,940"),
            ],
            premium: Figure::new("Net premium", "Credit ₹4,250.00"),
            greeks_heading: "Net Greeks, per position".into(),
            greeks: vec![Figure::new("Delta", "12.50")],
            key: vec![Key {
                label: "At expiry (15 Dec 2026)".into(),
                ink: Ink::Ink,
                swatch: Swatch::None,
            }],
            plot: plot(forward, lift),
        },
        notes: vec!["Payoffs are estimates.".into()],
    }))
}

#[test]
fn the_payoff_shows_its_figures_and_posts_its_steppers() {
    let (mut app, _, acts) = start(payoff(2.0, 0.0, "Now"));
    wait_all(
        &mut app,
        &[
            "Target day",
            "Now",
            "Max profit",
            "₹4,250.00",
            "Net premium",
            "At expiry (15 Dec 2026)",
            "₹200",
            "23,800",
            "LTP 24002.00",
        ],
    );
    // The Greeks take the figures' place when they are chosen.
    assert!(!app.screen().shows("Delta"));
    app.press("text:Net Greeks, per position")
        .expect("the Greeks");
    wait_all(&mut app, &["Delta", "12.50"]);
    assert!(!app.screen().shows("Max profit"));
    app.press("text:Stats").expect("the figures");
    wait_all(&mut app, &["Max profit"]);
    notes_say(&mut app, "Payoffs are estimates.");
    // Back a day is off on the first; the IV goes either way.
    assert!(!app.screen().enabled("label:Target day −").unwrap());
    app.press("label:Target day +").expect("on a day");
    app.press("label:IV change −").expect("IV down");
    assert_eq!(
        acts_after(&mut app, &acts, 2),
        [
            Action::Nudge {
                dial: Dial::TargetDay,
                by: 1
            },
            Action::Nudge {
                dial: Dial::IvChange,
                by: -1
            },
        ]
    );
}

#[test]
fn a_tick_keeps_the_plots_canvases_and_moves_the_live_mark() {
    let (mut app, host, _) = start(payoff(2.0, 0.0, "Now"));
    app.wait_for("text:LTP 24002.00").expect("the forward");
    let still = app.screen().id("id:payoff-plot-still").expect("the curves");
    let live = app.screen().id("id:payoff-plot-live").expect("the mark");
    let figures = app.screen().id("id:figure-Max profit").expect("a figure");
    // The forward moves; the curves stay.
    show(&host, payoff(2.5, 0.0, "Now"));
    app.wait_for("text:LTP 24002.50")
        .expect("the forward moved");
    // The curves move too.
    show(&host, payoff(2.5, 25.0, "Now"));
    app.idle(Duration::from_millis(100)).expect("settle");
    let screen = app.screen();
    assert_eq!(screen.id("id:payoff-plot-still").unwrap(), still);
    assert_eq!(screen.id("id:payoff-plot-live").unwrap(), live);
    assert_eq!(screen.id("id:figure-Max profit").unwrap(), figures);
    assert!(!screen.shows("LTP 24002.00"), "no old mark is left");
}

#[test]
fn a_notice_stands_in_for_the_figures_with_its_banner_and_foot() {
    let (mut app, host, _) = start(Screen::Notice(Notice {
        banner: Some("Practice: orders go to the engine's Practice account.".into()),
        heading: "The basket is empty".into(),
        detail: "Add legs from the option chain.".into(),
        foot: Some("Place basket sends every leg.".into()),
    }));
    wait_all(
        &mut app,
        &[
            "Practice: orders go to the engine's Practice account.",
            "The basket is empty",
            "Add legs from the option chain.",
        ],
    );
    notes_say(&mut app, "Place basket sends every leg.");
    show(&host, payoff(2.0, 0.0, "Now"));
    app.wait_for("text:Max profit")
        .expect("the figures once there are legs");
    assert!(!app.screen().shows("The basket is empty"));
}

fn strategy(add: bool) -> Screen {
    Screen::Strategy(Box::new(Strategy {
        underlyings: Some(choices(Group::Underlying, &["NIFTY", "BANKNIFTY"], 0)),
        missing: None,
        rows: vec![
            choices(Group::Outlook, &["Bullish", "Bearish", "Neutral"], 2),
            choices(Group::Preset, &["Short straddle", "Iron condor"], 0),
            choices(Group::Expiry, &["15 Dec", "22 Dec"], 0),
        ],
        steppers: vec![
            stepper(Dial::Gap, "Strike gap", "2", true),
            stepper(Dial::Lots, "Lots", "1", false),
        ],
        legs_label: "Legs".into(),
        legs: vec![
            ("Sell 1 × 24,000 CE".into(), Tone::Down),
            ("Sell 1 × 24,000 PE".into(), Tone::Down),
        ],
        add: "Add to basket".into(),
        can_add: add,
        body: match payoff(2.0, 0.0, "Now") {
            Screen::Payoff(p) => Some(p.body),
            _ => None,
        },
        notes: vec!["Strategies are built around the money.".into()],
    }))
}

#[test]
fn the_strategy_builder_posts_its_choices_and_add() {
    let (mut app, _, acts) = start(strategy(true));
    wait_all(
        &mut app,
        &[
            "Neutral",
            "Short straddle",
            "15 Dec",
            "Strike gap",
            "Sell 1 × 24,000 PE",
            "Add to basket",
            "Max profit",
        ],
    );
    notes_say(&mut app, "Strategies are built around the money.");
    assert!(app.screen().matches("id:strategy-plot-still").unwrap());
    pick(&mut app, "preset", 1);
    pick(&mut app, "expiry", 1);
    app.press("label:Strike gap +").expect("a wider gap");
    app.press("id:strategy-add").expect("add");
    assert_eq!(
        acts_after(&mut app, &acts, 4),
        [
            Action::Choose {
                group: Group::Preset,
                index: 1
            },
            Action::Choose {
                group: Group::Expiry,
                index: 1
            },
            Action::Nudge {
                dial: Dial::Gap,
                by: 1
            },
            Action::AddToBasket,
        ]
    );
}

fn depth(bid: &str) -> Screen {
    Screen::Depth(Box::new(Depth {
        picker_label: "Instrument".into(),
        picker: Some(choices(
            Group::Instrument,
            &["Future", "ATM CE", "ATM PE"],
            0,
        )),
        name: "FUT DEC".into(),
        ltp: "24,012.35".into(),
        change: "+12.35 (+0.05%)".into(),
        change_tone: Tone::Up,
        day: vec![
            Figure::new("Open", "23,990.00"),
            Figure::new("High", "24,050.00"),
            Figure::new("Low", "23,960.00"),
            Figure::new("Prev close", "24,000.00"),
        ],
        columns: ["Orders", "Qty", "Bid", "Ask", "Qty", "Orders"]
            .map(str::to_owned)
            .to_vec(),
        rows: (0..5)
            .map(|i| Level {
                bid_orders: "3".into(),
                bid_quantity: format!("{}", 75 * (i + 1)),
                bid: if i == 0 {
                    bid.to_owned()
                } else {
                    format!("24,01{}.00", 5 - i)
                },
                ask: format!("24,02{i}.00"),
                ask_quantity: "150".into(),
                ask_orders: "–".into(),
                bid_fill: 0.2 * (i as f32 + 1.0),
                ask_fill: 0.4,
            })
            .collect(),
        totals: vec![
            Figure::new("Total bid", "1,125").toned(Tone::Up),
            Figure::new("Spread", "0.05"),
            Figure::new("Total ask", "750").toned(Tone::Down),
        ],
        in_day: Some(0.4),
        note: None,
        orders: true,
        bid_share: 0.6,
        shares: ("60%".into(), "40%".into()),
    }))
}

#[test]
fn the_depth_shows_five_levels_and_keeps_them_on_a_tick() {
    let (mut app, host, acts) = start(depth("24,012.30"));
    wait_all(
        &mut app,
        &[
            "FUT DEC",
            "24,012.35",
            "Prev close",
            "24,012.30",
            "24,024.00",
            "Total bid",
            "60%",
        ],
    );
    let levels: Vec<_> = (0..5)
        .map(|i| {
            app.screen()
                .id(&format!("id:depth-level-{i}"))
                .expect("a level")
        })
        .collect();
    show(&host, depth("24,012.25"));
    app.wait_for("text:24,012.25").expect("the new bid");
    for (i, id) in levels.iter().enumerate() {
        assert_eq!(
            app.screen().id(&format!("id:depth-level-{i}")).unwrap(),
            *id,
            "a tick keeps level {i}"
        );
    }
    assert!(!app.screen().shows("24,012.30"), "no old bid is left");
    pick(&mut app, "instrument", 1);
    assert_eq!(
        acts_after(&mut app, &acts, 1),
        [Action::Choose {
            group: Group::Instrument,
            index: 1
        }]
    );
}

fn oi(body: OiBody, pcr: &str) -> Screen {
    Screen::OpenInterest(Box::new(OpenInterest {
        underlyings: Some(choices(Group::Underlying, &["NIFTY", "BANKNIFTY"], 0)),
        tabs: choices(
            Group::Tab,
            &[
                "OI by strike",
                "OI change",
                "GEX",
                "Gamma density",
                "OI tracker",
            ],
            0,
        ),
        strikes: Stepper {
            names: Some(("Fewer strikes".into(), "More strikes".into())),
            ..stepper(Dial::Strikes, "", "10 strikes each side", true)
        },
        figures: vec![Figure::new("PCR", pcr), Figure::new("Max pain", "24,000")],
        key: vec![
            Key {
                label: "Put OI".into(),
                ink: Ink::Up,
                swatch: Swatch::Square,
            },
            Key {
                label: "Call OI".into(),
                ink: Ink::Down,
                swatch: Swatch::Square,
            },
        ],
        body,
        notes: vec!["Live: from the engine's prices.".into()],
    }))
}

fn bars(spot: f64) -> OiBody {
    OiBody::Chart(Chart::Plot(Box::new(Plot {
        slots: 3,
        bars: vec![
            BarSet {
                values: vec![Some(10.0), Some(-4.0), Some(30.0)],
                ink: Ink::Up,
                below: Ink::Up,
                faint_below: true,
            },
            BarSet {
                values: vec![Some(20.0), Some(8.0), Some(5.0)],
                ink: Ink::Down,
                below: Ink::Down,
                faint_below: true,
            },
        ],
        left: Some(Axis {
            lo: -4.0,
            hi: 32.0,
            ticks: vec![Tick {
                at: 20.0,
                text: "20".into(),
            }],
        }),
        x_labels: vec![Tick {
            at: 1.0,
            text: "24,000".into(),
        }],
        upright: vec![Mark {
            at: 1.0,
            ink: Ink::Accent,
            label: "Max pain 24,000".into(),
            ..Mark::default()
        }],
        live: vec![Mark {
            at: spot,
            ink: Ink::Ink,
            label: format!("Spot {spot:.2}"),
            ..Mark::default()
        }],
        ..Plot::default()
    })))
}

#[test]
fn open_interest_draws_bars_then_the_tracker_and_posts_its_controls() {
    let (mut app, host, acts) = start(oi(bars(1.2), "1.12"));
    wait_all(
        &mut app,
        &[
            "OI by strike",
            "10 strikes each side",
            "PCR",
            "1.12",
            "Put OI",
            "Max pain 24,000",
            "Spot 1.20",
        ],
    );
    notes_say(&mut app, "Live: from the engine's prices.");
    let still = app.screen().id("id:oi-plot-still").expect("the bars");
    // A working-out a second later: new figures, the spot moved.
    show(&host, oi(bars(1.3), "1.15"));
    app.wait_for("text:Spot 1.30").expect("the spot moved");
    app.wait_for("text:1.15").expect("the new PCR");
    assert_eq!(app.screen().id("id:oi-plot-still").unwrap(), still);
    app.press("text:OI tracker").expect("the tracker");
    app.press("label:More strikes").expect("more strikes");
    pick(&mut app, "underlying", 1);
    assert_eq!(
        acts_after(&mut app, &acts, 3),
        [
            Action::Choose {
                group: Group::Tab,
                index: 4
            },
            Action::Nudge {
                dial: Dial::Strikes,
                by: 1
            },
            Action::Choose {
                group: Group::Underlying,
                index: 1
            },
        ]
    );
    show(
        &host,
        oi(
            OiBody::Tracker(Tracker {
                strikes: vec!["23,950".into(), "24,000".into()],
                sections: vec![TrackerSection {
                    heading: "Calls".into(),
                    rows: vec![TrackerRow {
                        time: "10:30".into(),
                        cells: vec![("+1,500".into(), Tone::Up), ("–".into(), Tone::Plain)],
                    }],
                }],
                note: "Every few minutes.".into(),
            }),
            "1.15",
        ),
    );
    wait_all(
        &mut app,
        &["Calls", "10:30", "+1,500", "Every few minutes."],
    );
    assert!(!app.screen().matches("id:oi-plot-still").unwrap());
    // A view without figures to plot says so.
    show(
        &host,
        oi(
            OiBody::Chart(Chart::Unavailable {
                heading: "Not available".into(),
                detail: Some("The open interest's unit is not known.".into()),
            }),
            "1.15",
        ),
    );
    wait_all(
        &mut app,
        &["Not available", "The open interest's unit is not known."],
    );
}

fn leg(id: u64, price: &str) -> LegRow {
    LegRow {
        id,
        side: if id == 1 { "Buy" } else { "Sell" }.into(),
        buy: id == 1,
        kind: "CE".into(),
        strike: Some(format!("24,{id}00")),
        expiry: Some("15 Dec".into()),
        later: None,
        lots: "1".into(),
        fewer: false,
        price: price.into(),
        tone: Tone::Up,
        names: LegNames {
            strike: ("Strike −".into(), "Strike +".into()),
            lots: ("Lots −".into(), "Lots +".into()),
            remove: "Remove leg".into(),
        },
    }
}

fn basket(prices: [&str; 2]) -> Screen {
    Screen::Basket(Box::new(Basket {
        banner: Some("Practice".into()),
        name: "NIFTY".into(),
        columns: ["Side", "Expiry", "Strike", "CE/PE", "Lots", "At market"]
            .map(str::to_owned)
            .to_vec(),
        legs: vec![leg(1, prices[0]), leg(2, prices[1])],
        multiplier: stepper(Dial::Multiplier, "Multiplier", "×1", false),
        premium: Figure::new("Net premium", "Credit ₹6,018.75"),
        charges: flinttrade_screens::tracking::charges::Charges {
            figures: vec![("Estimated charges".into(), "₹52.10".into())],
            notes: vec!["Brokerage ₹40.00 · GST ₹7.20".into()],
        },
        note: flinttrade_screens::tracking::order_note::OrderNote {
            label: "Note for the decision model".into(),
            hint: "Why you are placing it".into(),
            ..flinttrade_screens::tracking::order_note::OrderNote::default()
        },
        blocked: None,
        warning: None,
        clear: "Clear".into(),
        place: "Place basket (2)".into(),
        foot: "Each leg goes through the order gate.".into(),
    }))
}

#[test]
fn the_basket_posts_each_legs_edits_and_keeps_its_rows_on_a_tick() {
    let (mut app, host, acts) = start(basket(["120.50", "40.25"]));
    wait_all(
        &mut app,
        &[
            "Practice",
            "At market",
            "24,100",
            "24,200",
            "120.50",
            "Credit ₹6,018.75",
            "₹52.10",
            "Brokerage ₹40.00 · GST ₹7.20",
            "Place basket (2)",
        ],
    );
    notes_say(&mut app, "Each leg goes through the order gate.");
    let rows = [
        app.screen().id("id:basket-leg-1").expect("leg 1"),
        app.screen().id("id:basket-leg-2").expect("leg 2"),
    ];
    // A button replaced between going down and up again hears no press, so
    // what a price moves must leave the one that places the basket alone.
    let place = app.screen().id("id:basket-place").expect("place");
    let Screen::Basket(mut moved) = basket(["121.00", "40.25"]) else {
        unreachable!("a basket")
    };
    moved.premium = Figure::new("Net premium", "Credit ₹6,056.25");
    moved.charges.figures[0].1 = "₹52.40".into();
    show(&host, Screen::Basket(moved));
    app.wait_for("text:121.00").expect("the new price");
    app.wait_for("text:Credit ₹6,056.25")
        .expect("the new premium");
    assert_eq!(app.screen().id("id:basket-place"), Ok(place));
    assert_eq!(app.screen().id("id:basket-leg-1").unwrap(), rows[0]);
    assert_eq!(app.screen().id("id:basket-leg-2").unwrap(), rows[1]);
    app.press("id:basket-side-2").expect("flip the side");
    app.press("id:basket-leg-2 >> label:Strike +")
        .expect("a strike up");
    app.press("id:basket-leg-1 >> label:Lots +")
        .expect("a lot more");
    app.press("id:basket-leg-1 >> label:Remove leg")
        .expect("remove");
    app.press("label:Multiplier +").expect("multiplier");
    app.press("id:basket-place").expect("place");
    assert_eq!(
        acts_after(&mut app, &acts, 6),
        [
            Action::EditLeg {
                id: 2,
                edit: LegEdit::FlipSide
            },
            Action::EditLeg {
                id: 2,
                edit: LegEdit::Strike { by: 1 }
            },
            Action::EditLeg {
                id: 1,
                edit: LegEdit::Lots { by: 1 }
            },
            Action::EditLeg {
                id: 1,
                edit: LegEdit::Remove
            },
            Action::Nudge {
                dial: Dial::Multiplier,
                by: 1
            },
            Action::PlaceBasket,
        ]
    );
    // A lot fewer is off at one lot.
    assert!(
        !app.screen()
            .enabled("id:basket-leg-1 >> label:Lots −")
            .unwrap()
    );
}

#[test]
fn a_basket_that_cannot_be_placed_says_why_and_posts_nothing() {
    let Screen::Basket(mut b) = basket(["120.50", "40.25"]) else {
        unreachable!("a basket")
    };
    b.blocked = Some("Place each leg from the order ticket.".into());
    let (mut app, _host, acts) = start(Screen::Basket(b));
    wait_all(&mut app, &["Place each leg from the order ticket."]);
    assert!(!app.screen().enabled("id:basket-place").unwrap());
    let _ = app.press("id:basket-place");
    app.idle(Duration::from_millis(100)).expect("settle");
    assert!(acts.lock().expect("acts").is_empty());
}

fn straddle(chart: Chart) -> Screen {
    Screen::Straddle(Box::new(Straddle {
        underlyings: Some(choices(Group::Underlying, &["NIFTY", "BANKNIFTY"], 0)),
        strategies: choices(Group::Strategy, &["ATM straddle", "Custom"], 1),
        tabs: choices(
            Group::Tab,
            &["Premium", "IV over time", "Basis", "IV smile"],
            0,
        ),
        legs: vec![stepper(
            Dial::CallStrike,
            "Call strike (CE)",
            "24,100",
            true,
        )],
        sides: choices(Group::Side, &["Short", "Long"], 0),
        lots: stepper(Dial::Lots, "Lots", "1", false),
        figures: vec![Figure {
            under: Some(("+12.40 since open".into(), Tone::Up)),
            ..Figure::new("Premium", "312.40")
        }],
        expiry: Some(choices(Group::Expiry, &["15 Dec"], 0)),
        title: "NIFTY · Custom".into(),
        change: Some(("+12.40 since the open".into(), Tone::Up)),
        lines: vec![Line {
            label: "FUT".into(),
            ink: Ink::Dim,
            on: true,
            press: Some(0),
        }],
        chart,
        notes: vec!["Day P&L on the lots shown.".into()],
    }))
}

#[test]
fn the_straddle_posts_its_controls_and_says_when_a_view_has_no_figures() {
    let (mut app, host, acts) = start(straddle(Chart::Plot(Box::new(plot(2.0, 0.0)))));
    wait_all(
        &mut app,
        &[
            "Custom",
            "Call strike (CE)",
            "Short",
            "312.40",
            "+12.40 since the open",
            "FUT",
        ],
    );
    notes_say(&mut app, "Day P&L on the lots shown.");
    assert!(app.screen().matches("id:straddle-plot-still").unwrap());
    pick(&mut app, "tab", 3);
    app.press("label:Call strike (CE) +").expect("the call up");
    app.press("text:Long").expect("long");
    assert_eq!(
        acts_after(&mut app, &acts, 3),
        [
            Action::Choose {
                group: Group::Tab,
                index: 3
            },
            Action::Nudge {
                dial: Dial::CallStrike,
                by: 1
            },
            Action::Choose {
                group: Group::Side,
                index: 1
            },
        ]
    );
    show(
        &host,
        straddle(Chart::Unavailable {
            heading: "Not available".into(),
            detail: Some("No IV for the strikes shown.".into()),
        }),
    );
    wait_all(&mut app, &["Not available", "No IV for the strikes shown."]);
}

#[test]
fn the_baskets_note_goes_to_the_host_as_typed() {
    let (mut app, _host, acts) = start(basket(["120.50", "40.25"]));
    wait_all(&mut app, &["Note for the decision model"]);
    app.type_text("id:field-order-note", "Range day.")
        .expect("type the note");
    app.idle(Duration::from_millis(100)).expect("settle");
    let last = acts.lock().expect("acts").last().map(|a| a.action.clone());
    assert_eq!(
        last,
        Some(Action::Field {
            id: "order-note".into(),
            text: "Range day.".into()
        })
    );
}
