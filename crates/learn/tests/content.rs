//! What every lesson and word must hold, and the lessons' sums checked
//! against FlintTrade's own charges.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use flinttrade_core::Decimal;
use flinttrade_core::codes::Side;
use flinttrade_core::orders::charges::{ChargeExchange, Segment, calculate_leg, round_trip};
use flinttrade_learn::{TraderKind, lessons, lessons_for, words};
use time::Date;

fn learn_folder() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/learn")
}

#[test]
fn every_lesson_file_is_in_the_app_and_in_order() {
    let mut files: Vec<String> = std::fs::read_dir(learn_folder().join("lessons"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    files.sort();
    let built_in: Vec<String> = lessons()
        .unwrap()
        .iter()
        .map(|lesson| format!("{}.md", lesson.id))
        .collect();
    assert_eq!(built_in, files);
}

#[test]
fn every_kind_of_trader_has_a_lesson_of_its_own() {
    for kind in TraderKind::ALL {
        assert_eq!(TraderKind::from_code(kind.code()), Some(kind));
        let own = lessons_for(kind)
            .unwrap()
            .iter()
            .filter(|lesson| !lesson.is_for_everyone())
            .count();
        assert!(own > 0, "{} has no lesson", kind.code());
    }
}

#[test]
fn lessons_are_short_dated_and_free_of_promises() {
    for lesson in lessons().unwrap() {
        let id = lesson.id;
        let text = format!("{}\n{}\n{}", lesson.title, lesson.body, lesson.task);
        let count = text.split_whitespace().count();
        assert!((100..=450).contains(&count), "{id} has {count} words");
        assert!((2..=8).contains(&lesson.minutes), "{id}");
        assert!(!lesson.task.is_empty(), "{id}");
        let date: Vec<&str> = lesson.checked.split('-').collect();
        assert!(
            date.len() == 3 && date[0].len() == 4,
            "{id}: {}",
            lesson.checked
        );
        let lower = text.to_lowercase();
        for banned in [
            "\u{2014}",
            "guaranteed",
            "sure shot",
            "risk-free",
            "risk free",
        ] {
            assert!(!lower.contains(banned), "{id} says {banned:?}");
        }
        for line in lesson.sources.lines() {
            assert!(
                line.starts_with("- [") && line.ends_with(')'),
                "{id}: {line}"
            );
        }
    }
}

fn markdown_files(folder: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            markdown_files(&path, found);
        } else if path.extension().is_some_and(|extension| extension == "md") {
            found.push(path);
        }
    }
}

/// The part of a link after `#` that a heading gets.
fn anchor(heading: &str) -> String {
    heading
        .trim_start_matches('#')
        .trim()
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'))
        .map(|c| if c == ' ' { '-' } else { c })
        .collect()
}

/// A link to another file in the repository, or to a heading in one, must
/// lead somewhere. Covers the lessons and the user guide.
#[test]
fn links_between_files_work() {
    let mut files = Vec::new();
    markdown_files(&learn_folder(), &mut files);
    markdown_files(&learn_folder().join("../guide"), &mut files);
    assert!(files.len() > 40);
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap();
        for link in text.split("](").skip(1) {
            let link = link.split(')').next().unwrap();
            if link.starts_with("https://") {
                continue;
            }
            let (target, heading) = link.split_once('#').unwrap_or((link, ""));
            let path = if target.is_empty() {
                file.clone()
            } else {
                file.parent().unwrap().join(target)
            };
            assert!(path.exists(), "{}: {link}", file.display());
            if !heading.is_empty() {
                let other = std::fs::read_to_string(&path).unwrap();
                let found = other
                    .lines()
                    .any(|line| line.starts_with('#') && anchor(line) == heading);
                assert!(found, "{}: {link}", file.display());
            }
        }
    }
}

#[test]
fn words_are_unique_and_explained() {
    let mut seen = BTreeSet::new();
    for word in words() {
        assert!(
            !word.group.is_empty() && !word.meaning.is_empty(),
            "{word:?}"
        );
        assert!(seen.insert(word.word.to_lowercase()), "{} twice", word.word);
    }
    let rows = std::fs::read_to_string(learn_folder().join("words.md"))
        .unwrap()
        .lines()
        .filter(|line| line.starts_with("| ") && !line.starts_with("| Word |"))
        .count();
    assert_eq!(seen.len(), rows);
}

fn money(text: &str) -> Decimal {
    text.parse().unwrap()
}

/// The day the lessons' charges are worked out for.
fn on() -> Date {
    Date::from_ordinal_date(2026, 362).unwrap()
}

fn charges(segment: Segment, buy: &str, sell: &str, brokerage: &str) -> Decimal {
    let (buy, sell) = round_trip(
        ChargeExchange::Nse,
        segment,
        money(buy),
        money(sell),
        on(),
        money(brokerage),
        1,
    )
    .unwrap();
    buy.total + sell.total
}

fn body(id: &str) -> &'static str {
    lessons()
        .unwrap()
        .iter()
        .find(|lesson| lesson.id == id)
        .unwrap()
        .body
}

/// A rate change makes this fail, which is when lesson 4 needs new sums.
#[test]
fn the_costs_in_lesson_4_are_what_the_app_charges() {
    let text = body("04-what-a-trade-costs");
    for (gross, total) in [
        ("650", charges(Segment::EquityOptions, "6500", "7150", "20")),
        (
            "6500",
            charges(Segment::EquityFutures, "1625000", "1631500", "20"),
        ),
        (
            "1000",
            charges(Segment::EquityDelivery, "50000", "51000", "0"),
        ),
    ] {
        assert!(text.contains(&format!("₹{total}")), "charges are {total}");
        let left = (money(gross) - total).to_string();
        let left = if left.len() > 6 {
            format!("{},{}", &left[..left.len() - 6], &left[left.len() - 6..])
        } else {
            left
        };
        assert!(text.contains(&format!("₹{left}")), "left is {left}");
    }
}

#[test]
fn the_cost_of_a_scalp_in_lesson_12_is_right() {
    let total = charges(Segment::EquityOptions, "6500", "6500", "20");
    assert_eq!(total.round(), money("63"), "{total}");
    assert!(body("12-scalping").contains("about ₹63."));
}

#[test]
fn the_cost_of_the_arbitrage_in_lesson_23_is_right() {
    let leg = |segment, value: &str, side| {
        calculate_leg(
            ChargeExchange::Nse,
            segment,
            money(value),
            side,
            on(),
            Decimal::ZERO,
            1,
        )
        .unwrap()
        .total
    };
    let total = leg(Segment::EquityDelivery, "500000", Side::Buy)
        + leg(Segment::EquityDelivery, "504000", Side::Sell)
        + leg(Segment::EquityFutures, "504000", Side::Sell)
        + leg(Segment::EquityFutures, "504000", Side::Buy);
    assert!(
        body("23-trading-the-gap-between-two-prices").contains("about ₹1,402"),
        "missing"
    );
    assert_eq!(total.round(), money("1402"), "{total}");
}
