//! The window of one open Practice position, from Manage beside it in
//! Positions: closing some or all of it now, moving a future or option to a
//! later expiry, and where it closes by itself
//! ([`flinttrade_desk_core::position_exits`]).
//!
//! Closing goes through the desk's one order gate as an order that only
//! closes. Where it closes by itself is kept, watched and done by the
//! engine, also with this window closed: the desk asks for a change once,
//! and a lost answer is said, never sent again.

use std::collections::BTreeSet;

use flinttrade_core::Decimal;
use flinttrade_desk_core::{
    close_position::Held,
    engine::client::{Kept, LinkError, Local},
    position_exits::{
        self as exits, ExitChange, Typed, clock, closing, over, price, state_words, units_words,
    },
    practice_order::Roll,
};
use flinttrade_screens::tracking::{
    Action, Screen, Tone,
    page::{Control, Field, Look, NotedField, Page},
};
use flinttrade_view::{
    en_in,
    engine::{PracticePosition, route},
    position_exits::{ExitState, LaterExpiries, LaterExpiry, PositionExit},
    words::position as w,
};
use gpui_kit::*;
use time::Date;

use crate::{
    app::Desk,
    instrument::Instrument,
    page::{Builder, button},
    panels::positions::held_key,
    practice::closer_of,
    screen_host::{self, Mount, ScreenPanel},
    shortcuts::{CloseLiveOrders, LIVE_ORDERS_CONTEXT},
};

mod press {
    pub const LOTS: &str = "close-lots";
    pub const CLOSE: &str = "close-now";
    pub const ROLL_TO: &str = "roll-to:";
    pub const ROLL_LOTS: &str = "roll-lots";
    pub const ROLL: &str = "roll";
    pub const ROLL_AGAIN: &str = "roll-read-again";
    pub const STOP: &str = "stop";
    pub const TARGET: &str = "target";
    pub const TIME: &str = "time";
    pub const QUANTITY: &str = "quantity";
    pub const SET: &str = "set";
    pub const CHANGE: &str = "change:";
    pub const REMOVE: &str = "remove:";
    pub const NEW_STOP: &str = "new-stop";
    pub const NEW_TARGET: &str = "new-target";
    pub const NEW_TIME: &str = "new-time";
    pub const SAVE: &str = "save";
    pub const NOT_NOW: &str = "not-now";
}

/// What was typed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Form {
    /// How many lots to close now.
    lots: String,
    /// The later contract to go to, and how many lots of it.
    roll_to: Option<String>,
    roll_lots: String,
    /// Why it can't be rolled as the boxes say.
    roll_fault: String,
    /// A roll is on its way.
    rolling: bool,
    /// One more exit.
    new: Typed,
    /// The exit whose prices and time are typed again.
    edit: Option<(i64, Typed)>,
    /// Why the last change was not made, or what is missing.
    fault: String,
    /// The same for closing now.
    close_fault: String,
    /// One is on its way to the engine.
    busy: bool,
    /// Moves each time the boxes are emptied.
    cleared: u64,
}

/// What a press comes to.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Asked {
    /// A change to where it closes by itself.
    Exit(ExitChange),
    /// So many units closed now.
    Close(u64),
    /// It, or a part, moved to a later expiry.
    Roll(Roll),
    /// The later expiries read again.
    ReadLater,
}

/// The later expiries of its contract.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Later {
    /// It has none to go to: a share, an intraday position or a crypto one.
    #[default]
    None,
    /// They are being read.
    Reading,
    /// They can't be read.
    NotRead,
    /// Them, the soonest first.
    Read(Vec<LaterExpiry>),
}

/// The most expiries offered, so that an index's weeks leave room.
const MOST_LATER: usize = 6;

/// Whether `position` is one that can go to a later expiry.
fn rolls(position: &PracticePosition) -> bool {
    position.product == "NRML"
        && matches!(position.exchange.as_str(), "NFO" | "BFO" | "MCX" | "CDS")
}

/// The position as the window shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    /// It, as last read.
    pub position: PracticePosition,
    /// The units in one lot; `None` while its contract is not known, when
    /// the desk can make no order for it.
    pub lot: Option<u32>,
    /// Its last price.
    pub last: Option<Decimal>,
    /// An order to close it is on its way.
    pub on_its_way: bool,
    /// Where it can go.
    pub later: Later,
    /// Where it closes by itself; `None` when that can't be read.
    pub exits: Option<Vec<PositionExit>>,
    /// Today, in India.
    pub today: Date,
}

impl Shown {
    fn lots(&self) -> u32 {
        self.lot.unwrap_or(1)
    }

    fn open(&self) -> u64 {
        self.position.net_qty.unsigned_abs()
    }
}

/// What the window has to show.
#[derive(Clone, Debug, PartialEq)]
pub enum Sight {
    /// The desk is not in Practice.
    NotPractice,
    /// It is no longer open.
    Gone,
    /// It is open.
    Open(Box<Shown>),
}

impl Form {
    /// Takes the press of `id`: what comes of it, if anything.
    fn press(&mut self, id: &str, shown: &Shown) -> Option<Asked> {
        if id == press::CLOSE {
            self.close_fault.clear();
            return match exits::part(&self.lots, shown.open(), shown.lots()) {
                Ok(units) => Some(Asked::Close(units.unwrap_or_else(|| shown.open()))),
                Err(why) => {
                    self.close_fault = why;
                    None
                }
            };
        }
        if id == press::ROLL_AGAIN {
            return Some(Asked::ReadLater);
        }
        if let Some(to) = id.strip_prefix(press::ROLL_TO) {
            self.roll_to = Some(to.to_owned());
            self.roll_fault.clear();
            return None;
        }
        if id == press::ROLL {
            return match self.roll(shown) {
                Ok(roll) => {
                    self.roll_fault.clear();
                    Some(Asked::Roll(roll))
                }
                Err(why) => {
                    self.roll_fault = why;
                    None
                }
            };
        }
        self.fault.clear();
        match self.change(id, shown) {
            Ok(change) => change.map(Asked::Exit),
            Err(why) => {
                self.fault = why;
                None
            }
        }
    }

    fn roll(&self, shown: &Shown) -> Result<Roll, String> {
        let listed = |to: &&String| match &shown.later {
            Later::Read(later) => later.iter().any(|one| one.symbol == **to),
            _ => false,
        };
        let to = self.roll_to.as_ref().filter(listed);
        Ok(Roll {
            exchange: shown.position.exchange.clone(),
            symbol: shown.position.symbol.clone(),
            to: to.ok_or(w::CHOOSE_EXPIRY)?.clone(),
            units: exits::part(&self.roll_lots, shown.open(), shown.lots())?,
        })
    }

    fn change(&mut self, id: &str, shown: &Shown) -> Result<Option<ExitChange>, String> {
        let of = |id: &str| -> Option<&PositionExit> {
            let id: i64 = id.parse().ok()?;
            shown.exits.iter().flatten().find(|exit| exit.id == id)
        };
        if let Some(exit) = id.strip_prefix(press::CHANGE).and_then(of) {
            self.edit = Some((exit.id, exits::typed(exit)));
            return Ok(None);
        }
        if let Some(exit) = id.strip_prefix(press::REMOVE).and_then(of) {
            return Ok(Some(ExitChange::Remove(exit.id)));
        }
        match (id, &self.edit) {
            (press::NOT_NOW, _) => {
                self.edit = None;
                Ok(None)
            }
            (press::SAVE, Some((id, typed))) => {
                let body = exits::when(typed)?;
                Ok(Some(ExitChange::Amounts(*id, body)))
            }
            (press::SET, _) => exits::new_exit(&shown.position, &self.new, shown.lots()).map(Some),
            _ => Ok(None),
        }
    }

    /// Takes what the engine answered to `asked`.
    fn answered(&mut self, asked: &ExitChange, answer: Result<Kept<()>, LinkError>) {
        self.busy = false;
        self.fault = match answer {
            Ok(Kept::Done(())) => {
                if matches!(asked, ExitChange::Set(_)) {
                    self.new = Typed::default();
                    self.cleared += 1;
                } else {
                    self.edit = None;
                }
                return;
            }
            Ok(Kept::Refused(why)) => why.unwrap_or_else(|| w::REFUSED.to_owned()),
            Ok(Kept::NotKept) | Err(LinkError::NotRunning) => w::NOT_READ.to_owned(),
            Ok(Kept::Unknown) | Err(_) => w::LOST.to_owned(),
        };
    }

    /// Takes what was typed in box `id`; whether anything changed.
    fn typed(&mut self, id: &str, text: String) -> bool {
        let slot = match (id, &mut self.edit) {
            (press::LOTS, _) => &mut self.lots,
            (press::ROLL_LOTS, _) => &mut self.roll_lots,
            (press::STOP, _) => &mut self.new.stop,
            (press::TARGET, _) => &mut self.new.target,
            (press::TIME, _) => &mut self.new.time,
            (press::QUANTITY, _) => &mut self.new.quantity,
            (press::NEW_STOP, Some((_, typed))) => &mut typed.stop,
            (press::NEW_TARGET, Some((_, typed))) => &mut typed.target,
            (press::NEW_TIME, Some((_, typed))) => &mut typed.time,
            _ => return false,
        };
        let changed = *slot != text;
        *slot = text;
        if changed {
            self.fault.clear();
            self.close_fault.clear();
            self.roll_fault.clear();
        }
        changed
    }
}

/// The window's page.
#[must_use]
pub fn page(sight: &Sight, form: &Form) -> Page {
    let mut b = Builder::window();
    let shown = match sight {
        Sight::NotPractice => {
            b.title("title", w::TITLE)
                .empty("live", w::PRACTICE_ONLY, w::PRACTICE_ONLY_DETAIL);
            return b.finish();
        }
        Sight::Gone => {
            b.title("title", w::TITLE)
                .empty("gone", w::GONE, w::GONE_DETAIL);
            return b.finish();
        }
        Sight::Open(shown) => shown,
    };
    let held = &shown.position;
    b.title("title", &held.symbol);
    b.text("held", held_words(shown), Tone::Plain);
    if let Some(last) = shown.last {
        b.quiet("last", w::last(&en_in::rupees(last, 2)));
    }
    b.heading("close-now-heading", w::CLOSE_NOW, None);
    if shown.lot.is_none() {
        b.quiet("no-order", w::NO_ORDER);
    } else if shown.on_its_way {
        b.quiet("on-its-way", w::ON_ITS_WAY);
    } else {
        close_now(&mut b, shown, form);
        roll(&mut b, shown, form);
    }
    b.heading("by-itself", w::BY_ITSELF, None);
    let Some(list) = &shown.exits else {
        b.quiet("unread", w::NOT_READ);
        return b.finish();
    };
    for exit in list {
        set(&mut b, exit, shown, form);
    }
    another(&mut b, shown, form);
    b.quiet("how", w::HOW);
    b.finish()
}

fn held_words(shown: &Shown) -> String {
    let held = &shown.position;
    let open = shown.open();
    let units = en_in::quantity(i64::try_from(open).unwrap_or(i64::MAX));
    let lots = (shown.lots() > 1).then(|| units_words(open, shown.lots()));
    w::held(
        held.net_qty > 0,
        &units,
        lots.as_deref(),
        &held.product,
        &en_in::rupees(held.avg_price, 2),
    )
}

/// Closing some or all of it at the market.
fn close_now(b: &mut Builder, shown: &Shown, form: &Form) {
    let what = if shown.lots() > 1 { w::LOTS } else { w::UNITS };
    let boxed = text_box(press::LOTS, what, w::ALL, &form.lots, form);
    b.pair("close-part", vec![quantity(boxed, &form.lots, shown)]);
    if !form.close_fault.is_empty() {
        b.warning("close-fault", form.close_fault.clone());
    }
    b.controls(
        "close",
        vec![button(press::CLOSE, w::CLOSE, Look::Primary, false)],
    );
}

/// Moving some or all of it to a later expiry.
fn roll(b: &mut Builder, shown: &Shown, form: &Form) {
    if shown.later == Later::None {
        return;
    }
    b.heading("roll-heading", w::ROLL, None);
    let later = match &shown.later {
        Later::Read(later) if later.is_empty() => {
            b.quiet("no-later", w::NO_LATER);
            return;
        }
        Later::Read(later) => later,
        Later::NotRead => {
            b.quiet("later-not-read", w::LATER_NOT_READ);
            let again = button(press::ROLL_AGAIN, w::TRY_AGAIN, Look::Outline, false);
            b.controls("later-again", vec![again]);
            return;
        }
        Later::None | Later::Reading => {
            b.quiet("later-reading", w::LATER_READING);
            return;
        }
    };
    let tabs = later.iter().take(MOST_LATER).map(|one| Control::Tab {
        id: format!("{}{}", press::ROLL_TO, one.symbol),
        label: en_in::date(one.expiry),
        chosen: form.roll_to.as_ref() == Some(&one.symbol),
    });
    b.controls("later", tabs.collect());
    let what = if shown.lots() > 1 {
        w::ROLL_LOTS
    } else {
        w::ROLL_UNITS
    };
    let mut boxed = text_box(press::ROLL_LOTS, what, w::ALL, &form.roll_lots, form);
    boxed.field.error = exits::part(&form.roll_lots, shown.open(), shown.lots()).err();
    boxed.field.readonly = form.rolling;
    b.pair("roll-part", vec![boxed]);
    if !form.roll_fault.is_empty() {
        b.warning("roll-fault", form.roll_fault.clone());
    }
    let words = if form.rolling {
        w::ROLLING
    } else {
        w::ROLL_NOW
    };
    b.controls(
        "roll-act",
        vec![button(press::ROLL, words, Look::Primary, form.rolling)],
    );
    b.quiet("roll-how", w::ROLL_HOW);
}

/// One more exit.
fn another(b: &mut Builder, shown: &Shown, form: &Form) {
    let typed = &form.new;
    when(
        b,
        ("new", [press::STOP, press::TARGET, press::TIME]),
        typed,
        Some(quantity(
            text_box(press::QUANTITY, w::LOTS, w::ALL, &typed.quantity, form),
            &typed.quantity,
            shown,
        )),
        form,
    );
    // What went wrong with one that is set is said at it.
    if form.edit.is_none() && !form.fault.is_empty() {
        b.warning("fault", form.fault.clone());
    }
    let words = if form.busy { w::ASKING } else { w::SET };
    b.controls(
        "set",
        vec![button(press::SET, words, Look::Primary, form.busy)],
    );
}

/// The boxes that say when it closes.
fn when(
    b: &mut Builder,
    (at, [stop, target, time]): (&str, [&str; 3]),
    typed: &Typed,
    quantity: Option<NotedField>,
    form: &Form,
) {
    let wrong = |text: &str| price(text).is_none().then(|| w::NOT_A_PRICE.to_owned());
    let mut stop = text_box(stop, w::STOP, w::NONE, &typed.stop, form);
    stop.field.error = wrong(&typed.stop);
    let mut target = text_box(target, w::TARGET, w::NONE, &typed.target, form);
    target.field.error = wrong(&typed.target);
    b.pair(&format!("prices:{at}"), vec![stop, target]);
    let mut time = text_box(time, w::TIME, w::NONE, &typed.time, form);
    time.field.numeric = false;
    time.field.error = clock(&typed.time)
        .is_none()
        .then(|| w::NOT_A_TIME.to_owned());
    b.pair(
        &format!("time:{at}"),
        std::iter::once(time).chain(quantity).collect(),
    );
}

/// One box, for figures.
fn text_box(id: &str, label: &str, hint: &str, text: &str, form: &Form) -> NotedField {
    NotedField {
        id: id.to_owned(),
        field: Field {
            label: Some(label.to_owned()),
            hint: hint.to_owned(),
            value: Some(text.to_owned()),
            numeric: true,
            reset: form.cleared,
            readonly: form.busy,
            ..Field::default()
        },
        note: None,
    }
}

/// `boxed` for a quantity of `shown`, with what is wrong with `text`.
fn quantity(mut boxed: NotedField, text: &str, shown: &Shown) -> NotedField {
    if shown.lots() == 1 {
        boxed.field.label = Some(w::UNITS.to_owned());
    }
    boxed.field.error = exits::part(text, shown.open(), shown.lots()).err();
    boxed
}

/// One exit that is set, and what can be done with it.
fn set(b: &mut Builder, exit: &PositionExit, shown: &Shown, form: &Form) {
    let at = |part: &str| format!("{part}:{}", exit.id);
    let tone = match exit.state {
        ExitState::Closed | ExitState::Ended => Tone::Muted,
        ExitState::NotClosed => Tone::Bad,
        ExitState::Watching | ExitState::WaitingForEntry => Tone::Plain,
        _ => Tone::Warn,
    };
    b.text(
        &at("exit"),
        state_words(exit, shown.lots(), shown.today),
        tone,
    );
    let act = |id: &str, words: &str, look| button(id, words, look, form.busy);
    let edit = form.edit.as_ref().filter(|(id, _)| *id == exit.id);
    let changes = !closing(exit.state) && !over(exit.state);
    if let Some((_, typed)) = edit.filter(|_| changes) {
        let id = exit.id.to_string();
        let boxes = [press::NEW_STOP, press::NEW_TARGET, press::NEW_TIME];
        when(b, (id.as_str(), boxes), typed, None, form);
        if !form.fault.is_empty() {
            b.warning(&at("fault"), form.fault.clone());
        }
        let save = if form.busy { w::ASKING } else { w::SAVE };
        b.controls(
            &at("act"),
            vec![
                act(press::SAVE, save, Look::Primary),
                act(press::NOT_NOW, w::NOT_NOW, Look::Outline),
            ],
        );
    } else {
        let mut row = Vec::new();
        if changes && exit.state != ExitState::WaitingForEntry {
            let change = format!("{}{}", press::CHANGE, exit.id);
            row.push(act(&change, w::CHANGE, Look::Outline));
        }
        let remove = format!("{}{}", press::REMOVE, exit.id);
        let words = if over(exit.state) {
            w::CLEAR
        } else {
            w::REMOVE
        };
        row.push(act(&remove, words, Look::Outline));
        b.controls(&at("act"), row);
    }
    b.rule(&at("rule"));
}

/// The window's root view.
pub struct PositionView {
    desk: Entity<Desk>,
    /// The position it shows.
    key: String,
    form: Form,
    later: Later,
    reading_later: Option<Task<()>>,
    asking: Option<Task<()>>,
    focus: FocusHandle,
    /// Its NSH surface, made on the first draw.
    mount: Option<Mount>,
    _subs: Vec<Subscription>,
}

impl PositionView {
    /// The window on the running desk.
    pub fn new(desk: Entity<Desk>, window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
        let d = desk.read(cx);
        let (appearance, practice) = (d.appearance.clone(), d.practice.clone());
        let (market, account, links) = (d.market.clone(), d.account.clone(), d.links.clone());
        let subs = vec![
            cx.observe(&appearance, |_, _, cx| cx.notify()),
            cx.observe(&desk, |this: &mut Self, _, cx| this.follow(cx)),
            cx.observe(&practice, |_, _, cx| cx.notify()),
            cx.observe(&market, |_, _, cx| cx.notify()),
            cx.observe(&account, |_, _, cx| cx.notify()),
        ];
        let id = cx.entity_id().as_u64();
        let bus = links.downgrade();
        cx.on_release(move |_, cx| {
            let _ = bus.update(cx, |l, cx| l.chain_shows(id, None, cx));
        })
        .detach();
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mut view = Self {
            desk,
            key: String::new(),
            form: Form::default(),
            later: Later::None,
            reading_later: None,
            asking: None,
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

    /// Goes to the position Manage was last pressed for, with empty boxes,
    /// and has its contract streamed so that it can be closed.
    fn follow(&mut self, cx: &mut Context<'_, Self>) {
        let desk = self.desk.read(cx);
        let Some(key) = desk.managed.clone().filter(|key| *key != self.key) else {
            return;
        };
        self.key = key;
        self.form = Form {
            cleared: self.form.cleared + 1,
            busy: self.form.busy,
            rolling: self.form.rolling,
            ..Form::default()
        };
        self.read_later(cx);
        let desk = self.desk.read(cx);
        let links = desk.links.clone();
        let watched = self.position(cx).and_then(|position| {
            let book = desk.market.read(cx).live.book();
            Held::practice(position)?.watched(book)
        });
        let shown: BTreeSet<Instrument> = watched
            .into_iter()
            .flat_map(|one| std::iter::once(one).chain(one.written_on().map(Instrument::future)))
            .collect();
        let id = cx.entity_id().as_u64();
        links.update(cx, |l, cx| {
            l.chain_shows(id, Some(shown).filter(|s| !s.is_empty()), cx);
        });
        cx.notify();
    }

    /// Reads where its contract can go, once.
    fn read_later(&mut self, cx: &mut Context<'_, Self>) {
        self.reading_later = None;
        self.later = Later::None;
        let Some(position) = self.position(cx).filter(|position| rolls(position)) else {
            return;
        };
        let body = serde_json::json!({
            "exchange": position.exchange, "symbol": position.symbol,
        });
        let engine = self.desk.read(cx).practice.read(cx).engine().clone();
        let Some(reader) = engine.read(cx).reader() else {
            self.later = Later::NotRead;
            return;
        };
        self.later = Later::Reading;
        let job = cx.background_executor().spawn(async move {
            let body = body.to_string();
            reader.client.local::<LaterExpiries>(
                &reader.session,
                route::ROLL_EXPIRIES,
                Some(body.as_bytes()),
            )
        });
        self.reading_later = Some(cx.spawn(async move |this, cx| {
            let answer = job.await;
            let _ = this.update(cx, |this, cx| {
                this.later = match answer {
                    Ok(Local::Told(told)) => Later::Read(told.expiries),
                    _ => Later::NotRead,
                };
                cx.notify();
            });
        }));
    }

    fn position<'a>(&self, cx: &'a App) -> Option<&'a PracticePosition> {
        let practice = self.desk.read(cx).practice.read(cx);
        let held = practice.positions()?.positions.iter();
        held.filter(|held| held.net_qty != 0)
            .find(|held| held_key(held) == self.key)
    }

    fn sight(&self, cx: &App) -> Sight {
        let desk = self.desk.read(cx);
        let practice = desk.practice.read(cx);
        if !practice.in_practice() {
            return Sight::NotPractice;
        }
        let Some(position) = self.position(cx) else {
            return Sight::Gone;
        };
        let market = desk.market.read(cx);
        let held = Held::practice(position);
        let closer = closer_of(practice, market, desk.account.read(cx));
        let book = market.live.book();
        let watched = held.as_ref().and_then(|held| held.watched(book));
        Sight::Open(Box::new(Shown {
            lot: held.as_ref().zip(book).and_then(|(held, book)| {
                held.order(book)?;
                held.lot(book)
            }),
            last: watched
                .and_then(|one| market.quote(one))
                .map(|quote| quote.last),
            on_its_way: held.as_ref().is_some_and(|held| closer.on_its_way(held)),
            later: self.later.clone(),
            exits: practice
                .book()
                .and_then(|book| book.exits.read())
                .map(|read| exits::of(read, position).into_iter().cloned().collect()),
            today: crate::engine::now_ist().date(),
            position: position.clone(),
        }))
    }

    fn pressed(&mut self, id: &str, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Sight::Open(shown) = self.sight(cx) else {
            return;
        };
        match self.form.press(id, &shown) {
            Some(Asked::Exit(change)) => self.ask(change, cx),
            Some(Asked::Close(units)) => {
                let desk = self.desk.read(cx);
                let (practice, market) = (desk.practice.read(cx), desk.market.read(cx));
                let closer = closer_of(practice, market, desk.account.read(cx));
                let order =
                    Held::practice(&shown.position).and_then(|held| closer.part(&held, units));
                if let Some(order) = order {
                    self.form.lots.clear();
                    self.form.cleared += 1;
                    crate::order_gate::submit(order, window, cx);
                }
            }
            Some(Asked::Roll(roll)) => {
                let this = cx.weak_entity();
                let done = move |cx: &mut App| {
                    let _ = this.update(cx, |this, cx| {
                        this.form.rolling = false;
                        cx.notify();
                    });
                };
                if crate::order_gate::submit_roll(roll, done, window, cx) {
                    self.form.rolling = true;
                    self.form.roll_lots.clear();
                    self.form.cleared += 1;
                }
            }
            Some(Asked::ReadLater) => self.read_later(cx),
            None => {}
        }
        cx.notify();
    }

    /// Asks the engine for `change`, once.
    fn ask(&mut self, change: ExitChange, cx: &mut Context<'_, Self>) {
        let practice = self.desk.read(cx).practice.clone();
        let engine = practice.read(cx).engine().clone();
        let Some(reader) = engine.read(cx).reader() else {
            w::NOT_READ.clone_into(&mut self.form.fault);
            return;
        };
        self.form.busy = true;
        let generation = reader.generation;
        let asked = change.clone();
        let job = cx
            .background_executor()
            .spawn(async move { reader.client.change_position_exit(&reader.session, &change) });
        self.asking = Some(cx.spawn(async move |this, cx| {
            let answer = job.await;
            let _ = this.update(cx, |this, cx| {
                this.asking = None;
                if let Err(error) = &answer {
                    engine.update(cx, |link, cx| link.read_failed(generation, error, cx));
                }
                this.form.answered(&asked, answer);
                practice.update(cx, |p, cx| p.read_again(cx));
                cx.notify();
            });
        }));
    }
}

impl ScreenPanel for PositionView {
    fn screen(&self, cx: &App) -> Screen {
        Screen::Page(Box::new(page(&self.sight(cx), &self.form)))
    }

    fn act(&mut self, action: Action, window: &mut Window, cx: &mut Context<'_, Self>) {
        match action {
            // A change on its way holds no order back: closing always goes.
            Action::Press { id } if id == press::ROLL && self.form.rolling => {}
            Action::Press { id } if !self.form.busy || id == press::CLOSE => {
                self.pressed(&id, window, cx);
            }
            Action::Field { id, text } => {
                if self.form.typed(&id, text) {
                    cx.notify();
                }
            }
            _ => {}
        }
    }
}

impl Focusable for PositionView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}

impl Render for PositionView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let appearance = self.desk.read(cx).appearance.clone();
        let theme = appearance.read(cx).look.theme;
        let look = crate::practice_frame::current(theme, cx);
        let mut mount = self.mount.take();
        let shown = screen_host::mounted(self, &mut mount, &appearance, w::TITLE, window, cx);
        self.mount = mount;
        let content = div()
            .id("position")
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
    use flinttrade_screens::tracking::page::Part;
    use serde_json::json;
    use time::macros::date;

    fn shown(states: &[&str]) -> Shown {
        let exits = states.iter().zip(1..).map(|(state, id)| {
            serde_json::from_value(json!({"id": id, "state": state, "exchange": "NFO",
                "symbol": "CALL", "product": "NRML", "quantity": null, "stop": "90",
                "reason": "stop"}))
            .expect("exit")
        });
        Shown {
            position: serde_json::from_value(json!({"symbol": "CALL", "exchange": "NFO",
                "product": "NRML", "net_qty": 195, "avg_price": 100.0, "realised_pnl": 0.0,
                "unrealised_pnl": 0.0, "updated_at": ""}))
            .expect("position"),
            lot: Some(65),
            last: None,
            on_its_way: false,
            later: Later::None,
            exits: Some(exits.collect()),
            today: date!(2026 - 12 - 15),
        }
    }

    fn drawn(shown: &Shown, form: &Form) -> Page {
        page(&Sight::Open(Box::new(shown.clone())), form)
    }

    fn buttons(page: &Page) -> Vec<String> {
        let controls = page.blocks.iter().filter_map(|b| match &b.part {
            Part::Controls { controls } => Some(controls),
            _ => None,
        });
        controls
            .flatten()
            .filter_map(|c| match c {
                Control::Button { id, disabled, .. } if !disabled => Some(id.clone()),
                _ => None,
            })
            .collect()
    }

    fn has(page: &Page, id: &str) -> bool {
        page.blocks.iter().any(|block| block.id == id)
    }

    #[::core::prelude::v1::test]
    fn some_lots_close_or_all_with_an_empty_box_and_never_more_than_there_are() {
        let shown = shown(&[]);
        let mut form = Form::default();
        let close = Some(Asked::Close(195));
        assert_eq!(form.press(press::CLOSE, &shown), close);
        form.typed(press::LOTS, "2".to_owned());
        assert_eq!(form.press(press::CLOSE, &shown), Some(Asked::Close(130)));
        form.typed(press::LOTS, "4".to_owned());
        assert_eq!(form.press(press::CLOSE, &shown), None);
        assert!(has(&drawn(&shown, &form), "close-fault"));
    }

    #[::core::prelude::v1::test]
    fn it_rolls_to_a_listed_expiry_whole_or_in_part() {
        let mut shown = shown(&[]);
        let mut form = Form::default();
        assert!(!has(&drawn(&shown, &form), "roll-heading"), "none to go to");
        let later = |day, symbol: &str| LaterExpiry {
            expiry: day,
            symbol: symbol.to_owned(),
        };
        shown.later = Later::Read(vec![
            later(date!(2027 - 01 - 26), "JAN"),
            later(date!(2027 - 02 - 23), "FEB"),
        ]);
        assert_eq!(form.press(press::ROLL, &shown), None);
        assert!(has(&drawn(&shown, &form), "roll-fault"), "none chosen");
        assert_eq!(form.press("roll-to:FEB", &shown), None);
        let roll = |units| {
            Some(Asked::Roll(Roll {
                exchange: "NFO".to_owned(),
                symbol: "CALL".to_owned(),
                to: "FEB".to_owned(),
                units,
            }))
        };
        assert_eq!(form.press(press::ROLL, &shown), roll(None));
        form.typed(press::ROLL_LOTS, "2".to_owned());
        assert_eq!(form.press(press::ROLL, &shown), roll(Some(130)));
        form.typed(press::ROLL_LOTS, "4".to_owned());
        assert_eq!(form.press(press::ROLL, &shown), None, "more than there is");
        // One on its way holds nothing but itself.
        form.rolling = true;
        assert_eq!(buttons(&drawn(&shown, &form)), ["close-now", "set"]);
        shown.later = Later::NotRead;
        assert!(buttons(&drawn(&shown, &form)).contains(&press::ROLL_AGAIN.to_owned()));
        // A contract listed for another day's file is not gone to.
        form.rolling = false;
        form.typed(press::ROLL_LOTS, String::new());
        assert_eq!(form.press(press::ROLL, &shown), None);
    }

    #[::core::prelude::v1::test]
    fn only_a_carried_forward_contract_of_an_exchange_in_india_rolls() {
        let of = |exchange: &str, product: &str| {
            let mut position = shown(&[]).position;
            exchange.clone_into(&mut position.exchange);
            product.clone_into(&mut position.product);
            rolls(&position)
        };
        assert!(of("NFO", "NRML") && of("MCX", "NRML") && of("CDS", "NRML"));
        assert!(!of("NFO", "MIS") && !of("NSE", "CNC") && !of("CRYPTO", "NRML"));
    }

    #[::core::prelude::v1::test]
    fn a_position_being_closed_or_not_known_has_no_close_button() {
        let mut shown = shown(&["watching"]);
        let form = Form::default();
        assert_eq!(
            buttons(&drawn(&shown, &form)),
            ["close-now", "change:1", "remove:1", "set"]
        );
        shown.on_its_way = true;
        assert_eq!(
            buttons(&drawn(&shown, &form)),
            ["change:1", "remove:1", "set"]
        );
        shown.on_its_way = false;
        shown.lot = None;
        assert!(has(&drawn(&shown, &form), "no-order"));
        // Exits that can't be read stop nothing else.
        shown.lot = Some(65);
        shown.exits = None;
        assert_eq!(buttons(&drawn(&shown, &form)), ["close-now"]);
    }

    #[::core::prelude::v1::test]
    fn a_saving_change_never_holds_the_close_button() {
        let form = Form {
            busy: true,
            ..Form::default()
        };
        assert_eq!(buttons(&drawn(&shown(&["watching"]), &form)), ["close-now"]);
    }

    #[::core::prelude::v1::test]
    fn what_is_set_can_be_changed_until_it_closes_and_taken_off_at_any_time() {
        for (state, buttons_of) in [
            ("waiting_for_entry", &["remove:1"][..]),
            ("waiting_for_prices", &["change:1", "remove:1"]),
            ("closing", &["remove:1"]),
            ("not_closed", &["remove:1"]),
            ("closed", &["remove:1"]),
        ] {
            let found = buttons(&drawn(&shown(&[state]), &Form::default()));
            assert_eq!(found[1..found.len() - 1], *buttons_of, "{state}");
        }
        let shown = shown(&["watching"]);
        let mut form = Form::default();
        assert_eq!(form.press("change:1", &shown), None);
        assert!(form.typed(press::NEW_TIME, "15:10".to_owned()));
        let saved = json!({"stop": "90", "target": null, "time": "15:10"});
        assert_eq!(
            form.press(press::SAVE, &shown),
            Some(Asked::Exit(ExitChange::Amounts(1, saved)))
        );
        assert_eq!(
            form.press("remove:1", &shown),
            Some(Asked::Exit(ExitChange::Remove(1)))
        );
        assert_eq!(form.press("remove:9", &shown), None, "not one of its own");
    }

    #[::core::prelude::v1::test]
    fn a_lost_answer_keeps_what_was_typed_and_says_to_look_first() {
        let mut form = Form::default();
        form.typed(press::STOP, "90".to_owned());
        let Some(Asked::Exit(asked)) = form.press(press::SET, &shown(&[])) else {
            panic!("asked");
        };
        form.answered(&asked, Ok(Kept::Unknown));
        assert_eq!(
            (form.fault.as_str(), form.new.stop.as_str()),
            (w::LOST, "90")
        );
        form.answered(&asked, Ok(Kept::Refused(Some("Not set.".to_owned()))));
        assert_eq!(form.fault, "Not set.");
        form.answered(&asked, Ok(Kept::Done(())));
        assert_eq!(form.new, Typed::default());
    }
}
