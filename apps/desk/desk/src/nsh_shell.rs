//! The main window's shell on NSH, the trial `--nsh-shell` turns on: the
//! Practice frame, the layout bar and the dock are NSH's
//! ([`flinttrade_screens::shell`]), drawn by one `AppView` inside the
//! window, and today's GPUI Kit widgets, the top bar and the menus keep
//! working inside it as NSH native components.
//!
//! - A widget is kept here, in the [`Book`], under a key of its own (`w1`,
//!   `w2`, ...); the shell knows it by that key alone, so a widget keeps its
//!   state wherever it is dragged.
//! - The saved layouts keep GPUI Kit's format: a layout read from the file
//!   has each widget built from its saved leaf, through the same registry
//!   GPUI Kit's dock uses, and the leaf replaced by the widget's key before
//!   the shell gets it ([`NshShell::load`]); a layout written back has each
//!   key replaced by what the widget saves ([`NshShell::dump`]). The two
//!   docks' files are the same (NSH's dock is a port of GPUI Kit's, with the
//!   same format), so either shell reads what the other wrote.
//! - The lock screen, the notice history and the quit question stay GPUI
//!   Kit's, over the shell; while the desk is locked the shell is not drawn
//!   at all.

use std::{cell::RefCell, collections::HashMap, rc::Rc, sync::Arc};

use flinttrade_screens::shell::{
    self as screen, ADD_LAYOUT_POST, Action, LAYOUT_EVENT, LAYOUT_POST, LayoutChanged, PANEL_EVENT,
    PanelAction, REMOVED_POST, Removed, STATE_EVENT, SWITCH_POST, ShellState, ShownLayout, Switch,
};
use flinttrade_view::words::desk;
use gpui_kit::component::{
    ActiveTheme as _, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    dock::{
        BasePanelView, DockArea, DockAreaState, PanelBuildContext, PanelHandle, PanelRegistry,
        PanelState,
    },
    menu::{DropdownMenu as _, PopupMenuItem},
};
use gpui_kit::*;
use nsh_platform_gpui::{
    App as NshApp, AppOptions, AppView, ComponentContext, ComponentFactory, NativeComponent,
};
use serde_json::{Value, json};

use crate::{logbook, top_bar::TopBarView, workspace::Workspace};

/// The id the shell runs under.
const APP_ID: &str = "com.churtlabs.flinttrade.desk.shell";

/// What the shell posted, handed to the workspace on its own thread.
pub enum Post {
    /// The dock changed.
    Layout(Box<LayoutChanged>),
    /// A layout tab was pressed.
    Switch(usize),
    /// The **+** was pressed.
    AddLayout,
    /// A widget left the dock.
    Removed(String),
}

/// One widget the shell shows.
enum Entry {
    /// A widget of this build.
    Panel(Arc<dyn BasePanelView>),
    /// A saved widget this build does not know: kept as it was saved, so
    /// the next save does not lose it.
    Unknown(Value),
}

/// The widgets the shell shows, by key.
#[derive(Default)]
pub struct Book {
    next: u64,
    entries: HashMap<String, Entry>,
}

impl Book {
    fn insert(&mut self, entry: Entry) -> String {
        self.next += 1;
        let key = format!("w{}", self.next);
        self.entries.insert(key.clone(), entry);
        key
    }

    fn panel(&self, key: &str) -> Option<Arc<dyn BasePanelView>> {
        match self.entries.get(key) {
            Some(Entry::Panel(panel)) => Some(panel.clone()),
            _ => None,
        }
    }

    /// The widgets shown, for tests and the log.
    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.len()
    }
}

/// The shell: its `AppView`, the widgets it shows and what it was sent.
pub struct NshShell {
    view: Entity<AppView>,
    book: Rc<RefCell<Book>>,
    /// The layout the shell shows, its widgets by key: as sent, then as
    /// the shell last reported it.
    shown: nsh_base::dock::DockAreaState,
    /// The [`ShownLayout::serial`] of the layout sent last.
    serial: u64,
    /// The saved layout's version, written back as it was read.
    version: Option<usize>,
    /// The state sent last.
    sent: Option<ShellState>,
    /// The theme file sent last.
    theme: String,
    /// The text size set last.
    text_scale: Option<f32>,
}

impl NshShell {
    /// Starts the shell in `window`, its posts handed to the workspace.
    pub fn new(
        top_bar: Entity<TopBarView>,
        window: &mut Window,
        cx: &mut Context<'_, Workspace>,
    ) -> (Self, Task<()>) {
        let options = AppOptions {
            inline_root: true,
            app_id: APP_ID.to_owned(),
            title: desk::APP_NAME.to_owned(),
            ..AppOptions::default()
        };
        let view = cx.new(|cx| AppView::new(options, window, cx));
        let book = Rc::new(RefCell::new(Book::default()));
        let workspace = cx.entity().downgrade();
        register(&view, &book, top_bar, workspace, cx);

        let (tx, rx) = async_channel::unbounded::<Post>();
        let host = view.read(cx).host();
        // On the engine thread: each post goes to the workspace.
        let read = |tx: &async_channel::Sender<Post>, f: fn(&Value) -> Option<Post>| {
            let tx = tx.clone();
            move |call: nsh_engine::HostCall| match f(call.data()) {
                Some(post) => {
                    let _ = tx.try_send(post);
                }
                None => log::warn!("shell: a post the desk cannot read"),
            }
        };
        host.handle(
            LAYOUT_POST,
            read(&tx, |v| {
                serde_json::from_value(v.clone())
                    .ok()
                    .map(|c| Post::Layout(Box::new(c)))
            }),
        );
        host.handle(
            SWITCH_POST,
            read(&tx, |v| {
                serde_json::from_value::<Switch>(v.clone())
                    .ok()
                    .map(|s| Post::Switch(s.index))
            }),
        );
        host.handle(ADD_LAYOUT_POST, read(&tx, |_| Some(Post::AddLayout)));
        host.handle(
            REMOVED_POST,
            read(&tx, |v| {
                serde_json::from_value::<Removed>(v.clone())
                    .ok()
                    .map(|r| Post::Removed(r.panel))
            }),
        );
        view.read(cx).load(NshApp::Rust(screen::root()));
        let posts = cx.spawn_in(window, async move |this, cx| {
            while let Ok(post) = rx.recv().await {
                if this
                    .update_in(cx, |w, window, cx| w.on_shell_post(post, window, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        let shell = Self {
            view,
            book,
            shown: nsh_base::dock::DockAreaState::default(),
            serial: 0,
            version: None,
            sent: None,
            theme: String::new(),
            text_scale: None,
        };
        (shell, posts)
    }

    /// The view to put in the window.
    pub fn view(&self) -> Entity<AppView> {
        self.view.clone()
    }

    /// Sends `state`, the theme file and the text size when any changed.
    pub fn show(&mut self, state: ShellState, theme: String, text_scale: f32, cx: &mut App) {
        if self.text_scale != Some(text_scale) {
            self.view
                .update(cx, |v, cx| v.set_font_scale(Some(text_scale), cx));
            self.text_scale = Some(text_scale);
        }
        if self.theme != theme {
            if let Err(e) = self.view.update(cx, |v, cx| v.set_theme_json(&theme, cx)) {
                log::warn!("shell theme: {e}");
            }
            self.theme = theme;
        }
        if self.sent.as_ref() != Some(&state) {
            match serde_json::to_value(&state) {
                Ok(data) => self.send(STATE_EVENT, data, cx),
                Err(e) => log::warn!("{STATE_EVENT}: {e}"),
            }
            self.sent = Some(state);
        }
    }

    fn send(&self, name: &str, data: Value, cx: &App) {
        if let Err(e) = self.view.read(cx).host().send(name, data) {
            log::warn!("{name}: {e}");
        }
    }

    /// Shows `state` in the dock, building its widgets from what each
    /// saved. The widgets shown before are dropped.
    pub fn load(
        &mut self,
        state: DockAreaState,
        window: &mut Window,
        cx: &mut App,
    ) -> Result<(), String> {
        let version = state.version;
        let mut value = serde_json::to_value(&state).map_err(|e| e.to_string())?;
        let mut book = Book {
            next: self.book.borrow().next,
            entries: HashMap::new(),
        };
        replace_leaves(&mut value, &mut |leaf| {
            let entry = build(leaf, window, cx);
            keyed_leaf(&book.insert(entry))
        });
        let keyed: nsh_base::dock::DockAreaState =
            serde_json::from_value(value).map_err(|e| e.to_string())?;
        *self.book.borrow_mut() = book;
        self.version = version;
        self.serial += 1;
        self.shown = keyed.clone();
        let shown = ShownLayout {
            serial: self.serial,
            state: keyed,
        };
        let data = serde_json::to_value(shown).map_err(|e| e.to_string())?;
        self.send(LAYOUT_EVENT, data, cx);
        Ok(())
    }

    /// The layout shown, in the saved format, each widget as it saves
    /// itself.
    pub fn dump(&self, cx: &App) -> DockAreaState {
        let book = self.book.borrow();
        let written = serde_json::to_value(&self.shown).and_then(|mut value| {
            replace_leaves(&mut value, &mut |leaf| {
                let key = leaf_key(leaf);
                match key.as_deref().and_then(|k| book.entries.get(k)) {
                    Some(Entry::Panel(panel)) => {
                        serde_json::to_value(panel.dump(cx)).unwrap_or(Value::Null)
                    }
                    Some(Entry::Unknown(saved)) => saved.clone(),
                    None => leaf.clone(),
                }
            });
            serde_json::from_value::<DockAreaState>(value)
        });
        match written {
            Ok(mut state) => {
                state.version = self.version;
                state
            }
            Err(e) => {
                logbook::note(&format!("layout: cannot write the shown layout ({e})"));
                crate::layouts::empty_state()
            }
        }
    }

    /// Whether the shown layout's centre has no widget.
    pub fn is_empty(&self) -> bool {
        let mut any = false;
        if let Ok(mut center) = serde_json::to_value(&self.shown.center) {
            replace_leaves(&mut center, &mut |leaf| {
                any = true;
                leaf.clone()
            });
        }
        !any
    }

    /// Adds `panel` to the dock's centre.
    pub fn add_panel(&mut self, panel: Arc<dyn BasePanelView>, cx: &App) {
        let key = self.book.borrow_mut().insert(Entry::Panel(panel));
        let action = PanelAction {
            action: Action::Add,
            panel: key,
        };
        if let Ok(data) = serde_json::to_value(action) {
            self.send(PANEL_EVENT, data, cx);
        }
    }

    /// The shell reported the dock after a change of the user's: kept for
    /// the next save. A report about a layout shown before is dropped.
    /// Returns whether it was kept.
    pub fn changed(&mut self, changed: Box<LayoutChanged>) -> bool {
        if changed.serial != self.serial {
            return false;
        }
        self.shown = changed.state;
        true
    }

    /// A widget left the dock for good.
    pub fn removed(&mut self, key: &str) {
        self.book.borrow_mut().entries.remove(key);
    }
}

/// A leaf of a saved layout: a widget, as `{"info": {"panel": ...}}`.
fn is_leaf(value: &Value) -> bool {
    value
        .get("info")
        .and_then(|info| info.get("panel"))
        .is_some()
}

/// The key a keyed leaf names.
fn leaf_key(leaf: &Value) -> Option<String> {
    leaf.get("info")?
        .get("panel")?
        .get("id")?
        .as_str()
        .map(str::to_owned)
}

/// The leaf NSH's dock reads `key` from.
fn keyed_leaf(key: &str) -> Value {
    json!({
        "panel_name": nsh_base::dock::PanelKeys::PANEL_NAME,
        "children": [],
        "info": { "panel": { "id": key } },
    })
}

/// Replaces every widget leaf in `value` (a saved layout or a part of one)
/// with what `f` makes of it.
fn replace_leaves(value: &mut Value, f: &mut dyn FnMut(&Value) -> Value) {
    if is_leaf(value) {
        *value = f(value);
        return;
    }
    match value {
        Value::Object(map) => {
            for child in map.values_mut() {
                replace_leaves(child, f);
            }
        }
        Value::Array(items) => {
            for child in items {
                replace_leaves(child, f);
            }
        }
        _ => {}
    }
}

/// The widget a saved leaf names, built as GPUI Kit's dock builds it.
fn build(leaf: &Value, window: &mut Window, cx: &mut App) -> Entry {
    let Ok(state) = serde_json::from_value::<PanelState>(leaf.clone()) else {
        return Entry::Unknown(leaf.clone());
    };
    let context =
        PanelBuildContext::new(WeakEntity::<DockArea>::new_invalid(), &state, &state.info);
    match PanelRegistry::build_panel(&state.panel_name, context, window, cx) {
        Some(panel) => Entry::Panel(panel),
        None => {
            logbook::note(&format!(
                "layout: no widget called \"{}\"; kept as saved",
                state.panel_name
            ));
            Entry::Unknown(leaf.clone())
        }
    }
}

/// `element` in GPUI Kit's interface typeface and text colour, as GPUI
/// Kit's window root gives its own content: a component is laid out on its
/// own, outside the window root's text style.
fn kit_text(element: impl IntoElement, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .font_family(theme.font_family.clone())
        .text_color(theme.foreground)
        .child(element)
}

/// Registers the native components the shell places.
fn register(
    view: &Entity<AppView>,
    book: &Rc<RefCell<Book>>,
    top_bar: Entity<TopBarView>,
    workspace: WeakEntity<Workspace>,
    cx: &App,
) {
    let view = view.read(cx);
    let host = view.host();
    let factory =
        |f: Rc<dyn Fn(ComponentContext) -> Box<dyn NativeComponent>>| -> ComponentFactory { f };
    {
        let book = book.clone();
        view.register_component(
            screen::PANEL,
            factory(Rc::new(move |_| {
                Box::new(PanelSlot {
                    book: book.clone(),
                    key: None,
                    focus: None,
                })
            })),
        );
    }
    {
        let book = book.clone();
        view.register_component(
            screen::TAB_TITLE,
            factory(Rc::new(move |context| {
                let book = book.clone();
                Box::new(Measured::new(context, false, move |key, window, cx| {
                    let panel = book.borrow().panel(key?)?;
                    let title = match PanelHandle::of(&panel) {
                        Some(handle) => handle.title(window, cx),
                        None => panel.panel_name(cx).into_any_element(),
                    };
                    Some(kit_text(title, cx).text_sm().into_any_element())
                }))
            })),
        );
    }
    {
        let book = book.clone();
        view.register_component(
            screen::PANEL_MENU,
            factory(Rc::new(move |context| {
                let (book, host) = (book.clone(), host.clone());
                Box::new(Measured::new(context, true, move |key, _, cx| {
                    let key = key?.to_owned();
                    let panel = book.borrow().panel(&key)?;
                    let handle = PanelHandle::of(&panel)?.panel();
                    let host = host.clone();
                    let closable = panel.closable(cx);
                    Some(
                        kit_text(
                            Button::new("widget-menu")
                                .xsmall()
                                .ghost()
                                .icon(IconName::Ellipsis)
                                .tooltip(desk::MORE)
                                .dropdown_menu(move |menu, window, cx| {
                                    let menu = handle.dropdown_menu(menu, window, cx);
                                    if !closable {
                                        return menu;
                                    }
                                    let (host, key) = (host.clone(), key.clone());
                                    menu.separator()
                                        .item(PopupMenuItem::new(desk::CLOSE).on_click(
                                            move |_, _, _| {
                                                let action = PanelAction {
                                                    action: Action::Close,
                                                    panel: key.clone(),
                                                };
                                                if let Ok(data) = serde_json::to_value(action) {
                                                    let _ = host.send(PANEL_EVENT, data);
                                                }
                                            },
                                        ))
                                }),
                            cx,
                        )
                        .into_any_element(),
                    )
                }))
            })),
        );
    }
    view.register_component(
        screen::TOP_BAR,
        factory(Rc::new(move |_| {
            Box::new(Hosted {
                make: {
                    let top_bar = top_bar.clone();
                    Box::new(move |_, cx| {
                        Some(kit_text(top_bar.clone(), cx).size_full().into_any_element())
                    })
                },
            })
        })),
    );
    {
        let workspace = workspace.clone();
        view.register_component(
            screen::LAYOUT_MENUS,
            factory(Rc::new(move |context| {
                let workspace = workspace.clone();
                Box::new(Measured::new(context, true, move |_, _, cx| {
                    workspace
                        .update(cx, |w, cx| {
                            let menus = w.layout_menus(cx);
                            kit_text(menus, cx).into_any_element()
                        })
                        .ok()
                }))
            })),
        );
    }
    view.register_component(
        screen::PICKER,
        factory(Rc::new(move |_| {
            let workspace = workspace.clone();
            Box::new(Hosted {
                make: Box::new(move |_, cx| {
                    workspace
                        .update(cx, |w, cx| {
                            let picker = w.picker(cx).into_any_element();
                            kit_text(picker, cx).size_full().into_any_element()
                        })
                        .ok()
                }),
            })
        })),
    );
}

/// A widget, by the key the shell gives it.
struct PanelSlot {
    book: Rc<RefCell<Book>>,
    key: Option<String>,
    focus: Option<FocusHandle>,
}

impl NativeComponent for PanelSlot {
    fn render(&mut self, _: &mut Window, cx: &mut App) -> Option<AnyElement> {
        let panel = self.book.borrow().panel(self.key.as_deref()?)?;
        // GPUI Kit's tab groups pad a widget's top the same way.
        Some(
            kit_text(panel.view(), cx)
                .size_full()
                .pt_2()
                .into_any_element(),
        )
    }

    fn focus_handle(&self) -> Option<FocusHandle> {
        self.focus.clone()
    }

    fn set_prop(&mut self, name: &str, value: Option<&Value>, _: &mut Window, cx: &mut App) {
        if name == "key" {
            self.key = value.and_then(Value::as_str).map(str::to_owned);
            self.focus = self
                .key
                .as_deref()
                .and_then(|key| self.book.borrow().panel(key))
                .map(|panel| panel.focus_handle(cx));
        }
    }
}

/// What a component draws, given its `key` prop.
type Make = Box<dyn Fn(Option<&str>, &mut Window, &mut App) -> Option<AnyElement>>;

/// What a component that takes no prop draws.
type MakeFilled = Box<dyn Fn(&mut Window, &mut App) -> Option<AnyElement>>;

/// GPUI Kit content filling the box the shell gives it.
struct Hosted {
    make: MakeFilled,
}

impl NativeComponent for Hosted {
    fn render(&mut self, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        (self.make)(window, cx)
    }

    fn set_prop(&mut self, _: &str, _: Option<&Value>, _: &mut Window, _: &mut App) {}
}

/// GPUI Kit content sized to itself: it is measured each frame and tells
/// the shell its size when that changes. One that takes no pointer (a tab's
/// title) leaves the presses and drags over it to the shell.
struct Measured {
    context: ComponentContext,
    takes_pointer: bool,
    key: Option<String>,
    size: Option<(f32, f32)>,
    make: Make,
}

impl Measured {
    fn new(
        context: ComponentContext,
        takes_pointer: bool,
        make: impl Fn(Option<&str>, &mut Window, &mut App) -> Option<AnyElement> + 'static,
    ) -> Self {
        Self {
            context,
            takes_pointer,
            key: None,
            size: None,
            make: Box::new(make),
        }
    }
}

impl NativeComponent for Measured {
    fn render(&mut self, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        // Measured on a copy, in a namespace of its own, so the copy's
        // element ids never meet the drawn one's.
        if let Some(mut copy) = (self.make)(self.key.as_deref(), window, cx) {
            let size = window.with_element_namespace("nsh-measure", |window| {
                copy.layout_as_root(AvailableSpace::min_size(), window, cx)
            });
            let size = (f32::from(size.width).ceil(), f32::from(size.height).ceil());
            if self.size != Some(size) {
                self.size = Some(size);
                self.context.set_size(size.0, size.1);
            }
        }
        (self.make)(self.key.as_deref(), window, cx)
    }

    fn takes_pointer(&self) -> bool {
        self.takes_pointer
    }

    fn set_prop(&mut self, name: &str, value: Option<&Value>, _: &mut Window, _: &mut App) {
        if name == "key" {
            self.key = value.and_then(Value::as_str).map(str::to_owned);
            self.context.redraw();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layouts::{self, Template};
    use flinttrade_view::theme::LinkColour;

    #[::core::prelude::v1::test]
    fn every_template_turns_into_keys_and_back() {
        for template in Template::ALL {
            let saved = layouts::template_state(template, LinkColour::Blue);
            let mut value = serde_json::to_value(&saved).unwrap();
            let mut book = Book::default();
            let mut originals = HashMap::new();
            replace_leaves(&mut value, &mut |leaf| {
                let key = book.insert(Entry::Unknown(leaf.clone()));
                originals.insert(key.clone(), leaf.clone());
                keyed_leaf(&key)
            });
            // NSH's dock reads the keyed layout, widget for widget.
            let keyed: nsh_base::dock::DockAreaState =
                serde_json::from_value(value).expect("NSH reads the keyed layout");
            let layout =
                nsh_base::dock::DockAreaLayout::from_state(&keyed, &mut nsh_base::dock::PanelKeys);
            let keyed = layout.to_state(&nsh_base::dock::PanelKeys);
            assert_eq!(
                book.len(),
                layouts::panel_names(&saved).len(),
                "{template:?}"
            );
            // Written back, each key is the widget it stood for again, and
            // GPUI Kit's dock reads the file.
            let mut back = serde_json::to_value(&keyed).unwrap();
            replace_leaves(&mut back, &mut |leaf| {
                originals[&leaf_key(leaf).expect("a keyed leaf")].clone()
            });
            let back: DockAreaState = serde_json::from_value(back).expect("GPUI Kit reads it");
            assert_eq!(
                layouts::panel_names(&back),
                layouts::panel_names(&saved),
                "{template:?}"
            );
        }
    }

    #[::core::prelude::v1::test]
    fn only_widgets_are_leaves() {
        assert!(is_leaf(&keyed_leaf("w1")));
        assert_eq!(leaf_key(&keyed_leaf("w1")).as_deref(), Some("w1"));
        assert!(!is_leaf(
            &json!({ "info": { "tabs": { "active_index": 0 } } })
        ));
        assert!(!is_leaf(&json!({ "panel": { "info": { "tabs": {} } } })));
    }
}
