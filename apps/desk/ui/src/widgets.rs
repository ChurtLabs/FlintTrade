//! Small shared pieces: the chip, the buy and sell buttons, and the family
//! numbers are drawn in.

use flinttrade_core::codes::Side;
use flinttrade_view::{theme::radius, words};
use gpui_kit::component::{
    ActiveTheme as _,
    button::{Button, ButtonVariants as _},
    tooltip::Tooltip,
};
use gpui_kit::{prelude::FluentBuilder as _, *};

/// A small rounded label on a coloured ground, such as the Mode chip.
#[derive(IntoElement)]
pub struct Chip {
    id: ElementId,
    label: SharedString,
    ground: Hsla,
    ink: Hsla,
    tooltip: Option<SharedString>,
}

impl Chip {
    /// A chip reading `label`, in `ink` on `ground`.
    pub fn new(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        ground: Hsla,
        ink: Hsla,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            ground,
            ink,
            tooltip: None,
        }
    }

    /// Shows `text` when the pointer rests on the chip.
    #[must_use]
    pub fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.tooltip = Some(text.into());
        self
    }
}

impl RenderOnce for Chip {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        div()
            .id(self.id)
            .flex_none()
            .px_1p5()
            .rounded(px(radius::SM))
            .bg(self.ground)
            .text_color(self.ink)
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .child(self.label)
            .when_some(self.tooltip, |chip, text| {
                chip.tooltip(move |window, cx| Tooltip::new(text.clone()).build(window, cx))
            })
    }
}

/// The button for `side`: BUY on the rising colour, SELL on the falling one,
/// labelled as the exchange writes the side.
pub fn side_button(id: impl Into<ElementId>, side: Side) -> Button {
    let button = Button::new(id).label(words::side(side));
    match side {
        Side::Buy => button.success(),
        Side::Sell => button.danger(),
    }
}

/// The family numbers are drawn in: prices, quantities, the option chain's
/// cells and the chart's axes. The desk puts its numbers typeface in the
/// theme's monospace family, so a change in Settings reaches every panel.
#[must_use]
pub fn numbers_family(cx: &App) -> SharedString {
    cx.theme().mono_font_family.clone()
}
