//! Whether a model fits.

use flinttrade_providers::fit::{Card, Computer, Fit, SIZES, need};

const GIB: u64 = 1 << 30;

fn computer(memory: u64, card: Option<u64>) -> Computer {
    Computer {
        memory: Some(memory * GIB),
        card: card.map(|memory| Card {
            name: "Card".to_owned(),
            memory: memory * GIB,
        }),
        ..Computer::default()
    }
}

#[test]
fn each_level_of_card_runs_what_the_plan_says() {
    let fits = |computer: &Computer| SIZES.map(|(_, bytes)| computer.fit(bytes));
    let all = |fits: [Fit; 4]| fits.map(Some);
    use Fit::{Not, Slowly, Well};
    assert_eq!(fits(&computer(8, None)), all([Slowly, Not, Not, Not]));
    assert_eq!(fits(&computer(16, Some(8))), all([Well, Well, Slowly, Not]));
    assert_eq!(
        fits(&computer(32, Some(16))),
        all([Well, Well, Well, Slowly])
    );
    assert_eq!(fits(&computer(64, Some(32))), all([Well; 4]));
    assert!(computer(64, None).is_weak());
    assert!(!computer(16, Some(8)).is_weak());
}

#[test]
fn a_computer_that_shares_its_memory_counts_it_once() {
    let mac = Computer {
        shared: true,
        ..computer(24, None)
    };
    assert_eq!(mac.fit(11 * GIB), Some(Fit::Well));
    assert_eq!(mac.fit(23 * GIB), Some(Fit::Not));
}

#[test]
fn memory_that_is_not_known_promises_nothing() {
    let unknown = Computer::default();
    assert_eq!(unknown.fit(GIB), None);
    assert!(unknown.is_weak());
}

#[test]
fn a_models_name_tells_its_size() {
    let gib = |name: &str| need(name).map(|bytes| bytes as f64 / GIB as f64);
    for (name, low, high) in [
        ("Qwen3.5-9B-Q4_K_M", 5.5, 7.5),
        ("llama3.2:3b", 2.0, 3.5),
        ("gemma-4b-it-fp16", 9.0, 10.5),
        ("mixtral-8x7b-instruct", 30.0, 37.0),
        ("qwen3-35b-a3b", 20.0, 24.0),
        ("gemma-0.5b", 1.0, 2.0),
    ] {
        let size = gib(name).expect(name);
        assert!((low..high).contains(&size), "{name}: {size}");
    }
    for name in ["my-model", "laya-rlcd", "b", "xb"] {
        assert_eq!(need(name), None, "{name}");
    }
}
