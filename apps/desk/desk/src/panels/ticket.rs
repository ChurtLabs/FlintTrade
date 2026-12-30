//! The order ticket widget: one order at a time, drawn by the NSH screen
//! [`flinttrade_screens::tracking::ticket`] in either shell, as every
//! other widget is ([`crate::screen_host`]).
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

use std::collections::BTreeSet;

use flinttrade_core::codes::{Mode, Product, Side};
use flinttrade_view::{
    theme::LinkColour,
    words::{self, desk, glossary, ticket as w},
};
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState};
use gpui_kit::component::menu::PopupMenu;
use gpui_kit::*;
use serde_json::Value;

use flinttrade_screens::tracking::{
    Action, Screen,
    charges::Charges,
    order_note,
    ticket::{
        Choice, ExitField as ScreenExit, Exits, Layout as ScreenLayout, Outcome, OutcomeTone,
        SideChoice, TicketAction, TicketForm,
    },
};

use super::WidgetHandles;
use crate::{
    charges::Costs,
    instrument::Instrument,
    order_gate,
    orders_view::Tone,
    screen_host::{self, Mount, ScreenPanel},
    ticket_view::{self, Context as TicketContext, ExitField, Form, Layout, TicketView},
};
use flinttrade_desk_core::LIVE_OPEN;

/// The name the layout knows this widget by.
pub const NAME: &str = "OrderTicket";

/// A product as the ticket writes it: `MIS · Intraday`.
fn product_text(product: Product) -> String {
    format!(
        "{} · {}",
        words::product(product),
        words::product_detail(product)
    )
}

/// What a ticket showing `shown` has streamed in detail: an option, for the
/// best bid and ask the Market button uses, and the future it is written
/// on, which says where the money is.
fn streamed(shown: Instrument) -> Option<BTreeSet<Instrument>> {
    let future = shown.underlying().map(Instrument::future);
    if shown.is_future() || future.is_none() {
        return None;
    }
    let option = shown.as_option().map(|_| shown);
    Some(option.into_iter().chain(future).collect())
}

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
        live_open: view.live_open,
        live_lock: view.live.0.clone(),
        live_lock_reason: view.live.1.clone(),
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
        product: product_text(view.product),
        products: if view.products.len() > 1 {
            view.products.iter().copied().map(product_text).collect()
        } else {
            Vec::new()
        },
        order_type_label: w::ORDER_TYPE.to_owned(),
        order_types: view
            .order_types
            .iter()
            .map(|&t| words::order_type(t).to_owned())
            .collect(),
        order_type: words::order_type(view.order_type).to_owned(),
        lots_label: if view.shares {
            w::SHARES
        } else {
            glossary::LOTS
        }
        .to_owned(),
        lots: view.lots.clone(),
        units: view.units.clone(),
        lots_note: view.lots_note.clone(),
        fewer_lots: if view.shares {
            w::FEWER_SHARES
        } else {
            w::FEWER_LOTS
        }
        .to_owned(),
        more_lots: if view.shares {
            w::MORE_SHARES
        } else {
            w::MORE_LOTS
        }
        .to_owned(),
        price_label: glossary::PRICE.to_owned(),
        price: view.price.clone(),
        price_editable: view.price_editable,
        price_note: view.price_note.clone(),
        live_price_label: w::LIVE_PRICE.to_owned(),
        live_price: view.live_price.clone(),
        band_label: if view.delivery.is_some() {
            w::DELIVERY
        } else {
            w::PRICE_BAND
        }
        .to_owned(),
        band: view
            .delivery
            .map(ToOwned::to_owned)
            .or_else(|| view.band.clone()),
        exits: view.exits.as_ref().map(|exits| Exits {
            stop_label: w::STOP_LOSS.to_owned(),
            stop: exits.stop.clone(),
            target_label: w::TARGET.to_owned(),
            target: exits.target.clone(),
            trail_label: w::TRAIL_STEP.to_owned(),
            trail: exits.trail.clone(),
            note: exits.note.to_owned(),
        }),
        value_label: w::ESTIMATED_VALUE.to_owned(),
        value: view.value.clone(),
        charges: Charges::default(),
        note: super::order_note(&view.note, view.note_reset),
        problems: view.problems.clone(),
        gate_label: w::ORDER_GATE.to_owned(),
        gate: view.gate.clone(),
        gate_ready: view.gate_ready,
        send: view.send.clone(),
        send_enabled: view.send_enabled,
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

/// The order ticket panel.
pub struct TicketPanel {
    h: WidgetHandles,
    link: LinkColour,
    /// The form; its instrument is the widget's own pick, kept for when it
    /// is not linked.
    form: Form,
    /// What it last showed: MARKET is for that instrument only.
    followed: Instrument,
    /// The mode it was last drawn in.
    mode: Option<Mode>,
    /// The journal line of the ticket's last order.
    last: Option<u64>,
    /// What its order will cost.
    costs: Entity<Costs>,
    mount: Option<Mount>,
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
            let _ = bus.update(cx, |l, cx| {
                l.chart_shows(id, None, cx);
                l.chain_shows(id, None, cx);
            });
        })
        .detach();
        let engine = h.practice.read(cx).engine().clone();
        let costs = cx.new(|_| Costs::new(engine));
        let mut this = Self {
            h: h.clone(),
            link: super::saved_link(saved, default_link),
            form: Form::saved(saved),
            followed: Instrument::NIFTY_FUT,
            mode: h.practice.read(cx).mode(),
            last: None,
            mount: None,
            focus: cx.focus_handle(),
            _subs: vec![
                cx.observe(&h.market, |this, _, cx| {
                    this.price(cx);
                    cx.notify();
                }),
                cx.observe(&costs, |_, _, cx| cx.notify()),
                cx.observe(&h.practice, |this, practice, cx| {
                    // A price typed for one mode is not for the other.
                    let mode = practice.read(cx).mode();
                    if this.mode != mode {
                        this.mode = mode;
                        this.form.at_market = false;
                        this.form.at_limit = false;
                        this.form.set_limit("");
                    }
                    this.price(cx);
                    cx.notify();
                }),
                cx.observe(&h.account, |_, _, cx| cx.notify()),
                cx.observe(&h.appearance, |_, _, cx| cx.notify()),
                cx.observe(&h.links, |this, _, cx| this.follow(cx)),
            ],
            costs,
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
        self.form.at_market &= self.followed == shown;
        self.form.at_limit &= self.followed == shown;
        self.followed = shown;
        let id = cx.entity_id().as_u64();
        self.h.links.update(cx, |l, cx| {
            l.chart_shows(id, Some(shown), cx);
            l.chain_shows(id, streamed(shown), cx);
        });
        self.price(cx);
        cx.notify();
    }

    /// Asks what the order as entered will cost.
    fn price(&self, cx: &mut Context<'_, Self>) {
        let mode = self.h.practice.read(cx).mode();
        // The cost is the order's own, whatever is typed to go with it.
        let mut form = self.current(cx);
        form.drop_exits();
        let order = ticket_view::order(&form, mode, LIVE_OPEN, false).ok();
        self.costs
            .update(cx, |costs, cx| costs.follow(&self.h, order.as_slice(), cx));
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
                live_open: LIVE_OPEN,
                account: practice.live_account(),
                check: practice.check_mode(now, cx),
                halt: account.holds(practice.mode()),
                held: practice.positions(),
                live: &market.live,
                now,
                last,
            },
        )
    }

    fn changed(&mut self, cx: &mut Context<'_, Self>) {
        self.h.save.update(cx, |_, cx| cx.notify());
        self.price(cx);
        cx.notify();
    }

    /// What the user did on the NSH screen.
    fn ticket_act(
        &mut self,
        action: TicketAction,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        // The instruments as the screen was sent them: it is sent each
        // ticket as it changes.
        let choices: Vec<Instrument> = self.view(cx).choices.iter().map(|c| c.instrument).collect();
        // A pick, a side or a typed field belongs to what the ticket shows.
        let shown = self.shown(cx);
        self.form.pick(shown);
        let changed = match action {
            TicketAction::Pick { index } => match choices.get(index).copied() {
                Some(instrument) => {
                    let link = self.link;
                    self.h.links.update(cx, |l, cx| l.set(link, instrument, cx));
                    let picked = self.form.pick(instrument);
                    self.follow(cx);
                    picked
                }
                None => false,
            },
            TicketAction::Side { side } => self.form.set_side(match side {
                SideChoice::Buy => Side::Buy,
                SideChoice::Sell => Side::Sell,
            }),
            TicketAction::OrderType { index } => {
                let layout = ticket_view::Layout::of(self.h.practice.read(cx).mode());
                // A limit starts at the live price, and stays where it is put.
                let live = self.view(cx).price;
                let changed = self.form.set_order_type(layout, index);
                if self.form.at_limit && changed {
                    self.form.set_limit(&live);
                }
                changed
            }
            TicketAction::Product { index } => self.form.set_product(index),
            TicketAction::Lots { text } => self.form.set_lots(&text),
            TicketAction::StepLots { by } => self.form.step_lots(i64::from(by)),
            TicketAction::Price { text } => self.form.set_limit(&text),
            TicketAction::Exit { field, text } => self.form.set_exit(
                match field {
                    ScreenExit::Stop => ExitField::Stop,
                    ScreenExit::Target => ExitField::Target,
                    ScreenExit::Trail => ExitField::Trail,
                },
                &text,
            ),
            TicketAction::Settle => {
                let market = self.h.market.read(cx);
                let contract = market.live.book().and_then(|book| book.contract(shown));
                self.form.settle(contract.and_then(|c| c.price_step))
            }
            TicketAction::Send => {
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
        let account = self.h.practice.read(cx).live_account();
        let whole = account.is_some_and(|account| account.whole);
        let Ok(order) = ticket_view::order(&self.current(cx), mode, LIVE_OPEN, whole) else {
            return;
        };
        let before = self.h.account.read(cx).journal().last().map(|e| e.id);
        if order_gate::submit(order, window, cx) {
            // The note was that order's. It belongs to what the ticket shows.
            let shown = self.shown(cx);
            self.form.pick(shown);
            self.form.sent();
        }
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
}

impl EventEmitter<PanelEvent> for TicketPanel {}
impl Focusable for TicketPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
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

impl ScreenPanel for TicketPanel {
    fn screen(&self, cx: &App) -> Screen {
        let mut form = form_of(&self.view(cx));
        form.charges = self.costs.read(cx).lines();
        Screen::Ticket(Box::new(form))
    }

    fn act(&mut self, action: Action, window: &mut Window, cx: &mut Context<'_, Self>) {
        match action {
            Action::Ticket { ticket } => self.ticket_act(ticket, window, cx),
            Action::Field { id, text } if id == order_note::ID => {
                // The note belongs to what the ticket shows.
                let shown = self.shown(cx);
                self.form.pick(shown);
                if self.form.set_note(&text) {
                    cx.notify();
                }
            }
            _ => {}
        }
    }
}

impl Render for TicketPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let mut mount = self.mount.take();
        let appearance = self.h.appearance.clone();
        let shown = screen_host::mounted(
            self,
            &mut mount,
            &appearance,
            desk::WIDGET_ORDER_TICKET,
            window,
            cx,
        );
        self.mount = mount;
        shown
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
                live_open: false,
                account: None,
                check: Ok(()),
                halt: None,
                held: None,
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
        assert_eq!(future.order_types, ["MARKET", "LIMIT"]);
        assert!(!future.price_editable);
        assert_eq!(future.price, "26102.35");
        assert!(future.send_enabled);
        assert_eq!(future.live_lock, "Live locked");
        assert!(
            future
                .live_lock_reason
                .starts_with("Live unlocks after the Rust order path passes its checks.")
        );
        let call = Form {
            instrument: Instrument::nifty_call(26_000),
            ..Form::default()
        };
        let call = form_for(&call, Some(Mode::Practice));
        assert_eq!(call.order_types, ["LIMIT", "MARKET"]);
        assert_eq!(call.order_type, "LIMIT");
        assert_eq!(call.price, "181.10");
        assert_eq!(call.note.text, "", "the desk writes no note itself");
        assert_eq!(call.note.label, desk::ORDER_NOTE);
        assert!(call.price_editable);
    }

    #[::core::prelude::v1::test]
    fn the_screen_is_sent_live_locked_with_no_market() {
        for instrument in [Instrument::NIFTY_FUT, Instrument::nifty_call(26_000)] {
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
