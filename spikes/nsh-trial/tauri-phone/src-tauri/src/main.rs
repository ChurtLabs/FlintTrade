// The desktop entry point; phones start from `lib.rs`.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    trial_phone_lib::run();
}
