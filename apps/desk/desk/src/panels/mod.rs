//! The desk's panels. Each widget is a dock panel that the saved layout can
//! rebuild by name.

pub mod agent;
pub mod arbitrage;
pub mod asking;
pub mod assistant;
pub mod automation;
pub mod basket;
pub mod brief;
pub mod calculator;
pub mod chain;
pub mod chart;
pub mod coming;
pub mod commodities;
pub mod company;
pub mod covered_calls;
pub mod crypto;
pub mod dates;
pub mod depth;
pub mod flow;
pub mod group_stop;
pub mod heatmap;
pub mod ladder;
pub mod market_view;
pub mod news;
pub mod open_interest;
pub mod orders;
pub mod overnight_risk;
pub mod parts;
pub mod past;
pub mod payoff;
pub mod pnl;
pub mod pomodoro;
pub mod portfolio;
pub mod positions;
pub mod price_alerts;
pub mod rebalance;
pub mod replay;
pub mod safety;
pub mod scalper;
pub mod scanner;
pub mod share_box;
pub mod straddle;
pub mod strategy;
pub mod study;
pub mod study_pages;
pub mod ticket;
pub mod video;
pub mod watchlists;

use std::sync::Arc;

use flinttrade_screens::{icons::Glyph, tracking::order_note::OrderNote};
use flinttrade_ui::colour::hsla;
use flinttrade_view::{
    theme::LinkColour,
    words::{self, desk},
};
use gpui_kit::component::{
    Sizable as _,
    dock::{BasePanelView, panel_handle},
    h_flex,
    menu::{PopupMenu, PopupMenuItem},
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
    /// The market: live prices in Practice, and the test market in the
    /// tests.
    pub market: Entity<Market>,
    /// The desk's order journal and its kill switch and breaker.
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
    /// The adopted signal model the option chain scores the future with.
    pub signals: Entity<crate::signals::SignalDesk>,
    /// The stops the broker keeps for the open Live positions.
    pub kept_stops: Entity<crate::kept_stops_window::KeptStops>,
    /// The prices the user waits for.
    pub price_alerts: Entity<crate::price_alerts::PriceAlerts>,
}

/// The option chain, open interest, straddle, depth, order ticket,
/// positions, portfolio, orders,
/// watchlists, news, heatmap, assistant, pomodoro, calculator, video,
/// safety, automation, agent, basket, payoff, strategy builder or P&L dashboard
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
            open_interest::OpenInterestPanel::new(
                h.market,
                h.appearance,
                h.save,
                h.links,
                saved,
                link,
                cx,
            )
        })),
        WidgetKind::Straddle => panel_handle(cx.new(|cx| {
            straddle::StraddlePanel::new(h.market, h.appearance, h.save, h.links, saved, link, cx)
        })),
        WidgetKind::Depth => panel_handle(cx.new(|cx| {
            depth::DepthPanel::new(h.market, h.appearance, h.links, h.save, saved, link, cx)
        })),
        WidgetKind::OrderTicket => {
            panel_handle(cx.new(|cx| ticket::TicketPanel::new(&h, saved, link, cx)))
        }
        WidgetKind::Flow => panel_handle(cx.new(|cx| flow::FlowPanel::new(&h, saved, link, cx))),
        WidgetKind::Ladder => {
            panel_handle(cx.new(|cx| ladder::LadderPanel::new(&h, saved, link, cx)))
        }
        WidgetKind::Parts => panel_handle(cx.new(|cx| parts::PartsPanel::new(&h, saved, link, cx))),
        WidgetKind::Positions => {
            panel_handle(cx.new(|cx| positions::PositionsPanel::new(&h, saved, link, cx)))
        }
        WidgetKind::Portfolio => panel_handle(cx.new(|cx| portfolio::PortfolioPanel::new(&h, cx))),
        WidgetKind::Orders => {
            panel_handle(cx.new(|cx| orders::OrdersPanel::new(&h, saved, link, cx)))
        }
        WidgetKind::Watchlists => {
            panel_handle(cx.new(|cx| watchlists::WatchlistsPanel::new(&h, saved, link, cx)))
        }
        WidgetKind::Market => {
            panel_handle(cx.new(|cx| market_view::MarketPanel::new(&h, saved, cx)))
        }
        WidgetKind::News => panel_handle(cx.new(|cx| news::NewsPanel::new(&h, saved, link, cx))),
        WidgetKind::Company => {
            panel_handle(cx.new(|cx| company::CompanyPanel::new(&h, saved, link, cx)))
        }
        WidgetKind::Brief => panel_handle(cx.new(|cx| brief::BriefPanel::new(&h, saved, cx))),
        WidgetKind::Scanner => {
            panel_handle(cx.new(|cx| scanner::ScannerPanel::new(&h, saved, link, cx)))
        }
        WidgetKind::Heatmap => {
            panel_handle(cx.new(|cx| heatmap::HeatmapPanel::new(&h, saved, link, cx)))
        }
        WidgetKind::Arbitrage => {
            panel_handle(cx.new(|cx| arbitrage::ArbitragePanel::new(&h, saved, link, cx)))
        }
        WidgetKind::Crypto => panel_handle(cx.new(|cx| crypto::CryptoPanel::new(&h, cx))),
        WidgetKind::PriceAlerts => {
            panel_handle(cx.new(|cx| price_alerts::PriceAlertsPanel::new(&h, saved, link, cx)))
        }
        WidgetKind::Commodities => {
            use commodities::{CommoditiesPanel, Kind};
            panel_handle(cx.new(|cx| CommoditiesPanel::new(Kind::Commodities, &h, saved, link, cx)))
        }
        WidgetKind::Currency => {
            use commodities::{CommoditiesPanel, Kind};
            panel_handle(cx.new(|cx| CommoditiesPanel::new(Kind::Currency, &h, saved, link, cx)))
        }
        WidgetKind::Dates => panel_handle(cx.new(|cx| dates::DatesPanel::new(&h, saved, link, cx))),
        WidgetKind::OvernightRisk => {
            panel_handle(cx.new(|cx| overnight_risk::OvernightRiskPanel::new(&h, saved, link, cx)))
        }
        WidgetKind::Replay => {
            panel_handle(cx.new(|cx| replay::ReplayPanel::new(&h, saved, link, cx)))
        }
        WidgetKind::Seasonality
        | WidgetKind::Volatility
        | WidgetKind::Pairs
        | WidgetKind::Rotation => {
            use study::{Kind, StudyPanel};
            let kind = match kind {
                WidgetKind::Seasonality => Kind::Seasonality,
                WidgetKind::Volatility => Kind::Volatility,
                WidgetKind::Pairs => Kind::Pairs,
                _ => Kind::Rotation,
            };
            panel_handle(cx.new(|cx| StudyPanel::new(kind, &h, saved, link, cx)))
        }
        WidgetKind::PastPrices => panel_handle(cx.new(|cx| past::PastPanel::new(&h, saved, cx))),
        WidgetKind::CoveredCalls => {
            panel_handle(cx.new(|cx| covered_calls::CoveredCallsPanel::new(&h, saved, link, cx)))
        }
        WidgetKind::GroupStop => panel_handle(cx.new(|cx| group_stop::GroupStopPanel::new(&h, cx))),
        WidgetKind::Rebalance => {
            panel_handle(cx.new(|cx| rebalance::RebalancePanel::new(&h, saved, cx)))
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
            panel_handle(cx.new(|cx| automation::AutomationPanel::new(&h, cx)))
        }
        WidgetKind::Agent => panel_handle(cx.new(|cx| agent::AgentPanel::new(&h, cx))),
        WidgetKind::Basket => panel_handle(cx.new(|cx| basket::BasketPanel::new(&h, cx))),
        WidgetKind::Payoff => panel_handle(cx.new(|cx| payoff::PayoffPanel::new(&h, saved, cx))),
        WidgetKind::StrategyBuilder => {
            panel_handle(cx.new(|cx| strategy::StrategyPanel::new(&h, saved, link, cx)))
        }
        WidgetKind::PnlDashboard => panel_handle(cx.new(|cx| pnl::PnlPanel::new(&h, cx))),
        _ => return None,
    })
}

/// Notified whenever a panel's saved state changes, so the workspace writes
/// the layout file.
pub struct SaveRequest;

/// A widget's title with the link mark before it in its link colour, when it
/// is linked.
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
                    .text_color(hsla(a.palette().link(link)))
                    .child(crate::top_bar::glyph(Glyph::Linked).xsmall()),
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

/// The note box for an order widget, holding `text`; it takes the text
/// again when `reset` moves. The user writes it: the desk never fills it in.
#[must_use]
pub fn order_note(text: &str, reset: u64) -> OrderNote {
    OrderNote {
        label: desk::ORDER_NOTE.to_owned(),
        hint: desk::ORDER_NOTE_HINT.to_owned(),
        text: text.to_owned(),
        reset,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The shell tells a widget that it is on show only through `on_show`:
    /// one that keeps it without that would never read again.
    #[::core::prelude::v1::test]
    fn a_widget_that_reads_only_on_show_lets_the_shell_tell_it() {
        let sources = [
            include_str!("basket.rs"),
            include_str!("brief.rs"),
            include_str!("commodities.rs"),
            include_str!("covered_calls.rs"),
            include_str!("dates.rs"),
            include_str!("overnight_risk.rs"),
            include_str!("portfolio.rs"),
            include_str!("rebalance.rs"),
            include_str!("replay.rs"),
            include_str!("scanner.rs"),
            include_str!("strategy.rs"),
        ];
        for source in sources {
            assert!(source.contains("on_show.seen()"));
            assert!(source.contains("Some(&mut self.on_show)"));
        }
    }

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
            ("portfolio", include_str!("portfolio.rs")),
            ("agent", include_str!("agent.rs")),
            ("rebalance", include_str!("rebalance.rs")),
            ("group stop", include_str!("group_stop.rs")),
            ("arbitrage", include_str!("arbitrage.rs")),
            ("crypto", include_str!("crypto.rs")),
            ("past", include_str!("past.rs")),
            ("price alerts", include_str!("price_alerts.rs")),
            ("replay", include_str!("replay.rs")),
        ];
        for (name, source) in sources {
            let source = source.split("#[cfg(test)]").next().unwrap_or(source);
            // No widget fills a book, writes the account or names a mode
            // itself, and none reaches for a network.
            for banned in [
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
        // A position's own window hands the gate the part to close, once, and
        // a move to a later expiry, once.
        let position = include_str!("../position_window.rs");
        assert_eq!(position.matches("order_gate").count(), 2);
        assert!(position.contains("crate::order_gate::submit(order, window, cx)"));
        assert!(position.contains("crate::order_gate::submit_roll(roll, done, window, cx)"));
        // The safety widget places no order; it turns the kill switch
        // through the gate.
        let safety = sources[1].1;
        assert!(!safety.contains("order_gate::submit("));
        assert!(safety.contains("order_gate::stop_orders("));
        // The basket hands its legs to the gate, one send per leg of the
        // orders the basket worked out; the gate decides what is sent.
        let basket = sources[11].1;
        assert!(!basket.contains("order_gate::submit("));
        assert_eq!(basket.matches("order_gate::send(").count(), 1);
        assert!(basket.contains("order_gate::send(leg.order, window, cx)"));
        assert!(basket.contains("basket::sells_wait("));
        assert!(basket.contains("basket::look_again("));
        assert!(basket.contains(".orders(&tradable)"));
        for (name, source) in [sources[0]]
            .iter()
            .chain(&sources[2..11])
            .chain(&sources[12..])
        {
            // The positions widget hands the gate the order that only
            // closes the row pressed, and no more.
            if *name == "positions" {
                assert_eq!(source.matches("order_gate").count(), 1);
                assert!(source.contains("crate::order_gate::submit(order, window, cx)"));
                assert!(source.contains(".and_then(|held| closer.order(held))"));
                continue;
            }
            // Rebalancing asks the gate about each order, then hands it each
            // once, the shares bought only after those sold.
            if *name == "rebalance" {
                assert!(!source.contains("order_gate::submit("));
                assert_eq!(source.matches("order_gate::send(").count(), 1);
                assert!(source.contains("order_gate::would_take(order, cx)"));
                assert!(source.contains("buys_wait("));
                continue;
            }
            // A share and its future go to the gate as one, from one place.
            if *name == "arbitrage" {
                assert_eq!(source.matches("order_gate").count(), 1);
                assert!(source.contains("crate::order_gate::submit_pair("));
                continue;
            }
            // A crypto future has its own part of the gate, in Practice alone,
            // and a waiting order's Cancel asks it too.
            if *name == "crypto" {
                assert_eq!(source.matches("order_gate").count(), 2);
                assert!(source.contains("crate::order_gate::cancel(id, window, cx)"));
                assert!(source.contains("crate::order_gate::submit_crypto("));
                continue;
            }
            // The orders widget asks the gate to cancel one, and no more.
            let source = if *name == "orders" {
                assert_eq!(source.matches("order_gate::").count(), 1);
                source.replace("crate::order_gate::cancel(id, window, cx)", "")
            } else {
                (*source).to_owned()
            };
            assert!(!source.contains("order_gate"), "{name} places orders");
        }
    }

    #[::core::prelude::v1::test]
    fn the_ladder_places_and_cancels_only_through_the_gate() {
        let source = include_str!("ladder.rs");
        let (widget, _) = source.split_once("mod tests").expect("its tests");
        for banned in [".fill(", "account.update", "Mode::", "set_mode", "http"] {
            assert!(!widget.contains(banned), "the ladder uses {banned}");
        }
        // One place sends, one cancels, and no order skips the switch.
        assert_eq!(widget.matches("order_gate::submit(").count(), 1);
        assert!(widget.contains("if let Some(order) = order_of(&self.set, shown, side, &price)"));
        assert_eq!(
            widget
                .matches("order_gate::cancel(&id, window, cx)")
                .count(),
            1
        );
    }

    #[::core::prelude::v1::test]
    fn the_chart_places_and_cancels_only_from_its_menu_and_through_the_gate() {
        let source = include_str!("chart.rs");
        let (widget, _) = source.split_once("mod tests").expect("its tests");
        for banned in [".fill(", "account.update", "set_mode", "http"] {
            assert!(!widget.contains(banned), "the chart uses {banned}");
        }
        // Both follow from a row of a menu that is then gone.
        assert_eq!(widget.matches("order_gate::submit(").count(), 1);
        assert_eq!(widget.matches("order_gate::cancel(").count(), 1);
        assert!(widget.contains("let Some((_, menu)) = self.menu.take() else"));
        assert!(widget.contains("menu.order(side, kind, self.lots)"));
    }

    #[::core::prelude::v1::test]
    fn an_order_in_parts_goes_only_through_the_gate_and_only_once_asked() {
        let source = include_str!("parts.rs");
        let (widget, _) = source.split_once("mod tests").expect("its tests");
        for banned in [".fill(", "account.update", "set_mode", "submit", "http"] {
            assert!(!widget.contains(banned), "it uses {banned}");
        }
        assert_eq!(widget.matches("order_gate::send(").count(), 1);
        assert!(widget.contains("self.sure.take().filter(|_| self.going().is_none())"));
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
