//! The ready strategies: every file reads, says what it does and trades.

use std::collections::BTreeSet;

use flinttrade_backtest::library::{READY, Ready};
use flinttrade_backtest::proof::CheckKind;
use flinttrade_strategy::code;

#[test]
fn every_ready_strategy_is_a_sound_file_with_versions_of_its_own() {
    let mut codes = BTreeSet::new();
    let mut names = BTreeSet::new();
    for ready in READY {
        let code = ready.code;
        assert!(codes.insert(code), "{code} is there twice");
        let file = code::read(ready.text()).unwrap_or_else(|why| panic!("{code}: {why:?}"));
        assert_eq!(file.check(), Ok(()), "{code}");
        assert!(names.insert(file.name.clone()), "{code}: a name twice");
        let playbook = ready.playbook();
        let versions: BTreeSet<_> = playbook.versions.iter().map(|(name, _)| name).collect();
        assert_eq!(versions.len(), playbook.versions.len(), "{code}");
        assert!((2..=4).contains(&versions.len()), "{code}");
        for (name, file) in &playbook.versions {
            assert_eq!(file.check(), Ok(()), "{code}, {name}");
            assert_eq!(code::read(&code::write(file)).as_ref(), Ok(file), "{code}");
        }
    }
    assert!(Ready::find("supertrend_follow").is_some());
    assert!(Ready::find("no such strategy").is_none());
}

#[test]
fn every_ready_strategy_says_how_it_works_and_when_it_loses() {
    for ready in READY {
        for said in [ready.works(), ready.loses()] {
            assert!(
                said.len() > 30 && said.ends_with('.'),
                "{}: {said}",
                ready.code
            );
            assert!(!said.contains("How it works") && !said.contains("When it loses"));
        }
    }
}

#[test]
fn every_ready_strategy_shows_the_result_of_these_very_rules() {
    for ready in READY {
        let tested = ready.tested();
        let code = ready.code;
        assert_eq!(
            tested.rules,
            ready.mark(),
            "{code} changed after its test: test it again"
        );
        assert!(tested.trades > 0, "{code}");
        assert!(!tested.beats_simple || tested.net > tested.simple, "{code}");
        assert!((0.0..=1.0).contains(&tested.random_did_better), "{code}");
        // A strategy that lost money can't have passed.
        let says_loss = tested.failed.contains(&CheckKind::ProfitAfterCosts);
        assert_eq!(says_loss, tested.net <= 0, "{code}");
    }
}
