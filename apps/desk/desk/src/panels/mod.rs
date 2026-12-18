//! The desk's panels. Each widget is a dock panel that the saved layout can
//! rebuild by name.

pub mod assistant;
pub mod automation;
pub mod basket;
pub mod calculator;
pub mod chain;
pub mod chart;
pub mod coming;
pub mod depth;
pub mod heatmap;
pub mod news;
pub mod open_interest;
pub mod orders;
pub mod payoff;
pub mod pnl;
pub mod pomodoro;
pub mod positions;
pub mod safety;
pub mod scalper;
pub mod straddle;
pub mod strategy;
pub mod video;
pub mod watchlists;

use std::sync::Arc;

use flinttrade_ui::colour::hsla;
use flinttrade_ui::widgets::numbers_family;
use flinttrade_view::{
    theme::LinkColour,
    words::{self, desk},
};
use gpui_kit::component::{
    ActiveTheme as _,
    dock::{BasePanelView, panel_handle},
    h_flex,
    menu::{PopupMenu, PopupMenuItem},
    v_flex,
};
use gpui_kit::{prelude::FluentBuilder as _, *};
use serde_json::Value;

use crate::{
    basket::BasketStore, instrument::LinkBus, look::Appearance, market::Market,
    order_gate::Account, practice::PracticeDesk, video::VideoStore, watchlist::WatchStore,
    widgets::WidgetKind,
};

/// What the options, tracking, utility and control widgets are built on.
#[derive(Clone)]
pub struct WidgetHandles {
    /// The made-up market.
    pub market: Entity<Market>,
    /// The Demo account: its books and its order journal.
    pub account: Entity<Account>,
    /// The look.
    pub appearance: Entity<Appearance>,
    /// The link colours.
    pub links: Entity<LinkBus>,
    /// The watchlists.
    pub watch: Entity<WatchStore>,
    /// The saved videos.
    pub videos: Entity<VideoStore>,
    /// The basket the options tools share.
    pub basket: Entity<BasketStore>,
    /// Asks for the layout to be written.
    pub save: Entity<SaveRequest>,
    /// The desk's mode and the engine's Practice account.
    pub practice: Entity<PracticeDesk>,
    /// The Assistant's one conversation with Studio.
    pub assistant: Entity<crate::studio::chat::Conversation>,
}

/// The option chain, open interest, straddle, depth, positions, orders,
/// watchlists, news, heatmap, assistant, pomodoro, calculator, video,
/// safety, automation, basket, payoff, strategy builder or P&L dashboard
/// widget, restored from `saved` or new on `link`; `None` for any other
/// kind.
pub fn built_widget(
    kind: WidgetKind,
    h: &WidgetHandles,
    saved: Option<&Value>,
    link: LinkColour,
    cx: &mut App,
) -> Option<Arc<dyn BasePanelView>> {
    let h = h.clone();
    Some(match kind {
        WidgetKind::OptionChain => {
            panel_handle(cx.new(|cx| chain::ChainPanel::new(&h, saved, link, cx)))
        }
        WidgetKind::OpenInterest => panel_handle(cx.new(|cx| {
            open_interest::OpenInterestPanel::new(h.market, h.appearance, h.save, saved, link, cx)
        })),
        WidgetKind::Straddle => panel_handle(cx.new(|cx| {
            straddle::StraddlePanel::new(h.market, h.appearance, h.save, saved, link, cx)
        })),
        WidgetKind::Depth => panel_handle(cx.new(|cx| {
            depth::DepthPanel::new(h.market, h.appearance, h.links, h.save, saved, link, cx)
        })),
        WidgetKind::Positions => {
            panel_handle(cx.new(|cx| positions::PositionsPanel::new(&h, saved, link, cx)))
        }
        WidgetKind::Orders => {
            panel_handle(cx.new(|cx| orders::OrdersPanel::new(&h, saved, link, cx)))
        }
        WidgetKind::Watchlists => {
            panel_handle(cx.new(|cx| watchlists::WatchlistsPanel::new(&h, saved, link, cx)))
        }
        WidgetKind::News => panel_handle(cx.new(|cx| news::NewsPanel::new(&h, saved, link, cx))),
        WidgetKind::Heatmap => {
            panel_handle(cx.new(|cx| heatmap::HeatmapPanel::new(&h, saved, link, cx)))
        }
        WidgetKind::Assistant => {
            panel_handle(cx.new(|cx| assistant::AssistantPanel::new(&h, saved, link, cx)))
        }
        WidgetKind::Pomodoro => {
            panel_handle(cx.new(|cx| pomodoro::PomodoroPanel::new(&h, saved, cx)))
        }
        WidgetKind::Calculator => {
            panel_handle(cx.new(|cx| calculator::CalculatorPanel::new(&h, cx)))
        }
        WidgetKind::Video => panel_handle(cx.new(|cx| video::VideoPanel::new(&h, cx))),
        WidgetKind::Safety => panel_handle(cx.new(|cx| safety::SafetyPanel::new(&h, cx))),
        WidgetKind::Automation => {
            panel_handle(cx.new(|cx| automation::AutomationPanel::new(&h, saved, cx)))
        }
        WidgetKind::Basket => panel_handle(cx.new(|cx| basket::BasketPanel::new(&h, cx))),
        WidgetKind::Payoff => panel_handle(cx.new(|cx| payoff::PayoffPanel::new(&h, saved, cx))),
        WidgetKind::StrategyBuilder => {
            panel_handle(cx.new(|cx| strategy::StrategyPanel::new(&h, saved, cx)))
        }
        WidgetKind::PnlDashboard => panel_handle(cx.new(|cx| pnl::PnlPanel::new(&h, cx))),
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

/// A small figure with its label above it, for the options tools.
pub fn figure(label: &str, value: String, ink: Option<Hsla>, cx: &App) -> Div {
    let theme = cx.theme();
    v_flex()
        .gap_0p5()
        .child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(label.to_owned()),
        )
        .child(
            div()
                .text_sm()
                .font_family(numbers_family(cx))
                .when_some(ink, |d, ink| d.text_color(ink))
                .child(value),
        )
}

/// An empty widget's heading and how to fill it, centred.
pub fn empty_state(heading: &'static str, detail: &'static str, cx: &App) -> Div {
    let theme = cx.theme();
    v_flex()
        .flex_1()
        .size_full()
        .items_center()
        .justify_center()
        .gap_1()
        .p_4()
        .child(
            div()
                .text_base()
                .font_weight(FontWeight::SEMIBOLD)
                .child(heading),
        )
        .child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(detail),
        )
}

/// A widget's note at its foot.
pub fn foot_note(text: &'static str, cx: &App) -> Div {
    div()
        .flex_none()
        .px_2()
        .py_1()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text)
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
    fn the_widgets_place_orders_only_through_the_gate() {
        let sources = [
            ("positions", include_str!("positions.rs")),
            ("safety", include_str!("safety.rs")),
            ("orders", include_str!("orders.rs")),
            ("watchlists", include_str!("watchlists.rs")),
            ("heatmap", include_str!("heatmap.rs")),
            ("news", include_str!("news.rs")),
            ("pomodoro", include_str!("pomodoro.rs")),
            ("calculator", include_str!("calculator.rs")),
            ("video", include_str!("video.rs")),
            ("assistant", include_str!("assistant.rs")),
            ("automation", include_str!("automation.rs")),
            ("basket", include_str!("basket.rs")),
            ("chain", include_str!("chain.rs")),
            ("payoff", include_str!("payoff.rs")),
            ("strategy", include_str!("strategy.rs")),
            ("pnl", include_str!("pnl.rs")),
        ];
        for (name, source) in sources {
            // No widget fills a book, writes the account or names a mode
            // itself, and none reaches for a network.
            for banned in [
                "demo_order_gate(",
                ".fill(",
                "account.update",
                "Mode::",
                "set_mode",
                "http",
                "TcpStream",
                "reqwest",
                "ureq",
            ] {
                assert!(!source.contains(banned), "{name} uses {banned}");
            }
        }
        // Only the positions widget places orders, and only through the
        // Demo order gate's submit: its Exit and Exit all.
        let positions = sources[0].1;
        assert_eq!(positions.matches("order_gate::submit(").count(), 2);
        assert!(positions.contains("order_gate::submit(positions_view::exit(instrument)"));
        assert!(positions.contains("order_gate::submit(positions_view::exit_all()"));
        // The safety widget's one order is its Exit all, through the same
        // gate; it turns the kill switch through the gate too.
        let safety = sources[1].1;
        assert_eq!(safety.matches("order_gate::submit(").count(), 1);
        assert!(safety.contains("order_gate::submit(positions_view::exit_all()"));
        assert!(safety.contains("order_gate::kill_switch("));
        // The basket places its legs through the same gate, one submit per
        // leg of the orders the basket worked out.
        let basket = sources[11].1;
        assert_eq!(basket.matches("order_gate::submit(").count(), 1);
        assert!(basket.contains("order_gate::submit(order, window, cx)"));
        assert!(basket.contains(".orders(tradable)"));
        for (name, source) in sources[2..11].iter().chain(&sources[12..]) {
            assert!(!source.contains("order_gate"), "{name} places orders");
        }
    }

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
