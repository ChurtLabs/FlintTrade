//! Row 36: the decision model on an order's note, from the model's state to
//! the order's answer, and the state let go while it is asked.

mod support;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock, Weak, mpsc};
use std::time::Duration;

use flinttrade_core::safety::decision_model::{DigestCheck, ModelState, NoteLimit};
use flinttrade_engine::Engine;
use flinttrade_engine::decision::{DecisionHost, NoteModel, Standing};
use flinttrade_engine::live::{DECISION_MODEL_DOWN, DecisionModel, Proposal, Verdict};
use flinttrade_studio::decision::{
    Answer, DecisionAnswer, DecisionFailure, DecisionRequest, DownReason, OrderOnly,
};
use http::StatusCode;
use serde_json::{Value, json};
use support::*;

const MODEL: &str = "laya-english";
const NOTE: &str = "Breakout above the day's high on volume.";

/// A Studio that answers what the test sets.
struct Fake {
    standing: Option<Standing>,
    /// The probability of the answer that counts against the order, by
    /// question: rationale, tilt, side.
    against: Result<[f64; 3], DecisionFailure>,
    asked: Vec<DecisionRequest>,
}

#[derive(Clone)]
struct Studio(Arc<Mutex<Fake>>);

impl Studio {
    fn new() -> Self {
        Self(Arc::new(Mutex::new(Fake {
            standing: Some(ready()),
            against: Ok([0.1, 0.1, 0.1]),
            asked: Vec::new(),
        })))
    }

    fn set(&self, f: impl FnOnce(&mut Fake)) {
        f(&mut self.0.lock().expect("fake"));
    }

    fn asked(&self) -> Vec<DecisionRequest> {
        self.0.lock().expect("fake").asked.clone()
    }
}

fn ready() -> Standing {
    Standing {
        model: MODEL.to_owned(),
        state: ModelState::Ready,
        digest: DigestCheck::Unverifiable,
        note_limit: None,
        live_qualified: false,
    }
}

fn qualified() -> Standing {
    Standing {
        digest: DigestCheck::Verified {
            sha256: "ab".repeat(32),
        },
        note_limit: Some(NoteLimit::of_window(8_192)),
        live_qualified: true,
        ..ready()
    }
}

impl DecisionHost for Studio {
    fn standing(&self) -> Option<Standing> {
        self.0.lock().expect("fake").standing.clone()
    }

    fn decide(&self, asked: &DecisionRequest) -> Result<DecisionAnswer, DecisionFailure> {
        let mut fake = self.0.lock().expect("fake");
        fake.asked.push(asked.clone());
        let [rationale, tilt, side] = fake.against.clone()?;
        let choice = |a: f64| Answer::Choice {
            choice: if a >= 0.5 { "A" } else { "B" }.to_owned(),
            confidence: None,
            probabilities: BTreeMap::from([("A".to_owned(), a), ("B".to_owned(), 1.0 - a)]),
        };
        Ok(DecisionAnswer {
            model: asked.model.clone(),
            answers: BTreeMap::from([
                ("rationale".to_owned(), choice(1.0 - rationale)),
                ("tilt".to_owned(), choice(tilt)),
                ("side".to_owned(), choice(side)),
            ]),
            usage: Default::default(),
        })
    }
}

fn setup() -> (Engine, Shared, Studio) {
    let studio = Studio::new();
    let (engine, world) = engine_on(Some(Box::new(NoteModel::new(studio.clone()))));
    (engine, world, studio)
}

fn buy(quantity: i64, note: &str) -> Value {
    let mut body = limit_buy(quantity);
    body["note"] = json!(note);
    body
}

fn place(
    engine: &Engine,
    world: &Shared,
    bearer: &str,
    body: &Value,
) -> flinttrade_engine::Response {
    world.with(|w| w.monotonic += flinttrade_core::Decimal::ONE);
    engine.handle(&post(PLACE, Some(bearer), body))
}

#[test]
fn the_model_reads_only_the_side_and_the_note() {
    let (engine, world, studio) = setup();
    let answer = place(
        &engine,
        &world,
        &practice_token(),
        &buy(1, &format!("  {NOTE}\n")),
    );
    assert_eq!(answer.status, StatusCode::OK, "{:?}", answer.body);
    let asked = studio.asked();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].model, MODEL);
    assert_eq!(asked[0].state, format!("Order side: BUY\nNote:\n{NOTE}"));
    assert_eq!(
        asked[0].questions.keys().collect::<Vec<_>>(),
        ["rationale", "side", "tilt"]
    );
    let sent = serde_json::to_string(&asked[0]).expect("json");
    assert!(
        !sent.contains("RELIANCE") && !sent.contains("2500"),
        "{sent}"
    );
}

#[test]
fn a_rationale_is_read_before_a_note() {
    let (engine, world, studio) = setup();
    let mut body = buy(1, "second");
    body["rationale"] = json!("first");
    let _ = place(&engine, &world, &practice_token(), &body);
    assert!(studio.asked()[0].state.ends_with("\nfirst"));
}

#[test]
fn each_denial_names_its_reason_and_places_nothing() {
    let (engine, world, studio) = setup();
    for (against, reason) in [
        ([0.8, 0.1, 0.1], "no concrete reason in the note."),
        ([0.1, 0.8, 0.1], "note shows tilt or revenge."),
        ([0.1, 0.6, 0.9], "plan contradicts the order side."),
        ([0.9, 0.9, 0.9], "no concrete reason in the note."),
    ] {
        studio.set(|f| f.against = Ok(against));
        let answer = place(&engine, &world, &practice_token(), &buy(1, NOTE));
        assert_eq!(answer.status, StatusCode::FORBIDDEN);
        assert_eq!(answer.code(), "decision_model_denied");
        assert_eq!(
            answer.message(),
            format!("Not placed. Decision model denied this order: {reason}")
        );
        assert_eq!(answer.body["limits"]["max_quantity"], 100);
    }
    assert_eq!(book_orders(&engine), 0);
}

#[test]
fn an_uncertain_answer_or_an_empty_note_holds_practice_to_one_unit() {
    let (engine, world, studio) = setup();
    studio.set(|f| f.against = Ok([0.55, 0.1, 0.1]));
    for note in [NOTE, "", "   "] {
        let answer = place(&engine, &world, &practice_token(), &buy(5, note));
        assert_eq!(answer.status, StatusCode::CONFLICT, "{note:?}");
        assert_eq!(answer.code(), "decision_model_clamp");
        assert_eq!(
            answer.message(),
            "Not placed. Decision model allows up to 1."
        );
        assert_eq!(
            answer.body["reason"],
            "Decision model uncertain. Quantity held to the tighter limit."
        );
        assert_eq!(answer.body["applied_quantity"], 1);
    }
    assert_eq!(studio.asked().len(), 1, "an empty note is not asked about");
    let one = place(&engine, &world, &practice_token(), &buy(1, ""));
    assert_eq!(one.status, StatusCode::OK, "{:?}", one.body);
}

#[test]
fn the_model_admits_at_most_a_hundred_units() {
    let (engine, world, _studio) = setup();
    let answer = place(&engine, &world, &practice_token(), &buy(101, NOTE));
    assert_eq!(
        answer.message(),
        "Not placed. Decision model allows up to 100."
    );
}

#[test]
fn a_model_that_is_down_refuses_every_new_order_unasked() {
    let (engine, world, studio) = setup();
    let down = |answer: flinttrade_engine::Response| {
        assert_eq!(answer.status, StatusCode::FORBIDDEN);
        assert_eq!(answer.message(), DECISION_MODEL_DOWN);
        assert!(answer.body.get("limits").is_none());
    };
    studio.set(|f| f.standing = None);
    down(place(&engine, &world, &practice_token(), &buy(1, NOTE)));
    for state in [
        ModelState::StudioDown,
        ModelState::ApiOff,
        ModelState::KeyRefused,
        ModelState::NotReady,
        ModelState::StillLoading,
        ModelState::WrongModel,
        ModelState::GpuBusy,
        ModelState::Failed,
    ] {
        for bearer in [practice_token(), live_token()] {
            studio.set(|f| {
                f.standing = Some(Standing {
                    state,
                    ..qualified()
                })
            });
            // An empty note is no way past a model that is down.
            down(place(&engine, &world, &bearer, &buy(1, "")));
        }
    }
    studio.set(|f| {
        f.standing = Some(Standing {
            digest: DigestCheck::Mismatch,
            ..ready()
        });
    });
    down(place(&engine, &world, &practice_token(), &buy(1, NOTE)));
    assert!(studio.asked().is_empty());
}

#[test]
fn a_failed_decision_refuses_the_order_it_was_asked_for() {
    let (engine, world, studio) = setup();
    for (failure, words) in [
        (
            DecisionFailure::Down(DownReason::TimedOut),
            DECISION_MODEL_DOWN,
        ),
        (
            DecisionFailure::StillLoading { retry_after: 5 },
            DECISION_MODEL_DOWN,
        ),
        (
            DecisionFailure::Order(OrderOnly::NoteTooLong),
            "The note is too long to admit.",
        ),
        (
            DecisionFailure::Order(OrderOnly::Overloaded { retry_after: 1 }),
            "Not placed. Decision model is busy. Try again.",
        ),
        (
            DecisionFailure::Order(OrderOnly::Refused("no".to_owned())),
            "Not placed. Decision model couldn't read the note.",
        ),
    ] {
        studio.set(|f| f.against = Err(failure));
        let answer = place(&engine, &world, &practice_token(), &buy(1, NOTE));
        assert_eq!(answer.status, StatusCode::FORBIDDEN);
        assert_eq!(answer.message(), words);
    }
    studio.set(|f| f.against = Ok([f64::NAN, 0.1, 0.1]));
    let unreadable = place(&engine, &world, &practice_token(), &buy(1, NOTE));
    assert_eq!(unreadable.message(), DECISION_MODEL_DOWN);
    assert_eq!(book_orders(&engine), 0);
}

#[test]
fn a_note_over_the_limit_is_refused_unasked() {
    let (engine, world, studio) = setup();
    let long = "a".repeat(4_001);
    let answer = place(&engine, &world, &practice_token(), &buy(1, &long));
    assert_eq!(answer.message(), "The note is too long to admit.");
    studio.set(|f| {
        f.standing = Some(Standing {
            note_limit: Some(NoteLimit::of_window(170)),
            ..ready()
        });
    });
    let window = place(&engine, &world, &practice_token(), &buy(1, NOTE));
    assert_eq!(window.message(), "The note is too long to admit.");
    assert!(studio.asked().is_empty());
}

#[test]
fn live_needs_a_qualified_model_and_a_certain_answer() {
    let (engine, world, studio) = setup();
    let live = live_token();
    let unqualified = place(&engine, &world, &live, &buy(1, NOTE));
    assert_eq!(
        unqualified.message(),
        "Decision model not qualified for Live. Use Practice."
    );
    assert!(studio.asked().is_empty());

    studio.set(|f| {
        f.standing = Some(qualified());
        f.against = Ok([0.1, 0.6, 0.1]);
    });
    for note in [NOTE, ""] {
        let answer = place(&engine, &world, &live, &buy(1, note));
        assert_eq!(answer.code(), "decision_model_denied");
        assert_eq!(
            answer.message(),
            "Decision model uncertain. Live stays closed."
        );
    }
    studio.set(|f| f.against = Ok([0.1, 0.1, 0.1]));
    let admitted = place(&engine, &world, &live, &buy(1, NOTE));
    assert_eq!(admitted.code(), "live_path_locked");
}

/// A model that latches the kill switch from another thread while it is
/// being asked, then allows the order.
struct Slow {
    engine: Arc<OnceLock<Weak<Engine>>>,
    latched: Arc<Mutex<Option<bool>>>,
}

impl DecisionModel for Slow {
    fn admit(&self, proposal: &Proposal) -> Verdict {
        let engine = self.engine.get().and_then(Weak::upgrade).expect("engine");
        let (done, wait) = mpsc::channel();
        std::thread::spawn(move || {
            latch(&engine);
            let _ = done.send(());
        });
        *self.latched.lock().expect("latched") =
            Some(wait.recv_timeout(Duration::from_secs(5)).is_ok());
        Verdict {
            allow: true,
            reason: String::new(),
            max_quantity: None,
            applied_quantity: proposal.quantity,
        }
    }
}

#[test]
fn the_kill_switch_latches_while_the_model_is_asked_and_stops_that_order() {
    let cell = Arc::new(OnceLock::new());
    let latched = Arc::new(Mutex::new(None));
    let (engine, world) = engine_on(Some(Box::new(Slow {
        engine: Arc::clone(&cell),
        latched: Arc::clone(&latched),
    })));
    let engine = Arc::new(engine);
    cell.set(Arc::downgrade(&engine)).expect("once");
    let answer = place(&engine, &world, &live_token(), &buy(1, NOTE));
    assert_eq!(*latched.lock().expect("latched"), Some(true));
    assert_eq!(answer.status, StatusCode::FORBIDDEN);
    assert_eq!(answer.body["layer"], "L5_KILL", "{:?}", answer.body);
}
