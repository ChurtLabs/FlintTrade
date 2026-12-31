//! The order ticket drawn by NSH's own engine, without a window: the host
//! sends a ticket, the screen shows it, and what the user does is posted to
//! the host's handler. Live shows locked, offers no MARKET and posts no
//! Send.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use flinttrade_screens::tracking::charges::Charges;
use flinttrade_screens::tracking::{
    ACT_POST, Act, Action as Posted, SCREEN_EVENT, Screen as Shows, Shown,
    order_note::{self, OrderNote},
    ticket::{
        Choice, ExitField, Exits, Layout, Outcome, OutcomeTone, SideChoice, TicketAction as Action,
        TicketForm,
    },
};
use nsh_engine::{EngineConfig, HostChannel};
use nsh_testing::Headless;

const LOCK_REASON: &str =
    "Live unlocks after the Rust order path passes its checks. Nothing on the desk unlocks it.";

/// A Practice ticket for the 26,000 call, as the desk words it.
fn practice_call() -> TicketForm {
    TicketForm {
        live_open: false,
        layout: Layout::Practice,
        mode_label: "Mode".into(),
        mode: "Practice".into(),
        mode_note: "The ticket follows the desk's mode. Change it from the Mode chip in the top \
                    bar."
            .into(),
        live_lock: "Live locked".into(),
        live_lock_reason: LOCK_REASON.into(),
        instrument: "NIFTY 26,000 CE".into(),
        contract: "NIFTY22DEC2626000CE · lot of 65".into(),
        choices: vec![
            Choice {
                label: "26,000 CE".into(),
                chosen: true,
            },
            Choice {
                label: "FUT".into(),
                chosen: false,
            },
            Choice {
                label: "ATM CE".into(),
                chosen: false,
            },
        ],
        side_label: "Side".into(),
        buy: "BUY".into(),
        sell: "SELL".into(),
        side: SideChoice::Buy,
        product_label: "Product".into(),
        product: "MIS · Intraday".into(),
        products: Vec::new(),
        order_type_label: "Order type".into(),
        order_types: vec!["LIMIT".into()],
        order_type: "LIMIT".into(),
        lots_label: "Lots".into(),
        lots: "2".into(),
        units: "2 lots · 130 units".into(),
        lots_note: None,
        fewer_lots: "One lot fewer".into(),
        more_lots: "One lot more".into(),
        price_label: "Price".into(),
        price: "181.10".into(),
        price_editable: false,
        price_note: "LIMIT at the live price, prefilled. It follows the live price until sent."
            .into(),
        live_price_label: "Live price".into(),
        live_price: "₹181.10 at 10:20:29 IST".into(),
        band_label: "Price band".into(),
        band: None,
        exits: None,
        value_label: "Estimated value".into(),
        value: "₹23,543.00".into(),
        charges: Charges {
            figures: vec![
                ("Estimated charges".into(), "₹31.24".into()),
                ("Break-even".into(), "₹181.75".into()),
            ],
            notes: vec!["Brokerage ₹20.00 · GST ₹4.71".into()],
        },
        note: OrderNote {
            label: "Note for the decision model".into(),
            hint: "Why you are placing it".into(),
            ..OrderNote::default()
        },
        problems: Vec::new(),
        gate_label: "Order gate".into(),
        gate: "Ready: the order gate would send this to the engine's Practice account now.".into(),
        gate_ready: true,
        send: "BUY in Practice".into(),
        send_enabled: true,
        last_label: "Last order".into(),
        outcome: None,
    }
}

/// The same ticket for the future: MARKET at the live price.
fn practice_future() -> TicketForm {
    TicketForm {
        instrument: "NIFTY FUT".into(),
        contract: "NIFTY29DEC26FUT · lot of 65".into(),
        order_types: vec!["MARKET".into()],
        order_type: "MARKET".into(),
        price: "26102.35".into(),
        price_note: "MARKET, filled at the live price.".into(),
        ..practice_call()
    }
}

/// The call in the Live layout, locked: a limit within the band.
fn live_call() -> TicketForm {
    TicketForm {
        layout: Layout::Live,
        mode: "Live".into(),
        price_editable: true,
        price_note: "Every Live order is a LIMIT within the price band. Prices move to the \
                     0.05 tick."
            .into(),
        band: Some("₹108.66 to ₹253.54".into()),
        gate: LOCK_REASON.into(),
        gate_ready: false,
        send: "Live locked".into(),
        send_enabled: false,
        ..practice_call()
    }
}

/// `form` as the host sends it, on a surface of its own.
fn shown(form: &TicketForm) -> serde_json::Value {
    serde_json::to_value(Shown {
        key: String::new(),
        screen: Some(Shows::Ticket(Box::new(form.clone()))),
    })
    .expect("shown")
}

struct Screen {
    app: Headless,
    actions: Arc<Mutex<Vec<Action>>>,
    /// What was typed in the note, each time it changed.
    notes: Arc<Mutex<Vec<String>>>,
}

impl Screen {
    fn start(form: &TicketForm) -> Self {
        let host = HostChannel::new();
        let actions: Arc<Mutex<Vec<Action>>> = Arc::default();
        let seen = Arc::clone(&actions);
        let notes: Arc<Mutex<Vec<String>>> = Arc::default();
        let typed = Arc::clone(&notes);
        host.handle(ACT_POST, move |call| {
            match serde_json::from_value::<Act>(call.data().clone()).map(|a| a.action) {
                Ok(Posted::Ticket { ticket }) => seen.lock().expect("actions").push(ticket),
                Ok(Posted::Field { id, text }) if id == order_note::ID => {
                    typed.lock().expect("notes").push(text);
                }
                _ => {}
            }
        });
        host.send(SCREEN_EVENT, shown(form))
            .expect("send the ticket");
        let mut config = EngineConfig::new(flinttrade_screens::tracking::root());
        config.host = host;
        let mut app = Headless::start(config).expect("engine starts");
        app.first_render().expect("first render");
        app.wait_for(&format!("text:{}", form.instrument))
            .expect("the ticket shows");
        Self {
            app,
            actions,
            notes,
        }
    }

    fn send(&mut self, form: &TicketForm) {
        self.app
            .send_host_event(SCREEN_EVENT, shown(form))
            .expect("send the ticket");
        self.app.idle(Duration::from_millis(50)).expect("settle");
    }

    fn shows(&mut self, text: &str) {
        self.app
            .wait_for(&format!("text:{text}"))
            .unwrap_or_else(|e| panic!("{text}: {e}"));
    }

    /// Waits until `n` actions have come, or a while.
    fn actions(&mut self, n: usize) -> Vec<Action> {
        let deadline = Instant::now() + Duration::from_secs(5);
        while self.actions.lock().expect("actions").len() < n && Instant::now() < deadline {
            self.app.idle(Duration::from_millis(20)).expect("settle");
        }
        self.actions.lock().expect("actions").clone()
    }

    fn texts(&self) -> Vec<String> {
        self.app
            .screen()
            .texts()
            .into_iter()
            .map(str::to_owned)
            .collect()
    }
}

#[test]
fn practice_shows_the_defaults_for_an_option_and_the_future() {
    let mut s = Screen::start(&practice_call());
    for shown in [
        "Practice",
        "Live locked",
        LOCK_REASON,
        "MIS · Intraday",
        "LIMIT",
        "2 lots · 130 units",
        "₹181.10 at 10:20:29 IST",
        "₹23,543.00",
        "Estimated charges",
        "₹31.24",
        "Break-even",
        "Brokerage ₹20.00 · GST ₹4.71",
        "BUY in Practice",
    ] {
        s.shows(shown);
    }
    assert_eq!(
        s.app.screen().input_text("id:ticket-price").expect("price"),
        Some("181.10")
    );
    assert_eq!(
        s.app.screen().input_text("id:ticket-lots").expect("lots"),
        Some("2")
    );
    assert!(!s.texts().iter().any(|t| t.contains("MARKET")));
    assert!(s.app.screen().enabled("id:ticket-send").expect("send"));

    s.send(&practice_future());
    s.shows("NIFTY FUT");
    s.shows("MARKET");
    s.shows("MARKET, filled at the live price.");
    assert_eq!(
        s.app.screen().input_text("id:ticket-price").expect("price"),
        Some("26102.35")
    );

    // Send, the side and a pick go to the host; the host decides.
    s.app.press("id:ticket-send").expect("press Send");
    s.app.press("id:ticket-sell").expect("press Sell");
    s.app.press("id:ticket-pick-2").expect("press ATM CE");
    assert_eq!(
        s.actions(3),
        vec![
            Action::Send,
            Action::Side {
                side: SideChoice::Sell
            },
            Action::Pick { index: 2 },
        ]
    );
}

#[test]
fn live_shows_locked_offers_no_market_and_posts_no_send() {
    let mut s = Screen::start(&live_call());
    for shown in [
        "Live",
        "Live locked",
        LOCK_REASON,
        "LIMIT",
        "₹108.66 to ₹253.54",
    ] {
        s.shows(shown);
    }
    assert!(
        !s.texts().iter().any(|t| t.contains("MARKET")),
        "{:?}",
        s.texts()
    );
    assert!(!s.app.screen().enabled("id:ticket-send").expect("send"));
    assert!(s.app.press("id:ticket-send").is_err());
    // A host that wrongly enabled Send in Live still gets no Send.
    let mut wrong = live_call();
    wrong.send_enabled = true;
    s.send(&wrong);
    assert!(!s.app.screen().enabled("id:ticket-send").expect("send"));
    assert!(s.app.press("id:ticket-send").is_err());
    // The Live limit can be typed; it goes to the host as typed.
    s.app.clear("id:ticket-price").expect("clear");
    s.app.type_text("id:ticket-price", "181.12").expect("type");
    s.app.submit("id:ticket-price").expect("return");
    let actions = s.actions(3);
    assert!(!actions.contains(&Action::Send), "{actions:?}");
    assert!(
        actions.contains(&Action::Price {
            text: "181.12".into()
        }),
        "{actions:?}"
    );
    assert_eq!(actions.last(), Some(&Action::Settle));
}

#[test]
fn a_stop_and_a_target_are_typed_and_keep_their_place_while_prices_move() {
    let mut ticket = live_call();
    ticket.exits = Some(Exits {
        stop_label: "Stop-loss".into(),
        target_label: "Target".into(),
        trail_label: "Trail step".into(),
        note: "Optional.".into(),
        ..Exits::default()
    });
    let mut s = Screen::start(&ticket);
    s.shows("Stop-loss");
    s.shows("Target");
    s.shows("Optional.");
    assert!(!s.texts().iter().any(|t| t == "Trail step"));
    s.app.type_text("id:ticket-stop", "17").expect("type");
    // A price comes, and the host has taken what was typed.
    ticket.live_price = "₹182.00 at 10:20:31 IST".into();
    if let Some(exits) = &mut ticket.exits {
        exits.stop = "17".into();
    }
    s.send(&ticket);
    s.app.type_text("id:ticket-stop", "0").expect("type on");
    let actions = s.actions(3);
    assert!(
        actions.contains(&Action::Exit {
            field: ExitField::Stop,
            text: "170".into()
        }),
        "{actions:?}"
    );
    // A broker whose stop follows the price has one field more.
    if let Some(exits) = &mut ticket.exits {
        exits.trail = Some(String::new());
    }
    s.send(&ticket);
    s.shows("Trail step");
    // Practice has none of them.
    s.send(&practice_call());
    assert!(!s.texts().iter().any(|t| t == "Stop-loss"));
}

#[test]
fn lots_are_typed_and_stepped_and_the_hosts_snapping_shown() {
    let mut s = Screen::start(&practice_call());
    s.app.clear("id:ticket-lots").expect("clear");
    s.app.type_text("id:ticket-lots", "900").expect("type");
    s.app.press("id:ticket-more").expect("one more");
    s.app.press("id:ticket-fewer").expect("one fewer");
    let actions = s.actions(4);
    assert!(
        actions.contains(&Action::Lots { text: "900".into() }),
        "{actions:?}"
    );
    let steps: Vec<&Action> = actions
        .iter()
        .filter(|a| matches!(a, Action::StepLots { .. }))
        .collect();
    assert_eq!(
        steps,
        [&Action::StepLots { by: 1 }, &Action::StepLots { by: -1 }]
    );
    // The host holds them to 5 and says so; the field keeps the text.
    let held = TicketForm {
        lots: "900".into(),
        units: "5 lots · 325 units".into(),
        lots_note: Some("Held to 5 lots, the most one order may carry.".into()),
        ..practice_call()
    };
    s.send(&held);
    s.shows("5 lots · 325 units");
    s.shows("Held to 5 lots, the most one order may carry.");
    assert_eq!(
        s.app.screen().input_text("id:ticket-lots").expect("lots"),
        Some("900")
    );
    // The Practice price follows the live price and cannot be typed.
    s.app.type_text("id:ticket-price", "5").ok();
    let actions = s.actions(5);
    assert!(
        !actions.iter().any(|a| matches!(a, Action::Price { .. })),
        "{actions:?}"
    );
}

#[test]
fn a_share_offers_its_products_and_a_press_picks_one() {
    let mut form = practice_call();
    let mut s = Screen::start(&form);
    assert!(!s.texts().iter().any(|t| t == "CNC · Delivery"));
    form.products = vec!["MIS · Intraday".into(), "CNC · Delivery".into()];
    s.send(&form);
    s.shows("CNC · Delivery");
    s.app.press("id:ticket-product-1").expect("delivery");
    assert_eq!(s.actions(1), [Action::Product { index: 1 }]);
}

#[test]
fn a_refusal_is_shown() {
    let refused = TicketForm {
        mode: "No mode".into(),
        layout: Layout::NoMode,
        gate: "No mode is in effect. Choose Practice from the Mode chip in the top bar.".into(),
        gate_ready: false,
        send: "BUY".into(),
        outcome: Some(Outcome {
            heading: "Refused".into(),
            what: "BUY 2 lots NIFTY 26,000 CE at 10:20:30 IST".into(),
            detail: "No mode is in effect, so nothing was sent. Practice needs the engine and a \
                     connected broker. Live stays locked."
                .into(),
            tone: OutcomeTone::Refused,
        }),
        ..practice_call()
    };
    let mut s = Screen::start(&refused);
    for shown in [
        "No mode",
        "Last order",
        "Refused",
        "BUY 2 lots NIFTY 26,000 CE at 10:20:30 IST",
        "No mode is in effect. Choose Practice from the Mode chip in the top bar.",
    ] {
        s.shows(shown);
    }
    assert!(s.app.shows(
        "No mode is in effect, so nothing was sent. Practice needs the engine and a connected \
         broker. Live stays locked."
    ));
    // A filled answer replaces it.
    let filled = TicketForm {
        outcome: Some(Outcome {
            heading: "Filled".into(),
            what: "BUY 2 lots NIFTY 26,000 CE at 10:20:31 IST".into(),
            detail: "Filled in Practice".into(),
            tone: OutcomeTone::Filled,
        }),
        ..practice_call()
    };
    s.send(&filled);
    s.shows("Filled");
    s.shows("Filled in Practice");
}

#[test]
fn the_note_goes_to_the_host_as_typed_and_empties_when_the_host_says_so() {
    let box_ = "id:field-order-note";
    let mut s = Screen::start(&practice_call());
    s.shows("Note for the decision model");
    s.app
        .type_text(box_, "Breakout on volume.")
        .expect("type the note");
    s.app.submit(box_).expect("return");
    s.app.idle(Duration::from_millis(100)).expect("settle");
    assert_eq!(
        s.notes.lock().expect("notes").last().map(String::as_str),
        Some("Breakout on volume.")
    );
    // Return in the note sends no order.
    assert!(!s.actions.lock().expect("actions").contains(&Action::Send));
    // A tick from the host, whose answer lags, takes nothing away.
    s.send(&TicketForm {
        live_price: "₹181.15 at 10:20:30 IST".into(),
        ..practice_call()
    });
    s.shows("₹181.15 at 10:20:30 IST");
    assert_eq!(
        s.app.screen().input_text(box_).expect("note"),
        Some("Breakout on volume.")
    );
    // Another instrument: the host empties it.
    let mut next = practice_future();
    next.note.reset = 1;
    s.send(&next);
    s.shows("NIFTY FUT");
    assert_eq!(
        s.app.screen().input_text(box_).expect("note").unwrap_or(""),
        ""
    );
}

/// A press is heard only by the button it began on, and a price can come
/// between press and release: no button is replaced by one.
#[test]
fn a_price_replaces_no_button() {
    let form = TicketForm {
        products: vec!["MIS · Intraday".into(), "NRML · Carry forward".into()],
        order_types: vec!["MARKET".into(), "LIMIT".into()],
        ..practice_call()
    };
    let mut s = Screen::start(&form);
    let buttons = [
        "id:ticket-pick-1",
        "id:ticket-buy",
        "id:ticket-sell",
        "id:ticket-product-1",
        "label:MARKET",
        "label:LIMIT",
        "id:ticket-fewer",
        "id:ticket-more",
        "id:ticket-send",
    ];
    let nodes = |s: &Screen| {
        buttons.map(|b| {
            let node = s.app.screen().press_target(b).expect(b);
            assert!(node.is_some(), "{b} takes a press");
            node
        })
    };
    let before = nodes(&s);
    s.send(&TicketForm {
        price: "182.05".into(),
        live_price: "₹182.05 at 10:20:30 IST".into(),
        value: "₹23,666.50".into(),
        ..form.clone()
    });
    s.shows("₹182.05 at 10:20:30 IST");
    assert_eq!(nodes(&s), before);

    // What is chosen moves without replacing them either.
    s.send(&TicketForm {
        order_type: "MARKET".into(),
        product: "NRML · Carry forward".into(),
        ..form
    });
    s.shows("₹181.10 at 10:20:29 IST");
    assert_eq!(nodes(&s), before);
}
