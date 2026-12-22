use time::macros::{date, time};

use super::*;

const PINNED: &str = "laya-ft:flinttrade-laya-55cf4c4e";

fn verified() -> DigestCheck {
    DigestCheck::Verified {
        sha256: "a".repeat(64),
    }
}

fn running() -> Qualification {
    Qualification {
        model: PINNED.to_owned(),
        sha256: "a".repeat(64),
        device: "cpu".to_owned(),
        backend: "pytorch".to_owned(),
        studio_version: "2026.12.14".to_owned(),
        policy_version: 3,
    }
}

fn admission<'a>(
    path: OrderPath,
    mode: Mode,
    state: ModelState,
    digest: &'a DigestCheck,
    note: &'a str,
) -> Admission<'a> {
    Admission {
        path,
        mode,
        state,
        digest,
        note_limit: Some(NoteLimit::of_window(512)),
        note,
        live_qualified: true,
    }
}

const NOTE: &str = "Breakout above the day's high on volume; stop below the low.";

#[test]
fn closing_never_depends_on_the_decision_model() {
    let digest = DigestCheck::Mismatch;
    let long = "x".repeat(10_000);
    for path in [
        OrderPath::Exit,
        OrderPath::ReduceOnly,
        OrderPath::SquareOff,
        OrderPath::KillSwitch,
    ] {
        assert!(!path.needs_decision_model());
        for state in [
            ModelState::StudioDown,
            ModelState::ApiOff,
            ModelState::KeyRefused,
            ModelState::Failed,
            ModelState::WrongModel,
        ] {
            for mode in [Mode::Practice, Mode::Live] {
                let mut a = admission(path, mode, state, &digest, &long);
                a.note_limit = None;
                a.live_qualified = false;
                assert_eq!(admit_new_order(&a), Ok(()), "{path:?} {state:?} {mode:?}");
            }
        }
    }
    assert!(OrderPath::NewOrder.needs_decision_model());
}

#[test]
fn a_model_that_is_not_ready_refuses_new_orders_in_both_modes() {
    let digest = verified();
    for (state, refusal) in [
        (ModelState::StudioDown, Refusal::StudioDown),
        (ModelState::ApiOff, Refusal::DecisionApiOff),
        (ModelState::KeyRefused, Refusal::KeyRefused),
        (ModelState::NotReady, Refusal::ModelNotReady),
        (ModelState::StillLoading, Refusal::StillLoading),
        (ModelState::WrongModel, Refusal::WrongModel),
        (ModelState::GpuBusy, Refusal::GpuBusy),
        (ModelState::Failed, Refusal::ModelFailed),
    ] {
        for mode in [Mode::Practice, Mode::Live] {
            let a = admission(OrderPath::NewOrder, mode, state, &digest, NOTE);
            assert_eq!(admit_new_order(&a), Err(refusal), "{state:?} {mode:?}");
        }
        assert!(refusal.is_down());
        assert!(!refusal.live_only());
    }
}

#[test]
fn a_digest_mismatch_refuses_practice_too() {
    let digest = DigestCheck::Mismatch;
    for mode in [Mode::Practice, Mode::Live] {
        let a = admission(OrderPath::NewOrder, mode, ModelState::Ready, &digest, NOTE);
        assert_eq!(admit_new_order(&a), Err(Refusal::DigestMismatch));
    }
}

#[test]
fn files_flinttrade_could_not_hash_close_live_only() {
    let digest = DigestCheck::Unverifiable;
    let practice = admission(
        OrderPath::NewOrder,
        Mode::Practice,
        ModelState::Ready,
        &digest,
        NOTE,
    );
    assert_eq!(admit_new_order(&practice), Ok(()));
    let live = Admission {
        mode: Mode::Live,
        ..practice
    };
    assert_eq!(admit_new_order(&live), Err(Refusal::DigestUnverified));
    assert!(Refusal::DigestUnverified.live_only());
    assert!(!Refusal::DigestUnverified.is_down());
}

#[test]
fn the_note_limit_belongs_to_the_model() {
    let digest = verified();
    // Laya English reads 512 tokens; Multilingual 1,024.
    let english = NoteLimit::of_window(512);
    let multilingual = NoteLimit::of_window(1024);
    assert_eq!(english.max_note_chars(), (512 - 160) * 3);
    assert_eq!(multilingual.max_note_chars(), (1024 - 160) * 3);
    let note = "n".repeat(2_000);
    let mut a = admission(
        OrderPath::NewOrder,
        Mode::Practice,
        ModelState::Ready,
        &digest,
        &note,
    );
    a.note_limit = Some(english);
    assert_eq!(admit_new_order(&a), Err(Refusal::NoteTooLong));
    assert!(
        !Refusal::NoteTooLong.is_down(),
        "never marks the model down"
    );
    a.note_limit = Some(multilingual);
    assert_eq!(admit_new_order(&a), Ok(()));
    // Characters, not bytes.
    let devanagari = "क".repeat(english.max_note_chars() as usize);
    assert!(english.fits(&devanagari));
    assert!(!english.fits(&format!("{devanagari}क")));
    // A reserve that fills the window leaves no room at all.
    let full = NoteLimit {
        window_tokens: 100,
        reserved_tokens: 160,
    };
    assert_eq!(full.max_note_chars(), 0);
    assert!(full.fits(""));
    assert!(!full.fits("a"));
}

#[test]
fn an_unknown_window_closes_live_only() {
    let digest = verified();
    let mut a = admission(
        OrderPath::NewOrder,
        Mode::Practice,
        ModelState::Ready,
        &digest,
        NOTE,
    );
    a.note_limit = None;
    assert_eq!(admit_new_order(&a), Ok(()));
    a.mode = Mode::Live;
    assert_eq!(admit_new_order(&a), Err(Refusal::NoteLimitUnknown));
}

#[test]
fn live_needs_a_qualification_for_exactly_this_binding() {
    let digest = verified();
    let record = running();
    assert!(live_qualified(Some(&record), &running(), &digest));
    assert!(!live_qualified(None, &running(), &digest));
    assert!(!live_qualified(
        Some(&record),
        &running(),
        &DigestCheck::Unverifiable
    ));
    for changed in [
        Qualification {
            model: "laya-english".to_owned(),
            ..running()
        },
        Qualification {
            sha256: "b".repeat(64),
            ..running()
        },
        Qualification {
            device: "gpu".to_owned(),
            ..running()
        },
        Qualification {
            backend: "llama.cpp".to_owned(),
            ..running()
        },
        Qualification {
            studio_version: "2027.1.1".to_owned(),
            ..running()
        },
        Qualification {
            policy_version: 4,
            ..running()
        },
    ] {
        assert!(
            !live_qualified(Some(&record), &changed, &digest),
            "{changed:?}"
        );
    }
    // The digest FlintTrade checked must be the running one's.
    let other = DigestCheck::Verified {
        sha256: "c".repeat(64),
    };
    assert!(!live_qualified(Some(&record), &running(), &other));

    let mut a = admission(
        OrderPath::NewOrder,
        Mode::Live,
        ModelState::Ready,
        &digest,
        NOTE,
    );
    a.live_qualified = false;
    assert_eq!(admit_new_order(&a), Err(Refusal::NotQualified));
    a.mode = Mode::Practice;
    assert_eq!(admit_new_order(&a), Ok(()));
}

#[test]
fn every_answer_must_name_the_pinned_model() {
    assert_eq!(check_answer_model(PINNED, PINNED), Ok(()));
    for other in [
        "laya-multilingual",
        "default",
        "",
        "LAYA-FT:flinttrade-laya-55cf4c4e",
    ] {
        assert_eq!(
            check_answer_model(PINNED, other),
            Err(Refusal::WrongModel),
            "{other}"
        );
    }
    assert_eq!(check_answer_model("", ""), Err(Refusal::WrongModel));
}

fn at(day: time::Date, clock: time::Time) -> IstDateTime {
    IstDateTime::new(day, clock)
}

#[test]
fn no_switching_in_market_hours() {
    let calendar = Calendar::default();
    let wednesday = date!(2026 - 12 - 23);
    for clock in [time!(10:00), time!(12:30), time!(15:20), time!(08:50)] {
        assert_eq!(
            switch_allowed(&calendar, &SWITCH_LOCK_VENUES, at(wednesday, clock)),
            Err(SwitchRefused::MarketHours),
            "{clock}"
        );
    }
    for clock in [time!(07:30), time!(08:00), time!(17:00), time!(22:00)] {
        assert_eq!(
            switch_allowed(&calendar, &SWITCH_LOCK_VENUES, at(wednesday, clock)),
            Ok(()),
            "{clock}"
        );
    }
    // A Saturday has no session.
    let saturday = date!(2026 - 12 - 26);
    assert_eq!(
        switch_allowed(&calendar, &SWITCH_LOCK_VENUES, at(saturday, time!(11:00))),
        Ok(())
    );
    // Another venue's hours lock too when the caller adds it.
    assert_eq!(
        switch_allowed(&calendar, &[Venue::Mcx], at(wednesday, time!(20:00))),
        Err(SwitchRefused::MarketHours)
    );
}

#[test]
fn a_switch_is_planned_with_the_models_device_and_a_new_qualification() {
    let calendar = Calendar::default();
    let evening = at(date!(2026 - 12 - 23), time!(19:00));
    let target = Candidate {
        name: "d1-2b",
        available: true,
    };
    let plan = plan_switch(&calendar, evening, Some(PINNED), target, true).unwrap();
    assert_eq!(plan.device, RunsOn::Gpu);
    assert!(plan.requalify_live);
    let laya = Candidate {
        name: "laya-english",
        available: true,
    };
    assert_eq!(
        plan_switch(&calendar, evening, Some(PINNED), laya, true)
            .unwrap()
            .device,
        RunsOn::Cpu
    );
    assert_eq!(
        plan_switch(&calendar, evening, None, target, false)
            .unwrap()
            .device,
        RunsOn::Cpu
    );
    assert_eq!(
        plan_switch(
            &calendar,
            at(date!(2026 - 12 - 23), time!(11:00)),
            Some(PINNED),
            target,
            true
        ),
        Err(SwitchRefused::MarketHours)
    );
    assert_eq!(
        plan_switch(
            &calendar,
            evening,
            Some(PINNED),
            Candidate {
                name: "clef-omni",
                available: false
            },
            true
        ),
        Err(SwitchRefused::Unavailable)
    );
    assert_eq!(
        plan_switch(&calendar, evening, Some("d1-2b"), target, true),
        Err(SwitchRefused::Unchanged)
    );
}

#[test]
fn a_model_on_the_gpu_shows_when_training_or_chat_holds_it() {
    assert_eq!(gpu_share(RunsOn::Cpu, true, true), GpuShare::NotOnGpu);
    assert_eq!(
        gpu_share(RunsOn::Gpu, true, false),
        GpuShare::BlockedByTraining
    );
    assert_eq!(
        gpu_share(RunsOn::Gpu, false, true),
        GpuShare::SharedWithChat
    );
    assert_eq!(gpu_share(RunsOn::Gpu, false, false), GpuShare::Free);
}

#[test]
fn non_commercial_models_are_never_the_default() {
    assert_eq!(
        licence_of("bespoke-nimble-9b-v3"),
        Licence::NonCommercial("CC BY-NC 4.0")
    );
    assert_eq!(
        licence_of("openjev"),
        Licence::NonCommercial("CC BY-NC 4.0")
    );
    assert_eq!(licence_of("laya-english"), Licence::NotMarked);
    let only_nc = [
        Candidate {
            name: "openjev",
            available: true,
        },
        Candidate {
            name: "bespoke-nimble-9b-v3",
            available: true,
        },
    ];
    assert_eq!(starting_choice(&only_nc), None);
}

#[test]
fn laya_is_the_starting_choice_and_the_hashed_folder_comes_first() {
    let list = [
        Candidate {
            name: "d1-2b",
            available: true,
        },
        Candidate {
            name: "laya-multilingual",
            available: true,
        },
        Candidate {
            name: "laya-english",
            available: true,
        },
        Candidate {
            name: PINNED,
            available: true,
        },
    ];
    assert_eq!(starting_choice(&list), Some(PINNED));
    assert_eq!(starting_choice(&list[..3]), Some("laya-english"));
    assert_eq!(starting_choice(&list[..2]), Some("laya-multilingual"));
    assert_eq!(starting_choice(&list[..1]), None);
    let unavailable = [Candidate {
        name: "laya-english",
        available: false,
    }];
    assert_eq!(starting_choice(&unavailable), None);
}

#[test]
fn fit_on_an_8_gb_card() {
    assert_eq!(fit_8gb("laya-english", Some(846_000_000)), Fit8Gb::Fits);
    assert_eq!(fit_8gb(PINNED, None), Fit8Gb::Fits);
    assert_eq!(fit_8gb("kev-4b", Some(4_500_000_000)), Fit8Gb::Tight);
    assert_eq!(fit_8gb("openjev", None), Fit8Gb::DoesNotFit);
    assert_eq!(fit_8gb("clef-omni", None), Fit8Gb::AppleOnly);
    assert_eq!(fit_8gb("my-own", Some(2_000_000_000)), Fit8Gb::Fits);
    assert_eq!(fit_8gb("my-own", Some(4_000_000_000)), Fit8Gb::Tight);
    assert_eq!(fit_8gb("my-own", Some(9_000_000_000)), Fit8Gb::DoesNotFit);
    assert_eq!(fit_8gb("my-own", None), Fit8Gb::Unknown);
}

#[test]
fn codes_are_unique() {
    let refusals = [
        Refusal::StudioDown,
        Refusal::DecisionApiOff,
        Refusal::KeyRefused,
        Refusal::ModelNotReady,
        Refusal::StillLoading,
        Refusal::WrongModel,
        Refusal::GpuBusy,
        Refusal::ModelFailed,
        Refusal::DigestMismatch,
        Refusal::NoteTooLong,
        Refusal::DigestUnverified,
        Refusal::NoteLimitUnknown,
        Refusal::NotQualified,
    ];
    let mut seen = std::collections::HashSet::new();
    for refusal in refusals {
        assert!(seen.insert(refusal.code()), "{refusal:?}");
        assert!(refusal.code().starts_with("decision_model_"));
    }
}
