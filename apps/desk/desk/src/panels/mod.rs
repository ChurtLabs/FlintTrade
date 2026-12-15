//! The desk's panels. Each widget is a dock panel that the saved layout can
//! rebuild by name.

pub mod chain;
pub mod chart;
pub mod coming;
pub mod depth;
pub mod open_interest;
pub mod scalper;
pub mod straddle;

use std::sync::Arc;

use flinttrade_ui::colour::hsla;
use flinttrade_view::{
    theme::LinkColour,
    words::{self, desk},
};
use gpui_kit::component::{
    dock::{BasePanelView, panel_handle},
    h_flex,
    menu::{PopupMenu, PopupMenuItem},
};
use gpui_kit::{prelude::FluentBuilder as _, *};
use serde_json::Value;

use crate::{instrument::LinkBus, look::Appearance, market::Market, widgets::WidgetKind};

/// What the options widgets are built on.
#[derive(Clone)]
pub struct OptionsHandles {
    /// The made-up market.
    pub market: Entity<Market>,
    /// The look.
    pub appearance: Entity<Appearance>,
    /// The link colours.
    pub links: Entity<LinkBus>,
    /// Asks for the layout to be written.
    pub save: Entity<SaveRequest>,
}

/// The open interest, straddle or depth widget, restored from `saved` or
/// new on `link`; `None` for any other kind.
pub fn options_widget(
    kind: WidgetKind,
    h: &OptionsHandles,
    saved: Option<&Value>,
    link: LinkColour,
    cx: &mut App,
) -> Option<Arc<dyn BasePanelView>> {
    let h = h.clone();
    Some(match kind {
        WidgetKind::OpenInterest => panel_handle(cx.new(|cx| {
            open_interest::OpenInterestPanel::new(h.market, h.appearance, h.save, saved, link, cx)
        })),
        WidgetKind::Straddle => panel_handle(cx.new(|cx| {
            straddle::StraddlePanel::new(h.market, h.appearance, h.save, saved, link, cx)
        })),
        WidgetKind::Depth => panel_handle(cx.new(|cx| {
            depth::DepthPanel::new(h.market, h.appearance, h.links, h.save, saved, link, cx)
        })),
        _ => return None,
    })
}

/// Notified whenever a panel's saved state changes, so the workspace writes
/// the layout file.
pub struct SaveRequest;

/// A widget's title with its link colour's dot before it, when it is
/// linked.
pub fn title(
    text: impl Into<SharedString>,
    link: LinkColour,
    appearance: &Entity<Appearance>,
    cx: &App,
) -> AnyElement {
    let a = *appearance.read(cx);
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

/// The link colour a widget saved, or `default` for one saved before
/// widgets had their own, or a new one.
#[must_use]
pub fn saved_link(saved: Option<&Value>, default: LinkColour) -> LinkColour {
    saved
        .and_then(|v| v.get("link"))
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or(default)
}

/// `state` with the widget's link colour added, for its saved state.
#[must_use]
pub fn with_link(mut state: Value, link: LinkColour) -> Value {
    match &mut state {
        Value::Object(map) => {
            map.insert("link".to_owned(), serde_json::json!(link));
            state
        }
        _ => serde_json::json!({ "link": link }),
    }
}

/// The tab menu's link colour entries: one per colour, the widget's own
/// ticked. `pick` sets the widget's colour.
pub fn link_menu(
    menu: PopupMenu,
    current: LinkColour,
    pick: impl Fn(LinkColour, &mut App) + Clone + 'static,
) -> PopupMenu {
    LinkColour::ALL
        .iter()
        .fold(menu.label(desk::LINK_WIDGET), |menu, &colour| {
            let pick = pick.clone();
            menu.item(
                PopupMenuItem::new(words::link_colour(colour))
                    .checked(colour == current)
                    .on_click(move |_, _, cx| pick(colour, cx)),
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[::core::prelude::v1::test]
    fn widgets_keep_their_own_link_colour() {
        // A widget saved before link colours, or a new one, takes the default.
        assert_eq!(saved_link(None, LinkColour::Green), LinkColour::Green);
        assert_eq!(
            saved_link(Some(&Value::Null), LinkColour::Blue),
            LinkColour::Blue
        );
        assert_eq!(
            saved_link(Some(&json!({ "bar_w": 8.0 })), LinkColour::Purple),
            LinkColour::Purple
        );
        // One saved with its own keeps it, Not linked included.
        assert_eq!(
            saved_link(Some(&json!({ "link": "yellow" })), LinkColour::Blue),
            LinkColour::Yellow
        );
        assert_eq!(
            saved_link(Some(&json!({ "link": "none" })), LinkColour::Blue),
            LinkColour::Unlinked
        );
        assert_eq!(
            saved_link(Some(&json!({ "link": "teal" })), LinkColour::Blue),
            LinkColour::Blue
        );
        // Adding the colour keeps the rest of the state.
        assert_eq!(
            with_link(json!({ "bar_w": 8.0 }), LinkColour::Orange),
            json!({ "bar_w": 8.0, "link": "orange" })
        );
        assert_eq!(
            with_link(Value::Null, LinkColour::Unlinked),
            json!({ "link": "none" })
        );
    }
}
