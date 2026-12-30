//! What an order not sent yet will cost, under the ticket and the basket.

use nsh_base::theme;
use nsh_core::prelude::*;
use serde::{Deserialize, Serialize};

/// The estimate, worded by the host. Empty while there is nothing to
/// estimate: no line shows then.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Charges {
    /// The labelled figures: the total, and a break-even when there is one.
    pub figures: Vec<(String, String)>,
    /// What the total is made of, then what to know about it.
    pub notes: Vec<String>,
}

/// The notes, one under another.
pub(super) fn notes(notes: Vec<String>) -> View {
    view()
        .test_id("charges-notes")
        .flex_col()
        .gap_0p5()
        .children(notes.into_iter().map(|note| {
            text(note)
                .text_xs()
                .tabular_nums()
                .text_color(move || theme().muted_foreground)
                .into_element()
        }))
}
