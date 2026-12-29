//! Layouts: up to five saved docks, the ready-made templates and the file
//! that keeps them.
//!
//! A template is a tree of rows and tabsets with weights, as plain data
//! ([`Node`]); [`template_state`] turns it into the dock's own saved state,
//! with rows alternating across and down by depth, starting across. The
//! set of layouts ([`LayoutSet`]) is written to the same `desk-layout.json`
//! the desk always used. A file from before layouts, which held one bare
//! dock, still loads: it becomes one layout named "My layout".

use std::path::Path;

use flinttrade_desk_core::first_run::TraderKind;
use flinttrade_view::{theme::LinkColour, words::desk};
use gpui_kit::component::dock::{DockAreaState, PanelInfo, PanelState};
use gpui_kit::{Axis, px};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::{
    settings::{self, LAYOUT_VERSION},
    widgets::WidgetKind,
};

/// The layout file's format version, for the set of layouts.
pub const SET_VERSION: u32 = 2;
/// The most layouts the desk keeps.
pub const MAX_LAYOUTS: usize = 5;
/// The longest layout name, in characters.
pub const NAME_LIMIT: usize = 25;

/// The dock's container names.
pub const SPLIT: &str = "StackPanel";
/// The tab group's name.
pub const TABS: &str = "TabPanel";

/// The width and height a template's weights are laid out on before the
/// dock fits them to the window.
const NOMINAL: (f32, f32) = (1440.0, 860.0);

/// A template's tree: rows of tabsets, with weights.
#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    /// A row of children, across or down by depth.
    Split {
        /// Its share of its parent.
        weight: f32,
        /// What it holds.
        children: Vec<Node>,
    },
    /// A tabset of widgets.
    Pane {
        /// Its share of its parent.
        weight: f32,
        /// Its widgets, as tabs.
        widgets: Vec<WidgetKind>,
        /// The tab shown first.
        selected: usize,
    },
}

fn split(weight: f32, children: Vec<Node>) -> Node {
    Node::Split { weight, children }
}

fn pane(weight: f32, widgets: &[WidgetKind]) -> Node {
    Node::Pane {
        weight,
        widgets: widgets.to_vec(),
        selected: 0,
    }
}

impl Node {
    /// Its share of its parent.
    #[must_use]
    pub fn weight(&self) -> f32 {
        match self {
            Self::Split { weight, .. } | Self::Pane { weight, .. } => *weight,
        }
    }

    /// Every widget in the tree, in order.
    #[must_use]
    pub fn widgets(&self) -> Vec<WidgetKind> {
        match self {
            Self::Split { children, .. } => children.iter().flat_map(Self::widgets).collect(),
            Self::Pane { widgets, .. } => widgets.clone(),
        }
    }
}

/// The ready-made layouts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Template {
    /// The scalper beside positions, orders, the option chain and safety.
    Scalper,
    /// Chart and straddle over open interest, with the chain beside.
    Volatility,
    /// Chart, positions (with orders and safety) and the chain side by
    /// side.
    Classic,
    /// Watchlists (with automation) beside a larger chart.
    Watchlist,
    /// Chart beside straddle and open interest.
    Market,
    /// The broker's holdings under watchlists and a chart.
    Holdings,
    /// Strategies beside their P&L and a chart.
    Strategies,
}

impl Template {
    /// Every template, in the picker's order.
    pub const ALL: [Self; 7] = [
        Self::Scalper,
        Self::Volatility,
        Self::Classic,
        Self::Watchlist,
        Self::Market,
        Self::Holdings,
        Self::Strategies,
    ];

    /// The template's name.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Scalper => desk::TEMPLATE_SCALPER,
            Self::Volatility => desk::TEMPLATE_VOLATILITY,
            Self::Classic => desk::TEMPLATE_CLASSIC,
            Self::Watchlist => desk::TEMPLATE_WATCHLIST,
            Self::Market => desk::TEMPLATE_MARKET,
            Self::Holdings => desk::TEMPLATE_HOLDINGS,
            Self::Strategies => desk::TEMPLATE_STRATEGIES,
        }
    }

    /// What the template is for.
    #[must_use]
    pub const fn detail(self) -> &'static str {
        match self {
            Self::Scalper => desk::TEMPLATE_SCALPER_DETAIL,
            Self::Volatility => desk::TEMPLATE_VOLATILITY_DETAIL,
            Self::Classic => desk::TEMPLATE_CLASSIC_DETAIL,
            Self::Watchlist => desk::TEMPLATE_WATCHLIST_DETAIL,
            Self::Market => desk::TEMPLATE_MARKET_DETAIL,
            Self::Holdings => desk::TEMPLATE_HOLDINGS_DETAIL,
            Self::Strategies => desk::TEMPLATE_STRATEGIES_DETAIL,
        }
    }

    /// The template's tree. The root row runs across.
    #[must_use]
    pub fn tree(self) -> Node {
        use WidgetKind as W;
        match self {
            Self::Scalper => split(
                100.0,
                vec![
                    pane(75.0877, &[W::Scalper]),
                    pane(
                        24.9123,
                        &[W::Positions, W::Orders, W::OptionChain, W::Safety],
                    ),
                ],
            ),
            Self::Volatility => split(
                100.0,
                vec![
                    split(
                        63.0409,
                        vec![
                            Node::Pane {
                                weight: 51.1186,
                                widgets: vec![W::Chart, W::Straddle, W::StrategyBuilder],
                                selected: 1,
                            },
                            split(
                                48.8814,
                                vec![
                                    pane(52.9851, &[W::OpenInterest]),
                                    pane(47.0149, &[W::Positions, W::Orders]),
                                ],
                            ),
                        ],
                    ),
                    pane(
                        36.9591,
                        &[W::OptionChain, W::Basket, W::Payoff, W::Watchlists],
                    ),
                ],
            ),
            Self::Classic => split(
                100.0,
                vec![
                    pane(51.6432, &[W::Chart]),
                    pane(
                        23.3568,
                        &[W::Positions, W::Orders, W::PnlDashboard, W::Safety],
                    ),
                    pane(25.0, &[W::OptionChain, W::Basket, W::Watchlists]),
                ],
            ),
            Self::Watchlist => split(
                100.0,
                vec![
                    pane(26.5306, &[W::Watchlists, W::Automation]),
                    pane(73.4694, &[W::Chart, W::Positions, W::Orders]),
                ],
            ),
            Self::Market => split(
                100.0,
                vec![
                    pane(48.5965, &[W::Chart]),
                    split(
                        51.4035,
                        vec![
                            pane(52.2371, &[W::Straddle]),
                            pane(47.7629, &[W::OpenInterest]),
                        ],
                    ),
                ],
            ),
            Self::Holdings => split(
                100.0,
                vec![
                    pane(26.5306, &[W::Watchlists, W::News]),
                    split(
                        73.4694,
                        vec![
                            pane(50.0, &[W::Chart, W::Heatmap]),
                            pane(50.0, &[W::Portfolio, W::Positions, W::Orders]),
                        ],
                    ),
                ],
            ),
            Self::Strategies => split(
                100.0,
                vec![
                    pane(40.0, &[W::Automation]),
                    split(
                        60.0,
                        vec![
                            pane(55.0, &[W::Chart]),
                            pane(45.0, &[W::PnlDashboard, W::Positions, W::Orders, W::Safety]),
                        ],
                    ),
                ],
            ),
        }
    }
}

/// The layout that suits a kind of trader.
#[must_use]
pub const fn template_for(kind: TraderKind) -> Template {
    match kind {
        TraderKind::BuyOptions | TraderKind::Scalp => Template::Scalper,
        TraderKind::SellOptions => Template::Volatility,
        TraderKind::Learning | TraderKind::Futures => Template::Classic,
        TraderKind::SharesToday => Template::Watchlist,
        TraderKind::Hold | TraderKind::Tomorrow | TraderKind::Pledge => Template::Holdings,
        TraderKind::Strategies => Template::Strategies,
    }
}

/// The layouts for the kinds chosen, in order, each once and at most
/// [`MAX_LAYOUTS`].
#[must_use]
pub fn templates_for(kinds: &[TraderKind]) -> Vec<Template> {
    let mut out = Vec::new();
    for &kind in kinds {
        let template = template_for(kind);
        if !out.contains(&template) && out.len() < MAX_LAYOUTS {
            out.push(template);
        }
    }
    out
}

/// A widget's saved state as a new widget: its panel name, and its link
/// colour (`link`, or Not linked for a widget that follows nothing).
#[must_use]
pub fn widget_state(kind: WidgetKind, link: LinkColour) -> PanelState {
    let link = if kind.linked() {
        link
    } else {
        LinkColour::Unlinked
    };
    let mut state = PanelState::new(kind.panel_name());
    state.info = PanelInfo::panel(if kind.built() {
        json!({ "link": link })
    } else {
        json!({ "link": link, "widget": kind })
    });
    state
}

fn node_state(node: &Node, depth: usize, extent: (f32, f32), link: LinkColour) -> PanelState {
    match node {
        Node::Pane {
            widgets, selected, ..
        } => {
            let mut state = PanelState::new(TABS);
            state.info = PanelInfo::tabs((*selected).min(widgets.len().saturating_sub(1)));
            state.children = widgets.iter().map(|&k| widget_state(k, link)).collect();
            state
        }
        Node::Split { children, .. } => {
            let axis = if depth.is_multiple_of(2) {
                Axis::Horizontal
            } else {
                Axis::Vertical
            };
            let total: f32 = children
                .iter()
                .map(Node::weight)
                .sum::<f32>()
                .max(f32::EPSILON);
            let along = if axis == Axis::Horizontal {
                extent.0
            } else {
                extent.1
            };
            let mut sizes = Vec::with_capacity(children.len());
            let mut states = Vec::with_capacity(children.len());
            for child in children {
                let share = along * child.weight() / total;
                let child_extent = if axis == Axis::Horizontal {
                    (share, extent.1)
                } else {
                    (extent.0, share)
                };
                sizes.push(px(share.round()));
                states.push(node_state(child, depth + 1, child_extent, link));
            }
            let mut state = PanelState::new(SPLIT);
            state.info = PanelInfo::stack(sizes, axis);
            state.children = states;
            state
        }
    }
}

fn dock(center: PanelState) -> DockAreaState {
    DockAreaState {
        version: Some(LAYOUT_VERSION),
        center,
        left_dock: None,
        right_dock: None,
        bottom_dock: None,
    }
}

/// The dock state for `template`, with linked widgets on `link`.
#[must_use]
pub fn template_state(template: Template, link: LinkColour) -> DockAreaState {
    dock(node_state(&template.tree(), 0, NOMINAL, link))
}

/// A dock with nothing in it, which opens on the layout picker.
#[must_use]
pub fn empty_state() -> DockAreaState {
    let mut center = PanelState::new(SPLIT);
    center.info = PanelInfo::stack(Vec::new(), Axis::Horizontal);
    dock(center)
}

/// A dock holding one widget, for the first widget added to an empty
/// layout.
#[must_use]
pub fn single_widget_state(kind: WidgetKind, link: LinkColour) -> DockAreaState {
    dock(node_state(&pane(1.0, &[kind]), 0, NOMINAL, link))
}

/// A dock holding `kinds` in one tab group, for the tests.
#[cfg(test)]
#[must_use]
pub fn tabs_state(kinds: &[WidgetKind], link: LinkColour) -> DockAreaState {
    dock(node_state(&pane(1.0, kinds), 0, NOMINAL, link))
}

/// The widgets' panel names in a saved dock, in order.
#[must_use]
pub fn panel_names(state: &DockAreaState) -> Vec<String> {
    fn walk(state: &PanelState, out: &mut Vec<String>) {
        if state.panel_name == SPLIT || state.panel_name == TABS {
            for child in &state.children {
                walk(child, out);
            }
        } else {
            out.push(state.panel_name.clone());
        }
    }
    let mut out = Vec::new();
    walk(&state.center, &mut out);
    out
}

/// One saved layout.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedLayout {
    /// Its name, at most [`NAME_LIMIT`] characters.
    pub name: String,
    /// The dock.
    pub dock: DockAreaState,
}

/// The saved layouts and which one is shown.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LayoutSet {
    /// [`SET_VERSION`].
    pub version: u32,
    /// The layout shown.
    pub active: usize,
    /// From one to [`MAX_LAYOUTS`] layouts.
    pub layouts: Vec<SavedLayout>,
}

/// `name` cut to [`NAME_LIMIT`] characters and trimmed; `None` if nothing
/// is left.
#[must_use]
pub fn clean_name(name: &str) -> Option<String> {
    let cut: String = name.trim().chars().take(NAME_LIMIT).collect();
    let cut = cut.trim_end().to_owned();
    (!cut.is_empty()).then_some(cut)
}

impl LayoutSet {
    /// One layout made from `template`.
    #[must_use]
    pub fn from_template(template: Template, link: LinkColour) -> Self {
        Self {
            version: SET_VERSION,
            active: 0,
            layouts: vec![SavedLayout {
                name: template.name().to_owned(),
                dock: template_state(template, link),
            }],
        }
    }

    /// Puts `templates` at the top of the desk and shows the first. A desk
    /// with one layout gives it up for them; one with more keeps them and
    /// takes as many new ones as still fit.
    pub fn lay_out(&mut self, templates: &[Template], link: LinkColour) {
        let Some((&first, rest)) = templates.split_first() else {
            return;
        };
        if self.layouts.len() == 1 {
            *self = Self::from_template(first, link);
            for &template in rest {
                self.add(template.name(), template_state(template, link));
            }
            self.active = 0;
            return;
        }
        let mut shown = None;
        for &template in templates {
            let there = self.layouts.iter().position(|l| l.name == template.name());
            let at = there.or_else(|| self.add(template.name(), template_state(template, link)));
            shown = shown.or(at);
        }
        if let Some(at) = shown {
            self.active = at;
        }
    }

    /// The layout shown.
    #[must_use]
    pub fn active(&self) -> &SavedLayout {
        &self.layouts[self.active.min(self.layouts.len() - 1)]
    }

    /// Whether another layout fits.
    #[must_use]
    pub fn can_add(&self) -> bool {
        self.layouts.len() < MAX_LAYOUTS
    }

    /// `base`, or `base 2`, `base 3` and so on, whichever no layout has.
    #[must_use]
    pub fn unused_name(&self, base: &str) -> String {
        let taken = |n: &str| self.layouts.iter().any(|l| l.name == n);
        let base = clean_name(base).unwrap_or_else(|| desk::NEW_LAYOUT.to_owned());
        if !taken(&base) {
            return base;
        }
        (2..)
            .map(|i| {
                let suffix = format!(" {i}");
                let room = NAME_LIMIT.saturating_sub(suffix.chars().count());
                let stem: String = base.chars().take(room).collect();
                format!("{}{suffix}", stem.trim_end())
            })
            .find(|n| !taken(n))
            .unwrap_or(base)
    }

    /// Adds a layout named after `name` and shows it. Returns its place, or
    /// `None` when [`MAX_LAYOUTS`] are already kept.
    pub fn add(&mut self, name: &str, dock: DockAreaState) -> Option<usize> {
        if !self.can_add() {
            return None;
        }
        let name = self.unused_name(name);
        self.layouts.push(SavedLayout { name, dock });
        self.active = self.layouts.len() - 1;
        Some(self.active)
    }

    /// Removes layout `index`. Removing the last one leaves one empty
    /// layout, which opens on the picker.
    pub fn remove(&mut self, index: usize) {
        if index >= self.layouts.len() {
            return;
        }
        self.layouts.remove(index);
        if self.layouts.is_empty() {
            self.layouts.push(SavedLayout {
                name: desk::NEW_LAYOUT.to_owned(),
                dock: empty_state(),
            });
        }
        if self.active > index || self.active >= self.layouts.len() {
            self.active = self.active.saturating_sub(1);
        }
    }

    /// The set as read from a file, made safe: the right version, from one
    /// to [`MAX_LAYOUTS`] layouts, each with a dock of [`LAYOUT_VERSION`]
    /// and a name, and the shown one among them.
    fn checked(mut self) -> Option<Self> {
        if self.version != SET_VERSION {
            return None;
        }
        self.layouts
            .retain(|l| l.dock.version == Some(LAYOUT_VERSION));
        self.layouts.truncate(MAX_LAYOUTS);
        if self.layouts.is_empty() {
            return None;
        }
        for layout in &mut self.layouts {
            layout.name = clean_name(&layout.name).unwrap_or_else(|| desk::MY_LAYOUT.to_owned());
        }
        self.active = self.active.min(self.layouts.len() - 1);
        Some(self)
    }

    /// The one layout a file from before layouts held.
    #[must_use]
    pub fn from_old(dock: DockAreaState) -> Self {
        Self {
            version: SET_VERSION,
            active: 0,
            layouts: vec![SavedLayout {
                name: desk::MY_LAYOUT.to_owned(),
                dock,
            }],
        }
    }
}

/// The saved layouts in `path`: a set of layouts, or the one bare dock a
/// file from before layouts held. `None` when there is neither.
#[must_use]
pub fn read_set(path: &Path) -> Option<LayoutSet> {
    let text = std::fs::read_to_string(path).ok()?;
    if let Ok(set) = serde_json::from_str::<LayoutSet>(&text) {
        return set.checked();
    }
    settings::read_layout(path).map(LayoutSet::from_old)
}

/// Writes the layouts to `path`.
///
/// # Errors
///
/// The error from writing the file.
pub fn write_set(path: &Path, set: &LayoutSet) -> std::io::Result<()> {
    settings::write_json(path, set)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::component::dock::{PaneTree, PanelBuilder, PanelId, RootKind};

    /// Builds stand-in panels, as the dock's registry would, counting them.
    #[derive(Default)]
    struct Count(Vec<String>);

    impl PanelBuilder for Count {
        fn build(&mut self, state: &PanelState, _: &PanelInfo) -> PanelId {
            self.0.push(state.panel_name.clone());
            PanelId::from_u64(self.0.len() as u64)
        }
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "flinttrade-desk-layouts-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[::core::prelude::v1::test]
    fn templates_name_their_widgets_and_weights() {
        use WidgetKind as W;
        assert_eq!(
            Template::Scalper.tree().widgets(),
            vec![
                W::Scalper,
                W::Positions,
                W::Orders,
                W::OptionChain,
                W::Safety
            ]
        );
        assert_eq!(
            Template::Volatility.tree().widgets(),
            vec![
                W::Chart,
                W::Straddle,
                W::StrategyBuilder,
                W::OpenInterest,
                W::Positions,
                W::Orders,
                W::OptionChain,
                W::Basket,
                W::Payoff,
                W::Watchlists
            ]
        );
        assert_eq!(
            Template::Classic.tree().widgets(),
            vec![
                W::Chart,
                W::Positions,
                W::Orders,
                W::PnlDashboard,
                W::Safety,
                W::OptionChain,
                W::Basket,
                W::Watchlists
            ]
        );
        assert_eq!(
            Template::Watchlist.tree().widgets()[..2],
            [W::Watchlists, W::Automation]
        );
        // The safety widget sits a tab away in the templates made for
        // trading.
        for t in [Template::Scalper, Template::Classic] {
            assert!(t.tree().widgets().contains(&W::Safety), "{t:?}");
        }
        assert_eq!(
            Template::Market.tree().widgets(),
            vec![W::Chart, W::Straddle, W::OpenInterest]
        );
        let names: Vec<&str> = Template::ALL.iter().map(|t| t.name()).collect();
        assert!(
            names
                .iter()
                .enumerate()
                .all(|(i, a)| !names[i + 1..].contains(a))
        );
        // Every template has a chart, the scalper's spot chart included, so
        // the frame-timing bench always has one to measure.
        for t in Template::ALL {
            let w = t.tree().widgets();
            assert!(w.contains(&W::Chart) || w.contains(&W::Scalper), "{t:?}");
        }
    }

    #[::core::prelude::v1::test]
    fn the_kinds_chosen_become_layouts_once_each() {
        use TraderKind as K;
        assert_eq!(
            templates_for(&[K::Scalp, K::BuyOptions, K::Pledge, K::Hold]),
            [Template::Scalper, Template::Holdings]
        );
        assert!(templates_for(&[]).is_empty());
        assert_eq!(templates_for(&K::ALL).len(), MAX_LAYOUTS);

        let link = LinkColour::Blue;
        let names = |set: &LayoutSet| -> Vec<String> {
            set.layouts.iter().map(|l| l.name.clone()).collect()
        };
        // A new desk's one layout makes way.
        let mut set = LayoutSet::from_template(Template::Scalper, link);
        set.lay_out(&[Template::Holdings, Template::Classic], link);
        assert_eq!(names(&set), ["Holdings", "Classic"]);
        assert_eq!(set.active, 0);
        // A desk already arranged keeps what it has.
        set.lay_out(&[Template::Strategies, Template::Classic], link);
        assert_eq!(names(&set), ["Holdings", "Classic", "Strategies"]);
        assert_eq!(set.active, 2);
        set.lay_out(&[], link);
        assert_eq!(set.active, 2);
    }

    #[::core::prelude::v1::test]
    fn templates_become_dock_states_the_dock_can_read() {
        for template in Template::ALL {
            let state = template_state(template, LinkColour::Blue);
            assert_eq!(state.version, Some(LAYOUT_VERSION));
            assert_eq!(state.center.panel_name, SPLIT);
            assert_eq!(state.center.info.axis(), Some(Axis::Horizontal));
            let widgets = template.tree().widgets();
            let names: Vec<String> = widgets.iter().map(|w| w.panel_name().to_owned()).collect();
            assert_eq!(panel_names(&state), names);
            // The dock's own reader builds exactly these panels.
            let mut built = Count::default();
            let tree = PaneTree::from_state(&state.center, RootKind::Split, &mut built);
            assert_eq!(built.0, names, "{template:?}");
            assert_eq!(tree.panels().count(), widgets.len());
            // And it survives a trip through JSON.
            let text = serde_json::to_string(&state).expect("json");
            let back: DockAreaState = serde_json::from_str(&text).expect("json");
            assert_eq!(back, state);
        }
    }

    #[::core::prelude::v1::test]
    fn rows_alternate_and_sizes_follow_the_weights() {
        let state = template_state(Template::Volatility, LinkColour::Orange);
        let root = &state.center;
        let sizes = root.info.sizes().expect("sizes");
        assert_eq!(sizes.len(), 2);
        // 63.0409 : 36.9591 of 1,440.
        assert_eq!(sizes[0], px(908.0));
        assert_eq!(sizes[1], px(532.0));
        let inner = &root.children[0];
        assert_eq!(inner.panel_name, SPLIT);
        assert_eq!(inner.info.axis(), Some(Axis::Vertical));
        let deepest = &inner.children[1];
        assert_eq!(deepest.info.axis(), Some(Axis::Horizontal));
        // The chart's tabset opens on its second tab, the straddle.
        assert_eq!(inner.children[0].info.active_index(), Some(1));
        // Widgets carry their link colour.
        let chart = &inner.children[0].children[0];
        assert_eq!(chart.panel_name, crate::panels::chart::NAME);
        assert_eq!(chart.info, PanelInfo::panel(json!({ "link": "orange" })));
        // The straddle is built: its own panel, on the template's colour.
        let straddle = &inner.children[0].children[1];
        assert_eq!(straddle.panel_name, crate::panels::straddle::NAME);
        assert_eq!(straddle.info, PanelInfo::panel(json!({ "link": "orange" })));
        // A widget that follows nothing is never linked, and a built one
        // needs no placeholder's name.
        for kind in [
            WidgetKind::Calculator,
            WidgetKind::Pomodoro,
            WidgetKind::Video,
            WidgetKind::Safety,
            WidgetKind::Automation,
            WidgetKind::Agent,
            WidgetKind::Basket,
            WidgetKind::Payoff,
            WidgetKind::StrategyBuilder,
            WidgetKind::PnlDashboard,
        ] {
            let state = widget_state(kind, LinkColour::Blue);
            assert_eq!(state.panel_name, kind.panel_name());
            assert_eq!(state.info, PanelInfo::panel(json!({ "link": "none" })));
        }
        let assistant = widget_state(WidgetKind::Assistant, LinkColour::Blue);
        assert_eq!(assistant.info, PanelInfo::panel(json!({ "link": "blue" })));
    }

    #[::core::prelude::v1::test]
    fn an_empty_layout_holds_no_widgets() {
        let empty = empty_state();
        assert!(panel_names(&empty).is_empty());
        let mut built = Count::default();
        let tree = PaneTree::from_state(&empty.center, RootKind::Split, &mut built);
        assert_eq!(tree.panels().count(), 0);
        let one = single_widget_state(WidgetKind::Chart, LinkColour::Unlinked);
        assert_eq!(
            panel_names(&one),
            vec![crate::panels::chart::NAME.to_owned()]
        );
    }

    #[::core::prelude::v1::test]
    fn up_to_five_layouts_are_kept() {
        let mut set = LayoutSet::from_template(Template::Scalper, LinkColour::Unlinked);
        assert_eq!(set.active().name, "Scalper Zone");
        for _ in 0..4 {
            assert!(set.add(desk::NEW_LAYOUT, empty_state()).is_some());
        }
        assert_eq!(set.layouts.len(), MAX_LAYOUTS);
        assert_eq!(set.active, 4);
        assert!(!set.can_add());
        assert_eq!(set.add("One more", empty_state()), None);
        let names: Vec<&str> = set.layouts.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "Scalper Zone",
                "New layout",
                "New layout 2",
                "New layout 3",
                "New layout 4"
            ]
        );
        // Names are cut to 25 characters and never left blank.
        let long = clean_name("  A very long layout name indeed  ").expect("name");
        assert_eq!(long, "A very long layout name i");
        assert_eq!(clean_name("   "), None);
        set.layouts[1].name = long;
        assert_eq!(
            set.unused_name("A very long layout name indeed"),
            "A very long layout name 2"
        );
        // Removing keeps the shown layout in range.
        set.remove(4);
        assert_eq!(set.active, 3);
        set.active = 0;
        set.remove(2);
        assert_eq!(set.active, 0);
        assert_eq!(set.layouts.len(), 3);
        set.active = 2;
        set.remove(0);
        assert_eq!(set.active, 1);
        // Removing the last one leaves one empty layout.
        while set.layouts.len() > 1 {
            set.remove(0);
        }
        set.remove(0);
        assert_eq!(set.layouts.len(), 1);
        assert_eq!(set.active, 0);
        assert_eq!(set.active().name, desk::NEW_LAYOUT);
        assert!(panel_names(&set.active().dock).is_empty());
    }

    #[::core::prelude::v1::test]
    fn layouts_survive_a_round_trip_through_the_file() {
        let dir = scratch("round-trip");
        let path = dir.join(settings::LAYOUT_FILE);
        let mut set = LayoutSet::from_template(Template::Classic, LinkColour::Green);
        set.add("Market", template_state(Template::Market, LinkColour::Blue));
        set.active = 0;
        write_set(&path, &set).expect("write");
        assert_eq!(read_set(&path), Some(set.clone()));
        let text = std::fs::read_to_string(&path).expect("read");
        assert!(
            text.contains("\"version\": 2") && text.contains("\"Classic\""),
            "{text}"
        );

        // Damaged entries are made safe.
        let mut odd = set.clone();
        odd.active = 9;
        odd.layouts[1].name = "   ".to_owned();
        odd.layouts.push(SavedLayout {
            name: "Old dock".to_owned(),
            dock: DockAreaState {
                version: Some(0),
                ..empty_state()
            },
        });
        write_set(&path, &odd).expect("write");
        let read = read_set(&path).expect("set");
        assert_eq!(read.layouts.len(), 2);
        assert_eq!(read.active, 1);
        assert_eq!(read.layouts[1].name, desk::MY_LAYOUT);
        // Another set version, or nothing usable, reads as no layouts.
        write_set(
            &path,
            &LayoutSet {
                version: 3,
                ..set.clone()
            },
        )
        .expect("write");
        assert_eq!(read_set(&path), None);
        std::fs::write(&path, "not json").expect("write");
        assert_eq!(read_set(&path), None);
        assert_eq!(read_set(&dir.join("missing.json")), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[::core::prelude::v1::test]
    fn a_layout_saved_before_layouts_still_loads() {
        let dir = scratch("old-layout");
        let path = dir.join(settings::LAYOUT_FILE);
        std::fs::create_dir_all(&dir).expect("dir");
        // What the previous version wrote: one bare dock, with the chart,
        // the chain and the order panel, and a chart drawing.
        let old = r#"{
  "version": 1,
  "center": {
    "panel_name": "StackPanel",
    "children": [
      {
        "panel_name": "StackPanel",
        "children": [
          {
            "panel_name": "TabPanel",
            "children": [
              {
                "panel_name": "Chart",
                "children": [],
                "info": { "panel": { "bar_w": 12.0, "drawings": { "version": 1, "drawings": [] } } }
              }
            ],
            "info": { "tabs": { "active_index": 0 } }
          },
          {
            "panel_name": "TabPanel",
            "children": [ { "panel_name": "Chain", "children": [], "info": { "panel": null } } ],
            "info": { "tabs": { "active_index": 0 } }
          }
        ],
        "info": { "stack": { "sizes": [560.0, 300.0], "axis": 1 } }
      },
      {
        "panel_name": "TabPanel",
        "children": [ { "panel_name": "Order", "children": [], "info": { "panel": null } } ],
        "info": { "tabs": { "active_index": 0 } }
      }
    ],
    "info": { "stack": { "sizes": [1140.0, 300.0], "axis": 0 } }
  }
}"#;
        std::fs::write(&path, old).expect("write");
        let set = read_set(&path).expect("old layout");
        assert_eq!(set.layouts.len(), 1);
        assert_eq!(set.active().name, "My layout");
        assert_eq!(
            panel_names(&set.active().dock),
            vec!["Chart".to_owned(), "Chain".to_owned(), "Order".to_owned()]
        );
        let dock: DockAreaState = serde_json::from_str(old).expect("dock");
        assert_eq!(set.active().dock, dock);
        // Written back, it is a set of layouts from then on.
        write_set(&path, &set).expect("write");
        assert_eq!(read_set(&path), Some(set));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
