//! The pomodoro widget: focus periods and breaks counted down around a
//! ring, with start or pause, reset and skip, the session of the round and
//! the focus sessions done, and its lengths and switches in a settings
//! section. When a period ends it plays the desk's timer sound, unless
//! sounds are off. The rules are [`crate::pomodoro`]'s; this only draws and
//! keeps the clock. Its settings are saved with the layout.

use std::time::{Duration, Instant};

use flinttrade_ui::{colour::hsla, widgets::numbers_family};
use flinttrade_view::{theme::LinkColour, words::desk};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    h_flex,
    switch::Switch,
    v_flex,
};
use gpui_kit::{prelude::FluentBuilder as _, *};
use serde_json::Value;

use super::WidgetHandles;
use crate::{
    app::Desk,
    pomodoro::{Field, Phase, Settings, Timer, clock},
    sound::Cue,
};

/// The name the layout knows this panel by.
pub const NAME: &str = "Pomodoro";

/// How often the face is redrawn while the timer runs.
const BEAT: Duration = Duration::from_millis(250);
/// The ring's box, in pixels.
const RING: f32 = 200.;
/// The ring's line.
const RING_LINE: f32 = 8.;

/// The pomodoro panel.
pub struct PomodoroPanel {
    h: WidgetHandles,
    timer: Timer,
    /// The steady clock the timer follows.
    origin: Instant,
    show_settings: bool,
    beat: Option<Task<()>>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl PomodoroPanel {
    /// A pomodoro widget restored from `saved`, or a new one.
    pub fn new(h: &WidgetHandles, saved: Option<&Value>, cx: &mut Context<'_, Self>) -> Self {
        let on_look = cx.observe(&h.appearance, |_, _, cx| cx.notify());
        Self {
            h: h.clone(),
            timer: Timer::new(Settings::from_value(saved)),
            origin: Instant::now(),
            show_settings: false,
            beat: None,
            focus: cx.focus_handle(),
            _subs: vec![on_look],
        }
    }

    fn now(&self) -> u64 {
        u64::try_from(self.origin.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    /// Keeps the beat going while the timer runs, and stops it when not.
    fn keep_beat(&mut self, cx: &mut Context<'_, Self>) {
        if !self.timer.running() {
            self.beat = None;
            return;
        }
        if self.beat.is_some() {
            return;
        }
        self.beat = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(BEAT).await;
                let Ok(()) = this.update(cx, |p, cx| p.tick(cx)) else {
                    break;
                };
            }
        }));
    }

    fn tick(&mut self, cx: &mut Context<'_, Self>) {
        if self.timer.tick(self.now()) {
            // The bell at the end of a period; Desk::play keeps quiet when
            // sounds are off.
            Desk::global(cx).read(cx).play(Cue::Timer);
        }
        self.keep_beat(cx);
        cx.notify();
    }

    fn toggle(&mut self, cx: &mut Context<'_, Self>) {
        let now = self.now();
        if self.timer.running() {
            self.timer.pause(now);
        } else {
            self.timer.start(now);
        }
        self.keep_beat(cx);
        cx.notify();
    }

    fn act(&mut self, f: impl FnOnce(&mut Timer, u64), cx: &mut Context<'_, Self>) {
        let now = self.now();
        f(&mut self.timer, now);
        self.keep_beat(cx);
        cx.notify();
    }

    fn set(&mut self, settings: Settings, cx: &mut Context<'_, Self>) {
        if settings != self.timer.settings {
            self.timer.set_settings(settings);
            self.h.save.update(cx, |_, cx| cx.notify());
            cx.notify();
        }
    }

    fn step(&mut self, field: Field, by: i64, cx: &mut Context<'_, Self>) {
        let now = i64::from(self.timer.settings.get(field));
        if let Ok(next) = u32::try_from(now + by)
            && let Some(settings) = self.timer.settings.with(field, next)
        {
            self.set(settings, cx);
        }
    }

    /// The phase's colour: up for focus, the link colours' purple and blue
    /// for the breaks.
    fn ink(&self, phase: Phase, cx: &App) -> Hsla {
        let look = *self.h.appearance.read(cx);
        let palette = look.palette();
        match phase {
            Phase::Focus => look.chart_colours().up,
            Phase::ShortBreak => hsla(palette.link(LinkColour::Purple)),
            Phase::LongBreak => hsla(palette.link(LinkColour::Blue)),
        }
    }

    fn ring(&self, share: f32, ink: Hsla, cx: &App) -> impl IntoElement {
        let track = cx.theme().border;
        canvas(
            |bounds, _, _| bounds,
            move |_, bounds, window, _| {
                let centre = bounds.center();
                let radius = f32::from(bounds.size.width.min(bounds.size.height)) / 2. - RING_LINE;
                if radius <= 0. {
                    return;
                }
                let arc = |from: f32, to: f32| {
                    let mut path = PathBuilder::stroke(px(RING_LINE));
                    let steps = 96;
                    for i in 0..=steps {
                        #[allow(clippy::cast_precision_loss)]
                        let t = from + (to - from) * i as f32 / steps as f32;
                        // From twelve o'clock, clockwise.
                        let angle = std::f32::consts::TAU * t - std::f32::consts::FRAC_PI_2;
                        let p = point(
                            centre.x + px(radius * angle.cos()),
                            centre.y + px(radius * angle.sin()),
                        );
                        if i == 0 {
                            path.move_to(p);
                        } else {
                            path.line_to(p);
                        }
                    }
                    path.build().ok()
                };
                if let Some(path) = arc(0., 1.) {
                    window.paint_path(path, track);
                }
                if share > 0.
                    && let Some(path) = arc(1. - share, 1.)
                {
                    window.paint_path(path, ink);
                }
            },
        )
        .size(px(RING))
    }

    fn settings_section(&self, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let numbers = numbers_family(cx);
        let s = self.timer.settings;
        let rows = Field::ALL.into_iter().enumerate().map(|(i, field)| {
            let (least, most) = field.bounds();
            let value = s.get(field);
            h_flex()
                .gap_2()
                .items_center()
                .child(div().flex_1().text_xs().child(field.name()))
                .child(
                    Button::new(("less", i))
                        .xsmall()
                        .ghost()
                        .icon(IconName::Minus)
                        .disabled(value <= least)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.step(field, -1, cx);
                        })),
                )
                .child(
                    div()
                        .w(px(36.))
                        .text_right()
                        .text_sm()
                        .font_family(numbers.clone())
                        .child(value.to_string()),
                )
                .child(
                    Button::new(("more", i))
                        .xsmall()
                        .ghost()
                        .icon(IconName::Plus)
                        .disabled(value >= most)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.step(field, 1, cx);
                        })),
                )
        });
        let switch = |id: &'static str, label: &'static str, on: bool, breaks: bool| {
            let this = cx.entity().downgrade();
            Switch::new(id)
                .small()
                .label(label)
                .checked(on)
                .on_click(move |on, _, cx| {
                    let on = *on;
                    let _ = this.update(cx, |p, cx| {
                        let mut s = p.timer.settings;
                        if breaks {
                            s.auto_breaks = on;
                        } else {
                            s.auto_focus = on;
                        }
                        p.set(s, cx);
                    });
                })
        };
        v_flex()
            .w_full()
            .max_w(px(320.))
            .gap_1p5()
            .p_3()
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .children(rows)
            .child(switch(
                "auto-breaks",
                desk::AUTO_START_BREAKS,
                s.auto_breaks,
                true,
            ))
            .child(switch(
                "auto-focus",
                desk::AUTO_START_FOCUS,
                s.auto_focus,
                false,
            ))
            .child(
                Button::new("usual-times")
                    .xsmall()
                    .ghost()
                    .label(desk::USUAL_TIMES)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.set(Settings::default(), cx);
                    })),
            )
    }
}

impl EventEmitter<PanelEvent> for PomodoroPanel {}
impl Focusable for PomodoroPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl BasePanel for PomodoroPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        let settings = serde_json::to_value(self.timer.settings).unwrap_or(Value::Null);
        state.info = PanelInfo::panel(super::with_link(settings, LinkColour::Unlinked));
        state
    }
}
impl Panel for PomodoroPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(
            desk::WIDGET_POMODORO,
            LinkColour::Unlinked,
            &self.h.appearance,
            cx,
        )
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::WIDGET_POMODORO.into())
    }
}

impl Render for PomodoroPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let numbers = numbers_family(cx);
        let now = self.now();
        let t = self.timer;
        let ink = self.ink(t.phase, cx);
        let tabs = h_flex()
            .id("pomodoro-phases")
            .flex_1()
            .min_w_0()
            .overflow_x_scroll()
            .gap_1()
            .children(Phase::ALL.into_iter().enumerate().map(|(i, phase)| {
                let chosen = phase == t.phase;
                Button::new(("phase", i))
                    .small()
                    .when(chosen, |b| b.primary())
                    .when(!chosen, |b| b.ghost())
                    .label(phase.name())
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.act(|t, _| t.pick(phase), cx);
                    }))
            }));
        let head = h_flex()
            .flex_none()
            .px_2()
            .py_1()
            .gap_2()
            .items_center()
            .border_b_1()
            .border_color(theme.border)
            .child(tabs)
            .child(div().flex_1())
            .child(
                Button::new("timer-settings")
                    .xsmall()
                    .ghost()
                    .icon(IconName::Settings)
                    .tooltip(desk::TIMER_SETTINGS)
                    .selected(self.show_settings)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.show_settings = !this.show_settings;
                        cx.notify();
                    })),
            );
        let readout = v_flex()
            .items_center()
            .gap_0p5()
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(ink)
                    .child(t.phase.name().to_uppercase()),
            )
            .child(
                div()
                    .text_3xl()
                    .font_family(numbers.clone())
                    .child(clock(t.left_seconds(now))),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(format!(
                        "{} {} {} {}",
                        desk::SESSION,
                        t.round,
                        desk::OF,
                        t.settings.rounds
                    )),
            );
        let face = div()
            .relative()
            .size(px(RING))
            .flex_none()
            .child(self.ring(t.share_left(now), ink, cx))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(readout),
            );
        let controls = h_flex()
            .gap_2()
            .child(
                Button::new("timer-reset")
                    .small()
                    .outline()
                    .icon(IconName::Square)
                    .tooltip(desk::TIMER_RESET)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.act(|t, _| t.reset(), cx);
                    })),
            )
            .child(
                Button::new("timer-start")
                    .small()
                    .primary()
                    .icon(if t.running() {
                        IconName::Pause
                    } else {
                        IconName::Play
                    })
                    .label(if t.running() {
                        desk::TIMER_PAUSE
                    } else {
                        desk::TIMER_START
                    })
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.toggle(cx))),
            )
            .child(
                Button::new("timer-skip")
                    .small()
                    .outline()
                    .icon(IconName::ChevronRight)
                    .tooltip(desk::TIMER_SKIP)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.act(Timer::skip, cx);
                    })),
            );
        v_flex()
            .size_full()
            .child(head)
            .child(
                v_flex()
                    .id("pomodoro-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .items_center()
                    .justify_center()
                    .gap_4()
                    .p_3()
                    .when(self.show_settings, |d| d.child(self.settings_section(cx)))
                    .child(face)
                    .child(controls)
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!("{}: {}", desk::SESSIONS_DONE, t.completed)),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .px_2()
                    .py_1()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(desk::POMODORO_DETAIL),
            )
    }
}
