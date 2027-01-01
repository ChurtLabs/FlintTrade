//! Hiding what the user's money amounts to, for a shared screen or a picture
//! of it: every rupee amount, price and quantity on the widgets and windows
//! about the user's own account shows as dots. Percentages, times, symbols
//! and strikes stay. Nothing else changes: orders, limits and the engine
//! never see the hidden text.
//!
//! The words are changed on the screen's own data just before it is drawn
//! ([`hide`]), so a widget only says that it shows the account's amounts
//! ([`crate::screen_host::ScreenPanel::shows_amounts`]).

use flinttrade_screens::tracking::{Screen, board::Body};
use gpui_kit::{App, Global};
use serde_json::Value;

/// What stands in an amount's place.
pub const DOTS: &str = "••••";

/// Fields that are never words on the screen.
const NOT_WORDS: [&str; 6] = ["id", "key", "press", "url", "group", "body"];

/// Whether amounts are hidden now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Hidden(bool);
impl Global for Hidden {}

/// Hides amounts from now on, or shows them again.
pub fn set(hidden: bool, cx: &mut App) {
    cx.set_global(Hidden(hidden));
}

/// Whether amounts are hidden.
#[must_use]
pub fn hidden(cx: &App) -> bool {
    cx.try_global::<Hidden>().is_some_and(|h| h.0)
}

/// `text` with each amount in it as [`DOTS`].
#[must_use]
pub fn words(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        let joined = i > 0 && (chars[i - 1].is_alphanumeric() || ":/.,".contains(chars[i - 1]));
        match (!joined).then(|| amount(&chars, i)).flatten() {
            Some(end) => {
                out.push_str(DOTS);
                i = end;
            }
            None => {
                out.push(chars[i]);
                i += 1;
            }
        }
    }
    out
}

/// Where the amount that starts at `from` ends, when one does.
fn amount(chars: &[char], from: usize) -> Option<usize> {
    let at = |i: usize| chars.get(i).copied().unwrap_or(' ');
    let mut i = from;
    let mut is_money = false;
    while matches!(at(i), '+' | '-' | '\u{2212}' | '₹') {
        is_money = true;
        i += 1;
    }
    if !at(i).is_ascii_digit() {
        return None;
    }
    while at(i).is_ascii_digit() || (matches!(at(i), ',' | '.') && at(i + 1).is_ascii_digit()) {
        is_money |= !at(i).is_ascii_digit();
        i += 1;
    }
    let rest: String = chars[i..].iter().take(4).collect();
    // A percentage, a clock time, a date, a version or a strike.
    let other = at(i).is_alphanumeric()
        || matches!(at(i), '%' | ':' | '/')
        || [" CE", " PE", " cal", " put", " %"]
            .iter()
            .any(|s| rest.starts_with(s));
    if other || !is_money {
        return None;
    }
    // The size goes with it: `1.25 Cr` is one amount.
    for size in [" L", " Cr"] {
        let size_len = size.chars().count();
        let found = chars[i..].iter().take(size_len).copied().eq(size.chars());
        if found && !at(i + size_len).is_alphanumeric() {
            return Some(i + size_len);
        }
    }
    Some(i)
}

/// `screen` with the account's amounts hidden.
#[must_use]
pub fn hide(mut screen: Screen) -> Screen {
    if let Screen::Board(board) = &mut screen
        && let Body::Table(table) = &mut board.body
    {
        // A plain count of units is an amount too, in a column of figures.
        for row in &mut table.rows {
            for (cell, column) in row.iter_mut().zip(&table.columns).skip(1) {
                let figure = cell.text.contains(|c: char| c.is_ascii_digit())
                    && !cell.text.contains(['%', ':']);
                if figure && (column.numbers || column.end) {
                    DOTS.clone_into(&mut cell.text);
                }
            }
        }
    }
    let Ok(mut value) = serde_json::to_value(&screen) else {
        return screen;
    };
    walk(&mut value);
    serde_json::from_value(value).unwrap_or(screen)
}

fn walk(value: &mut Value) {
    match value {
        Value::String(text) => *text = words(text),
        Value::Array(all) => all.iter_mut().for_each(walk),
        // A box the user types in: what is in it is sent back when a button
        // is pressed, so it stays as it is.
        Value::Object(of) if of.contains_key("masked") => {}
        Value::Object(of) => {
            for (name, value) in of.iter_mut() {
                if !NOT_WORDS.contains(&name.as_str()) || !value.is_string() {
                    walk(value);
                }
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flinttrade_screens::tracking::{
        board::{Board, Cell, Column, Summary, Table},
        options::Figure,
    };

    #[::core::prelude::v1::test]
    fn amounts_go_and_everything_else_stays() {
        for (text, shown) in [
            ("₹1,25,000.50", "••••"),
            ("-₹2,345.00", "••••"),
            ("+1,234.50", "••••"),
            ("₹1.25 Cr", "••••"),
            ("₹500 of ₹1,000 used", "•••• of •••• used"),
            ("Up ₹12.50 today.", "Up •••• today."),
            ("+1.25%", "+1.25%"),
            ("Read at 10:41:00 IST", "Read at 10:41:00 IST"),
            ("NIFTY 22 Dec 26,000 CE", "NIFTY 22 Dec 26,000 CE"),
            ("NIFTY22DEC2626000CE", "NIFTY22DEC2626000CE"),
            ("22-12-2026", "22-12-2026"),
            ("3 positions", "3 positions"),
            ("—", "—"),
        ] {
            assert_eq!(words(text), shown, "{text}");
        }
    }

    #[::core::prelude::v1::test]
    fn a_board_keeps_its_rows_and_buttons() {
        let board = Board {
            summary: Some(Summary {
                label: "P&L of 1 open position".into(),
                value: "+₹1,250.00".into(),
                parts: vec![Figure::new("Open", "+1,250.00")],
                ..Summary::default()
            }),
            body: Body::Table(Table {
                columns: ["Symbol", "Net", "Change", ""]
                    .into_iter()
                    .map(|title| Column {
                        title: title.into(),
                        end: title != "Symbol",
                        ..Column::default()
                    })
                    .collect(),
                rows: vec![vec![
                    Cell::plain("NIFTY22DEC2626000CE"),
                    Cell::plain("65"),
                    Cell::plain("+1.20%"),
                    Cell {
                        press: Some("close:NFO:X:1,250.00".into()),
                        ..Cell::plain("Close")
                    },
                ]],
            }),
            ..Board::default()
        };
        let Screen::Board(shown) = hide(Screen::Board(board)) else {
            panic!("a board");
        };
        let summary = shown.summary.expect("summary");
        assert_eq!(summary.value, DOTS);
        assert_eq!(summary.label, "P&L of 1 open position");
        assert_eq!(summary.parts[0].value, DOTS);
        let Body::Table(table) = shown.body else {
            panic!("a table");
        };
        let text: Vec<&str> = table.rows[0].iter().map(|c| c.text.as_str()).collect();
        assert_eq!(text, vec!["NIFTY22DEC2626000CE", DOTS, "+1.20%", "Close"]);
        assert_eq!(
            table.rows[0][3].press.as_deref(),
            Some("close:NFO:X:1,250.00")
        );
    }
}
