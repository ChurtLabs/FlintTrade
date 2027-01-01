//! The order gate's GPUI side: [`submit`] hands each desk order to the
//! gate ([`flinttrade_desk_core::order_gate`], re-exported here) with the
//! desk's mode, the engine's word and the live market, sends what it passes
//! on the background executor, and says every refusal and answer as a
//! notice. The kill switch and the MTM breaker are said here too.

use flinttrade_core::{
    Decimal,
    codes::{Mode, Side},
    ist::IstDateTime,
    practice::crypto_options::OptionName,
};
use flinttrade_store::notices::Category;
use flinttrade_view::{
    en_in,
    practice::{self as practice_view, Blocked},
    words::{
        self, arbitrage as pair_words, cancel as cancel_words, crypto as crypto_words, desk,
        live_order as live_words, position as roll_words, practice as practice_words,
    },
};
use gpui_kit::component::notification::Notification;
use gpui_kit::*;

use crate::{
    app::Desk,
    engine::{Reader, client::LinkError},
    live::prices::PriceRefusal,
    logbook,
    notices::{self, Event, Tone},
    practice::PracticeDesk,
    practice_order::{Roll, Ticket},
    widgets::WidgetKind,
};

use flinttrade_desk_core::cancel_order::CancelAnswer;
use flinttrade_desk_core::crypto::{CryptoOrder, Kind};
use flinttrade_desk_core::live_check::price_words;
pub use flinttrade_desk_core::order_gate::*;
use flinttrade_view::crypto::{dollars, dollars_exact};
use flinttrade_view::crypto_options::title;

/// `notice` made to stay on screen until it is closed, as every safety
/// notice is: the toasts' own switch for not fading.
#[must_use]
pub fn sticky(notice: Notification) -> Notification {
    notice.autohide(false)
}

/// The MTM the breaker watches now: in Practice, the Practice account's
/// realised and open P&L as the engine last reported it. `None` outside
/// Practice and before the account has been read.
#[must_use]
pub fn current_mtm(desk: &Desk, cx: &App) -> Option<Decimal> {
    watched_mtm(desk.practice.read(cx))
}

/// [`current_mtm`], from the Practice desk.
#[must_use]
pub fn watched_mtm(practice: &PracticeDesk) -> Option<Decimal> {
    if !practice.in_practice() {
        return None;
    }
    let book = practice.book()?;
    match (book.funds.read(), book.positions.read()) {
        (Some(funds), Some(positions)) => Some(practice_view::mtm(&funds.funds, positions)),
        _ => None,
    }
}

/// Trips the MTM breaker if the loss the desk watches ([`current_mtm`]) has
/// reached [`MTM_LIMIT`], and says so in `window` with a notice that stays,
/// a sound and a log line. Returns whether it tripped now.
pub fn watch_breaker(window: Option<&mut Window>, cx: &mut App) -> bool {
    let desk = Desk::global(cx);
    let account = desk.read(cx).account.clone();
    // The engine watches the day's loss itself when it keeps the limits.
    if desk.read(cx).practice.read(cx).limits().is_some() {
        return false;
    }
    let Some(loss) = current_mtm(desk.read(cx), cx) else {
        return false;
    };
    let tripped = account.update(cx, |a, cx| {
        let tripped = check_breaker(a, loss, MTM_LIMIT);
        if tripped {
            cx.notify();
        }
        tripped
    });
    if tripped {
        logbook::note(&format!(
            "safety: MTM breaker tripped at {}",
            en_in::rupees(loss, 2)
        ));
        notices::announce(
            &Event::new(
                Category::Safety,
                Tone::Error,
                desk::SAFETY_NOTICE,
                desk::BREAKER_TRIPPED_NOTICE,
            )
            .link(WidgetKind::Safety),
            window,
            cx,
        );
    }
    tripped
}

/// Says that the kill switch turned on or off, in a notice that stays, with
/// the safety alert and a log line.
fn say_switch(on: bool, window: Option<&mut Window>, cx: &mut App) {
    logbook::note(if on {
        "safety: kill switch on"
    } else {
        "safety: kill switch off"
    });
    let (tone, text) = if on {
        (Tone::Warning, desk::KILL_SWITCH_ON_NOTICE)
    } else {
        (Tone::Info, desk::KILL_SWITCH_OFF_NOTICE)
    };
    notices::announce(
        &Event::new(Category::Safety, tone, desk::SAFETY_NOTICE, text).link(WidgetKind::Safety),
        window,
        cx,
    );
}

/// Presses the kill switch, and closes everything when `close`. This desk
/// refuses new orders from now; the engine is told at once when it shares
/// the switch, and as soon as it can be otherwise.
pub fn stop_orders(close: bool, window: Option<&mut Window>, cx: &mut App) {
    let desk = Desk::global(cx);
    let (account, practice) = {
        let d = desk.read(cx);
        (d.account.clone(), d.practice.clone())
    };
    let was_on = account.update(cx, |a, cx| {
        let was_on = a.halt() == Some(Halt::KillSwitch);
        press_kill_switch(a, close);
        cx.notify();
        was_on
    });
    if close {
        logbook::note("safety: asked to close everything");
    }
    if !was_on {
        say_switch(true, window, cx);
    }
    practice.update(cx, |p, cx| p.send_kill_press(cx));
}

/// Turns this desk's own kill switch off.
pub fn take_orders(window: Option<&mut Window>, cx: &mut App) {
    let presses = Desk::global(cx).read(cx).account.read(cx).presses();
    engine_took_it_off(presses, window, cx);
}

/// Turns this desk's kill switch off once the engine has turned off the one
/// they share, asked when [`Account::presses`] read `presses`. One pressed
/// since stays on.
pub fn engine_took_it_off(presses: u64, window: Option<&mut Window>, cx: &mut App) {
    let account = Desk::global(cx).read(cx).account.clone();
    let changed = account.update(cx, |a, cx| {
        let changed = switched_off(a, presses);
        cx.notify();
        changed
    });
    if changed {
        say_switch(false, window, cx);
    }
}

/// Follows the engine's kill switch (`shared`, when it shares one) and its
/// watch over the day's loss, then tells it of a press it has not taken.
pub fn follow_kill_switch(shared: Option<bool>, watches: bool, cx: &mut App) {
    let desk = Desk::global(cx);
    let (account, practice) = {
        let d = desk.read(cx);
        (d.account.clone(), d.practice.clone())
    };
    let before = account.read(cx).halt() == Some(Halt::KillSwitch);
    account.update(cx, |a, cx| {
        if follow_engine(a, shared, watches) {
            cx.notify();
        }
    });
    let on = account.read(cx).halt() == Some(Halt::KillSwitch);
    if on != before {
        say_switch(on, None, cx);
    }
    practice.update(cx, |p, cx| p.send_kill_press(cx));
}

/// Says what became of "close everything" in the main window: the engine's
/// own words, or that it did not confirm it.
pub fn say_closed(words: String, cx: &mut App) {
    let event = Event::new(Category::Safety, Tone::Warning, desk::SAFETY_NOTICE, words)
        .link(WidgetKind::Safety);
    crate::app::say_in_main(event, cx);
}

/// What a refusal of an order made in `mode` says. A halted account and a
/// Practice session the engine did not confirm are safety notices, which
/// stay until acknowledged; anything else is an orders notice.
#[must_use]
pub fn refusal_event(mode: Option<Mode>, refusal: &Refusal) -> Event {
    let heading = match mode {
        Some(Mode::Practice) => practice_words::ORDER_NOT_PLACED,
        Some(Mode::Live) => live_words::NOT_PLACED,
        None => desk::ORDER_NOT_PLACED,
    };
    let event = Event::new(Category::Orders, Tone::Error, heading, refusal.words());
    if matches!(refusal, Refusal::Halted(_) | Refusal::Practice(_)) {
        Event {
            category: Category::Safety,
            ..event
        }
        .link(WidgetKind::Safety)
    } else {
        event.link(WidgetKind::Orders)
    }
}

/// What the desk says when it sends `ticket` to the engine: an orders notice, kept in the history.
#[must_use]
pub fn sent_event(ticket: &Ticket) -> Event {
    let (title, detail) = match ticket.mode() {
        Mode::Practice => (practice_words::ORDER_SENT, practice_words::SENT_DETAIL),
        Mode::Live => (live_words::SENT, live_words::SENT_DETAIL),
    };
    let rupees = |price: Option<Decimal>| price.map(price_words);
    let (stop, target) = (rupees(ticket.exits.stop), rupees(ticket.exits.target));
    let with = words::ticket::sent_with(stop.as_deref(), target.as_deref());
    let with = if with.is_empty() {
        with
    } else {
        format!("{with} ")
    };
    Event::new(
        Category::Orders,
        Tone::Info,
        title,
        format!(
            "{} {} {} {}. {with}{}",
            words::side(ticket.side),
            en_in::quantity(i64::try_from(ticket.quantity()).unwrap_or(i64::MAX)),
            ticket.symbol,
            price_words(ticket.trigger.unwrap_or(ticket.price)),
            detail
        ),
    )
    .link(WidgetKind::Orders)
}

/// The tone of a placed order: a warning when the decision model gave one.
const fn placed_tone(warning: &str) -> Tone {
    if warning.is_empty() {
        Tone::Info
    } else {
        Tone::Warning
    }
}

/// What the desk says once the engine has answered for `ticket`. `None`
/// while it is still waiting.
#[must_use]
pub fn answer_event(ticket: &Ticket, outcome: &Outcome) -> Option<Event> {
    let mode = Some(ticket.mode());
    let live = mode == Some(Mode::Live);
    let (tone, title, text) = match outcome {
        Outcome::Sent => return None,
        Outcome::Refused(refusal) => return Some(refusal_event(mode, refusal)),
        Outcome::Accepted { warning, .. } => (
            placed_tone(warning),
            live_words::ACCEPTED,
            outcome.words(mode),
        ),
        Outcome::Filled { warning, .. } => (
            placed_tone(warning),
            practice_words::ORDER_PLACED,
            and_warning(practice_words::FILLED, warning),
        ),
        Outcome::Resting { warning, .. } => (
            placed_tone(warning),
            practice_words::ORDER_PLACED,
            and_warning(practice_words::RESTING, warning),
        ),
        Outcome::EngineRefused(_) => (
            Tone::Error,
            if live {
                live_words::NOT_PLACED
            } else {
                practice_words::ORDER_NOT_PLACED
            },
            outcome.words(mode),
        ),
        Outcome::Unknown => (
            Tone::Warning,
            if live {
                live_words::UNKNOWN
            } else {
                practice_words::ORDER_UNKNOWN
            },
            outcome.words(mode),
        ),
    };
    Some(
        Event::new(
            Category::Orders,
            tone,
            title,
            format!("{}: {text}", ticket.symbol),
        )
        .link(WidgetKind::Orders),
    )
}

/// What the engine and the live market say about `order` at `now`: whether
/// the session is confirmed, and the order as it would go, marked when it
/// only closes what is held.
fn looked_at(
    order: &DeskOrder,
    now: IstDateTime,
    cx: &App,
) -> (Result<(), Blocked>, Result<Ticket, PriceRefusal>) {
    let desk = Desk::global(cx).read(cx);
    let practice = desk.practice.read(cx);
    let check = practice.check_mode(now, cx);
    let live = &desk.market.read(cx).live;
    if practice.in_live() {
        let to = practice.live_account().map(|account| &account.id);
        return (check, live_ticket_of(live, order, to, now));
    }
    let priced = ticket_of(live, order, now).map(|ticket| {
        let unread = practice.book().map_or(0, |book| {
            desk.account.read(cx).unread_lots(order, book.read_at)
        });
        ticket.against(practice.positions(), unread)
    });
    (check, priced)
}

/// Whether the gate would take `order` now, with nothing sent and nothing
/// journalled: the basket asks it of every leg before it sends any.
///
/// # Errors
///
/// The refusal the gate would give.
pub fn would_take(order: &DeskOrder, cx: &App) -> Result<(), Refusal> {
    let (check, priced) = looked_at(order, crate::engine::now_ist(), cx);
    let desk = Desk::global(cx).read(cx);
    let mode = desk.practice.read(cx).mode();
    let halt = desk.account.read(cx).holds(mode);
    preview(order, mode, check, priced, halt).map(|_| ())
}

/// Hands `order` to [`order_gate`] with the desk's mode, the engine's word
/// on the session and the live market at this moment, after the breaker
/// has been looked at. A refusal is said at once: a toast in `window`, a
/// sound, a line in the notice history and a log line. An order the gate
/// passes is sent to the engine, in the mode in effect, on the background
/// executor, and its answer is journalled and said the same way when it
/// comes. Returns whether the order was sent.
pub fn submit(order: DeskOrder, window: &mut Window, cx: &mut App) -> bool {
    match send(order, Some(window), cx) {
        Some(answer) => {
            answer.detach();
            true
        }
        None => false,
    }
}

/// As [`submit`], for a caller that has to know what became of the order
/// before it sends the next one: the engine's answer, once it has been
/// journalled and said. `None` when nothing was sent. The caller must hold
/// the task to its end, or the answer is not journalled.
#[must_use]
pub fn send(
    order: DeskOrder,
    mut window: Option<&mut Window>,
    cx: &mut App,
) -> Option<Task<Outcome>> {
    let desk = Desk::global(cx);
    let (account, practice, engine) = {
        let d = desk.read(cx);
        (d.account.clone(), d.practice.clone(), d.engine.clone())
    };
    let placed = crate::top_bar::now();
    // A loss past the limit trips the breaker before the order is looked at.
    watch_breaker(window.as_deref_mut(), cx);
    let now = crate::engine::now_ist();
    let mode = practice.read(cx).mode();
    let (check, priced) = looked_at(&order, now, cx);
    let decision = account.update(cx, |a, cx| {
        let d = order_gate(&order, mode, check, priced, placed, a);
        // The journal changed.
        cx.notify();
        d
    });
    let source = match order.source {
        Source::Button => "button",
        Source::Hotkey => "hotkey",
        Source::Basket => "basket",
        Source::Pair => "pair",
        Source::Ladder => "ladder",
        Source::Chart => "chart",
        Source::Parts => "part",
    };
    let mode_word = mode.map_or(words::top_bar::NO_MODE, words::mode);
    let (id, ticket) = match decision {
        Decision::Refused(refusal) => {
            logbook::note(&format!(
                "order: refused in {mode_word} ({source}): {refusal:?}; nothing sent"
            ));
            notices::announce(&refusal_event(mode, &refusal), window, cx);
            return None;
        }
        Decision::Send { id, ticket } => (id, ticket),
    };
    // Signed out between the check and the send: nothing goes.
    let Some(reader) = engine.read(cx).reader() else {
        let refusal = Refusal::Practice(Blocked::SignedOut);
        account.update(cx, |a, cx| {
            a.answer(id, Outcome::Refused(refusal), now);
            cx.notify();
        });
        logbook::note(&format!(
            "order: refused in {mode_word} ({source}): {refusal:?}; nothing sent"
        ));
        notices::announce(&refusal_event(mode, &refusal), window, cx);
        return None;
    };
    logbook::note(&format!(
        "order: sent to {mode_word} ({source}): {} {} x {} at {}",
        ticket.side.code(),
        ticket.symbol,
        ticket.quantity(),
        ticket.price
    ));
    // The widget says how an order in parts goes, once for all of them.
    let quiet = order.source == Source::Parts;
    if !quiet {
        notices::announce(&sent_event(&ticket).of_order(id), window, cx);
    }
    let Reader {
        client,
        session,
        generation,
    } = reader;
    let job = cx.background_executor().spawn({
        let ticket = ticket.clone();
        async move { client.place_order(&session, &ticket) }
    });
    Some(cx.spawn(async move |cx| {
        let result = job.await;
        cx.update(|cx| {
            let outcome = sent_outcome(&result);
            let outcome =
                outcome.unwrap_or(Outcome::Refused(Refusal::Practice(Blocked::SignedOut)));
            // The link learns that the session ended or the engine stopped,
            // as it does from any read.
            if let Err(error @ (LinkError::SessionEnded | LinkError::NotRunning)) = &result {
                engine.update(cx, |link, cx| link.read_failed(generation, error, cx));
            }
            account.update(cx, |a, cx| {
                a.answer(id, outcome.clone(), crate::engine::now_ist());
                cx.notify();
            });
            logbook::note(&format!(
                "order: {mode_word} answer for {}: {outcome:?}",
                ticket.symbol
            ));
            let placed = matches!(
                outcome,
                Outcome::Filled { .. } | Outcome::Resting { .. } | Outcome::Accepted { .. }
            );
            if let Some(event) = answer_event(&ticket, &outcome).filter(|_| !(quiet && placed)) {
                crate::app::say_in_main(event.of_order(id), cx);
            }
            // A fill moves the account: read it now.
            practice.update(cx, |p, cx| p.read_again(cx));
            outcome
        })
    }))
}

/// What the desk says about a crypto order: that it was sent while there is
/// no `outcome`, then what became of it.
#[must_use]
pub fn crypto_event(order: &CryptoOrder, outcome: Option<&Outcome>) -> Event {
    let mode = Some(Mode::Practice);
    let what = crypto_words::order(
        words::side(order.side),
        &en_in::quantity(i64::try_from(order.contracts).unwrap_or(i64::MAX)),
        &title(&order.symbol),
        &match order.kind {
            Kind::Market => dollars(order.price),
            Kind::Limit => dollars_exact(order.price),
            Kind::Stop => crypto_words::stop_at(&dollars_exact(order.price)),
        },
        // An option bought has none.
        order
            .leverage
            .filter(|times| *times > 1 || OptionName::read(&order.symbol).is_none()),
    );
    let (tone, title, text) = match outcome {
        None | Some(Outcome::Sent) => (
            Tone::Info,
            practice_words::ORDER_SENT,
            practice_words::SENT_DETAIL.to_owned(),
        ),
        Some(Outcome::Refused(refusal)) => return refusal_event(mode, refusal),
        Some(Outcome::Resting { warning, .. }) => (
            placed_tone(warning),
            practice_words::ORDER_PLACED,
            and_warning(crypto_words::RESTING, warning),
        ),
        Some(Outcome::Filled { warning, .. } | Outcome::Accepted { warning, .. }) => (
            placed_tone(warning),
            practice_words::ORDER_PLACED,
            and_warning(practice_words::FILLED, warning),
        ),
        Some(outcome @ Outcome::EngineRefused(_)) => (
            Tone::Error,
            practice_words::ORDER_NOT_PLACED,
            outcome.words(mode),
        ),
        Some(outcome @ Outcome::Unknown) => (
            Tone::Warning,
            practice_words::ORDER_UNKNOWN,
            outcome.words(mode),
        ),
    };
    Event::new(Category::Orders, tone, title, format!("{what} {text}")).link(WidgetKind::Orders)
}

/// Hands a crypto `order` to [`crypto_gate`], and sends it to the engine's
/// Practice account when it passes. What became of it is said as any
/// order's is. Nothing goes while another is on its way.
pub fn submit_crypto(order: CryptoOrder, window: &mut Window, cx: &mut App) {
    let desk = Desk::global(cx);
    let (account, practice, engine) = {
        let d = desk.read(cx);
        (d.account.clone(), d.practice.clone(), d.engine.clone())
    };
    if account.read(cx).crypto_sent() {
        return;
    }
    watch_breaker(Some(window), cx);
    let mode = practice.read(cx).mode();
    let check = practice.read(cx).check_mode(crate::engine::now_ist(), cx);
    let gated = account.update(cx, |a, cx| {
        cx.notify();
        crypto_gate(&order, mode, check, a)
    });
    if let Err(refusal) = gated {
        logbook::note(&format!("order: crypto refused: {refusal:?}; nothing sent"));
        notices::announce(&refusal_event(mode, &refusal), Some(window), cx);
        return;
    }
    let Some(Reader {
        client,
        session,
        generation,
    }) = engine.read(cx).reader()
    else {
        account.update(cx, |a, cx| {
            a.crypto_answered();
            cx.notify();
        });
        let refusal = Refusal::Practice(Blocked::SignedOut);
        notices::announce(&refusal_event(mode, &refusal), Some(window), cx);
        return;
    };
    logbook::note(&format!(
        "order: crypto sent: {} {} {} x {}",
        order.kind.code(),
        order.side.code(),
        order.symbol,
        order.contracts
    ));
    notices::announce(&crypto_event(&order, None), Some(window), cx);
    let job = cx.background_executor().spawn({
        let order = order.clone();
        async move { client.place_crypto(&session, &order) }
    });
    cx.spawn(async move |cx| {
        let result = job.await;
        cx.update(|cx| {
            if let Err(error @ (LinkError::SessionEnded | LinkError::NotRunning)) = &result {
                engine.update(cx, |link, cx| link.read_failed(generation, error, cx));
            }
            let outcome = sent_outcome(&result)
                .unwrap_or(Outcome::Refused(Refusal::Practice(Blocked::SignedOut)));
            account.update(cx, |a, cx| {
                a.crypto_answered();
                cx.notify();
            });
            logbook::note(&format!("order: crypto answer: {outcome:?}"));
            crate::app::say_in_main(crypto_event(&order, Some(&outcome)), cx);
            practice.update(cx, |p, cx| p.read_again(cx));
        });
    })
    .detach();
}

/// What the desk says once the engine has answered for a share and its
/// future, `tickets`: one notice for both.
#[must_use]
pub fn pair_event(tickets: &[Ticket; 2], outcomes: &[Outcome; 2]) -> Event {
    let [share, _] = tickets;
    let refused = outcomes.iter().find_map(|outcome| match outcome {
        Outcome::EngineRefused(why) if why != pair_words::OTHER_REFUSED => {
            Some(outcome.words(Some(Mode::Practice)))
        }
        Outcome::Refused(refusal) => Some(refusal.words().to_owned()),
        _ => None,
    });
    let (tone, title, text) = match outcomes {
        [
            Outcome::Filled { warning: one, .. },
            Outcome::Filled { warning: other, .. },
        ] => {
            let open = share.side == Side::Buy;
            let units = en_in::quantity(i64::try_from(share.quantity()).unwrap_or(i64::MAX));
            let warning = and_warning(one, other);
            let text = and_warning(
                &pair_words::placed(&share.symbol, &units, open),
                warning.trim(),
            );
            let title = if open {
                pair_words::OPENED
            } else {
                pair_words::CLOSED
            };
            (placed_tone(warning.trim()), title, text)
        }
        _ => match refused {
            Some(why) => (
                Tone::Error,
                pair_words::NOT_PLACED,
                format!("{}: {why}", share.symbol),
            ),
            None => (
                Tone::Warning,
                pair_words::UNKNOWN,
                format!("{}: {}", share.symbol, pair_words::UNKNOWN_DETAIL),
            ),
        },
    };
    Event::new(Category::Orders, tone, title, text).link(WidgetKind::Orders)
}

/// Hands a share's order and its future's to [`pair_gate`], and sends both to
/// the engine as one when it passes them: it places both or neither, in
/// Practice only. Refusals and the answer are said and journalled as
/// [`submit`]'s are.
pub fn submit_pair(orders: &[DeskOrder; 2], window: &mut Window, cx: &mut App) {
    let desk = Desk::global(cx);
    let (account, practice, engine) = {
        let d = desk.read(cx);
        (d.account.clone(), d.practice.clone(), d.engine.clone())
    };
    watch_breaker(Some(window), cx);
    let now = crate::engine::now_ist();
    let mode = practice.read(cx).mode();
    let looked = [0, 1].map(|leg| looked_at(&orders[leg], now, cx));
    let gated = account.update(cx, |a, cx| {
        let gated = pair_gate(orders, mode, looked, crate::top_bar::now(), a);
        cx.notify();
        gated
    });
    let refuse = |refusal: Refusal, window: &mut Window, cx: &mut App| {
        logbook::note(&format!("order: pair refused: {refusal:?}; nothing sent"));
        notices::announce(&refusal_event(mode, &refusal), Some(window), cx);
    };
    let [(first, share), (second, future)] = match gated {
        Ok(passed) => passed,
        Err(refusal) => return refuse(refusal, window, cx),
    };
    let ids = [first, second];
    let tickets = [share, future];
    let keep = move |outcomes: &[Outcome; 2], account: &mut Account| {
        for (id, outcome) in ids.into_iter().zip(outcomes) {
            account.answer(id, outcome.clone(), crate::engine::now_ist());
        }
    };
    let signed_out = Refusal::Practice(Blocked::SignedOut);
    let Some(reader) = engine.read(cx).reader() else {
        let outcome = Outcome::Refused(signed_out);
        account.update(cx, |a, cx| {
            keep(&[outcome.clone(), outcome], a);
            cx.notify();
        });
        return refuse(signed_out, window, cx);
    };
    for ticket in &tickets {
        logbook::note(&format!(
            "order: sent as one of a pair: {} {} x {} at {}",
            ticket.side.code(),
            ticket.symbol,
            ticket.quantity(),
            ticket.price
        ));
    }
    let Reader {
        client,
        session,
        generation,
    } = reader;
    let job = cx.background_executor().spawn({
        let tickets = tickets.clone();
        async move { client.place_pair(&session, &tickets) }
    });
    cx.spawn(async move |cx| {
        let result = job.await;
        cx.update(|cx| {
            let outcomes = match &result {
                Ok(answers) => answers.clone().map(Outcome::of),
                Err(error) => {
                    engine.update(cx, |link, cx| link.read_failed(generation, error, cx));
                    let outcome = sent_outcome(&Err(error.clone()));
                    let outcome = outcome.unwrap_or(Outcome::Refused(signed_out));
                    [outcome.clone(), outcome]
                }
            };
            account.update(cx, |a, cx| {
                keep(&outcomes, a);
                cx.notify();
            });
            logbook::note(&format!("order: pair answer: {outcomes:?}"));
            crate::app::say_in_main(pair_event(&tickets, &outcomes), cx);
            practice.update(cx, |p, cx| p.read_again(cx));
        });
    })
    .detach();
}

/// What the desk says once the engine has answered for `roll`.
#[must_use]
pub fn roll_event(roll: &Roll, outcomes: &[Outcome; 2]) -> Event {
    let refused = outcomes.iter().find_map(|outcome| match outcome {
        Outcome::EngineRefused(why) if why != pair_words::OTHER_REFUSED => {
            Some(outcome.words(Some(Mode::Practice)))
        }
        Outcome::Refused(refusal) => Some(refusal.words().to_owned()),
        _ => None,
    });
    let (tone, title, text) = match (outcomes, refused) {
        (
            [
                Outcome::Filled { warning: one, .. },
                Outcome::Filled { warning: other, .. },
            ],
            _,
        ) => {
            let warning = and_warning(one, other);
            let text = roll_words::rolled(&roll.symbol, &roll.to);
            (
                placed_tone(warning.trim()),
                roll_words::ROLLED,
                and_warning(&text, warning.trim()),
            )
        }
        (_, Some(why)) => (
            Tone::Error,
            roll_words::NOT_ROLLED,
            format!("{}: {why}", roll.symbol),
        ),
        (_, None) => (
            Tone::Warning,
            roll_words::ROLL_UNKNOWN,
            format!("{}: {}", roll.symbol, roll_words::ROLL_UNKNOWN_DETAIL),
        ),
    };
    Event::new(Category::Orders, tone, title, text).link(WidgetKind::Orders)
}

/// Hands `roll` to [`roll_gate`], and sends it to the engine's Practice
/// account once when it passes. What became of it is said as any order's is,
/// and `done` runs after that. Answers whether it was sent.
pub fn submit_roll(
    roll: Roll,
    done: impl FnOnce(&mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let desk = Desk::global(cx);
    let (account, practice, engine) = {
        let d = desk.read(cx);
        (d.account.clone(), d.practice.clone(), d.engine.clone())
    };
    watch_breaker(Some(window), cx);
    let mode = practice.read(cx).mode();
    let check = practice.read(cx).check_mode(crate::engine::now_ist(), cx);
    let gated = roll_gate(mode, check, account.read(cx)).and_then(|()| {
        let reader = engine.read(cx).reader();
        reader.ok_or(Refusal::Practice(Blocked::SignedOut))
    });
    let Reader {
        client,
        session,
        generation,
    } = match gated {
        Ok(reader) => reader,
        Err(refusal) => {
            logbook::note(&format!("order: roll refused: {refusal:?}; nothing sent"));
            notices::announce(&refusal_event(mode, &refusal), Some(window), cx);
            return false;
        }
    };
    logbook::note(&format!(
        "order: roll sent: {} to {}, {}",
        roll.symbol,
        roll.to,
        roll.units
            .map_or_else(|| "all".to_owned(), |units| units.to_string())
    ));
    let job = cx.background_executor().spawn({
        let roll = roll.clone();
        async move { client.roll(&session, &roll) }
    });
    cx.spawn(async move |cx| {
        let result = job.await;
        cx.update(|cx| {
            let outcomes = match &result {
                Ok(answers) => answers.clone().map(Outcome::of),
                Err(error) => {
                    engine.update(cx, |link, cx| link.read_failed(generation, error, cx));
                    let outcome = sent_outcome(&Err(error.clone()));
                    let signed_out = Refusal::Practice(Blocked::SignedOut);
                    let outcome = outcome.unwrap_or(Outcome::Refused(signed_out));
                    [outcome.clone(), outcome]
                }
            };
            logbook::note(&format!("order: roll answer: {outcomes:?}"));
            crate::app::say_in_main(roll_event(&roll, &outcomes), cx);
            practice.update(cx, |p, cx| p.read_again(cx));
            done(cx);
        });
    })
    .detach();
    true
}

/// What the desk says about the cancel of an order for `symbol`.
#[must_use]
pub fn cancel_event(symbol: &str, answer: &Result<CancelAnswer, LinkError>) -> Event {
    let symbol = &title(symbol);
    let (tone, title, text) = match answer {
        Ok(CancelAnswer::Cancelled) => (Tone::Info, cancel_words::CANCELLED, symbol.clone()),
        Ok(CancelAnswer::Asked) => (Tone::Info, cancel_words::ASKED, cancel_words::asked(symbol)),
        Ok(CancelAnswer::Refused(why)) => (
            Tone::Error,
            cancel_words::NOT_CANCELLED,
            if why.is_empty() {
                format!("{symbol}: {}", cancel_words::REFUSED)
            } else {
                format!("{symbol}: {why}")
            },
        ),
        Ok(CancelAnswer::Unknown) | Err(LinkError::Unreadable(_)) => (
            Tone::Warning,
            cancel_words::UNKNOWN,
            format!("{symbol}: {}", cancel_words::UNKNOWN_DETAIL),
        ),
        Err(LinkError::NotRunning | LinkError::SessionEnded) => (
            Tone::Error,
            cancel_words::NOT_CANCELLED,
            format!("{symbol}: {}", cancel_words::NOT_ASKED),
        ),
    };
    Event::new(Category::Orders, tone, title, text).link(WidgetKind::Orders)
}

/// Asks the engine to cancel the open order `id` of the mode in effect, once
/// however often it is pressed, and says what came of it. A halt never holds
/// a cancel.
pub fn cancel(id: &str, window: &mut Window, cx: &mut App) {
    let desk = Desk::global(cx);
    let (practice, engine) = {
        let d = desk.read(cx);
        (d.practice.clone(), d.engine.clone())
    };
    let Some(cancel) = practice.read(cx).cancel_of(id) else {
        return;
    };
    let Some(reader) = engine.read(cx).reader() else {
        let event = cancel_event(&cancel.symbol, &Err(LinkError::SessionEnded));
        notices::announce(&event, Some(window), cx);
        return;
    };
    practice.update(cx, |p, cx| p.mark_cancelling(&cancel.order_id, true, cx));
    logbook::note(&format!(
        "order: asked to cancel {} in {}",
        cancel.symbol,
        words::mode(cancel.mode())
    ));
    let Reader {
        client,
        session,
        generation,
    } = reader;
    let job = cx.background_executor().spawn({
        let cancel = cancel.clone();
        async move { client.cancel_order(&session, &cancel) }
    });
    cx.spawn(async move |cx| {
        let answer = job.await;
        cx.update(|cx| {
            if let Err(error @ (LinkError::SessionEnded | LinkError::NotRunning)) = &answer {
                engine.update(cx, |link, cx| link.read_failed(generation, error, cx));
            }
            logbook::note(&format!("order: cancel answer: {answer:?}"));
            crate::app::say_in_main(cancel_event(&cancel.symbol, &answer), cx);
            practice.update(cx, |p, cx| {
                p.mark_cancelling(&cancel.order_id, false, cx);
                p.read_again(cx);
            });
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instrument::Instrument;
    use crate::live::book::{IdBook, testing::engine_answer};
    use crate::live::prices::LivePrices;
    use crate::live::source::Stage;
    use flinttrade_core::codes::Side;
    use flinttrade_view::engine::PriceQuote;
    use std::str::FromStr;

    fn d(text: &str) -> Decimal {
        Decimal::from_str(text).expect("decimal")
    }

    const CALL: Instrument = Instrument::nifty_call(26_000);
    const PUT: Instrument = Instrument::nifty_put(25_950);

    fn placed() -> IstDateTime {
        let date = time::Date::from_calendar_date(2026, time::Month::December, 15).expect("date");
        let at = time::Time::from_hms(10, 20, 30).expect("time");
        IstDateTime::new(date, at)
    }

    fn trade(instrument: Instrument, side: Side, lots: u32) -> DeskOrder {
        DeskOrder::new(
            Intent::Trade {
                instrument,
                side,
                lots,
            },
            Source::Button,
        )
    }

    /// The engine's word on the session, read `age` seconds before
    /// [`placed`], with `brokers` broker sessions connected.
    fn reading(
        claim: Option<Mode>,
        unlocked: Option<bool>,
        brokers: Option<u32>,
        age: i64,
    ) -> practice_view::ModeReading {
        let read_at =
            IstDateTime::from_unix_millis(placed().unix_millis() - age * 1000).expect("time");
        practice_view::ModeReading {
            claim,
            live_unlocked: unlocked,
            clock: None,
            risk_notice: None,
            engine_kill_switch: Some(false),
            brokers_connected: brokers,
            read_at,
        }
    }

    /// What [`submit`] would hand the gate at [`placed`].
    fn practice_check(
        signed_in: bool,
        reading: Option<practice_view::ModeReading>,
    ) -> Result<(), Blocked> {
        practice_view::check(signed_in, reading.as_ref(), placed())
    }

    fn confirmed() -> Result<(), Blocked> {
        practice_check(
            true,
            Some(reading(Some(Mode::Practice), Some(false), Some(1), 2)),
        )
    }

    /// The live market as the engine streams it: the recorded ids and lots,
    /// a price for the future, the 26,000 call and the 25,950 put a second
    /// before [`placed`].
    fn live() -> LivePrices {
        let mut live = LivePrices::default();
        live.set_book(IdBook::from_engine(&engine_answer()));
        live.set_stage(Stage::Streaming);
        let at = IstDateTime::from_unix_millis(placed().unix_millis() - 1000).expect("time");
        for (id, last) in [
            ("NFO:49229", "26102.35"),
            ("NFO:50112", "181.10"),
            ("NFO:50111", "95.05"),
        ] {
            live.apply(
                &PriceQuote {
                    instrument: id.to_owned(),
                    detail: Some("last".to_owned()),
                    snapshot: true,
                    last_price: Some(d(last)),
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

    fn priced(order: &DeskOrder) -> Result<Ticket, PriceRefusal> {
        ticket_for(&live(), order.intent, placed())
    }

    fn every_order() -> Vec<DeskOrder> {
        vec![
            trade(CALL, Side::Buy, 1),
            trade(PUT, Side::Sell, 3),
            DeskOrder::new(
                Intent::Trade {
                    instrument: Instrument::NIFTY_FUT,
                    side: Side::Sell,
                    lots: 2,
                },
                Source::Hotkey,
            ),
        ]
    }

    fn gate(order: &DeskOrder, mode: Option<Mode>, check: Result<(), Blocked>) -> Decision {
        order_gate(
            order,
            mode,
            check,
            priced(order),
            placed(),
            &mut Account::default(),
        )
    }

    #[::core::prelude::v1::test]
    fn a_cancelled_option_is_named_in_words() {
        let event = cancel_event("P-BTC-90000-080127", &Ok(CancelAnswer::Cancelled));
        let said = format!("{event:?}");
        assert!(said.contains("BTC 90,000 put, 8 Jan"), "{said}");
        assert!(!said.contains("P-BTC"), "{said}");
    }

    #[::core::prelude::v1::test]
    fn a_crypto_order_that_waits_says_so_and_at_what_price() {
        let order = CryptoOrder {
            symbol: "BTCUSD".to_owned(),
            side: Side::Sell,
            contracts: 5,
            leverage: None,
            kind: Kind::Stop,
            price: "95000.5".parse().expect("price"),
            coins: "0.001".parse().expect("coins"),
        };
        let rests = Outcome::Resting {
            order_id: "SB-1".to_owned(),
            warning: String::new(),
        };
        let said = crypto_event(&order, Some(&rests));
        assert_eq!(said.title, practice_words::ORDER_PLACED);
        let at = "5 BTCUSD at market once $95,000.50 is reached.";
        assert!(said.body.contains(at), "{}", said.body);
        assert!(said.body.contains(crypto_words::RESTING), "{}", said.body);
    }

    #[::core::prelude::v1::test]
    fn with_no_mode_or_in_live_nothing_is_sent() {
        // The desk opens with no mode; Live is never the desk's mode, and
        // the engine's word and a good price do not matter until Practice
        // is in effect.
        for mode in [None, Some(Mode::Live)] {
            for check in [confirmed(), practice_check(false, None)] {
                for order in every_order() {
                    let mut account = Account::default();
                    let decision =
                        order_gate(&order, mode, check, priced(&order), placed(), &mut account);
                    assert_eq!(decision, Decision::Refused(Refusal::NoMode));
                    let entry = account.journal().last().expect("journalled");
                    assert_eq!(entry.mode, mode);
                    assert_eq!(entry.outcome, Outcome::Refused(Refusal::NoMode));
                    assert_eq!(entry.price, None);
                    assert_eq!(entry.placed, placed());
                }
            }
        }
        // A Live session the engine reports, with Live unlocked and the
        // desk in Practice: refused, never sent.
        let live_session = practice_check(
            true,
            Some(reading(Some(Mode::Live), Some(true), Some(1), 2)),
        );
        for order in every_order() {
            assert_eq!(
                gate(&order, Some(Mode::Practice), live_session),
                Decision::Refused(Refusal::Practice(Blocked::NotPractice(Mode::Live)))
            );
        }
        // A halt does not change what a desk with no mode says.
        let mut halted = Account::default();
        set_kill_switch(&mut halted, true);
        let order = trade(CALL, Side::Buy, 1);
        assert_eq!(
            order_gate(
                &order,
                None,
                confirmed(),
                priced(&order),
                placed(),
                &mut halted
            ),
            Decision::Refused(Refusal::NoMode)
        );
        assert!(Refusal::NoMode.words().contains("nothing was sent"));
        let event = refusal_event(None, &Refusal::NoMode);
        assert_eq!(event.category, Category::Orders);
        assert_eq!(event.title, desk::ORDER_NOT_PLACED);
    }

    #[::core::prelude::v1::test]
    fn practice_orders_are_refused_unless_the_engine_confirms_practice() {
        let fresh_practice = Some(reading(Some(Mode::Practice), Some(false), Some(1), 2));
        let cases = [
            // Signed out, even with a reading left over.
            (practice_check(false, fresh_practice), Blocked::SignedOut),
            // Signed in, nothing read yet, or the last read failed.
            (practice_check(true, None), Blocked::NotRead),
            // Read too long ago.
            (
                practice_check(
                    true,
                    Some(reading(Some(Mode::Practice), Some(false), Some(1), 31)),
                ),
                Blocked::Stale,
            ),
            // A reading from the future beyond a little clock slack.
            (
                practice_check(
                    true,
                    Some(reading(Some(Mode::Practice), Some(false), Some(1), -60)),
                ),
                Blocked::Stale,
            ),
            // The engine could not say the mode, or whether Live is locked:
            // an unreadable mode sends nothing.
            (
                practice_check(true, Some(reading(None, Some(false), Some(1), 2))),
                Blocked::Unknown,
            ),
            (
                practice_check(true, Some(reading(Some(Mode::Practice), None, Some(1), 2))),
                Blocked::Unknown,
            ),
            // Live, locked or not.
            (
                practice_check(
                    true,
                    Some(reading(Some(Mode::Live), Some(false), Some(1), 2)),
                ),
                Blocked::NotPractice(Mode::Live),
            ),
            // A Practice claim with Live unlocked does not add up.
            (
                practice_check(
                    true,
                    Some(reading(Some(Mode::Practice), Some(true), Some(1), 2)),
                ),
                Blocked::Unknown,
            ),
            // Practice with no broker connected, or no broker count read.
            (
                practice_check(
                    true,
                    Some(reading(Some(Mode::Practice), Some(false), Some(0), 2)),
                ),
                Blocked::NoBroker,
            ),
            (
                practice_check(
                    true,
                    Some(reading(Some(Mode::Practice), Some(false), None, 2)),
                ),
                Blocked::NoBroker,
            ),
        ];
        for (check, why) in cases {
            assert_eq!(check, Err(why));
            for order in every_order() {
                let mut account = Account::default();
                assert_eq!(
                    order_gate(
                        &order,
                        Some(Mode::Practice),
                        check,
                        priced(&order),
                        placed(),
                        &mut account
                    ),
                    Decision::Refused(Refusal::Practice(why))
                );
                let entry = account.journal().last().expect("journalled");
                assert_eq!(entry.mode, Some(Mode::Practice));
                assert_eq!(entry.outcome, Outcome::Refused(Refusal::Practice(why)));
                // A refusal the engine did not confirm stays on screen.
                let event = refusal_event(Some(Mode::Practice), &Refusal::Practice(why));
                assert_eq!(event.category, Category::Safety);
                assert_eq!(event.title, practice_words::ORDER_NOT_PLACED);
                assert!(!event.body.is_empty());
            }
        }
    }

    #[::core::prelude::v1::test]
    fn a_practice_order_with_no_contract_or_fresh_price_is_not_sent() {
        let order = trade(CALL, Side::Buy, 1);
        let unlisted = trade(Instrument::nifty_call(30_000), Side::Buy, 1);
        let stock = trade(Instrument::test_share(0), Side::Buy, 1);
        let later = IstDateTime::from_unix_millis(placed().unix_millis() + 31_000).expect("t");
        let mut stopped = live();
        stopped.set_ended();
        let cases = [
            (
                ticket_for(&LivePrices::default(), order.intent, placed()),
                PriceRefusal::NoContract,
            ),
            (
                ticket_for(&live(), unlisted.intent, placed()),
                PriceRefusal::NoContract,
            ),
            (
                ticket_for(&live(), stock.intent, placed()),
                PriceRefusal::NoContract,
            ),
            (
                ticket_for(&live(), order.intent, later),
                PriceRefusal::Stale,
            ),
            (
                ticket_for(&stopped, order.intent, placed()),
                PriceRefusal::NoPrice,
            ),
        ];
        for (priced, why) in cases {
            assert_eq!(priced, Err(why));
            let mut account = Account::default();
            assert_eq!(
                order_gate(
                    &order,
                    Some(Mode::Practice),
                    confirmed(),
                    priced,
                    placed(),
                    &mut account
                ),
                Decision::Refused(Refusal::Price(why))
            );
            assert!(Refusal::Price(why).words().contains("Nothing was sent"));
            assert_eq!(
                refusal_event(Some(Mode::Practice), &Refusal::Price(why)).category,
                Category::Orders
            );
        }
        // A ticket for other lots than the order is never sent.
        let other = ticket_for(&live(), trade(CALL, Side::Buy, 4).intent, placed());
        assert_eq!(
            order_gate(
                &order,
                Some(Mode::Practice),
                confirmed(),
                other,
                placed(),
                &mut Account::default()
            ),
            Decision::Refused(Refusal::Lots(1))
        );
    }

    #[::core::prelude::v1::test]
    fn answers_are_said_plainly() {
        let ticket = priced(&trade(CALL, Side::Buy, 1)).expect("ticket");
        let sent = sent_event(&ticket);
        assert_eq!(sent.title, practice_words::ORDER_SENT);
        assert!(sent.body.contains("NIFTY22DEC2626000CE"));
        assert!(sent.body.contains("₹181.10"));
        assert_eq!(sent.category, Category::Orders);
        assert_eq!(answer_event(&ticket, &Outcome::Sent), None);
        let filled = answer_event(
            &ticket,
            &Outcome::Filled {
                order_id: "SB-1".to_owned(),
                warning: String::new(),
            },
        )
        .expect("event");
        assert_eq!(filled.title, practice_words::ORDER_PLACED);
        assert_eq!(filled.tone, Tone::Info);
        let warned = answer_event(
            &ticket,
            &Outcome::Resting {
                order_id: "SB-1".to_owned(),
                warning: "Decision model: note shows tilt or revenge.".to_owned(),
            },
        )
        .expect("event");
        assert_eq!(warned.title, practice_words::ORDER_PLACED);
        assert_eq!(warned.tone, Tone::Warning);
        assert!(warned.body.ends_with("note shows tilt or revenge."));
        let refused = answer_event(
            &ticket,
            &Outcome::EngineRefused("Insufficient capital.".to_owned()),
        )
        .expect("event");
        assert_eq!(refused.tone, Tone::Error);
        assert!(refused.body.ends_with("Insufficient capital."));
        let bare = answer_event(&ticket, &Outcome::EngineRefused(String::new())).expect("e");
        assert!(bare.body.ends_with(practice_words::ENGINE_REFUSED));
        let unknown = answer_event(&ticket, &Outcome::Unknown).expect("event");
        assert_eq!(unknown.title, practice_words::ORDER_UNKNOWN);
        assert!(unknown.body.contains("Check Practice orders"));
        // What the send's failure means for the line.
        assert_eq!(
            sent_outcome(&Err(LinkError::NotRunning)),
            Some(Outcome::Refused(Refusal::NotRunning))
        );
        assert_eq!(sent_outcome(&Err(LinkError::SessionEnded)), None);
        assert_eq!(
            sent_outcome(&Err(LinkError::Unreadable("x".to_owned()))),
            Some(Outcome::Unknown)
        );
    }

    #[::core::prelude::v1::test]
    fn the_desk_sends_only_practice_orders_to_one_route() {
        // The client sends one order, to the one place route. It carries
        // the Practice mode header, and so do the Practice agent's start
        // and stop, a saved strategy's and a group's stop; no other request
        // does.
        let client = include_str!("../../core/src/engine/client.rs");
        // Besides that order: the engine's sign-in and sign-out, the kill
        // switch, a broker account signed in, by its page or without, the
        // four steps of a first setup, which share one sender, and the
        // Practice agent's start and stop, which share another.
        // A strategy saved and one brought back start nothing. A strategy's
        // test, and the download a script's test needs, reach no order.
        // Backups, updates and problem reports share the last one, and the
        // engine has only those three parts to name to it.
        // The same sender has a depository send its TPIN and gives the page to
        // approve sales on, which sells nothing.
        // A Live account's unclear orders and its stops are asked about, and
        // a person's word on one is told, through one more sender: the
        // engine asks the broker for a read and sends it no order.
        // One order cancelled, by its id: asked for once, from the gate.
        assert_eq!(client.matches("route::ORDER_CANCEL").count(), 1);
        assert_eq!(
            include_str!("order_gate.rs")
                .matches(concat!(".cancel", "_order("))
                .count(),
            1
        );
        // A stop left with the broker for days and its cancel share one
        // sender, marked Live. The engine takes one only for a position it
        // closes. Both go from the Stops window alone, after a second press.
        // So does turning the broker's own daily loss exit on or off, which
        // the engine sets for the person; it is read unmarked.
        assert_eq!(client.matches("self.kept_send(").count(), 3);
        assert_eq!(client.matches("Method::Post, route::LOSS_EXIT").count(), 1);
        for told in ["KEPT_EXIT,", "KEPT_EXIT_CANCEL,", "LOSS_EXIT,"] {
            let told = format!("self.kept_send(session, route::{told}");
            assert_eq!(client.matches(&told).count(), 1, "{told}");
        }
        assert_eq!(client.matches("mode: Some(Mode::Live)").count(), 1);
        let stops = include_str!("kept_stops_window.rs");
        assert_eq!(stops.matches(".leave_exit(").count(), 1);
        assert_eq!(stops.matches(".cancel_kept(").count(), 1);
        assert_eq!(stops.matches(".turn_loss_exit(").count(), 1);
        assert_eq!(stops.matches("stops.send(send, cx)").count(), 1);
        // A price alert set or removed places no order.
        assert_eq!(client.matches("route::PRICE_ALERT").count(), 3);
        // A test of an option strategy runs on past prices and reaches none.
        assert_eq!(
            client
                .matches("self.strategy_test_ask(session, Method::Post, path, body)")
                .count(),
            1
        );
        // A scan alert, a schedule and a job are changed through one more,
        // which names only those three parts and is pressed in the
        // Automation window alone. A scan alert tells and orders nothing; a
        // schedule's strategy is started by the engine, in Practice.
        let automate = client
            .split_once("pub fn automate(")
            .and_then(|(_, rest)| rest.split_once("\n    }\n"))
            .map(|(body, _)| body)
            .expect("the sender");
        assert_eq!(automate.matches("route::").count(), 3);
        for part in ["SCAN_ALERTS", "SCHEDULES", "SCHEDULED_JOBS"] {
            assert_eq!(automate.matches(&format!("route::{part}")).count(), 1);
        }
        assert_eq!(automate.matches("Method::Post").count(), 5);
        assert_eq!(
            include_str!("automation_window.rs")
                .matches(".automate(")
                .count(),
            1
        );
        assert_eq!(client.matches("Method::Post").count(), 25 + 5);
        // A share and its future at once: the engine places both or neither,
        // in Practice alone, and the gate alone sends them.
        assert_eq!(client.matches("route::ORDER_PAIR,").count(), 1);
        assert_eq!(
            include_str!("order_gate.rs")
                .matches(concat!(".place", "_pair("))
                .count(),
            1
        );
        // A position moved to a later expiry goes the same way.
        assert_eq!(client.matches("self.place_both(").count(), 2);
        assert_eq!(
            include_str!("order_gate.rs")
                .matches(concat!("client", ".roll("))
                .count(),
            1
        );
        // It also has a broker work out what a basket needs: nothing is sent.
        assert_eq!(client.matches("self.local_send(").count(), 4);
        for told in ["SELL_APPROVAL_PIN", "SELL_APPROVAL_PAGE", "BASKET_MARGIN"] {
            assert_eq!(client.matches(&format!("route::{told};")).count(), 1);
        }
        assert_eq!(client.matches("self.live_ask").count(), 4);
        for told in ["KEPT_EXITS", "UNCLEAR_ORDERS", "BRACKETS", "SETTLE_ORDER"] {
            assert_eq!(client.matches(&format!("route::{told}")).count(), 1);
        }
        assert_eq!(
            client
                .matches("body.map_or(Method::Get, |_| Method::Post)")
                .count(),
            1
        );
        assert_eq!(
            client
                .matches("Method::Post, route::STRATEGY_TESTS,")
                .count(),
            1
        );
        // The morning brief's question and its answer: nothing acts on one.
        assert_eq!(client.matches("route::BRIEF_QUESTION,").count(), 1);
        assert_eq!(client.matches("route::BRIEF_ANSWER,").count(), 1);
        assert_eq!(client.matches("if fetch { Method::Post }").count(), 1);
        assert_eq!(
            client
                .matches("Method::Post, route::STRATEGY_FILES")
                .count(),
            1
        );
        assert_eq!(client.matches("self.setup_post(route::SETUP").count(), 4);
        assert_eq!(
            client.matches("Method::Post, route::BROKER_PAGE").count(),
            1
        );
        assert_eq!(client.matches("Method::Post, &path").count(), 2);
        // The kill switch, pressed and turned off.
        assert_eq!(client.matches("path: route::KILL_SWITCH").count(), 1);
        // The day's note, the order limits, AI's Live permission and a saved
        // strategy changed, which starts nothing, and the price recorder.
        // The overnight run's settings and its stop reach no order either.
        // The decision model's connection asks for no order.
        // Two more are a scan alert and a schedule changed, above.
        assert_eq!(automate.matches("Method::Put").count(), 2);
        assert_eq!(client.matches("Method::Put").count(), 8 + 2);
        assert_eq!(client.matches("Method::Put, &body)").count(), 2);
        assert_eq!(client.matches("route::DECISION_STUDIO").count(), 2);
        assert_eq!(client.matches("Method::Put, route::OVERNIGHT,").count(), 1);
        assert_eq!(
            client
                .matches("Method::Post, route::OVERNIGHT_STOP")
                .count(),
            1
        );
        assert_eq!(client.matches("path: route::RECORDER").count(), 1);
        assert_eq!(client.matches("Method::Put, &path").count(), 1);
        assert_eq!(client.matches("path: route::AI_PERMISSION").count(), 1);
        // The limits, and pausing one account, which only holds orders back.
        assert_eq!(
            client
                .matches("self.change_limits(session, route::ORDER_LIMITS,")
                .count(),
            1
        );
        assert_eq!(
            client
                .matches("self.change_limits(session, route::ACCOUNT_PAUSES,")
                .count(),
            1
        );
        // One stop for a group, set, changed or taken off: marked Practice,
        // which is all the engine takes it for, and asked for from its
        // widget alone.
        assert_eq!(client.matches("GroupChange::Set(body) =>").count(), 1);
        let group = include_str!("panels/group_stop.rs");
        assert_eq!(group.matches(".change_group_stop(").count(), 1);
        assert_eq!(client.matches("mode: Some(Mode::Practice)").count(), 4);
        // One sender for an order: in the mode its ticket was made for, or a
        // crypto future's, in Practice alone, which only this gate asks for.
        assert_eq!(client.matches("self.send_order(").count(), 2);
        let one_line = client.split_whitespace().collect::<Vec<_>>().join(" ");
        let sent = "session, ticket.mode(), ticket.route(), &ticket.body()";
        assert_eq!(one_line.matches(sent).count(), 1);
        let crypto = "session, Mode::Practice, practice_order::ROUTE, &order.body()";
        assert_eq!(one_line.matches(crypto).count(), 1);
        assert_eq!(
            include_str!("order_gate.rs")
                .matches(concat!(".place", "_crypto("))
                .count(),
            1
        );
        // A saved strategy's start and stop share one sender, marked
        // Practice too.
        assert_eq!(client.matches("self.strategy_run_press(").count(), 2);
        assert_eq!(
            client
                .matches("self.agent_press(session, route::AGENT_")
                .count(),
            2
        );
        // One sender, to the place route, or to the one that takes a stop or
        // a target with the order: the ticket says which by whether it has one.
        assert!(!client.contains("ORDER_BRACKET"));
        let order = include_str!("../../core/src/practice_order.rs");
        assert!(order.contains("pub const ROUTE: &str = route::ORDER_PLACE;"));
        assert_eq!(
            order.matches("            route::ORDER_BRACKET\n").count(),
            1
        );
        let routes = include_str!("../../../../crates/view/src/engine.rs");
        for one in [
            "place",
            "pair",
            "roll",
            "roll-expiries",
            "cancel",
            "unclear",
            "settle",
            "bracket",
            "brackets",
            "kept-exits",
            "kept-exit",
            "kept-exit-cancel",
            "loss-exit",
        ] {
            let one = format!("\"/api/v1/orders/{one}\"");
            assert_eq!(routes.matches(&one).count(), 1, "{one}");
        }
        assert_eq!(routes.matches("/api/v1/orders").count(), 13);
        for (name, text) in [("routes", routes), ("client", client), ("order", order)] {
            for route in [
                "placeorder",
                "placesmartorder",
                "basketorder",
                "splitorder",
                "modifyorder",
                "cancelorder",
                "closeposition",
                "orders/modify",
                "orders/basket",
                "auth/live",
                "auth/mode",
            ] {
                // The routes a person's step to Live and back takes are
                // named, for the step alone.
                if name == "routes" && route.starts_with("auth/") {
                    assert_eq!(text.matches(route).count(), 1, "{route}");
                    continue;
                }
                assert!(!text.contains(route), "{name}: {route}");
            }
        }
        // A step changes the session's mode and never sends an order.
        let step = include_str!("../../core/src/engine/mode_step.rs");
        assert_eq!(step.matches("Method::Post").count(), 1);
        assert_eq!(step.matches("route::GO_LIVE").count(), 1);
        assert_eq!(step.matches("route::GO_PRACTICE").count(), 1);
        assert!(!step.contains("ORDER"));
        // Only the gate's submit sends an order: once in the desk's side of
        // the gate, never in the core's.
        let gate = include_str!("order_gate.rs");
        let gate_core = include_str!("../../core/src/order_gate.rs");
        assert_eq!(gate.matches(concat!(".place", "_order(")).count(), 1);
        assert_eq!(gate_core.matches(concat!(".place", "_order(")).count(), 0);
        assert!(!gate.contains(concat!(".fi", "ll(")));
        assert!(!gate_core.contains(concat!(".fi", "ll(")));
        assert_eq!(
            include_str!("panels/scalper.rs")
                .matches(concat!("place_practice", "_order"))
                .count(),
            0
        );
        // The order ticket hands its order to the gate's submit, once, and
        // never to the engine itself.
        let ticket = include_str!("panels/ticket.rs");
        let ticket_core = include_str!("../../core/src/ticket_view.rs");
        for text in [ticket, ticket_core] {
            assert_eq!(text.matches(concat!("place_practice", "_order")).count(), 0);
            assert!(!text.contains("engine::client"));
        }
        assert_eq!(ticket.matches("order_gate::submit(").count(), 1);
    }

    #[::core::prelude::v1::test]
    fn a_roll_has_one_notice() {
        let roll = Roll {
            exchange: "NFO".to_owned(),
            symbol: "NIFTY29DEC26FUT".to_owned(),
            to: "NIFTY26JAN27FUT".to_owned(),
            units: None,
        };
        let refused = |why: &str| Outcome::EngineRefused(why.to_owned());
        let filled = || Outcome::Filled {
            order_id: "1".to_owned(),
            warning: String::new(),
        };
        let said = |outcomes: [Outcome; 2]| {
            let event = roll_event(&roll, &outcomes);
            (event.tone, event.title.clone(), event.body.clone())
        };
        let (_, title, text) = said([filled(), filled()]);
        assert_eq!(title, roll_words::ROLLED);
        assert!(text.contains("NIFTY26JAN27FUT"), "{text}");
        let other = pair_words::OTHER_REFUSED;
        let (tone, title, text) = said([refused(other), refused("No margin.")]);
        assert_eq!(
            (tone, title.as_str()),
            (Tone::Error, roll_words::NOT_ROLLED)
        );
        assert!(text.contains("No margin."), "{text}");
        let (_, title, _) = said([Outcome::Unknown, Outcome::Unknown]);
        assert_eq!(title, roll_words::ROLL_UNKNOWN);
    }

    #[::core::prelude::v1::test]
    fn a_pair_has_one_notice() {
        let leg = |side, lots| {
            let order = trade(CALL, side, lots);
            ticket_of(&live(), &order, placed()).expect("ticket")
        };
        let filled = || Outcome::Filled {
            order_id: "1".to_owned(),
            warning: String::new(),
        };
        let opened = [leg(Side::Buy, 1), leg(Side::Sell, 1)];
        let closed = [leg(Side::Sell, 1), leg(Side::Buy, 1)];
        for (tickets, title) in [(&opened, pair_words::OPENED), (&closed, pair_words::CLOSED)] {
            let event = pair_event(tickets, &[filled(), filled()]);
            assert_eq!((event.tone, event.title.as_str()), (Tone::Info, title));
        }
        // The reason is the refused one's own, wherever it stands.
        let refused = |why: &str| Outcome::EngineRefused(why.to_owned());
        let both = [
            refused(pair_words::OTHER_REFUSED),
            refused("Too little money"),
        ];
        let event = pair_event(&opened, &both);
        assert_eq!(
            (event.tone, event.title.as_str()),
            (Tone::Error, pair_words::NOT_PLACED)
        );
        assert!(event.body.ends_with("Too little money"), "{}", event.body);
        let event = pair_event(&opened, &[Outcome::Unknown, Outcome::Unknown]);
        assert_eq!(
            (event.tone, event.title.as_str()),
            (Tone::Warning, pair_words::UNKNOWN)
        );
    }

    #[::core::prelude::v1::test]
    fn a_halt_is_a_safety_notice_that_stays() {
        for halt in [Halt::KillSwitch, Halt::Breaker] {
            let e = refusal_event(Some(Mode::Practice), &Refusal::Halted(halt));
            assert_eq!(e.category, Category::Safety);
            assert_eq!(e.link, Some(WidgetKind::Safety));
            // It stays until acknowledged and sounds the safety alert.
            assert!(e.sticky());
            assert_eq!(e.cue(), crate::sound::Cue::Safety);
        }
    }

    #[::core::prelude::v1::test]
    fn refusals_are_orders_notices_unless_the_account_is_halted() {
        for refusal in [
            Refusal::NoMode,
            Refusal::Lots(0),
            Refusal::Price(PriceRefusal::Stale),
            Refusal::NotRunning,
        ] {
            let e = refusal_event(None, &refusal);
            assert_eq!(e.category, Category::Orders);
            assert_eq!(e.tone, Tone::Error);
            assert_eq!(e.title, desk::ORDER_NOT_PLACED);
            assert_eq!(e.body, refusal.words());
            assert_eq!(e.link, Some(WidgetKind::Orders));
            assert!(!e.sticky());
            assert_eq!(e.cue(), crate::sound::Cue::OrderFailed);
        }
    }
}
