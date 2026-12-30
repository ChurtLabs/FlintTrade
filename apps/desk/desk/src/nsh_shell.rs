//! The main window's shell on NSH (`--kit-shell` puts GPUI Kit's back): the
//! Practice frame, the price ticker and the dock are NSH's
//! ([`flinttrade_screens::shell`]), drawn by one `AppView` inside the
//! window; every widget's screen is NSH's too, and the top bar and the
//! menus keep working inside it as NSH native components.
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
//! - A widget drawn by an NSH screen ([`crate::screen_host`]: positions,
//!   orders, the P&L dashboard, safety, news, the calculator, the
//!   pomodoro, the watchlists, the heatmap, the options widgets, the
//!   option chain, the chart, the Scalper, the Assistant, the automation
//!   and video widgets and the placeholder for a widget this desk does not
//!   know: every widget) is not placed as a native component: the shell
//!   draws its
//!   screen itself, in its place in the dock. The widget's panel stays here
//!   for its state, its saved state, its title and its menu; what its
//!   screen shows is sent under its key each time the panel changes, and a
//!   press on it comes back as [`Post::Act`].
//! - The lock screen, the notice history and the quit question stay GPUI
//!   Kit's, over the shell; while the desk is locked the shell is not drawn
//!   at all.

use std::{
    cell::RefCell,
    collections::{BTreeSet, HashMap},
    rc::Rc,
    sync::Arc,
};

use flinttrade_screens::icons::Glyph;
use flinttrade_screens::shell::{
    self as screen, Action, LAYOUT_EVENT, LAYOUT_POST, LayoutChanged, PANEL_EVENT, PanelAction,
    REMOVED_POST, Removed, STATE_EVENT, ShellState, ShownLayout, TICKER_EVENT, Ticker,
};
use flinttrade_screens::tracking::{ACT_POST, Act, Screen};
use flinttrade_view::words::desk;
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    dock::{
        BasePanelView, DockArea, DockAreaState, PanelBuildContext, PanelHandle, PanelRegistry,
        PanelState,
    },
    h_flex,
    menu::{DropdownMenu as _, PopupMenuItem},
};
use gpui_kit::*;
use nsh_platform_gpui::{
    App as NshApp, AppOptions, AppView, ComponentContext, ComponentFactory, NativeComponent,
};
use serde_json::{Value, json};

use crate::{
    logbook,
    screen_host::{self, Feed},
    top_bar::{TopBarView, glyph},
    workspace::{Workspace, missing, widget_items},
};

/// The id the shell runs under.
const APP_ID: &str = "com.churtlabs.flinttrade.desk.shell";

/// What the shell posted, handed to the workspace on its own thread.
pub enum Post {
    /// The dock changed.
    Layout(Box<LayoutChanged>),
    /// A widget left the dock.
    Removed(String),
    /// A press on a widget's NSH screen.
    Act(Act),
}

/// One widget the shell shows.
enum Entry {
    /// A widget of this build, and its screen when NSH draws it.
    Panel(Arc<dyn BasePanelView>, Option<Watched>),
    /// A saved widget this build does not know: kept as it was saved, so
    /// the next save does not lose it.
    Unknown(Value),
}

/// A widget drawn by an NSH screen: what feeds the screen, and the watch
/// that sends it what the widget shows whenever the widget changes.
struct Watched {
    feed: Rc<dyn Feed>,
    _watch: Subscription,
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
            Some(Entry::Panel(panel, _)) => Some(panel.clone()),
            _ => None,
        }
    }

    /// The widget the shell places as a native component: not one drawn by
    /// an NSH screen, which the shell draws itself.
    fn placed(&self, key: &str) -> Option<Arc<dyn BasePanelView>> {
        match self.entries.get(key) {
            Some(Entry::Panel(panel, None)) => Some(panel.clone()),
            _ => None,
        }
    }

    /// The feed of the widget `key`'s NSH screen.
    fn feed(&self, key: &str) -> Option<Rc<dyn Feed>> {
        match self.entries.get(key) {
            Some(Entry::Panel(_, Some(watched))) => Some(watched.feed.clone()),
            _ => None,
        }
    }

    /// The keys of the widgets drawn by NSH screens.
    fn screen_keys(&self) -> Vec<String> {
        self.entries
            .iter()
            .filter(|(_, e)| matches!(e, Entry::Panel(_, Some(_))))
            .map(|(k, _)| k.clone())
            .collect()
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
    /// The ticker sent last.
    ticker: Ticker,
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
            ACT_POST,
            read(&tx, |v| {
                serde_json::from_value::<Act>(v.clone()).ok().map(Post::Act)
            }),
        );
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
            ticker: Ticker::default(),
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

    /// Sends the ticker's prices when any changed.
    pub fn show_ticker(&mut self, ticker: Ticker, cx: &App) {
        if self.ticker != ticker {
            match serde_json::to_value(&ticker) {
                Ok(data) => self.send(TICKER_EVENT, data, cx),
                Err(e) => log::warn!("{TICKER_EVENT}: {e}"),
            }
            self.ticker = ticker;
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
        let host = self.view.read(cx).host();
        replace_leaves(&mut value, &mut |leaf| {
            let key = format!("w{}", book.next + 1);
            let entry = match build(leaf, window, cx) {
                Entry::Panel(panel, _) => {
                    let watched = watch(&host, &key, &panel, cx);
                    Entry::Panel(panel, watched)
                }
                unknown @ Entry::Unknown(_) => unknown,
            };
            keyed_leaf(&book.insert(entry))
        });
        let keyed: nsh_base::dock::DockAreaState =
            serde_json::from_value(value).map_err(|e| e.to_string())?;
        // The screens of the widgets shown before are forgotten.
        for key in self.book.borrow().screen_keys() {
            screen_host::send(&host, &key, None);
        }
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
        self.tell_on_show(cx);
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
                    Some(Entry::Panel(panel, _)) => {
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

    /// Adds `panel` to the tab group of the widget `beside`, or to the dock's
    /// centre.
    pub fn add_panel(
        &mut self,
        panel: Arc<dyn BasePanelView>,
        beside: Option<String>,
        cx: &mut App,
    ) {
        let host = self.view.read(cx).host();
        let key = format!("w{}", self.book.borrow().next + 1);
        let watched = watch(&host, &key, &panel, cx);
        let key = self.book.borrow_mut().insert(Entry::Panel(panel, watched));
        let action = PanelAction {
            action: Action::Add,
            panel: key,
            beside,
        };
        if let Ok(data) = serde_json::to_value(action) {
            self.send(PANEL_EVENT, data, cx);
        }
    }

    /// The shell reported the dock after a change of the user's: kept for
    /// the next save. A report about a layout shown before is dropped.
    /// Returns whether it was kept.
    pub fn changed(&mut self, changed: Box<LayoutChanged>, cx: &mut App) -> bool {
        if changed.serial != self.serial {
            return false;
        }
        self.shown = changed.state;
        self.tell_on_show(cx);
        true
    }

    /// Tells each widget whether it is the front one of its tab group.
    fn tell_on_show(&self, cx: &mut App) {
        let front = keys_on_show(&self.shown);
        let feeds: Vec<_> = {
            let book = self.book.borrow();
            book.screen_keys()
                .into_iter()
                .filter_map(|key| Some((front.contains(&key), book.feed(&key)?)))
                .collect()
        };
        for (on, feed) in feeds {
            feed.show(on, cx);
        }
    }

    /// A widget left the dock for good.
    pub fn removed(&mut self, key: &str, cx: &App) {
        let gone = self.book.borrow_mut().entries.remove(key);
        if let Some(Entry::Panel(_, Some(_))) = gone {
            screen_host::send(&self.view.read(cx).host(), key, None);
        }
    }

    /// A press on the NSH screen of the widget `act.key`: handed to the
    /// widget.
    pub fn act(&mut self, act: Act, window: &mut Window, cx: &mut App) {
        let feed = self.book.borrow().feed(&act.key);
        if let Some(feed) = feed {
            feed.act(act.action, window, cx);
        }
    }
}

/// When an NSH screen draws `panel`, under `key`: sends it what the widget
/// shows now, and again each time the widget changes.
fn watch(
    host: &nsh_engine::HostChannel,
    key: &str,
    panel: &Arc<dyn BasePanelView>,
    cx: &mut App,
) -> Option<Watched> {
    let feed = screen_host::feed(panel)?;
    let first = feed.screen(cx);
    screen_host::send(host, key, Some(&first));
    let sent = Rc::new(RefCell::new(first));
    let changed: Box<dyn Fn(&mut App)> = {
        let (host, key, feed) = (host.clone(), key.to_owned(), feed.clone());
        Box::new(move |cx| {
            let screen: Screen = feed.screen(cx);
            if *sent.borrow() != screen {
                screen_host::send(&host, &key, Some(&screen));
                *sent.borrow_mut() = screen;
            }
        })
    };
    let watch = feed.watch(changed, cx);
    Some(Watched {
        feed,
        _watch: watch,
    })
}

/// The keys of the widgets `state` shows: the front one of each tab group,
/// and none in a dock that is closed.
fn keys_on_show(state: &nsh_base::dock::DockAreaState) -> BTreeSet<String> {
    fn front(panel: &nsh_base::dock::PanelState, keys: &mut BTreeSet<String>) {
        if let nsh_base::dock::PanelInfo::Panel(data) = &panel.info {
            keys.extend(data.get("id").and_then(Value::as_str).map(str::to_owned));
        }
        match panel.info.active_index() {
            Some(active) => {
                if let Some(child) = panel.children.get(active) {
                    front(child, keys);
                }
            }
            None => panel.children.iter().for_each(|child| front(child, keys)),
        }
    }
    let mut keys = BTreeSet::new();
    front(&state.center, &mut keys);
    for dock in [&state.left_dock, &state.right_dock, &state.bottom_dock]
        .into_iter()
        .flatten()
        .filter(|dock| dock.open())
    {
        front(dock.panel(), &mut keys);
    }
    keys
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
        Some(panel) => Entry::Panel(panel, None),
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
    let adds = workspace.clone();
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
                    Some(
                        kit_text(title, cx)
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .into_any_element(),
                    )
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
                let workspace = adds.clone();
                Box::new(Measured::new(context, true, move |key, _, cx| {
                    let key = key?.to_owned();
                    let panel = book.borrow().panel(&key)?;
                    let handle = PanelHandle::of(&panel)?.panel();
                    let host = host.clone();
                    let closable = panel.closable(cx);
                    let add = {
                        let (workspace, key) = (workspace.clone(), key.clone());
                        Button::new("widget-add")
                            .xsmall()
                            .ghost()
                            .icon(glyph(Glyph::Plus))
                            .tooltip(desk::ADD_HERE)
                            .dropdown_menu(move |menu, _, cx| {
                                widget_items(menu, &workspace, Some(&key), missing(cx))
                            })
                    };
                    Some(
                        kit_text(
                            h_flex().gap_0p5().child(add).child(
                                Button::new("widget-menu")
                                    .xsmall()
                                    .ghost()
                                    .icon(glyph(Glyph::More))
                                    .tooltip(desk::MORE)
                                    .dropdown_menu(move |menu, window, cx| {
                                        let menu = handle.dropdown_menu(menu, window, cx);
                                        if !closable {
                                            return menu;
                                        }
                                        let (host, key) = (host.clone(), key.clone());
                                        menu.separator().item(
                                            PopupMenuItem::new(desk::CLOSE).on_click(
                                                move |_, _, _| {
                                                    let action = PanelAction {
                                                        action: Action::Close,
                                                        panel: key.clone(),
                                                        beside: None,
                                                    };
                                                    if let Ok(data) = serde_json::to_value(action) {
                                                        let _ = host.send(PANEL_EVENT, data);
                                                    }
                                                },
                                            ),
                                        )
                                    }),
                            ),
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
        // A widget drawn by an NSH screen is the shell's to draw, never
        // GPUI Kit's here.
        let panel = self.book.borrow().placed(self.key.as_deref()?)?;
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
                .and_then(|key| self.book.borrow().placed(key))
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
    fn widgets_drawn_by_nsh_screens_keep_their_saved_state_through_keys() {
        use crate::widgets::WidgetKind as W;
        let kinds = [
            W::Positions,
            W::Orders,
            W::PnlDashboard,
            W::Safety,
            W::News,
            W::Calculator,
            W::Pomodoro,
            W::Watchlists,
            W::Heatmap,
            W::Payoff,
            W::StrategyBuilder,
            W::Depth,
            W::OpenInterest,
            W::Basket,
            W::Straddle,
            W::Chart,
            W::Scalper,
            W::OptionChain,
            W::Assistant,
            W::Video,
            W::Automation,
        ];
        let saved = layouts::tabs_state(&kinds, LinkColour::Green);
        let mut value = serde_json::to_value(&saved).unwrap();
        let mut book = Book::default();
        let mut originals = HashMap::new();
        replace_leaves(&mut value, &mut |leaf| {
            let key = book.insert(Entry::Unknown(leaf.clone()));
            originals.insert(key.clone(), leaf.clone());
            keyed_leaf(&key)
        });
        let keyed: nsh_base::dock::DockAreaState =
            serde_json::from_value(value).expect("NSH reads the keyed layout");
        let mut back = serde_json::to_value(&keyed).unwrap();
        replace_leaves(&mut back, &mut |leaf| {
            originals[&leaf_key(leaf).expect("a keyed leaf")].clone()
        });
        let back: DockAreaState = serde_json::from_value(back).expect("GPUI Kit reads it");
        assert_eq!(
            layouts::panel_names(&back),
            kinds.map(|k| k.panel_name().to_owned())
        );
        // Each widget's own saved state (its link colour, its settings)
        // comes back as it was saved.
        assert_eq!(
            serde_json::to_value(&back).unwrap(),
            serde_json::to_value(&saved).unwrap()
        );
        // None of them is drawn as a native component: a book of widgets
        // NSH screens draw places none.
        assert!(book.screen_keys().is_empty());
    }

    #[::core::prelude::v1::test]
    fn a_watchlist_and_a_heatmap_keep_their_saved_state_in_both_shells() {
        use crate::panels::{saved_link, with_link};
        use crate::widgets::WidgetKind as W;
        use crate::{heatmap_view, watch_view};
        // A watchlist open on list 3 on Blue, and a heatmap of watchlist 2
        // on Purple, as their panels save them.
        let mut dock = serde_json::to_value(layouts::tabs_state(
            &[W::Watchlists, W::Heatmap],
            LinkColour::Green,
        ))
        .unwrap();
        let states = [
            with_link(json!({ "list": 3 }), LinkColour::Blue),
            with_link(
                json!({ "source": heatmap_view::Source::Watchlist { id: 2 } }),
                LinkColour::Purple,
            ),
        ];
        let mut next = states.iter();
        replace_leaves(&mut dock, &mut |leaf| {
            let mut leaf = leaf.clone();
            leaf["info"]["panel"] = next.next().expect("a state").clone();
            leaf
        });
        let saved: DockAreaState = serde_json::from_value(dock).expect("a dock");

        // The GPUI Kit shell: the layouts file and back.
        let dir = std::env::temp_dir().join(format!(
            "flinttrade-desk-watch-layout-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("scratch");
        let path = dir.join("layouts.json");
        let mut set = layouts::LayoutSet::from_template(Template::Classic, LinkColour::Green);
        set.add("Watch", saved.clone()).expect("room for a layout");
        layouts::write_set(&path, &set).expect("write");
        let read = layouts::read_set(&path).expect("read");
        let _ = std::fs::remove_dir_all(&dir);
        let kit = read.layouts[1].dock.clone();
        assert_eq!(kit, saved);

        // The NSH shell: the dock by keys and back.
        let mut value = serde_json::to_value(&kit).unwrap();
        let mut book = Book::default();
        let mut originals = HashMap::new();
        replace_leaves(&mut value, &mut |leaf| {
            let key = book.insert(Entry::Unknown(leaf.clone()));
            originals.insert(key.clone(), leaf.clone());
            keyed_leaf(&key)
        });
        let keyed: nsh_base::dock::DockAreaState =
            serde_json::from_value(value).expect("NSH reads the keyed layout");
        let mut back = serde_json::to_value(&keyed).unwrap();
        replace_leaves(&mut back, &mut |leaf| {
            originals[&leaf_key(leaf).expect("a keyed leaf")].clone()
        });

        // Each panel reads back what it saved.
        let mut panels = Vec::new();
        replace_leaves(&mut back, &mut |leaf| {
            panels.push(leaf["info"]["panel"].clone());
            leaf.clone()
        });
        assert_eq!(watch_view::saved_list(Some(&panels[0])), Some(3));
        assert_eq!(
            saved_link(Some(&panels[0]), LinkColour::Green),
            LinkColour::Blue
        );
        assert_eq!(
            heatmap_view::saved_source(Some(&panels[1])),
            heatmap_view::Source::Watchlist { id: 2 }
        );
        assert_eq!(
            saved_link(Some(&panels[1]), LinkColour::Green),
            LinkColour::Purple
        );
        let back: DockAreaState = serde_json::from_value(back).expect("GPUI Kit reads it");
        assert_eq!(back, saved);
    }

    #[::core::prelude::v1::test]
    fn the_options_widgets_keep_their_saved_state_in_both_shells() {
        use crate::instrument::Instrument;
        use crate::panels::{chart, open_interest, payoff, saved_link, straddle, with_link};
        use crate::strategy_view::StrategySettings;
        use crate::widgets::WidgetKind as W;
        // Each widget's settings as its panel saves them, beside its link
        // colour.
        let kinds = [
            W::Payoff,
            W::StrategyBuilder,
            W::Depth,
            W::OpenInterest,
            W::Basket,
            W::Straddle,
        ];
        let pay = payoff::Settings {
            iv_change: 3,
            target: 2,
        };
        let mut build = StrategySettings::saved(None);
        build.expiry = 1;
        build.lots = 4;
        let depth = Instrument::nifty_put(24_000);
        let oi = open_interest::Settings {
            underlying: crate::underlying::Underlying::new("BANKNIFTY").expect("index"),
            tab: open_interest::Tab::Gex,
            each_side: 12,
        };
        let strad = straddle::Settings {
            tab: straddle::Tab::Smile,
            strategy: crate::straddle_view::Strategy::Custom,
            legs: Some(crate::straddle_view::Legs {
                call: crate::underlying::Strike::rupees(24_200),
                put: crate::underlying::Strike::rupees(23_800),
            }),
            side: flinttrade_core::codes::Side::Buy,
            lots: 3,
            ..straddle::Settings::default()
        };
        let mut depth_state = with_link(Value::Null, LinkColour::Blue);
        depth_state["instrument"] = json!(depth);
        let states = [
            with_link(json!(pay), LinkColour::Unlinked),
            with_link(json!(build), LinkColour::Unlinked),
            depth_state,
            with_link(json!(oi), LinkColour::Purple),
            with_link(Value::Null, LinkColour::Unlinked),
            with_link(json!(strad), LinkColour::Green),
        ];
        let mut dock =
            serde_json::to_value(layouts::tabs_state(&kinds, LinkColour::Green)).unwrap();
        let mut next = states.iter();
        replace_leaves(&mut dock, &mut |leaf| {
            let mut leaf = leaf.clone();
            leaf["info"]["panel"] = next.next().expect("a state").clone();
            leaf
        });
        let saved: DockAreaState = serde_json::from_value(dock).expect("a dock");

        // The GPUI Kit shell: the layouts file and back.
        let dir = std::env::temp_dir().join(format!(
            "flinttrade-desk-options-layout-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("scratch");
        let path = dir.join("layouts.json");
        let mut set = layouts::LayoutSet::from_template(Template::Classic, LinkColour::Green);
        set.add("Options", saved.clone())
            .expect("room for a layout");
        layouts::write_set(&path, &set).expect("write");
        let read = layouts::read_set(&path).expect("read");
        let _ = std::fs::remove_dir_all(&dir);
        let kit = read.layouts[1].dock.clone();
        assert_eq!(kit, saved);

        // The NSH shell: the dock by keys and back.
        let mut value = serde_json::to_value(&kit).unwrap();
        let mut book = Book::default();
        let mut originals = HashMap::new();
        replace_leaves(&mut value, &mut |leaf| {
            let key = book.insert(Entry::Unknown(leaf.clone()));
            originals.insert(key.clone(), leaf.clone());
            keyed_leaf(&key)
        });
        let keyed: nsh_base::dock::DockAreaState =
            serde_json::from_value(value).expect("NSH reads the keyed layout");
        let mut back = serde_json::to_value(&keyed).unwrap();
        replace_leaves(&mut back, &mut |leaf| {
            originals[&leaf_key(leaf).expect("a keyed leaf")].clone()
        });

        // Each panel reads back what it saved.
        let mut panels = Vec::new();
        replace_leaves(&mut back, &mut |leaf| {
            panels.push(leaf["info"]["panel"].clone());
            leaf.clone()
        });
        assert_eq!(payoff::Settings::saved(Some(&panels[0])), pay);
        assert_eq!(StrategySettings::saved(Some(&panels[1])), build);
        assert_eq!(chart::saved_instrument(Some(&panels[2])), depth);
        assert_eq!(
            saved_link(Some(&panels[2]), LinkColour::Green),
            LinkColour::Blue
        );
        assert_eq!(open_interest::Settings::saved(Some(&panels[3])), oi);
        assert_eq!(
            saved_link(Some(&panels[3]), LinkColour::Green),
            LinkColour::Purple
        );
        assert_eq!(straddle::Settings::saved(Some(&panels[5])), strad);
        let back: DockAreaState = serde_json::from_value(back).expect("GPUI Kit reads it");
        assert_eq!(back, saved);
    }

    #[::core::prelude::v1::test]
    fn the_chart_and_the_scalper_keep_their_saved_state_in_both_shells() {
        use crate::chart_screen::LiveChart;
        use crate::instrument::Instrument;
        use crate::panels::{chart, saved_link, scalper, with_link};
        use crate::widgets::WidgetKind as W;
        use flinttrade_desk_core::chart_view::ChartState;
        use flinttrade_screens::tracking::candles::{ChartInput, Tool};
        // A chart zoomed in, with a horizontal line, on Blue, its own pick
        // the put; a Scalper with its lots and its three charts' zooms.
        let mut drawn = LiveChart::new(None, 1.0);
        let mut market = crate::market::Market::empty();
        market.feed = Some(crate::feed::Feed::test_market(
            5,
            time::Date::from_calendar_date(2026, time::Month::December, 14).expect("date"),
        ));
        drawn.show(&market, Instrument::NIFTY_FUT);
        drawn.input(ChartInput::Wheel {
            dx: 0.0,
            dy: -200.0,
        });
        drawn.input(ChartInput::Tool { tool: Tool::Level });
        assert!(drawn.input(ChartInput::Grab { x: 100.0, y: 100.0 }).saved);
        let chart_saved = drawn.saved_state();
        let put = Instrument::nifty_put(23_950);
        let mut chart_state = with_link(chart_saved.clone(), LinkColour::Blue);
        chart_state["instrument"] = json!(put);
        let scalper_state = with_link(
            json!({
                "lots": { "call": 4, "put": 3 },
                "charts": { "call": chart_saved, "spot": { "bar_w": 20.0 }, "put": Value::Null },
            }),
            LinkColour::Unlinked,
        );
        let kinds = [W::Chart, W::Scalper];
        let mut dock =
            serde_json::to_value(layouts::tabs_state(&kinds, LinkColour::Green)).unwrap();
        let mut next = [chart_state, scalper_state].into_iter();
        replace_leaves(&mut dock, &mut |leaf| {
            let mut leaf = leaf.clone();
            leaf["info"]["panel"] = next.next().expect("a state");
            leaf
        });
        let saved: DockAreaState = serde_json::from_value(dock).expect("a dock");

        // The GPUI Kit shell: the layouts file and back.
        let dir = std::env::temp_dir().join(format!(
            "flinttrade-desk-chart-layout-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("scratch");
        let path = dir.join("layouts.json");
        let mut set = layouts::LayoutSet::from_template(Template::Classic, LinkColour::Green);
        set.add("Charts", saved.clone()).expect("room for a layout");
        layouts::write_set(&path, &set).expect("write");
        let read = layouts::read_set(&path).expect("read");
        let _ = std::fs::remove_dir_all(&dir);
        let kit = read.layouts[1].dock.clone();
        assert_eq!(kit, saved);

        // The NSH shell: the dock by keys and back.
        let mut value = serde_json::to_value(&kit).unwrap();
        let mut book = Book::default();
        let mut originals = HashMap::new();
        replace_leaves(&mut value, &mut |leaf| {
            let key = book.insert(Entry::Unknown(leaf.clone()));
            originals.insert(key.clone(), leaf.clone());
            keyed_leaf(&key)
        });
        let keyed: nsh_base::dock::DockAreaState =
            serde_json::from_value(value).expect("NSH reads the keyed layout");
        let mut back = serde_json::to_value(&keyed).unwrap();
        replace_leaves(&mut back, &mut |leaf| {
            originals[&leaf_key(leaf).expect("a keyed leaf")].clone()
        });

        // Each panel reads back what it saved.
        let mut panels = Vec::new();
        replace_leaves(&mut back, &mut |leaf| {
            panels.push(leaf["info"]["panel"].clone());
            leaf.clone()
        });
        let chart_back = ChartState::new(Some(&panels[0]));
        assert_eq!(
            chart_back.bar_w(),
            drawn.saved_state()["bar_w"].as_f64().unwrap() as f32
        );
        assert_eq!(
            chart_back.drawings(),
            ChartState::new(Some(&drawn.saved_state())).drawings()
        );
        assert_eq!(chart_back.drawings().len(), 1);
        assert_eq!(chart::saved_instrument(Some(&panels[0])), put);
        assert_eq!(
            saved_link(Some(&panels[0]), LinkColour::Green),
            LinkColour::Blue
        );
        assert_eq!(scalper::saved_lots(Some(&panels[1]), "call"), 4);
        assert_eq!(scalper::saved_lots(Some(&panels[1]), "put"), 3);
        let spot = panels[1]["charts"]["spot"].clone();
        assert_eq!(ChartState::new(Some(&spot)).bar_w(), 20.0);
        assert_eq!(
            saved_link(Some(&panels[1]), LinkColour::Green),
            LinkColour::Unlinked
        );
        let back: DockAreaState = serde_json::from_value(back).expect("GPUI Kit reads it");
        assert_eq!(back, saved);
    }

    #[::core::prelude::v1::test]
    fn the_chain_and_the_assistant_keep_their_saved_state_in_both_shells() {
        use crate::chain_view::{ChainLook, ChainSettings, OiUnit};
        use crate::panels::{saved_link, with_link};
        use crate::widgets::WidgetKind as W;
        // A chain on its smile with the Greeks, open interest in units,
        // seven strikes each side of the third expiry and a press selling,
        // on Purple; an Assistant on Blue, which saves only its colour.
        let chain = ChainSettings {
            underlying: crate::underlying::Underlying::new("FINNIFTY").expect("index"),
            mode: ChainLook::Smile,
            greeks: true,
            oi_unit: OiUnit::Quantity,
            each_side: 7,
            expiry: 2,
            click_sells: true,
        };
        let states = [
            with_link(json!(chain), LinkColour::Purple),
            with_link(Value::Null, LinkColour::Blue),
        ];
        let mut dock = serde_json::to_value(layouts::tabs_state(
            &[W::OptionChain, W::Assistant],
            LinkColour::Green,
        ))
        .unwrap();
        let mut next = states.iter();
        replace_leaves(&mut dock, &mut |leaf| {
            let mut leaf = leaf.clone();
            leaf["info"]["panel"] = next.next().expect("a state").clone();
            leaf
        });
        let saved: DockAreaState = serde_json::from_value(dock).expect("a dock");

        // The GPUI Kit shell: the layouts file and back.
        let dir = std::env::temp_dir().join(format!(
            "flinttrade-desk-chain-assistant-layout-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("scratch");
        let path = dir.join("layouts.json");
        let mut set = layouts::LayoutSet::from_template(Template::Classic, LinkColour::Green);
        set.add("Chain", saved.clone()).expect("room for a layout");
        layouts::write_set(&path, &set).expect("write");
        let read = layouts::read_set(&path).expect("read");
        let _ = std::fs::remove_dir_all(&dir);
        let kit = read.layouts[1].dock.clone();
        assert_eq!(kit, saved);

        // The NSH shell: the dock by keys and back.
        let mut value = serde_json::to_value(&kit).unwrap();
        let mut book = Book::default();
        let mut originals = HashMap::new();
        replace_leaves(&mut value, &mut |leaf| {
            let key = book.insert(Entry::Unknown(leaf.clone()));
            originals.insert(key.clone(), leaf.clone());
            keyed_leaf(&key)
        });
        let keyed: nsh_base::dock::DockAreaState =
            serde_json::from_value(value).expect("NSH reads the keyed layout");
        let mut back = serde_json::to_value(&keyed).unwrap();
        replace_leaves(&mut back, &mut |leaf| {
            originals[&leaf_key(leaf).expect("a keyed leaf")].clone()
        });

        // Each panel reads back what it saved.
        let mut panels = Vec::new();
        replace_leaves(&mut back, &mut |leaf| {
            panels.push(leaf["info"]["panel"].clone());
            leaf.clone()
        });
        assert_eq!(ChainSettings::saved(Some(&panels[0])), chain);
        assert_eq!(
            saved_link(Some(&panels[0]), LinkColour::Green),
            LinkColour::Purple
        );
        assert_eq!(
            saved_link(Some(&panels[1]), LinkColour::Green),
            LinkColour::Blue
        );
        let back: DockAreaState = serde_json::from_value(back).expect("GPUI Kit reads it");
        assert_eq!(back, saved);
    }

    #[::core::prelude::v1::test]
    fn the_front_tab_of_each_open_group_is_on_show() {
        let group = |active: usize, keys: &[&str]| {
            json!({ "panel_name": "TabPanel", "info": { "tabs": { "active_index": active } },
                "children": keys.iter().map(|k| keyed_leaf(k)).collect::<Vec<_>>() })
        };
        let dock = |open: bool, key: &str| json!({ "panel": group(0, &[key]), "placement": "left", "size": 200.0, "open": open });
        let state = serde_json::from_value(json!({
            "center": { "panel_name": "StackPanel",
                "info": { "stack": { "sizes": [0.0, 0.0], "axis": 0 } },
                "children": [group(1, &["w1", "w2"]), group(0, &["w3", "w4"]), group(5, &["w5"])] },
            "left_dock": dock(true, "w6"),
            "bottom_dock": dock(false, "w7"),
        }))
        .expect("a layout");
        assert_eq!(
            keys_on_show(&state).into_iter().collect::<Vec<_>>(),
            ["w2", "w3", "w6"]
        );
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
