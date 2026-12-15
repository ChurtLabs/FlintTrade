//! FlintTrade's native desk, in Demo.
//!
//! One window with a top bar over a dock: a candlestick chart, the option
//! chain and a scalper's order panel. The market is made up and orders are
//! simulated in memory. Nothing here touches a network, a broker or
//! FlintTrade's order path; there is no way to switch to Practice or Live.
//! See README.md.

mod demo;
mod feed;
mod look;
mod market;
mod options;
mod panels;
mod settings;
mod stats;
mod top_bar;
mod workspace;

use flinttrade_view::words::{self, desk};
use gpui_kit::*;

use crate::{demo::MODE, options::OptionsError, workspace::Workspace};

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
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            let window_options = WindowOptions {
                window_bounds: Some(WindowBounds::centered(None, size(px(1440.), px(900.)), cx)),
                titlebar: Some(TitlebarOptions {
                    title: Some(format!("{} · {}", desk::APP_NAME, words::mode(MODE)).into()),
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
