//! The Practice frame: while the desk is in Practice, every window is
//! framed in the Practice colour, with a band across its top that says
//! Practice, and the top bar is tinted in it
//! ([`flinttrade_view::theme::practice_look`]), so a Practice window is
//! never taken for Live. With no mode in effect, and in Live, a window keeps
//! the theme's own look.

use flinttrade_core::codes::Mode;
use flinttrade_ui::colour;
use flinttrade_view::theme::{PracticeLook, ThemeId, mode_look};
use flinttrade_view::words::practice as w;
use gpui_kit::*;

use crate::practice::PracticeDesk;

/// The width of the frame, in pixels.
pub const FRAME_WIDTH: f32 = 3.0;

/// The mode in effect, or `None`.
pub fn mode(cx: &App) -> Option<Mode> {
    PracticeDesk::global(cx).and_then(|p| p.read(cx).mode())
}

/// The look a window takes now: the Practice look while the desk is in
/// Practice, else none.
#[must_use]
pub fn current(theme: ThemeId, cx: &App) -> Option<PracticeLook> {
    mode_look(mode(cx), theme)
}

/// `content` in the Practice frame when `look` is given, else as it is.
#[must_use]
pub fn frame(content: AnyElement, look: Option<PracticeLook>) -> AnyElement {
    let Some(look) = look else {
        return content;
    };
    div()
        .id("practice-frame")
        .size_full()
        .flex()
        .flex_col()
        .border(px(FRAME_WIDTH))
        .border_color(colour::hsla(look.frame))
        .child(
            div()
                .id("practice-band")
                .flex_none()
                .w_full()
                .px_3()
                .py_0p5()
                .bg(colour::hsla(look.band))
                .text_color(colour::hsla(look.band_ink))
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .child(w::FRAME_BAND),
        )
        .child(div().flex_1().min_h_0().size_full().child(content))
        .into_any_element()
}

/// Repaints `cx`'s view whenever the desk's mode changes, so its frame
/// follows. `None` before the desk runs.
pub fn follow<V: 'static>(cx: &mut Context<'_, V>) -> Option<Subscription> {
    let practice = PracticeDesk::global(cx)?;
    Some(cx.observe(&practice, |_, _, cx| cx.notify()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use flinttrade_view::theme::practice_look;

    #[::core::prelude::v1::test]
    fn every_window_takes_the_frame() {
        // Each window's root goes through the frame and follows the mode.
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        for file in [
            "workspace.rs",
            "settings_window.rs",
            "journal_window.rs",
            "learn_window.rs",
            "automation_window.rs",
            "evaluation_window.rs",
            "strategies_window.rs",
            "studio_window.rs",
            "first_run_window.rs",
        ] {
            let text = std::fs::read_to_string(src.join(file)).expect("source");
            assert_eq!(
                text.matches("practice_frame::frame(").count(),
                1,
                "{file} frames its root once"
            );
            assert!(
                text.contains("practice_frame::follow(cx)"),
                "{file} follows"
            );
        }
        // The top bar takes the tint.
        let bar = std::fs::read_to_string(src.join("top_bar.rs")).expect("source");
        assert!(bar.contains("bar_tint"));
        // NSH's shell draws the frame and the band itself,
        // in the same words and colours, and the lock screen keeps this one.
        let workspace = std::fs::read_to_string(src.join("workspace.rs")).expect("source");
        assert!(workspace.contains("band: practice.map(|_| practice_words::FRAME_BAND"));
        assert!(workspace.contains("matches!(self.shell, Shell::Nsh(_)) && !locked"));
        let look = std::fs::read_to_string(src.join("nsh_look.rs")).expect("source");
        for token in [
            "PRACTICE_FRAME_TOKEN",
            "look.frame",
            "look.band",
            "look.band_ink",
        ] {
            assert!(look.contains(token), "{token}");
        }
    }

    #[::core::prelude::v1::test]
    fn the_band_says_practice_plainly() {
        assert!(w::FRAME_BAND.starts_with("Practice."));
        assert!(w::FRAME_BAND.contains("Nothing reaches a broker"));
        assert!(!w::FRAME_BAND.contains('!'));
        const { assert!(FRAME_WIDTH >= 2.0) };
        assert_ne!(
            practice_look(ThemeId::Light).frame,
            practice_look(ThemeId::Dark).frame
        );
    }
}
