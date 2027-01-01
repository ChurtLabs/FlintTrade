//! What stands in every window beside the main one: its own view, until the
//! desk is locked.
//!
//! While the desk is locked the view is not drawn at all, so nothing in it
//! can be read, pressed or reached with the keyboard. It is kept, so what
//! was typed in it is there again once the desk is unlocked in the main
//! window. A key, click, scroll or pointer move here counts against the idle
//! lock as it does in the main window.

use std::{cell::Cell, rc::Rc, time::Instant};

use flinttrade_view::words::desk;
use gpui_kit::component::{ActiveTheme as _, v_flex};
use gpui_kit::{prelude::FluentBuilder as _, *};

use crate::{app::Desk, lock::DeskLock};

/// Counts a pointer that moves or scrolls anywhere in the window against the
/// idle lock, in `last`. It listens before any view does: a screen drawn by
/// NSH covers what is under it, so a listener on the window's own element
/// never hears of a pointer over one.
pub fn pointer_counts(last: &Rc<Cell<Instant>>) -> impl IntoElement {
    let last = last.clone();
    canvas(
        |_, _, _| (),
        move |_, (), window, _| {
            let moved = last.clone();
            window.on_mouse_event(move |_: &MouseMoveEvent, phase, _, _| {
                if phase == DispatchPhase::Capture {
                    moved.set(Instant::now());
                }
            });
            window.on_mouse_event(move |_: &ScrollEvent, phase, _, _| {
                if phase == DispatchPhase::Capture {
                    last.set(Instant::now());
                }
            });
        },
    )
    .absolute()
    .size_0()
}

/// A window's view, hidden while the desk is locked.
pub struct BehindLock {
    desk_lock: Entity<DeskLock>,
    last_input: Rc<Cell<Instant>>,
    view: AnyView,
    _lock: Subscription,
}

impl BehindLock {
    /// `view`, hidden whenever `desk` is locked.
    pub fn new(desk: &Entity<Desk>, view: impl Into<AnyView>, cx: &mut App) -> Entity<Self> {
        let d = desk.read(cx);
        let (desk_lock, last_input) = (d.desk_lock.clone(), d.last_input.clone());
        let view = view.into();
        cx.new(|cx| Self {
            _lock: cx.observe(&desk_lock, |_, _, cx| cx.notify()),
            desk_lock,
            last_input,
            view,
        })
    }
}

impl Render for BehindLock {
    fn render(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let locked = self.desk_lock.read(cx).is_locked();
        let input = || {
            let last = self.last_input.clone();
            move || last.set(Instant::now())
        };
        let (key, click) = (input(), input());
        let theme = cx.theme();
        div()
            .id("behind-lock")
            .size_full()
            .bg(theme.background)
            // The capture phase sees keys and clicks before the view does.
            .capture_key_down(move |_, _, _| key())
            .capture_any_mouse_down(move |_, _, _| click())
            .child(pointer_counts(&self.last_input))
            .when(!locked, |this| this.child(self.view.clone()))
            .when(locked, |this| {
                this.child(
                    v_flex()
                        .size_full()
                        .items_center()
                        .justify_center()
                        .gap_2()
                        .p_6()
                        .child(
                            div()
                                .text_lg()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.foreground)
                                .child(desk::LOCKED_TITLE),
                        )
                        .child(
                            div()
                                .text_sm()
                                .text_center()
                                .text_color(theme.muted_foreground)
                                .child(desk::LOCKED_ELSEWHERE),
                        ),
                )
            })
    }
}
