//! Building the pages NSH draws for the desk's windows and its simplest
//! widgets ([`flinttrade_screens::tracking::page`]): short names for the
//! blocks and controls, so a window's page reads top to bottom as the
//! window does. Every word comes from the caller, from
//! `flinttrade_view`.

use flinttrade_screens::tracking::{
    Tone,
    board::{Cell, Column, Table},
    page::{
        Block, Choice, Control, Field, LogLine, Look, MenuGroup, NotedField, Page, Part,
        StoryEntry, Tile,
    },
    prose::Para,
};
use flinttrade_view::system::{Line, Tone as StateTone};

use crate::screen_host::tone;

/// A page being put together, block by block.
#[derive(Default)]
pub struct Builder {
    page: Page,
}

impl Builder {
    /// A window's page.
    #[must_use]
    pub fn window() -> Self {
        Self::default()
    }

    /// A widget's page: closer together.
    #[must_use]
    pub fn widget() -> Self {
        Self {
            page: Page {
                dense: true,
                ..Page::default()
            },
        }
    }

    /// The window's parts, down its left side.
    pub fn menu(&mut self, menu: Vec<MenuGroup>) -> &mut Self {
        self.page.menu = menu;
        self
    }

    /// The page.
    #[must_use]
    pub fn finish(self) -> Page {
        self.page
    }

    /// Names the screen this is, so another one starts at its top.
    pub fn place(&mut self, name: impl Into<String>) -> &mut Self {
        self.page.place = name.into();
        self
    }

    /// Adds `part` as block `id`.
    pub fn add(&mut self, id: impl Into<String>, part: Part) -> &mut Self {
        self.page.blocks.push(Block::new(id, part));
        self
    }

    /// The window's title.
    pub fn title(&mut self, id: &str, words: &str) -> &mut Self {
        self.add(
            id,
            Part::Title {
                text: words.to_owned(),
            },
        )
    }

    /// A section's heading, with `aside` beside it.
    pub fn heading(&mut self, id: &str, words: &str, aside: Option<String>) -> &mut Self {
        self.add(
            id,
            Part::Heading {
                text: words.to_owned(),
                aside,
            },
        )
    }

    /// A line in the body size.
    pub fn text(&mut self, id: &str, words: impl Into<String>, tone: Tone) -> &mut Self {
        self.add(
            id,
            Part::Text {
                text: words.into(),
                tone,
                small: false,
                mono: false,
            },
        )
    }

    /// A small, quiet line.
    pub fn quiet(&mut self, id: &str, words: impl Into<String>) -> &mut Self {
        self.small(id, words, Tone::Muted)
    }

    /// A small line in `tone`.
    pub fn small(&mut self, id: &str, words: impl Into<String>, tone: Tone) -> &mut Self {
        self.add(
            id,
            Part::Text {
                text: words.into(),
                tone,
                small: true,
                mono: false,
            },
        )
    }

    /// A small line in the warning colour.
    pub fn warning(&mut self, id: &str, words: impl Into<String>) -> &mut Self {
        self.small(id, words, Tone::Warn)
    }

    /// A heading and how to fill the page, centred.
    pub fn empty(&mut self, id: &str, heading: &str, detail: &str) -> &mut Self {
        self.add(
            id,
            Part::Empty {
                heading: heading.to_owned(),
                detail: detail.to_owned(),
            },
        )
    }

    /// Figures in tiles.
    pub fn tiles(&mut self, id: &str, lines: &[Line]) -> &mut Self {
        self.add(
            id,
            Part::Tiles {
                tiles: lines
                    .iter()
                    .map(|l| Tile {
                        label: l.label.to_owned(),
                        value: l.value.clone(),
                        tone: state_tone(l.tone),
                        detail: l.detail.clone(),
                    })
                    .collect(),
            },
        )
    }

    /// A row of controls.
    pub fn controls(&mut self, id: &str, controls: Vec<Control>) -> &mut Self {
        self.add(id, Part::Controls { controls })
    }

    /// A table.
    pub fn table(&mut self, id: &str, table: Table) -> &mut Self {
        self.add(id, Part::Table { table })
    }

    /// A box to type in.
    pub fn field(&mut self, id: &str, field: Field) -> &mut Self {
        self.add(id, Part::Field { field })
    }

    /// Boxes to type in, side by side.
    pub fn pair(&mut self, id: &str, boxes: Vec<NotedField>) -> &mut Self {
        self.add(id, Part::Pair { boxes })
    }

    /// Cards to choose from.
    pub fn choices(&mut self, id: &str, choices: Vec<Choice>) -> &mut Self {
        self.add(id, Part::Choices { choices })
    }

    /// One large figure with what it means beside it.
    pub fn figure(&mut self, id: &str, value: &str, words: &str, tone: Tone) -> &mut Self {
        self.add(
            id,
            Part::Figure {
                value: value.to_owned(),
                text: words.to_owned(),
                tone,
            },
        )
    }

    /// The steps over a window gone through in order, `at` being done.
    pub fn steps(&mut self, steps: &[&str], at: usize) -> &mut Self {
        let guide = self.page.guide.get_or_insert_default();
        guide.steps = steps.iter().map(|&s| s.to_owned()).collect();
        guide.at = at;
        self
    }

    /// The buttons under it: the way back at the left, the way on at the
    /// right with the main one last.
    pub fn foot(&mut self, back: Vec<Control>, go: Vec<Control>) -> &mut Self {
        let guide = self.page.guide.get_or_insert_default();
        guide.back = back;
        guide.go = go;
        self
    }

    /// What happened and why, newest first.
    pub fn story(&mut self, id: &str, entries: Vec<StoryEntry>) -> &mut Self {
        self.add(id, Part::Story { entries })
    }

    /// Text to read.
    pub fn prose(&mut self, id: &str, paras: Vec<Para>) -> &mut Self {
        self.add(id, Part::Prose { paras })
    }

    /// Log lines.
    pub fn lines(&mut self, id: &str, lines: Vec<LogLine>) -> &mut Self {
        self.add(id, Part::Lines { lines })
    }

    /// Labelled figures, one a row, as a two-column table.
    pub fn line_list(&mut self, id: &str, lines: &[Line]) -> &mut Self {
        let rows = lines
            .iter()
            .map(|l| {
                vec![
                    Cell::toned(l.label, Tone::Muted),
                    noted(l.value.clone(), l.detail.clone(), state_tone(l.tone)),
                ]
            })
            .collect();
        self.table(
            id,
            Table {
                columns: vec![column("", 220.0, false), column("", 200.0, true)],
                rows,
            },
        )
    }

    /// A line across.
    pub fn rule(&mut self, id: &str) -> &mut Self {
        self.add(id, Part::Rule)
    }
}

/// A button.
#[must_use]
pub fn button(id: &str, label: &str, look: Look, disabled: bool) -> Control {
    Control::Button {
        id: id.to_owned(),
        label: label.to_owned(),
        look,
        disabled,
    }
}

/// A tab.
#[must_use]
pub fn tab(id: &str, label: &str, chosen: bool) -> Control {
    Control::Tab {
        id: id.to_owned(),
        label: label.to_owned(),
        chosen,
    }
}

/// Words between controls.
#[must_use]
pub fn note(words: impl Into<String>, tone: Tone) -> Control {
    Control::Note {
        text: words.into(),
        tone,
    }
}

/// A column `title` at least `width` wide, taking the room left when it
/// grows.
#[must_use]
pub fn column(title: &str, width: f32, grow: bool) -> Column {
    Column {
        title: title.to_owned(),
        width,
        grow,
        ..Column::default()
    }
}

/// A column of figures, at the right of its room.
#[must_use]
pub fn figure(title: &str, width: f32) -> Column {
    let mut c = column(title, width, false);
    c.end = true;
    c.numbers = true;
    c
}

/// A cell with a quiet second line.
#[must_use]
pub fn noted(text: impl Into<String>, note: Option<String>, tone: Tone) -> Cell {
    Cell {
        text: text.into(),
        tone,
        note,
        press: None,
    }
}

/// The colour of a state's tone on a page.
#[must_use]
pub const fn state_tone(t: StateTone) -> Tone {
    tone(t)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use serde_json::Value;

    /// What `draw` puts on a window's page.
    pub fn drawn(draw: impl FnOnce(&mut Builder)) -> Page {
        let mut b = Builder::window();
        draw(&mut b);
        b.finish()
    }

    fn walk(value: &Value, see: &mut impl FnMut(&serde_json::Map<String, Value>)) {
        match value {
            Value::Array(list) => list.iter().for_each(|v| walk(v, see)),
            Value::Object(map) => {
                see(map);
                map.values().for_each(|v| walk(v, see));
            }
            _ => {}
        }
    }

    /// Everything a page says, from its top.
    pub fn words(page: &Page) -> Vec<String> {
        const SAID: [&str; 7] = [
            "text", "label", "value", "note", "title", "detail", "heading",
        ];
        let mut found = Vec::new();
        walk(&serde_json::to_value(page).expect("json"), &mut |map| {
            found.extend(
                SAID.iter()
                    .filter_map(|key| map.get(*key)?.as_str())
                    .map(str::to_owned),
            );
        });
        found
    }

    /// The ids of its buttons, from its top.
    pub fn buttons(page: &Page) -> Vec<String> {
        let mut found = Vec::new();
        walk(&serde_json::to_value(page).expect("json"), &mut |map| {
            if map.contains_key("disabled") && map.contains_key("label") {
                found.extend(map["id"].as_str().map(str::to_owned));
            }
        });
        found
    }

    #[::core::prelude::v1::test]
    fn a_built_page_keeps_its_blocks_in_order_with_their_ids() {
        let mut b = Builder::widget();
        b.heading("h", "Scan alerts", Some("0".into()))
            .quiet("q", "None now")
            .rule("r");
        let page = b.finish();
        assert!(page.dense);
        let ids: Vec<&str> = page.blocks.iter().map(|b| b.id.as_str()).collect();
        assert_eq!(ids, ["h", "q", "r"]);
    }
}
