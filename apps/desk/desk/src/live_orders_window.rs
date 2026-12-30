//! The Live orders window: orders the broker gave no clear answer to, which
//! the person settles, and the stops and targets that are not done yet
//! ([`flinttrade_desk_core::live_check`]).
//!
//! [`LiveOrders`] reads them while the engine says the session is a Live
//! one, and the top bar warns of what it finds. The window sends no order:
//! the one thing it writes is the person's word on an order they were shown,
//! after a second press.

use std::time::Duration;

use flinttrade_core::{Decimal, codes::Mode};
use flinttrade_desk_core::live_check::{Alert, Checked, LiveCheck, Word, asked, price_words};
use flinttrade_screens::tracking::{
    Action, Screen, Tone,
    board::{Cell, Table},
    page::{Look, Page},
};
use flinttrade_store::notices::Category;
use flinttrade_view::live_orders::{Bracket, BracketState, ExitKind, UnclearOrder};
use flinttrade_view::{en_in, words::live_orders as w};
use gpui_kit::*;

use crate::{
    app::Desk,
    engine::Reader,
    logbook,
    notices::{Event, Tone as NoticeTone},
    page::{Builder, button, column, noted},
    practice::PracticeDesk,
    screen_host::{self, Mount, ScreenPanel},
    shortcuts::{CloseLiveOrders, LIVE_ORDERS_CONTEXT},
};

/// How often the accounts are read. The engine asks the broker for an order
/// book each time an order is unclear, so not more often.
const POLL: Duration = Duration::from_secs(10);

/// The Live orders that need the person, as last read.
pub struct LiveOrders {
    practice: Entity<PracticeDesk>,
    check: Option<LiveCheck>,
    /// The last read failed; what was read before still shows.
    stale: bool,
    /// What the last word came to: the engine's words, and whether it took
    /// it.
    told: Option<(String, bool)>,
    reading: Option<Task<()>>,
    settling: Option<Task<()>>,
    _poll: Task<()>,
    _subs: Vec<Subscription>,
}

impl LiveOrders {
    /// Follows `practice`'s engine and session.
    pub fn new(practice: Entity<PracticeDesk>, cx: &mut Context<'_, Self>) -> Self {
        let poll = cx.spawn(async move |this, cx| {
            loop {
                let next = this.update(cx, |this: &mut Self, cx| {
                    if this.reading.is_none() && this.settling.is_none() {
                        this.refresh(cx);
                    }
                });
                if next.is_err() {
                    break;
                }
                cx.background_executor().timer(POLL).await;
            }
        });
        // The first Live reading is not left to the next poll, and what was
        // read ends with the session.
        let sub = cx.observe(&practice, |this, _, cx| {
            if !this.live(cx) {
                if this.check.take().is_some() {
                    this.reading = None;
                    cx.notify();
                }
            } else if this.check.is_none() && this.reading.is_none() {
                this.refresh(cx);
            }
        });
        Self {
            practice,
            check: None,
            stale: false,
            told: None,
            reading: None,
            settling: None,
            _poll: poll,
            _subs: vec![sub],
        }
    }

    /// Whether the engine says this session is a Live one.
    fn live(&self, cx: &App) -> bool {
        let reading = self.practice.read(cx).reading();
        reading.and_then(|r| r.claim) == Some(Mode::Live)
    }

    fn reader(&self, cx: &App) -> Option<Reader> {
        self.live(cx)
            .then(|| self.practice.read(cx).engine().read(cx).reader())
            .flatten()
    }

    /// What to warn of, if anything.
    #[must_use]
    pub fn alert(&self) -> Option<Alert> {
        self.check.as_ref()?.alert()
    }

    /// Reads every account now; a read on its way is dropped.
    pub fn refresh(&mut self, cx: &mut Context<'_, Self>) {
        let Some(reader) = self.reader(cx) else {
            return;
        };
        let generation = reader.generation;
        let job = cx
            .background_executor()
            .spawn(async move { reader.client.live_check(&reader.session) });
        self.reading = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.reading = None;
                match result {
                    Ok(check) => {
                        this.stale = false;
                        this.take(check, cx);
                    }
                    Err(error) => {
                        this.stale = true;
                        let engine = this.practice.read(cx).engine().clone();
                        engine.update(cx, |link, cx| link.read_failed(generation, &error, cx));
                    }
                }
                cx.notify();
            });
        }));
    }

    /// Takes a new reading, and says aloud what it warns of when that is
    /// new.
    fn take(&mut self, check: LiveCheck, cx: &mut Context<'_, Self>) {
        let before = self.check.as_ref().map(LiveCheck::alerts);
        let now = check.alerts();
        self.check = Some(check);
        let before = before.unwrap_or_default();
        for alert in now.into_iter().filter(|now| !before.contains(now)) {
            let (words, detail) = (alert.words(), alert.detail());
            let event = Event::new(Category::Safety, NoticeTone::Error, words, detail);
            logbook::note("safety: a Live account needs the person");
            crate::app::say_in_main(event, cx);
        }
    }

    /// Tells the engine the person's word, then reads again.
    fn settle(&mut self, word: Word, cx: &mut Context<'_, Self>) {
        if self.settling.is_some() {
            return;
        }
        let Some(reader) = self.reader(cx) else {
            return;
        };
        let generation = reader.generation;
        self.told = None;
        let job = cx
            .background_executor()
            .spawn(async move { reader.client.settle_order(&reader.session, &word) });
        self.settling = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.settling = None;
                this.told = Some(match result {
                    Ok(Some(Ok(words))) => (words, true),
                    Ok(Some(Err(why))) => (why, false),
                    Ok(None) => (w::SETTLE_LOST.to_owned(), false),
                    Err(error) => {
                        let engine = this.practice.read(cx).engine().clone();
                        engine.update(cx, |link, cx| link.read_failed(generation, &error, cx));
                        (w::SETTLE_LOST.to_owned(), false)
                    }
                });
                // A read from before the word says nothing of it.
                this.reading = None;
                this.refresh(cx);
                cx.notify();
            });
        }));
        cx.notify();
    }
}

/// What the window's buttons post.
mod press {
    pub const AGAIN: &str = "again";
    pub const PICK: &str = "pick:";
    pub const SETTLE: &str = "settle";
    pub const BACK: &str = "back";
    /// The order number of "none of these".
    pub const NONE: &str = "none";
}

/// The word the person is about to give.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Picked {
    word: Word,
    /// What they say, in words.
    says: String,
}

/// The order `id` posted by a button names: `pick:<order>:<row or none>`,
/// both by their place in what is shown.
fn picked(check: &LiveCheck, id: &str) -> Option<Picked> {
    let (order, row) = id.strip_prefix(press::PICK)?.split_once(':')?;
    let (account, order) = check.unclear().nth(order.parse().ok()?)?;
    let found = if row == press::NONE {
        None
    } else {
        let row: usize = row.parse().ok()?;
        Some(order.may_be.get(row)?.order_id.as_str())
    };
    Some(Picked {
        word: Word::of(&account.id, order, found)?,
        says: w::sure(&asked(order), found),
    })
}

/// Whether `word` still speaks of what `check` shows.
fn stands(check: &LiveCheck, word: &Word) -> bool {
    check.unclear().any(|(account, order)| {
        account.id == word.account
            && order.id == word.id
            && Word::of(&account.id, order, word.found.as_deref()).as_ref() == Some(word)
    })
}

/// What the page is drawn from.
struct Shown<'a> {
    check: Option<&'a LiveCheck>,
    stale: bool,
    told: Option<&'a (String, bool)>,
    /// A word is on its way.
    busy: bool,
}

fn page(from: &Shown<'_>, live: bool, picked: Option<&Picked>) -> Page {
    let mut b = Builder::window();
    b.title("title", w::TITLE);
    let check = match from.check {
        _ if !live => {
            b.empty("none", w::NOT_LIVE, w::NOT_LIVE_DETAIL);
            return b.finish();
        }
        Some(LiveCheck::NotLive) => {
            b.empty("none", w::NOT_LIVE, w::NOT_LIVE_DETAIL);
            return b.finish();
        }
        None => {
            b.quiet("reading", if from.stale { w::NOT_READ } else { w::READING });
            return b.finish();
        }
        Some(check) => check,
    };
    if from.stale {
        b.warning("stale", w::NOT_READ);
    }
    if let Some((words, taken)) = from.told {
        b.text(
            "told",
            words.as_str(),
            if *taken { Tone::Good } else { Tone::Warn },
        );
    }
    for (i, (account, why)) in check.unread().enumerate() {
        b.warning(&format!("unread-{i}"), format!("{}: {why}", account.name));
    }
    for (i, loss) in check.losses().enumerate() {
        b.warning(&format!("loss-{i}"), loss.detail());
    }
    let busy = from.busy;
    // Units open with no stop come before everything else.
    let brackets = check.brackets();
    let exits_first = brackets.iter().any(|(_, x)| !x.unprotected.is_zero());
    if exits_first {
        exits(&mut b, &brackets);
    }
    let mut orders = check.unclear().enumerate().peekable();
    let none = orders.peek().is_none();
    if !none {
        b.heading("unclear", w::UNCLEAR, None)
            .quiet("unclear-detail", w::UNCLEAR_DETAIL);
    }
    for (i, (account, order)) in orders {
        let sure = picked.filter(|p| p.word.id == order.id && p.word.account == account.id);
        unclear_order(&mut b, i, &account.name, order, sure, busy);
    }
    if !exits_first {
        exits(&mut b, &brackets);
    }
    if none && brackets.is_empty() && check.unread().next().is_none() {
        if matches!(check, LiveCheck::Accounts(all) if all.is_empty()) {
            b.empty("none", w::NO_ACCOUNT, w::NO_ACCOUNT_DETAIL);
        } else {
            b.empty("none", w::NONE, w::NONE_DETAIL);
        }
    }
    b.controls(
        "foot",
        vec![button(press::AGAIN, w::LOOK_AGAIN, Look::Outline, busy)],
    );
    b.finish()
}

/// The stops and targets that are not done, the ones with units open and no
/// stop said in red.
fn exits(b: &mut Builder, brackets: &[(&Checked, &Bracket)]) {
    if brackets.is_empty() {
        return;
    }
    b.heading("exits", w::EXITS, None)
        .quiet("exits-detail", w::EXITS_DETAIL)
        .table("brackets", bracket_table(brackets));
    if brackets.iter().any(|(_, x)| !x.unprotected.is_zero()) {
        b.text("unprotected", w::UNPROTECTED_DETAIL, Tone::Bad);
    }
}

fn unclear_order(
    b: &mut Builder,
    i: usize,
    account: &str,
    order: &UnclearOrder,
    sure: Option<&Picked>,
    busy: bool,
) {
    let id = |part: &str| format!("{part}-{i}");
    let sent = if order.sent_before_today {
        en_in::date_time(order.sent_at)
    } else {
        en_in::clock(order.sent_at)
    };
    b.rule(&id("rule"))
        .heading(&id("order"), &asked(order), None)
        .quiet(&id("sent"), w::sent(&sent, account));
    if order.sent_before_today {
        b.warning(&id("earlier"), w::EARLIER_DAY);
    }
    if let Some(sure) = sure {
        b.text(&id("says"), sure.says.as_str(), Tone::Plain)
            .warning(&id("sure"), w::ASK_SURE)
            .controls(
                &id("settle"),
                vec![
                    button(press::SETTLE, w::SETTLE, Look::Primary, busy),
                    button(press::BACK, w::BACK, Look::Ghost, busy),
                ],
            );
        return;
    }
    let change = order.order_id.is_some();
    let open = order.can_settle && !busy;
    let question = match (order.may_be.is_empty(), change) {
        (true, _) => w::NO_LIKE_IT,
        (false, true) => w::STANDS,
        (false, false) => w::WHICH,
    };
    b.text(&id("which"), question, Tone::Plain);
    if !order.can_settle {
        b.quiet(&id("soon"), w::TOO_SOON);
    }
    if !order.may_be.is_empty() {
        let rows = order.may_be.iter().enumerate().map(|(row, o)| {
            let units = |n: Option<Decimal>| {
                n.map_or_else(
                    || flinttrade_view::words::desk::NO_VALUE.to_owned(),
                    |n| en_in::number(n, 0),
                )
            };
            let price = o.price.filter(|p| !p.is_zero()).map(price_words);
            let words = w::order(
                o.action == "BUY",
                &units(o.quantity),
                &o.symbol,
                price.as_deref(),
            );
            let pick = if open {
                let label = if change { w::SEEN } else { w::THIS_ONE };
                Cell::press(label, format!("{}{i}:{row}", press::PICK))
            } else {
                Cell::plain("")
            };
            vec![
                Cell::plain(words),
                Cell::plain(units(o.filled)),
                Cell::plain(o.status.as_str()),
                Cell::toned(o.order_id.as_str(), Tone::Muted),
                pick,
            ]
        });
        b.table(
            &id("may-be"),
            Table {
                columns: vec![
                    column(w::ORDER, 260.0, true),
                    column(w::FILLED, 80.0, false),
                    column(w::STATUS, 130.0, false),
                    column(w::NUMBER, 170.0, false),
                    column("", 130.0, false),
                ],
                rows: rows.collect(),
            },
        );
    }
    let label = if order.may_be.is_empty() {
        w::NOT_PLACED
    } else {
        w::NONE_OF_THESE
    };
    // The order a change was for is there, so "none" is no answer to it.
    if !change || order.may_be.is_empty() {
        b.controls(
            &id("none"),
            vec![button(
                &format!("{}{i}:{}", press::PICK, press::NONE),
                label,
                Look::Outline,
                !open,
            )],
        );
    }
}

fn bracket_table(brackets: &[(&Checked, &Bracket)]) -> Table {
    let rows = brackets.iter().map(|(account, x)| {
        let price = match x.exit {
            ExitKind::StopLoss if !x.trigger_price.is_zero() => x.trigger_price,
            _ => x.price,
        };
        let tone = match x.state {
            BracketState::Unprotected | BracketState::Unclear => Tone::Bad,
            BracketState::Protected => Tone::Good,
            BracketState::Waiting => Tone::Plain,
        };
        // The entry is on the other side of its exit.
        let entry = w::order(
            x.exit_action != "BUY",
            &en_in::number(x.quantity, 0),
            &x.symbol,
            None,
        );
        vec![
            noted(entry, Some(account.name.clone()), Tone::Plain),
            Cell::plain(en_in::number(x.filled, 0)),
            Cell::plain(w::exit(x.exit, &price_words(price))),
            noted(
                w::state(x.state, &en_in::number(x.unprotected, 0)),
                x.code.as_deref().map(|code| w::trouble(code).to_owned()),
                tone,
            ),
        ]
    });
    Table {
        columns: vec![
            column(w::ORDER, 240.0, true),
            column(w::FILLED, 80.0, false),
            column(w::EXIT, 170.0, false),
            column(w::STATE, 300.0, false),
        ],
        rows: rows.collect(),
    }
}

/// The window's root view.
pub struct LiveOrdersView {
    desk: Entity<Desk>,
    orders: Entity<LiveOrders>,
    picked: Option<Picked>,
    focus: FocusHandle,
    /// Its NSH surface, made on the first draw.
    mount: Option<Mount>,
    _subs: Vec<Subscription>,
}

impl LiveOrdersView {
    /// The window on the running desk.
    pub fn new(desk: Entity<Desk>, window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
        let appearance = desk.read(cx).appearance.clone();
        let orders = desk.read(cx).live_orders.clone();
        let subs = vec![
            cx.observe(&appearance, |_, _, cx| cx.notify()),
            // The broker's list may have changed under the person's pick:
            // they are then asked again.
            cx.observe(&orders, |this: &mut Self, orders, cx| {
                let check = orders.read(cx).check.as_ref();
                if let Some(picked) = &this.picked
                    && !check.is_some_and(|check| stands(check, &picked.word))
                {
                    this.picked = None;
                }
                cx.notify();
            }),
        ];
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        orders.update(cx, LiveOrders::refresh);
        Self {
            desk,
            orders,
            picked: None,
            focus,
            mount: None,
            _subs: subs
                .into_iter()
                .chain(crate::practice_frame::follow(cx))
                .collect(),
        }
    }

    fn press(&mut self, id: &str, cx: &mut Context<'_, Self>) {
        match id {
            press::AGAIN => self.orders.update(cx, LiveOrders::refresh),
            press::BACK => self.picked = None,
            press::SETTLE => {
                if let Some(picked) = self.picked.take() {
                    self.orders.update(cx, |o, cx| o.settle(picked.word, cx));
                }
            }
            id => {
                let found = self
                    .orders
                    .read(cx)
                    .check
                    .as_ref()
                    .and_then(|check| picked(check, id));
                if found.is_some() {
                    self.picked = found;
                }
            }
        }
        cx.notify();
    }
}

impl ScreenPanel for LiveOrdersView {
    fn screen(&self, cx: &App) -> Screen {
        let orders = self.orders.read(cx);
        let shown = Shown {
            check: orders.check.as_ref(),
            stale: orders.stale,
            told: orders.told.as_ref(),
            busy: orders.settling.is_some(),
        };
        let page = page(&shown, orders.live(cx), self.picked.as_ref());
        Screen::Page(Box::new(page))
    }

    fn act(&mut self, action: Action, _: &mut Window, cx: &mut Context<'_, Self>) {
        if let Action::Press { id } = action {
            self.press(&id, cx);
        }
    }
}

impl Focusable for LiveOrdersView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}

impl Render for LiveOrdersView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let appearance = self.desk.read(cx).appearance.clone();
        let theme = appearance.read(cx).look.theme;
        let look = crate::practice_frame::current(theme, cx);
        let mut mount = self.mount.take();
        let shown = screen_host::mounted(self, &mut mount, &appearance, w::TITLE, window, cx);
        self.mount = mount;
        let content = div()
            .id("live-orders")
            .key_context(LIVE_ORDERS_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|_, _: &CloseLiveOrders, window, _| window.remove_window()))
            .size_full()
            .child(shown)
            .into_any_element();
        crate::practice_frame::frame(content, look)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::client::AccountId;
    use flinttrade_screens::tracking::page::{Control, Part};
    use flinttrade_view::live_orders::{Brackets, UnclearOrders};
    use serde_json::{Value, json};

    fn order(rows: &[&str], extra: &Value) -> UnclearOrder {
        let mut one = json!({
            "id": "a-1", "operation": "place_order", "sent_at": "2026-12-30T10:41:00+05:30",
            "orders": [{"symbol": "SBIN", "exchange": "NSE", "action": "BUY",
                "quantity": "10", "price": "812.50"}],
            "order_id": null, "sent_before_today": false, "can_settle": true,
            "may_be": rows.iter().map(|id| json!({"order_id": id, "symbol": "SBIN",
                "action": "BUY", "quantity": 10, "filled": 0, "price": "812.50",
                "status": "OPEN"})).collect::<Vec<_>>()});
        for (key, value) in extra.as_object().expect("object") {
            one[key] = value.clone();
        }
        let read: UnclearOrders = serde_json::from_value(json!({"unclear": [one]})).expect("read");
        read.unclear.into_iter().next().expect("one")
    }

    fn check(unclear: Vec<UnclearOrder>, brackets: Vec<Bracket>) -> LiveCheck {
        LiveCheck::Accounts(vec![Checked {
            id: AccountId {
                adapter: "upstox".into(),
                account: "A1".into(),
            },
            name: "Main".into(),
            unclear,
            brackets,
            loss_close: None,
            missing: None,
        }])
    }

    fn shown(check: &LiveCheck, sure: Option<&Picked>) -> Page {
        let what = Shown {
            check: Some(check),
            stale: false,
            told: None,
            busy: false,
        };
        page(&what, true, sure)
    }

    /// Every button that can be pressed, in rows and out of them.
    fn open_buttons(page: &Page) -> Vec<String> {
        let mut ids = Vec::new();
        for block in &page.blocks {
            match &block.part {
                Part::Controls { controls } => {
                    ids.extend(controls.iter().filter_map(|c| match c {
                        Control::Button { id, disabled, .. } if !disabled => Some(id.clone()),
                        _ => None,
                    }))
                }
                Part::Table { table } => ids.extend(
                    table
                        .rows
                        .iter()
                        .flatten()
                        .filter_map(|cell| cell.press.clone()),
                ),
                _ => {}
            }
        }
        ids
    }

    #[::core::prelude::v1::test]
    fn an_unclear_order_is_settled_only_after_a_second_press() {
        let check = check(vec![order(&["7", "8"], &json!({}))], vec![]);
        let first = shown(&check, None);
        assert_eq!(
            open_buttons(&first),
            ["pick:0:0", "pick:0:1", "pick:0:none", "again"]
        );
        let sure = picked(&check, "pick:0:1").expect("picked");
        assert_eq!(sure.word.found.as_deref(), Some("8"));
        assert_eq!(sure.word.seen, ["7", "8"]);
        assert_eq!(
            open_buttons(&shown(&check, Some(&sure))),
            ["settle", "back", "again"]
        );
        assert_eq!(
            picked(&check, "pick:0:none").expect("picked").word.found,
            None
        );
        assert_eq!(picked(&check, "pick:0:2"), None);
        assert_eq!(picked(&check, "pick:1:0"), None);
    }

    #[::core::prelude::v1::test]
    fn a_pick_ends_when_the_brokers_list_changes_under_it() {
        let before = check(vec![order(&["7"], &json!({}))], vec![]);
        let word = picked(&before, "pick:0:none").expect("picked").word;
        assert!(stands(&before, &word));
        let after = check(vec![order(&["7", "9"], &json!({}))], vec![]);
        assert!(!stands(&after, &word));
        assert!(!stands(&check(vec![], vec![]), &word));
    }

    #[::core::prelude::v1::test]
    fn nothing_is_settled_too_soon_and_a_cancel_offers_only_how_it_stands() {
        let soon = check(vec![order(&["7"], &json!({"can_settle": false}))], vec![]);
        assert_eq!(open_buttons(&shown(&soon, None)), ["again"]);
        let cancel = json!({"operation": "cancel_order", "order_id": "7"});
        let cancel = check(vec![order(&["7"], &cancel)], vec![]);
        assert_eq!(open_buttons(&shown(&cancel, None)), ["pick:0:0", "again"]);
    }

    #[::core::prelude::v1::test]
    fn units_with_no_stop_are_said_in_red_and_first() {
        let bracket = |state: &str, open: i64| {
            json!({"id": state, "symbol": "SBIN",
            "exchange": "NSE", "exit_action": "SELL", "exit": "stop_loss", "price": "790",
            "trigger_price": "800", "quantity": 10, "filled": 10, "unprotected": open,
            "state": state, "code": "exit_rejected"})
        };
        let read: Brackets = serde_json::from_value(
            json!({"brackets": [bracket("protected", 0), bracket("unprotected", 10)]}),
        )
        .expect("read");
        let page = shown(&check(vec![order(&[], &json!({}))], read.brackets), None);
        let at = |id: &str| page.blocks.iter().position(|b| b.id == id).expect("block");
        assert!(at("brackets") < at("unclear"));
        let table = page.blocks.iter().find_map(|b| match &b.part {
            Part::Table { table } => Some(table),
            _ => None,
        });
        let row = &table.expect("table").rows[0];
        assert_eq!(row[0].text, "Buy 10 SBIN");
        assert_eq!(row[2].text, "Stop at ₹800.00");
        assert_eq!(row[3].text, "10 units with no stop or target");
        assert_eq!(row[3].tone, Tone::Bad);
        assert_eq!(row[3].note.as_deref(), Some("The exchange refused it."));
        assert!(page.blocks.iter().any(|b| b.id == "unprotected"));
    }

    #[::core::prelude::v1::test]
    fn an_account_the_loss_limit_closed_is_said() {
        let mut check = check(vec![], vec![]);
        assert!(!shown(&check, None).blocks.iter().any(|b| b.id == "loss-0"));
        if let LiveCheck::Accounts(all) = &mut check {
            all[0].loss_close = Some(flinttrade_view::live_orders::LossClose::Done);
        }
        assert!(shown(&check, None).blocks.iter().any(|b| b.id == "loss-0"));
    }

    #[::core::prelude::v1::test]
    fn the_window_sends_no_order_and_names_no_route() {
        let source = include_str!("live_orders_window.rs");
        let code = source.split("#[cfg(test)]").next().expect("code");
        for banned in ["order_gate", "place_", "exit-all", "/api/"] {
            assert!(!code.contains(banned), "uses {banned}");
        }
    }
}
