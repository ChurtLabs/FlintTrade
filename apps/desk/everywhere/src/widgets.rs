//! The widgets this desk can dock, and the ready-made layouts.
//!
//! The names come from the desk's own wording (`flinttrade_view::words`), so
//! a widget is called the same on a phone as on the computer desk, and the
//! five layouts are the same trees with the same shares.

use flinttrade_screens::chrome::Thumb;
use flinttrade_view::words::{desk as words, glossary};
use nsh_base::dock::DockLayout;
use nsh_core::prelude::px;

/// One widget the desk can dock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Widget {
    /// The widget's own short code.
    pub code: &'static str,
    /// Its name, on its tab and in the Widgets menu.
    pub name: &'static str,
    /// The group it stands in, in the Widgets menu.
    pub group: &'static str,
}

/// One widget, written in a line.
const fn widget(code: &'static str, name: &'static str, group: &'static str) -> Widget {
    Widget { code, name, group }
}

/// Every widget, in the order of the Widgets menu.
pub static WIDGETS: [Widget; 24] = [
    widget("chart", words::CHART, words::GROUP_TRADING),
    widget("option_chain", glossary::OPTION_CHAIN, words::GROUP_TRADING),
    widget("scalper", words::SCALPER, words::GROUP_TRADING),
    widget(
        "open_interest",
        words::WIDGET_OPEN_INTEREST,
        words::GROUP_TRADING,
    ),
    widget("straddle", words::WIDGET_STRADDLE, words::GROUP_TRADING),
    widget("depth", words::WIDGET_DEPTH, words::GROUP_TRADING),
    widget(
        "order_ticket",
        words::WIDGET_ORDER_TICKET,
        words::GROUP_TRADING,
    ),
    widget("positions", words::WIDGET_POSITIONS, words::GROUP_TRACKING),
    widget("portfolio", words::WIDGET_PORTFOLIO, words::GROUP_TRACKING),
    widget("orders", words::WIDGET_ORDERS, words::GROUP_TRACKING),
    widget(
        "watchlists",
        words::WIDGET_WATCHLISTS,
        words::GROUP_TRACKING,
    ),
    widget("news", words::WIDGET_NEWS, words::GROUP_TRACKING),
    widget("heatmap", words::WIDGET_HEATMAP, words::GROUP_TRACKING),
    widget("assistant", words::WIDGET_ASSISTANT, words::GROUP_UTILITIES),
    widget("pomodoro", words::WIDGET_POMODORO, words::GROUP_UTILITIES),
    widget(
        "calculator",
        words::WIDGET_CALCULATOR,
        words::GROUP_UTILITIES,
    ),
    widget("video", words::WIDGET_VIDEO, words::GROUP_UTILITIES),
    widget("safety", words::WIDGET_SAFETY, words::GROUP_CONTROL),
    widget("automation", words::WIDGET_AUTOMATION, words::GROUP_CONTROL),
    widget("agent", words::WIDGET_AGENT, words::GROUP_CONTROL),
    widget("basket", words::WIDGET_BASKET, words::GROUP_TOOLS),
    widget("payoff", words::WIDGET_PAYOFF, words::GROUP_TOOLS),
    widget(
        "strategy_builder",
        words::WIDGET_STRATEGY_BUILDER,
        words::GROUP_TOOLS,
    ),
    widget(
        "pnl_dashboard",
        words::WIDGET_PNL_DASHBOARD,
        words::GROUP_TOOLS,
    ),
];

/// The widget with this code.
pub(crate) fn find(code: &str) -> Option<&'static Widget> {
    WIDGETS.iter().find(|one| one.code == code)
}

/// Part of a ready-made layout. Each number is the part's share of the room
/// around it, in hundredths.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tree {
    /// Parts next to each other. The outermost ones stand side by side, and
    /// each level inside turns the other way.
    Split(f32, &'static [Tree]),
    /// A group of tabs: the widgets' codes and which tab is in front.
    Pane(f32, &'static [&'static str], usize),
}

impl Tree {
    /// The part's share of the room around it.
    #[must_use]
    pub const fn share(&self) -> f32 {
        match self {
            Self::Split(share, _) | Self::Pane(share, _, _) => *share,
        }
    }
}

/// One ready-made layout on the first screen of an empty layout.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Template {
    /// The layout's own short code.
    pub code: &'static str,
    /// Its name, on its card.
    pub name: &'static str,
    /// What it is good for, under the name.
    pub detail: &'static str,
    /// Which widgets it opens, and where.
    pub tree: Tree,
}

/// The five ready-made layouts, in the desk's order.
pub const TEMPLATES: [Template; 5] = [
    Template {
        code: "scalper",
        name: words::TEMPLATE_SCALPER,
        detail: words::TEMPLATE_SCALPER_DETAIL,
        tree: Tree::Split(
            100.0,
            &[
                Tree::Pane(75.0877, &["scalper"], 0),
                Tree::Pane(
                    24.9123,
                    &["positions", "orders", "option_chain", "safety"],
                    0,
                ),
            ],
        ),
    },
    Template {
        code: "volatility",
        name: words::TEMPLATE_VOLATILITY,
        detail: words::TEMPLATE_VOLATILITY_DETAIL,
        tree: Tree::Split(
            100.0,
            &[
                Tree::Split(
                    63.0409,
                    &[
                        Tree::Pane(51.1186, &["chart", "straddle", "strategy_builder"], 1),
                        Tree::Split(
                            48.8814,
                            &[
                                Tree::Pane(52.9851, &["open_interest"], 0),
                                Tree::Pane(47.0149, &["positions", "orders"], 0),
                            ],
                        ),
                    ],
                ),
                Tree::Pane(
                    36.9591,
                    &["option_chain", "basket", "payoff", "watchlists"],
                    0,
                ),
            ],
        ),
    },
    Template {
        code: "classic",
        name: words::TEMPLATE_CLASSIC,
        detail: words::TEMPLATE_CLASSIC_DETAIL,
        tree: Tree::Split(
            100.0,
            &[
                Tree::Pane(51.6432, &["chart"], 0),
                Tree::Pane(
                    23.3568,
                    &["positions", "orders", "pnl_dashboard", "safety"],
                    0,
                ),
                Tree::Pane(25.0, &["option_chain", "basket", "watchlists"], 0),
            ],
        ),
    },
    Template {
        code: "watchlist",
        name: words::TEMPLATE_WATCHLIST,
        detail: words::TEMPLATE_WATCHLIST_DETAIL,
        tree: Tree::Split(
            100.0,
            &[
                Tree::Pane(26.5306, &["watchlists", "automation"], 0),
                Tree::Pane(73.4694, &["chart", "positions", "orders"], 0),
            ],
        ),
    },
    Template {
        code: "market",
        name: words::TEMPLATE_MARKET,
        detail: words::TEMPLATE_MARKET_DETAIL,
        tree: Tree::Split(
            100.0,
            &[
                Tree::Pane(48.5965, &["chart"], 0),
                Tree::Split(
                    51.4035,
                    &[
                        Tree::Pane(52.2371, &["straddle"], 0),
                        Tree::Pane(47.7629, &["open_interest"], 0),
                    ],
                ),
            ],
        ),
    },
];

/// How wide a hundredth is in the sizes the dock starts from. The dock keeps
/// the proportions when its own room is wider or narrower.
const HUNDREDTH: f32 = 14.4;

/// The small drawing of a layout on its card.
pub(crate) fn thumb(tree: &Tree) -> Thumb {
    match tree {
        Tree::Split(share, parts) => Thumb::split(*share, parts.iter().map(thumb).collect()),
        Tree::Pane(share, _, _) => Thumb::pane(*share),
    }
}

/// The layout as the dock builds it. `across` says whether its parts stand
/// side by side, and `open` gives each widget the key of its own tab.
pub(crate) fn dock(
    tree: &Tree,
    across: bool,
    open: &mut dyn FnMut(&'static Widget) -> String,
) -> DockLayout {
    match tree {
        Tree::Split(_, parts) => {
            let mut held = if across {
                DockLayout::h_split()
            } else {
                DockLayout::v_split()
            };
            for part in *parts {
                let size = px(part.share() * HUNDREDTH);
                held = held.child(dock(part, !across, open), Some(size));
            }
            held
        }
        Tree::Pane(_, codes, front) => {
            let mut held = DockLayout::tabs();
            for widget in codes.iter().filter_map(|code| find(code)) {
                held = held.panel(open(widget));
            }
            held.active_index(*front)
        }
    }
}
