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
    for provider in [Provider::Grok, Provider::Copilot] {
        for way_in in [WayIn::Key, WayIn::Subscription] {
            assert_eq!(
                Seat::new(provider, way_in, "m"),
                Err(SeatError::Closed(Closed::RulesNotRead))
            );
        }
    }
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
fn only_the_local_chooser_may_start_a_trade() {
    let mut seats = Seats::default();
    // An empty seat never starts one.
    assert_eq!(seats.trading(), Trading::HoldBack);
    seats.set(Job::Chooser, Some(local("perpetual")));
    assert_eq!(seats.trading(), Trading::Start);
    // The other seats don't choose, so a cloud reader changes nothing.
    seats.set(Job::Reader, Some(seat(Provider::OpenAi, WayIn::Key, "m")));
    assert_eq!(seats.trading(), Trading::Start);
    for provider in [Provider::OpenAi, Provider::Claude, Provider::Gemini] {
        seats.set(Job::Chooser, Some(seat(provider, WayIn::Key, "m")));
        assert_eq!(seats.trading(), Trading::HoldBack, "{provider:?}");
    }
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
