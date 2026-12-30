//! AI drafts: what a model is asked, and what its answer has to pass. No
//! model is called here; the answers are written by hand.

use flinttrade_core::codes::Exchange;
use flinttrade_core::instrument::InstrumentId;
use flinttrade_strategy::code;
use flinttrade_strategy::file::{Action, CandleSize};
use flinttrade_strategy::runner::Runner;
use flinttrade_strategy_import::draft::{Draft, DraftError, MOST_ASKS, Reply, Source};
use flinttrade_strategy_import::{Import, Mark, Options};
use serde_json::{Value, json};

const CROSS: &str = include_str!("draft/cross.mq5");

/// A good conversion of it.
const CODE: &str = r#"strategy("Moving average cross", candle="15m", holding="overnight")

fast_period = setting(9, min=1)
slow_period = setting(21, min=1)
size = setting(1.0, min=0.1)

fast = ema(close, fast_period)
slow = ema(close, slow_period)

def on_candle():
    if crosses_above(fast, slow) and position == 0:
        buy(lots=size)
    if crosses_below(fast, slow) and position > 0:
        close_position()
"#;

fn instrument() -> InstrumentId {
    InstrumentId::new(Exchange::Nse, "2885").expect("an instrument")
}

fn options() -> Options {
    Options {
        candle: CandleSize::Minutes(15),
        tick: None,
    }
}

fn cross() -> Draft {
    Draft::new(CROSS, Source::MetaTrader, &options()).expect("a draft")
}

/// What a careful model says of the lines.
fn marks() -> Vec<Value> {
    vec![
        json!({"first": 1, "last": 4, "mark": "left_out", "reason": ""}),
        json!({"first": 5, "last": 7, "mark": "converted", "reason": ""}),
        json!({"first": 8, "last": 10, "mark": "left_out", "reason": "not used"}),
        json!({"first": 12, "last": 17, "mark": "converted", "reason": ""}),
        json!({"first": 19, "last": 27, "mark": "converted", "reason": ""}),
        json!({"first": 19, "last": 19, "mark": "changed",
               "reason": "runs when a candle finishes, not on every tick"}),
        json!({"first": 28, "last": 29, "mark": "left_out", "reason": "text on the chart"}),
    ]
}

fn answer(code: &str, lines: &[Value]) -> String {
    json!({"code": code, "lines": lines, "notes": ["Check the lot size."]}).to_string()
}

fn done(reply: Reply) -> Import {
    match reply {
        Reply::Done(import) => *import,
        Reply::AskAgain(question) => panic!("asked again: {:?}", question.turns.last()),
    }
}

fn asked_again(reply: Reply) -> String {
    match reply {
        Reply::AskAgain(question) => question.turns.last().expect("a turn").text.clone(),
        Reply::Done(import) => panic!("done: {:?}", import.report),
    }
}

/// The last answer the model may give, whatever the ones before.
fn given_up(draft: &mut Draft, answer: &str) -> Import {
    for _ in 1..MOST_ASKS {
        asked_again(draft.read(answer));
    }
    done(draft.read(answer))
}

#[test]
fn a_good_answer_becomes_an_import_that_says_it_is_a_draft() {
    let import = done(cross().read(&answer(CODE, &marks())));
    let strategy = import.strategy.expect("a strategy");
    assert_eq!(strategy.name, "Moving average cross");
    Runner::new(&strategy, instrument()).expect("it can run");
    assert!(import.report.is_draft);
    assert!(import.report.can_start());
    assert_eq!(import.report.lines.len(), CROSS.lines().count());
    assert_eq!(import.report.lines[18].mark, Mark::Changed);
    assert_eq!(import.report.lines[10].mark, Mark::Blank);
    let notes = import.report.notes.join("\n");
    assert!(notes.contains("An AI wrote this draft"), "{notes}");
    assert!(notes.contains("Check the lot size."), "{notes}");
}

#[test]
fn the_question_holds_the_script_as_data_and_the_language() {
    let draft = cross();
    let question = draft.question();
    let user: Value = serde_json::from_str(&question.turns[0].text).expect("JSON");
    assert_eq!(user["from"], "MetaTrader");
    assert_eq!(user["candle"], "15m");
    assert_eq!(user["lines"][4], "5: input int    FastPeriod = 9;");
    for word in [
        "supertrend_up",
        "close_position",
        "not_converted",
        "highest",
    ] {
        assert!(question.system.contains(word), "{word}");
    }
    assert!(!question.system.contains("FastPeriod"));
    assert_eq!(question.schema["additionalProperties"], false);
}

/// Every example in the question is one the reader takes.
#[test]
fn the_example_in_the_question_can_be_read() {
    let system = cross().question().system;
    let mut examples = system.split("```").skip(1).step_by(2).peekable();
    assert!(examples.peek().is_some());
    for example in examples {
        code::read(example.trim_start()).unwrap_or_else(|why| panic!("{why:?}\n{example}"));
    }
}

#[test]
fn keys_never_leave_the_computer() {
    let draft = cross();
    assert_eq!(draft.hidden(), [8]);
    let question = draft.question();
    let all: String = question.turns.iter().map(|turn| &*turn.text).collect();
    assert!(!all.contains("9f8b2c7d41e6a0535c1e"), "{all}");
    let import = done(cross().read(&answer(CODE, &marks())));
    assert!(!import.report.lines[7].source.contains("9f8b"));
    let notes = import.report.notes.join("\n");
    assert!(notes.contains("line 8"), "{notes}");
}

#[test]
fn code_with_a_mistake_is_asked_again_with_the_mistake() {
    let mut draft = cross();
    let wrong = CODE.replace("close_position()", "exit_all()");
    let turn = asked_again(draft.read(&answer(&wrong, &marks())));
    assert!(turn.contains("line 14"), "{turn}");
    assert!(turn.contains("exit_all is not a rule"), "{turn}");
    let import = done(draft.read(&answer(CODE, &marks())));
    assert!(import.strategy.is_some());
}

#[test]
fn an_answer_that_stays_wrong_gives_no_strategy() {
    for wrong in ["Sure! Here is it:", "{}", &answer("strategy(", &marks())] {
        let import = given_up(&mut cross(), wrong);
        assert!(import.strategy.is_none());
        assert!(!import.report.can_start());
        assert!(!import.report.is_strategy);
        let notes = import.report.notes.join("\n");
        assert!(notes.contains("could not be used"), "{notes}");
    }
}

#[test]
fn an_order_the_model_drops_stops_the_strategy() {
    let mut lines = marks();
    lines[4]["last"] = json!(25);
    lines.push(json!({"first": 26, "last": 27, "mark": "left_out", "reason": "not needed"}));
    let turn = asked_again(cross().read(&answer(CODE, &lines)));
    assert!(turn.contains("line 27"), "{turn}");
    let import = given_up(&mut cross(), &answer(CODE, &lines));
    let line = &import.report.lines[26];
    assert_eq!(line.mark, Mark::NotConverted);
    assert!(!import.report.can_start());
    // The strategy itself carries it, so it can't run wherever it goes.
    let strategy = import.strategy.expect("a strategy to edit");
    let last = &strategy.rules.last().expect("a rule").action;
    assert!(
        matches!(last, Action::NotConverted { source, .. } if source.contains("PositionClose")),
        "{last:?}"
    );
    assert!(Runner::new(&strategy, instrument()).is_err());
}

#[test]
fn a_line_the_model_says_nothing_of_stops_the_strategy() {
    let lines = &marks()[..5];
    let turn = asked_again(cross().read(&answer(CODE, lines)));
    assert!(turn.contains("line 28"), "{turn}");
    let import = given_up(&mut cross(), &answer(CODE, lines));
    assert_eq!(import.report.lines[27].mark, Mark::NotConverted);
    assert!(!import.report.can_start());
}

#[test]
fn a_line_the_model_could_not_convert_stops_the_strategy() {
    let mut lines = marks();
    lines.push(json!({"first": 24, "last": 24, "mark": "not_converted", "reason": "uses a DLL"}));
    let import = done(cross().read(&answer(CODE, &lines)));
    assert_eq!(import.report.lines[23].mark, Mark::NotConverted);
    assert_eq!(import.report.lines[23].reasons, ["uses a DLL"]);
    assert!(Runner::new(&import.strategy.expect("a strategy"), instrument()).is_err());
}

#[test]
fn a_strategy_that_never_opens_anything_is_no_answer() {
    let idle = CODE.replace("buy(lots=size)", "pass");
    let turn = asked_again(cross().read(&answer(&idle, &marks())));
    assert!(turn.contains("never buys or sells"), "{turn}");
    assert!(
        given_up(&mut cross(), &answer(&idle, &marks()))
            .strategy
            .is_none()
    );
}

/// The person chose the candle, and the contract is chosen at the start.
#[test]
fn the_model_picks_neither_the_candle_nor_the_contract() {
    let other = CODE
        .replace("candle=\"15m\"", "candle=\"5m\"")
        .replace("\"overnight\")", "\"overnight\", instrument=\"NSE:2885\")");
    let strategy = done(cross().read(&answer(&other, &marks()))).strategy;
    let strategy = strategy.expect("a strategy");
    assert_eq!(strategy.prices.candle, CandleSize::Minutes(15));
    assert!(strategy.prices.instrument.is_none());
}

#[test]
fn marks_outside_the_script_are_asked_again() {
    for (first, last) in [(0, 3), (27, 90), (9, 4)] {
        let mut lines = marks();
        lines.push(json!({"first": first, "last": last, "mark": "converted", "reason": ""}));
        let turn = asked_again(cross().read(&answer(CODE, &lines)));
        assert!(turn.contains("1 to 29"), "{turn}");
    }
}

#[test]
fn the_users_own_words_need_no_line_marks_of_orders() {
    let words = "Buy ITC when the 9 EMA crosses above the 21 EMA.\nSell when it crosses back.";
    let mut draft = Draft::new(words, Source::Words, &options()).expect("a draft");
    let lines = [json!({"first": 1, "last": 2, "mark": "converted", "reason": ""})];
    let import = done(draft.read(&answer(CODE, &lines)));
    assert!(import.report.is_draft);
    assert!(import.strategy.is_some());
}

#[test]
fn nothing_and_too_much_are_refused() {
    let draft = |text: &str| Draft::new(text, Source::Other, &options()).map(|_| ());
    assert_eq!(draft(" \n"), Err(DraftError::Empty));
    let long = "x = 1\n".repeat(40_000);
    assert_eq!(draft(&long), Err(DraftError::TooLong));
}

#[test]
fn the_platform_is_known_from_the_text() {
    let guess = Source::guess;
    assert_eq!(guess(CROSS), Some(Source::MetaTrader));
    let ninja = "public class Cross : Strategy\n{\n protected override void OnBarUpdate()\n {\n EnterLong();\n }\n}";
    assert_eq!(guess(ninja), Some(Source::NinjaTrader));
    let easy = "Inputs: Fast(9), Slow(21);\nIf Average(Close, Fast) crosses over Average(Close, Slow) then\n Buy next bar at market;";
    assert_eq!(guess(easy), Some(Source::EasyLanguage));
    assert_eq!(guess("Buy when it goes up."), None);
    assert_eq!(guess("import backtrader as bt"), None);
}

/// A model that marks orders itself in the code would leave a report that
/// says all is well.
#[test]
fn the_model_may_not_write_not_converted_itself() {
    let sly = CODE.replace("close_position()", "not_converted(\"x\", reason=\"y\")");
    let turn = asked_again(cross().read(&answer(&sly, &marks())));
    assert!(turn.contains("not_converted"), "{turn}");
    assert!(
        given_up(&mut cross(), &answer(&sly, &marks()))
            .strategy
            .is_none()
    );
}
