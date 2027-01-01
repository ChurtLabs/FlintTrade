//! The top bar, in three parts.
//!
//! - At the start: the app's mark, the Mode chip (Practice, or No mode until
//!   Practice is in effect; its menu opens Practice and shows Live locked,
//!   see [`crate::practice`]), and the IST clock with a lamp that is green
//!   while prices are live and says in words when they are not. A press on
//!   the clock lists the Live lock, the market, the feed and the PIN lock.
//!   When the window is drawn without a graphics card a small warning says
//!   the chart may be slow.
//! - In the middle: the layouts, a tab each
//!   ([`crate::workspace::Workspace::layout_tabs`]).
//! - At the end: the Notices button (the bell) with how many are unread, the
//!   basket with how many legs it holds, the day's profit or loss, the Kill
//!   switch (red and in words while it is on), the Tools menu (the desk's
//!   other windows, Settings, the price ticker, Lock and Quit), the Widgets
//!   menu, the profile menu (the name with the mode and Live lock, Theme and
//!   Size tiles, the sound switch, Profile, Settings, Lock and Quit) and
//!   full screen.

use std::{sync::Arc, time::Duration};

use flinttrade_core::codes::Mode;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::session::{Calendar, Instrument, Venue, is_market_open};
use flinttrade_screens::{icons::Glyph, look::size};
use flinttrade_ui::{colour, widgets::numbers_family};
use flinttrade_view::{
    en_in,
    model::{Feed, TopBar},
    theme::{DayResult, Palette, Rgba, TextSize, ThemeId, palette},
    words::{
        self, automation, desk, evaluation, go_live as live_words, journal, kept_stops, learn,
        live_orders, practice as practice_words, settings as w, strategies, studio, system,
    },
};
use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Selectable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonCustomVariant, ButtonVariants as _},
    h_flex,
    menu::{DropdownMenu as _, PopupMenuItem},
    popover::{Popover, PopoverState},
    switch::Switch,
    tooltip::Tooltip,
    v_flex,
};
use gpui_kit::{prelude::FluentBuilder as _, *};

use crate::{
    app::Desk,
    hidden_amounts,
    live::prices::LivePrices,
    live_sheet,
    look::Appearance,
    notices::{self, Event, Tone},
    order_gate,
    practice::{PracticeDesk, ScreenPick},
    safety_view,
    settings::Look,
    settings_panel::{self, Section},
    settings_window::avatar,
    shortcuts::{
        LockDesk, OpenAutomation, OpenEvaluation, OpenJournal, OpenLearn, OpenSettings,
        OpenStrategies, OpenStudio, QuitDesk, StopNewOrders, ToggleAmounts, ToggleNotices,
    },
    sign_in_window::can_sign_in,
    widgets::WidgetKind,
    workspace::Workspace,
};

/// The list the profile menu shows under its tiles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfileList {
    /// The colour themes.
    Theme,
    /// The text sizes.
    Size,
}

/// The list shown after a tile is clicked: its own list, or none when that
/// list was already showing.
#[must_use]
pub fn toggle_list(open: Option<ProfileList>, clicked: ProfileList) -> Option<ProfileList> {
    if open == Some(clicked) {
        None
    } else {
        Some(clicked)
    }
}

// The Live lock and the clock hold no GPUI; they live in the desk's core.
pub use flinttrade_desk_core::{LIVE_OPEN, clock::now};

/// Whether NSE futures and options trade at `at`.
fn market_open(at: IstDateTime) -> bool {
    is_market_open(&Calendar::default(), Venue::Nfo, at, &Instrument::SEGMENT)
}

/// The top bar's words at `at` with the desk in `mode` (Practice, or `None`
/// while no mode is in effect): Live locked, no prices, and whether NSE
/// futures and options are open then. In Practice the chip's tooltip says what the desk does there.
#[cfg(test)]
#[must_use]
pub fn model(mode: Option<Mode>, at: IstDateTime) -> TopBar {
    model_with(mode, at, &LivePrices::default())
}

/// [`model`] with the live prices' state: whether prices are live, stale,
/// the last ones kept after the close, or not there at all.
#[must_use]
pub fn model_with(mode: Option<Mode>, at: IstDateTime, live: &LivePrices) -> TopBar {
    let open = market_open(at);
    let feed: Feed = live.feed_word(at, open);
    let mut bar = TopBar::new(mode, LIVE_OPEN, open, feed, at);
    if mode == Some(Mode::Practice) {
        practice_words::CHIP_DETAIL.clone_into(&mut bar.mode_detail);
    }
    bar
}

/// The Mode chip's menu: Practice (open only when the engine has confirmed
/// a Practice session with a broker connected), and Live, which opens its
/// own window and stays locked while [`LIVE_OPEN`] is false.
fn mode_menu(
    menu: gpui_kit::component::menu::PopupMenu,
    practice: &Entity<PracticeDesk>,
    desk: &Entity<Desk>,
    cx: &App,
) -> gpui_kit::component::menu::PopupMenu {
    let p = practice.read(cx);
    let in_practice = p.in_practice();
    let check = p.check(crate::engine::now_ist(), cx);
    let pick = |mode: Mode| {
        let practice = practice.clone();
        move |click: &ClickEvent, window: &mut Window, cx: &mut App| {
            let pick = ScreenPick::clicked(click);
            let result = practice.update(cx, |p, cx| p.choose(mode, pick, cx));
            if let Err(why) = result {
                notices::announce(
                    &Event::new(
                        flinttrade_store::notices::Category::Safety,
                        Tone::Warning,
                        practice_words::NOT_CHOSEN,
                        why.words(),
                    ),
                    Some(window),
                    cx,
                );
            }
        }
    };
    let mut menu = menu.label(practice_words::MODE_MENU).item(
        PopupMenuItem::new(words::mode(Mode::Practice))
            .checked(in_practice)
            .disabled(p.stepping() || (check.is_err() && !in_practice && !p.in_live()))
            .on_click(pick(Mode::Practice)),
    );
    // From Practice, or with no mode in effect yet: the session is
    // confirmed and a broker is connected.
    let may_ask = check.is_ok() && !p.in_live() && !p.stepping();
    if let Err(why) = check
        && !p.in_live()
    {
        menu = menu.label(why.words());
    }
    if LIVE_OPEN {
        let desk = desk.clone();
        return menu.separator().item(
            PopupMenuItem::new(live_words::MENU_ITEM)
                .checked(p.in_live())
                .disabled(!may_ask)
                .on_click(move |_, _, cx| desk.update(cx, Desk::open_go_live)),
        );
    }
    menu.separator()
        .item(PopupMenuItem::new(practice_words::LIVE_LOCKED_ITEM).disabled(true))
        .label(practice_words::LIVE_LOCKED_DETAIL)
}

/// The kill switch's menu: its two buttons, or turning it off. An engine
/// that shares its switch closes positions and asks for the PIN, in
/// Settings, to turn it off; the desk's own switch does neither.
fn kill_menu(
    menu: gpui_kit::component::menu::PopupMenu,
    on: bool,
    app: &Entity<Desk>,
    cx: &App,
) -> gpui_kit::component::menu::PopupMenu {
    let d = app.read(cx);
    let page = d.practice.read(cx).kill_switch();
    let shared = page.is_some();
    let mut menu = menu.label(safety_view::switch_short(d.account.read(cx), page));
    if !on {
        menu = menu.item(
            PopupMenuItem::new(desk::KILL_STOP)
                .action(Box::new(StopNewOrders))
                .on_click(|_, window, cx| order_gate::stop_orders(false, Some(window), cx)),
        );
    }
    if shared {
        menu = menu.item(
            PopupMenuItem::new(desk::KILL_CLOSE)
                .on_click(|_, window, cx| order_gate::stop_orders(true, Some(window), cx)),
        );
        menu = menu.label(if d.practice.read(cx).in_live() {
            desk::KILL_CLOSE_LIVE
        } else {
            desk::KILL_CLOSE_PRACTICE
        });
    }
    if on {
        let app = app.clone();
        menu = menu
            .separator()
            .item(
                PopupMenuItem::new(desk::TURN_OFF).on_click(move |_, window, cx| {
                    if shared {
                        app.update(cx, |d, cx| d.open_settings_at(Section::Risk, cx));
                    } else {
                        order_gate::take_orders(Some(window), cx);
                    }
                }),
            );
    }
    menu
}

/// One of the desk's own icons, for a GPUI Kit button or menu.
pub fn glyph(glyph: Glyph) -> Icon {
    Icon::empty().data(glyph.markup().as_bytes())
}

/// The look of a pill on the bar: `ground` at rest and `over` under the
/// pointer.
fn pill_look(ground: Rgba, over: Rgba, ink: Rgba, cx: &App) -> ButtonCustomVariant {
    ButtonCustomVariant::new(cx)
        .color(colour::hsla(ground))
        .foreground(colour::hsla(ink))
        .hover(colour::hsla(over))
        .active(colour::hsla(over))
        .shadow(false)
}

/// The look of a button that stays quiet until the pointer is over it.
pub fn quiet_button(palette: &Palette, cx: &App) -> ButtonCustomVariant {
    pill_look(palette.tab_idle, palette.tab_hover, palette.ink_2, cx)
}

/// A pill on the bar, to be given its words.
pub fn bar_pill(id: &'static str, look: &Appearance, cx: &App) -> Button {
    let palette = look.palette();
    let height = size::BAR_PILL * look.text_scale();
    Button::new(id)
        .custom(pill_look(palette.pill, palette.pill_hover, palette.ink, cx))
        .small()
        .rounded(px(height / 2.))
        .flex_none()
        .h(px(height))
        .px_3()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
}

/// A round button on the bar with an icon alone.
fn bar_round(id: &'static str, icon: Glyph, look: &Appearance, cx: &App) -> Button {
    let side = px(size::BAR_PILL * look.text_scale());
    bar_pill(id, look, cx).icon(glyph(icon)).px_0().w(side)
}

/// A small count on the corner of a round button.
fn count_mark(count: SharedString, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .absolute()
        .top(px(-3.))
        .right(px(-3.))
        .min_w(px(15.))
        .px(px(3.))
        .rounded_full()
        .bg(theme.primary)
        .text_color(theme.primary_foreground)
        .text_center()
        .text_size(rems(0.625))
        .font_weight(FontWeight::BOLD)
        .child(count)
}

/// The app's mark, in the bar's ink with its green flint.
fn mark(ink: Rgba) -> Arc<Image> {
    let ink = ink.hex();
    let ink = ink.get(..7).unwrap_or("#ffffff");
    let svg = format!(
        concat!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32">"##,
            r##"<g fill="{ink}"><rect x="3" y="3" width="5" height="26" rx="1"/>"##,
            r##"<rect x="3" y="3" width="20" height="5" rx="1"/>"##,
            r##"<rect x="3" y="13" width="14" height="5" rx="1"/></g>"##,
            r##"<polygon points="24,1 29,6 24,11 21,7 24,5 21,3" fill="#22c55e"/>"##,
            r##"<polygon points="25,0 28,3 26,3 24,1" fill="#4ade80" opacity=".75"/></svg>"##
        ),
        ink = ink
    );
    Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into_bytes()))
}

/// Figures in digits of one width, so the clock and the P&L hold still.
fn figures(cx: &App) -> Div {
    div()
        .font_family(numbers_family(cx))
        .font_features(FontFeatures::new(
            FontFeatureTag::new(*b"tnum").map(|tag| (tag, 1)),
        ))
}

/// The top bar.
pub struct TopBarView {
    desk: Entity<Desk>,
    /// The window it stands in, for the layouts and the widgets.
    workspace: WeakEntity<Workspace>,
    /// The app's mark, and the ink it was drawn in.
    mark: (Rgba, Arc<Image>),
    /// The list the profile menu shows, if any.
    profile_list: Option<ProfileList>,
    _clock: Task<()>,
    _subs: Vec<Subscription>,
}

impl TopBarView {
    /// A top bar that repaints every second for the clock.
    pub fn new(
        desk: Entity<Desk>,
        workspace: &Entity<Workspace>,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let clock = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(1000))
                    .await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        });
        let desk_lock = desk.read(cx).desk_lock.clone();
        let on_lock = cx.observe(&desk_lock, |_, _, cx| cx.notify());
        let on_desk = cx.observe(&desk, |_, _, cx| cx.notify());
        let log = desk.read(cx).notices.clone();
        let on_notices = cx.observe(&log, |_, _, cx| cx.notify());
        let practice = desk.read(cx).practice.clone();
        let on_practice = cx.observe(&practice, |_, _, cx| cx.notify());
        let account = desk.read(cx).account.clone();
        let on_account = cx.observe(&account, |_, _, cx| cx.notify());
        let basket = desk.read(cx).basket.clone();
        let on_basket = cx.observe(&basket, |_, _, cx| cx.notify());
        let live_orders = desk.read(cx).live_orders.clone();
        let on_live_orders = cx.observe(&live_orders, |_, _, cx| cx.notify());
        let on_layouts = cx.observe(workspace, |_, _, cx| cx.notify());
        let ink = desk.read(cx).appearance.read(cx).palette().ink;
        Self {
            desk,
            workspace: workspace.downgrade(),
            mark: (ink, mark(ink)),
            profile_list: None,
            _clock: clock,
            _subs: vec![
                on_live_orders,
                on_lock,
                on_desk,
                on_notices,
                on_practice,
                on_account,
                on_basket,
                on_layouts,
            ],
        }
    }
}

impl Render for TopBarView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let tabs = self
            .workspace
            .update(cx, |w, cx| (w.layout_tabs(cx), w.widgets_menu(cx)))
            .ok();
        let (tabs, widgets) = tabs.map_or((None, None), |(t, w)| (Some(t), Some(w)));
        let d = self.desk.read(cx);
        let appearance = *d.appearance.read(cx);
        let palette = appearance.palette();
        if self.mark.0 != palette.ink {
            self.mark = (palette.ink, mark(palette.ink));
        }
        let practice_look = crate::practice_frame::current(appearance.look.theme, cx);

        h_flex()
            .id("top-bar")
            .flex_none()
            .w_full()
            .h(px(size::TOP_BAR * appearance.text_scale()))
            .px_4()
            .gap_2()
            .items_center()
            // In Practice the bar takes a wash of the Practice colour over
            // the page behind it, which otherwise shows through.
            .when_some(practice_look, |this, look| {
                this.bg(colour::hsla(look.bar_tint))
            })
            .child(self.start(&appearance, cx))
            .child(div().min_w_0().children(tabs))
            .child(self.end(&appearance, widgets, cx))
    }
}

impl TopBarView {
    /// The start of the bar: the mark, the mode, and the clock with whether
    /// prices are live.
    fn start(&self, look: &Appearance, cx: &App) -> impl IntoElement {
        let d = self.desk.read(cx);
        let palette = look.palette();
        let scale = look.text_scale();
        let practice = d.practice.clone();
        let live = &d.market.read(cx).live;
        let at = now();
        let bar = model_with(practice.read(cx).mode(), at, live);
        let feed = live.feed_word(at, market_open(at));
        let slow_gpu = d.gpu.as_ref().is_some_and(crate::gpu::GpuCheck::is_slow);
        let has_pin = d.desk_lock.read(cx).has_pin();
        let warn = palette.ink_warn;
        let lamp = match feed {
            Feed::Live => palette.up,
            Feed::Stale | Feed::NotConnected => warn,
            Feed::Closed => palette.ink_3,
        };
        let height = px(24. * scale);
        let engine = d.engine.read(cx);
        let signed_out = engine.need().is_none() && can_sign_in(engine.state());
        let desk = self.desk.clone();
        let mode_desk = desk.clone();
        let status = [
            bar.live_lock,
            bar.market,
            bar.feed.clone(),
            if has_pin {
                desk::LOCK_DETAIL.to_owned()
            } else {
                desk::NOT_PIN_LOCKED.to_owned()
            },
        ];
        h_flex()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .gap_2()
            .items_center()
            .child(
                img(self.mark.1.clone())
                    .id("app-mark")
                    .role(Role::Image)
                    .aria_label(desk::APP_NAME)
                    .flex_none()
                    .mr_1()
                    .size(px(24. * scale)),
            )
            .child(
                Button::new("mode-chip")
                    .custom(pill_look(
                        Rgba { a: 0x24, ..warn },
                        Rgba { a: 0x3d, ..warn },
                        warn,
                        cx,
                    ))
                    .label(bar.mode)
                    .xsmall()
                    .rounded(height / 2.)
                    .h(height)
                    .px_2p5()
                    .font_weight(FontWeight::SEMIBOLD)
                    .tooltip(bar.mode_detail)
                    .dropdown_menu(move |menu, _, cx| mode_menu(menu, &practice, &mode_desk, cx)),
            )
            // The PIN alone opens the desk; the engine wants the password.
            .when(signed_out, |this| {
                this.child(
                    Button::new("sign-in")
                        .primary()
                        .label(system::SIGN_IN)
                        .xsmall()
                        .rounded(height / 2.)
                        .h(height)
                        .px_2p5()
                        .font_weight(FontWeight::SEMIBOLD)
                        .tooltip(system::SIGN_IN_WHY)
                        .on_click(move |_, _, cx| desk.update(cx, Desk::open_sign_in)),
                )
            })
            .child(
                Button::new("desk-status")
                    .custom(pill_look(
                        palette.tab_idle,
                        palette.tab_hover,
                        palette.ink_2,
                        cx,
                    ))
                    .xsmall()
                    .rounded(height / 2.)
                    .h(height)
                    .px_2p5()
                    .accessibility_label(format!("{} {}", bar.clock, status.join(". ")))
                    .child(
                        h_flex()
                            .gap_1p5()
                            .items_center()
                            .child(
                                div()
                                    .flex_none()
                                    .size(px(6.))
                                    .rounded_full()
                                    .bg(colour::hsla(lamp)),
                            )
                            .child(figures(cx).child(bar.clock))
                            .when(feed != Feed::Live, |this| this.child(bar.feed)),
                    )
                    .dropdown_menu(move |menu, _, _| {
                        status
                            .iter()
                            .fold(menu, |menu, line| menu.label(line.clone()))
                    }),
            )
            .when(slow_gpu, |this| {
                this.child(
                    div()
                        .id("no-gpu")
                        .flex_none()
                        .role(Role::Image)
                        .aria_label(desk::NO_GPU_NOTICE)
                        .text_color(colour::hsla(warn))
                        .child(glyph(Glyph::Warning).small())
                        .tooltip(|window, cx| Tooltip::new(desk::NO_GPU_DETAIL).build(window, cx)),
                )
            })
    }

    /// The end of the bar: the notices, the basket, the day's P&L, the Kill
    /// switch, the tools, the widgets and the profile.
    fn end(
        &self,
        look: &Appearance,
        widgets: Option<AnyElement>,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement {
        let d = self.desk.read(cx);
        let log = d.notices.clone();
        let (unread, notices_open) = {
            let l = log.read(cx);
            (l.history.unread(None), l.board.open)
        };
        let legs = d.basket.read(cx).basket.legs().len();
        let alert = d.live_orders.read(cx).alert();
        let killed = d.account.read(cx).halt() == Some(order_gate::Halt::KillSwitch);
        let app = self.desk.clone();
        let kill = if killed {
            bar_pill("kill-switch", look, cx)
                .danger()
                .icon(glyph(Glyph::Power))
                .label(desk::KILL_SWITCH_ON)
        } else {
            bar_round("kill-switch", Glyph::Power, look, cx)
                .accessibility_label(desk::KILL_SWITCH)
                .tooltip(desk::KILL_SWITCH)
        };
        h_flex()
            .flex_1()
            .justify_end()
            .gap_1p5()
            .items_center()
            // First, and in red: units open with no stop, an account the daily
            // loss limit closed, or an order nobody knows the outcome of.
            .children(alert.map(|alert| {
                bar_pill("live-orders", look, cx)
                    .danger()
                    .icon(glyph(Glyph::Warning))
                    .label(alert.words())
                    .tooltip(live_orders::TITLE)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.desk.update(cx, |d, cx| d.open_live_check(cx));
                    }))
            }))
            .child(
                div()
                    .relative()
                    .flex_none()
                    .child(
                        bar_round("notices-bell", Glyph::Bell, look, cx)
                            .accessibility_label(notices::bell_label(unread))
                            .selected(notices_open)
                            .tooltip_with_action(desk::SHORTCUT_NOTICES, &ToggleNotices, None)
                            .on_click(move |_, _, cx| {
                                log.update(cx, |l, cx| {
                                    l.board.open = !l.board.open;
                                    cx.notify();
                                });
                            }),
                    )
                    .children(notices::badge(unread).map(|n| count_mark(n.into(), cx))),
            )
            .child(
                div()
                    .relative()
                    .flex_none()
                    .child(
                        bar_round("open-basket", Glyph::Basket, look, cx)
                            .accessibility_label(desk::WIDGET_BASKET)
                            .tooltip(desk::WIDGET_BASKET)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.show(WidgetKind::Basket, window, cx);
                            })),
                    )
                    .when(legs > 0, |this| {
                        this.child(count_mark(legs.to_string().into(), cx))
                    }),
            )
            .child(self.day_pnl(look, cx))
            .child(kill.dropdown_menu(move |menu, window, cx| {
                // In a small window a message would cover the menu. They all
                // stay in Notices.
                window.defer(cx, |window, cx| window.clear_notifications(cx));
                kill_menu(menu, killed, &app, cx)
            }))
            .child(self.tools(look, cx))
            .children(widgets)
            .child(self.profile_menu(cx))
            .child(
                Button::new("full-screen")
                    .ghost()
                    .small()
                    .icon(glyph(Glyph::Expand))
                    .accessibility_label(desk::FULL_SCREEN)
                    .tooltip(desk::FULL_SCREEN)
                    .on_click(|_, window, _| window.toggle_fullscreen()),
            )
    }

    /// Shows a widget in the window's dock.
    fn show(&self, kind: WidgetKind, window: &mut Window, cx: &mut App) {
        let _ = self
            .workspace
            .update(cx, |w, cx| w.show_widget(kind, window, cx));
    }

    /// The day's profit or loss, or a dash while it is not known. A press
    /// shows the positions.
    fn day_pnl(&self, look: &Appearance, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let palette = look.palette();
        let desk = self.desk.read(cx);
        // In Live, the account's own positions; never what the breaker of
        // the Practice account watches.
        let practice = desk.practice.read(cx);
        let day = if practice.in_live() {
            practice.live_book().and_then(live_sheet::day_pnl)
        } else {
            order_gate::current_mtm(desk, cx)
        };
        let (words, ink) = match day {
            Some(day) if day.is_zero() => (en_in::rupees(day, 2), palette.ink),
            Some(day) if day.is_sign_negative() => (en_in::rupees(day, 2), palette.down),
            Some(day) => (format!("+{}", en_in::rupees(day, 2)), palette.up),
            None => (desk::NO_VALUE.to_owned(), palette.ink_2),
        };
        let words = if look.look.hide_amounts && day.is_some() {
            hidden_amounts::DOTS.to_owned()
        } else {
            words
        };
        bar_pill("day-pnl", look, cx)
            .accessibility_label(format!("{} {words}", desk::TOTAL_PNL))
            .tooltip(WidgetKind::Positions.name())
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .text_xs()
                    .child(desk::TOTAL_PNL.to_uppercase())
                    .child(figures(cx).text_color(colour::hsla(ink)).child(words)),
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.show(WidgetKind::Positions, window, cx);
            }))
    }

    /// The Tools menu: the desk's other windows, its settings, the ticker,
    /// Lock and Quit.
    fn tools(&self, look: &Appearance, cx: &App) -> impl IntoElement {
        let app = self.desk.clone();
        let has_pin = app.read(cx).desk_lock.read(cx).has_pin();
        bar_pill("tools-menu", look, cx)
            .icon(glyph(Glyph::Tools))
            .child(div().text_xs().child(desk::TOOLS.to_uppercase()))
            .accessibility_label(desk::TOOLS)
            .dropdown_menu(move |menu, _, cx| {
                /// What a row of the menu does to the desk.
                type Run = fn(&mut Desk, &mut Context<'_, Desk>);
                let row = |name: &'static str, action: Box<dyn Action>, run: Run| {
                    let app = app.clone();
                    // Each action shows its shortcut beside the item.
                    PopupMenuItem::new(name)
                        .action(action)
                        .on_click(move |_, _, cx| app.update(cx, run))
                };
                let (live_check, kept) = (app.clone(), app.clone());
                let ticker = {
                    let app = app.clone();
                    PopupMenuItem::new(desk::TICKER)
                        .checked(app.read(cx).prefs.ticker)
                        .on_click(move |_, _, cx| {
                            app.update(cx, |d, cx| {
                                let mut prefs = d.prefs.clone();
                                prefs.ticker = !prefs.ticker;
                                d.set_prefs(prefs, cx);
                            });
                        })
                };
                let amounts = {
                    let app = app.clone();
                    PopupMenuItem::new(desk::HIDE_AMOUNTS)
                        .action(Box::new(ToggleAmounts))
                        .checked(app.read(cx).appearance.read(cx).look.hide_amounts)
                        .on_click(move |_, _, cx| app.update(cx, Desk::toggle_amounts))
                };
                let missing = app.read(cx).engine.read(cx).missing();
                menu.item(row(
                    journal::TITLE,
                    Box::new(OpenJournal),
                    Desk::open_journal,
                ))
                .when(!missing.automation, |menu| {
                    menu.item(row(
                        automation::TITLE,
                        Box::new(OpenAutomation),
                        Desk::open_automation,
                    ))
                })
                .when(!missing.evaluation, |menu| {
                    menu.item(row(
                        evaluation::TITLE,
                        Box::new(OpenEvaluation),
                        Desk::open_evaluation,
                    ))
                })
                .item(row(
                    strategies::TITLE,
                    Box::new(OpenStrategies),
                    Desk::open_strategies,
                ))
                .item(row(studio::TITLE, Box::new(OpenStudio), Desk::open_studio))
                .item(row(learn::TITLE, Box::new(OpenLearn), Desk::open_learn))
                .item(
                    PopupMenuItem::new(live_orders::TITLE)
                        .on_click(move |_, _, cx| live_check.update(cx, Desk::open_live_check)),
                )
                .item(
                    PopupMenuItem::new(kept_stops::TITLE)
                        .on_click(move |_, _, cx| kept.update(cx, Desk::open_kept_stops)),
                )
                .separator()
                .item(ticker)
                .item(amounts)
                .item(row(
                    desk::SETTINGS,
                    Box::new(OpenSettings),
                    Desk::open_settings,
                ))
                .when(has_pin, |menu| {
                    menu.item(row(desk::LOCK, Box::new(LockDesk), Desk::lock))
                })
                .separator()
                .item(row(desk::QUIT, Box::new(QuitDesk), Desk::ask_quit))
            })
    }
}

impl TopBarView {
    /// The round profile button and the menu that hangs from it.
    fn profile_menu(&self, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let desk = self.desk.clone();
        let view = cx.entity().downgrade();
        let initial = settings_panel::profile(&desk.read(cx).prefs, None).initial;
        let button = Button::new("profile-button")
            .xsmall()
            .ghost()
            .accessibility_label(w::PROFILE_MENU)
            .tooltip(w::PROFILE_MENU)
            .rounded(px(16.))
            .p_0()
            .size(px(28.))
            .flex_none()
            .child(avatar(&initial, px(28.), cx).text_xs());
        Popover::new("profile-menu")
            .anchor(Anchor::TopRight)
            .trigger(button)
            .content(move |_, _, cx| {
                let popover = cx.entity();
                let list = view.upgrade().and_then(|v| v.read(cx).profile_list);
                menu_body(&desk, &view, &popover, list, cx)
            })
    }
}

/// Small capitals over a tile, as the reference menu draws them.
fn tile_caption(icon: IconName, text: &'static str, cx: &App) -> impl IntoElement {
    h_flex()
        .gap_1p5()
        .items_center()
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(cx.theme().muted_foreground)
        .child(Icon::new(icon).xsmall())
        .child(text.to_uppercase())
}

/// One row of the profile menu: an icon, a label and an optional note.
fn menu_row(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    note: Option<&'static str>,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    h_flex()
        .id(id)
        .w_full()
        .px_4()
        .py_2p5()
        .gap_4()
        .items_center()
        .cursor_pointer()
        .text_sm()
        .font_weight(FontWeight::MEDIUM)
        .hover(|this| this.bg(theme.muted))
        .child(Icon::new(icon).small())
        .child(
            v_flex()
                .min_w_0()
                .child(label)
                .when_some(note, |this, note| {
                    this.child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::NORMAL)
                            .text_color(theme.muted_foreground)
                            .child(note),
                    )
                }),
        )
}

/// The profile menu's body.
fn menu_body(
    desk: &Entity<Desk>,
    view: &WeakEntity<TopBarView>,
    popover: &Entity<PopoverState>,
    list: Option<ProfileList>,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme().clone();
    let d = desk.read(cx);
    let profile = settings_panel::profile(&d.prefs, d.practice.read(cx).mode());
    let look = d.appearance.read(cx).look;
    let sounds = d.prefs.sounds;
    let has_pin = d.desk_lock.read(cx).has_pin();

    let tile = |id: &'static str,
                which: ProfileList,
                icon: IconName,
                caption: &'static str,
                value: &'static str| {
        let view = view.clone();
        v_flex()
            .id(id)
            .flex_1()
            .items_center()
            .gap_1()
            .px_4()
            .py_3()
            .cursor_pointer()
            .when(list == Some(which), |this| this.bg(theme.muted))
            .hover(|this| this.bg(theme.muted))
            .child(tile_caption(icon, caption, cx))
            .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(value))
            .on_click(move |_, _, cx| {
                let _ = view.update(cx, |v, cx| {
                    v.profile_list = toggle_list(v.profile_list, which);
                    cx.notify();
                });
            })
    };
    let check = |on: bool| {
        div()
            .ml_auto()
            .when(on, |this| this.child(Icon::new(IconName::Check).small()))
    };
    let choices: Option<AnyElement> = match list {
        None => None,
        Some(ProfileList::Theme) => Some(
            v_flex()
                .children(ThemeId::ALL.iter().map(|&theme_id| {
                    let desk = desk.clone();
                    let swatch = colour::hsla(palette(theme_id, DayResult::None).base);
                    h_flex()
                        .id(SharedString::from(format!(
                            "profile-theme-{}",
                            theme_id.code()
                        )))
                        .px_4()
                        .py_2()
                        .gap_3()
                        .items_center()
                        .cursor_pointer()
                        .text_sm()
                        .hover(|this| this.bg(theme.muted))
                        .child(
                            div()
                                .size(px(16.))
                                .rounded_full()
                                .border_1()
                                .border_color(theme.border)
                                .bg(swatch),
                        )
                        .child(words::theme(theme_id))
                        .child(check(look.theme == theme_id))
                        .on_click(move |_, _, cx| {
                            desk.update(cx, |d, cx| {
                                d.set_look(
                                    Look {
                                        theme: theme_id,
                                        ..look
                                    },
                                    cx,
                                );
                            });
                        })
                }))
                .into_any_element(),
        ),
        Some(ProfileList::Size) => Some(
            v_flex()
                .children(TextSize::ALL.iter().map(|&size| {
                    let desk = desk.clone();
                    h_flex()
                        .id(SharedString::from(format!("profile-size-{}", size.code())))
                        .px_4()
                        .py_2()
                        .gap_3()
                        .items_center()
                        .cursor_pointer()
                        .text_sm()
                        .hover(|this| this.bg(theme.muted))
                        .child(words::text_size(size))
                        .when(size == TextSize::default(), |this| {
                            this.child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(w::DEFAULT),
                            )
                        })
                        .child(check(look.text_size == size))
                        .on_click(move |_, _, cx| {
                            desk.update(cx, |d, cx| {
                                d.set_look(
                                    Look {
                                        text_size: size,
                                        ..look
                                    },
                                    cx,
                                );
                            });
                        })
                }))
                .into_any_element(),
        ),
    };

    let sound_row = {
        let desk = desk.clone();
        h_flex()
            .justify_center()
            .items_center()
            .gap_2p5()
            .px_4()
            .py_3()
            .border_t_1()
            .border_color(theme.border)
            .child(tile_caption(IconName::Bell, desk::SOUND_EFFECTS, cx))
            .child(
                Switch::new("profile-sounds")
                    .checked(sounds)
                    .accessibility_label(desk::SOUND_EFFECTS)
                    .on_click(move |on: &bool, _, cx| {
                        let on = *on;
                        desk.update(cx, |d, cx| {
                            let next = crate::settings::Prefs {
                                sounds: on,
                                ..d.prefs.clone()
                            };
                            d.set_prefs(next, cx);
                        });
                    }),
            )
    };

    let open_at = |id: &'static str,
                   icon: IconName,
                   label: &'static str,
                   note: Option<&'static str>,
                   section: Option<Section>| {
        let desk = desk.clone();
        let popover = popover.clone();
        menu_row(id, icon, label, note, cx).on_click(move |_, window, cx| {
            popover.update(cx, |p, cx| p.dismiss(window, cx));
            desk.update(cx, |d, cx| match section {
                Some(section) => d.open_settings_at(section, cx),
                None => d.open_settings(cx),
            });
        })
    };

    v_flex()
        .id("profile-menu-body")
        .w(px(272.))
        .py_2()
        .child(
            v_flex()
                .px_4()
                .py_2()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(profile.name.clone()),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(profile.status_line()),
                ),
        )
        .child(
            div().w_full().px_2().py_3().child(
                v_flex()
                    .w_full()
                    .rounded(px(12.))
                    .border_1()
                    .border_color(theme.border)
                    .overflow_hidden()
                    .child(
                        h_flex()
                            .w_full()
                            .child(
                                tile(
                                    "profile-theme",
                                    ProfileList::Theme,
                                    IconName::Palette,
                                    desk::THEME,
                                    words::theme(look.theme),
                                )
                                .border_r_1()
                                .border_color(theme.border),
                            )
                            .child(tile(
                                "profile-size",
                                ProfileList::Size,
                                IconName::ALargeSmall,
                                w::SIZE,
                                words::text_size(look.text_size),
                            )),
                    )
                    .when_some(choices, |this, choices| {
                        this.child(div().border_t_1().border_color(theme.border).child(choices))
                    })
                    .child(sound_row),
            ),
        )
        .child(open_at(
            "profile-open-profile",
            IconName::CircleUser,
            w::PROFILE,
            Some(w::DISPLAY_NAME),
            Some(Section::Profile),
        ))
        .child(open_at(
            "profile-open-settings",
            IconName::Settings,
            desk::SETTINGS,
            None,
            None,
        ))
        .child({
            let desk = desk.clone();
            let popover = popover.clone();
            menu_row(
                "profile-open-journal",
                IconName::BookOpen,
                journal::TITLE,
                None,
                cx,
            )
            .on_click(move |_, window, cx| {
                popover.update(cx, |p, cx| p.dismiss(window, cx));
                desk.update(cx, |d, cx| d.open_journal(cx));
            })
        })
        .child({
            let desk = desk.clone();
            let popover = popover.clone();
            menu_row(
                "profile-open-automation",
                IconName::Play,
                automation::TITLE,
                None,
                cx,
            )
            .on_click(move |_, window, cx| {
                popover.update(cx, |p, cx| p.dismiss(window, cx));
                desk.update(cx, |d, cx| d.open_automation(cx));
            })
        })
        .child({
            let desk = desk.clone();
            let popover = popover.clone();
            menu_row(
                "profile-open-evaluation",
                IconName::ChartPie,
                evaluation::TITLE,
                None,
                cx,
            )
            .on_click(move |_, window, cx| {
                popover.update(cx, |p, cx| p.dismiss(window, cx));
                desk.update(cx, |d, cx| d.open_evaluation(cx));
            })
        })
        .child({
            let desk = desk.clone();
            let popover = popover.clone();
            menu_row(
                "profile-open-strategies",
                IconName::File,
                strategies::TITLE,
                None,
                cx,
            )
            .on_click(move |_, window, cx| {
                popover.update(cx, |p, cx| p.dismiss(window, cx));
                desk.update(cx, |d, cx| d.open_strategies(cx));
            })
        })
        .child({
            let desk = desk.clone();
            let popover = popover.clone();
            menu_row(
                "profile-open-learn",
                IconName::BookOpen,
                learn::TITLE,
                None,
                cx,
            )
            .on_click(move |_, window, cx| {
                popover.update(cx, |p, cx| p.dismiss(window, cx));
                desk.update(cx, |d, cx| d.open_learn(cx));
            })
        })
        .child({
            let desk = desk.clone();
            let popover = popover.clone();
            menu_row(
                "profile-open-studio",
                IconName::Cpu,
                studio::TITLE,
                None,
                cx,
            )
            .on_click(move |_, window, cx| {
                popover.update(cx, |p, cx| p.dismiss(window, cx));
                desk.update(cx, |d, cx| d.open_studio(cx));
            })
        })
        .when(has_pin, |this| {
            let desk = desk.clone();
            let popover = popover.clone();
            this.child(
                menu_row("profile-lock", IconName::User, desk::LOCK, None, cx).on_click(
                    move |_, window, cx| {
                        popover.update(cx, |p, cx| p.dismiss(window, cx));
                        desk.update(cx, |d, cx| d.lock(cx));
                    },
                ),
            )
        })
        .child({
            let desk = desk.clone();
            let popover = popover.clone();
            menu_row("profile-quit", IconName::ArrowRight, desk::QUIT, None, cx).on_click(
                move |_, window, cx| {
                    popover.update(cx, |p, cx| p.dismiss(window, cx));
                    desk.update(cx, |d, cx| d.ask_quit(cx));
                },
            )
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::{Date, Month, Time};

    fn at(day: u8, h: u8, m: u8) -> IstDateTime {
        IstDateTime::new(
            Date::from_calendar_date(2026, Month::December, day).expect("date"),
            Time::from_hms(h, m, 0).expect("time"),
        )
    }

    #[::core::prelude::v1::test]
    fn the_bar_reads_no_mode_until_practice_and_live_locked() {
        for moment in [at(14, 10, 0), at(14, 20, 0), at(13, 10, 0)] {
            let bar = model(None, moment);
            assert_eq!(bar.mode, words::top_bar::NO_MODE);
            assert_eq!(bar.mode_detail, words::top_bar::NO_MODE_DETAIL);
            assert_eq!(bar.live_lock, words::top_bar::LIVE_LOCKED);
            assert_eq!(bar.feed, words::top_bar::FEED_NONE);
            // Practice reads Practice, and Live stays locked.
            let bar = model(Some(Mode::Practice), moment);
            assert_eq!(bar.mode, "Practice");
            assert_eq!(bar.mode_detail, practice_words::CHIP_DETAIL);
            assert_eq!(bar.live_lock, words::top_bar::LIVE_LOCKED);
        }
        assert_eq!(model(None, at(14, 9, 5)).clock, "09:05:00 IST");
        // The old example mode is no mode at all now.
        assert_eq!(Mode::ALL, &[Mode::Practice, Mode::Live]);
    }

    #[::core::prelude::v1::test]
    fn no_message_covers_the_kill_switchs_menu() {
        let source = include_str!("top_bar.rs");
        let code = source
            .split("#[cfg(test)]\nmod tests")
            .next()
            .expect("code");
        let menu = code.split("kill.dropdown_menu(").nth(1).expect("its menu");
        let builds = menu.find("kill_menu(menu").expect("built");
        assert!(menu[..builds].contains("clear_notifications"));
        // In a window of the usual size they lie beside it, so one that
        // comes while it is open does not cover it either.
        assert!(include_str!("look.rs").contains("placement = Anchor::TopCenter"));
    }

    #[::core::prelude::v1::test]
    fn the_market_follows_nse_hours() {
        // Monday 14 December 2026.
        assert_eq!(
            model(None, at(14, 10, 0)).market,
            words::top_bar::MARKET_OPEN
        );
        assert_eq!(
            model(None, at(14, 20, 0)).market,
            words::top_bar::MARKET_CLOSED
        );
        // Sunday.
        assert_eq!(
            model(None, at(13, 10, 0)).market,
            words::top_bar::MARKET_CLOSED
        );
    }

    #[::core::prelude::v1::test]
    fn a_tile_opens_its_list_and_closes_it_again() {
        assert_eq!(
            toggle_list(None, ProfileList::Theme),
            Some(ProfileList::Theme)
        );
        assert_eq!(
            toggle_list(Some(ProfileList::Theme), ProfileList::Theme),
            None
        );
        assert_eq!(
            toggle_list(Some(ProfileList::Theme), ProfileList::Size),
            Some(ProfileList::Size)
        );
        assert_eq!(
            toggle_list(Some(ProfileList::Size), ProfileList::Size),
            None
        );
    }

    #[::core::prelude::v1::test]
    fn the_clock_reads_now() {
        let a = now();
        assert!(a.unix_millis() > 1_700_000_000_000);
    }
}
