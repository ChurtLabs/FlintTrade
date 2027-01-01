//! Which AI does which job.

use flinttrade_models::jobs::{Closed, Job, Provider, Seat, SeatError, Seats, Trading, WayIn};

fn seat(provider: Provider, way_in: WayIn, model: &str) -> Seat {
    Seat::new(provider, way_in, model).expect("seat")
}

fn local(model: &str) -> Seat {
    seat(Provider::Local, WayIn::None, model)
}

#[test]
fn a_provider_opens_only_once_its_rules_are_read() {
    for (provider, way_in) in [
        (Provider::Grok, WayIn::Subscription),
        (Provider::Copilot, WayIn::Key),
        (Provider::Copilot, WayIn::Subscription),
    ] {
        assert_eq!(
            Seat::new(provider, way_in, "m"),
            Err(SeatError::Closed(Closed::RulesNotRead))
        );
    }
    for provider in [Provider::Grok, Provider::OpenRouter] {
        assert!(Seat::new(provider, WayIn::Key, "m").is_ok());
    }
}

#[test]
fn only_a_server_the_user_names_has_an_address() {
    let own = |address| Seat::at(Provider::OwnServer, WayIn::None, "m", address);
    assert!(own(Some("http://127.0.0.1:11434/v1")).is_ok());
    assert!(
        Seat::at(
            Provider::Other,
            WayIn::Key,
            "m",
            Some("https://a.example/v1")
        )
        .is_ok()
    );
    for refused in [
        own(None),
        own(Some("")),
        own(Some("http://a\n")),
        Seat::at(Provider::Other, WayIn::Key, "m", None),
        Seat::at(Provider::OpenAi, WayIn::Key, "m", Some("https://a.example")),
    ] {
        assert_eq!(refused, Err(SeatError::Address));
    }
    assert_eq!(
        Seat::at(Provider::Other, WayIn::None, "m", Some("https://a.example")),
        Err(SeatError::WayIn)
    );
}

#[test]
fn another_address_is_another_ai() {
    let other = |address| {
        let seat = Seat::at(Provider::Other, WayIn::Key, "m", Some(address)).expect("seat");
        let mut seats = Seats::default();
        seats.set(Job::Chooser, Some(seat));
        seats
    };
    let mut seats = other("https://a.example/v1");
    let warning = Provider::Other.warning().expect("warning");
    assert!(seats.accept(warning));
    assert_eq!(seats.trading(), Trading::Alone);
    let moved = other("https://b.example/v1");
    assert_ne!(seats.version(), moved.version());
    seats.set(Job::Chooser, moved.get(Job::Chooser).cloned());
    assert!(matches!(seats.trading(), Trading::WarnFirst(_)));
}

#[test]
fn a_subscription_is_refused_where_the_provider_does_not_allow_it() {
    for provider in [Provider::Claude, Provider::Gemini] {
        assert_eq!(
            Seat::new(provider, WayIn::Subscription, "m"),
            Err(SeatError::Closed(Closed::SubscriptionNotAllowed))
        );
        assert!(Seat::new(provider, WayIn::Key, "m").is_ok());
    }
    assert_eq!(
        Seat::new(Provider::OpenAi, WayIn::Subscription, "m"),
        Err(SeatError::Closed(Closed::PartnerApproval))
    );
    assert!(Seat::new(Provider::OpenAi, WayIn::Key, "m").is_ok());
}

#[test]
fn a_key_belongs_to_a_cloud_provider_and_a_model_has_a_name() {
    assert_eq!(
        Seat::new(Provider::Local, WayIn::Key, "m"),
        Err(SeatError::WayIn)
    );
    assert_eq!(
        Seat::new(Provider::OpenAi, WayIn::None, "m"),
        Err(SeatError::WayIn)
    );
    for name in ["", " ", " m", "m\n", &"m".repeat(201)] {
        assert_eq!(
            Seat::new(Provider::Local, WayIn::None, name),
            Err(SeatError::ModelName)
        );
    }
}

#[test]
fn a_local_chooser_trades_and_a_cloud_one_waits_for_the_user() {
    let mut seats = Seats::default();
    assert_eq!(seats.trading(), Trading::NoChooser);
    seats.set(Job::Chooser, Some(local("perpetual")));
    assert_eq!(seats.trading(), Trading::Alone);
    // The other seats don't choose, so a cloud reader changes nothing.
    seats.set(Job::Reader, Some(seat(Provider::OpenAi, WayIn::Key, "m")));
    assert_eq!(seats.trading(), Trading::Alone);
    for provider in [
        Provider::OpenAi,
        Provider::Claude,
        Provider::Gemini,
        Provider::Grok,
        Provider::OpenRouter,
    ] {
        seats.set(Job::Chooser, Some(seat(provider, WayIn::Key, "m")));
        let Trading::WarnFirst(warning) = seats.trading() else {
            panic!("{provider:?} must warn first");
        };
        assert_eq!(warning.provider, provider);
        assert!(warning.rules.starts_with("https://"));
        assert!(seats.accept(warning));
        assert_eq!(seats.trading(), Trading::Alone);
    }
}

#[test]
fn an_accepted_warning_covers_one_provider_and_the_rules_as_read() {
    let mut seats = Seats::default();
    seats.set(Job::Chooser, Some(seat(Provider::OpenAi, WayIn::Key, "a")));
    let warning = Provider::OpenAi.warning().expect("warning");
    assert!(!seats.accept(Provider::Gemini.warning().expect("warning")));
    assert!(matches!(seats.trading(), Trading::WarnFirst(_)));
    let before = seats.version();
    assert!(seats.accept(warning));
    // Accepting is not a change of AI.
    assert_eq!(seats.version(), before);
    // Another model of the same provider is under the same rules.
    seats.set(Job::Chooser, Some(seat(Provider::OpenAi, WayIn::Key, "b")));
    assert_eq!(seats.trading(), Trading::Alone);
    // It is kept when saved, unless the rules were read again since.
    let text = serde_json::to_string(&seats).expect("json");
    let kept: Seats = serde_json::from_str(&text).expect("seats");
    assert_eq!(kept.trading(), Trading::Alone);
    let older = text.replace(warning.read_on, "2026-01-01");
    assert_ne!(older, text);
    let older: Seats = serde_json::from_str(&older).expect("seats");
    assert!(matches!(older.trading(), Trading::WarnFirst(_)));
    // Another provider needs its own yes, and coming back needs a new one.
    seats.set(Job::Chooser, Some(seat(Provider::Gemini, WayIn::Key, "a")));
    assert!(matches!(seats.trading(), Trading::WarnFirst(_)));
    seats.set(Job::Chooser, Some(seat(Provider::OpenAi, WayIn::Key, "a")));
    assert!(matches!(seats.trading(), Trading::WarnFirst(_)));
}

#[test]
fn any_change_of_ai_is_a_new_version() {
    let mut first = Seats::default();
    first.set(Job::Reader, Some(local("a")));
    let mut other_job = Seats::default();
    other_job.set(Job::Forecaster, Some(local("a")));
    let mut other_model = Seats::default();
    other_model.set(Job::Reader, Some(local("b")));
    let mut other_provider = Seats::default();
    other_provider.set(Job::Reader, Some(seat(Provider::OpenAi, WayIn::Key, "a")));
    let all = [
        &Seats::default(),
        &first,
        &other_job,
        &other_model,
        &other_provider,
    ];
    for (i, a) in all.iter().enumerate() {
        for (j, b) in all.iter().enumerate() {
            assert_eq!(a.version() == b.version(), i == j);
        }
    }
    assert_eq!(first.version(), first.clone().version());
}

#[test]
fn an_answer_from_another_model_is_noticed() {
    let seat = seat(Provider::OpenAi, WayIn::Key, "model-1");
    assert!(seat.answered_by("model-1"));
    assert!(!seat.answered_by("model-1-new"));
    assert!(!seat.answered_by(""));
}

#[test]
fn saved_seats_are_checked_again_when_read() {
    let mut seats = Seats::default();
    seats.set(Job::Reader, Some(seat(Provider::Gemini, WayIn::Key, "g")));
    let text = serde_json::to_string(&seats).expect("json");
    assert_eq!(serde_json::from_str::<Seats>(&text).expect("seats"), seats);
    // A file edited by hand can't open a closed way in, or carry a key.
    let edited = text.replace("\"key\"", "\"subscription\"");
    assert_ne!(edited, text);
    assert!(serde_json::from_str::<Seats>(&edited).is_err());
    let with_key = text.replace("\"model\"", "\"api_key\":\"x\",\"model\"");
    assert!(serde_json::from_str::<Seats>(&with_key).is_err());
}

#[test]
fn a_helper_may_be_anyones_and_older_seats_keep_their_name() {
    let mut seats = Seats::default();
    seats.set(Job::Reader, Some(local("a")));
    let before = (
        seats.version(),
        serde_json::to_string(&seats).expect("json"),
    );
    assert!(!before.1.contains("helper"));
    seats.set(Job::Helper, Some(seat(Provider::OpenAi, WayIn::Key, "m")));
    assert_ne!(seats.version(), before.0);
    let text = serde_json::to_string(&seats).expect("json");
    assert_eq!(serde_json::from_str::<Seats>(&text).expect("seats"), seats);
    seats.set(Job::Helper, None);
    assert_eq!(seats.version(), before.0);
    // It trades nothing, so there is no warning to accept for it.
    assert_eq!(seats.trading(), Seats::default().trading());
}
