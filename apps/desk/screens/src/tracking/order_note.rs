//! The note an order carries to the engine's decision model: why the user
//! places it, in their own words. The order ticket, the Scalper and the
//! basket each show one box for it, the pages' own box ([`page::Field`]),
//! and what is typed goes to the host as [`super::Action::Field`] with the
//! id [`ID`], whose text is never in a log line.

use nsh_core::prelude::*;
use serde::{Deserialize, Serialize};

use super::page::{self, Field, Part};

/// The box's id in [`super::Action::Field`].
pub const ID: &str = "order-note";

/// The box, worded by the host.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrderNote {
    /// Its label.
    pub label: String,
    /// The words in it while empty.
    pub hint: String,
    /// The text it takes when it first shows and each time `reset` moves.
    pub text: String,
    /// When it moves, the box takes `text`.
    pub reset: u64,
}

/// The box `note` holds, for the widget `key`.
pub(super) fn draw(key: String, note: Memo<OrderNote>) -> View {
    let part = computed(move || {
        note.with(|n| {
            Some(Part::Field {
                field: Field {
                    label: Some(n.label.clone()),
                    hint: n.hint.clone(),
                    value: Some(n.text.clone()),
                    reset: n.reset,
                    ..Field::default()
                },
            })
        })
    });
    page::field(key, ID.to_owned(), part)
}
