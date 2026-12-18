//! Runs the option chain directly on the machine's native backend.

#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

#[cfg(target_os = "linux")]
use nsh_platform_linux as platform;
#[cfg(target_os = "macos")]
use nsh_platform_macos as platform;
#[cfg(target_os = "windows")]
use nsh_platform_windows as platform;

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn main() -> impl std::process::Termination {
    env_logger::init();
    platform::run_app(
        platform::AppSource::Rust(platform::Root::of::<nsh_trial_chain_rs::App>()),
        platform::AppOptions {
            title: "Option chain (NSH Rust)".to_owned(),
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            app_id: "in.flinttrade.trial.nsh-chain-rs".to_owned(),
            size: (780, 1040),
            ..Default::default()
        },
    )
}
