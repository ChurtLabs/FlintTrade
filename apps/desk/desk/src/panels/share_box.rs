//! The box a widget about one share asks for its code in: always there on
//! an unlinked one, and on a linked one while its colour names no share.

use flinttrade_screens::tracking::{
    Action,
    page::{Field, NotedField},
};
use flinttrade_view::{theme::LinkColour, words::share_box as w};
use gpui_kit::App;

use super::WidgetHandles;
use crate::{
    instrument::Instrument,
    share::{Share, typed},
};

const BOX: &str = "share";
const GO: &str = "share-go";

/// What was typed in it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShareBox {
    text: String,
    wrong: bool,
    emptied: u64,
}

impl ShareBox {
    /// The share asked for, when `action` is Enter in this box and what it
    /// holds names one; the box is empty again then.
    pub fn act(&mut self, action: &Action) -> Option<Share> {
        match action {
            Action::Field { id, text } if id == BOX => {
                self.text.clone_from(text);
                self.wrong = false;
                None
            }
            Action::Press { id } if id == GO => {
                let share = typed(&self.text);
                self.wrong = share.is_none();
                if share.is_some() {
                    self.text.clear();
                    self.emptied += 1;
                }
                share
            }
            _ => None,
        }
    }

    /// The box, when a widget linked by `link` that shows `share` needs it.
    #[must_use]
    pub fn needed(&self, link: LinkColour, share: Option<Share>) -> Option<NotedField> {
        (link == LinkColour::Unlinked || share.is_none()).then(|| NotedField {
            id: BOX.to_owned(),
            field: Field {
                hint: w::HINT.to_owned(),
                value: Some(self.text.clone()),
                error: self.wrong.then(|| w::NOT_A_CODE.to_owned()),
                submit: Some(GO.to_owned()),
                reset: self.emptied,
                ..Field::default()
            },
            note: None,
        })
    }
}

/// Shows `share` to every widget on `link`, when there is a colour.
pub fn share_on_link(h: &WidgetHandles, link: LinkColour, share: Share, cx: &mut App) {
    if link != LinkColour::Unlinked {
        h.links
            .update(cx, |l, cx| l.set(link, Instrument::Share(share), cx));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::share::Listed;

    fn enter(share_box: &mut ShareBox, text: &str) -> Option<Share> {
        let id = BOX.to_owned();
        let text = text.to_owned();
        assert_eq!(share_box.act(&Action::Field { id, text }), None);
        share_box.act(&Action::Press { id: GO.to_owned() })
    }

    #[::core::prelude::v1::test]
    fn enter_names_the_share_and_a_wrong_code_is_said() {
        let mut share_box = ShareBox::default();
        assert_eq!(enter(&mut share_box, "not a code"), None);
        let error = |b: &ShareBox| {
            b.needed(LinkColour::Unlinked, None)
                .and_then(|b| b.field.error)
        };
        assert_eq!(error(&share_box).as_deref(), Some(w::NOT_A_CODE));
        assert_eq!(enter(&mut share_box, "tcs"), Share::new(Listed::Nse, "TCS"));
        assert_eq!(error(&share_box), None);
        let shown = share_box.needed(LinkColour::Unlinked, None).expect("a box");
        assert_eq!(
            (shown.field.value.as_deref(), shown.field.reset),
            (Some(""), 1)
        );
    }

    #[::core::prelude::v1::test]
    fn a_linked_widget_with_a_share_has_no_box() {
        let share = Share::new(Listed::Nse, "TCS");
        let share_box = ShareBox::default();
        let linked = LinkColour::ALL
            .iter()
            .find(|c| **c != LinkColour::Unlinked)
            .expect("a colour");
        assert!(share_box.needed(*linked, share).is_none());
        assert!(share_box.needed(*linked, None).is_some());
        assert!(share_box.needed(LinkColour::Unlinked, share).is_some());
    }
}
