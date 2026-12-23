//! FlintTrade's desk on every platform NSH draws on: iOS, Android, macOS,
//! Windows, Linux, GPUI, the terminal and the web.
//!
//! The full desk (`apps/desk/desk`) runs on GPUI with the engine in the same
//! process. This crate shows the same shell and the same screens with nothing
//! native around them: the shell draws its own top bar, menus, layout tabs and
//! template picker, and [`App`] answers what it says.
//!
//! It holds no engine, no keys and no prices. Every widget says so, and
//! nothing here can place an order. A link to an engine goes where
//! `Desk::screen` is called.

mod desk;
mod widgets;

pub use desk::Desk;
pub use widgets::{TEMPLATES, Template, Tree, WIDGETS, Widget};

use std::cell::RefCell;
use std::rc::Rc;

use flinttrade_screens::chrome::{CHOICE_POST, Picked};
use flinttrade_screens::link::answer_here;
use flinttrade_screens::look;
use flinttrade_screens::shell::{
    self, ADD_LAYOUT_POST, LAYOUT_POST, LayoutChanged, REMOVED_POST, Removed, SWITCH_POST, Switch,
};
use flinttrade_view::theme::practice_look;
use nsh_base::Theme;
use nsh_core::JsonValue;
use nsh_core::element::AdaptiveColor;
use nsh_core::element::desktop::window as app_window;
use nsh_core::prelude::*;

use desk::Change;

/// The typefaces the desk is set in, the same files the full desk embeds:
/// Barlow for words, Geist Mono for figures.
const FONTS: [&[u8]; 7] = [
    include_bytes!("../../desk/assets/fonts/Barlow-Regular.ttf"),
    include_bytes!("../../desk/assets/fonts/Barlow-Medium.ttf"),
    include_bytes!("../../desk/assets/fonts/Barlow-SemiBold.ttf"),
    include_bytes!("../../desk/assets/fonts/Barlow-Bold.ttf"),
    include_bytes!("../../desk/assets/fonts/GeistMono-Regular.ttf"),
    include_bytes!("../../desk/assets/fonts/GeistMono-Medium.ttf"),
    include_bytes!("../../desk/assets/fonts/GeistMono-Bold.ttf"),
];

/// What a host that loads this crate by name finds in it.
#[native_module("flinttrade/native")]
fn native(registry: &mut Registry) {
    registry.register::<App>();
}

/// The desk: the shell in the look, in one window or filling a phone, a page
/// or a terminal.
#[component]
pub fn App() -> impl IntoElement {
    let desk = Rc::new(RefCell::new(Desk::default()));
    load_fonts();
    present(&desk.borrow(), &Change::Layout);
    answer_here({
        let desk = Rc::clone(&desk);
        move |name, data| {
            let change = heard(&mut desk.borrow_mut(), name, data);
            present(&desk.borrow(), &change);
        }
    });
    app_window().id("main").content(|| {
        view()
            .size_full()
            .bg(|| {
                nsh_base::theme()
                    .color("background")
                    .unwrap_or(AdaptiveColor::TRANSPARENT)
            })
            .child(
                view()
                    .flex_1()
                    .min_h_0()
                    .p_safe_area()
                    .child(shell::desk_shell()),
            )
    })
}

/// Loads the typefaces. A platform that can't take one draws the words in its
/// own, which the log says.
fn load_fonts() {
    spawn(async move {
        for font in FONTS {
            match register_font(font).await {
                Ok(family) => log::debug!("loaded {family}"),
                Err(problem) => log::warn!("a typeface was not loaded: {problem}"),
            }
        }
    });
}

/// Takes what the shell said to the desk, and gives back what has to be shown
/// again.
fn heard(desk: &mut Desk, name: &str, data: JsonValue) -> Change {
    /// Reads what came with a message; one that can't be read changes nothing.
    fn read<T: serde::de::DeserializeOwned>(name: &str, data: JsonValue) -> Option<T> {
        serde_json::from_value(data)
            .inspect_err(|problem| log::warn!("{name} could not be read: {problem}"))
            .ok()
    }
    match name {
        SWITCH_POST => read::<Switch>(name, data).map(|said| desk.switch(said.index)),
        ADD_LAYOUT_POST => Some(desk.add_layout()),
        LAYOUT_POST => read::<LayoutChanged>(name, data).map(|said| desk.keep(said)),
        REMOVED_POST => read::<Removed>(name, data).map(|said| desk.remove(&said.panel)),
        CHOICE_POST => read::<Picked>(name, data).map(|said| desk.choose(&said)),
        _ => None,
    }
    .unwrap_or(Change::Nothing)
}

/// Shows `change` on the screen.
fn present(desk: &Desk, change: &Change) {
    match change {
        Change::Nothing => {}
        Change::Look => {
            wear(desk);
            shell::show(desk.state());
        }
        Change::Layout => {
            wear(desk);
            shell::show(desk.state());
            for key in desk.keys() {
                shell::show_screen(key.clone(), Some(desk.screen(&key)));
            }
            if let Some(layout) = desk.shown() {
                shell::show_layout(&layout);
            }
        }
        Change::Panel(action, key) => {
            shell::show_screen(key.clone(), desk.holds(key).then(|| desk.screen(key)));
            shell::show(desk.state());
            if let Some(action) = action {
                shell::act_on_panel(action.clone());
            }
        }
    }
}

/// Puts the desk's theme on: its colours, corners and faces.
fn wear(desk: &Desk) {
    let practice = practice_look(desk.theme());
    match Theme::from_json(&look::theme_file(&desk.palette(), Some(&practice))) {
        Ok(theme) => set_tokens(theme),
        Err(problem) => log::warn!("the theme could not be read: {problem}"),
    }
    set_color_scheme(if desk.theme().is_dark() {
        nsh_core::platform::Appearance::Dark
    } else {
        nsh_core::platform::Appearance::Light
    });
}
