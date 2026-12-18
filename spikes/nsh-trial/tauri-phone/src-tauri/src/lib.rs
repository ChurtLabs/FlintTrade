//! The Tauri 2 shell around the positions screen. The screen itself is the
//! Dioxus web app in `../ui`; the shell only opens it in the system web view.

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .run(tauri::generate_context!())
        .expect("the positions screen could not start");
}
