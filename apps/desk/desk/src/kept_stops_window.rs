//! The Stops at your broker window: which stop each open Live position has,
//! what the broker keeps for days, and leaving or cancelling one
//! ([`flinttrade_desk_core::kept_stops`]).
//!
//! [`KeptStops`] reads them while the engine says the session is a Live
//! one; the Positions widget and the quit question show what it found. A
//! stop goes only after a second press, on words that say what it would do,
//! and once: a lost answer is said, never sent again.

use std::time::Duration;

use flinttrade_core::{Decimal, codes::Mode};
use flinttrade_desk_core::cancel_order::CancelAnswer;
use flinttrade_desk_core::kept_stops::{
    CancelKept, Cover, Faults, Form, KeptAccount, KeptCheck, Leave, LeaveAnswer, cover, key, until,
    wakes, would_wake,
};
use flinttrade_desk_core::loss_exit::{self, Told, Turn};
use flinttrade_screens::tracking::{
    Action, Screen, Tone,
    board::{Cell, Table},
    page::{Field, Look, NotedField, Page},
};
use flinttrade_view::live_orders::{CoveredPosition, Keeps, KeptExits, WaitingState};
use flinttrade_view::{en_in, words::kept_stops as w, words::loss_exit as lw};
use gpui_kit::*;

use crate::{
    app::Desk,
    engine::{
        Reader,
        client::{AccountId, LinkError},
    },
    logbook,
    page::{Builder, button, column, noted, state_tone},
    practice::PracticeDesk,
    screen_host::{self, Mount, ScreenPanel},
    shortcuts::{CloseLiveOrders, LIVE_ORDERS_CONTEXT},
};

/// How often the accounts are read. The engine asks the broker for three
/// lists each time, so not more often.
const POLL: Duration = Duration::from_secs(30);

/// A position on an account, by its [`key`].
type At = (AccountId, String);

/// The kept stops, as last read, and what is on its way.
pub struct KeptStops {
    practice: Entity<PracticeDesk>,
    check: Option<KeptCheck>,
    /// The last read failed; what was read before still shows.
    stale: bool,
    /// What the last press came to, line by line, and whether it was done.
    told: Option<(Vec<String>, bool)>,
    /// The position the window is opened for.
    wanted: Option<At>,
    reading: Option<Task<()>>,
    sending: Option<Task<()>>,
    _poll: Task<()>,
    _subs: Vec<Subscription>,
}

/// What a second press sends.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Send {
    Leave(Leave),
    Cancel(CancelKept),
    LossExit(Turn),
}

impl KeptStops {
    /// Follows `practice`'s engine and session.
    pub fn new(practice: Entity<PracticeDesk>, cx: &mut Context<'_, Self>) -> Self {
        let poll = cx.spawn(async move |this, cx| {
            loop {
                let next = this.update(cx, |this: &mut Self, cx| {
                    if this.reading.is_none() && this.sending.is_none() {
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
                if this.check.take().is_some() || this.stale {
                    this.stale = false;
                    this.reading = None;
                    this.told = None;
                    cx.notify();
                }
            } else if this.check.is_none() && this.reading.is_none() && !this.stale {
                this.refresh(cx);
            }
        });
        Self {
            practice,
            check: None,
            stale: false,
            told: None,
            wanted: None,
            reading: None,
            sending: None,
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

    /// How the position `named` on `account` is covered, once it was read.
    #[must_use]
    pub fn cover(&self, account: &AccountId, named: &str) -> Option<Cover> {
        let (position, can) = self.check.as_ref()?.position(account, named)?;
        Some(cover(position, can))
    }

    /// Whether `account` was read, so that a column of stops can show.
    #[must_use]
    pub fn knows(&self, account: &AccountId) -> bool {
        self.check.as_ref().is_some_and(|c| c.of(account).is_some())
    }

    /// What the quit question says of positions with no stop at the broker.
    #[must_use]
    pub fn before_quitting(&self, cx: &App) -> Vec<String> {
        said_before_quitting(self.live(cx), self.check.as_ref(), self.stale)
    }

    /// Has the window open on the form for a position.
    pub fn want(&mut self, at: At, cx: &mut Context<'_, Self>) {
        self.wanted = Some(at);
        cx.notify();
    }

    /// Reads every account now; a read on its way is dropped.
    pub fn refresh(&mut self, cx: &mut Context<'_, Self>) {
        let Some(reader) = self.reader(cx) else {
            return;
        };
        let generation = reader.generation;
        let job = cx
            .background_executor()
            .spawn(async move { reader.client.kept_exits(&reader.session) });
        self.reading = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.reading = None;
                match result {
                    Ok(check) => {
                        this.stale = false;
                        this.check = Some(check);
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

    /// Sends one press, then reads again.
    fn send(&mut self, what: Send, cx: &mut Context<'_, Self>) {
        if self.sending.is_some() {
            return;
        }
        let Some(reader) = self.reader(cx) else {
            self.told = Some((vec![w::NOT_SENT.to_owned()], false));
            cx.notify();
            return;
        };
        let generation = reader.generation;
        self.told = None;
        logbook::note(match what {
            Send::Leave(_) => "stops: asked to leave one with the broker",
            Send::Cancel(_) => "stops: asked to cancel one at the broker",
            Send::LossExit(_) => "stops: asked to turn the broker's daily loss exit on or off",
        });
        let job =
            cx.background_executor().spawn(async move {
                match what {
                    Send::Leave(leave) => reader
                        .client
                        .leave_exit(&reader.session, &leave)
                        .map(told_of_leave),
                    Send::Cancel(cancel) => reader
                        .client
                        .cancel_kept(&reader.session, &cancel)
                        .map(told_of_cancel),
                    Send::LossExit(turn) => reader
                        .client
                        .turn_loss_exit(&reader.session, &turn)
                        .map(|answer| {
                            let (words, done) = loss_exit::told_of_turn(turn.on, answer);
                            (vec![words], done)
                        }),
                }
            });
        self.sending = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.sending = None;
                this.told = Some(result.unwrap_or_else(|error: LinkError| {
                    let engine = this.practice.read(cx).engine().clone();
                    engine.update(cx, |link, cx| link.read_failed(generation, &error, cx));
                    (vec![w::NOT_SENT.to_owned()], false)
                }));
                // A read from before the press says nothing of it.
                this.reading = None;
                this.refresh(cx);
                cx.notify();
            });
        }));
        cx.notify();
    }
}

/// What the quit question says, given whether the session is Live, what was
/// read, and whether the last read failed.
fn said_before_quitting(live: bool, check: Option<&KeptCheck>, stale: bool) -> Vec<String> {
    match check {
        _ if !live => Vec::new(),
        Some(check) if !stale => check.before_quitting(),
        // What it showed before may have changed.
        _ => vec![w::QUIT_NOT_READ.to_owned()],
    }
}

fn told_of_leave(answer: LeaveAnswer) -> (Vec<String>, bool) {
    match answer {
        LeaveAnswer::Left(lines) => (lines, true),
        LeaveAnswer::Refused(why) => (vec![why], false),
        LeaveAnswer::Unknown => (vec![w::LOST.to_owned()], false),
    }
}

fn told_of_cancel(answer: CancelAnswer) -> (Vec<String>, bool) {
    let (words, done) = match answer {
        CancelAnswer::Cancelled => (w::CANCELLED.to_owned(), true),
        CancelAnswer::Asked => (w::CANCEL_ASKED.to_owned(), true),
        CancelAnswer::Refused(why) => (why, false),
        CancelAnswer::Unknown => (w::CANCEL_LOST.to_owned(), false),
    };
    (vec![words], done)
}

/// What the window's buttons and boxes post.
mod press {
    pub const AGAIN: &str = "again";
    pub const ADD: &str = "add:";
    pub const CANCEL: &str = "cancel:";
    pub const DROP: &str = "drop:";
    /// The broker's own daily loss exit, on and off.
    pub const LOSS_ON: &str = "loss-on:";
    pub const LOSS_OFF: &str = "loss-off:";
    pub const REVIEW: &str = "review";
    pub const SEND: &str = "send";
    pub const BACK: &str = "back";
    pub const STOP: &str = "stop";
    pub const TARGET: &str = "target";
    pub const QUANTITY: &str = "quantity";
}

/// What the person is doing in the window.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
enum Step {
    /// Looking at the list.
    #[default]
    List,
    /// Filling in the form for a position.
    Form {
        at: At,
        form: Form,
        faults: Faults,
        /// Which filling-in this is, so that the boxes take its values.
        turn: u64,
    },
    /// Asked whether to send it. `back` is where Back goes.
    Sure {
        send: Send,
        says: String,
        back: Box<Self>,
    },
}

/// What the page is drawn from.
struct Shown<'a> {
    live: bool,
    check: Option<&'a KeptCheck>,
    stale: bool,
    told: Option<&'a (Vec<String>, bool)>,
    /// A press is on its way.
    busy: bool,
}

/// The two places in `id` after `prefix`: an account's and a row's.
fn places(id: &str, prefix: &str) -> Option<(usize, usize)> {
    let (account, row) = id.strip_prefix(prefix)?.split_once(':')?;
    Some((account.parse().ok()?, row.parse().ok()?))
}

/// The account in the place `n` and what was read of it.
fn account_at(check: &KeptCheck, n: usize) -> Option<(&KeptAccount, &KeptExits)> {
    let account = check.accounts().get(n)?;
    Some((account, account.read.as_ref().ok()?))
}

/// The form for the position `at`, when a stop can be left for it.
fn form_for(check: &KeptCheck, at: At, turn: u64) -> Option<Step> {
    let (position, can) = check.position(&at.0, &at.1)?;
    cover(position, can).can_add.then(|| Step::Form {
        form: Form::of(position),
        faults: Faults::default(),
        at,
        turn,
    })
}

/// The order `side` of `units` in a contract, in words.
fn order(side: &str, units: Decimal, symbol: &str) -> String {
    let buy = side == "BUY";
    flinttrade_view::words::live_orders::order(buy, &en_in::number(units, 0), symbol, None)
}

/// Where the press `id` on the list goes.
fn picked(check: &KeptCheck, id: &str, turn: u64) -> Option<Step> {
    let sure = |account: &KeptAccount, order_id: &str, words: String| Step::Sure {
        send: Send::Cancel(CancelKept {
            account: account.id.clone(),
            order_id: order_id.to_owned(),
        }),
        says: w::cancel_sure(&words),
        back: Box::new(Step::List),
    };
    for (prefix, on) in [(press::LOSS_ON, true), (press::LOSS_OFF, false)] {
        if let Some(a) = id.strip_prefix(prefix) {
            let account = check.accounts().get(a.parse::<usize>().ok()?)?;
            return Some(Step::Sure {
                send: Send::LossExit(Turn {
                    account: account.id.clone(),
                    on,
                }),
                says: if on {
                    lw::sure_on(&account.name)
                } else {
                    lw::sure_off(&account.name)
                },
                back: Box::new(Step::List),
            });
        }
    }
    if let Some((a, row)) = places(id, press::ADD) {
        let (account, read) = account_at(check, a)?;
        let p = read.positions.get(row)?;
        let at = (account.id.clone(), key(&p.symbol, &p.exchange, &p.product));
        return form_for(check, at, turn);
    }
    if let Some((a, row)) = places(id, press::CANCEL) {
        let (account, read) = account_at(check, a)?;
        let kept = read.kept.as_ref()?.get(row)?;
        let words = format!(
            "{}, {}",
            order(&kept.action, kept.quantity, &kept.symbol),
            wakes(kept)
        );
        return Some(sure(account, &kept.order_id, words));
    }
    let (a, row) = places(id, press::DROP)?;
    let (account, read) = account_at(check, a)?;
    let waiting = read.waiting.get(row)?;
    let words = format!(
        "{}, {}",
        order(&waiting.action, waiting.quantity, &waiting.symbol),
        would_wake(waiting)
    );
    Some(sure(account, &waiting.order_id, words))
}

fn page(from: &Shown<'_>, step: &Step) -> Page {
    let mut b = Builder::window();
    b.title("title", w::TITLE).quiet("detail", w::DETAIL);
    let check = match from.check {
        _ if !from.live => {
            b.empty("none", w::NOT_LIVE, w::NOT_LIVE_DETAIL);
            return b.finish();
        }
        Some(KeptCheck::NotLive) => {
            b.empty("none", w::NOT_LIVE, w::NOT_LIVE_DETAIL);
            return b.finish();
        }
        None if from.stale => {
            b.warning("stale", w::NOT_READ);
            again(&mut b, from.busy);
            return b.finish();
        }
        None => {
            b.quiet("reading", w::READING);
            return b.finish();
        }
        Some(check) => check,
    };
    match step {
        Step::List => list(&mut b, check, from),
        Step::Form {
            at,
            form,
            faults,
            turn,
        } => {
            if let Some((position, can)) = check.position(&at.0, &at.1) {
                let name = check.accounts().iter().find(|a| a.id == at.0);
                let name = name.map_or("", |a| a.name.as_str());
                fill_in(&mut b, position, can, name, form, faults, *turn);
            }
        }
        Step::Sure { send, says, .. } => {
            b.text("says", says.as_str(), Tone::Plain);
            let yes = match send {
                Send::Leave(leave) => {
                    let can = check.of(&leave.account).map(|read| read.can);
                    if leave.stop.is_some() && can.is_some_and(|can| !can.own_limit) {
                        b.warning("no-room", w::NO_ROOM);
                    }
                    b.quiet("alone", w::ALONE);
                    w::LEAVE
                }
                Send::Cancel(_) => w::CANCEL_YES,
                Send::LossExit(turn) if turn.on => lw::YES_ON,
                Send::LossExit(_) => lw::YES_OFF,
            };
            b.controls(
                "sure",
                vec![
                    button(press::SEND, yes, Look::Primary, from.busy),
                    button(press::BACK, w::BACK, Look::Ghost, from.busy),
                ],
            );
        }
    }
    b.finish()
}

fn again(b: &mut Builder, busy: bool) {
    let words = flinttrade_view::words::live_orders::LOOK_AGAIN;
    b.controls(
        "foot",
        vec![button(press::AGAIN, words, Look::Outline, busy)],
    );
}

/// The form for `position`.
fn fill_in(
    b: &mut Builder,
    position: &CoveredPosition,
    can: Keeps,
    account: &str,
    form: &Form,
    faults: &Faults,
    turn: u64,
) {
    b.heading("for", &w::for_position(&position.symbol, account), None);
    let field = |id: &str, label: &str, value: &str, error: &Option<String>| NotedField {
        id: id.to_owned(),
        field: Field {
            label: Some(label.to_owned()),
            value: Some(value.to_owned()),
            numeric: true,
            error: error.clone(),
            submit: Some(press::REVIEW.to_owned()),
            reset: turn,
            first: id == press::STOP,
            ..Field::default()
        },
        note: None,
    };
    b.pair(
        "prices",
        vec![
            field(press::STOP, w::STOP_PRICE, &form.stop, &faults.stop),
            field(press::TARGET, w::TARGET_PRICE, &form.target, &faults.target),
        ],
    );
    let mut count = field(
        press::QUANTITY,
        w::QUANTITY,
        &form.quantity,
        &faults.quantity,
    );
    count.note = Some(w::of_open(&en_in::number(position.quantity.abs(), 0)));
    b.pair("units", vec![count]);
    if !can.pair {
        b.quiet("one-only", w::ONE_ONLY);
    }
    b.controls(
        "form",
        vec![
            button(press::REVIEW, w::REVIEW, Look::Primary, false),
            button(press::BACK, w::BACK, Look::Ghost, false),
        ],
    );
}

fn list(b: &mut Builder, check: &KeptCheck, from: &Shown<'_>) {
    if from.stale {
        b.warning("stale", w::NOT_READ);
    }
    if from.busy {
        b.quiet("sending", w::SENDING);
    }
    if let Some((lines, done)) = from.told {
        for (i, line) in lines.iter().enumerate() {
            // What follows the first is what to know about it.
            let tone = if *done && i == 0 {
                Tone::Good
            } else {
                Tone::Warn
            };
            b.text(&format!("told-{i}"), line.as_str(), tone);
        }
    }
    if check.accounts().is_empty() {
        let words = flinttrade_view::words::live_orders::NO_ACCOUNT;
        let detail = flinttrade_view::words::live_orders::NO_ACCOUNT_DETAIL;
        b.empty("none", words, detail);
    }
    let mut kept_any = false;
    for (a, account) in check.accounts().iter().enumerate() {
        let id = |part: &str| format!("{part}-{a}");
        b.heading(&id("account"), &account.name, None);
        let read = match &account.read {
            Ok(read) => read,
            Err(why) => {
                b.warning(&id("unread"), why.as_str());
                daily_loss(b, a, account, from.busy);
                continue;
            }
        };
        if !read.can.one {
            b.quiet(&id("cannot"), w::cannot(&account.name));
        }
        if read.positions.is_empty() {
            b.quiet(&id("no-positions"), w::NONE_OPEN);
        } else {
            b.table(&id("positions"), positions(a, read, from.busy));
        }
        let kept = kept_table(a, read, from.busy);
        if !kept.rows.is_empty() {
            kept_any = true;
            b.text(&id("kept-heading"), w::KEPT, Tone::Plain)
                .table(&id("kept"), kept);
        }
        daily_loss(b, a, account, from.busy);
    }
    if kept_any {
        b.quiet("alone", w::ALONE);
    }
    again(b, from.busy);
}

/// The broker's own daily loss exit on the account in the place `a`, where
/// the broker has one.
fn daily_loss(b: &mut Builder, a: usize, account: &KeptAccount, busy: bool) {
    let id = |part: &str| format!("{part}-{a}");
    let told = match &account.loss_exit {
        Told::None => return,
        Told::Refused(why) => {
            b.text(&id("loss-title"), lw::TITLE, Tone::Plain)
                .warning(&id("loss"), why.as_str());
            return;
        }
        Told::Stands(told) => told,
    };
    let (words, tone) = loss_exit::standing(told);
    let (label, press) = if told.asked_for {
        (lw::TURN_OFF, press::LOSS_OFF)
    } else {
        (lw::TURN_ON, press::LOSS_ON)
    };
    b.text(&id("loss-title"), lw::TITLE, Tone::Plain)
        .text(&id("loss"), words, state_tone(tone))
        .quiet(&id("loss-detail"), lw::DETAIL)
        .controls(
            &id("loss-turn"),
            vec![button(&format!("{press}{a}"), label, Look::Outline, busy)],
        );
}

fn positions(a: usize, read: &KeptExits, busy: bool) -> Table {
    let rows = read.positions.iter().enumerate().map(|(row, p)| {
        let cover = cover(p, read.can);
        let elsewhere = p.not_known.is_some_and(|units| units > 0);
        vec![
            noted(
                p.symbol.as_str(),
                Some(format!("{} {}", p.product, p.exchange)),
                Tone::Plain,
            ),
            Cell::plain(en_in::number(p.quantity, 0)),
            noted(
                cover.words,
                elsewhere.then(|| w::ELSEWHERE.to_owned()),
                if cover.open { Tone::Bad } else { Tone::Plain },
            ),
            if cover.can_add && !busy {
                Cell::press(w::ADD, format!("{}{a}:{row}", press::ADD))
            } else {
                Cell::plain("")
            },
        ]
    });
    Table {
        columns: vec![
            column(w::POSITION, 200.0, true),
            column(w::UNITS, 80.0, false),
            column(w::STOP, 300.0, false),
            column("", 110.0, false),
        ],
        rows: rows.collect(),
    }
}

fn kept_table(a: usize, read: &KeptExits, busy: bool) -> Table {
    let cancel = |prefix: &str, row: usize| {
        if busy {
            Cell::plain("")
        } else {
            Cell::press(w::CANCEL, format!("{prefix}{a}:{row}"))
        }
    };
    let kept = read.kept.iter().flatten().enumerate().map(|(row, kept)| {
        let from = if kept.placed_here { w::OURS } else { w::THEIRS };
        vec![
            noted(
                order(&kept.action, kept.quantity, &kept.symbol),
                Some(from.to_owned()),
                Tone::Plain,
            ),
            Cell::plain(wakes(kept)),
            Cell::plain(kept.expires_at.as_deref().map(until).unwrap_or_default()),
            cancel(press::CANCEL, row),
        ]
    });
    let waiting = read.waiting.iter().enumerate().map(|(row, one)| {
        let (why, settled) = match one.state {
            WaitingState::NotPlaced => (w::NOT_PLACED, true),
            WaitingState::Unclear => (w::UNCLEAR, false),
        };
        vec![
            noted(
                order(&one.action, one.quantity, &one.symbol),
                Some(why.to_owned()),
                Tone::Warn,
            ),
            Cell::plain(would_wake(one)),
            Cell::plain(""),
            // One nobody knows of has no number at the broker to cancel by.
            if settled {
                cancel(press::DROP, row)
            } else {
                Cell::plain("")
            },
        ]
    });
    Table {
        columns: vec![
            column(w::ORDER, 240.0, true),
            column(w::PRICES, 200.0, false),
            column(w::UNTIL, 110.0, false),
            column("", 80.0, false),
        ],
        rows: kept.chain(waiting).collect(),
    }
}

/// The window's root view.
pub struct KeptStopsView {
    desk: Entity<Desk>,
    stops: Entity<KeptStops>,
    step: Step,
    turn: u64,
    focus: FocusHandle,
    /// Its NSH surface, made on the first draw.
    mount: Option<Mount>,
    _subs: Vec<Subscription>,
}

impl KeptStopsView {
    /// The window on the running desk.
    pub fn new(desk: Entity<Desk>, window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
        let appearance = desk.read(cx).appearance.clone();
        let stops = desk.read(cx).kept_stops.clone();
        let subs = vec![
            cx.observe(&appearance, |_, _, cx| cx.notify()),
            cx.observe(&stops, |this: &mut Self, _, cx| {
                this.follow(cx);
                cx.notify();
            }),
        ];
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        stops.update(cx, |stops, cx| {
            stops.told = None;
            stops.refresh(cx);
        });
        let mut view = Self {
            desk,
            stops,
            step: Step::List,
            turn: 0,
            focus,
            mount: None,
            _subs: subs
                .into_iter()
                .chain(crate::practice_frame::follow(cx))
                .collect(),
        };
        view.follow(cx);
        view
    }

    /// Goes to the position the window was opened for, and leaves the form
    /// of one that is no longer open.
    fn follow(&mut self, cx: &mut Context<'_, Self>) {
        let turn = self.turn + 1;
        let next = self.stops.update(cx, |stops, _| {
            let check = stops.check.as_ref()?;
            let at = stops.wanted.take()?;
            form_for(check, at, turn)
        });
        if let Some(next) = next {
            self.turn = turn;
            self.step = next;
            return;
        }
        let stops = self.stops.read(cx);
        let stands = |at: &At| {
            let check = stops.check.as_ref();
            check.is_some_and(|check| check.position(&at.0, &at.1).is_some())
        };
        if matches!(&self.step, Step::Form { at, .. } if !stands(at)) {
            self.step = Step::List;
        }
    }

    fn press(&mut self, id: &str, cx: &mut Context<'_, Self>) {
        match id {
            press::AGAIN => self.stops.update(cx, KeptStops::refresh),
            press::BACK => {
                self.step = match std::mem::take(&mut self.step) {
                    Step::Sure { back, .. } => *back,
                    _ => Step::List,
                };
                // The boxes take what was typed before.
                if let Step::Form { turn, .. } = &mut self.step {
                    self.turn += 1;
                    *turn = self.turn;
                }
            }
            press::REVIEW => self.review(cx),
            press::SEND => {
                if let Step::Sure { send, .. } = std::mem::take(&mut self.step) {
                    self.stops.update(cx, |stops, cx| stops.send(send, cx));
                }
            }
            id => {
                let turn = self.turn + 1;
                let check = self.stops.read(cx).check.as_ref();
                if let Some(next) = check.and_then(|check| picked(check, id, turn)) {
                    self.turn = turn;
                    self.step = next;
                }
            }
        }
        cx.notify();
    }

    /// Reads the form, and asks whether to send it when nothing is wrong.
    fn review(&mut self, cx: &App) {
        let Step::Form {
            at, form, faults, ..
        } = &mut self.step
        else {
            return;
        };
        let check = self.stops.read(cx).check.as_ref();
        let Some((position, can)) = check.and_then(|c| c.position(&at.0, &at.1)) else {
            return;
        };
        match form.read(&at.0, position, can) {
            Err(why) => *faults = why,
            Ok(leave) => {
                *faults = Faults::default();
                self.step = Step::Sure {
                    says: leave.says(),
                    send: Send::Leave(leave),
                    back: Box::new(self.step.clone()),
                };
            }
        }
    }

    fn typed(&mut self, id: &str, text: String) {
        if let Step::Form { form, faults, .. } = &mut self.step {
            match id {
                press::STOP => form.stop = text,
                press::TARGET => form.target = text,
                press::QUANTITY => form.quantity = text,
                _ => return,
            }
            // They told of what was there before.
            *faults = Faults::default();
        }
    }
}

impl ScreenPanel for KeptStopsView {
    fn screen(&self, cx: &App) -> Screen {
        let stops = self.stops.read(cx);
        let shown = Shown {
            live: stops.live(cx),
            check: stops.check.as_ref(),
            stale: stops.stale,
            told: stops.told.as_ref(),
            busy: stops.sending.is_some(),
        };
        Screen::Page(Box::new(page(&shown, &self.step)))
    }

    fn act(&mut self, action: Action, _: &mut Window, cx: &mut Context<'_, Self>) {
        match action {
            Action::Press { id } => self.press(&id, cx),
            Action::Field { id, text } => self.typed(&id, text),
            _ => {}
        }
    }
}

impl Focusable for KeptStopsView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}

impl Render for KeptStopsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let appearance = self.desk.read(cx).appearance.clone();
        let theme = appearance.read(cx).look.theme;
        let look = crate::practice_frame::current(theme, cx);
        let mut mount = self.mount.take();
        let shown = screen_host::mounted(self, &mut mount, &appearance, w::TITLE, window, cx);
        self.mount = mount;
        let content = div()
            .id("kept-stops")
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
    use flinttrade_screens::tracking::page::{Control, Part};
    use flinttrade_view::live_orders::LossExitTold;
    use serde_json::{Value, json};

    fn read(can: Value) -> KeptCheck {
        let position = |symbol: &str, product: &str, day: i64, none: i64| {
            json!({"symbol": symbol, "exchange": "NSE", "product": product, "quantity": "20",
                "exit_action": "SELL", "stop_at_broker": 0, "stop_for_the_day": day,
                "not_known": 5, "without_stop": none})
        };
        let answer = json!({
            "can": can,
            "kept": [{"order_id": "G1", "symbol": "ITC", "exchange": "NSE", "product": "CNC",
                "action": "SELL", "quantity": "10", "triggers": ["380"], "stoploss": "380",
                "target": null, "expires_at": null, "placed_here": true}],
            "waiting": [
                {"order_id": "aa", "symbol": "TCS", "action": "SELL", "quantity": 3,
                 "stoploss": "3000", "state": "not_placed"},
                {"order_id": "bb", "symbol": "TCS", "action": "SELL", "quantity": 3,
                 "stoploss": "3000", "state": "unclear"},
            ],
            "positions": [position("SBIN", "CNC", 5, 15), position("INFY", "MIS", 0, 20)],
        });
        KeptCheck::Accounts(vec![KeptAccount {
            id: AccountId {
                adapter: "upstox".into(),
                account: "A1".into(),
            },
            name: "Main".into(),
            read: Ok(serde_json::from_value(answer).expect("read")),
            loss_exit: Told::None,
        }])
    }

    fn upstox() -> KeptCheck {
        read(json!({"one": true, "pair": false, "own_limit": false}))
    }

    fn drawn(check: &KeptCheck, step: &Step, busy: bool) -> Page {
        let what = Shown {
            live: true,
            check: Some(check),
            stale: false,
            told: None,
            busy,
        };
        page(&what, step)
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
                Part::Table { table } => {
                    let cells = table.rows.iter().flatten();
                    ids.extend(cells.filter_map(|cell| cell.press.clone()));
                }
                _ => {}
            }
        }
        ids
    }

    fn has(page: &Page, id: &str) -> bool {
        page.blocks.iter().any(|block| block.id == id)
    }

    #[::core::prelude::v1::test]
    fn a_stop_is_offered_only_where_one_can_be_left_and_cancelled_after_a_second_press() {
        let check = upstox();
        let list = drawn(&check, &Step::List, false);
        // Not for the intraday position, nor a cancel of one nobody knows of.
        assert_eq!(
            open_buttons(&list),
            ["add:0:0", "cancel:0:0", "drop:0:0", "again"]
        );
        assert!(has(&list, "alone"));
        let busy = drawn(&check, &Step::List, true);
        assert!(has(&busy, "sending") && !has(&list, "sending"));
        assert_eq!(open_buttons(&busy), [""; 0]);
        for (id, order) in [("cancel:0:0", "G1"), ("drop:0:0", "aa")] {
            let step = picked(&check, id, 1).expect("asked");
            let Step::Sure {
                send: Send::Cancel(cancel),
                ..
            } = &step
            else {
                panic!("not a cancel: {step:?}");
            };
            assert_eq!(cancel.order_id, order);
            assert_eq!(open_buttons(&drawn(&check, &step, false)), ["send", "back"]);
        }
        assert_eq!(picked(&check, "add:0:1", 1), None);
        assert_eq!(picked(&check, "add:7:0", 1), None);
        let none = read(json!({"one": false}));
        assert!(has(&drawn(&none, &Step::List, false), "cannot-0"));
        assert_eq!(picked(&none, "add:0:0", 1), None);
    }

    #[::core::prelude::v1::test]
    fn the_brokers_loss_exit_turns_after_a_second_press_and_shows_only_where_there_is_one() {
        assert!(!has(&drawn(&upstox(), &Step::List, false), "loss-0"));
        for on in [true, false] {
            let KeptCheck::Accounts(mut all) = upstox() else {
                panic!("the accounts");
            };
            all[0].loss_exit = Told::Stands(LossExitTold {
                asked_for: !on,
                read: true,
                ..LossExitTold::default()
            });
            let check = KeptCheck::Accounts(all);
            let list = drawn(&check, &Step::List, false);
            let id = if on { "loss-on:0" } else { "loss-off:0" };
            assert!(open_buttons(&list).contains(&id.to_owned()));
            let step = picked(&check, id, 1).expect("asked");
            assert!(
                matches!(&step, Step::Sure { send: Send::LossExit(turn), .. } if turn.on == on)
            );
            assert_eq!(open_buttons(&drawn(&check, &step, false)), ["send", "back"]);
        }
        assert_eq!(picked(&upstox(), "loss-on:7", 1), None);
    }

    #[::core::prelude::v1::test]
    fn the_last_look_says_what_the_stop_cannot_do() {
        let check = upstox();
        let form = picked(&check, "add:0:0", 1).expect("a form");
        let page = drawn(&check, &form, false);
        assert_eq!(open_buttons(&page), ["review", "back"]);
        assert!(has(&page, "one-only"));
        let Step::Form { at, mut form, .. } = form else {
            panic!("no form");
        };
        assert_eq!(form.quantity, "15");
        form.stop = "780".to_owned();
        let (position, can) = check.position(&at.0, &at.1).expect("open");
        let leave = form.read(&at.0, position, can).expect("read");
        let sure = Step::Sure {
            says: leave.says(),
            send: Send::Leave(leave),
            back: Box::default(),
        };
        let page = drawn(&check, &sure, false);
        assert!(has(&page, "no-room") && has(&page, "alone"));
        assert_eq!(open_buttons(&page), ["send", "back"]);
        assert_eq!(open_buttons(&drawn(&check, &sure, true)), [""; 0]);
    }

    #[::core::prelude::v1::test]
    fn quitting_warns_in_live_only_and_never_from_an_old_reading() {
        let check = upstox();
        assert_eq!(said_before_quitting(false, Some(&check), false), [""; 0]);
        assert_eq!(said_before_quitting(true, Some(&check), false).len(), 3);
        for (check, stale) in [(None, false), (Some(&check), true)] {
            assert_eq!(said_before_quitting(true, check, stale), [w::QUIT_NOT_READ]);
        }
    }

    #[::core::prelude::v1::test]
    fn a_lost_answer_says_not_to_send_again() {
        assert_eq!(
            told_of_leave(LeaveAnswer::Unknown),
            (vec![w::LOST.to_owned()], false)
        );
        assert!(!told_of_cancel(CancelAnswer::Unknown).1);
        assert!(told_of_cancel(CancelAnswer::Asked).1);
    }
}
