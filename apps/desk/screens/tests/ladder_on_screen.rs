//! The order ladder drawn by NSH's own engine, without a window: a press
//! belongs to the price beside it, a tick keeps the row pressed, and with
//! one-press orders off nothing but a cancel is posted.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use flinttrade_screens::tracking::{
    ACT_POST, Act, Action, SCREEN_EVENT, Screen, Shown,
    ladder::{Ladder, Rung},
    scalper::Side,
};
use nsh_core::{Size, prelude::px};
use nsh_engine::{EngineConfig, HostChannel};
use nsh_testing::Headless;

type Acts = Arc<Mutex<Vec<Act>>>;

fn show(host: &HostChannel, ladder: Ladder) {
    let shown = Shown {
        key: String::new(),
        screen: Some(Screen::Ladder(Box::new(ladder))),
    };
    host.send(SCREEN_EVENT, serde_json::to_value(shown).expect("shown"))
        .expect("send the screen");
}

fn start(ladder: Ladder) -> (Headless, HostChannel, Acts) {
    let host = HostChannel::new();
    let acts: Acts = Arc::default();
    let seen = Arc::clone(&acts);
    host.handle(ACT_POST, move |call| {
        if let Ok(act) = serde_json::from_value::<Act>(call.data().clone()) {
            seen.lock().expect("acts").push(act);
        }
    });
    show(&host, ladder);
    let mut config = EngineConfig::new(flinttrade_screens::tracking::root());
    config.host = host.clone();
    config.viewport = Size::new(px(344.0), px(760.0));
    let mut app = Headless::start(config).expect("engine starts");
    app.first_render().expect("first render");
    (app, host, acts)
}

fn acts_after(app: &mut Headless, acts: &Acts, n: usize) -> Vec<Action> {
    let deadline = Instant::now() + Duration::from_secs(5);
    while acts.lock().expect("acts").len() < n && Instant::now() < deadline {
        app.idle(Duration::from_millis(20)).expect("settle");
    }
    let acts = acts.lock().expect("acts");
    acts.iter().map(|a| a.action.clone()).collect()
}

fn ladder(on: bool, bid: &str) -> Ladder {
    let rung = |key: &str, bid: &str, buys: &str| Rung {
        key: key.to_owned(),
        price: format!("₹{key}"),
        bid: bid.to_owned(),
        bid_fill: 0.5,
        buys: buys.to_owned(),
        names: ["buy", "sell", "cancel buys", "cancel sells"].map(|n| format!("{n} {key}")),
        ..Rung::default()
    };
    Ladder {
        name: "NIFTY FUT".to_owned(),
        ltp: "₹100.50".to_owned(),
        lots: "1".to_owned(),
        lots_name: "Lots".to_owned(),
        on,
        on_label: "One-press orders".to_owned(),
        centre: "Centre".to_owned(),
        columns: ["Yours", "Buyers", "Price", "Sellers", "Yours"]
            .map(str::to_owned)
            .to_vec(),
        rungs: vec![rung("100.55", "", ""), rung("100.5", bid, "2")],
        ..Ladder::default()
    }
}

#[test]
fn a_press_beside_a_price_asks_for_an_order_at_it() {
    let (mut app, host, acts) = start(ladder(true, "65"));
    app.press("id:ladder-buy-100.5").expect("buy");
    app.press("id:ladder-sell-100.55").expect("sell");
    // A tick changes the units; the press still lands on the same price.
    show(&host, ladder(true, "130"));
    app.wait_for("text:130").expect("the tick");
    app.press("id:ladder-buy-100.5").expect("buy again");
    app.press("id:ladder-cancel-buy-100.5").expect("cancel");
    let rung = |side, price: &str| Action::Rung {
        side,
        price: price.to_owned(),
    };
    assert_eq!(
        acts_after(&mut app, &acts, 4),
        [
            rung(Side::Buy, "100.5"),
            rung(Side::Sell, "100.55"),
            rung(Side::Buy, "100.5"),
            Action::RungCancel {
                side: Side::Buy,
                price: "100.5".to_owned()
            },
        ]
    );
}

#[test]
fn with_one_press_orders_off_only_a_cancel_is_posted() {
    let (mut app, _host, acts) = start(ladder(false, "65"));
    // A disabled button takes no press.
    let _ = app.press("id:ladder-buy-100.5");
    app.press("id:ladder-cancel-buy-100.5").expect("cancel");
    app.press("id:ladder-one-press").expect("the switch");
    let seen = acts_after(&mut app, &acts, 2);
    assert_eq!(
        seen,
        [
            Action::RungCancel {
                side: Side::Buy,
                price: "100.5".to_owned()
            },
            Action::Check {
                id: "one-press".to_owned(),
                on: true
            },
        ]
    );
}
