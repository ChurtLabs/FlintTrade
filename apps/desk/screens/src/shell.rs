//! The main window's shell: the Practice frame, the top bar's place, the
//! layout bar and the dock that holds the widgets.
//!
//! The shell draws the frame and the layout bar's tabs itself and runs the
//! dock (NSH's `DockArea`: splits and tab groups the user drags, resizes and
//! closes). What it does not draw, the host does, as native components
//! placed where the shell lays them out:
//!
//! - [`TOP_BAR`]: the top bar, across the window;
//! - [`LAYOUT_MENUS`]: the Layouts and Widgets menus at the end of the
//!   layout bar;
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
//! - [`LAYOUT_EVENT`] ([`ShownLayout`]): a layout to show, its widgets
//!   named by key (switching layouts, a template, the first start);
//! - [`PANEL_EVENT`] ([`PanelAction`]): add, close or zoom one widget;
//! - [`LAYOUT_POST`] ([`LayoutChanged`]): the layout after every change the
//!   user made (a drag, a resize, a tab chosen or closed), to save;
//! - [`SWITCH_POST`] ([`Switch`]) and [`ADD_LAYOUT_POST`]: a layout tab or
//!   the **+** pressed;
//! - [`REMOVED_POST`] ([`Removed`]): a widget left the dock for good.
//!
//! The shell keeps no widget of its own: a widget is the host's, known here
//! by its key, so it keeps its state wherever it is dragged.

use nsh_base::{
    button,
    dock::{
        DockArea, DockAreaApi, DockAreaLayout, DockAreaState, DockDropIndicator, DockPanel,
        DockTab, PanelId, PanelKeys, dock_area,
    },
    theme,
};
use nsh_core::JsonValue;
use nsh_core::element::Root;
use nsh_core::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashMap;

use crate::tracking::{self, ACT_POST, SCREEN_EVENT, Screen, Shown as ScreenShown};

/// The event that carries a [`ShellState`] from the host.
pub const STATE_EVENT: &str = "flinttrade.shell";
/// The event that carries a [`ShownLayout`] from the host.
pub const LAYOUT_EVENT: &str = "flinttrade.shell.layout";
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
/// The Layouts and Widgets menus (native component).
pub const LAYOUT_MENUS: &str = "flinttrade.layout-menus";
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
    /// The shown layout has no widget: the picker shows instead of the
    /// dock.
    pub empty: bool,
    /// The interface typeface, by family name (empty: NSH's own).
    pub font: String,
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
    /// Add it to the centre, shown in its first tab group.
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

fn token(name: &'static str, fallback: fn() -> AdaptiveColor) -> AdaptiveColor {
    theme().color(name).unwrap_or_else(fallback)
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
            Ok(ScreenShown { key, screen }) => screens.update(|Screens(map)| match screen {
                Some(screen) => {
                    map.insert(key, screen);
                }
                None => {
                    map.remove(&key);
                }
            }),
            Err(e) => log::warn!("{SCREEN_EVENT}: {e}"),
        },
    );
    on_host_event(
        STATE_EVENT,
        move |data: &JsonValue| match serde_json::from_value::<ShellState>(data.clone()) {
            Ok(state) => shown.set(Shown(state)),
            Err(e) => log::warn!("{STATE_EVENT}: {e}"),
        },
    );
    on_host_event(
        LAYOUT_EVENT,
        move |data: &JsonValue| match serde_json::from_value::<ShownLayout>(data.clone()) {
            Ok(next) => docked.set(Docked {
                serial: next.serial,
                layout: Some(DockAreaLayout::from_state(&next.state, &mut PanelKeys)),
            }),
            Err(e) => log::warn!("{LAYOUT_EVENT}: {e}"),
        },
    );
    on_host_event(PANEL_EVENT, move |data: &JsonValue| {
        let action = match serde_json::from_value::<PanelAction>(data.clone()) {
            Ok(action) => action,
            Err(e) => {
                log::warn!("{PANEL_EVENT}: {e}");
                return;
            }
        };
        let Some(api) = area.api::<DockAreaApi>() else {
            log::warn!("{PANEL_EVENT}: no dock is shown");
            return;
        };
        let panel = PanelId::new(action.panel);
        match action.action {
            Action::Add => api.add_panel(panel, None, None),
            Action::Close => api.close_panel(panel),
            Action::Zoom => {
                if let Some(group) = api.group_of(panel) {
                    api.toggle_zoom(Some(group));
                }
            }
        }
    });
    let framed = move || shown.with(|Shown(s)| s.band.is_some());
    let empty = computed(move || shown.with(|Shown(s)| s.empty));
    let top_bar_height = move || px(shown.with(|Shown(s)| s.top_bar_height));
    view()
        .flex_1()
        .flex_col()
        .font_family(move || SharedString::from(shown.with(|Shown(s)| s.font.clone())))
        .bg(move || theme().background)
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
        .child(
            native(TOP_BAR)
                .test_id("top-bar")
                .w_full()
                .h(top_bar_height)
                .flex_none(),
        )
        .child(layout_bar(shown))
        .child(view().flex_1().min_h_0().child(dynamic(move || {
            if empty.get() {
                native(PICKER).test_id("picker").size_full().into_element()
            } else {
                dock(docked, area, shown, screens).into_element()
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

/// The layout bar: a tab per saved layout, the **+**, and the host's
/// Layouts and Widgets menus at its end.
fn layout_bar(shown: Signal<Shown>) -> impl IntoElement {
    let tabs = dynamic(move || {
        let (names, active) = shown.with(|Shown(s)| (s.layouts.clone(), s.active));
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
        .px_2()
        .py_1()
        .gap_1()
        .border_b_1()
        .border_color(move || theme().border)
        .child(tabs)
        .child(
            button()
                .test_id("add-layout")
                .disabled(move || !can_add())
                .accessibility_label(move || Some(add_label()))
                .rounded_md()
                .px_2()
                .py_0p5()
                .active(|s| s.bg(move || theme().accent))
                .on_press(|| host_post(ADD_LAYOUT_POST, json!({})))
                .child(text("+").text_sm().text_color(move || theme().foreground)),
        )
        .child(view().flex_1())
        .child(native(LAYOUT_MENUS).test_id("layout-menus").flex_none())
}

/// One layout's tab in the layout bar.
fn layout_tab(index: usize, name: String, active: bool) -> AnyElement {
    button()
        .test_id(&format!("layout-{index}"))
        .selected(active)
        .rounded_md()
        .px_2()
        .py_0p5()
        .when(active, |b| b.bg(move || theme().primary))
        .active(|s| s.bg(move || theme().accent))
        .on_press(move || {
            if let Ok(data) = serde_json::to_value(Switch { index }) {
                host_post(SWITCH_POST, data);
            }
        })
        .child(text(name).text_sm().text_color(move || {
            if active {
                theme().primary_foreground
            } else {
                theme().foreground
            }
        }))
        .into_element()
}

/// The dock: the host's widgets in the layout it sent, rearranged by the
/// user, every change reported.
fn dock(
    docked: Signal<Docked>,
    area: ComponentRef<DockArea>,
    shown: Signal<Shown>,
    screens: Signal<Screens>,
) -> impl IntoElement {
    let close_label = move || SharedString::from(shown.with(|Shown(s)| s.close_label.clone()));
    dock_area()
        .layout(move || docked.with(|d| d.layout.clone()).unwrap_or_default())
        .compact(false)
        .tab_bar_class("flex-row items-stretch h-8 border-b border-border")
        .handle_class("bg-border")
        .content_class("flex-1")
        .render_tab(move |tab: &DockTab| {
            let key = tab.panel.to_string();
            let (active, closable) = (tab.active, tab.closable);
            let close = tab.panel.clone();
            view()
                .test_id(&format!("tab-{key}"))
                .flex_row()
                .items_center()
                .h_full()
                .pl_3()
                .pr_1()
                .gap_1()
                .border_r_1()
                .border_color(move || theme().border)
                .bg(move || {
                    if active {
                        theme().background
                    } else {
                        theme().muted
                    }
                })
                .child(native(TAB_TITLE).prop("key", json!(key.clone())))
                .when(closable, |v| {
                    v.child(
                        button()
                            .test_id(&format!("close-{key}"))
                            .accessibility_label(move || Some(close_label()))
                            .rounded_sm()
                            .px_1()
                            .active(|s| s.bg(move || theme().accent))
                            .on_press(move || {
                                if let Some(api) = area.api::<DockAreaApi>() {
                                    api.close_panel(close.clone());
                                }
                            })
                            .child(
                                text("×")
                                    .text_sm()
                                    .text_color(move || theme().muted_foreground),
                            ),
                    )
                })
        })
        .render_toolbar(|tab: &DockTab| {
            native(PANEL_MENU)
                .test_id(&format!("menu-{}", tab.panel))
                .prop("key", json!(tab.panel.to_string()))
        })
        .render_panel(move |panel: &DockPanel| {
            let key = panel.id.to_string();
            // A widget the host sends as a screen is drawn here; any other
            // is the host's own, placed by its key.
            let mine = {
                let key = key.clone();
                computed(move || screens.with(|Screens(map)| map.get(&key).cloned()))
            };
            let is_screen = computed(move || mine.with(Option::is_some));
            view()
                .test_id(&format!("panel-{key}"))
                .size_full()
                .child(dynamic(move || {
                    if is_screen.get() {
                        // Padded at the top as a tab group pads the host's
                        // widgets.
                        view()
                            .size_full()
                            .pt_2()
                            .child(tracking::draw(key.clone(), mine))
                            .into_element()
                    } else {
                        native(PANEL)
                            .prop("key", json!(key.clone()))
                            .size_full()
                            .into_element()
                    }
                }))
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
                host_post(LAYOUT_POST, data);
            }
        })
        .on_panel_remove(move |panel: &PanelId| {
            if let Ok(data) = serde_json::to_value(Removed {
                panel: panel.to_string(),
            }) {
                host_post(REMOVED_POST, data);
            }
        })
        .component_ref(&area)
        .size_full()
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
        };
        assert_eq!(
            serde_json::to_value(action).unwrap(),
            json!({ "action": "zoom", "panel": "w7" })
        );
    }
}
