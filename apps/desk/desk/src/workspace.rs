//! The window's contents: the top bar over the dock, and everything the
//! panels share.

use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use flinttrade_ui::colour;
use flinttrade_view::theme::DayResult;
use gpui_kit::component::dock::{
    DockArea, DockEvent, DockLayout, DockSkin, PanelInfo, panel_handle, register_panel,
};
use gpui_kit::*;

use crate::{
    demo::Account,
    look::{self, Appearance},
    market::Market,
    options::Options,
    panels::{
        SaveRequest,
        chain::{self, ChainPanel},
        chart::{self, ChartPanel},
        order::{self, OrderPanel},
    },
    settings::{self, LAYOUT_VERSION, Look},
    stats::FrameStats,
    top_bar::{self, TopBarView},
};

/// The window's root view.
pub struct Workspace {
    dock: Entity<DockArea>,
    top_bar: Entity<TopBarView>,
    appearance: Entity<Appearance>,
    layout_path: PathBuf,
    /// The look as last applied, so a tick that changes nothing repaints nothing.
    applied: Appearance,
    _subs: Vec<Subscription>,
    save_task: Option<Task<()>>,
}

impl Workspace {
    /// Builds the desk from `options`, restoring the saved layout and look.
    pub fn new(options: &Options, window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
        let today = top_bar::now().date();
        let market = cx.new(|cx| Market::new(options.seed, today, options.tick, cx));
        let account = cx.new(|_| Account::default());
        let look = settings::read_look(&options.layout);
        let initial = Appearance {
            look,
            day: DayResult::None,
        };
        look::apply(initial.look, initial.day, cx);
        let appearance = cx.new(|_| initial);
        let refresh = window.refresh_interval(cx);
        let stats = cx.new(|_| FrameStats::new(refresh));
        let save = cx.new(|_| SaveRequest);
        let continuous = options.continuous || options.bench.is_some();

        // The registry rebuilds panels from a saved layout by name.
        {
            let (m, a, st, sv) = (
                market.clone(),
                appearance.clone(),
                stats.clone(),
                save.clone(),
            );
            register_panel(cx, chart::NAME, move |bcx, _, cx| {
                let saved = match &bcx.state().info {
                    PanelInfo::Panel(v) => Some(v.clone()),
                    _ => None,
                };
                let (m, a, st, sv) = (m.clone(), a.clone(), st.clone(), sv.clone());
                panel_handle(
                    cx.new(|cx| ChartPanel::new(m, a, sv, st, continuous, saved.as_ref(), cx)),
                )
            });
            let m = market.clone();
            register_panel(cx, chain::NAME, move |_, window, cx| {
                let m = m.clone();
                panel_handle(cx.new(|cx| ChainPanel::new(m, window, cx)))
            });
            let (m, acc) = (market.clone(), account.clone());
            register_panel(cx, order::NAME, move |_, window, cx| {
                let (m, acc) = (m.clone(), acc.clone());
                panel_handle(cx.new(|cx| OrderPanel::new(m, acc, window, cx)))
            });
        }

        let (dock, _skin) = DockSkin::dock_area("desk", Some(LAYOUT_VERSION), window, cx);
        let saved = if options.reset_layout {
            None
        } else {
            settings::read_layout(&options.layout)
        };
        let restored =
            saved.is_some_and(|state| dock.update(cx, |d, cx| d.load(state, window, cx)).is_ok());
        if restored {
            eprintln!("layout: restored from {}", options.layout.display());
        } else {
            eprintln!(
                "layout: default (will save to {})",
                options.layout.display()
            );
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
            let chain = panel_handle(cx.new(|cx| ChainPanel::new(market.clone(), window, cx)));
            let order = panel_handle(
                cx.new(|cx| OrderPanel::new(market.clone(), account.clone(), window, cx)),
            );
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

        let top_bar = cx.new(|cx| TopBarView::new(appearance.clone(), cx));

        let on_dock = cx.subscribe_in(&dock, window, move |this, _, ev: &DockEvent, _, cx| {
            if let DockEvent::LayoutChanged = ev {
                this.schedule_save(cx);
            }
        });
        let on_panel = cx.observe(&save, move |this, _, cx| this.schedule_save(cx));
        let on_look = cx.observe(&appearance, |this, appearance, cx| {
            let now = *appearance.read(cx);
            this.apply(now, cx);
        });
        // The day's result tints the P&L theme, so follow the book and the price.
        let day_of = |market: &Entity<Market>, account: &Entity<Account>, cx: &App| {
            let ltp = flinttrade_ui::chart::decimal(market.read(cx).feed.ltp);
            account.read(cx).book.day_result(ltp)
        };
        let on_tick = {
            let account = account.clone();
            cx.observe(&market, move |this, market, cx| {
                let day = day_of(&market, &account, cx);
                this.set_day(day, cx);
            })
        };
        let on_account = {
            let market = market.clone();
            cx.observe(&account, move |this, account, cx| {
                let day = day_of(&market, &account, cx);
                this.set_day(day, cx);
            })
        };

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
            dock,
            top_bar,
            appearance,
            layout_path: options.layout.clone(),
            applied: initial,
            _subs: vec![on_dock, on_panel, on_look, on_tick, on_account],
            save_task: None,
        };
        if !restored {
            // Write the default layout too, so the next start restores it.
            this.schedule_save(cx);
        }
        this
    }

    fn set_day(&mut self, day: DayResult, cx: &mut Context<'_, Self>) {
        self.appearance.update(cx, |a, cx| {
            if a.day != day {
                a.day = day;
                cx.notify();
            }
        });
    }

    /// Installs `now` if it paints differently from what is installed, and
    /// saves a changed look.
    fn apply(&mut self, now: Appearance, cx: &mut Context<'_, Self>) {
        let before = self.applied;
        if now.look != before.look {
            save_look(&self.layout_path, now.look);
        }
        if now.look != before.look || now.palette() != before.palette() {
            look::apply(now.look, now.day, cx);
            cx.notify();
        }
        self.applied = now;
    }

    /// Writes the layout half a second after the last change.
    fn schedule_save(&mut self, cx: &mut Context<'_, Self>) {
        let dock = self.dock.clone();
        let path = self.layout_path.clone();
        self.save_task = Some(cx.spawn(async move |_, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(500))
                .await;
            cx.update(|cx| {
                let state = dock.read(cx).dump(cx);
                if let Err(e) = settings::write_json(&path, &state) {
                    eprintln!("layout: could not save {}: {e}", path.display());
                }
            });
        }));
    }
}

fn save_look(layout: &std::path::Path, look: Look) {
    let path = settings::look_path(layout);
    if let Err(e) = settings::write_json(&path, &look) {
        eprintln!("look: could not save {}: {e}", path.display());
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
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(page)
            .child(self.top_bar.clone())
            .child(div().flex_1().min_h_0().child(self.dock.clone()))
    }
}
