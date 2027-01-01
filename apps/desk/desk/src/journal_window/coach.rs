//! The Coach tab: the person's own AI looks at the scores of the days shown.
//! What would be sent is shown first, and nothing it says does anything by
//! itself.

use flinttrade_screens::tracking::{
    Tone,
    board::{Cell, Table},
    page::{Control, Look},
};
use flinttrade_view::{
    helper::{self, Coaching, Mood},
    journal::Journal,
    words::helper as w,
};

use super::press;
use crate::{
    helper_ask::HelperAsk,
    page::{Builder, button, column},
};

/// Draws it for `journal`, which has fills.
pub fn coach(b: &mut Builder, journal: &Journal, ask: &HelperAsk, with_note: bool) {
    match helper::mood(journal) {
        Some(Mood::Careful) => b.warning("mood", w::MOOD_WARNING),
        Some(Mood::Pause) => b.warning("mood", w::MOOD_STOP),
        None => b,
    };
    if !journal.performance().scored {
        b.quiet("coach-none", w::COACH_NEEDS_TRADES);
        return;
    }
    if ask.open() {
        ask.blocks(b);
        return;
    }
    if let Some(told) = ask.told() {
        match helper::coaching(&told.text) {
            Some(said) => answer(b, &said, |text| ask.is_kept(text)),
            None => {
                b.warning("coach-unread", w::NOT_READ);
            }
        }
        b.quiet("coach-by", w::answered_by(&told.model));
    } else {
        b.text("coach-about", w::COACH_ABOUT, Tone::Plain);
    }
    // What went wrong, if anything did.
    ask.blocks(b);
    let again = ask.told().is_some();
    b.controls(
        "coach-look",
        vec![
            button(
                press::COACH,
                if again { w::AGAIN } else { w::COACH_LOOK },
                if again { Look::Outline } else { Look::Primary },
                false,
            ),
            Control::Switch {
                id: press::WITH_NOTE.to_owned(),
                label: w::WITH_NOTE.to_owned(),
                on: with_note,
            },
        ],
    )
    .quiet("coach-note", w::WITH_NOTE_DETAIL);
}

/// What the coach said, each thing to remember with its button.
fn answer(b: &mut Builder, said: &Coaching, kept: impl Fn(&str) -> bool) {
    b.text("coach-summary", said.summary.clone(), Tone::Plain);
    let mut list = |id: &str, heading: &str, points: &[String], keep: Option<&str>| {
        if points.is_empty() {
            return;
        }
        let rows = points.iter().enumerate().map(|(i, point)| {
            let mut row = vec![Cell::plain(point.clone())];
            if let Some(press) = keep {
                row.push(if kept(point) {
                    Cell::toned(w::REMEMBERED, Tone::Good)
                } else if point.chars().count() > helper::LONGEST_NOTE {
                    Cell::plain("")
                } else {
                    Cell::press(w::REMEMBER, format!("{press}{i}"))
                });
            }
            row
        });
        let mut columns = vec![column("", 420.0, true)];
        columns.extend(keep.map(|_| column("", 130.0, false)));
        let rows = rows.collect();
        b.heading(&format!("{id}-heading"), heading, None)
            .table(id, Table { columns, rows });
    };
    list("coach-strengths", w::STRENGTHS, &said.strengths, None);
    list("coach-patterns", w::PATTERNS, &said.patterns, None);
    list("coach-next", w::NEXT, &said.next, Some(press::KEEP));
    if !said.next.is_empty() {
        b.quiet("coach-keep", w::REMEMBER_DETAIL);
    }
}

#[cfg(test)]
mod tests {
    use flinttrade_screens::tracking::page::Part;

    use super::*;

    #[::core::prelude::v1::test]
    fn only_what_to_try_can_be_remembered() {
        let said = Coaching {
            summary: "A fair week.".to_owned(),
            strengths: vec!["Small losses.".to_owned()],
            patterns: Vec::new(),
            next: vec!["Stop after two losses.".to_owned(), "x".repeat(301)],
        };
        let cells = |kept: bool| {
            let mut b = Builder::window();
            answer(&mut b, &said, |_| kept);
            let page = b.finish();
            assert!(!page.blocks.iter().any(|one| one.id == "coach-patterns"));
            let next = page.blocks.iter().find(|one| one.id == "coach-next");
            let Some(Part::Table { table }) = next.map(|one| &one.part) else {
                panic!("the list");
            };
            let press = |row: &Vec<Cell>| row[1].press.clone();
            table.rows.iter().map(press).collect::<Vec<_>>()
        };
        // Too long to be a note.
        assert_eq!(cells(false), [Some(format!("{}0", press::KEEP)), None]);
        assert_eq!(cells(true), [None, None]);
    }
}
