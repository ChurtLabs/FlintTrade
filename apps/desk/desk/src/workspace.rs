//! The main window's contents: the top bar over the dock, or the lock
//! screen while the desk is locked, with the quit question over either.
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

use flinttrade_ui::colour;
use flinttrade_view::words::desk;
use gpui_kit::component::dock::{DockArea, DockEvent, DockLayout, DockSkin, panel_handle};
use gpui_kit::component::{
    ActiveTheme as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::{prelude::FluentBuilder as _, *};

use crate::{
    app::Desk,
    gpu,
    lock::{DeskLock, LockScreen},
    logbook,
    look::Appearance,
    panels::{chain::ChainPanel, chart::ChartPanel, order::OrderPanel},
    settings::{self, LAYOUT_VERSION},
    top_bar::TopBarView,
};

/// The main window's root view.
pub struct Workspace {
    desk: Entity<Desk>,
    dock: Entity<DockArea>,
    top_bar: Entity<TopBarView>,
    desk_lock: Entity<DeskLock>,
    lock_screen: Entity<LockScreen>,
    /// The last key press, click, scroll or pointer move, for the idle lock.
    last_input: Rc<Cell<Instant>>,
    focus: FocusHandle,
    appearance: Entity<Appearance>,
    layout_path: PathBuf,
    _subs: Vec<Subscription>,
    save_task: Option<Task<()>>,
}

impl Workspace {
    /// Builds the window from the running desk, restoring the saved layout,
    /// behind the lock screen when the desk is locked.
    pub fn new(desk: Entity<Desk>, window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
        let gpu = gpu::classify(window.gpu_specs().as_ref(), cfg!(target_os = "macos"));
        let refresh = window.refresh_interval(cx);
        let d = desk.read(cx);
        let (market, account, appearance, desk_lock, stats, save) = (
            d.market.clone(),
            d.account.clone(),
            d.appearance.clone(),
            d.desk_lock.clone(),
            d.stats.clone(),
            d.save.clone(),
        );
        let options = d.options.clone();
        let last_input = d.last_input.clone();
        let continuous = options.continuous || options.bench.is_some();
        desk.update(cx, |d, cx| d.set_gpu(gpu, cx));
        stats.update(cx, |s, _| s.refresh = refresh);

        let (dock, _skin) = DockSkin::dock_area("desk", Some(LAYOUT_VERSION), window, cx);
        let saved = if options.reset_layout {
            None
        } else {
            settings::read_layout(&options.layout)
        };
        let restored =
            saved.is_some_and(|state| dock.update(cx, |d, cx| d.load(state, window, cx)).is_ok());
        if restored {
            logbook::note(&format!(
                "layout: restored from {}",
                options.layout.display()
            ));
        } else {
            logbook::note(&format!(
                "layout: default (will save to {})",
                options.layout.display()
            ));
            let chart = panel_handle(cx.new(|cx| {
                ChartPanel::new(
                    market.clone(),
                    appearance.clone(),
                    save.clone(),
                    stats.clone(),
                    continuous,
                    None,
                    cx,
                )
            }));
            let chain = panel_handle(
                cx.new(|cx| ChainPanel::new(market.clone(), appearance.clone(), window, cx)),
            );
            let order = panel_handle(cx.new(|cx| {
                OrderPanel::new(
                    market.clone(),
                    account.clone(),
                    appearance.clone(),
                    window,
                    cx,
                )
            }));
            let layout = DockLayout::h_split()
                .child(
                    DockLayout::v_split()
                        .child(DockLayout::tabs().panel_view(chart, cx), None)
                        .child(DockLayout::tabs().panel_view(chain, cx), Some(px(300.))),
                    None,
                )
                .child(DockLayout::tabs().panel_view(order, cx), Some(px(300.)));
            dock.update(cx, |d, cx| d.set_center(layout, window, cx));
        }

        let lock_screen = cx.new(|cx| LockScreen::new(desk_lock.clone(), cx));
        let top_bar = cx.new(|cx| TopBarView::new(desk.clone(), cx));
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
        let on_dock = cx.subscribe_in(&dock, window, move |this, _, ev: &DockEvent, _, cx| {
            if let DockEvent::LayoutChanged = ev {
                this.schedule_save(cx);
            }
        });
        let on_panel = cx.observe(&save, move |this, _, cx| this.schedule_save(cx));
        let on_look = cx.observe(&appearance, |_, _, cx| cx.notify());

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
            dock,
            top_bar,
            desk_lock,
            lock_screen,
            last_input,
            focus,
            appearance,
            layout_path: options.layout.clone(),
            _subs: vec![on_dock, on_panel, on_look, on_lock, on_desk],
            save_task: None,
        };
        if !restored {
            // Write the default layout too, so the next start restores it.
            this.schedule_save(cx);
        }
        this
    }

    /// Writes the layout half a second after the last change.
    fn schedule_save(&mut self, cx: &mut Context<'_, Self>) {
        let dock = self.dock.clone();
        let path = self.layout_path.clone();
        self.save_task = Some(cx.spawn(async move |_, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(500))
                .await;
            cx.update(|cx| save_layout(&dock, &path, cx));
        }));
    }

    /// Writes the layout now, before the window closes or the desk quits.
    pub fn save_now(&mut self, cx: &mut Context<'_, Self>) {
        self.save_task = None;
        save_layout(&self.dock, &self.layout_path, cx);
    }

    /// The quit question, over the window.
    fn quit_question(&self, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        let position = self.desk.read(cx).position_open(cx);
        let note = if position {
            desk::QUIT_DEMO_POSITION
        } else {
            desk::QUIT_DEMO_NOTE
        };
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
                            .text_color(if position {
                                theme.warning
                            } else {
                                theme.muted_foreground
                            })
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

fn save_layout(dock: &Entity<DockArea>, path: &std::path::Path, cx: &App) {
    let state = dock.read(cx).dump(cx);
    if let Err(e) = settings::write_json(path, &state) {
        logbook::note(&format!("layout: could not save {}: {e}", path.display()));
    }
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
    fn render(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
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
        let root = if self.desk_lock.read(cx).is_locked() {
            root.child(self.lock_screen.clone())
        } else {
            root.child(self.top_bar.clone())
                .child(div().flex_1().min_h_0().child(self.dock.clone()))
        };
        root.when(self.desk.read(cx).quit_asked, |this| {
            this.child(self.quit_question(cx))
        })
    }
}
