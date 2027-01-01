//! Where a provider is, and which address the user may type.

use flinttrade_models::jobs::{Provider, WayIn};
use flinttrade_providers::place::{Place, Refused, SUGGESTED, Speech};

#[test]
fn every_open_company_has_a_fixed_https_place() {
    for provider in Provider::ALL {
        let open = provider.open(WayIn::Key).is_ok() && !provider.has_address();
        let place = Place::of(provider);
        assert_eq!(place.is_some(), open, "{provider:?}");
        if let Some(place) = place {
            assert!(place.base().starts_with("https://"), "{place:?}");
        }
    }
}

#[test]
fn an_own_server_is_on_this_computer_or_a_private_network() {
    let own = |text| Place::typed(Provider::OwnServer, text);
    for (typed, base) in [
        (SUGGESTED, "http://127.0.0.1:11434/v1"),
        ("http://localhost:1234", "http://localhost:1234/v1"),
        (
            " http://192.168.1.9:8080/api/v1/ ",
            "http://192.168.1.9:8080/api/v1",
        ),
    ] {
        let place = own(typed).expect(typed);
        assert_eq!((place.base(), place.speech()), (base, Speech::Alike));
    }
    assert_eq!(own("https://ai.example.com/v1"), Err(Refused::NotOwn));
    assert_eq!(own("http://8.8.8.8/v1"), Err(Refused::Unencrypted));
    assert_eq!(own("http://ai.example.com"), Err(Refused::Unencrypted));
}

#[test]
fn another_company_is_reached_by_https_only() {
    let other = |text| Place::typed(Provider::Other, text);
    let place = other("https://api.example.com/openai/v1").expect("place");
    assert_eq!(place.base(), "https://api.example.com:443/openai/v1");
    assert_eq!(other("http://127.0.0.1:8000"), Err(Refused::NotHttps));
    for wrong in [
        "",
        "api.example.com",
        "https://",
        "https://user:pass@api.example.com",
        "https://api.example.com/v1?key=1",
        "https://api.example.com/v1#a",
        "https://api.example.com/../v1",
        "https://api.example.com//v1",
        "ftp://api.example.com",
    ] {
        assert_eq!(other(wrong), Err(Refused::NotAnAddress), "{wrong}");
    }
}
