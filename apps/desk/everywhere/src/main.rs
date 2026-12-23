//! The desktop program: FlintTrade's shell in NSH's own Windows, macOS or
//! Linux host. Phones, the browser and the terminal mount the same root through
//! `nsh run` and `nsh package`.
#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

#[cfg(target_os = "linux")]
use nsh_platform_linux as platform;
#[cfg(target_os = "macos")]
use nsh_platform_macos as platform;
#[cfg(target_os = "windows")]
use nsh_platform_windows as platform;

/// Opens the desk's window and runs until it closes.
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn main() -> impl std::process::Termination {
    env_logger::init();
    platform::run_app(
        platform::AppSource::Rust(platform::Root::of::<flinttrade_everywhere::App>()),
        platform::AppOptions {
            title: "FlintTrade".to_owned(),
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            app_id: "com.churtlabs.flinttrade.desk.everywhere".to_owned(),
            size: (1280, 800),
            ..Default::default()
        },
    )
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
compile_error!("Run this one with `nsh run --target ios|android|web|tui`; see README.md.");
