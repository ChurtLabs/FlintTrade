//! The desk's panels. Each one is a dock panel that the saved layout can
//! rebuild by name.

pub mod chain;
pub mod chart;
pub mod order;

use flinttrade_ui::colour::hsla;
use flinttrade_view::theme::LinkColour;
use gpui_kit::component::h_flex;
use gpui_kit::{prelude::FluentBuilder as _, *};

use crate::look::Appearance;

/// Notified whenever a panel's saved state changes, so the workspace writes
/// the layout file.
pub struct SaveRequest;

/// A panel's title with the link colour's dot before it, when the panels
/// are linked on a colour.
pub fn title(
    text: impl Into<SharedString>,
    appearance: &Entity<Appearance>,
    cx: &App,
) -> AnyElement {
    let a = *appearance.read(cx);
    let link = a.look.link_colour;
    h_flex()
        .gap_1p5()
        .items_center()
        .when(link != LinkColour::Unlinked, |this| {
            this.child(
                div()
                    .flex_none()
                    .size(px(8.))
                    .rounded_full()
                    .bg(hsla(a.palette().link(link))),
            )
        })
        .child(text.into())
        .into_any_element()
}
