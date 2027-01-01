use super::*;

const CROSS: &str = r#"strategy("Cross", candle="5m", holding="intraday")

fast = setting(9, min=2, max=50, label="Fast EMA")

quick = ema(close, fast)
slow = ema(close, 21)

entries = remember(0)

exits(square_off="15:15")

def on_candle():
    # Only once.
    if crosses_above(quick, slow) and entries < 1:
        buy(lots=1, stop=40, target_percent=2)
        entries = entries + 1
    elif close < slow:
        close_position()
    else:
        cancel()
    if new_day:
        entries = 0
"#;

fn draft(code: &str) -> Draft {
    let draft = Draft::open(&code::read(code).expect("a strategy"));
    assert!(draft.mistakes().is_empty());
    draft
}

fn slot_value(draft: &Draft, place: &str, id: &str) -> Option<String> {
    draft
        .boxes(place)
        .into_iter()
        .flat_map(|line| line.slots)
        .find(|slot| slot.id == id)
        .map(|slot| slot.value)
}

#[test]
fn blocks_say_what_the_code_does() {
    let rows: Vec<(usize, String)> = draft(CROSS)
        .rows()
        .into_iter()
        .map(|row| {
            let words = format!("{} {}", row.lead, row.detail);
            (row.depth, words.trim().to_owned())
        })
        .collect();
    let rows: Vec<(usize, &str)> = rows.iter().map(|(d, words)| (*d, words.as_str())).collect();
    assert_eq!(
        rows,
        [
            (0, "Cross 5m, closed the same day"),
            (0, "Settings"),
            (1, "fast 9"),
            (0, "Values from prices"),
            (1, "quick ema(close, fast)"),
            (1, "slow ema(close, 21)"),
            (0, "Values the rules keep"),
            (1, "entries 0"),
            (0, "Exits for every entry close everything at 15:15"),
            (0, "How a test fills orders at the next candle's open"),
            (0, "Rules, when a candle finishes"),
            (1, "If quick crosses above slow and entries is below 1"),
            (2, "Buy 1 lot, stop 40 points, target 2%"),
            (2, "Set entries = entries + 1"),
            (1, "Otherwise, if close is below slow"),
            (2, "Close the whole position"),
            (1, "Otherwise"),
            (2, "Cancel every waiting order"),
            (1, "If new_day"),
            (2, "Set entries = 0"),
        ]
    );
}

#[test]
fn every_block_has_boxes_that_take_back_what_they_hold() {
    let everything = CROSS.replace(
        "        cancel()\n",
        "        cancel(\"L\")\n        for i in range(0, 3):\n            break\n        protect(trail=5, trail_after_percent=1, id=\"L\", percent=50, name=\"Half\")\n        sell(money=50000, limit=close, trigger=high, id=\"S\", group=\"G\")\n        # The end.\n",
    )
    .replace("buy(lots=1", "buy(id=\"L\", lots=1");
    let first = draft(&everything);
    for row in first.rows().iter().filter(|row| !row.place.is_empty()) {
        for slot in first.boxes(&row.place).iter().flat_map(|line| &line.slots) {
            if slot.takes == Takes::Nothing {
                continue;
            }
            let mut same = first.clone();
            assert_eq!(
                same.set(&row.place, &slot.id, &slot.value),
                Ok(()),
                "{} {}",
                row.place,
                slot.id
            );
            assert_eq!(same.code(), first.code(), "{} {}", row.place, slot.id);
            assert!(!same.can_undo());
        }
        // A closing note stands with the block that holds it.
        if row.place.starts_with("/rules/") && row.lead != w::NOTE {
            let line = first.line_of(&row.place).unwrap();
            assert_eq!(first.place_at(line), Some(row.place.as_str()));
        }
    }
}

#[test]
fn a_box_changes_the_code_and_the_code_changes_the_box() {
    let mut draft = draft(CROSS);
    let buy = "/rules/0/action/if/do/0";
    draft.set(buy, "stop", "2 * atr(14)").unwrap();
    assert!(
        draft
            .code()
            .contains("buy(lots=1, stop=2 * atr(14), target_percent=2)")
    );
    assert!(draft.changed());

    let typed = draft.code().replace("target_percent=2", "target_percent=3");
    draft.type_code(typed);
    assert_eq!(slot_value(&draft, buy, "target").as_deref(), Some("3"));
    assert_eq!(
        slot_value(&draft, buy, "target_in").as_deref(),
        Some("percent")
    );

    draft.set(buy, "stop_in", "none").unwrap();
    assert_eq!(slot_value(&draft, buy, "stop"), None);
    draft.set(buy, "stop_in", "price").unwrap();
    assert_eq!(slot_value(&draft, buy, "stop").as_deref(), Some("close"));
}

#[test]
fn a_refused_box_changes_nothing_and_says_why() {
    let mut draft = draft(CROSS);
    let before = draft.code().to_owned();
    let buy = "/rules/0/action/if/do/0";
    for (place, slot, text) in [
        (buy, "stop", ""),
        (buy, "stop", "2 *"),
        (buy, "size", "lots_of_it"),
        ("/settings/0", "value", "nine"),
        ("/settings/0", "value", "51"),
        ("/settings/0", "name", "2nd"),
        ("/settings/0", "name", "slow"),
        ("/settings/0", "name", "close"),
        ("/exits", "square_off", "25:00"),
        ("/exits", "open_entries", ""),
        ("/prices", "candle", "5"),
        ("/prices", "name", " "),
    ] {
        let why = draft.set(place, slot, text).unwrap_err();
        assert!(!why.is_empty(), "{place} {slot}");
        assert_eq!(draft.code(), before);
    }
    assert!(!draft.can_undo());
}

#[test]
fn a_new_name_is_used_everywhere() {
    let mut draft = draft(CROSS);
    draft.set("/remembered/0", "name", "count").unwrap();
    draft.set("/settings/0", "name", "period").unwrap();
    assert!(!draft.code().contains("entries"));
    assert!(draft.code().contains("quick = ema(close, period)"));
    assert!(draft.code().contains("count = count + 1"));
}

#[test]
fn conditions_are_changed_one_by_one() {
    let mut draft = draft(CROSS);
    let when = "/rules/0";
    draft.set(when, "op:0", "crosses_below").unwrap();
    draft.set(when, "right:1", "fast").unwrap();
    draft.set(when, "join", "any").unwrap();
    draft.add_condition(when).unwrap();
    assert!(
        draft
            .code()
            .contains("if crosses_below(quick, slow) or entries < fast or close > open:")
    );
    draft.drop_condition(when, 1).unwrap();
    draft.drop_condition(when, 0).unwrap();
    assert!(draft.code().contains("if close > open:"));
    assert!(draft.drop_condition(when, 0).is_err());

    let other = "/rules/0/action/if/otherwise_if/0";
    draft.set(other, "op:0", "true").unwrap_err();
    draft.set(other, "left:0", "slow - 1").unwrap();
    assert!(draft.code().contains("elif slow - 1 < slow:"));
}

#[test]
fn blocks_are_added_where_they_belong() {
    let mut draft = draft(CROSS);
    // Inside a question, after a step, at the end.
    assert_eq!(
        draft.add(New::Close, Some("/rules/1")).unwrap(),
        "/rules/1/action/if/do/1"
    );
    assert_eq!(
        draft
            .add(New::Protect, Some("/rules/0/action/if/do/0"))
            .unwrap(),
        "/rules/0/action/if/do/1"
    );
    assert_eq!(
        draft
            .add(New::Buy, Some("/rules/0/action/if/otherwise"))
            .unwrap(),
        "/rules/0/action/if/otherwise/1"
    );
    assert_eq!(draft.add(New::If, None).unwrap(), "/rules/2");
    assert_eq!(draft.add(New::Setting, None).unwrap(), "/settings/1");
    assert_eq!(draft.add(New::Value, None).unwrap(), "/calculations/2");
    assert_eq!(draft.add(New::Kept, None).unwrap(), "/remembered/1");
    // A further question, and what to do when none is true.
    assert_eq!(draft.also("/rules/2"), [New::ElseIf, New::Else]);
    let branch = draft.add(New::ElseIf, Some("/rules/2")).unwrap();
    assert_eq!(branch, "/rules/2/action/if/otherwise_if/0");
    assert_eq!(draft.also(&branch), [New::ElseIf, New::Else]);
    assert_eq!(
        draft.add(New::Else, Some(&branch)).unwrap(),
        "/rules/2/action/if/otherwise/0"
    );
    assert_eq!(draft.also("/rules/2"), [New::ElseIf]);
    assert!(draft.also("/rules/2/action/if/otherwise/0").is_empty());
    for new in New::ALWAYS {
        let place = draft.add(new, None).unwrap();
        assert!(draft.has(&place), "{new:?} {place}");
        assert!(!draft.boxes(&place).is_empty(), "{new:?} {place}");
    }
}

#[test]
fn a_new_strategy_can_take_any_block_first() {
    for new in New::ALWAYS {
        let mut draft = Draft::open(&StrategyFile::new("Mine", CandleSize::Minutes(5)));
        assert_eq!(draft.add(new, None).err(), None, "{new:?}");
    }
}

#[test]
fn a_block_is_moved_and_removed() {
    let mut draft = draft(CROSS);
    assert_eq!(draft.beside("/rules/0", true), None);
    assert_eq!(draft.shift("/rules/0", false).unwrap(), "/rules/1");
    assert_eq!(draft.beside("/rules/1", false), None);
    assert!(
        draft
            .rows()
            .iter()
            .any(|row| row.place == "/rules/0" && row.detail == "new_day")
    );

    // A value still used stays.
    assert!(!draft.remove("/calculations/1").unwrap_err().is_empty());
    draft.remove("/rules/1").unwrap();
    draft.remove("/calculations/1").unwrap();
    assert!(!draft.can_remove(place::EXITS));
    assert!(draft.can_remove("/rules/0"));
}

#[test]
fn a_mistake_in_the_code_keeps_the_last_good_blocks() {
    let mut draft = draft(CROSS);
    let rows = draft.rows();
    draft.type_code(CROSS.replace("ema(close, 21)", "ema(close, "));
    assert_eq!(draft.mistakes().len(), 1);
    assert_eq!(draft.rows(), rows);
    assert!(draft.to_save().is_none());
    // The blocks can't overwrite what is being typed.
    assert_eq!(
        draft.set("/settings/0", "value", "10").unwrap_err(),
        w::FIX_CODE
    );
    draft.type_code(CROSS.replace("ema(close, 21)", "emaa(close, 21)"));
    assert_eq!(draft.mistakes()[0].line, Some(6));
    draft.type_code(CROSS.replace("21", "34"));
    assert!(draft.mistakes().is_empty());
    assert_eq!(
        slot_value(&draft, "/calculations/1", "value").as_deref(),
        Some("ema(close, 34)")
    );
}

#[test]
fn a_run_of_typing_is_taken_back_at_once() {
    let mut draft = draft(CROSS);
    for text in ["1", "10", "10.5"] {
        draft.set("/rules/0/action/if/do/0", "stop", text).unwrap();
    }
    draft.set("/settings/0", "value", "12").unwrap();
    draft.undo();
    assert_eq!(
        slot_value(&draft, "/settings/0", "value").as_deref(),
        Some("9")
    );
    draft.undo();
    assert_eq!(draft.code(), CROSS);
    assert!(!draft.can_undo() && !draft.changed());
    draft.redo();
    draft.redo();
    assert!(!draft.can_redo());
    assert_eq!(
        slot_value(&draft, "/settings/0", "value").as_deref(),
        Some("12")
    );
}

#[test]
fn a_save_leaves_later_changes_unsaved() {
    let mut draft = draft(CROSS);
    draft.set("/settings/0", "value", "12").unwrap();
    let sent = draft.to_save().unwrap().clone();
    draft.set("/settings/0", "value", "13").unwrap();
    draft.was_saved(&sent);
    assert!(draft.changed());
    draft.undo();
    draft.type_code(CROSS.replace("setting(9", "setting(  12"));
    draft.was_saved(&sent);
    assert!(!draft.changed());
}

#[test]
fn the_words_offered_start_with_the_strategys_own() {
    let known = draft(CROSS).known();
    let names: Vec<&str> = known.iter().map(|word| word.name.as_str()).collect();
    assert_eq!(names[..5], ["fast", "quick", "slow", "entries", "open"]);
    let ema = known.iter().find(|word| word.name == "ema").unwrap();
    assert_eq!(ema.insert, "ema(");
    assert!(ema.help.starts_with("(source, period)"));
}

const LEVELS: &str = r#"strategy("Levels", candle="5m", holding="intraday")

highs = list("number")
days = list("yes_no")

exits(square_off="15:15", losing_days=3)

def on_candle():
    highs.add(high)
    highs.insert(0, low)
    highs.replace(-1, close)
    days.add(close > open)
    if list_size(highs) > 20:
        highs.remove(0)
    if close > list_highest(highs):
        buy(lots=1)
    highs.sort(down=True)
    highs.reverse()
    highs.fill(3, close)
    highs.copy(highs, 0, 2)
    days.clear()
"#;

#[test]
fn a_value_can_read_another_instrument() {
    let mut draft = draft(
        "strategy(\"Index\", candle=\"15m\", holding=\"overnight\")\n\nfast = ema(close, 9)\n\ndef on_candle():\n    if fast > 0:\n        buy(lots=1)\n",
    );
    let place = "/calculations/0";
    draft.set(place, "other", "NSE_INDEX:NIFTY").unwrap();
    assert!(
        draft
            .code()
            .contains("fast = other(\"NSE_INDEX:NIFTY\", \"15m\", ema(close, 9))")
    );
    draft.set(place, "larger", "1mo").unwrap();
    assert!(
        draft
            .code()
            .contains("fast = other(\"NSE_INDEX:NIFTY\", \"1mo\", ema(close, 9))")
    );
    assert!(
        draft
            .rows()
            .iter()
            .any(|row| row.detail.contains("NSE_INDEX:NIFTY 1mo"))
    );
    assert_eq!(
        draft.set(place, "other", "NIFTY"),
        Err(w::BAD_OTHER.to_owned())
    );
    draft.set(place, "larger", "").unwrap();
    assert!(draft.code().contains("other(\"NSE_INDEX:NIFTY\", \"15m\""));
    draft.set(place, "other", "").unwrap();
    assert!(draft.code().contains("fast = ema(close, 9)"));
}

#[test]
fn a_list_is_shown_and_changed_as_blocks() {
    let mut draft = draft(LEVELS);
    let rows: Vec<String> = draft
        .rows()
        .into_iter()
        .map(|row| format!("{} {}", row.lead, row.detail).trim().to_owned())
        .collect();
    for words in [
        "Lists the rules keep",
        "highs numbers",
        "days yes or no",
        "Change a list highs: add high at the end",
        "Change a list highs: put low in at place 0",
        "Change a list highs: make place -1 hold close",
        "Change a list highs: take out place 0",
        "Change a list highs: order it, largest first",
        "Change a list highs: turn it round",
        "Change a list highs: hold close, 3 times",
        "Change a list highs: hold what highs has from place 0 to 2",
        "Change a list days: empty it",
        "Exits for every entry close everything at 15:15, stop after 3 losing days in a row",
    ] {
        assert!(rows.iter().any(|row| row == words), "{words}: {rows:#?}");
    }
    // Every box takes back what it holds.
    for row in draft.rows().iter().filter(|row| !row.place.is_empty()) {
        for slot in draft.boxes(&row.place).iter().flat_map(|line| &line.slots) {
            let mut same = draft.clone();
            assert_eq!(same.set(&row.place, &slot.id, &slot.value), Ok(()));
            assert_eq!(same.code(), draft.code(), "{} {}", row.place, slot.id);
        }
    }
    // What is changed stays when how it is changed does not use less of it.
    draft.set("/rules/0", "how", "insert").unwrap();
    assert!(draft.code().contains("highs.insert(0, high)"));
    draft.set("/rules/0", "how", "sort_down").unwrap();
    assert!(
        draft
            .code()
            .contains("    highs.sort(down=True)\n    highs.insert(0, low)")
    );
    // A new name goes everywhere.
    draft.set("/lists/0", "name", "tops").unwrap();
    assert!(!draft.code().contains("highs"), "{}", draft.code());
    draft.set("/exits", "losing_days", "").unwrap();
    assert!(!draft.code().contains("losing_days"));
    // What is not a list is refused, and a list still used stays.
    assert!(draft.set("/rules/0", "list", "nothing").is_err());
    assert!(draft.remove("/lists/0").is_err());
    assert!(draft.known().iter().any(|word| word.name == "tops"));
}

#[test]
fn an_entry_picks_an_option_and_the_others_follow() {
    let mut draft = draft(
        "strategy(\"Index\", candle=\"5m\", holding=\"intraday\")\n\nfar = setting(2, min=0, max=10)\n\ndef on_candle():\n    if close > open:\n        buy(money=50000, id=\"up\")\n    else:\n        sell(lots=2, id=\"down\")\n",
    );
    let up = "/rules/0/action/if/do/0";
    let down = "/rules/0/action/if/otherwise/0";
    draft.set(up, "option", "call").unwrap();
    let code = draft.code().to_owned();
    for line in [
        "buy(lots=1, option=call(0, \"week\"), id=\"up\")",
        "sell(lots=2, option=call(0, \"week\"), id=\"down\")",
    ] {
        assert!(code.contains(line), "{code}");
    }
    // Once all pick one, each is its own.
    draft.set(down, "option", "put").unwrap();
    draft.set(down, "strikes", "far").unwrap();
    draft.set(down, "expiry", "next_month").unwrap();
    assert!(draft.code().contains("option=put(far, \"next_month\")"));
    assert!(
        draft
            .rows()
            .iter()
            .any(|row| row.detail == "2 lots, put far strikes out, next month")
    );
    // A setting's new name reaches the strikes.
    draft.set("/settings/0", "name", "away").unwrap();
    assert!(draft.code().contains("option=put(away, "));
    // What is added fits what is there.
    draft.add(New::Buy, Some(down)).unwrap();
    assert_eq!(draft.code().matches("option=").count(), 3);
    draft.set(up, "option", "").unwrap();
    assert!(!draft.code().contains("option="));
}
