//! The main window's shell: the Practice frame, the top bar's place, the
//! price ticker and the dock that holds the widgets.
//!
//! The shell draws the frame and the ticker itself and runs the
//! dock (NSH's `DockArea`: splits and tab groups the user drags, resizes and
//! closes). What it does not draw, the host does, as native components
//! placed where the shell lays them out:
//!
//! - [`TOP_BAR`]: the top bar, across the window, with the layouts' tabs and
//!   the Widgets menu in it;
//! - [`PANEL`]: a widget, by its key (prop `key`), unless the host sends
//!   the widget as an NSH screen ([`crate::tracking`]: event
//!   [`crate::tracking::SCREEN_EVENT`] with the key), which the shell then
//!   draws itself in the widget's place, its presses posted as
//!   [`crate::tracking::ACT_POST`];
//! - [`TAB_TITLE`]: a widget's title in its tab (prop `key`);
//! - [`PANEL_MENU`]: the menu of a tab group's shown widget (prop `key`);
//! - [`PICKER`]: the layout picker an empty layout shows.
//!
//! The host and the shell talk over NSH's host channel, in JSON:
//!
//! - [`STATE_EVENT`] ([`ShellState`]): the layouts' names, the shown one,
//!   the Practice band and whether the layout is empty;
//! - [`TICKER_EVENT`] ([`Ticker`]): the prices in the strip under the top
//!   bar;
//! - [`LAYOUT_EVENT`] ([`ShownLayout`]): a layout to show, its widgets
//!   named by key (switching layouts, a template, the first start);
//! - [`PANEL_EVENT`] ([`PanelAction`]): add, close or zoom one widget;
//! - [`LAYOUT_POST`] ([`LayoutChanged`]): the layout after every change the
//!   user made (a drag, a resize, a tab chosen or closed), to save;
//! - [`SWITCH_POST`] ([`Switch`]) and [`ADD_LAYOUT_POST`]: a layout tab or
//!   the **+** pressed;
//! - [`REMOVED_POST`] ([`Removed`]): a widget left the dock for good.
//! - [`CHOICE_POST`] ([`chrome::Picked`]): something was picked in a bar or
//!   menu drawn here.
//!
//! The desk fills the slots with its own native parts. A host that has none
//! (a phone, the web, a terminal) sets [`ShellState::drawn_here`] and the
//! screen draws the same bars and menus itself from [`ShellState::chrome`],
//! with the layouts in a bar of their own, so all eight NSH platforms get one
//! look.
//!
//! Such a host usually runs in the same process as the shell. It then needs
//! no channel: [`show`], [`show_layout`], [`show_screen`] and
//! [`act_on_panel`] do what the events do, and [`crate::link::answer_here`]
//! takes the posts.
//!
//! The shell keeps no widget of its own: a widget is the host's, known here
//! by its key, so it keeps its state wherever it is dragged.

use nsh_base::{
    button,
    dock::{
        DockArea, DockAreaApi, DockAreaLayout, DockAreaState, DockDropIndicator, DockPanel,
        DockTab, DockTarget, PanelId, PanelKeys, PanelState, dock_area,
    },
    theme,
};
use nsh_core::JsonValue;
use nsh_core::element::Root;
use nsh_core::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{HashMap, HashSet};

use crate::chrome::{self, CHOICE_POST, Chrome, token as look_token};
use crate::icons::{Glyph, icon};
use crate::link::tell;
use crate::look::{Grounds, LOOK_TOKENS, size};
use crate::tracking::{self, ACT_POST, SCREEN_EVENT, Screen, Shown as ScreenShown, Tone};

/// The event that carries a [`ShellState`] from the host.
pub const STATE_EVENT: &str = "flinttrade.shell";
/// The event that carries a [`ShownLayout`] from the host.
pub const LAYOUT_EVENT: &str = "flinttrade.shell.layout";
/// The event that carries the [`Ticker`] from the host.
pub const TICKER_EVENT: &str = "flinttrade.shell.ticker";
/// The event that carries a [`PanelAction`] from the host.
pub const PANEL_EVENT: &str = "flinttrade.shell.panel";

/// The post that carries a [`LayoutChanged`] to the host.
pub const LAYOUT_POST: &str = "flinttrade.shell.layout-changed";
/// The post that carries a [`Switch`] to the host.
pub const SWITCH_POST: &str = "flinttrade.shell.switch";
/// The post the **+** of the layout bar makes (no data).
pub const ADD_LAYOUT_POST: &str = "flinttrade.shell.add-layout";
/// The post that carries a [`Removed`] to the host.
pub const REMOVED_POST: &str = "flinttrade.shell.removed";

/// The top bar (native component).
pub const TOP_BAR: &str = "flinttrade.top-bar";
/// A widget, by its key (native component, prop `key`).
pub const PANEL: &str = "flinttrade.panel";
/// A widget's title in its tab (native component, prop `key`).
pub const TAB_TITLE: &str = "flinttrade.tab-title";
/// The menu of a tab group's shown widget (native component, prop `key`).
pub const PANEL_MENU: &str = "flinttrade.panel-menu";
/// The layout picker of an empty layout (native component).
pub const PICKER: &str = "flinttrade.picker";

/// The colour tokens the Practice frame is drawn in, beside the theme's:
/// the frame, the band and the band's text.
pub const PRACTICE_FRAME_TOKEN: &str = "practice-frame";
/// See [`PRACTICE_FRAME_TOKEN`].
pub const PRACTICE_BAND_TOKEN: &str = "practice-band";
/// See [`PRACTICE_FRAME_TOKEN`].
pub const PRACTICE_INK_TOKEN: &str = "practice-ink";

/// The shell as an NSH app root, for a host to load. It declares the host
/// posts it makes: NSH refuses a post its root has not declared, and this
/// root may make no other.
#[must_use]
pub fn root() -> Root {
    let mut capabilities = nsh_core::access::Capabilities::default();
    capabilities.host = [
        LAYOUT_POST,
        SWITCH_POST,
        ADD_LAYOUT_POST,
        REMOVED_POST,
        CHOICE_POST,
        ACT_POST,
    ]
    .map(str::to_owned)
    .to_vec();
    Root::of::<DeskShell>().capabilities(capabilities)
}

/// What the shell shows besides the dock.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ShellState {
    /// The Practice band's words, while the desk is in Practice: the window
    /// is framed in the Practice colours ([`PRACTICE_FRAME_TOKEN`]) and the
    /// band runs across its top. `None`: no frame.
    pub band: Option<String>,
    /// The frame's width in points.
    pub frame_width: f32,
    /// The top bar's height in points.
    pub top_bar_height: f32,
    /// The saved layouts' names, in order.
    pub layouts: Vec<String>,
    /// The shown layout's index in [`ShellState::layouts`].
    pub active: usize,
    /// Whether another layout can be added.
    pub can_add: bool,
    /// What screen readers say for the **+**.
    pub add_label: String,
    /// What screen readers say for a tab's close button.
    pub close_label: String,
    /// What screen readers say for the button that lets a pane fill the
    /// window, and gives it back its place.
    #[serde(default)]
    pub expand_label: String,
    /// The shown layout has no widget: the picker shows instead of the
    /// dock.
    pub empty: bool,
    /// The interface typeface, by family name (empty: NSH's own).
    pub font: String,
    /// The theme's grounds: behind the whole page, behind every pane, the
    /// line under a pane's tabs and a layout card's picture. Empty ones
    /// leave the theme's flat colours.
    #[serde(default)]
    pub grounds: Grounds,
    /// The screen draws the bars, titles and menus itself, because the host
    /// has no native parts for the slots.
    #[serde(default)]
    pub drawn_here: bool,
    /// What the parts drawn here say.
    #[serde(default)]
    pub chrome: Chrome,
}

/// The strip of prices under the top bar; not drawn while it has none.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Ticker {
    /// What a screen reader calls it.
    pub label: String,
    /// The prices, in order.
    pub items: Vec<TickerItem>,
}

/// One price in the [`Ticker`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TickerItem {
    /// The symbol.
    pub name: String,
    /// Its last price, formatted.
    pub price: String,
    /// Its change on the day, formatted.
    pub change: String,
    /// The change's colour.
    pub tone: Tone,
}

/// A layout to show, its widgets named by key ([`PanelKeys`]: each leaf is
/// `{"id": key}`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ShownLayout {
    /// Counts the layouts the host sent: [`LayoutChanged`] carries the one
    /// it changed, so the host can tell a late report about the layout
    /// before.
    pub serial: u64,
    /// The layout.
    pub state: DockAreaState,
}

/// The layout after a change the user made.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LayoutChanged {
    /// The [`ShownLayout::serial`] of the layout it changed.
    pub serial: u64,
    /// The layout, its widgets named by key.
    pub state: DockAreaState,
}

/// What to do with one widget.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    /// Add it, shown: to the tab group [`PanelAction::beside`] names, else
    /// to the centre's first.
    Add,
    /// Close it, as its tab's close button does.
    Close,
    /// Zoom its tab group in, or out when it is zoomed.
    Zoom,
}

/// One widget and what to do with it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanelAction {
    /// What to do.
    pub action: Action,
    /// The widget's key.
    pub panel: String,
    /// For [`Action::Add`], a widget whose tab group it joins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub beside: Option<String>,
}

/// A layout tab pressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Switch {
    /// The layout's index.
    pub index: usize,
}

/// A widget left the dock for good (closed, or not in a layout shown).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Removed {
    /// The widget's key.
    pub panel: String,
}

/// What the host sent last; one per surface.
#[derive(Clone, Default, PartialEq)]
struct Shown(ShellState);

/// The ticker the host sent last; one per surface.
#[derive(Clone, Default, PartialEq)]
struct Prices(Ticker);

/// The widgets the host sends as NSH screens, by key; one per surface.
#[derive(Clone, Default, PartialEq)]
struct Screens(HashMap<String, Screen>);

/// The layout the dock shows and the serial it came with; one per surface.
#[derive(Clone, Default)]
struct Docked {
    serial: u64,
    layout: Option<DockAreaLayout>,
}

impl PartialEq for Docked {
    fn eq(&self, other: &Self) -> bool {
        self.serial == other.serial && self.layout == other.layout
    }
}

/// What a root in this process last asked of the dock ([`act_on_panel`]).
#[derive(Clone, Default)]
struct Asked {
    /// The action; `None` until one is asked for.
    action: Option<PanelAction>,
}

/// Shows the shell in this state, as [`STATE_EVENT`] does.
pub fn show(state: ShellState) {
    global::<Shown>().set(Shown(state));
}

/// Shows these prices in the ticker, as [`TICKER_EVENT`] does.
pub fn show_ticker(ticker: Ticker) {
    global::<Prices>().set(Prices(ticker));
}

/// Shows this layout in the dock, as [`LAYOUT_EVENT`] does.
pub fn show_layout(next: &ShownLayout) {
    global::<Docked>().set(Docked {
        serial: next.serial,
        layout: Some(DockAreaLayout::from_state(&next.state, &mut PanelKeys)),
    });
}

/// Shows `screen` in the widget named `key`, or takes it away, as
/// [`SCREEN_EVENT`] does.
pub fn show_screen(key: String, screen: Option<Screen>) {
    global::<Screens>().update(|Screens(map)| match screen {
        Some(screen) => {
            map.insert(key, screen);
        }
        None => {
            map.remove(&key);
        }
    });
}

/// Adds, closes or zooms one widget, as [`PANEL_EVENT`] does.
pub fn act_on_panel(action: PanelAction) {
    global::<Asked>().set(Asked {
        action: Some(action),
    });
}

/// Does `action` in the dock on show.
fn act(area: ComponentRef<DockArea>, action: PanelAction) {
    let Some(api) = area.api::<DockAreaApi>() else {
        log::warn!("{PANEL_EVENT}: no dock is shown");
        return;
    };
    let panel = PanelId::new(action.panel);
    match action.action {
        Action::Add => {
            let group = action
                .beside
                .and_then(|beside| api.group_of(PanelId::new(beside)));
            match group {
                Some(group) => {
                    let mut target = DockTarget::default();
                    target.group = group;
                    api.move_panel(panel, target);
                }
                None => api.add_panel(panel, None, None),
            }
        }
        Action::Close => api.close_panel(panel),
        Action::Zoom => {
            if let Some(group) = api.group_of(panel) {
                api.toggle_zoom(Some(group));
            }
        }
    }
}

fn token(name: &'static str, fallback: fn() -> AdaptiveColor) -> AdaptiveColor {
    theme().color(name).unwrap_or_else(fallback)
}

/// A ground's class, or none where the host sent an empty one.
fn class_of(class: String) -> Option<SharedString> {
    (!class.is_empty()).then(|| SharedString::from(class))
}

/// The shell: the root of the main window's surface.
#[component]
pub fn DeskShell() -> impl IntoElement {
    let shown = global::<Shown>();
    let docked = global::<Docked>();
    let screens = global::<Screens>();
    let area = component_ref::<DockArea>();
    on_host_event(
        SCREEN_EVENT,
        move |data: &JsonValue| match serde_json::from_value::<ScreenShown>(data.clone()) {
            Ok(ScreenShown { key, screen }) => show_screen(key, screen),
            Err(e) => log::warn!("{SCREEN_EVENT}: {e}"),
        },
    );
    on_host_event(
        STATE_EVENT,
        move |data: &JsonValue| match serde_json::from_value::<ShellState>(data.clone()) {
            Ok(state) => show(state),
            Err(e) => log::warn!("{STATE_EVENT}: {e}"),
        },
    );
    on_host_event(
        TICKER_EVENT,
        move |data: &JsonValue| match serde_json::from_value::<Ticker>(data.clone()) {
            Ok(ticker) => show_ticker(ticker),
            Err(e) => log::warn!("{TICKER_EVENT}: {e}"),
        },
    );
    on_host_event(
        LAYOUT_EVENT,
        move |data: &JsonValue| match serde_json::from_value::<ShownLayout>(data.clone()) {
            Ok(next) => show_layout(&next),
            Err(e) => log::warn!("{LAYOUT_EVENT}: {e}"),
        },
    );
    on_host_event(
        PANEL_EVENT,
        move |data: &JsonValue| match serde_json::from_value::<PanelAction>(data.clone()) {
            Ok(action) => act(area, action),
            Err(e) => log::warn!("{PANEL_EVENT}: {e}"),
        },
    );
    let asked = global::<Asked>();
    effect(move || {
        if let Some(action) = asked.with(|asked| asked.action.clone()) {
            untracked(|| act(area, action));
        }
    });
    let drawn = computed(move || shown.with(|Shown(s)| s.drawn_here));
    let said = computed(move || shown.with(|Shown(s)| s.chrome.clone()));
    let thumb = computed(move || shown.with(|Shown(s)| s.grounds.thumb.clone()));
    let framed = move || shown.with(|Shown(s)| s.band.is_some());
    let empty = computed(move || shown.with(|Shown(s)| s.empty));
    let top_bar_height = move || px(shown.with(|Shown(s)| s.top_bar_height));
    view()
        .flex_1()
        .flex_col()
        .font_family(move || SharedString::from(shown.with(|Shown(s)| s.font.clone())))
        .bg(move || theme().background)
        .app_class(move || class_of(shown.with(|Shown(s)| s.grounds.page.clone())))
        .border(move || {
            let width = shown.with(|Shown(s)| if s.band.is_some() { s.frame_width } else { 0.0 });
            AbsoluteLength::from(px(width))
        })
        .border_color(move || {
            if framed() {
                token(PRACTICE_FRAME_TOKEN, || theme().primary)
            } else {
                theme().border
            }
        })
        .child(dynamic(move || {
            shown.with(|Shown(s)| s.band.clone()).map(band)
        }))
        .child(dynamic(move || {
            if drawn.get() {
                chrome::top_bar(said).into_element()
            } else {
                native(TOP_BAR)
                    .test_id("top-bar")
                    .w_full()
                    .h(top_bar_height)
                    .flex_none()
                    .into_element()
            }
        }))
        .child(dynamic(move || {
            drawn.get().then(|| layout_bar(shown, said))
        }))
        .child(ticker())
        .child(view().flex_1().min_h_0().child(dynamic(move || {
            if !empty.get() {
                dock(docked, area, shown, screens, drawn, said).into_element()
            } else if drawn.get() {
                chrome::picker(said, thumb).into_element()
            } else {
                native(PICKER).test_id("picker").size_full().into_element()
            }
        })))
}

/// The Practice band across the top of the window.
fn band(words: String) -> AnyElement {
    text(words)
        .test_id("practice-band")
        .flex_none()
        .w_full()
        .px_3()
        .py_0p5()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .bg(move || token(PRACTICE_BAND_TOKEN, || theme().primary))
        .text_color(move || token(PRACTICE_INK_TOKEN, || theme().primary_foreground))
        .into_element()
}

/// The layout bar: a tab per saved layout, the **+**, and the Layouts and
/// Widgets menus at its end. Where the window is too narrow for every tab,
/// the tabs scroll sideways and the menus keep their place.
fn layout_bar(shown: Signal<Shown>, said: Memo<Chrome>) -> AnyElement {
    // Built again only when the layouts change, not with each price in the
    // ticker: a press is heard only by the tab it began on.
    let layouts = computed(move || shown.with(|Shown(s)| (s.layouts.clone(), s.active)));
    let tabs = dynamic(move || {
        let (names, active) = layouts.get();
        names
            .into_iter()
            .enumerate()
            .map(|(index, name)| layout_tab(index, name, index == active))
            .collect::<Vec<_>>()
    });
    let can_add = move || shown.with(|Shown(s)| s.can_add);
    let add_label = move || SharedString::from(shown.with(|Shown(s)| s.add_label.clone()));
    view()
        .test_id("layout-bar")
        .flex_none()
        .flex_row()
        .items_center()
        .px(px(size::DOCK_INSET))
        .py_1()
        .gap_1()
        .child(
            scroll()
                .horizontal()
                .scrollbar(false)
                .flex_shrink(1.0)
                .min_w(px(0.0))
                .child(view().flex_row().items_center().gap_1().child(tabs)),
        )
        .child(
            button()
                .test_id("add-layout")
                .disabled(move || !can_add())
                .accessibility_label(move || Some(add_label()))
                .flex_none()
                .rounded_sm()
                .px_2p5()
                .py_1()
                .bg(move || look_token(LOOK_TOKENS.add))
                .hover(|s| s.bg(move || look_token(LOOK_TOKENS.add_hover)))
                .active(|s| s.bg(move || look_token(LOOK_TOKENS.add_hover)))
                .on_press(|| tell(ADD_LAYOUT_POST, json!({})))
                .child(text("+").text_xs().text_color(move || theme().foreground)),
        )
        .child(view().flex_1())
        .child(chrome::layout_menus(said))
        .into_element()
}

/// The ticker: the prices in one line, which scrolls sideways where they do
/// not fit. Each follows its own figures, so a tick redraws one.
fn ticker() -> impl IntoElement {
    let prices = global::<Prices>();
    let count = computed(move || prices.with(|Prices(t)| t.items.len()));
    dynamic(move || {
        if count.get() == 0 {
            return None;
        }
        let one = |i: usize| {
            let item = computed(move || {
                prices.with(|Prices(t)| t.items.get(i).cloned().unwrap_or_default())
            });
            view()
                .flex_none()
                .flex_row()
                .items_center()
                .gap_1p5()
                .px_4()
                .child(
                    text(move || item.with(|p| p.name.clone()))
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || theme().muted_foreground),
                )
                .child(
                    text(move || item.with(|p| p.price.clone()))
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .font_family(tracking::numbers)
                        .tabular_nums()
                        .text_color(move || theme().foreground),
                )
                .child(
                    text(move || item.with(|p| p.change.clone()))
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .font_family(tracking::numbers)
                        .tabular_nums()
                        .text_color(move || tracking::ink(item.with(|p| p.tone))),
                )
        };
        Some(
            scroll()
                .test_id("ticker")
                .label(move || SharedString::from(prices.with(|Prices(t)| t.label.clone())))
                .horizontal()
                .scrollbar(false)
                .flex_none()
                .w_full()
                .h(px(size::TICKER))
                .bg(move || look_token(LOOK_TOKENS.add))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .h_full()
                        .px_2()
                        .children((0..count.get()).map(one)),
                )
                .into_element(),
        )
    })
}

/// One layout's tab in the layout bar: a quiet ground, and on the layout in
/// use its own ground with a soft glow around it.
fn layout_tab(index: usize, name: String, active: bool) -> AnyElement {
    button()
        .test_id(&format!("layout-{index}"))
        .selected(active)
        .flex_none()
        .rounded_sm()
        .px_2p5()
        .py_1()
        .bg(move || {
            look_token(if active {
                LOOK_TOKENS.tab_active
            } else {
                LOOK_TOKENS.tab
            })
        })
        .when(active, |b| {
            b.app_class(format!(
                "shadow-[0_0_8px_0_var(--{})]",
                LOOK_TOKENS.tab_glow
            ))
        })
        .when(!active, |b| {
            b.hover(|s| s.bg(move || look_token(LOOK_TOKENS.tab_hover)))
        })
        .on_press(move || {
            if let Ok(data) = serde_json::to_value(Switch { index }) {
                tell(SWITCH_POST, data);
            }
        })
        .child(
            text(name)
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || {
                    if active {
                        theme().foreground
                    } else {
                        theme().muted_foreground
                    }
                }),
        )
        .into_element()
}

/// How a pane stands in the dock: a hairline of padding, round corners and
/// half the gap between two panes on every side.
const PANE_CLASS: &str = "m-0.5 p-px rounded-md overflow-hidden";

/// Below this width NSH's dock shows one pane at a time.
const COMPACT_WIDTH: f32 = 600.0;

/// The widgets that share their pane with another one. Only there does the
/// tab in front need a ground of its own to stand out.
fn sharing(layout: Option<&DockAreaLayout>) -> HashSet<String> {
    fn walk(state: &PanelState, found: &mut HashSet<String>) {
        let leaves: Vec<String> = state
            .children
            .iter()
            .filter_map(|child| child.panel_id().map(|id| id.to_string()))
            .collect();
        if leaves.len() > 1 {
            found.extend(leaves);
        }
        for child in &state.children {
            walk(child, found);
        }
    }
    let mut found = HashSet::new();
    if let Some(layout) = layout {
        walk(&layout.to_state(&PanelKeys).center, &mut found);
    }
    found
}

/// The dock: the host's widgets in the layout it sent, rearranged by the
/// user, every change reported. Each group of tabs is a pane with round
/// corners, a little apart from its neighbours. In a window too narrow for
/// panes side by side, NSH shows one pane at a time and lists every widget in
/// one strip, and the layout itself stays as it was.
fn dock(
    docked: Signal<Docked>,
    area: ComponentRef<DockArea>,
    shown: Signal<Shown>,
    screens: Signal<Screens>,
    drawn: Memo<bool>,
    said: Memo<Chrome>,
) -> impl IntoElement {
    let close_label = move || SharedString::from(shown.with(|Shown(s)| s.close_label.clone()));
    let pane = move || {
        let ground = shown.with(|Shown(s)| s.grounds.pane.clone());
        class_of(format!("{PANE_CLASS} {ground}"))
    };
    let divider = move || class_of(shown.with(|Shown(s)| s.grounds.divider.clone()));
    let shared = computed(move || docked.with(|d| sharing(d.layout.as_ref())));
    // One strip for every widget: then every tab stands beside others.
    let narrow = signal(false);
    let area_view = dock_area()
        .layout(move || docked.with(|d| d.layout.clone()).unwrap_or_default())
        .group_class(pane)
        .tab_bar_class("flex-row items-center h-8 p-1 gap-0.5")
        .content_class("flex-1")
        .handle_class("bg-transparent")
        .handle_thumb_class(
            "h-10 w-1 rounded-full bg-look-grip opacity-0 group-hover:opacity-100 group-active:opacity-100",
        )
        .drawer_class("bg-look-menu border border-look-menu-line rounded-lg")
        .sheet_class("bg-look-menu border border-look-menu-line rounded-lg")
        .backdrop_class("bg-look-overlay")
        .render_tab(move |tab: &DockTab| {
            let key = tab.panel.to_string();
            let (active, closable) = (tab.active, tab.closable);
            let close = tab.panel.clone();
            let title = {
                let key = key.clone();
                dynamic(move || {
                    if drawn.get() {
                        chrome::tab_title(said, key.clone(), active)
                    } else {
                        native(TAB_TITLE)
                            .prop("key", json!(key.clone()))
                            .into_element()
                    }
                })
            };
            let filled = {
                let key = key.clone();
                move || active && (narrow.get() || shared.with(|keys| keys.contains(&key)))
            };
            view()
                .test_id(&format!("tab-{key}"))
                .flex_none()
                .flex_row()
                .items_center()
                .h_full()
                .px_2()
                .gap_1()
                .rounded_sm()
                .bg(move || {
                    if filled() {
                        look_token(LOOK_TOKENS.pane_tab)
                    } else {
                        AdaptiveColor::TRANSPARENT
                    }
                })
                .child(title)
                .when(closable, |v| {
                    v.child(
                        button()
                            .test_id(&format!("close-{key}"))
                            .accessibility_label(move || Some(close_label()))
                            .rounded_sm()
                            .hover(|s| s.bg(move || look_token(LOOK_TOKENS.add_hover)))
                            .active(|s| s.bg(move || look_token(LOOK_TOKENS.add_hover)))
                            .on_press(move || {
                                if let Some(api) = area.api::<DockAreaApi>() {
                                    api.close_panel(close.clone());
                                }
                            })
                            .h(px(18.0))
                            .w(px(18.0))
                            .items_center()
                            .justify_center()
                            .child(icon(Glyph::Close, 12.0)),
                    )
                })
        })
        .render_toolbar(move |tab: &DockTab| {
            let key = tab.panel.to_string();
            let panel = tab.panel.clone();
            let expand = move || {
                if let Some(api) = area.api::<DockAreaApi>()
                    && let Some(group) = api.group_of(panel.clone())
                {
                    api.toggle_zoom(Some(group));
                }
            };
            view()
                .flex_1()
                .flex_row()
                .items_center()
                .justify_end()
                .gap_0p5()
                .child(dynamic(move || {
                    if drawn.get() {
                        chrome::panel_menu(said, key.clone())
                    } else {
                        native(PANEL_MENU)
                            .test_id(&format!("menu-{key}"))
                            .prop("key", json!(key.clone()))
                            .into_element()
                    }
                }))
                .child(
                    button()
                        .test_id(&format!("expand-{}", tab.panel))
                        .accessibility_label(move || {
                            Some(SharedString::from(
                                shown.with(|Shown(s)| s.expand_label.clone()),
                            ))
                        })
                        .h(px(22.0))
                        .w(px(22.0))
                        .items_center()
                        .justify_center()
                        .rounded_sm()
                        .hover(|s| s.bg(move || look_token(LOOK_TOKENS.add_hover)))
                        .on_press(expand)
                        .child(icon(Glyph::Expand, 13.0)),
                )
        })
        .render_panel(move |panel: &DockPanel| {
            let key = panel.id.to_string();
            let panel_id = format!("panel-{key}");
            // A widget the host sends as a screen is drawn here; any other
            // is the host's own, placed by its key.
            let mine = {
                let key = key.clone();
                computed(move || screens.with(|Screens(map)| map.get(&key).cloned()))
            };
            let is_screen = computed(move || mine.with(Option::is_some));
            let content = dynamic(move || {
                if is_screen.get() {
                    // Padded at the top as a tab group pads the host's
                    // widgets.
                    view()
                        .size_full()
                        .pt_2()
                        .child(tracking::draw(key.clone(), mine))
                        .into_element()
                } else if drawn.get() {
                    chrome::nothing(said)
                } else {
                    native(PANEL)
                        .prop("key", json!(key.clone()))
                        .size_full()
                        .into_element()
                }
            });
            view()
                .test_id(&panel_id)
                .size_full()
                .flex_col()
                .child(view().flex_none().w_full().h(px(1.0)).app_class(divider))
                .child(
                    view()
                        .flex_1()
                        .min_h_0()
                        .relative()
                        .child(view().absolute().inset_0().child(content)),
                )
        })
        .render_drop_indicator(|_: &DockDropIndicator| {
            view()
                .size_full()
                .bg(move || theme().primary.opacity(0.15))
                .border_2()
                .border_color(move || theme().primary)
        })
        .on_layout_change(move |next: &DockAreaLayout| {
            let serial = docked.with_untracked(|d| d.serial);
            docked.set(Docked {
                serial,
                layout: Some(next.clone()),
            });
            let changed = LayoutChanged {
                serial,
                state: next.to_state(&PanelKeys),
            };
            if let Ok(data) = serde_json::to_value(changed) {
                tell(LAYOUT_POST, data);
            }
        })
        .on_panel_remove(move |panel: &PanelId| {
            if let Ok(data) = serde_json::to_value(Removed {
                panel: panel.to_string(),
            }) {
                tell(REMOVED_POST, data);
            }
        })
        .component_ref(&area)
        .size_full();
    view()
        .size_full()
        .p_1()
        .pt_0()
        .on_layout(move |frame: &Bounds<Points>| {
            let now = frame.size.width < px(COMPACT_WIDTH);
            if narrow.get_untracked() != now {
                narrow.set(now);
            }
        })
        .child(area_view)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_base::dock::DockLayout;

    #[test]
    fn a_layout_crosses_the_channel_by_its_keys() {
        let layout = DockAreaLayout::new(
            DockLayout::h_split()
                .child(DockLayout::tabs().panel("w1").panel("w2"), None)
                .child(DockLayout::tabs().panel("w3"), None),
        );
        let shown = ShownLayout {
            serial: 4,
            state: layout.to_state(&PanelKeys),
        };
        let json = serde_json::to_value(&shown).unwrap();
        let back: ShownLayout = serde_json::from_value(json).unwrap();
        assert_eq!(back, shown);
        let again = DockAreaLayout::from_state(&back.state, &mut PanelKeys);
        let keys: Vec<String> = again
            .to_state(&PanelKeys)
            .center
            .children
            .iter()
            .flat_map(|group| group.children.iter())
            .filter_map(|leaf| leaf.panel_id().map(|id| id.to_string()))
            .collect();
        assert_eq!(keys, ["w1", "w2", "w3"]);
    }

    #[test]
    fn actions_name_themselves_in_words() {
        let action = PanelAction {
            action: Action::Zoom,
            panel: "w7".into(),
            beside: None,
        };
        assert_eq!(
            serde_json::to_value(action).unwrap(),
            json!({ "action": "zoom", "panel": "w7" })
        );
    }
}
