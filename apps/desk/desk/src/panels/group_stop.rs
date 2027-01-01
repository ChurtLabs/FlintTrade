//! The Group stop widget: one loss or profit at which several Practice
//! positions close together ([`flinttrade_desk_core::group_stops`]).
//!
//! The engine keeps the groups, watches them and closes them, also with this
//! widget closed; the desk reads them with the Practice account
//! ([`crate::practice`]) and asks for a change once. No order is placed from
//! here.
//!
//! Its screen is NSH's ([`crate::screen_host`]): a page of blocks
//! ([`page`]).

use std::collections::BTreeSet;

use flinttrade_core::Decimal;
use flinttrade_desk_core::live_check::price_words;
use flinttrade_desk_core::{
    engine::client::{Kept, LinkError},
    group_stops::{self, GroupChange, amount, closing, free, over, state_words},
};
use flinttrade_screens::tracking::{
    Action, Screen, Tone,
    board::{Cell, Column, Table},
    page::{Control, Field, Look, NotedField, Page},
};
use flinttrade_view::{
    en_in,
    engine::PracticePositions,
    group_stops::{GroupLeg, GroupState, GroupStop, GroupStops},
    theme::LinkColour,
    words::{desk, group_stop as w},
};
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent};
use gpui_kit::*;

use super::WidgetHandles;
use crate::{
    page::{Builder, button, column, noted},
    screen_host::{self, Mount, ScreenPanel},
};

/// The name the layout knows this panel by.
pub const NAME: &str = "GroupStop";

mod press {
    pub const NAME: &str = "name";
    pub const LOSS: &str = "loss";
    pub const PROFIT: &str = "profit";
    pub const SET: &str = "set";
    pub const PICK: &str = "pick:";
    pub const CHANGE: &str = "change:";
    pub const REMOVE: &str = "remove:";
    pub const NEW_LOSS: &str = "new-loss";
    pub const NEW_PROFIT: &str = "new-profit";
    pub const SAVE: &str = "save";
    pub const REMOVE_NOW: &str = "remove-now";
    pub const NOT_NOW: &str = "not-now";
}

/// What is done with a group that is set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Edit {
    /// Its amounts are typed again: the loss, the profit.
    Amounts(i64, String, String),
    /// The person is asked whether it goes.
    Remove(i64),
}

impl Edit {
    const fn id(&self) -> i64 {
        match self {
            Self::Amounts(id, ..) | Self::Remove(id) => *id,
        }
    }
}

/// What was typed and chosen.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Form {
    name: String,
    loss: String,
    profit: String,
    chosen: BTreeSet<String>,
    edit: Option<Edit>,
    /// Why the last change was not made, or what is missing.
    fault: String,
    /// One is on its way to the engine.
    busy: bool,
    /// Moves each time the boxes are emptied.
    cleared: u64,
}

/// What the widget has to show.
#[derive(Clone, Debug, PartialEq)]
pub enum Sight {
    /// The desk is in Live.
    Live,
    /// The engine does not tell.
    NotRead,
    /// The groups and the open positions.
    Read(GroupStops, PracticePositions),
}

/// The group stop panel.
pub struct GroupStopPanel {
    h: WidgetHandles,
    form: Form,
    asking: Option<Task<()>>,
    mount: Option<Mount>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl GroupStopPanel {
    /// A new one: nothing in it is saved.
    pub fn new(h: &WidgetHandles, cx: &mut Context<'_, Self>) -> Self {
        Self {
            h: h.clone(),
            form: Form::default(),
            asking: None,
            mount: None,
            focus: cx.focus_handle(),
            _subs: vec![
                cx.observe(&h.appearance, |_, _, cx| cx.notify()),
                cx.observe(&h.practice, |_, _, cx| cx.notify()),
            ],
        }
    }

    fn sight(&self, cx: &App) -> Sight {
        let practice = self.h.practice.read(cx);
        if practice.in_live() {
            return Sight::Live;
        }
        let read = practice
            .book()
            .and_then(|book| book.groups.read().zip(book.positions.read()));
        read.map_or(Sight::NotRead, |(groups, held)| {
            Sight::Read(groups.clone(), held.clone())
        })
    }

    fn pressed(&mut self, id: &str, cx: &mut Context<'_, Self>) {
        let Sight::Read(groups, held) = self.sight(cx) else {
            return;
        };
        self.form.fault.clear();
        match self.form.press(id, &groups, &held) {
            Ok(Some(change)) => self.ask(change, cx),
            Ok(None) => {}
            Err(why) => why.clone_into(&mut self.form.fault),
        }
    }

    /// Asks the engine for `change`, once.
    fn ask(&mut self, change: GroupChange, cx: &mut Context<'_, Self>) {
        let engine = self.h.practice.read(cx).engine().clone();
        let Some(reader) = engine.read(cx).reader() else {
            w::NOT_READ_DETAIL.clone_into(&mut self.form.fault);
            return;
        };
        self.form.busy = true;
        let generation = reader.generation;
        let asked = change.clone();
        let job = cx
            .background_executor()
            .spawn(async move { reader.client.change_group_stop(&reader.session, &change) });
        self.asking = Some(cx.spawn(async move |this, cx| {
            let answer = job.await;
            let _ = this.update(cx, |this, cx| {
                this.asking = None;
                if let Err(error) = &answer {
                    engine.update(cx, |link, cx| link.read_failed(generation, error, cx));
                }
                this.form.answered(&asked, answer);
                let practice = this.h.practice.clone();
                practice.update(cx, |p, cx| p.read_again(cx));
                cx.notify();
            });
        }));
    }
}

impl Form {
    /// Takes the press of `id`: what to ask of the engine, if anything.
    fn press(
        &mut self,
        id: &str,
        groups: &GroupStops,
        held: &PracticePositions,
    ) -> Result<Option<GroupChange>, &'static str> {
        let of = |id: &str| -> Option<&GroupStop> {
            let id: i64 = id.parse().ok()?;
            groups.groups.iter().find(|group| group.id == id)
        };
        if let Some(group) = id.strip_prefix(press::CHANGE).and_then(of) {
            let text = |amount: Option<Decimal>| {
                amount.map_or_else(String::new, |amount| amount.normalize().to_string())
            };
            self.edit = Some(Edit::Amounts(
                group.id,
                text(group.loss),
                text(group.profit),
            ));
            return Ok(None);
        }
        if let Some(group) = id.strip_prefix(press::REMOVE).and_then(of) {
            // One that is over protects nothing: it goes at once.
            if over(group.state) {
                return Ok(Some(GroupChange::Remove(group.id)));
            }
            self.edit = Some(Edit::Remove(group.id));
            return Ok(None);
        }
        match (id, &self.edit) {
            (press::NOT_NOW, _) => {
                self.edit = None;
                Ok(None)
            }
            (press::SAVE, Some(Edit::Amounts(id, loss, profit))) => {
                let body = group_stops::amounts(loss, profit)?;
                Ok(Some(GroupChange::Amounts(*id, body)))
            }
            (press::REMOVE_NOW, Some(Edit::Remove(id))) => Ok(Some(GroupChange::Remove(*id))),
            (press::SET, _) => {
                let free = free(held, groups);
                let chosen: Vec<_> = free
                    .iter()
                    .filter(|(key, _)| self.chosen.contains(key))
                    .map(|(_, held)| *held)
                    .collect();
                group_stops::new_group(&self.name, &self.loss, &self.profit, &chosen).map(Some)
            }
            _ => Ok(None),
        }
    }

    /// Takes what the engine answered to `asked`.
    fn answered(&mut self, asked: &GroupChange, answer: Result<Kept<()>, LinkError>) {
        self.busy = false;
        self.fault = match answer {
            Ok(Kept::Done(())) => {
                if matches!(asked, GroupChange::Set(_)) {
                    *self = Self {
                        edit: self.edit.take(),
                        cleared: self.cleared + 1,
                        ..Self::default()
                    };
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
            (press::NAME, _) => &mut self.name,
            (press::LOSS, _) => &mut self.loss,
            (press::PROFIT, _) => &mut self.profit,
            (press::NEW_LOSS, Some(Edit::Amounts(_, loss, _))) => loss,
            (press::NEW_PROFIT, Some(Edit::Amounts(_, _, profit))) => profit,
            _ => return false,
        };
        let changed = *slot != text;
        *slot = text;
        if changed {
            self.fault.clear();
        }
        changed
    }
}

/// The widget's page.
#[must_use]
pub fn page(sight: &Sight, form: &Form) -> Page {
    let mut b = Builder::widget();
    let (groups, held) = match sight {
        Sight::Live => {
            b.empty("live", w::PRACTICE_ONLY, w::PRACTICE_ONLY_DETAIL);
            return b.finish();
        }
        Sight::NotRead => {
            b.empty("unread", w::NOT_READ, w::NOT_READ_DETAIL);
            return b.finish();
        }
        Sight::Read(groups, held) => (groups, held),
    };
    for group in &groups.groups {
        show(&mut b, group, form);
    }
    let any = held.positions.iter().any(|held| held.net_qty != 0);
    if !any && groups.groups.is_empty() {
        b.empty("none", w::NO_POSITIONS, w::NO_POSITIONS_DETAIL);
        return b.finish();
    }
    // What went wrong with a group is said at it.
    let here = form.edit.is_none();
    let free = free(held, groups);
    if free.is_empty() {
        if any {
            b.quiet("none-left", w::NONE_LEFT);
        }
        if here && !form.fault.is_empty() {
            b.warning("fault", form.fault.clone());
        }
        b.quiet("how", w::HOW);
        return b.finish();
    }
    b.heading("new", w::NEW, None);
    b.quiet("choose", w::CHOOSE);
    for (key, held) in &free {
        let units = en_in::number(Decimal::from(held.net_qty), 0);
        let price = price_words(held.avg_price);
        b.controls(
            &format!("at:{key}"),
            vec![Control::Switch {
                id: format!("{}{key}", press::PICK),
                label: format!("{}, {units} at {price}", held.symbol),
                on: form.chosen.contains(key),
            }],
        );
    }
    b.pair(
        "amounts",
        vec![
            money(press::LOSS, w::LOSS, &form.loss, form),
            money(press::PROFIT, w::PROFIT, &form.profit, form),
        ],
    );
    b.field(
        press::NAME,
        Field {
            label: Some(w::NAME.to_owned()),
            hint: w::NONE.to_owned(),
            value: Some(form.name.clone()),
            reset: form.cleared,
            readonly: form.busy,
            ..Field::default()
        },
    );
    if here && !form.fault.is_empty() {
        b.warning("fault", form.fault.clone());
    }
    let words = if form.busy { w::ASKING } else { w::SET };
    b.controls(
        "set",
        vec![button(press::SET, words, Look::Primary, form.busy)],
    );
    b.quiet("how", w::HOW);
    b.finish()
}

/// A box for rupees.
fn money(id: &str, label: &str, text: &str, form: &Form) -> NotedField {
    NotedField {
        id: id.to_owned(),
        field: Field {
            label: Some(label.to_owned()),
            hint: w::NONE.to_owned(),
            value: Some(text.to_owned()),
            error: amount(text).is_none().then(|| w::NOT_AN_AMOUNT.to_owned()),
            numeric: true,
            reset: form.cleared,
            readonly: form.busy,
            ..Field::default()
        },
        note: None,
    }
}

/// One group that is set, and what can be done with it.
fn show(b: &mut Builder, group: &GroupStop, form: &Form) {
    let at = |part: &str| format!("{part}:{}", group.id);
    let made = if closing(group.state) || over(group.state) {
        group.pnl.or(group.reached_pnl)
    } else {
        group.pnl
    };
    b.heading(
        &at("group"),
        &group_stops::name(group),
        made.map(|made| en_in::rupees(made, 2)),
    );
    let tone = match group.state {
        GroupState::Watching | GroupState::Closed | GroupState::Ended => Tone::Muted,
        GroupState::NotClosed => Tone::Bad,
        _ => Tone::Warn,
    };
    b.small(&at("state"), state_words(group), tone);
    b.table(&at("legs"), legs(&group.legs));
    let edit = form.edit.as_ref().filter(|edit| edit.id() == group.id);
    if edit.is_some() && !form.fault.is_empty() {
        b.warning(&at("fault"), form.fault.clone());
    }
    let act = |id: &str, words: &str, look| button(id, words, look, form.busy);
    match edit {
        Some(Edit::Amounts(_, loss, profit)) if !closing(group.state) => {
            b.pair(
                &at("amounts"),
                vec![
                    money(press::NEW_LOSS, w::LOSS, loss, form),
                    money(press::NEW_PROFIT, w::PROFIT, profit, form),
                ],
            );
            let save = if form.busy { w::ASKING } else { w::SAVE };
            b.controls(
                &at("act"),
                vec![
                    act(press::SAVE, save, Look::Primary),
                    act(press::NOT_NOW, w::NOT_NOW, Look::Outline),
                ],
            );
        }
        Some(Edit::Remove(_)) => {
            let ask = if closing(group.state) {
                w::REMOVE_CLOSING_ASK
            } else {
                w::REMOVE_ASK
            };
            b.text(&at("ask"), ask, Tone::Plain);
            b.controls(
                &at("act"),
                vec![
                    act(press::REMOVE_NOW, w::REMOVE, Look::Primary),
                    act(press::NOT_NOW, w::KEEP, Look::Outline),
                ],
            );
        }
        _ => {
            let remove = format!("{}{}", press::REMOVE, group.id);
            let change = format!("{}{}", press::CHANGE, group.id);
            let mut row = Vec::new();
            if over(group.state) {
                row.push(act(&remove, w::CLEAR, Look::Outline));
            } else {
                if !closing(group.state) {
                    row.push(act(&change, w::CHANGE, Look::Outline));
                }
                row.push(act(&remove, w::REMOVE, Look::Outline));
            }
            b.controls(&at("act"), row);
        }
    }
    b.rule(&at("rule"));
}

/// A group's positions. A side panel is 344 points wide, and what is past
/// that is cut off.
fn legs(legs: &[GroupLeg]) -> Table {
    let figure = |title: &str, width: f32| {
        let mut c: Column = column(title, width, false);
        c.end = true;
        c.numbers = true;
        c
    };
    let columns = vec![
        column(w::POSITION, 136.0, true),
        figure(w::QTY, 54.0),
        figure(w::AVERAGE, 72.0),
        figure(w::PRICE, 82.0),
    ];
    let price = |price: Option<Decimal>| {
        price.map_or_else(|| "\u{2013}".to_owned(), |price| en_in::number(price, 2))
    };
    let rows = legs
        .iter()
        .map(|leg| -> Vec<Cell> {
            let units = if leg.quantity == 0 {
                w::LEG_CLOSED.to_owned()
            } else {
                en_in::number(Decimal::from(leg.quantity), 0)
            };
            vec![
                noted(leg.symbol.clone(), Some(leg.product.clone()), Tone::Plain),
                noted(units, None, Tone::Plain),
                noted(price(leg.average), None, Tone::Plain),
                noted(
                    price(leg.price),
                    leg.needs_price.then(|| w::OLD_PRICE.to_owned()),
                    if leg.needs_price {
                        Tone::Warn
                    } else {
                        Tone::Plain
                    },
                ),
            ]
        })
        .collect();
    Table { columns, rows }
}

impl ScreenPanel for GroupStopPanel {
    fn shows_amounts(&self) -> bool {
        true
    }

    fn screen(&self, cx: &App) -> Screen {
        Screen::Page(Box::new(page(&self.sight(cx), &self.form)))
    }

    fn act(&mut self, action: Action, _: &mut Window, cx: &mut Context<'_, Self>) {
        if self.form.busy {
            return;
        }
        match action {
            Action::Press { id } => self.pressed(&id, cx),
            Action::Check { id, on } => {
                let Some(key) = id.strip_prefix(press::PICK) else {
                    return;
                };
                if on {
                    self.form.chosen.insert(key.to_owned());
                } else {
                    self.form.chosen.remove(key);
                }
                self.form.fault.clear();
            }
            Action::Field { id, text } => {
                if !self.form.typed(&id, text) {
                    return;
                }
            }
            _ => return,
        }
        cx.notify();
    }
}

impl EventEmitter<PanelEvent> for GroupStopPanel {}
impl Focusable for GroupStopPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}
impl BasePanel for GroupStopPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
}
impl Panel for GroupStopPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(
            desk::WIDGET_GROUP_STOP,
            LinkColour::Unlinked,
            &self.h.appearance,
            cx,
        )
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::WIDGET_GROUP_STOP.into())
    }
}

impl Render for GroupStopPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let mut mount = self.mount.take();
        let shown = screen_host::mounted(
            self,
            &mut mount,
            &self.h.appearance.clone(),
            desk::WIDGET_GROUP_STOP,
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
    use flinttrade_screens::tracking::page::Part;
    use serde_json::{Value, json};

    fn sight(states: &[&str]) -> Sight {
        let groups: Vec<Value> = states
            .iter()
            .zip(1..)
            .map(|(state, id)| {
                json!({"id": id, "name": "Condor", "state": state, "loss": "2500.00",
                    "profit": null, "pnl": "-120.50", "reason": "loss",
                    "legs": [{"exchange": "NFO", "symbol": format!("IN{id}"), "product": "NRML",
                        "quantity": 75, "average": "100", "price": "98.4",
                        "needs_price": false}]})
            })
            .collect();
        let held: Vec<Value> = ["IN1", "FREE"]
            .iter()
            .map(|symbol| {
                json!({"symbol": symbol, "exchange": "NFO", "product": "NRML", "net_qty": 75,
                    "avg_price": 100.0, "realised_pnl": 0.0, "unrealised_pnl": 0.0,
                    "updated_at": ""})
            })
            .collect();
        Sight::Read(
            serde_json::from_value(json!({ "groups": groups })).expect("groups"),
            serde_json::from_value(json!({ "positions": held })).expect("positions"),
        )
    }

    fn press(
        form: &mut Form,
        id: &str,
        sight: &Sight,
    ) -> Result<Option<GroupChange>, &'static str> {
        let Sight::Read(groups, held) = sight else {
            panic!("nothing was read");
        };
        form.press(id, groups, held)
    }

    /// The ids of everything that can be pressed or switched.
    fn controls(page: &Page) -> Vec<String> {
        page.blocks
            .iter()
            .filter_map(|b| match &b.part {
                Part::Controls { controls } => Some(controls),
                _ => None,
            })
            .flatten()
            .filter_map(|c| match c {
                Control::Button { id, .. } | Control::Switch { id, .. } => Some(id.clone()),
                _ => None,
            })
            .collect()
    }

    #[::core::prelude::v1::test]
    fn only_positions_in_no_group_can_be_chosen() {
        let sight = sight(&["watching"]);
        let mut form = Form::default();
        assert_eq!(
            controls(&page(&sight, &form)),
            ["change:1", "remove:1", "pick:NFO:FREE:NRML", "set"]
        );
        // One chosen before it went into a group is left out.
        form.chosen = ["NFO:IN1:NRML", "NFO:FREE:NRML"].map(str::to_owned).into();
        form.profit = "900".to_owned();
        let Ok(Some(GroupChange::Set(body))) = press(&mut form, "set", &sight) else {
            panic!("a group");
        };
        assert_eq!(body["legs"].as_array().map(Vec::len), Some(1));
        assert_eq!(body["legs"][0]["symbol"], "FREE");
    }

    #[::core::prelude::v1::test]
    fn a_stop_is_taken_off_only_when_asked_twice_unless_it_is_over() {
        let sight = sight(&["watching", "closed"]);
        let mut form = Form::default();
        assert_eq!(press(&mut form, "remove:1", &sight), Ok(None));
        assert!(controls(&page(&sight, &form)).contains(&"remove-now".to_owned()));
        assert_eq!(
            press(&mut form, "remove-now", &sight),
            Ok(Some(GroupChange::Remove(1)))
        );
        assert_eq!(press(&mut form, "not-now", &sight), Ok(None));
        assert_eq!(press(&mut form, "remove-now", &sight), Ok(None));
        assert_eq!(
            press(&mut form, "remove:2", &sight),
            Ok(Some(GroupChange::Remove(2)))
        );
    }

    #[::core::prelude::v1::test]
    fn the_amounts_can_change_until_it_closes() {
        let watched = sight(&["watching"]);
        let mut form = Form::default();
        assert_eq!(press(&mut form, "change:1", &watched), Ok(None));
        assert_eq!(
            form.edit,
            Some(Edit::Amounts(1, "2500".to_owned(), String::new()))
        );
        assert!(form.typed("new-loss", "2000".to_owned()));
        assert_eq!(
            press(&mut form, "save", &watched),
            Ok(Some(GroupChange::Amounts(
                1,
                json!({"loss": "2000", "profit": null})
            )))
        );
        for state in ["closing", "not_closed"] {
            let shown = controls(&page(&sight(&[state]), &form));
            assert!(!shown.contains(&"save".to_owned()), "{state}");
            assert!(!shown.contains(&"change:1".to_owned()), "{state}");
            assert!(shown.contains(&"remove:1".to_owned()), "{state}");
        }
    }

    #[::core::prelude::v1::test]
    fn a_refusal_keeps_what_was_typed_and_a_success_empties_it() {
        let asked = GroupChange::Set(Value::Null);
        let mut form = Form {
            loss: "2500".to_owned(),
            busy: true,
            ..Form::default()
        };
        form.answered(&asked, Err(LinkError::SessionEnded));
        assert_eq!((form.fault.as_str(), form.busy), (w::LOST, false));
        assert_eq!(form.loss, "2500");
        form.answered(&asked, Ok(Kept::Done(())));
        assert_eq!(
            form,
            Form {
                cleared: 1,
                ..Form::default()
            }
        );
    }

    #[::core::prelude::v1::test]
    fn the_table_fits_a_narrow_panel() {
        let wide: f32 = legs(&[]).columns.iter().map(|c| c.width).sum();
        assert!(wide <= 344.0, "{wide}");
    }
}
