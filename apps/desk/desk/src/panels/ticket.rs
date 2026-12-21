//! The order ticket widget: one order at a time, drawn by the NSH screen
//! [`flinttrade_screens::ticket`] inside the desk.
//!
//! The ticket shows the desk's mode and never changes it. In Practice it
//! lays out the order the gate would build ([`ticket_view`]): intraday, the
//! future at MARKET and an option as a LIMIT, both at the live price, with
//! the gate's verdict before anything is pressed. Live shows locked: a
//! LIMIT within the price band, and no Send. Send goes through the desk's
//! one order function ([`order_gate::submit`]), as the scalper's buttons
//! do, so nothing new talks to the engine; the outcome line reads the
//! gate's journal line for the ticket's last order.
//!
//! The instrument follows the widget's link colour, or its own pick (the
//! future, or the call or put at the money). The widget asks the live
//! prices to stream it, as a chart does.

use flinttrade_core::codes::{Mode, Side};
use flinttrade_view::{
    theme::LinkColour,
    words::{self, desk, glossary, ticket as w},
};
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState};
use gpui_kit::component::menu::PopupMenu;
use gpui_kit::*;
use serde_json::Value;

use flinttrade_screens::theme::theme_json;
use flinttrade_screens::ticket::{
    self as ticket_screen, Action, Choice, Layout as ScreenLayout, Outcome, OutcomeTone,
    SideChoice, TICKET_EVENT, TICKET_POST, TicketForm,
};
use nsh_platform_gpui::{App as NshApp, AppOptions, AppView};

use super::WidgetHandles;
use super::chain::{SCREEN_APP_ID, screen_tokens};
use crate::{
    instrument::Instrument,
    order_gate,
    orders_view::Tone,
    ticket_view::{self, Context as TicketContext, Form, Layout, TicketView},
};

/// The name the layout knows this widget by.
pub const NAME: &str = "OrderTicket";

/// `view` as the NSH screen draws it.
#[must_use]
pub fn form_of(view: &TicketView) -> TicketForm {
    TicketForm {
        layout: match view.layout {
            Layout::NoMode => ScreenLayout::NoMode,
            Layout::Practice => ScreenLayout::Practice,
            Layout::Live => ScreenLayout::Live,
        },
        mode_label: w::MODE.to_owned(),
        mode: view.mode.to_owned(),
        mode_note: w::MODE_NOTE.to_owned(),
        live_lock: w::LIVE_LOCKED.to_owned(),
        live_lock_reason: w::LIVE_LOCKED_REASON.to_owned(),
        instrument: view.instrument.clone(),
        contract: view.contract.clone(),
        choices: view
            .choices
            .iter()
            .map(|c| Choice {
                label: c.label.clone(),
                chosen: c.chosen,
            })
            .collect(),
        side_label: w::SIDE.to_owned(),
        buy: words::side(Side::Buy).to_owned(),
        sell: words::side(Side::Sell).to_owned(),
        side: match view.side {
            Side::Buy => SideChoice::Buy,
            Side::Sell => SideChoice::Sell,
        },
        product_label: w::PRODUCT.to_owned(),
        product: view.product.clone(),
        order_type_label: w::ORDER_TYPE.to_owned(),
        order_types: view
            .order_types
            .iter()
            .map(|&t| words::order_type(t).to_owned())
            .collect(),
        order_type: words::order_type(view.order_type).to_owned(),
        lots_label: glossary::LOTS.to_owned(),
        lots: view.lots.clone(),
        units: view.units.clone(),
        lots_note: view.lots_note.clone(),
        fewer_lots: w::FEWER_LOTS.to_owned(),
        more_lots: w::MORE_LOTS.to_owned(),
        price_label: glossary::PRICE.to_owned(),
        price: view.price.clone(),
        price_editable: view.price_editable,
        price_note: view.price_note.clone(),
        live_price_label: w::LIVE_PRICE.to_owned(),
        live_price: view.live_price.clone(),
        band_label: w::PRICE_BAND.to_owned(),
        band: view.band.clone(),
        value_label: w::ESTIMATED_VALUE.to_owned(),
        value: view.value.clone(),
        problems: view.problems.clone(),
        gate_label: w::ORDER_GATE.to_owned(),
        gate: view.gate.clone(),
        gate_ready: view.gate_ready,
        send: view.send.clone(),
        send_enabled: view.send_enabled && view.layout != Layout::Live,
        last_label: w::LAST_ORDER.to_owned(),
        outcome: view.outcome.as_ref().map(|o| Outcome {
            heading: o.heading.to_owned(),
            what: o.what.clone(),
            detail: o.detail.clone(),
            tone: match o.tone {
                Tone::Refused => OutcomeTone::Refused,
                Tone::Filled => OutcomeTone::Filled,
                Tone::Open => OutcomeTone::Open,
            },
        }),
    }
}

/// The NSH screen and what it was sent.
struct Screen {
    view: Entity<AppView>,
    /// The ticket it was sent last.
    sent: Option<TicketForm>,
    /// The theme file it was sent last.
    theme: String,
    _actions: Task<()>,
}

/// The order ticket panel.
pub struct TicketPanel {
    h: WidgetHandles,
    link: LinkColour,
    /// The form; its instrument is the widget's own pick, kept for when it
    /// is not linked.
    form: Form,
    /// The journal line of the ticket's last order.
    last: Option<u64>,
    /// The instruments it offered last, for a pick.
    choices: Vec<Instrument>,
    screen: Option<Screen>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl TicketPanel {
    /// A ticket restored from `saved`, or a new one on `default_link`.
    pub fn new(
        h: &WidgetHandles,
        saved: Option<&Value>,
        default_link: LinkColour,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        // The live prices stop streaming this ticket's instrument once it
        // closes.
        let id = cx.entity_id().as_u64();
        let bus = h.links.downgrade();
        cx.on_release(move |_, cx| {
            let _ = bus.update(cx, |l, cx| l.chart_shows(id, None, cx));
        })
        .detach();
        let mut this = Self {
            h: h.clone(),
            link: super::saved_link(saved, default_link),
            form: Form::saved(saved),
            last: None,
            choices: Vec::new(),
            screen: None,
            focus: cx.focus_handle(),
            _subs: vec![
                cx.observe(&h.market, |_, _, cx| cx.notify()),
                cx.observe(&h.practice, |_, _, cx| cx.notify()),
                cx.observe(&h.account, |_, _, cx| cx.notify()),
                cx.observe(&h.appearance, |_, _, cx| cx.notify()),
                cx.observe(&h.links, |this, _, cx| this.follow(cx)),
            ],
        };
        this.follow(cx);
        this
    }

    /// What the ticket shows: its link colour's instrument, or its own.
    fn shown(&self, cx: &App) -> Instrument {
        self.h
            .links
            .read(cx)
            .links
            .follow(self.link, self.form.instrument)
    }

    /// The form with the instrument it shows.
    fn current(&self, cx: &App) -> Form {
        let mut form = self.form.clone();
        let shown = self.shown(cx);
        if shown != form.instrument {
            form.pick(shown);
        }
        form
    }

    /// Asks the live prices to stream what the ticket shows.
    fn follow(&mut self, cx: &mut Context<'_, Self>) {
        let shown = self.shown(cx);
        let id = cx.entity_id().as_u64();
        self.h
            .links
            .update(cx, |l, cx| l.chart_shows(id, Some(shown), cx));
        cx.notify();
    }

    /// The ticket now.
    fn view(&self, cx: &App) -> TicketView {
        let practice = self.h.practice.read(cx);
        let now = crate::engine::now_ist();
        let account = self.h.account.read(cx);
        let last = self
            .last
            .and_then(|id| account.journal().iter().rev().find(|e| e.id == id));
        let market = self.h.market.read(cx);
        ticket_view::build(
            &self.current(cx),
            &TicketContext {
                mode: practice.mode(),
                check: practice.check(now, cx),
                halt: account.halt(),
                live: &market.live,
                now,
                last,
            },
        )
    }

    fn changed(&mut self, cx: &mut Context<'_, Self>) {
        self.h.save.update(cx, |_, cx| cx.notify());
        cx.notify();
    }

    /// What the user did on the NSH screen.
    fn act(&mut self, action: Action, window: &mut Window, cx: &mut Context<'_, Self>) {
        // A pick, a side or a typed field belongs to what the ticket shows.
        let shown = self.shown(cx);
        self.form.pick(shown);
        let changed = match action {
            Action::Pick { index } => match self.choices.get(index).copied() {
                Some(instrument) => {
                    let link = self.link;
                    self.h.links.update(cx, |l, cx| l.set(link, instrument, cx));
                    let picked = self.form.pick(instrument);
                    self.follow(cx);
                    picked
                }
                None => false,
            },
            Action::Side { side } => self.form.set_side(match side {
                SideChoice::Buy => Side::Buy,
                SideChoice::Sell => Side::Sell,
            }),
            Action::Lots { text } => self.form.set_lots(&text),
            Action::StepLots { by } => self.form.step_lots(i64::from(by)),
            Action::Price { text } => self.form.set_limit(&text),
            Action::Settle => self.form.settle(),
            Action::Send => {
                self.send(window, cx);
                false
            }
        };
        if changed {
            self.changed(cx);
        }
    }

    /// Hands the ticket's order to the desk's one order function, and
    /// notes its journal line. Live, or lots that do not read, send
    /// nothing.
    fn send(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let mode: Option<Mode> = self.h.practice.read(cx).mode();
        let Ok(order) = ticket_view::order(&self.current(cx), mode) else {
            return;
        };
        let before = self.h.account.read(cx).journal().last().map(|e| e.id);
        order_gate::submit(order, window, cx);
        // The gate journals every order it is handed, sent or refused, at
        // once: the newest line is this one.
        let after = self.h.account.read(cx).journal().last().map(|e| e.id);
        if after != before {
            self.last = after;
        }
        cx.notify();
    }

    fn set_link(&mut self, link: LinkColour, cx: &mut Context<'_, Self>) {
        if link == self.link {
            return;
        }
        // Leaving a colour keeps what it showed as the widget's own.
        let shown = self.shown(cx);
        self.form.pick(shown);
        self.link = link;
        self.follow(cx);
        self.changed(cx);
    }

    /// The NSH ticket screen, started the first time it is shown.
    fn screen(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> Entity<AppView> {
        if let Some(screen) = &self.screen {
            return screen.view.clone();
        }
        let options = AppOptions {
            inline_root: true,
            app_id: SCREEN_APP_ID.to_owned(),
            title: desk::WIDGET_ORDER_TICKET.to_owned(),
            ..AppOptions::default()
        };
        let view = cx.new(|cx| AppView::new(options, window, cx));
        let (tx, rx) = async_channel::unbounded::<Action>();
        // On the engine thread: hand what the user did to the panel.
        view.read(cx).host().handle(TICKET_POST, move |call| {
            match serde_json::from_value::<Action>(call.data().clone()) {
                Ok(action) => {
                    let _ = tx.try_send(action);
                }
                Err(e) => log::warn!("{TICKET_POST}: {e}"),
            }
        });
        view.read(cx).load(NshApp::Rust(ticket_screen::root()));
        let actions = cx.spawn_in(window, async move |this, cx| {
            while let Ok(action) = rx.recv().await {
                if this
                    .update_in(cx, |this, window, cx| this.act(action, window, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        self.screen = Some(Screen {
            view: view.clone(),
            sent: None,
            theme: String::new(),
            _actions: actions,
        });
        view
    }
}

impl EventEmitter<PanelEvent> for TicketPanel {}
impl Focusable for TicketPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl BasePanel for TicketPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        state.info = PanelInfo::panel(super::with_link(self.form.to_saved(), self.link));
        state
    }
}
impl Panel for TicketPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(
            format!("{} · {}", desk::WIDGET_ORDER_TICKET, self.shown(cx).short()),
            self.link,
            &self.h.appearance,
            cx,
        )
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::WIDGET_ORDER_TICKET.into())
    }
    fn dropdown_menu(
        &mut self,
        menu: PopupMenu,
        _: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> PopupMenu {
        let this = cx.entity().downgrade();
        super::link_menu(menu, self.link, move |link, cx| {
            let _ = this.update(cx, |p, cx| p.set_link(link, cx));
        })
    }
}

impl Render for TicketPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let ticket = self.view(cx);
        self.choices = ticket.choices.iter().map(|c| c.instrument).collect();
        let form = form_of(&ticket);
        let view = self.screen(window, cx);
        let theme = theme_json(&screen_tokens(&self.h.appearance, cx));
        if let Some(screen) = self.screen.as_mut() {
            if screen.theme != theme {
                if let Err(e) = view.update(cx, |v, cx| v.set_theme_json(&theme, cx)) {
                    log::warn!("ticket screen theme: {e}");
                }
                screen.theme = theme;
            }
            if screen.sent.as_ref() != Some(&form) {
                match serde_json::to_value(&form) {
                    Ok(data) => {
                        if let Err(e) = view.read(cx).host().send(TICKET_EVENT, data) {
                            log::warn!("{TICKET_EVENT}: {e}");
                        }
                    }
                    Err(e) => log::warn!("{TICKET_EVENT}: {e}"),
                }
                screen.sent = Some(form);
            }
        }
        div()
            .id("order-ticket")
            .size_full()
            .flex()
            .flex_col()
            .track_focus(&self.focus)
            .child(div().flex_1().min_h_0().child(view))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live::book::{IdBook, testing::engine_answer};
    use crate::live::prices::LivePrices;
    use crate::live::source::Stage;
    use flinttrade_core::ist::IstDateTime;
    use flinttrade_view::engine::PriceQuote;

    fn now() -> IstDateTime {
        let date = time::Date::from_calendar_date(2026, time::Month::December, 15).expect("date");
        IstDateTime::new(date, time::Time::from_hms(10, 20, 30).expect("time"))
    }

    fn live() -> LivePrices {
        let mut live = LivePrices::default();
        live.set_book(IdBook::from_engine(&engine_answer()));
        live.set_stage(Stage::Streaming);
        let at = IstDateTime::from_unix_millis(now().unix_millis() - 1000).expect("time");
        for (id, last) in [("NFO:49229", "26102.35"), ("NFO:50112", "181.10")] {
            live.apply(
                &PriceQuote {
                    instrument: id.to_owned(),
                    detail: Some("last".to_owned()),
                    snapshot: true,
                    last_price: Some(last.parse().expect("price")),
                    last_quantity: None,
                    last_traded_at: Some(at),
                    previous_close: None,
                    volume: None,
                    open_interest: None,
                    greeks: None,
                    depth: Vec::new(),
                },
                at,
            );
        }
        live
    }

    fn form_for(form: &Form, mode: Option<Mode>) -> TicketForm {
        let live = live();
        form_of(&ticket_view::build(
            form,
            &TicketContext {
                mode,
                check: Ok(()),
                halt: None,
                live: &live,
                now: now(),
                last: None,
            },
        ))
    }

    #[::core::prelude::v1::test]
    fn the_screen_is_sent_the_practice_defaults() {
        let future = form_for(&Form::default(), Some(Mode::Practice));
        assert_eq!(future.layout, ScreenLayout::Practice);
        assert_eq!(future.mode, "Practice");
        assert_eq!(future.product, "MIS · Intraday");
        assert_eq!(future.order_types, vec!["MARKET".to_owned()]);
        assert_eq!(future.price, "26102.35");
        assert!(future.send_enabled);
        assert_eq!(future.live_lock, "Live locked");
        assert!(
            future
                .live_lock_reason
                .starts_with("Live unlocks after the Rust order path passes its checks.")
        );
        let call = Form {
            instrument: Instrument::Call { strike: 26_000 },
            ..Form::default()
        };
        let call = form_for(&call, Some(Mode::Practice));
        assert_eq!(call.order_types, vec!["LIMIT".to_owned()]);
        assert_eq!(call.order_type, "LIMIT");
        assert_eq!(call.price, "181.10");
        assert!(!call.price_editable);
    }

    #[::core::prelude::v1::test]
    fn the_screen_is_sent_live_locked_with_no_market() {
        for instrument in [Instrument::Future, Instrument::Call { strike: 26_000 }] {
            let form = Form {
                instrument,
                ..Form::default()
            };
            let live = form_for(&form, Some(Mode::Live));
            assert_eq!(live.layout, ScreenLayout::Live);
            assert!(!live.send_enabled);
            assert!(!live.may_send());
            assert_eq!(live.send, "Live locked");
            assert_eq!(live.order_types, vec!["LIMIT".to_owned()]);
            let all = serde_json::to_string(&live).expect("json");
            assert!(!all.contains("MARKET"), "{all}");
        }
    }
}
