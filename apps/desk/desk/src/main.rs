//! FlintTrade's native desk. Practice and Live both need a connected
//! broker; Live stays locked.
//!
//! One window with a top bar over up to five saved layouts of widgets (the
//! trading and tracking widgets; the utilities are listed as coming), made
//! from ready-made templates or widget by widget, a Settings window, a
//! Journal window, which reads the engine's trade journal once signed in,
//! an Automation window, which reads the engine's strategies, scheduled
//! jobs and scan alerts once signed in, an Evaluation window, which reads
//! the decision model's state, model runs and adoptions once signed in,
//! a Strategies window, which brings one in from another platform and lists
//! the saved ones, a Learn window, with lessons and trading words built in,
//! and a Studio window, which connects to the Unsloth Studio the user runs,
//! by its address and an API key made in Studio. It ships its
//! own typefaces, Barlow and Geist Mono (see `assets/fonts/FONTS.md`). The desk opens
//! with no mode: Practice is chosen from the Mode chip once the engine
//! confirms it and a broker is connected. In Practice with Upstox
//! connected the chart and the watchlists show live prices; the other
//! market widgets show an empty state, and no desk order
//! is sent; there is no way to switch to Live. When the workspace has a PIN, the desk opens behind
//! a lock screen that checks FlintTrade's own PIN. Closing the window keeps
//! the desk running in the tray, and quitting asks first. See README.md.

mod account_changes;
mod ai_orders;
mod app;
mod ask_model;
mod automation_form;
mod automation_notices;
mod automation_view;
mod automation_window;
mod awake;
mod basket;
mod behind_lock;
mod charges;
mod chart_screen;
mod draft_ask;
mod engine;
mod evaluation_window;
mod first_run_window;
mod fonts;
mod go_live_window;
mod gpu;
mod helper_ask;
mod hidden_amounts;
mod hotkeys;
mod instrument;
mod journal_window;
mod kept_stops_window;
mod layouts;
mod learn_window;
mod live;
mod live_orders_window;
mod lock;
mod look;
mod margins;
mod notice_panel;
mod notices;
mod nsh_look;
mod nsh_shell;
mod option_tester;
mod options;
mod order_gate;
mod overnight;
mod page;
mod panels;
mod plot_screen;
mod position_window;
mod practice;
mod practice_frame;
mod price_alerts;
mod ready_strategies;
mod safety_notices;
mod screen_host;
mod settings;
mod settings_panel;
mod settings_window;
mod shortcuts;
mod sign_in_window;
mod signals;
mod stats;
mod strategies_window;
mod strategy_editor;
mod strategy_record;
mod strategy_runner;
mod strategy_tester;
mod studio;
mod studio_window;
mod test_run;
mod top_bar;
mod train_view;
mod video;
mod watchlist;
mod widgets;
mod workspace;

// The UI-free modules live in the desk's core; they keep their paths here.
use flinttrade_desk_core::{
    analytics, calc_pad, chain_view, covered_call, depth_view, engine::launch, feed, heatmap_view,
    live_sheet, logbook, market, oi_book, oi_readings, oi_view, orders_view, overnight_gap,
    payoff_view, pin, pnl_words, pomodoro, practice_order, practice_sheet, results_moves,
    risk_limits, safety_view, scan_view, share, share_find, sound, straddle_view, strategy_view,
    surface_view, ticket_view, tray, underlying, voice, watch_view,
};
use flinttrade_store::Workspace;
use gpui_kit::*;

use crate::{app::Desk, lock::Guard, options::OptionsError};

fn main() {
    let options = match options::from_env() {
        Ok(o) => o,
        Err(OptionsError::Help) => {
            eprint!("{}", options::USAGE);
            return;
        }
        Err(e) => {
            eprint!("{e}\n\n{}", options::USAGE);
            std::process::exit(2);
        }
    };
    if options.gpu_info {
        gpu_info();
        return;
    }
    // The engine looks in the same folder (crates/host/src/reports.rs).
    flinttrade_report::crash::record_crashes(
        flinttrade_report::App::Desk,
        flinttrade_desk_core::settings::config_dir()
            .join("logs")
            .join("problem-reports"),
    );
    match logbook::init(&options.log) {
        Ok(path) => logbook::note(&format!("log: writing to {}", path.display())),
        Err(e) => eprintln!(
            "log: cannot open {} ({e}); writing to the terminal only",
            options.log.display()
        ),
    }
    // Before anything of the workspace or the desk's own folder is read.
    let workspace = options
        .workspace
        .as_ref()
        .map_or_else(Workspace::resolve, Workspace::at);
    if options.bench.is_none()
        && workspace.is_ok_and(|workspace| workspace.restore_waits())
        && let Some(program) = launch::installed()
    {
        let logs = options.log.parent().unwrap_or(std::path::Path::new("."));
        launch::finish_restore(&program, options.workspace.as_deref(), logs);
    }
    // Only reads the workspace: nothing is created or changed.
    let (guard, found) = Guard::from_found(pin::find(options.workspace.as_deref()));
    logbook::note(&found);
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            // Before the theme and the first window, so both find Barlow and
            // Geist Mono by name.
            match fonts::register(cx) {
                Ok(()) => logbook::note(&format!("fonts: registered {}", fonts::summary())),
                Err(e) => logbook::note(&format!(
                    "fonts: cannot register the bundled fonts ({e}); using the system's fonts"
                )),
            }
            // Before the component library, which asks for a family straight away.
            match fonts::register_stand_in(cx) {
                Ok(false) => {}
                Ok(true) => logbook::note(&format!(
                    "fonts: this computer has none of the usual fonts; {} stands in for one it lacks",
                    fonts::STAND_IN.family
                )),
                Err(e) => logbook::note(&format!("fonts: cannot register the stand-in font ({e})")),
            }
            gpui_kit::init(cx);
            Desk::start(options, guard, cx);
        });
}

/// `--gpu-info`: opens a hidden window, reads which adapter GPUI draws it
/// with, prints the report and exits. Writes no file.
fn gpu_info() {
    gpui_kit::application().run(|cx| {
        let window_options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(None, size(px(64.), px(64.)), cx)),
            show: false,
            focus: false,
            ..Default::default()
        };
        let opened = cx.open_window(window_options, |window, cx| {
            let found = gpu::classify(window.gpu_specs().as_ref(), cfg!(target_os = "macos"));
            #[allow(clippy::print_stdout)]
            {
                print!("{}", found.report());
            }
            cx.new(|_| Blank)
        });
        cx.spawn(async move |cx| {
            if let Err(e) = opened.await {
                eprintln!("gpu-info: cannot open a window ({e})");
            }
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
}

/// The hidden window's empty view.
struct Blank;

impl Render for Blank {
    fn render(&mut self, _: &mut Window, _: &mut Context<'_, Self>) -> impl IntoElement {
        div()
    }
}
