//! The Price alerts widget: a price to wait for in the instrument on its
//! link colour, those that wait, and those that were reached
//! ([`crate::price_alerts`]). Nothing here places an order.
//!
//! The Crypto widget's page of one contract shows the same rows
//! ([`rows`]).
//!
//! Its screen is NSH's ([`crate::screen_host`]): a page of blocks ([`page`]).

use flinttrade_core::Decimal;
use flinttrade_desk_core::crypto::read_price;
use flinttrade_desk_core::engine::client::CompanyRead;
use flinttrade_screens::tracking::{
    Action, Screen, Tone,
    board::{Cell, Table},
    page::{Field, Look, NotedField, Page},
};
use flinttrade_view::price_alerts::{AlertChange, PriceAlert, price_text, rises};
use flinttrade_view::words::{desk, price_alerts as w};
use flinttrade_view::{en_in, theme::LinkColour};
use gpui_kit::component::{
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    menu::PopupMenu,
};
use gpui_kit::*;
use serde_json::Value;

use super::{WidgetHandles, depth};
use crate::{
    instrument::Instrument,
    page::{Builder, button, column, noted, tab},
    price_alerts::Shown,
    screen_host::{self, Mount, ScreenPanel},
};

/// The name the layout knows the widget by.
pub const NAME: &str = "PriceAlerts";

mod press {
    pub const PICK: &str = "pick-";
}
/// The button that sets one.
pub const SET: &str = "alert-set";
/// The box for its price.
pub const PRICE: &str = "alert-price";
/// Before the number of the one a press removes.
pub const REMOVE: &str = "alert-remove-";

/// A price box: its text, and how many times it was emptied, which is what
/// empties the box on screen.
#[derive(Clone, Debug, Default)]
pub struct Typed {
    /// The text.
    pub text: String,
    /// The times it was emptied.
    pub emptied: u64,
}

impl Typed {
    /// Empties the box.
    pub fn clear(&mut self) {
        self.text.clear();
        self.emptied += 1;
    }
}

/// What an alert would be for.
#[derive(Clone, Copy, Debug)]
pub struct For<'a> {
    /// The exchange segment.
    pub exchange: &'a str,
    /// The symbol as the exchange writes it.
    pub symbol: &'a str,
    /// Its price now.
    pub now: Option<Decimal>,
    /// The price, as typed.
    pub typed: &'a Typed,
}

impl For<'_> {
    /// The price typed and which way the price must go, when both are known.
    #[must_use]
    pub fn ready(&self) -> Option<(Decimal, bool)> {
        let price = read_price(&self.typed.text)?;
        Some((price, rises(self.now?, price)?))
    }

    /// The alert the button sets, with the `instrument` its prices come by.
    #[must_use]
    pub fn change(&self, instrument: Option<String>) -> Option<AlertChange> {
        let (price, rises) = self.ready()?;
        Some(AlertChange::Add {
            exchange: self.exchange.to_owned(),
            symbol: self.symbol.to_owned(),
            instrument,
            price,
            rises,
        })
    }
}

/// What the page shows.
#[derive(Clone, Debug)]
pub struct Sight<'a> {
    /// The instrument on its link colour.
    pub shown: Instrument,
    /// The instruments on offer.
    pub offered: &'a [(Instrument, String)],
    /// Its contract, when the live prices know it.
    pub of: Option<For<'a>>,
    /// The desk is signed in to the engine.
    pub signed_in: bool,
    /// The alerts.
    pub alerts: Shown<'a>,
}

/// The Price alerts widget's panel.
pub struct PriceAlertsPanel {
    h: WidgetHandles,
    link: LinkColour,
    /// The widget's own pick, kept for when it is not linked.
    own: Instrument,
    /// What the price was typed for.
    followed: Instrument,
    typed: Typed,
    mount: Option<Mount>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl PriceAlertsPanel {
    /// A widget restored from `saved`, or a new one on `default_link`.
    pub fn new(
        h: &WidgetHandles,
        saved: Option<&Value>,
        default_link: LinkColour,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let own = super::chart::saved_instrument(saved);
        let mut panel = Self {
            h: h.clone(),
            link: super::saved_link(saved, default_link),
            own,
            followed: own,
            typed: Typed::default(),
            mount: None,
            focus: cx.focus_handle(),
            _subs: vec![
                cx.observe(&h.appearance, |_, _, cx| cx.notify()),
                cx.observe(&h.market, |_, _, cx| cx.notify()),
                cx.observe(&h.price_alerts, |_, _, cx| cx.notify()),
                cx.observe(&h.links, |this, _, cx| this.follow(cx)),
            ],
        };
        panel.follow(cx);
        panel
    }

    /// The instrument on its link colour.
    fn shown(&self, cx: &App) -> Instrument {
        self.h.links.read(cx).links.follow(self.link, self.own)
    }

    fn follow(&mut self, cx: &mut Context<'_, Self>) {
        let shown = self.shown(cx);
        if shown != self.followed {
            self.followed = shown;
            // A price is one instrument's own.
            self.typed.clear();
        }
        cx.notify();
    }

    fn set(&mut self, cx: &mut Context<'_, Self>) {
        let market = self.h.market.read(cx);
        let book = market.live.book();
        let Some(contract) = book.and_then(|book| book.contract(self.followed)) else {
            return;
        };
        let of = For {
            exchange: contract.exchange,
            symbol: &contract.symbol,
            now: market.live.quote(self.followed).map(|quote| quote.last),
            typed: &self.typed,
        };
        if let Some(change) = of.change(Some(contract.instrument.to_string())) {
            // A second press would set another, once this one is reached.
            self.typed.clear();
            let alerts = self.h.price_alerts.clone();
            alerts.update(cx, |alerts, cx| alerts.change(&change, cx));
        }
    }

    fn set_link(&mut self, link: LinkColour, cx: &mut Context<'_, Self>) {
        if link != self.link {
            // Leaving a colour keeps what it showed as the widget's own.
            self.own = self.shown(cx);
            self.link = link;
            self.follow(cx);
            self.h.save.update(cx, |_, cx| cx.notify());
        }
    }
}

/// The change a press on Remove asks for.
#[must_use]
pub fn removes(id: &str) -> Option<AlertChange> {
    let id = id.strip_prefix(REMOVE)?.parse().ok()?;
    Some(AlertChange::Remove(id))
}

/// The box for a price, the button that sets the alert, and what it would
/// do. `label` names the box.
pub fn form(b: &mut Builder, of: &For<'_>, label: &str, alerts: &Shown<'_>) {
    let typed = read_price(&of.typed.text);
    let empty = of.typed.text.trim().is_empty();
    b.pair(
        "alert",
        vec![NotedField {
            id: PRICE.to_owned(),
            field: Field {
                label: Some(label.to_owned()),
                value: Some(of.typed.text.clone()),
                error: (typed.is_none() && !empty).then(|| w::NOT_A_PRICE.to_owned()),
                numeric: true,
                reset: of.typed.emptied,
                ..Field::default()
            },
            note: None,
        }],
    );
    let ready = of.ready();
    let label = if alerts.busy && alerts.removing.is_none() {
        w::SETTING
    } else {
        w::SET
    };
    b.controls(
        "alert-act",
        vec![button(
            SET,
            label,
            Look::Primary,
            ready.is_none() || alerts.busy,
        )],
    );
    if let Some(why) = alerts.refused {
        b.warning("alert-refused", why);
    }
    if let Some((price, rises)) = ready {
        let price = price_text(of.exchange, price);
        b.quiet("alert-will", w::will(of.symbol, rises, &price));
    } else if of.now.is_none() {
        b.quiet("alert-will", w::NO_PRICE);
    } else if typed.is_some() {
        b.quiet("alert-will", w::THERE);
    }
}

/// The alerts of `list` that `shown` picks: those that wait, then those that
/// were reached, each with its Remove. Answers whether there was any.
pub fn rows(
    b: &mut Builder,
    list: &[PriceAlert],
    removing: Option<u64>,
    shown: impl Fn(&PriceAlert) -> bool,
) -> bool {
    let row = |one: &PriceAlert| {
        let detail = match &one.reached {
            Some(reached) => w::went(one.rises, &en_in::date_time(reached.at)),
            None if one.watched == Some(false) => {
                format!("{}, {}", w::way(one.rises), w::NOT_WATCHED)
            }
            None => w::way(one.rises).to_owned(),
        };
        let price = match &one.reached {
            Some(reached) => price_text(&one.exchange, reached.price),
            None => one.target(),
        };
        let goes = removing == Some(one.id);
        let mut remove = Cell::plain(if goes { w::REMOVING } else { w::REMOVE });
        remove.press = (!goes).then(|| format!("{REMOVE}{}", one.id));
        vec![
            noted(one.symbol.as_str(), Some(detail), Tone::Plain),
            Cell::plain(price),
            remove,
        ]
    };
    let mut any = false;
    for (id, heading, reached) in [
        ("alerts-waiting", w::WAITING, false),
        ("alerts-reached", w::REACHED_LIST, true),
    ] {
        let rows: Vec<_> = list
            .iter()
            .filter(|one| one.reached.is_some() == reached && shown(one))
            .map(row)
            .collect();
        if rows.is_empty() {
            continue;
        }
        any = true;
        b.heading(&format!("{id}-heading"), heading, None);
        let columns = vec![
            column(w::WHAT, 150.0, true),
            column(w::AT, 100.0, false),
            column("", 80.0, false),
        ];
        b.table(id, Table { columns, rows });
    }
    any
}

/// The widget's page.
#[must_use]
pub fn page(sight: &Sight<'_>) -> Page {
    let mut b = Builder::widget();
    if !sight.signed_in {
        b.empty("nothing", w::NEEDS_ENGINE, w::NEEDS_ENGINE_DETAIL);
        return b.finish();
    }
    let list = match sight.alerts.known {
        // A part of a second: nothing is said of it.
        None => return b.finish(),
        Some(CompanyRead::Read(list)) => list,
        Some(CompanyRead::Never) => {
            b.empty("nothing", w::NEVER, w::NEVER_DETAIL);
            return b.finish();
        }
        Some(CompanyRead::Later | CompanyRead::SignIn | CompanyRead::None) => {
            b.empty("nothing", w::LATER, w::LATER_DETAIL);
            return b.finish();
        }
    };
    let offered = sight.offered.iter().enumerate();
    b.controls(
        "pick",
        offered
            .map(|(at, (one, label))| {
                let id = format!("{}{at}", press::PICK);
                tab(&id, label, *one == sight.shown)
            })
            .collect(),
    );
    let nothing = Typed::default();
    let of = sight.of.unwrap_or(For {
        exchange: "",
        symbol: "",
        now: None,
        typed: &nothing,
    });
    let now = of.now.map(|now| price_text(of.exchange, now));
    b.heading("what", &sight.shown.symbol(), now);
    form(&mut b, &of, w::NEW, &sight.alerts);
    if !rows(&mut b, &list.alerts, sight.alerts.removing, |_| true) {
        b.empty("none", w::NONE, w::NONE_DETAIL);
    }
    b.quiet("how", w::HOW);
    b.finish()
}

impl ScreenPanel for PriceAlertsPanel {
    fn screen(&self, cx: &App) -> Screen {
        let shown = self.shown(cx);
        let market = self.h.market.read(cx);
        let contract = market.live.book().and_then(|book| book.contract(shown));
        let of = contract.as_ref().map(|contract| For {
            exchange: contract.exchange,
            symbol: &contract.symbol,
            now: market.live.quote(shown).map(|quote| quote.last),
            typed: &self.typed,
        });
        let engine = self.h.practice.read(cx).engine();
        Screen::Page(Box::new(page(&Sight {
            shown,
            offered: &depth::choices(market, shown),
            of,
            signed_in: engine.read(cx).reader().is_some(),
            alerts: self.h.price_alerts.read(cx).shown(),
        })))
    }

    fn act(&mut self, action: Action, _: &mut Window, cx: &mut Context<'_, Self>) {
        match action {
            Action::Press { id } if id == SET => self.set(cx),
            Action::Press { id } => {
                if let Some(change) = removes(&id) {
                    let alerts = self.h.price_alerts.clone();
                    alerts.update(cx, |alerts, cx| alerts.change(&change, cx));
                } else if let Some(at) = id
                    .strip_prefix(press::PICK)
                    .and_then(|at| at.parse::<usize>().ok())
                {
                    let offered = depth::choices(self.h.market.read(cx), self.shown(cx));
                    let Some((one, _)) = offered.get(at) else {
                        return;
                    };
                    self.own = *one;
                    let link = self.link;
                    self.h.links.update(cx, |l, cx| l.set(link, *one, cx));
                    self.follow(cx);
                    self.h.save.update(cx, |_, cx| cx.notify());
                }
            }
            Action::Field { id, text } if id == PRICE => self.typed.text = text,
            _ => return,
        }
        cx.notify();
    }
}

impl EventEmitter<PanelEvent> for PriceAlertsPanel {}
impl Focusable for PriceAlertsPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}
impl BasePanel for PriceAlertsPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        let mut saved = super::with_link(Value::Null, self.link);
        if let Value::Object(map) = &mut saved {
            map.insert("instrument".to_owned(), serde_json::json!(self.own));
        }
        state.info = PanelInfo::panel(saved);
        state
    }
}
impl Panel for PriceAlertsPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(
            format!("{} · {}", desk::WIDGET_PRICE_ALERTS, self.shown(cx).short()),
            self.link,
            &self.h.appearance,
            cx,
        )
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::WIDGET_PRICE_ALERTS.into())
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

impl Render for PriceAlertsPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let mut mount = self.mount.take();
        let shown = screen_host::mounted(
            self,
            &mut mount,
            &self.h.appearance.clone(),
            desk::WIDGET_PRICE_ALERTS,
            window,
            cx,
        );
        self.mount = mount;
        shown
    }
}

#[cfg(test)]
mod tests {
    use flinttrade_view::price_alerts::PriceAlertList;

    use super::*;

    fn known() -> CompanyRead<PriceAlertList> {
        let list = serde_json::from_value(serde_json::json!({"alerts": [
            {"id": 3, "exchange": "NSE", "symbol": "ITC", "price": "410.5", "rises": true,
             "watched": false},
            {"id": 2, "exchange": "CRYPTO", "symbol": "BTCUSD", "price": "100000", "rises": false,
             "watched": true,
             "reached": {"at": "2026-12-31T03:10:00+05:30", "price": "99999.5"}},
        ]}));
        CompanyRead::Read(list.expect("alerts"))
    }

    fn shown(known: &CompanyRead<PriceAlertList>) -> Shown<'_> {
        Shown {
            known: Some(known),
            refused: None,
            busy: false,
            removing: None,
        }
    }

    fn text(of: Option<For<'_>>, alerts: Shown<'_>) -> String {
        let page = page(&Sight {
            shown: Instrument::default(),
            offered: &[],
            of,
            signed_in: true,
            alerts,
        });
        format!("{:?}", page.blocks)
    }

    fn typed(text: &str) -> Typed {
        Typed {
            text: text.to_owned(),
            emptied: 0,
        }
    }

    fn itc(typed: &Typed, now: Option<Decimal>) -> For<'_> {
        For {
            exchange: "NSE",
            symbol: "ITC",
            now,
            typed,
        }
    }

    #[::core::prelude::v1::test]
    fn the_price_now_says_which_way_it_must_go() {
        let list = known();
        let now = Some(Decimal::from(400));
        let page = text(Some(itc(&typed("410.5"), now)), shown(&list));
        assert!(
            page.contains("Tells you when ITC rises to ₹410.50."),
            "{page}"
        );
        assert!(page.contains("look: Primary, disabled: false"));
        let page = text(Some(itc(&typed("390"), now)), shown(&list));
        assert!(page.contains("ITC falls to ₹390.00"));
        for (price, now, words) in [
            ("400", now, w::THERE),
            ("ten", now, w::NOT_A_PRICE),
            ("410", None, w::NO_PRICE),
        ] {
            let page = text(Some(itc(&typed(price), now)), shown(&list));
            assert!(page.contains(words), "{price}");
            assert!(!page.contains("look: Primary, disabled: false"), "{price}");
        }
        assert_eq!(itc(&typed(""), now).change(None), None);
    }

    #[::core::prelude::v1::test]
    fn emptying_the_box_empties_it_on_screen_too() {
        let list = known();
        let mut price = typed("410.5");
        let full = text(Some(itc(&price, None)), shown(&list));
        assert!(full.contains("reset: 0"), "{full}");
        price.clear();
        let page = text(Some(itc(&price, None)), shown(&list));
        assert!(page.contains("reset: 1") && !page.contains("\"410.5\""));
    }

    #[::core::prelude::v1::test]
    fn those_that_wait_and_those_reached_can_be_removed() {
        let list = known();
        let page = text(None, shown(&list));
        for words in [
            "Rises to, no price now",
            "₹410.50",
            "Fell, ",
            "03:10",
            "$99,999.50",
            "alert-remove-3",
            "alert-remove-2",
        ] {
            assert!(page.contains(words), "{words}: {page}");
        }
        let going = Shown {
            busy: true,
            removing: Some(3),
            refused: Some("Why not."),
            ..shown(&list)
        };
        let page = text(None, going);
        assert!(page.contains(w::REMOVING) && !page.contains("alert-remove-3"));
        assert!(page.contains("Why not."));
        assert_eq!(removes("alert-remove-12"), Some(AlertChange::Remove(12)));
        assert_eq!(removes("pick-1"), None);
        let none = CompanyRead::Read(PriceAlertList::default());
        assert!(text(None, shown(&none)).contains(w::NONE));
    }
}
