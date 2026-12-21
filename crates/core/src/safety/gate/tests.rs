//! Tests that need a context's private fields: a context rebuilt from the
//! fields the engine minted must verify here, and one with a signed field
//! edited must not (`tamper` in `tests/vectors/safety/gate.json`).
//!
//! The public behaviour is replayed in `tests/safety_gate_vectors.rs`.

use serde_json::Value as Json;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use super::*;

const VECTORS: &str = include_str!("../../../tests/vectors/safety/gate.json");

fn vectors() -> Json {
    serde_json::from_str(VECTORS).expect("vectors")
}

fn s(value: &Json) -> &str {
    value.as_str().unwrap_or_else(|| panic!("string: {value}"))
}

fn opt(value: &Json) -> Option<String> {
    value.as_str().map(str::to_owned)
}

fn bytes(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).expect("hex"))
        .collect()
}

fn instant(value: &Json) -> OffsetDateTime {
    OffsetDateTime::parse(s(value), &Rfc3339).expect("instant")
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

fn payload(json: &Json) -> Payload {
    let Value::Map(fields) = value(&json["fields"]) else {
        panic!("payload fields")
    };
    Payload::new(fields)
}

fn request(json: &Json) -> RequestIdentity {
    RequestIdentity {
        jti: s(&json["jti"]).to_owned(),
        actor_type: ActorType::from_code(s(&json["actor_type"])).expect("actor"),
        actor_id: s(&json["actor_id"]).to_owned(),
        mode: Mode::from_code(s(&json["mode"])).expect("mode"),
        intent_source: opt(&json["intent_source"]),
        external_nonce_hash: opt(&json["external_nonce_hash"]),
    }
}

/// The context the engine minted, rebuilt field for field.
fn python_context(json: &Json) -> SafetyContext {
    SafetyContext {
        gate_id: s(&json["gate_id"]).to_owned(),
        order_hash: s(&json["order_hash"]).to_owned(),
        mode: Mode::from_code(s(&json["mode"])).expect("mode"),
        user_jti: s(&json["user_jti"]).to_owned(),
        adapter_id: s(&json["adapter_id"]).to_owned(),
        account_id: s(&json["account_id"]).to_owned(),
        actor_type: ActorType::from_code(s(&json["actor_type"])).expect("actor"),
        intent_source: opt(&json["intent_source"]),
        external_nonce_hash: opt(&json["external_nonce_hash"]),
        failover_allowed_adapters: json["failover_allowed_adapters"]
            .as_array()
            .expect("failover")
            .iter()
            .map(|a| s(a).to_owned())
            .collect(),
        expires_at: instant(&json["expires_at"]),
        signature: bytes(s(&json["signature"])),
        backend_incarnation: s(&json["backend_incarnation"]).to_owned(),
    }
}

fn now(json: &Json) -> IstDateTime {
    IstDateTime::from_offset(instant(json))
}

#[test]
fn contexts_the_engine_minted_verify_here() {
    let file = vectors();
    let secret = GateSecret::new(&bytes(s(&file["secret"]))).expect("secret");
    let mut checked = 0;
    for case in file["mint"].as_array().expect("mint") {
        let Some(context) = case.get("context") else {
            continue;
        };
        if Mode::from_code(s(&case["request"]["mode"])).is_none() {
            continue; // explore: not a mode here (register: gate-two-modes)
        }
        let minted = python_context(context);
        assert_eq!(
            minted.signed_text(),
            s(&context["material"]),
            "{}",
            case["name"]
        );
        let account = case["account_id"].as_str().unwrap_or("default");
        let at = now(&case["now"]);
        let verified = minted.verify(
            &payload(&case["payload"]),
            &request(&case["request"]),
            s(&case["adapter_id"]),
            account,
            &secret,
            at,
        );
        // A context minted with a ttl of zero or less has expired on mint.
        let alive = case["ttl_seconds"].as_i64().is_none_or(|ttl| ttl > 0);
        // A nonce signed without a hash on the request never verifies.
        let nonce_unbound =
            case["external_nonce"].is_string() && case["request"]["external_nonce_hash"].is_null();
        assert_eq!(verified, alive && !nonce_unbound, "{}", case["name"]);
        checked += 1;
    }
    assert!(checked >= 20, "{checked}");
}

#[test]
fn an_edited_context_does_not_verify() {
    let file = vectors();
    let secret = GateSecret::new(&bytes(s(&file["secret"]))).expect("secret");
    let cases = file["tamper"].as_array().expect("tamper");
    assert_eq!(cases.len(), 15);
    for case in cases {
        let mut context = python_context(&case["context"]);
        let edit = case["edit"].as_object().expect("edit");
        for (field, new) in edit {
            match field.as_str() {
                "signature" => context.signature = bytes(s(new)),
                "gate_id" => context.gate_id = s(new).to_owned(),
                "order_hash" => context.order_hash = s(new).to_owned(),
                "mode" => context.mode = Mode::from_code(s(new)).expect("mode"),
                "user_jti" => context.user_jti = s(new).to_owned(),
                "adapter_id" => context.adapter_id = s(new).to_owned(),
                "account_id" => context.account_id = s(new).to_owned(),
                "actor_type" => {
                    context.actor_type = ActorType::from_code(s(new)).expect("actor");
                }
                "failover_allowed_adapters" => {
                    context.failover_allowed_adapters = new
                        .as_array()
                        .expect("list")
                        .iter()
                        .map(|a| s(a).to_owned())
                        .collect();
                }
                "expires_at" => context.expires_at = instant(new),
                "backend_incarnation" => context.backend_incarnation = s(new).to_owned(),
                other => panic!("unknown edit {other}"),
            }
        }
        let verified = context.verify(
            &payload(&case["payload"]),
            &request(&case["request"]),
            s(&case["adapter_id"]),
            s(&case["account_id"]),
            &secret,
            now(&case["now"]),
        );
        assert_eq!(verified, case["verified"] == true, "{}", case["name"]);
    }
}

#[test]
fn iso_text_matches_python() {
    let at = |text: &str| OffsetDateTime::parse(text, &Rfc3339).expect("instant");
    assert_eq!(
        iso_utc(at("2026-12-21T11:10:12.345678+05:30")),
        "2026-12-21T05:40:12.345678+00:00"
    );
    assert_eq!(
        iso_utc(at("2026-12-21T06:00:00Z")),
        "2026-12-21T06:00:00+00:00"
    );
    assert_eq!(
        iso_utc(at("2026-12-21T06:00:00.000010Z")),
        "2026-12-21T06:00:00.000010+00:00"
    );
    assert_eq!(
        to_micros(at("2026-12-21T06:00:00.123456789Z")),
        at("2026-12-21T06:00:00.123456Z")
    );
}

#[test]
fn gate_ids_are_python_token_urlsafe() {
    let mut bytes = [0_u8; GATE_ID_BYTES];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::try_from(index).expect("byte");
    }
    assert_eq!(gate_id(&bytes), "AAECAwQFBgcICQoLDA0ODxAR");
    assert_eq!(
        gate_id(&[0xFB, 0xFF, 0xBF].repeat(6).try_into().expect("18")),
        "-_-_-_-_-_-_-_-_-_-_-_-_"
    );
}

#[test]
fn the_secret_never_prints() {
    let secret = GateSecret::new(&[7; 40]).expect("secret");
    assert_eq!(format!("{secret:?}"), "GateSecret(..)");
    assert_eq!(
        GateSecret::new(&[7; 31]).map(|_| ()),
        Err(SecretTooShort { length: 31 })
    );
}

#[test]
fn signed_text_escapes_as_python() {
    let context = SafetyContext {
        gate_id: "g".into(),
        order_hash: "h".into(),
        mode: Mode::Live,
        user_jti: "j\"\\\n\u{1}\u{7f}é".into(),
        adapter_id: "dhan".into(),
        account_id: "default".into(),
        actor_type: ActorType::Human,
        intent_source: None,
        external_nonce_hash: Some("n".into()),
        failover_allowed_adapters: vec!["a".into(), "b".into()],
        expires_at: OffsetDateTime::parse("2026-12-21T06:00:00Z", &Rfc3339).expect("instant"),
        signature: Vec::new(),
        backend_incarnation: "i".into(),
    };
    assert_eq!(
        context.signed_text(),
        "[\"g\",\"h\",\"live\",\"j\\\"\\\\\\n\\u0001\u{7f}é\",\"dhan\",\"default\",\"human\",null,\"n\",[\"a\",\"b\"],\"2026-12-21T06:00:00+00:00\",\"i\"]"
    );
}
