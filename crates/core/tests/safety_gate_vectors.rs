//! Replays the golden vectors recorded from the engine's order gate
//! (`scripts/record_core_vectors/safety_gate.py`) against
//! `flinttrade_core::safety::gate`.
//!
//! The recorder fixed the engine's secret, clock and random gate bytes, so
//! a context minted here from the same inputs must equal the engine's field
//! for field: the gate id, the order hash, the expiry, the exact text that
//! was signed and the signature. Verification, the one-shot ledger, the
//! broker boundary and the live-order route's admission are replayed step
//! by step. Each refusal is worded here the way the Python worded it and
//! compared with the recorded sentence.
//!
//! The recorded `tamper` cases edit a context's own fields, which only the
//! module's unit tests can reach (`src/safety/gate/tests.rs`).

mod safety_words;

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::safety::gate::{
    ActorType, AdmissionRefusal, Boundary, BoundaryRefusal, GATE_ID_BYTES, GATED_WRITE_VERBS,
    GateCall, GateLedger, GateOptions, GateOrder, GateRefusal, GateSecret, Minting, Mode, Payload,
    RequestIdentity, SafetyContext, Value, admit_order, gate_broker_write, gate_order,
    verify_at_broker,
};
use flinttrade_core::safety::kill::KillSwitch;
use flinttrade_core::safety::{InputError, MarketContext, OrderCheckInputs, SafetyConfig, daily};
use flinttrade_core::session::Calendar;
use safety_words::{py_str_repr, reason_text};
use serde_json::Value as Json;
use time::format_description::well_known::Rfc3339;
use time::{Duration, OffsetDateTime};

fn load() -> Json {
    serde_json::from_str(include_str!("vectors/safety/gate.json")).expect("vectors")
}

fn s(value: &Json) -> &str {
    value.as_str().unwrap_or_else(|| panic!("string: {value}"))
}

fn opt(value: &Json) -> Option<String> {
    value.as_str().map(str::to_owned)
}

fn list<'a>(value: &'a Json, key: &str) -> &'a Vec<Json> {
    value[key]
        .as_array()
        .unwrap_or_else(|| panic!("list {key}"))
}

fn bytes(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).expect("hex"))
        .collect()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn instant(value: &Json) -> IstDateTime {
    IstDateTime::from_offset(OffsetDateTime::parse(s(value), &Rfc3339).expect("instant"))
}

fn value(json: &Json) -> Value {
    match json {
        Json::Null => Value::Null,
        Json::Bool(flag) => Value::Bool(*flag),
        Json::Number(number) => Value::Int(i128::from(number.as_i64().expect("whole number"))),
        Json::String(text) => Value::Text(text.clone()),
        Json::Array(items) => Value::List(items.iter().map(value).collect()),
        Json::Object(fields) => Value::Map(
            fields
                .iter()
                .map(|(key, item)| (key.clone(), value(item)))
                .collect(),
        ),
    }
}

fn map_payload(fields: &Json) -> Payload {
    let Value::Map(fields) = value(fields) else {
        panic!("payload fields")
    };
    Payload::new(fields)
}

fn text_of(fields: &Json, key: &str) -> String {
    s(&fields[key]).to_owned()
}

/// An `Order` model's recorded fields as a [`GateOrder`].
fn gate_order_of(fields: &Json) -> GateOrder {
    let mut order = GateOrder::new(text_of(fields, "symbol"), text_of(fields, "action"));
    order.exchange = text_of(fields, "exchange");
    order.product = text_of(fields, "product");
    order.pricetype = text_of(fields, "pricetype");
    order.quantity = text_of(fields, "quantity");
    order.price = text_of(fields, "price");
    order.trigger_price = text_of(fields, "trigger_price");
    order.disclosed_quantity = text_of(fields, "disclosed_quantity");
    order.strategy = text_of(fields, "strategy");
    order.admission_note = text_of(fields, "admission_note");
    order.variety = text_of(fields, "variety");
    order.validity = opt(&fields["validity"]);
    order.amo_time = opt(&fields["amo_time"]);
    order.market_protection = fields["market_protection"].as_bool();
    order.target_price = text_of(fields, "target_price");
    order.stop_loss_price = text_of(fields, "stop_loss_price");
    order.trailing_jump = text_of(fields, "trailing_jump");
    order.iceberg_legs = text_of(fields, "iceberg_legs");
    order.price1 = opt(&fields["price1"]);
    order.trigger_price1 = opt(&fields["trigger_price1"]);
    order.quantity1 = opt(&fields["quantity1"]);
    order.entry_trigger_type = opt(&fields["entry_trigger_type"]);
    order.stop_loss_trigger_type = opt(&fields["stop_loss_trigger_type"]);
    order.target_trigger_type = opt(&fields["target_trigger_type"]);
    order.exit_only = fields["exit_only"].as_bool().expect("exit_only");
    order
}

/// A recorded payload: an `Order` model through [`GateOrder`], whose own
/// payload must equal the plain mapping of its fields, or a plain mapping.
fn payload(json: &Json) -> Payload {
    let mapped = map_payload(&json["fields"]);
    if s(&json["kind"]) == "order" {
        let order = gate_order_of(&json["fields"]);
        assert_eq!(order.payload(), mapped, "GateOrder fields");
        return order.payload();
    }
    mapped
}

/// The recorded request; `None` for a mode FlintTrade does not have.
fn request(json: &Json) -> Option<RequestIdentity> {
    Some(RequestIdentity {
        jti: s(&json["jti"]).to_owned(),
        actor_type: ActorType::from_code(s(&json["actor_type"])).expect("actor"),
        actor_id: s(&json["actor_id"]).to_owned(),
        mode: Mode::from_code(s(&json["mode"]))?,
        intent_source: opt(&json["intent_source"]),
        external_nonce_hash: opt(&json["external_nonce_hash"]),
    })
}

fn gate_bytes(json: &Json) -> [u8; GATE_ID_BYTES] {
    bytes(s(json)).try_into().expect("18 gate bytes")
}

fn options(case: &Json) -> GateOptions {
    let mut options = GateOptions::default();
    if let Some(account) = case["account_id"].as_str() {
        options.account_id = account.to_owned();
    }
    options.actor_type = case["actor_type"]
        .as_str()
        .map(|code| ActorType::from_code(code).expect("actor"));
    options.intent_source = opt(&case["intent_source"]);
    options.external_nonce = opt(&case["external_nonce"]);
    options.failover_allowed_adapters = case["failover_allowed_adapters"]
        .as_array()
        .map(|adapters| adapters.iter().map(|a| s(a).to_owned()).collect())
        .unwrap_or_default();
    if let Some(ttl) = case["ttl_seconds"].as_i64() {
        options.ttl_seconds = ttl;
    }
    options
}

/// Mints as the recorded case did.
fn mint(case: &Json, secret: &GateSecret) -> Option<Result<SafetyContext, GateRefusal>> {
    let request = request(&case["request"])?;
    let minting = Minting {
        secret,
        backend_incarnation: case["backend_incarnation"].as_str(),
        gate_bytes: gate_bytes(&case["gate_bytes"]),
        now: instant(&case["now"]),
    };
    let payload = payload(&case["payload"]);
    let adapter = s(&case["adapter_id"]);
    Some(match case["verb"].as_str() {
        Some(verb) => {
            gate_broker_write(verb, &payload, &request, adapter, &options(case), &minting)
        }
        None => gate_order(&payload, &request, adapter, &options(case), &minting),
    })
}

fn py_repr(text: &str) -> String {
    py_str_repr(text)
}

fn py_value_repr(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => "None".into(),
        Some(Value::Text(text)) => py_repr(text),
        Some(Value::Int(number)) => number.to_string(),
        Some(Value::Bool(true)) => "True".into(),
        Some(Value::Bool(false)) => "False".into(),
        Some(other) => panic!("no repr recorded for {other:?}"),
    }
}

/// The engine's sentence for a gate refusal.
fn gate_message(refusal: &GateRefusal) -> String {
    match refusal {
        GateRefusal::BackendLeaseUnavailable => "backend_lease_unavailable".into(),
        GateRefusal::ActorTypeMismatch { given, carried } => format!(
            "gate_order: actor_type_mismatch — caller passed {} but request_ctx carries {}",
            py_repr(given.code()),
            py_repr(carried.code())
        ),
        GateRefusal::IntentSourceMismatch { given, carried } => format!(
            "gate_order: intent_source_mismatch — caller passed {} but request_ctx carries {}",
            py_repr(given),
            carried.as_deref().map_or_else(|| "None".into(), py_repr)
        ),
        GateRefusal::ExternalNonceMismatch => "gate_order: external_nonce_mismatch — \
            sha256(external_nonce) does not match request_ctx.external_nonce_hash \
            (payload-replay vector)"
            .into(),
        GateRefusal::UnknownWriteVerb { verb } => {
            format!(
                "gate_broker_write: unknown gated write verb {}",
                py_repr(verb)
            )
        }
        GateRefusal::WriteVerbMismatch { op, verb } => format!(
            "gate_broker_write: payload _op {} does not match verb {} — the verb \
             discriminator must be inside the signed payload",
            py_value_repr(op.as_ref()),
            py_repr(verb)
        ),
        GateRefusal::ExpiryOutOfRange => panic!("not recorded"),
    }
}

/// The router's sentence for a boundary refusal.
fn boundary_message(refusal: BoundaryRefusal) -> &'static str {
    match refusal {
        BoundaryRefusal::BackendLeaseUnavailable => "backend_lease_unavailable",
        BoundaryRefusal::BackendIncarnationMismatch => "SafetyContext backend incarnation mismatch",
        BoundaryRefusal::VerificationFailed => "SafetyContext verification failed",
        BoundaryRefusal::GateAlreadyConsumed => "SafetyContext gate was already consumed",
    }
}

fn assert_context(context: &SafetyContext, recorded: &Json, name: &str) {
    assert_eq!(
        context.gate_id(),
        s(&recorded["gate_id"]),
        "{name}: gate id"
    );
    assert_eq!(
        context.order_hash(),
        s(&recorded["order_hash"]),
        "{name}: hash"
    );
    assert_eq!(context.mode().code(), s(&recorded["mode"]), "{name}: mode");
    assert_eq!(context.adapter_id(), s(&recorded["adapter_id"]), "{name}");
    assert_eq!(context.account_id(), s(&recorded["account_id"]), "{name}");
    assert_eq!(
        context.backend_incarnation(),
        s(&recorded["backend_incarnation"]),
        "{name}"
    );
    assert_eq!(
        context.expires_at().as_offset(),
        instant(&recorded["expires_at"]).as_offset(),
        "{name}: expiry"
    );
    assert_eq!(
        context.signed_text(),
        s(&recorded["material"]),
        "{name}: signed text"
    );
    assert_eq!(
        hex(context.signature()),
        s(&recorded["signature"]),
        "{name}: signature"
    );
}

#[test]
fn the_write_verbs_are_the_engines() {
    let file = load();
    let recorded: Vec<&str> = list(&file, "gated_write_verbs").iter().map(s).collect();
    assert_eq!(GATED_WRITE_VERBS.to_vec(), recorded);
}

#[test]
fn secret_vectors() {
    let file = load();
    for case in list(&file, "secrets") {
        let length = usize::try_from(case["length"].as_u64().expect("length")).expect("length");
        let result = GateSecret::new(&vec![0; length]);
        assert_eq!(result.is_ok(), case["accepted"] == true, "{}", case["name"]);
        if let Err(error) = result {
            assert_eq!(error.length, length);
            assert_eq!(
                s(&case["raised"]["message"]),
                "safety_gate_secret must be >= 32 random bytes"
            );
        }
    }
}

#[test]
fn canonical_vectors() {
    let file = load();
    let cases = list(&file, "canonical");
    assert_eq!(cases.len(), 11);
    for case in cases {
        let name = s(&case["name"]);
        let payload = payload(&case["payload"]);
        assert_eq!(payload.canonical_json(), s(&case["canonical"]), "{name}");
        assert_eq!(payload.order_hash(), s(&case["order_hash"]), "{name}");
    }
}

#[test]
fn mint_vectors() {
    let file = load();
    let secret = GateSecret::new(&bytes(s(&file["secret"]))).expect("secret");
    let cases = list(&file, "mint");
    let mut skipped = 0;
    for case in cases {
        let name = s(&case["name"]);
        let Some(result) = mint(case, &secret) else {
            // explore: the engine mints for it; FlintTrade has no such mode.
            assert_eq!(s(&case["request"]["mode"]), "explore", "{name}");
            assert!(case.get("context").is_some(), "{name}");
            skipped += 1;
            continue;
        };
        match (result, case.get("context"), case.get("raised")) {
            (Ok(context), Some(recorded), None) => assert_context(&context, recorded, name),
            (Err(refusal), None, Some(raised)) => {
                assert_eq!(s(&raised["raises"]), "SafetyBypassError", "{name}");
                assert_eq!(gate_message(&refusal), s(&raised["message"]), "{name}");
            }
            (result, _, _) => panic!("{name}: {result:?} against {case}"),
        }
    }
    assert_eq!((cases.len(), skipped), (36, 1));
}

#[test]
fn verify_vectors() {
    let file = load();
    let secret = GateSecret::new(&bytes(s(&file["secret"]))).expect("secret");
    let rotated = GateSecret::new(&bytes(s(&file["rotated_secret"]))).expect("secret");
    let cases = list(&file, "verify");
    let mut checked = 0;
    for case in cases {
        let name = s(&case["name"]);
        let context = mint(&case["mint"], &secret)
            .expect("a mode")
            .unwrap_or_else(|refusal| panic!("{name}: {refusal:?}"));
        let Some(request) = request(&case["request"]) else {
            continue;
        };
        let key = if case["rotated_secret"] == true {
            &rotated
        } else {
            &secret
        };
        let verified = context.verify(
            &payload(&case["payload"]),
            &request,
            s(&case["adapter_id"]),
            s(&case["account_id"]),
            key,
            instant(&case["now"]),
        );
        assert_eq!(verified, case["verified"] == true, "{name}");
        checked += 1;
    }
    assert_eq!((cases.len(), checked), (96, 96));
}

fn decimal_seconds(value: &Json) -> Decimal {
    value.to_string().parse().expect("seconds")
}

fn wall_clock(seconds: &Json) -> IstDateTime {
    let nanos = decimal_seconds(seconds) * Decimal::from(1_000_000_000);
    let nanos = i128::try_from(nanos.trunc()).expect("nanos");
    IstDateTime::from_offset(OffsetDateTime::from_unix_timestamp_nanos(nanos).expect("instant"))
}

fn ttl(value: &Json) -> Duration {
    if value.is_null() {
        return flinttrade_core::safety::gate::DEFAULT_MARKER_TTL;
    }
    let millis = decimal_seconds(value) * Decimal::from(1000);
    Duration::milliseconds(i64::try_from(millis.trunc()).expect("millis"))
}

#[test]
fn ledger_vectors() {
    let file = load();
    let cases = list(&file, "ledger");
    let mut steps = 0;
    for case in cases {
        let name = s(&case["name"]);
        let mut ledger = GateLedger::new();
        for step in list(case, "steps") {
            let consumed = ledger.consume(
                s(&step["gate_id"]),
                wall_clock(&step["now"]),
                ttl(&step["ttl"]),
            );
            assert_eq!(consumed, step["consumed"] == true, "{name}: {step}");
            steps += 1;
        }
        if let Some(held) = case["held_after"].as_u64() {
            assert_eq!(ledger.len() as u64, held, "{name}: markers held");
        }
    }
    assert_eq!((cases.len(), steps), (8, 327));
}

#[test]
fn boundary_vectors() {
    let file = load();
    let secret = GateSecret::new(&bytes(s(&file["secret"]))).expect("secret");
    let cases = list(&file, "boundary");
    for case in cases {
        let name = s(&case["name"]);
        let mut ledger = GateLedger::new();
        for step in list(case, "steps") {
            let context = mint(&step["mint"], &secret)
                .expect("a mode")
                .expect("minted");
            let boundary = Boundary {
                secret: &secret,
                backend_incarnation: case["router_incarnation"].as_str(),
                now: instant(&step["now"]),
            };
            let payload = payload(&step["payload"]);
            let result = verify_at_broker(
                context,
                payload.clone(),
                &request(&step["request"]).expect("a mode"),
                s(&step["adapter_id"]),
                s(&step["account_id"]),
                &boundary,
                &mut ledger,
            );
            let recorded = &step["result"];
            match result {
                Ok(gated) => {
                    assert_eq!(recorded["passed"], true, "{name}");
                    assert_eq!(gated.payload(), &payload);
                    assert_eq!(gated.adapter_id(), s(&step["adapter_id"]));
                    assert_eq!(gated.account_id(), s(&step["account_id"]));
                }
                Err(refusal) => {
                    assert_eq!(s(&recorded["raises"]), "SafetyBypassError", "{name}");
                    assert_eq!(boundary_message(refusal), s(&recorded["message"]), "{name}");
                }
            }
        }
        // The engine revokes the router when its own lease is gone; the
        // Rust caller does on `BackendLeaseUnavailable`.
        assert_eq!(
            case["revoked"] == true,
            case["router_incarnation"].is_null(),
            "{name}"
        );
    }
    assert_eq!(cases.len(), 6);
}

fn money(value: &Json) -> Decimal {
    value.to_string().parse().expect("money")
}

/// The route's sentence for a malformed order.
fn invalid_message(_error: InputError, quantity: &str) -> &'static str {
    // The route says the quantity is invalid when Python's float() cannot
    // read it or reads it as other than a whole number; otherwise it says
    // the order is.
    let whole = quantity
        .trim()
        .parse::<f64>()
        .is_ok_and(|q| q.is_finite() && q.fract() == 0.0);
    if whole {
        "Order validation failed"
    } else {
        "Invalid order quantity"
    }
}

#[test]
fn admit_vectors() {
    let file = load();
    let secret = GateSecret::new(&bytes(s(&file["secret"]))).expect("secret");
    let config = SafetyConfig::default();
    let calendar = Calendar::default();
    let cases = list(&file, "admit");
    for case in cases {
        let name = s(&case["name"]);
        let mut switch = KillSwitch::new();
        if let Some(reason) = case["kill"].as_str() {
            switch.activate(reason);
        }
        let state = &case["state"];
        let inputs = OrderCheckInputs {
            price_guard: flinttrade_core::safety::order::PriceGuard::EitherSide,
            selector: "dhan:main",
            ltp: Some(money(&state["ltp"])),
            positions: &[],
            waiting: 0,
            used_margin: money(&state["used_margin"]),
            total_balance: money(&state["total_balance"]),
            net_delta: state["net_delta"].as_f64().expect("delta"),
            net_vega: state["net_vega"].as_f64().expect("vega"),
            daily_pnl: Some(money(&state["daily_pnl"])),
            starting_capital: Some(money(&state["starting_capital"])),
            daily_state: daily::StoredState::Missing,
            daily_latch_faulted: false,
            market: MarketContext {
                calendar: &calendar,
                at: instant(&case["at"]),
                expiry_calendar: None,
                risk_increasing: true,
            },
        };
        let order = gate_order_of(&case["order"]);
        let request = request(&case["request"]).expect("a mode");
        let options = options(case);
        let gate = GateCall {
            request: &request,
            adapter_id: s(&case["adapter_id"]),
            options: &options,
            minting: Minting {
                secret: &secret,
                backend_incarnation: case["backend_incarnation"].as_str(),
                gate_bytes: gate_bytes(&case["gate_bytes"]),
                now: instant(&case["now"]),
            },
        };
        let admission = admit_order(&config, &switch, &order, &inputs, &gate);
        let recorded = &case["outcome"];
        match admission.outcome {
            Ok(context) => assert_context(&context, &recorded["context"], name),
            Err(AdmissionRefusal::Blocked(refusal)) => {
                let blocked = &recorded["blocked"];
                assert_eq!(refusal.layer().code(), s(&blocked["layer"]), "{name}");
                assert_eq!(reason_text(&refusal), s(&blocked["reason"]), "{name}");
                assert_eq!(
                    format!(
                        "Order blocked by safety system [{}]: {}",
                        refusal.layer().code(),
                        reason_text(&refusal)
                    ),
                    s(&blocked["message"]),
                    "{name}"
                );
            }
            Err(AdmissionRefusal::Invalid(error)) => {
                assert_eq!(
                    invalid_message(error, &order.quantity),
                    s(&recorded["invalid"]["message"]),
                    "{name}"
                );
            }
            Err(AdmissionRefusal::Gate(refusal)) => {
                assert_eq!(
                    gate_message(&refusal),
                    s(&recorded["raised"]["message"]),
                    "{name}"
                );
            }
        }
    }
    assert_eq!(cases.len(), 13);
}

#[test]
fn a_spent_context_cannot_be_used_twice() {
    // Two contexts with the same gate bytes share a gate id; the ledger
    // refuses the second even though each verifies.
    let secret = GateSecret::new(&[9; 32]).expect("secret");
    let request = RequestIdentity {
        jti: "jti".into(),
        actor_type: ActorType::Human,
        actor_id: "owner".into(),
        mode: Mode::Live,
        intent_source: None,
        external_nonce_hash: None,
    };
    let now = instant(&Json::String("2026-12-21T11:00:00+05:30".into()));
    let minting = Minting {
        secret: &secret,
        backend_incarnation: Some("inc"),
        gate_bytes: [1; GATE_ID_BYTES],
        now,
    };
    let order = GateOrder::new("SBIN", "BUY").payload();
    let options = GateOptions::default();
    let boundary = Boundary {
        secret: &secret,
        backend_incarnation: Some("inc"),
        now,
    };
    let mut ledger = GateLedger::new();
    let first = gate_order(&order, &request, "dhan", &options, &minting).expect("minted");
    let second = gate_order(&order, &request, "dhan", &options, &minting).expect("minted");
    let gated = verify_at_broker(
        first,
        order.clone(),
        &request,
        "dhan",
        "default",
        &boundary,
        &mut ledger,
    );
    assert!(gated.is_ok());
    let replay = verify_at_broker(
        second,
        order,
        &request,
        "dhan",
        "default",
        &boundary,
        &mut ledger,
    );
    assert_eq!(replay.err(), Some(BoundaryRefusal::GateAlreadyConsumed));
    assert_eq!(ledger.len(), 1);
}
