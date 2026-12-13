//! FlintTrade desk spike: the Phase 0 toolkit test.
//!
//! One window with a candlestick chart, a streaming option chain and a
//! scalper's order panel inside a dock layout that is saved and restored.
//! Everything runs on a synthetic feed; nothing touches a network, a broker
//! or FlintTrade's order path. See README.md for what to measure.

mod chain;
mod chart;
mod feed;
mod market;
mod order;
mod stats;

use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use gpui_kit::component::{
    ActiveTheme as _,
    dock::{
        DockArea, DockAreaState, DockEvent, DockLayout, DockSkin, PanelInfo, panel_handle,
        register_panel,
    },
};
use gpui_kit::*;

use crate::{
    chain::ChainPanel,
    chart::{ChartPanel, SaveRequest},
    market::Market,
    order::OrderPanel,
    stats::FrameStats,
};

const USAGE: &str = "\
flinttrade-desk-spike [options]

  --bench <seconds>   redraw every frame for this long, print frame timing, exit
  --continuous        redraw every frame without exiting (shows the worst case)
  --tick-ms <ms>      time between synthetic ticks (default 50)
  --seed <n>          seed for the synthetic market (default 42)
  --layout <file>     layout file (default: in your config folder)
  --reset-layout      ignore the saved layout and start from the default
  --help              show this text
";

#[derive(Clone, Debug)]
struct Options {
    bench: Option<f64>,
    continuous: bool,
    tick: Duration,
    seed: u64,
    layout: PathBuf,
    reset_layout: bool,
}

fn parse_options() -> Result<Options, String> {
    let mut o = Options {
        bench: None,
        continuous: false,
        tick: Duration::from_millis(50),
        seed: 42,
        layout: default_layout_path(),
        reset_layout: false,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = |name: &str| args.next().ok_or_else(|| format!("{name} needs a value"));
        match arg.as_str() {
            "--bench" => {
                o.bench = Some(
                    value("--bench")?
                        .parse()
                        .map_err(|e| format!("--bench: {e}"))?,
                )
            }
            "--continuous" => o.continuous = true,
            "--tick-ms" => {
                o.tick = Duration::from_millis(
                    value("--tick-ms")?
                        .parse()
                        .map_err(|e| format!("--tick-ms: {e}"))?,
                )
            }
            "--seed" => {
                o.seed = value("--seed")?
                    .parse()
                    .map_err(|e| format!("--seed: {e}"))?
            }
            "--layout" => o.layout = PathBuf::from(value("--layout")?),
            "--reset-layout" => o.reset_layout = true,
            "--help" | "-h" => return Err(String::new()),
            other => return Err(format!("unknown option {other}")),
        }
    }
    Ok(o)
}

/// `<config folder>/FlintTrade/desk-spike-layout.json`, by platform.
fn default_layout_path() -> PathBuf {
    let env = |k: &str| {
        std::env::var_os(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let base = if cfg!(target_os = "macos") {
        env("HOME").map(|h| h.join("Library/Application Support"))
    } else if cfg!(target_os = "windows") {
        env("APPDATA")
    } else {
        env("XDG_CONFIG_HOME").or_else(|| env("HOME").map(|h| h.join(".config")))
    };
    base.unwrap_or_else(std::env::temp_dir)
        .join("FlintTrade")
        .join("desk-spike-layout.json")
}

struct Workspace {
    dock: Entity<DockArea>,
    _subs: Vec<Subscription>,
    save_task: Option<Task<()>>,
}

impl Workspace {
    fn new(options: &Options, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let market = cx.new(|cx| Market::new(options.seed, options.tick, cx));
        let refresh = window.refresh_interval(cx);
        let stats = cx.new(|_| FrameStats::new(refresh));
        let save = cx.new(|_| SaveRequest);
        let continuous = options.continuous || options.bench.is_some();

        // The registry rebuilds panels from a saved layout by name.
        {
            let (m, st, sv) = (market.clone(), stats.clone(), save.clone());
            register_panel(cx, "Chart", move |bcx, _, cx| {
                let saved = match &bcx.state().info {
                    PanelInfo::Panel(v) => Some(v.clone()),
                    _ => None,
                };
                let (m, st, sv) = (m.clone(), st.clone(), sv.clone());
                panel_handle(
                    cx.new(|cx| ChartPanel::new(m, sv, st, continuous, saved.as_ref(), cx)),
                )
            });
            let m = market.clone();
            register_panel(cx, "Chain", move |_, window, cx| {
                let m = m.clone();
                panel_handle(cx.new(|cx| ChainPanel::new(m, window, cx)))
            });
            let m = market.clone();
            register_panel(cx, "Order", move |_, window, cx| {
                let m = m.clone();
                panel_handle(cx.new(|cx| OrderPanel::new(m, window, cx)))
            });
        }

        let (dock, _skin) = DockSkin::dock_area("desk", Some(1), window, cx);
        let saved: Option<DockAreaState> = if options.reset_layout {
            None
        } else {
            std::fs::read_to_string(&options.layout)
                .ok()
                .and_then(|s| serde_json::from_str(&s).ok())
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
                    save.clone(),
                    stats.clone(),
                    continuous,
                    None,
                    cx,
                )
            }));
            let chain = panel_handle(cx.new(|cx| ChainPanel::new(market.clone(), window, cx)));
            let order = panel_handle(cx.new(|cx| OrderPanel::new(market.clone(), window, cx)));
            let layout = DockLayout::h_split()
                .child(
                    DockLayout::v_split()
                        .child(DockLayout::tabs().panel_view(chart, cx), None)
                        .child(DockLayout::tabs().panel_view(chain, cx), Some(px(300.))),
                    None,
                )
                .child(DockLayout::tabs().panel_view(order, cx), Some(px(280.)));
            dock.update(cx, |d, cx| d.set_center(layout, window, cx));
        }

        let path = options.layout.clone();
        let on_dock = cx.subscribe_in(&dock, window, move |this, _, ev: &DockEvent, _, cx| {
            if let DockEvent::LayoutChanged = ev {
                this.schedule_save(path.clone(), cx);
            }
        });
        let path = options.layout.clone();
        let on_chart = cx.observe(&save, move |this, _, cx| {
            this.schedule_save(path.clone(), cx)
        });

        if let Some(seconds) = options.bench {
            let stats = stats.clone();
            cx.spawn(async move |_, cx| {
                let started = Instant::now();
                cx.background_executor()
                    .timer(Duration::from_secs_f64(seconds))
                    .await;
                cx.update(|cx| {
                    println!(
                        "{}",
                        bench_report(&stats.read(cx).report(started.elapsed().as_secs_f64()))
                    );
                    cx.quit();
                });
            })
            .detach();
        }

        let mut this = Self {
            dock,
            _subs: vec![on_dock, on_chart],
            save_task: None,
        };
        if !restored {
            // Write the default layout too, so the next start restores it.
            this.schedule_save(options.layout.clone(), cx);
        }
        this
    }

    /// Writes the layout half a second after the last change.
    fn schedule_save(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let dock = self.dock.clone();
        self.save_task = Some(cx.spawn(async move |_, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(500))
                .await;
            cx.update(|cx| {
                let state = dock.read(cx).dump(cx);
                match serde_json::to_string_pretty(&state) {
                    Ok(json) => {
                        if let Some(dir) = path.parent() {
                            let _ = std::fs::create_dir_all(dir);
                        }
                        if let Err(e) = std::fs::write(&path, json) {
                            eprintln!("layout: could not save {}: {e}", path.display());
                        }
                    }
                    Err(e) => eprintln!("layout: could not encode: {e}"),
                }
            });
        }));
    }
}

fn bench_report(frames: &str) -> String {
    let exe = std::env::current_exe().ok();
    let size = exe
        .as_ref()
        .and_then(|p| std::fs::metadata(p).ok())
        .map(|m| m.len());
    let mut out = String::from("flinttrade-desk-spike bench\n");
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
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(cx.theme().background)
            .child(self.dock.clone())
    }
}

fn main() {
    let options = match parse_options() {
        Ok(o) => o,
        Err(e) if e.is_empty() => {
            print!("{USAGE}");
            return;
        }
        Err(e) => {
            eprint!("{e}\n\n{USAGE}");
            std::process::exit(2);
        }
    };
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            let window_options = WindowOptions {
                window_bounds: Some(WindowBounds::centered(None, size(px(1440.), px(900.)), cx)),
                titlebar: Some(TitlebarOptions {
                    title: Some("FlintTrade desk spike · synthetic data".into()),
                    ..Default::default()
                }),
                ..Default::default()
            };
            gpui_kit::open_window(window_options, cx, move |window, cx| {
                cx.new(|cx| Workspace::new(&options, window, cx))
            })
            .detach_and_log_err(cx);
        });
}
