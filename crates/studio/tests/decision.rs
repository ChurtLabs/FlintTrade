//! Contract tests for the Decision API (`/v1/systemone`), its settings and
//! the order path's inference-only key, against fixtures written by hand
//! from Unsloth's source at `decision::SOURCE_COMMIT` (see
//! `fixtures/README.md`).

use std::collections::BTreeMap;

use flinttrade_studio::address::StudioAddress;
use flinttrade_studio::api::{Account, ApiKeyCreate, ChatRequest, KeyAccess};
use flinttrade_studio::client::{
    AnswerError, BuildRefused, Client, Method, Route, read, read_created_key,
};
use flinttrade_studio::decision::{
    Answer, Backend, DecisionAnswer, DecisionFailure, DecisionRequest, DecisionSettings,
    DecisionSettingsUpdate, Device, DownReason, ModelKind, OrderOnly, Question, Readiness,
    RemoteDecisionModel, RequestRefused, Resolved, read_decision,
};
use flinttrade_studio::key::{Access, ApiKey};
use serde_json::{Value, json};

fn fixture(name: &str) -> Vec<u8> {
    let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn client() -> Client {
    Client::new(StudioAddress::parse("http://127.0.0.1:8888").unwrap())
}

fn full_key() -> ApiKey {
    ApiKey::new("sk-unsloth-fullkey01".to_owned(), Access::Full).unwrap()
}

fn header<'a>(headers: &'a [(&'static str, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, v)| v.as_str())
}

fn body(json: &Option<Vec<u8>>) -> Value {
    serde_json::from_slice(json.as_deref().unwrap()).unwrap()
}

const PINNED: &str = "laya-ft:flinttrade-laya-55cf4c4e";

fn ab(instructions: &str) -> Question {
    Question::Choice {
        instructions: instructions.to_owned(),
        criteria: BTreeMap::from([
            ("A".to_owned(), "No".to_owned()),
            ("B".to_owned(), "Yes".to_owned()),
        ]),
    }
}

/// FlintTrade's three A/B questions about an order's note.
fn order_questions(model: &str) -> DecisionRequest {
    DecisionRequest {
        model: model.to_owned(),
        state: "Order side: BUY\nNote:\nBreakout above the day's high on volume.".to_owned(),
        questions: BTreeMap::from([
            ("reason".to_owned(), ab("Does the note state a reason?")),
            ("tilt".to_owned(), ab("Does the note show tilt or revenge?")),
            (
                "contradiction".to_owned(),
                ab("Does the stated plan contradict the order side?"),
            ),
        ]),
    }
}

/// The order path's key, as Studio makes it.
fn decision_key() -> flinttrade_studio::key::DecisionKey {
    read_created_key(200, &fixture("key_created.json")).unwrap()
}

#[test]
fn the_order_key_is_made_inference_only_with_the_full_key() {
    let create = ApiKeyCreate::for_orders();
    let request = client().create_key(&full_key(), &create).unwrap();
    assert_eq!(request.method, Method::Post);
    assert_eq!(request.url, "http://127.0.0.1:8888/api/auth/api-keys");
    assert_eq!(
        body(&request.body),
        json!({"name": "FlintTrade orders", "expires_in_days": null, "access": "inference"})
    );
    // The Assistant's role cannot make keys.
    let assistant = full_key().for_access(Access::Inference);
    assert_eq!(
        client().create_key(&assistant, &create),
        Err(BuildRefused::KeyTooNarrow {
            route: Route::KeyCreate
        })
    );
    // FlintTrade never makes a full key, nor one under Studio's reserved
    // name or with an expiry Studio refuses.
    for bad in [
        ApiKeyCreate {
            access: KeyAccess::Full,
            ..ApiKeyCreate::for_orders()
        },
        ApiKeyCreate {
            name: "Coding agents (unsloth start)".to_owned(),
            ..ApiKeyCreate::for_orders()
        },
        ApiKeyCreate {
            expires_in_days: Some(0),
            ..ApiKeyCreate::for_orders()
        },
    ] {
        assert_eq!(
            client().create_key(&full_key(), &bad),
            Err(BuildRefused::BadKey),
            "{bad:?}"
        );
    }

    let key = decision_key();
    assert_eq!(key.id(), "41");
    assert_eq!(key.expires_at(), None);
    assert!(!format!("{key:?}").contains("0123456789abcdef"));
    // A key Studio made full is never taken for the order path.
    assert!(matches!(
        read_created_key(200, &fixture("key_created_full.json")),
        Err(AnswerError::Unreadable(_))
    ));
    let created: flinttrade_studio::api::CreatedKey =
        read(200, &fixture("key_created.json")).unwrap();
    assert_eq!(created.info().access, KeyAccess::Inference);
    assert!(!format!("{created:?}").contains("0123456789abcdef"));
}

#[test]
fn the_account_tells_the_two_kinds_of_key_apart() {
    let request = client().account(&full_key()).unwrap();
    assert_eq!(request.url, "http://127.0.0.1:8888/api/auth/account");
    let account: Account = read(200, &fixture("account.json")).unwrap();
    assert!(account.is_owner());
    assert!(account.via_api_key);
    assert_eq!(
        read::<Account>(403, &fixture("account_inference_key.json")),
        Err(AnswerError::Forbidden)
    );
}

#[test]
fn a_decision_names_the_exact_model_and_goes_with_the_order_key() {
    let asked = order_questions(PINNED);
    let request = client().decide(&decision_key(), &asked).unwrap();
    assert_eq!(request.method, Method::Post);
    assert_eq!(request.url, "http://127.0.0.1:8888/v1/systemone");
    assert_eq!(
        header(&request.headers, "Authorization"),
        Some("Bearer sk-unsloth-0123456789abcdef0123456789abcdef")
    );
    let sent = body(&request.body);
    assert_eq!(sent["model"], json!(PINNED));
    assert_eq!(
        sent["questions"]["tilt"],
        json!({"type": "choice", "instructions": "Does the note show tilt or revenge?",
               "criteria": {"A": "No", "B": "Yes"}})
    );
    // `default` and the other aliases follow whatever Studio has
    // configured; they are never sent.
    for alias in ["default", "laya", "jev-latest"] {
        assert_eq!(
            client().decide(&decision_key(), &order_questions(alias)),
            Err(BuildRefused::BadDecision(RequestRefused::AliasModel))
        );
    }
}

#[test]
fn an_answer_is_read_and_its_model_checked() {
    let asked = order_questions(PINNED);
    let answer: DecisionAnswer =
        read_decision(&asked, 200, None, &fixture("decision_answer.json")).unwrap();
    let Some(Answer::Choice { probabilities, .. }) = answer.answers.get("tilt") else {
        panic!("tilt");
    };
    assert_eq!(probabilities.get("B"), Some(&0.96));
    assert_eq!(answer.usage.input_tokens, 172);

    // Another model answered: down, on every decision.
    assert_eq!(
        read_decision(
            &asked,
            200,
            None,
            &fixture("decision_answer_other_model.json")
        ),
        Err(DecisionFailure::Down(DownReason::WrongModel {
            asked: PINNED.to_owned(),
            answered: "laya-multilingual".to_owned(),
        }))
    );
    // A question left unanswered, or an answer of another type, is
    // unreadable: down.
    let mut more = order_questions(PINNED);
    more.questions
        .insert("size".to_owned(), ab("Is the size larger than usual?"));
    assert_eq!(
        read_decision(&more, 200, None, &fixture("decision_answer.json")),
        Err(DecisionFailure::Down(DownReason::Unreadable))
    );
    assert_eq!(
        read_decision(&asked, 200, None, b"{\"model\":\"x\"}"),
        Err(DecisionFailure::Down(DownReason::Unreadable))
    );
}

#[test]
fn every_kind_of_answer_reads_and_an_unknown_kind_does_not_break_the_rest() {
    let answer: DecisionAnswer =
        serde_json::from_slice(&fixture("decision_answer_kinds.json")).unwrap();
    assert_eq!(answer.answers["plan"], Answer::Noul { noul: 0.8123 });
    let Answer::Score { score, legend, .. } = &answer.answers["risk"] else {
        panic!("risk");
    };
    assert!((score - 1.0).abs() < f64::EPSILON);
    assert_eq!(legend["2"], "high");
    assert_eq!(answer.answers["future"], Answer::Unknown);
    let asked = DecisionRequest {
        model: "laya-typed-decisions".to_owned(),
        state: "x".to_owned(),
        questions: BTreeMap::from([
            (
                "plan".to_owned(),
                Question::Noul {
                    instructions: "Is there a plan?".to_owned(),
                },
            ),
            (
                "risk".to_owned(),
                Question::Score {
                    instructions: "How risky?".to_owned(),
                    criteria: vec!["low".to_owned(), "medium".to_owned(), "high".to_owned()],
                },
            ),
        ]),
    };
    assert!(read_decision(&asked, 200, None, &fixture("decision_answer_kinds.json")).is_ok());
}

#[test]
fn refusals_follow_studios_error_table() {
    let asked = order_questions(PINNED);
    let read = |status, retry, name: &str| read_decision(&asked, status, retry, &fixture(name));
    // A note too long for the model's window refuses this order only.
    let too_long = read(422, None, "decision_too_long.json").unwrap_err();
    assert_eq!(too_long, DecisionFailure::Order(OrderOnly::NoteTooLong));
    assert!(too_long.is_order_only());
    // Another 422 refuses this order only too, with Studio's words.
    let Err(DecisionFailure::Order(OrderOnly::Refused(detail))) =
        read(422, None, "decision_question_too_long.json")
    else {
        panic!("not an order-only refusal");
    };
    assert!(detail.contains("Question is longer"), "{detail}");
    // A field Studio does not take is a 400 at the pin, and FlintTrade never
    // sends one: the model is down until the request is fixed.
    assert!(matches!(
        read(400, None, "decision_unknown_field.json"),
        Err(DecisionFailure::Down(_))
    ));
    // Too many waiting: this order only.
    assert_eq!(
        read(529, Some(1), "decision_overloaded.json"),
        Err(DecisionFailure::Order(OrderOnly::Overloaded {
            retry_after: 1
        }))
    );
    // Loading: retried in the background.
    assert_eq!(
        read(503, Some(5), "decision_loading.json"),
        Err(DecisionFailure::StillLoading { retry_after: 5 })
    );
    // Everything else is down.
    let Err(DecisionFailure::Down(DownReason::LoadFailed(why))) =
        read(503, None, "decision_unavailable.json")
    else {
        panic!("not a failed load");
    };
    assert!(why.contains("PyTorch"), "{why}");
    assert_eq!(
        read(404, None, "decision_off.json"),
        Err(DecisionFailure::Down(DownReason::ApiOff))
    );
    assert!(matches!(
        read(400, None, "decision_unknown_model.json"),
        Err(DecisionFailure::Down(DownReason::UnknownModel(_)))
    ));
    assert_eq!(
        read(409, None, "decision_gpu_busy.json"),
        Err(DecisionFailure::Down(DownReason::GpuBusy))
    );
    assert_eq!(
        read_decision(&asked, 503, Some(30), b"{\"detail\":\"busy\"}"),
        Err(DecisionFailure::Down(DownReason::GpuBusy))
    );
    assert_eq!(
        read_decision(
            &asked,
            401,
            None,
            b"{\"detail\":\"Invalid or expired API key\"}"
        ),
        Err(DecisionFailure::Down(DownReason::KeyRefused))
    );
    assert_eq!(
        read_decision(&asked, 403, None, b"{}"),
        Err(DecisionFailure::Down(DownReason::Forbidden))
    );
    assert_eq!(
        read_decision(&asked, 500, None, b"oops"),
        Err(DecisionFailure::Down(DownReason::Failed(500)))
    );
}

#[test]
fn the_settings_list_every_model_and_say_whether_it_is_ready() {
    let request = client().decision_settings(&full_key()).unwrap();
    assert_eq!(request.method, Method::Get);
    assert_eq!(request.url, "http://127.0.0.1:8888/api/settings/systemone");
    // Studio refuses an inference-only key on the settings: the client
    // never builds that request with the Assistant's role either.
    assert_eq!(
        client().decision_settings(&full_key().for_access(Access::Inference)),
        Err(BuildRefused::KeyTooNarrow {
            route: Route::DecisionSettings
        })
    );

    let settings: DecisionSettings = read(200, &fixture("decision_settings.json")).unwrap();
    assert_eq!(settings.models.len(), 11);
    let names: Vec<&str> = settings.models.iter().map(|m| m.name.as_str()).collect();
    assert!(
        names.contains(&"laya-ft:journal-notes-dec"),
        "own fine-tunes are listed"
    );
    assert_eq!(
        settings.find("remote:future").map(|m| m.kind),
        Some(ModelKind::Unknown)
    );
    assert_eq!(
        settings.find(PINNED).map(|m| m.kind),
        Some(ModelKind::FineTune)
    );
    let apple = settings.find("clef-omni").unwrap();
    assert!(!apple.available);
    assert_eq!(
        apple.unavailable_reason.as_deref(),
        Some("Needs Apple Silicon")
    );
    assert_eq!(settings.effective_backend, Some(Backend::Pytorch));
    assert_eq!(settings.readiness(PINNED, Device::Cpu), Readiness::Loaded);
    assert_eq!(
        settings.readiness(PINNED, Device::Gpu),
        Readiness::OtherDevice
    );
    assert_eq!(
        settings.readiness("laya-english", Device::Cpu),
        Readiness::OtherModel(Some(PINNED.to_owned()))
    );
    // A window only for a model on llama.cpp; none for Laya on PyTorch.
    assert_eq!(settings.context_tokens("d1-2b"), Some(16_384));
    assert_eq!(settings.context_tokens(PINNED), None);

    let off: DecisionSettings = read(200, &fixture("decision_settings_off.json")).unwrap();
    assert_eq!(
        off.readiness("laya-multilingual", Device::Gpu),
        Readiness::Off
    );
    assert!(!off.is_installing());
    let mut cold = settings.clone();
    cold.loaded_model = None;
    assert_eq!(cold.readiness(PINNED, Device::Cpu), Readiness::NotLoaded);
    cold.loading_model = Some(PINNED.to_owned());
    assert_eq!(cold.readiness(PINNED, Device::Cpu), Readiness::Loading);
    cold.installing = Some(json!(true));
    assert_eq!(cold.readiness(PINNED, Device::Cpu), Readiness::Installing);
    cold.error = Some("out of memory".to_owned());
    assert_eq!(
        cold.readiness(PINNED, Device::Cpu),
        Readiness::Failed("out of memory".to_owned())
    );
}

#[test]
fn a_switch_writes_only_what_differs_and_guards_against_a_change_in_studio() {
    let settings: DecisionSettings = read(200, &fixture("decision_settings.json")).unwrap();
    // Nothing differs: nothing is sent, since any write unloads the model.
    assert_eq!(
        DecisionSettingsUpdate::switch(&settings, PINNED, Device::Cpu),
        None
    );
    let update = DecisionSettingsUpdate::switch(&settings, "d1-2b", Device::Gpu).unwrap();
    let request = client()
        .decision_settings_update(&full_key(), &update)
        .unwrap();
    assert_eq!(request.method, Method::Put);
    assert_eq!(request.url, "http://127.0.0.1:8888/api/settings/systemone");
    assert_eq!(
        body(&request.body),
        json!({"model": "d1-2b", "device": "gpu", "expected_enabled": true, "expected_model": PINNED})
    );
    let off: DecisionSettings = read(200, &fixture("decision_settings_off.json")).unwrap();
    let on = DecisionSettingsUpdate::switch(&off, "laya-english", Device::Cpu).unwrap();
    assert_eq!(
        serde_json::to_value(&on).unwrap(),
        json!({"enabled": true, "model": "laya-english", "device": "cpu",
               "expected_enabled": false, "expected_model": "laya-multilingual"})
    );
    // A change made meanwhile in Studio is refused, not overwritten.
    assert!(matches!(
        read::<DecisionSettings>(409, &fixture("decision_settings_changed.json")),
        Err(AnswerError::Refused { status: 409, .. })
    ));
    for (bad, why) in [
        (
            DecisionSettingsUpdate::default(),
            RequestRefused::NothingToChange,
        ),
        (
            DecisionSettingsUpdate {
                model: Some("x".to_owned()),
                ..DecisionSettingsUpdate::default()
            },
            RequestRefused::NoExpectation,
        ),
        (
            DecisionSettingsUpdate {
                model: Some("default".to_owned()),
                expected_enabled: Some(true),
                ..DecisionSettingsUpdate::default()
            },
            RequestRefused::AliasModel,
        ),
        (
            DecisionSettingsUpdate {
                native_ctx: Some(128),
                expected_enabled: Some(true),
                ..DecisionSettingsUpdate::default()
            },
            RequestRefused::NativeCtx,
        ),
        (
            DecisionSettingsUpdate {
                device: Some(Device::Unknown),
                expected_enabled: Some(true),
                ..DecisionSettingsUpdate::default()
            },
            RequestRefused::UnknownSetting,
        ),
    ] {
        assert_eq!(
            client().decision_settings_update(&full_key(), &bad),
            Err(BuildRefused::BadDecision(why))
        );
    }
    let validate = client().decision_validate(&full_key(), &update).unwrap();
    assert_eq!(
        validate.url,
        "http://127.0.0.1:8888/api/settings/systemone/validate"
    );
    assert_eq!(validate.method, Method::Post);
}

#[test]
fn resolve_connections_and_unload_read() {
    let request = client()
        .decision_resolve(&full_key(), "laya-ft:my/model")
        .unwrap();
    assert_eq!(
        request.url,
        "http://127.0.0.1:8888/api/settings/systemone/resolve?model=laya-ft%3Amy%2Fmodel"
    );
    let resolved: Resolved = read(200, &fixture("decision_resolve.json")).unwrap();
    assert_eq!(resolved.size_bytes, Some(846_000_000));
    assert!(!resolved.cached);
    let remote: Vec<RemoteDecisionModel> =
        read(200, &fixture("decision_connections.json")).unwrap();
    assert_eq!(remote[0].name, "remote:office-pc/laya-english");
    let unload = client().decision_unload(&full_key()).unwrap();
    assert_eq!(unload.method, Method::Post);
    assert_eq!(
        unload.url,
        "http://127.0.0.1:8888/api/settings/systemone/unload"
    );
    assert_eq!(
        client().decision_connections(&full_key()).unwrap().url,
        "http://127.0.0.1:8888/api/settings/systemone/connections"
    );
}

/// The agent asks with the order path's own key, never the full one.
#[test]
fn the_agents_question_goes_with_the_order_key() {
    let key = decision_key();
    let models = client().agent_models(&key).unwrap();
    assert_eq!(models.url, "http://127.0.0.1:8888/v1/models");
    let chat = ChatRequest::strict_json("small".to_owned(), Vec::new(), "choices", json!({}), 0);
    let asked = client().agent_chat(&key, &chat).unwrap();
    assert_eq!(asked.url, "http://127.0.0.1:8888/v1/chat/completions");
    assert_eq!(models.headers, asked.headers[..models.headers.len()]);
}
