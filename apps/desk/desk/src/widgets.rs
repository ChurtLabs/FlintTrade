//! The widgets a layout can hold: their names, their groups in the widgets
//! panel, and which of them are built yet.
//!
//! Every widget is a dock panel. The built ones (the Trading group: the
//! chart, the option chain, the scalper, open interest, the straddle and
//! depth; and the Tracking group: positions, orders, watchlists, news and
//! the heatmap) have panels of their own; the rest are listed in
//! the widgets panel but disabled, and a layout that names one (a template
//! does) shows a placeholder that keeps its place.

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
    /// Open positions.
    Positions,
    /// The day's orders.
    Orders,
    /// Watchlists.
    Watchlists,
    /// News.
    News,
    /// A heatmap of the market.
    Heatmap,
    /// The assistant.
    Assistant,
    /// A pomodoro timer.
    Pomodoro,
    /// A calculator.
    Calculator,
    /// A video.
    Video,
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
}

impl WidgetGroup {
    /// The groups, in the panel's order, each with its widgets.
    pub const ALL: [(Self, &'static [WidgetKind]); 3] = [
        (
            Self::Trading,
            &[
                WidgetKind::Chart,
                WidgetKind::OptionChain,
                WidgetKind::Scalper,
                WidgetKind::OpenInterest,
                WidgetKind::Straddle,
                WidgetKind::Depth,
            ],
        ),
        (
            Self::Tracking,
            &[
                WidgetKind::Positions,
                WidgetKind::Orders,
                WidgetKind::Watchlists,
                WidgetKind::News,
                WidgetKind::Heatmap,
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
    ];

    /// The group's heading.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Trading => desk::GROUP_TRADING,
            Self::Tracking => desk::GROUP_TRACKING,
            Self::Utilities => desk::GROUP_UTILITIES,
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
            Self::Positions => desk::WIDGET_POSITIONS,
            Self::Orders => desk::WIDGET_ORDERS,
            Self::Watchlists => desk::WIDGET_WATCHLISTS,
            Self::News => desk::WIDGET_NEWS,
            Self::Heatmap => desk::WIDGET_HEATMAP,
            Self::Assistant => desk::WIDGET_ASSISTANT,
            Self::Pomodoro => desk::WIDGET_POMODORO,
            Self::Calculator => desk::WIDGET_CALCULATOR,
            Self::Video => desk::WIDGET_VIDEO,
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
                | Self::Positions
                | Self::Orders
                | Self::Watchlists
                | Self::News
                | Self::Heatmap
        )
    }

    /// Whether the widget follows an instrument, and so takes a link colour.
    #[must_use]
    pub const fn linked(self) -> bool {
        !matches!(self, Self::Pomodoro | Self::Calculator | Self::Video)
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
            Self::Positions => crate::panels::positions::NAME,
            Self::Orders => crate::panels::orders::NAME,
            Self::Watchlists => crate::panels::watchlists::NAME,
            Self::News => crate::panels::news::NAME,
            Self::Heatmap => crate::panels::heatmap::NAME,
            _ => COMING_PANEL,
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
        assert_eq!(listed.len(), 15);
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
        assert_eq!(groups, vec!["Trading", "Tracking", "Utilities"]);
        assert_eq!(WidgetGroup::ALL[0].1.len(), 6);
        assert_eq!(WidgetGroup::ALL[1].1.len(), 5);
        assert_eq!(WidgetGroup::ALL[2].1.len(), 4);
    }

    #[::core::prelude::v1::test]
    fn only_the_built_widgets_have_panels_of_their_own() {
        let built: Vec<WidgetKind> = all().into_iter().filter(|k| k.built()).collect();
        assert_eq!(
            built,
            vec![
                WidgetKind::Chart,
                WidgetKind::OptionChain,
                WidgetKind::Scalper,
                WidgetKind::OpenInterest,
                WidgetKind::Straddle,
                WidgetKind::Depth,
                WidgetKind::Positions,
                WidgetKind::Orders,
                WidgetKind::Watchlists,
                WidgetKind::News,
                WidgetKind::Heatmap,
            ]
        );
        // The Trading and Tracking groups are built; Utilities are not yet.
        assert!(WidgetGroup::ALL[0].1.iter().all(|k| k.built()));
        assert!(WidgetGroup::ALL[1].1.iter().all(|k| k.built()));
        assert!(WidgetGroup::ALL[2].1.iter().all(|k| !k.built()));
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
    }

    #[::core::prelude::v1::test]
    fn kinds_save_as_snake_case() {
        let text = serde_json::to_string(&WidgetKind::OpenInterest).expect("json");
        assert_eq!(text, "\"open_interest\"");
    }
}
