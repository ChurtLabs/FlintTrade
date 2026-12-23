//! The main window's contents: the top bar and the layout bar over the
//! dock, or the lock screen while the desk is locked, with the notice
//! history drawer over the dock when it is open, and the quit question over
//! everything.
//!
//! The layout bar holds a tab for each saved layout (up to five), the
//! Layouts menu (add, remove, use a ready-made layout) and the Widgets
//! panel. A layout with nothing in it shows the layout picker instead of
//! the dock.
//!
//! The market, the account, the look and the lock belong to the running
//! [`Desk`], so this window can close to the tray and open again on the
//! same state. As the window is created, before its first frame, it reads
//! which graphics adapter GPUI draws with (see [`crate::gpu`]).

use std::{
    cell::Cell,
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};

use flinttrade_screens::{look::size, shell::ShellState, theme::theme_json};
use flinttrade_ui::colour;
use flinttrade_view::{
    theme::{LinkColour, Palette},
    words::{desk, practice as practice_words},
};
use gpui_kit::component::dock::{
    BasePanelView, DockArea, DockAreaState, DockEvent, DockPlacement, DockSkin, panel_handle,
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    menu::{DropdownMenu as _, PopupMenuItem},
    notification::Notification,
    v_flex,
};
use gpui_kit::{prelude::FluentBuilder as _, *};

use crate::{
    app::Desk,
    gpu,
    layouts::{self, LayoutSet, Template},
    lock::{DeskLock, LockScreen},
    logbook,
    look::Appearance,
    notice_panel::{NoticePanel, OpenWidget},
    nsh_shell::{NshShell, Post},
    panels::{WidgetHandles, built_widget, chart::ChartPanel, scalper::ScalperPanel},
    settings::LAYOUT_VERSION,
    sound::Cue,
    top_bar::TopBarView,
    widgets::{WidgetGroup, WidgetKind},
};

/// What draws the window's frame, layout bar and dock.
enum Shell {
    /// GPUI Kit's dock, with the layout bar and the frame drawn here.
    Kit(Entity<DockArea>),
    /// NSH's ([`crate::nsh_shell`]), with `--nsh-shell`.
    Nsh(Box<NshShell>),
}

/// Shows `state` in `shell`'s dock.
fn load_into(
    shell: &mut Shell,
    state: DockAreaState,
    window: &mut Window,
    cx: &mut App,
) -> Result<(), String> {
    match shell {
        Shell::Kit(dock) => dock
            .update(cx, |d, cx| d.load(state, window, cx))
            .map_err(|e| e.to_string()),
        Shell::Nsh(shell) => shell.load(state, window, cx),
    }
}

/// The main window's root view.
pub struct Workspace {
    desk: Entity<Desk>,
    shell: Shell,
    top_bar: Entity<TopBarView>,
    desk_lock: Entity<DeskLock>,
    lock_screen: Entity<LockScreen>,
    notice_panel: Entity<NoticePanel>,
    /// Whether the notice history was open when last looked at, to move the
    /// focus into it and back.
    notices_open: bool,
    /// The last key press, click, scroll or pointer move, for the idle lock.
    last_input: Rc<Cell<Instant>>,
    focus: FocusHandle,
    appearance: Entity<Appearance>,
    layout_path: PathBuf,
    /// The saved layouts; the shown one's dock is refreshed from the dock
    /// before each save.
    layouts: LayoutSet,
    _subs: Vec<Subscription>,
    /// The NSH shell's posts, read for as long as the window is open.
    _tasks: Vec<Task<()>>,
    /// `--bench` is timing the window.
    bench: bool,
    save_task: Option<Task<()>>,
}

impl Workspace {
    /// Builds the window from the running desk, restoring the saved layouts
    /// (or Scalper Zone the first time), behind the lock screen when the
    /// desk is locked.
    pub fn new(desk: Entity<Desk>, window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
        let gpu = gpu::classify(window.gpu_specs().as_ref(), cfg!(target_os = "macos"));
        let refresh = window.refresh_interval(cx);
        let d = desk.read(cx);
        let (appearance, desk_lock, stats, save) = (
            d.appearance.clone(),
            d.desk_lock.clone(),
            d.stats.clone(),
            d.save.clone(),
        );
        let options = d.options.clone();
        let last_input = d.last_input.clone();
        desk.update(cx, |d, cx| d.set_gpu(gpu, cx));
        stats.update(cx, |s, _| s.refresh = refresh);

        let top_bar = cx.new(|cx| TopBarView::new(desk.clone(), cx));
        let mut tasks = Vec::new();
        let mut shell = if options.nsh_shell {
            let (shell, posts) = NshShell::new(top_bar.clone(), window, cx);
            tasks.push(posts);
            logbook::note("shell: NSH (--nsh-shell)");
            Shell::Nsh(Box::new(shell))
        } else {
            let (dock, skin) = DockSkin::dock_area("desk", Some(LAYOUT_VERSION), window, cx);
            // Widgets can be closed from their tabs.
            skin.set_close_button_visible(true, cx);
            Shell::Kit(dock)
        };
        let link = appearance.read(cx).look.link_colour;
        let saved = if options.reset_layout {
            None
        } else {
            layouts::read_set(&options.layout)
        };
        let restored = saved.is_some();
        let layouts = saved.unwrap_or_else(|| LayoutSet::from_template(Template::Scalper, link));
        let active = layouts.active().dock.clone();
        let widgets = layouts::panel_names(&active).len();
        if let Err(e) = load_into(&mut shell, active, window, cx) {
            logbook::note(&format!("layout: cannot load the saved layout ({e})"));
        }
        logbook::note(&format!(
            "layout: {} \"{}\", {} of {}, {widgets} widgets ({})",
            if restored { "restored" } else { "default" },
            layouts.active().name,
            layouts.active + 1,
            layouts.layouts.len(),
            options.layout.display()
        ));

        let lock_screen = cx.new(|cx| LockScreen::new(desk_lock.clone(), cx));
        let log = desk.read(cx).notices.clone();
        let notice_panel = cx.new(|cx| NoticePanel::new(log.clone(), cx));
        let on_open = cx.subscribe_in(
            &notice_panel,
            window,
            |this, _, OpenWidget(kind), window, cx| this.show_widget(*kind, window, cx),
        );
        let on_notices = cx.observe_in(&log, window, |this, log, window, cx| {
            let open = log.read(cx).board.open;
            if open != this.notices_open {
                this.notices_open = open;
                if open {
                    this.notice_panel
                        .read(cx)
                        .focus_handle(cx)
                        .focus(window, cx);
                } else {
                    this.focus.focus(window, cx);
                }
            }
            cx.notify();
        });
        let notices_open = log.read(cx).board.open;
        let focus = cx.focus_handle();
        if desk_lock.read(cx).is_locked() {
            lock_screen.update(cx, |screen, cx| screen.reset(cx));
            lock_screen.read(cx).focus_handle(cx).focus(window, cx);
        } else {
            focus.focus(window, cx);
        }
        let on_lock = cx.observe_in(&desk_lock, window, |this, desk_lock, window, cx| {
            if desk_lock.read(cx).is_locked() {
                this.lock_screen.update(cx, |screen, cx| screen.reset(cx));
                this.lock_screen.read(cx).focus_handle(cx).focus(window, cx);
            } else {
                this.focus.focus(window, cx);
            }
            cx.notify();
        });
        let on_desk = cx.observe(&desk, |_, _, cx| cx.notify());
        let on_dock = match &shell {
            Shell::Kit(dock) => {
                Some(
                    cx.subscribe_in(dock, window, move |this, _, ev: &DockEvent, _, cx| {
                        if let DockEvent::LayoutChanged = ev {
                            this.schedule_save(cx);
                        }
                    }),
                )
            }
            // The shell's posts say when its dock changed.
            Shell::Nsh(_) => None,
        };
        let on_panel = cx.observe(&save, move |this, _, cx| this.schedule_save(cx));
        let on_look = cx.observe(&appearance, |_, _, cx| cx.notify());
        let on_mode = crate::practice_frame::follow(cx);

        // Closing the window hides it to the tray or asks to quit.
        window.on_window_should_close(cx, {
            let desk = desk.downgrade();
            move |_, cx| desk.update(cx, |d, cx| d.main_closing(cx)).unwrap_or(true)
        });

        if let Some(seconds) = options.bench {
            let stats = stats.clone();
            cx.spawn(async move |_, cx| {
                let started = Instant::now();
                cx.background_executor()
                    .timer(Duration::from_secs_f64(seconds))
                    .await;
                cx.update(|cx| {
                    let report =
                        bench_report(&stats.read(cx).report(started.elapsed().as_secs_f64()));
                    #[allow(clippy::print_stdout)]
                    {
                        println!("{report}");
                    }
                    cx.quit();
                });
            })
            .detach();
        }

        let mut this = Self {
            desk,
            shell,
            top_bar,
            desk_lock,
            lock_screen,
            notice_panel,
            notices_open,
            last_input,
            focus,
            appearance,
            layout_path: options.layout.clone(),
            layouts,
            _subs: [on_panel, on_look, on_lock, on_desk, on_open, on_notices]
                .into_iter()
                .chain(on_dock)
                .chain(on_mode)
                .collect(),
            _tasks: tasks,
            bench: options.bench.is_some(),
            save_task: None,
        };
        if !restored {
            // Write the default layout too, so the next start restores it.
            this.schedule_save(cx);
        }
        this
    }

    /// Writes the layouts half a second after the last change.
    fn schedule_save(&mut self, cx: &mut Context<'_, Self>) {
        self.save_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(500))
                .await;
            let _ = this.update(cx, |w, cx| w.save_now(cx));
        }));
    }

    /// Writes the layouts now, before the window closes or the desk quits.
    pub fn save_now(&mut self, cx: &mut Context<'_, Self>) {
        self.save_task = None;
        self.store_active(cx);
        if let Err(e) = layouts::write_set(&self.layout_path, &self.layouts) {
            logbook::note(&format!(
                "layout: could not save {}: {e}",
                self.layout_path.display()
            ));
        }
    }

    /// The dock as it is now, in the saved format.
    fn dump(&self, cx: &App) -> DockAreaState {
        match &self.shell {
            Shell::Kit(dock) => dock.read(cx).dump(cx),
            Shell::Nsh(shell) => shell.dump(cx),
        }
    }

    /// Whether the dock's centre holds no widget.
    fn dock_is_empty(&self, cx: &App) -> bool {
        match &self.shell {
            Shell::Kit(dock) => dock.read(cx).is_empty(DockPlacement::Center, cx),
            Shell::Nsh(shell) => shell.is_empty(),
        }
    }

    /// What the NSH shell posted.
    pub(crate) fn on_shell_post(
        &mut self,
        post: Post,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        match post {
            Post::Layout(changed) => {
                if let Shell::Nsh(shell) = &mut self.shell
                    && shell.changed(changed)
                {
                    self.schedule_save(cx);
                    cx.notify();
                }
            }
            Post::Switch(index) => self.switch(index, window, cx),
            Post::AddLayout => self.add_layout(window, cx),
            Post::Removed(key) => {
                if let Shell::Nsh(shell) = &mut self.shell {
                    shell.removed(&key, cx);
                }
            }
            Post::Act(act) => {
                if let Shell::Nsh(shell) = &mut self.shell {
                    shell.act(act, window, cx);
                }
            }
        }
    }

    /// Sends the NSH shell what it shows besides the dock, and the desk's
    /// colours.
    fn sync_shell(&mut self, cx: &mut Context<'_, Self>) {
        if !matches!(self.shell, Shell::Nsh(_)) {
            return;
        }
        let appearance = *self.appearance.read(cx);
        let practice = crate::practice_frame::current(appearance.look.theme, cx);
        let theme = theme_json(&crate::nsh_look::tokens(&appearance, practice, cx));
        let state = ShellState {
            band: practice.map(|_| practice_words::FRAME_BAND.to_owned()),
            frame_width: crate::practice_frame::FRAME_WIDTH,
            top_bar_height: flinttrade_screens::look::size::TOP_BAR * appearance.text_scale(),
            layouts: self
                .layouts
                .layouts
                .iter()
                .map(|l| l.name.clone())
                .collect(),
            active: self.layouts.active,
            can_add: self.layouts.can_add(),
            add_label: if self.layouts.can_add() {
                desk::ADD_LAYOUT
            } else {
                desk::LAYOUT_LIMIT
            }
            .to_owned(),
            close_label: desk::CLOSE.to_owned(),
            empty: self.dock_is_empty(cx),
            font: cx.theme().font_family.to_string(),
            grounds: flinttrade_screens::look::grounds(&appearance.palette()),
            // This desk draws the bars, menus and picker itself.
            ..ShellState::default()
        };
        if let Shell::Nsh(shell) = &mut self.shell {
            shell.show(state, theme, appearance.text_scale(), cx);
        }
    }

    /// Copies the dock into the shown layout.
    fn store_active(&mut self, cx: &App) {
        let dock = self.dump(cx);
        let active = self.layouts.active;
        if let Some(layout) = self.layouts.layouts.get_mut(active) {
            layout.dock = dock;
        }
    }

    /// Shows `state` in the dock.
    fn load(&mut self, state: DockAreaState, window: &mut Window, cx: &mut Context<'_, Self>) {
        if let Err(e) = load_into(&mut self.shell, state, window, cx) {
            logbook::note(&format!("layout: cannot load a layout ({e})"));
        }
        self.desk.read(cx).play(Cue::Tab);
        self.schedule_save(cx);
        cx.notify();
    }

    /// The link colour new widgets start on.
    fn link(&self, cx: &App) -> LinkColour {
        self.appearance.read(cx).look.link_colour
    }

    /// Shows saved layout `index`.
    fn switch(&mut self, index: usize, window: &mut Window, cx: &mut Context<'_, Self>) {
        if index == self.layouts.active || index >= self.layouts.layouts.len() {
            return;
        }
        self.store_active(cx);
        self.layouts.active = index;
        let state = self.layouts.active().dock.clone();
        self.load(state, window, cx);
    }

    /// Adds an empty layout, which opens on the picker.
    fn add_layout(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.store_active(cx);
        if self
            .layouts
            .add(desk::NEW_LAYOUT, layouts::empty_state())
            .is_none()
        {
            window.push_notification(Notification::warning(desk::LAYOUT_LIMIT), cx);
            return;
        }
        let state = self.layouts.active().dock.clone();
        self.load(state, window, cx);
    }

    /// Removes the shown layout.
    fn remove_layout(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let active = self.layouts.active;
        self.layouts.remove(active);
        let state = self.layouts.active().dock.clone();
        self.load(state, window, cx);
    }

    /// Fills the shown layout from `template`, named after it.
    fn use_template(
        &mut self,
        template: Template,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let link = self.link(cx);
        let active = self.layouts.active;
        let current = self.layouts.active().name.clone();
        let name = if current == template.name() {
            current
        } else {
            self.layouts.unused_name(template.name())
        };
        if let Some(layout) = self.layouts.layouts.get_mut(active) {
            layout.name = name;
        }
        self.load(layouts::template_state(template, link), window, cx);
    }

    /// Adds a new `kind` widget to the shown layout.
    fn add_widget(&mut self, kind: WidgetKind, window: &mut Window, cx: &mut Context<'_, Self>) {
        if !kind.built() {
            return;
        }
        let link = self.link(cx);
        if self.dock_is_empty(cx) {
            self.load(layouts::single_widget_state(kind, link), window, cx);
        } else if let Some(panel) = self.new_widget(kind, link, cx) {
            match &mut self.shell {
                Shell::Kit(dock) => dock.update(cx, |d, cx| {
                    d.add_panel_view(panel, DockPlacement::Center, None, window, cx);
                }),
                Shell::Nsh(shell) => shell.add_panel(panel, cx),
            }
            self.desk.read(cx).play(Cue::Tab);
            self.schedule_save(cx);
        }
        window.push_notification(
            Notification::success(desk::WIDGET_ADDED).title(kind.name()),
            cx,
        );
    }

    /// Shows the widget a notice is about: closes the history when the
    /// shown layout has one, else adds one.
    fn show_widget(&mut self, kind: WidgetKind, window: &mut Window, cx: &mut Context<'_, Self>) {
        let dock = self.dump(cx);
        let present = layouts::panel_names(&dock)
            .iter()
            .any(|name| name == kind.panel_name());
        if !present {
            self.add_widget(kind, window, cx);
        }
        let log = self.desk.read(cx).notices.clone();
        log.update(cx, |l, cx| {
            l.board.open = false;
            cx.notify();
        });
    }

    /// A new widget of `kind`, on `link`.
    fn new_widget(
        &self,
        kind: WidgetKind,
        link: LinkColour,
        cx: &mut Context<'_, Self>,
    ) -> Option<std::sync::Arc<dyn BasePanelView>> {
        let d = self.desk.read(cx);
        let (m, a, acc, ln, st, sv) = (
            d.market.clone(),
            d.appearance.clone(),
            d.account.clone(),
            d.links.clone(),
            d.stats.clone(),
            d.save.clone(),
        );
        Some(match kind {
            WidgetKind::Chart => {
                let sg = d.signals.clone();
                panel_handle(cx.new(|cx| ChartPanel::new(m, a, ln, sv, st, sg, None, link, cx)))
            }
            WidgetKind::Scalper => {
                panel_handle(cx.new(|cx| ScalperPanel::new(m, a, sv, st, None, link, cx)))
            }
            kind => {
                let handles = WidgetHandles {
                    market: m,
                    account: acc,
                    appearance: a,
                    links: ln,
                    watch: d.watch.clone(),
                    videos: d.videos.clone(),
                    basket: d.basket.clone(),
                    save: sv,
                    practice: d.practice.clone(),
                    assistant: d.assistant.clone(),
                    signals: d.signals.clone(),
                };
                return built_widget(kind, &handles, None, link, cx);
            }
        })
    }

    /// The bar over the dock: a tab per layout, the Layouts menu and the
    /// Widgets panel.
    fn layout_bar(&self, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let palette = self.appearance.read(cx).palette();
        let active = self.layouts.active;
        let tabs = self
            .layouts
            .layouts
            .iter()
            .enumerate()
            .map(|(i, layout)| {
                let chosen = i == active;
                div()
                    .id(("layout", i))
                    .flex_none()
                    .px_2()
                    .py_1()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(colour::hsla(if chosen {
                        palette.ink
                    } else {
                        palette.ink_2
                    }))
                    .bg(colour::hsla(if chosen {
                        palette.tab_active
                    } else {
                        palette.tab_idle
                    }))
                    .when(!chosen, |tab| {
                        tab.hover(move |s| s.bg(colour::hsla(palette.tab_hover)))
                    })
                    .child(layout.name.clone())
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.switch(i, window, cx);
                    }))
            })
            .collect::<Vec<_>>();
        let can_add = self.layouts.can_add();
        let (layouts_menu, widgets_menu) = self.menus(cx);
        let menus = self.layout_menus_of(layouts_menu, widgets_menu);
        h_flex()
            .id("layout-bar")
            .flex_none()
            .px_2()
            .py_1()
            .gap_1()
            .items_center()
            .children(tabs)
            .child(
                Button::new("add-layout")
                    .small()
                    .ghost()
                    .icon(IconName::Plus)
                    .tooltip(if can_add {
                        desk::ADD_LAYOUT
                    } else {
                        desk::LAYOUT_LIMIT
                    })
                    .disabled(!can_add)
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.add_layout(window, cx);
                    })),
            )
            .child(div().flex_1())
            .child(menus)
    }

    /// The Layouts menu (add, remove, use a ready-made layout) and the
    /// Widgets menu.
    fn menus(&self, cx: &mut Context<'_, Self>) -> (AnyElement, AnyElement) {
        let can_add = self.layouts.can_add();
        let this = cx.entity().downgrade();
        let layouts_menu = Button::new("layouts-menu")
            .small()
            .ghost()
            .icon(IconName::ChevronDown)
            .label(desk::LAYOUTS)
            .dropdown_menu({
                let this = this.clone();
                move |menu, _, _| {
                    let act = |f: fn(&mut Workspace, &mut Window, &mut Context<'_, Workspace>)| {
                        let this = this.clone();
                        move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                            let _ = this.update(cx, |w, cx| f(w, window, cx));
                        }
                    };
                    let menu = menu
                        .item(
                            PopupMenuItem::new(desk::ADD_LAYOUT)
                                .disabled(!can_add)
                                .on_click(act(Workspace::add_layout)),
                        )
                        .item(
                            PopupMenuItem::new(desk::REMOVE_LAYOUT)
                                .on_click(act(Workspace::remove_layout)),
                        )
                        .separator()
                        .label(desk::USE_TEMPLATE);
                    Template::ALL.iter().fold(menu, |menu, &template| {
                        let this = this.clone();
                        menu.item(PopupMenuItem::new(template.name()).on_click(
                            move |_, window, cx| {
                                let _ =
                                    this.update(cx, |w, cx| w.use_template(template, window, cx));
                            },
                        ))
                    })
                }
            });
        let widgets_menu = Button::new("widgets-menu")
            .small()
            .outline()
            .icon(IconName::Plus)
            .label(desk::WIDGETS)
            .tooltip(desk::WIDGETS_DETAIL)
            .dropdown_menu(move |menu, _, _| {
                WidgetGroup::ALL.iter().fold(menu, |menu, (group, kinds)| {
                    kinds.iter().fold(menu.label(group.name()), |menu, &kind| {
                        let this = this.clone();
                        let label = if kind.built() {
                            kind.name().to_owned()
                        } else {
                            format!("{} · {}", kind.name(), desk::COMING_IN_PHASE_7)
                        };
                        menu.item(PopupMenuItem::new(label).disabled(!kind.built()).on_click(
                            move |_, window, cx| {
                                let _ = this.update(cx, |w, cx| w.add_widget(kind, window, cx));
                            },
                        ))
                    })
                })
            });
        (
            layouts_menu.into_any_element(),
            widgets_menu.into_any_element(),
        )
    }

    /// The Layouts and Widgets menus at the end of the layout bar.
    fn layout_menus_of(&self, layouts_menu: AnyElement, widgets_menu: AnyElement) -> Div {
        h_flex()
            .gap_1()
            .items_center()
            .child(layouts_menu)
            .child(widgets_menu)
    }

    /// The Layouts and Widgets menus alone, for the NSH shell's layout bar.
    pub(crate) fn layout_menus(&self, cx: &mut Context<'_, Self>) -> Div {
        let (layouts_menu, widgets_menu) = self.menus(cx);
        self.layout_menus_of(layouts_menu, widgets_menu)
    }

    /// The picker an empty layout shows: the ready-made layouts.
    pub(crate) fn picker(&self, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let palette = self.appearance.read(cx).palette();
        let cards = Template::ALL.iter().enumerate().map(|(i, &template)| {
            let tree = template.tree();
            let widgets = tree
                .widgets()
                .iter()
                .map(|w| w.name())
                .collect::<Vec<_>>()
                .join(", ");
            v_flex()
                .id(("template", i))
                .w(px(size::CARD_WIDTH))
                .p_3()
                .gap_1()
                .rounded(px(8.))
                .border_1()
                .border_color(colour::hsla(palette.line))
                .bg(colour::hsla(palette.card))
                .cursor_pointer()
                .hover(|s| s.border_color(theme.primary))
                .child(
                    div()
                        .flex()
                        .w_full()
                        .h(px(size::CARD_THUMB))
                        .mb_1()
                        .p_1()
                        .rounded(px(6.))
                        .bg(colour::background(palette.page))
                        .child(thumb(&tree, true, &palette)),
                )
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(template.name()),
                )
                .child(div().text_xs().child(template.detail()))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(widgets),
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.use_template(template, window, cx);
                }))
        });
        v_flex()
            .id("layout-picker")
            .size_full()
            .items_center()
            .justify_center()
            .gap_4()
            .p_6()
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(desk::PICK_LAYOUT),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .justify_center()
                    .items_stretch()
                    .gap_3()
                    .children(cards),
            )
            .child(
                div()
                    .max_w(px(560.))
                    .text_center()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(desk::PICK_LAYOUT_DETAIL),
            )
    }

    /// The quit question, over the window.
    fn quit_question(&self, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        let note = desk::QUIT_NOTE;
        let palette = self.appearance.read(cx).palette();
        let (keep, quit) = (self.desk.clone(), self.desk.clone());
        div()
            .id("quit-question")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(colour::hsla(palette.overlay))
            // The question takes every click and scroll behind it.
            .occlude()
            .child(
                v_flex()
                    .id("quit-card")
                    .w(px(440.))
                    .p_5()
                    .gap_3()
                    .rounded(theme.radius_lg)
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.popover)
                    .text_color(theme.foreground)
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(desk::QUIT_QUESTION),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child(note),
                    )
                    .child(
                        h_flex()
                            .justify_end()
                            .gap_2()
                            .child(
                                Button::new("keep-running")
                                    .label(desk::KEEP_RUNNING)
                                    .on_click(move |_, _, cx| {
                                        keep.update(cx, |d, cx| d.keep_running(cx));
                                    }),
                            )
                            .child(Button::new("quit").label(desk::QUIT).danger().on_click(
                                move |_, _, cx| {
                                    quit.update(cx, |d, cx| d.quit_now(cx));
                                },
                            )),
                    ),
            )
    }
}

/// A small drawing of a ready-made layout: a box for each pane, with the
/// panes' own shares of the width (`across`) or of the height.
fn thumb(node: &layouts::Node, across: bool, palette: &Palette) -> AnyElement {
    let layouts::Node::Split { children, .. } = node else {
        return div()
            .size_full()
            .p(px(1.))
            .child(
                div()
                    .size_full()
                    .rounded(px(2.))
                    .border_1()
                    .border_color(colour::hsla(palette.line_soft))
                    .bg(colour::background(palette.pane)),
            )
            .into_any_element();
    };
    let total: f32 = children.iter().map(layouts::Node::weight).sum();
    div()
        .size_full()
        .flex()
        .when(!across, Styled::flex_col)
        .children(children.iter().map(|child| {
            let share = relative(child.weight() / total.max(f32::EPSILON));
            let part = div().flex_none();
            let part = if across {
                part.w(share).h_full()
            } else {
                part.h(share).w_full()
            };
            part.child(thumb(child, !across, palette))
        }))
        .into_any_element()
}

/// The `--bench` report: the platform, the build, the binary's size and
/// the frame timing.
fn bench_report(frames: &str) -> String {
    let size = std::env::current_exe()
        .ok()
        .and_then(|p| std::fs::metadata(p).ok())
        .map(|m| m.len());
    let mut out = String::from("flinttrade-desk bench\n");
    out.push_str(&format!(
        "os                {} {}\n",
        std::env::consts::OS,
        std::env::consts::ARCH
    ));
    out.push_str(&format!(
        "build             {}\n",
        if cfg!(debug_assertions) {
            "debug (measure a release build)"
        } else {
            "release"
        }
    ));
    if let Some(size) = size {
        out.push_str(&format!(
            "binary size       {:.1} MB\n",
            size as f64 / 1_048_576.0
        ));
    }
    out.push_str(frames);
    out
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        self.sync_shell(cx);
        if self.bench {
            // Under --bench the whole window draws every frame, and each
            // draw is counted, so the shells can be compared.
            let stats = self.desk.read(cx).stats.clone();
            stats.update(cx, |s, _| s.record_window(Instant::now()));
            window.request_animation_frame();
        }
        let page = colour::background(self.appearance.read(cx).palette().page);
        let input = |last: &Rc<Cell<Instant>>| {
            let last = last.clone();
            move || last.set(Instant::now())
        };
        let (key, click, moved, scrolled) = (
            input(&self.last_input),
            input(&self.last_input),
            input(&self.last_input),
            input(&self.last_input),
        );
        let root = div()
            .id("desk")
            .key_context("Desk")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(page)
            // Input anywhere in the window counts against the idle lock. The
            // capture phase sees keys and clicks before any panel takes them.
            .capture_key_down(move |_, _, _| key())
            .capture_any_mouse_down(move |_, _, _| click())
            .on_mouse_move(move |_, _, _| moved())
            .on_scroll(move |_, _, _| scrolled());
        // While locked, the panels are not drawn at all, so nothing in them
        // can be seen, clicked or reached with the keyboard.
        let locked = self.desk_lock.read(cx).is_locked();
        let content = if locked {
            div()
                .size_full()
                .child(self.lock_screen.clone())
                .into_any_element()
        } else if let Shell::Nsh(shell) = &self.shell {
            // The shell draws the frame, the top bar's place, the layout bar
            // and the dock; the notice history stays over it.
            div()
                .size_full()
                .child(shell.view())
                .when(self.notices_open, |this| {
                    this.child(self.notice_panel.clone())
                })
                .into_any_element()
        } else {
            let body = match &self.shell {
                Shell::Kit(dock) if !dock.read(cx).is_empty(DockPlacement::Center, cx) => {
                    dock.clone().into_any_element()
                }
                _ => self.picker(cx).into_any_element(),
            };
            div()
                .size_full()
                .flex()
                .flex_col()
                .child(self.top_bar.clone())
                .child(self.layout_bar(cx))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .px(px(size::DOCK_INSET))
                        .pb(px(size::DOCK_INSET))
                        .child(body),
                )
                .when(self.notices_open, |this| {
                    this.child(self.notice_panel.clone())
                })
                .into_any_element()
        };
        // In Practice the whole window is framed in the Practice colour (by
        // the NSH shell itself while it shows).
        let nsh_frames = matches!(self.shell, Shell::Nsh(_)) && !locked;
        let look = crate::practice_frame::current(self.appearance.read(cx).look.theme, cx)
            .filter(|_| !nsh_frames);
        let root = root.child(crate::practice_frame::frame(content, look));
        root.when(self.desk.read(cx).quit_asked, |this| {
            this.child(self.quit_question(cx))
        })
    }
}
