//! Newer rule and charge tables used in place of the built-in ones.
//!
//! The tables are chosen once in a program's life, so what changes that is in
//! one test, and the others only build and refuse sets of files.

use flinttrade_core::orders::rule_files::{NAMES, Published, RuleFiles, built_in, built_in_number};
use flinttrade_core::orders::{OrderError, charges, lots, rules};
use serde_json::{Value, json};

fn unchanged() -> Vec<(String, String)> {
    NAMES
        .iter()
        .map(|name| ((*name).to_owned(), built_in(name).unwrap().to_owned()))
        .collect()
}

/// Every file as built in, but for one that `change` was made to.
fn changed(name: &str, change: impl FnOnce(&mut Value)) -> Vec<(String, String)> {
    let mut files = unchanged();
    let (_, text) = files.iter_mut().find(|(file, _)| file == name).unwrap();
    let mut table = serde_json::from_str(text).unwrap();
    change(&mut table);
    *text = table.to_string();
    files
}

fn refused(files: Vec<(String, String)>) -> String {
    match RuleFiles::new(files) {
        Err(OrderError::TableInvalid { table, detail }) => format!("{table}: {detail}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_built_in_files_are_a_whole_set() {
    assert!(RuleFiles::new(unchanged()).is_ok());
    // A file a later version added is no concern of this one.
    let mut more = unchanged();
    more.push(("later.json".to_owned(), "?".to_owned()));
    assert!(RuleFiles::new(more).is_ok());
}

#[test]
fn a_published_set_is_one_file_with_its_number() {
    assert!(built_in_number().unwrap() >= 1);
    let files: Value = unchanged()
        .into_iter()
        .map(|(name, text)| (name, json!(text)))
        .collect::<serde_json::Map<_, _>>()
        .into();
    let published: Published =
        serde_json::from_value(json!({"number": 7, "files": files})).unwrap();
    assert_eq!(published.number, 7);
    assert!(RuleFiles::new(published.files).is_ok());
}

#[test]
fn a_missing_or_unreadable_file_refuses_the_whole_set() {
    let mut files = unchanged();
    files.pop();
    assert!(refused(files).contains("missing"));
    for name in NAMES {
        let broken = changed(name, |table| table["version"] = json!(2));
        assert!(refused(broken).starts_with(name), "{name}");
    }
}

#[test]
fn a_check_this_version_does_not_know_refuses_the_set() {
    let files = changed("order_rules.json", |table| {
        table["rules"][0]["check"] = json!("moon_phase");
    });
    assert!(refused(files).starts_with("order_rules.json"));
}

#[test]
fn a_set_may_not_drop_what_this_version_relies_on() {
    let no_rule = changed("order_rules.json", |table| {
        table["rules"].as_array_mut().unwrap().remove(0);
    });
    assert!(refused(no_rule).contains("nse-options-stop-market-discontinued"));

    let no_message = changed("order_rules.json", |table| {
        table["messages"]
            .as_object_mut()
            .unwrap()
            .remove("practice_no_live_price");
    });
    assert!(refused(no_message).contains("practice_no_live_price"));

    let no_lot = changed("lot_sizes.json", |table| {
        table["lots"].as_object_mut().unwrap().remove("GOLD");
    });
    assert!(refused(no_lot).contains("GOLD"));

    let no_tax = changed("indian_charges.json", |table| {
        table["rates"]
            .as_array_mut()
            .unwrap()
            .retain(|row| row["component"] != "stt");
    });
    assert!(refused(no_tax).contains("stt"));

    let no_broker = changed("broker_charges.json", |table| {
        table["brokerage"]
            .as_array_mut()
            .unwrap()
            .retain(|row| row["broker"] != "zerodha");
    });
    assert!(refused(no_broker).contains("zerodha"));
}

#[test]
fn a_newer_set_is_used_from_the_start_and_only_then() {
    let mut files = changed("lot_sizes.json", |table| table["lots"]["GOLD"] = json!(77));
    let rules = files
        .iter_mut()
        .find(|(name, _)| name == "order_rules.json")
        .unwrap();
    rules.1 = rules.1.replace("Connect a broker.", "Connect your broker.");
    let set = RuleFiles::new(files).unwrap();

    assert!(set.clone().use_from_now().is_ok());
    assert_eq!(lots::table().unwrap()["GOLD"], 77);
    assert!(rules::table_text().contains("Connect your broker."));
    assert!(!charges::rates().unwrap().is_empty());
    // Orders were already checked against the first set.
    assert!(set.use_from_now().is_err());
}
