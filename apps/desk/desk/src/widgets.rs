//! The widgets a layout can hold: their names, their groups in the widgets
//! panel, and which of them are built yet.
//!
//! Every widget is a dock panel with a panel of its own: the Trading group
//! (the chart, the option chain, the scalper, open interest, the straddle,
//! depth and the order ticket), the Tracking group (positions, the portfolio, orders, watchlists, news and
//! the heatmap), the Utilities (the assistant's shell, the pomodoro timer,
//! the calculator and the video list), the Control group (safety, automation
//! and the agent) and the Tools (the basket, the payoff, the strategy builder
//! and the P&L dashboard). A widget that is not built yet would be listed in the
//! widgets panel but disabled, and a layout that names one shows a
//! placeholder that keeps its place; today every widget is built.

use flinttrade_desk_core::engine::client::Missing;
use flinttrade_view::words::{desk, glossary};
use serde::{Deserialize, Serialize};

/// Every widget, in the widgets panel's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WidgetKind {
    /// A candlestick chart of the instrument on its link colour.
    Chart,
    /// The option chain.
    OptionChain,
    /// Call, spot and put charts over a two-sided order panel.
    Scalper,
    /// Open interest by strike.
    OpenInterest,
    /// The straddle chart.
    Straddle,
    /// Market depth.
    Depth,
    /// One order at a time, in the desk's mode; Live shows locked.
    OrderTicket,
    /// What was bought and sold at each price.
    Flow,
    /// Prices a row each, to place and cancel limit orders with one press.
    Ladder,
    /// One order sent a part at a time.
    Parts,
    /// Open positions.
    Positions,
    /// What a broker account holds and can trade with.
    Portfolio,
    /// The day's orders.
    Orders,
    /// Watchlists.
    Watchlists,
    /// News.
    News,
    /// A share's results, events and delivery.
    Company,
    /// What a local AI makes of the day's events and news.
    Brief,
    /// NSE's shares ranked by their live prices.
    Scanner,
    /// A heatmap of the market.
    Heatmap,
    /// MCX's futures and what a lot is worth.
    Commodities,
    /// The gap between each share and its future.
    Arbitrage,
    /// Crypto futures at Delta Exchange.
    Crypto,
    /// Prices the user waits for.
    PriceAlerts,
    /// NSE's currency futures and what a lot is worth.
    Currency,
    /// How the whole market stands, and what funds do.
    Market,
    /// Ex-days, results days and IPOs to come.
    Dates,
    /// How far a share can jump overnight, and the size that bears it.
    OvernightRisk,
    /// How a price did by month and by weekday.
    Seasonality,
    /// How much a price swings, beside what its options expect.
    Volatility,
    /// Two shares that move together, and the gap between them.
    Pairs,
    /// Which sectors lead the market.
    Rotation,
    /// A past day played again and traded.
    Replay,
    /// Charts of coins and of contracts that have expired.
    PastPrices,
    /// Calls to sell against held shares.
    CoveredCalls,
    /// Rebalancing a list of shares.
    Rebalance,
    /// The assistant.
    Assistant,
    /// A pomodoro timer.
    Pomodoro,
    /// A calculator.
    Calculator,
    /// A video.
    Video,
    /// The kill switch, the MTM breaker and the risk limits.
    Safety,
    /// The strategies running and the scan alerts.
    Automation,
    /// One loss or profit at which several positions close together.
    GroupStop,
    /// The engine's Practice agent: what it does, and why.
    Agent,
    /// Legs gathered to be placed together.
    Basket,
    /// The basket's payoff, Greeks and chance of profit.
    Payoff,
    /// Option strategies built around the money.
    StrategyBuilder,
    /// The day's P&L, which needs a broker price feed.
    PnlDashboard,
}

/// The widgets panel's groups.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WidgetGroup {
    /// The widgets used to trade.
    Trading,
    /// Widgets that follow positions, orders and the market.
    Tracking,
    /// Helpers.
    Utilities,
    /// What keeps trading safe and what runs by itself.
    Control,
    /// Multi-leg trades: built, priced and placed.
    Tools,
    /// What past prices say.
    Studies,
}

impl WidgetGroup {
    /// The groups, in the panel's order, each with its widgets.
    pub const ALL: [(Self, &'static [WidgetKind]); 6] = [
        (
            Self::Trading,
            &[
                WidgetKind::Chart,
                WidgetKind::OptionChain,
                WidgetKind::Scalper,
                WidgetKind::OpenInterest,
                WidgetKind::Straddle,
                WidgetKind::Depth,
                WidgetKind::OrderTicket,
                WidgetKind::Flow,
                WidgetKind::Ladder,
                WidgetKind::Parts,
            ],
        ),
        (
            Self::Tracking,
            &[
                WidgetKind::Positions,
                WidgetKind::Portfolio,
                WidgetKind::Orders,
                WidgetKind::Watchlists,
                WidgetKind::PriceAlerts,
                WidgetKind::Market,
                WidgetKind::News,
                WidgetKind::Company,
                WidgetKind::Brief,
                WidgetKind::Scanner,
                WidgetKind::Heatmap,
                WidgetKind::Commodities,
                WidgetKind::Currency,
                WidgetKind::Arbitrage,
                WidgetKind::Crypto,
                WidgetKind::Dates,
                WidgetKind::OvernightRisk,
            ],
        ),
        (
            Self::Studies,
            &[
                WidgetKind::Seasonality,
                WidgetKind::Volatility,
                WidgetKind::Pairs,
                WidgetKind::Rotation,
                WidgetKind::Replay,
                WidgetKind::PastPrices,
            ],
        ),
        (
            Self::Utilities,
            &[
                WidgetKind::Assistant,
                WidgetKind::Pomodoro,
                WidgetKind::Calculator,
                WidgetKind::Video,
            ],
        ),
        (
            Self::Control,
            &[
                WidgetKind::Safety,
                WidgetKind::GroupStop,
                WidgetKind::Automation,
                WidgetKind::Agent,
            ],
        ),
        (
            Self::Tools,
            &[
                WidgetKind::Basket,
                WidgetKind::Payoff,
                WidgetKind::StrategyBuilder,
                WidgetKind::CoveredCalls,
                WidgetKind::Rebalance,
                WidgetKind::PnlDashboard,
            ],
        ),
    ];

    /// The group's heading.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Trading => desk::GROUP_TRADING,
            Self::Tracking => desk::GROUP_TRACKING,
            Self::Utilities => desk::GROUP_UTILITIES,
            Self::Control => desk::GROUP_CONTROL,
            Self::Tools => desk::GROUP_TOOLS,
            Self::Studies => desk::GROUP_STUDIES,
        }
    }
}

/// The panel name of a widget that is not built yet. Its saved state names
/// the widget, so the layout keeps it.
pub const COMING_PANEL: &str = "Coming";

impl WidgetKind {
    /// The widget's name, in the widgets panel and on its tab.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Chart => desk::CHART,
            Self::OptionChain => glossary::OPTION_CHAIN,
            Self::Scalper => desk::SCALPER,
            Self::OpenInterest => desk::WIDGET_OPEN_INTEREST,
            Self::Straddle => desk::WIDGET_STRADDLE,
            Self::Depth => desk::WIDGET_DEPTH,
            Self::OrderTicket => desk::WIDGET_ORDER_TICKET,
            Self::Flow => desk::WIDGET_FLOW,
            Self::Ladder => desk::WIDGET_LADDER,
            Self::Parts => desk::WIDGET_PARTS,
            Self::Positions => desk::WIDGET_POSITIONS,
            Self::Portfolio => desk::WIDGET_PORTFOLIO,
            Self::Orders => desk::WIDGET_ORDERS,
            Self::Watchlists => desk::WIDGET_WATCHLISTS,
            Self::News => desk::WIDGET_NEWS,
            Self::Company => desk::WIDGET_COMPANY,
            Self::Brief => desk::WIDGET_BRIEF,
            Self::Scanner => desk::WIDGET_SCANNER,
            Self::Heatmap => desk::WIDGET_HEATMAP,
            Self::Commodities => desk::WIDGET_COMMODITIES,
            Self::Currency => desk::WIDGET_CURRENCY,
            Self::Arbitrage => desk::WIDGET_ARBITRAGE,
            Self::Crypto => desk::WIDGET_CRYPTO,
            Self::PriceAlerts => desk::WIDGET_PRICE_ALERTS,
            Self::Market => desk::WIDGET_MARKET,
            Self::Dates => desk::WIDGET_DATES,
            Self::OvernightRisk => desk::WIDGET_OVERNIGHT,
            Self::Seasonality => desk::WIDGET_SEASONALITY,
            Self::Volatility => desk::WIDGET_VOLATILITY,
            Self::Pairs => desk::WIDGET_PAIRS,
            Self::Rotation => desk::WIDGET_ROTATION,
            Self::Replay => desk::WIDGET_REPLAY,
            Self::PastPrices => desk::WIDGET_PAST,
            Self::CoveredCalls => desk::WIDGET_COVERED,
            Self::Rebalance => desk::WIDGET_REBALANCE,
            Self::GroupStop => desk::WIDGET_GROUP_STOP,
            Self::Assistant => desk::WIDGET_ASSISTANT,
            Self::Pomodoro => desk::WIDGET_POMODORO,
            Self::Calculator => desk::WIDGET_CALCULATOR,
            Self::Video => desk::WIDGET_VIDEO,
            Self::Safety => desk::WIDGET_SAFETY,
            Self::Automation => desk::WIDGET_AUTOMATION,
            Self::Agent => desk::WIDGET_AGENT,
            Self::Basket => desk::WIDGET_BASKET,
            Self::Payoff => desk::WIDGET_PAYOFF,
            Self::StrategyBuilder => desk::WIDGET_STRATEGY_BUILDER,
            Self::PnlDashboard => desk::WIDGET_PNL_DASHBOARD,
        }
    }

    /// Whether this install has the engine part the widget shows.
    #[must_use]
    pub const fn there(self, missing: Missing) -> bool {
        match self {
            Self::Automation => !missing.automation,
            Self::Agent => !missing.agent,
            _ => true,
        }
    }

    /// Whether the widget is built. The rest show disabled in the widgets
    /// panel and as a placeholder in a layout.
    #[must_use]
    pub const fn built(self) -> bool {
        matches!(
            self,
            Self::Chart
                | Self::OptionChain
                | Self::Scalper
                | Self::OpenInterest
                | Self::Straddle
                | Self::Depth
                | Self::OrderTicket
                | Self::Flow
                | Self::Ladder
                | Self::Parts
                | Self::Positions
                | Self::Portfolio
                | Self::Orders
                | Self::Watchlists
                | Self::News
                | Self::Company
                | Self::Brief
                | Self::Scanner
                | Self::Heatmap
                | Self::Commodities
                | Self::Currency
                | Self::Arbitrage
                | Self::Crypto
                | Self::PriceAlerts
                | Self::Market
                | Self::Dates
                | Self::OvernightRisk
                | Self::Seasonality
                | Self::Volatility
                | Self::Pairs
                | Self::Rotation
                | Self::Replay
                | Self::PastPrices
                | Self::CoveredCalls
                | Self::Rebalance
                | Self::GroupStop
                | Self::Assistant
                | Self::Pomodoro
                | Self::Calculator
                | Self::Video
                | Self::Safety
                | Self::Automation
                | Self::Agent
                | Self::Basket
                | Self::Payoff
                | Self::StrategyBuilder
                | Self::PnlDashboard
        )
    }

    /// Whether the widget follows an instrument, and so takes a link colour.
    /// The tools work on the shared basket and the account, as their design
    /// reference's do, so they are not linked.
    #[must_use]
    pub const fn linked(self) -> bool {
        !matches!(
            self,
            Self::Portfolio
                | Self::Market
                | Self::Crypto
                | Self::Rotation
                | Self::PastPrices
                | Self::GroupStop
                | Self::Rebalance
                | Self::Pomodoro
                | Self::Calculator
                | Self::Video
                | Self::Safety
                | Self::Automation
                | Self::Agent
                | Self::Basket
                | Self::Payoff
                | Self::StrategyBuilder
                | Self::PnlDashboard
        )
    }

    /// The name the layout file knows the widget's panel by.
    #[must_use]
    pub const fn panel_name(self) -> &'static str {
        match self {
            Self::Chart => crate::panels::chart::NAME,
            Self::OptionChain => crate::panels::chain::NAME,
            Self::Scalper => crate::panels::scalper::NAME,
            Self::OpenInterest => crate::panels::open_interest::NAME,
            Self::Straddle => crate::panels::straddle::NAME,
            Self::Depth => crate::panels::depth::NAME,
            Self::OrderTicket => crate::panels::ticket::NAME,
            Self::Flow => crate::panels::flow::NAME,
            Self::Ladder => crate::panels::ladder::NAME,
            Self::Parts => crate::panels::parts::NAME,
            Self::Positions => crate::panels::positions::NAME,
            Self::Portfolio => crate::panels::portfolio::NAME,
            Self::Orders => crate::panels::orders::NAME,
            Self::Watchlists => crate::panels::watchlists::NAME,
            Self::News => crate::panels::news::NAME,
            Self::Company => crate::panels::company::NAME,
            Self::Brief => crate::panels::brief::NAME,
            Self::Scanner => crate::panels::scanner::NAME,
            Self::Heatmap => crate::panels::heatmap::NAME,
            Self::Commodities => crate::panels::commodities::NAME,
            Self::Currency => crate::panels::commodities::CURRENCY,
            Self::Arbitrage => crate::panels::arbitrage::NAME,
            Self::Crypto => crate::panels::crypto::NAME,
            Self::PriceAlerts => crate::panels::price_alerts::NAME,
            Self::Market => crate::panels::market_view::NAME,
            Self::Dates => crate::panels::dates::NAME,
            Self::OvernightRisk => crate::panels::overnight_risk::NAME,
            Self::Seasonality => crate::panels::study::SEASONALITY,
            Self::Volatility => crate::panels::study::VOLATILITY,
            Self::Pairs => crate::panels::study::PAIRS,
            Self::Rotation => crate::panels::study::ROTATION,
            Self::Replay => crate::panels::replay::NAME,
            Self::PastPrices => crate::panels::past::NAME,
            Self::CoveredCalls => crate::panels::covered_calls::NAME,
            Self::Rebalance => crate::panels::rebalance::NAME,
            Self::GroupStop => crate::panels::group_stop::NAME,
            Self::Assistant => crate::panels::assistant::NAME,
            Self::Pomodoro => crate::panels::pomodoro::NAME,
            Self::Calculator => crate::panels::calculator::NAME,
            Self::Video => crate::panels::video::NAME,
            Self::Safety => crate::panels::safety::NAME,
            Self::Automation => crate::panels::automation::NAME,
            Self::Agent => crate::panels::agent::NAME,
            Self::Basket => crate::panels::basket::NAME,
            Self::Payoff => crate::panels::payoff::NAME,
            Self::StrategyBuilder => crate::panels::strategy::NAME,
            Self::PnlDashboard => crate::panels::pnl::NAME,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> Vec<WidgetKind> {
        WidgetGroup::ALL
            .iter()
            .flat_map(|(_, kinds)| kinds.iter().copied())
            .collect()
    }

    #[::core::prelude::v1::test]
    fn every_widget_is_in_exactly_one_group() {
        let listed = all();
        assert_eq!(listed.len(), 47);
        assert!(
            listed
                .iter()
                .enumerate()
                .all(|(i, a)| !listed[i + 1..].contains(a))
        );
        let names: Vec<&str> = listed.iter().map(|k| k.name()).collect();
        assert!(
            names
                .iter()
                .enumerate()
                .all(|(i, a)| !names[i + 1..].contains(a))
        );
        let groups: Vec<&str> = WidgetGroup::ALL.iter().map(|(g, _)| g.name()).collect();
        assert_eq!(
            groups,
            vec![
                "Trading",
                "Tracking",
                "Studies",
                "Utilities",
                "Control",
                "Tools"
            ]
        );
        assert_eq!(WidgetGroup::ALL[0].1.len(), 10);
        assert_eq!(WidgetGroup::ALL[1].1.len(), 17);
        assert_eq!(WidgetGroup::ALL[2].1.len(), 6);
        assert_eq!(WidgetGroup::ALL[3].1.len(), 4);
        assert_eq!(WidgetGroup::ALL[4].1.len(), 4);
        assert_eq!(WidgetGroup::ALL[5].1.len(), 6);
    }

    #[::core::prelude::v1::test]
    fn every_widget_has_a_panel_of_its_own() {
        // Every group is built now.
        assert!(all().iter().all(|k| k.built()));
        let names: Vec<&str> = all().iter().map(|k| k.panel_name()).collect();
        let own: Vec<&&str> = names.iter().filter(|n| **n != COMING_PANEL).collect();
        assert!(
            own.iter()
                .enumerate()
                .all(|(i, a)| !own[i + 1..].contains(a))
        );
        for kind in all() {
            assert_eq!(kind.panel_name() == COMING_PANEL, !kind.built(), "{kind:?}");
        }
        assert!(WidgetKind::Scalper.linked() && !WidgetKind::Calculator.linked());
        // The assistant follows an instrument, as its design reference does;
        // the other helpers, the account-wide control widgets and the tools
        // on the shared basket do not.
        let unlinked: Vec<WidgetKind> = all().into_iter().filter(|k| !k.linked()).collect();
        assert_eq!(
            unlinked,
            vec![
                WidgetKind::Portfolio,
                WidgetKind::Market,
                WidgetKind::Crypto,
                WidgetKind::Rotation,
                WidgetKind::PastPrices,
                WidgetKind::Pomodoro,
                WidgetKind::Calculator,
                WidgetKind::Video,
                WidgetKind::Safety,
                WidgetKind::GroupStop,
                WidgetKind::Automation,
                WidgetKind::Agent,
                WidgetKind::Basket,
                WidgetKind::Payoff,
                WidgetKind::StrategyBuilder,
                WidgetKind::Rebalance,
                WidgetKind::PnlDashboard,
            ]
        );
        assert!(WidgetKind::OptionChain.linked());
    }

    #[::core::prelude::v1::test]
    fn kinds_save_as_snake_case() {
        let text = serde_json::to_string(&WidgetKind::OpenInterest).expect("json");
        assert_eq!(text, "\"open_interest\"");
        let text = serde_json::to_string(&WidgetKind::PnlDashboard).expect("json");
        assert_eq!(text, "\"pnl_dashboard\"");
    }
}
