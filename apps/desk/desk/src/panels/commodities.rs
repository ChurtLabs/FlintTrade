//! The Commodities and the Currency widget: MCX's or NSE's currency futures
//! with their prices, what a lot holds and is worth now, and how long each can
//! be held
//! ([`flinttrade_view::engine::PriceCommodities`]). A press on one shows it on
//! the widget's link colour, so the chart, the option chain and the order
//! ticket follow it.
//!
//! It only reads: nothing here places an order.
//!
//! Its screen is NSH's ([`crate::screen_host`]): a page of blocks ([`page`]).

use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, Instant},
};

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_desk_core::{
    commodities::{Hours, Left, front, hours, left, lot_margin, lot_value},
    engine::client::CompanyRead,
    quotes::Quote,
};
use flinttrade_screens::tracking::{
    Action, Screen, Tone,
    board::{Cell, Table},
    page::{Look, Page},
};
use flinttrade_view::engine::{ListedCommodity, PriceCommodities};
use flinttrade_view::system::Line;
use flinttrade_view::words::commodities as w;
use flinttrade_view::{en_in, theme::LinkColour, words::desk};
use gpui_kit::component::{
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    menu::PopupMenu,
};
use gpui_kit::*;
use serde_json::Value;

use super::WidgetHandles;
use super::payoff::Following;
use crate::{
    engine::{EngineLink, now_ist},
    instrument::Instrument,
    page::{Builder, button, column, noted},
    screen_host::{self, Mount, OnShow, ScreenPanel},
    underlying::Underlying,
};

/// The name the layout knows the Commodities widget by.
pub const NAME: &str = "Commodities";
/// The name it knows the Currency widget by.
pub const CURRENCY: &str = "Currency";

/// Which of the two widgets it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// MCX's contracts.
    Commodities,
    /// NSE's currency contracts.
    Currency,
}

impl Kind {
    const fn words(self) -> w::Of {
        match self {
            Self::Commodities => w::COMMODITIES,
            Self::Currency => w::CURRENCIES,
        }
    }

    /// A price with the decimals all of its have.
    fn price(self, price: Decimal) -> String {
        let places = match self {
            Self::Commodities => 2,
            Self::Currency => 4,
        };
        en_in::number(price, places)
    }

    const fn title(self) -> &'static str {
        match self {
            Self::Commodities => desk::WIDGET_COMMODITIES,
            Self::Currency => desk::WIDGET_CURRENCY,
        }
    }
}

/// How long the list stands: it changes once a day.
const FRESH: Duration = Duration::from_mins(30);
/// How long until a read that failed is tried again.
const AGAIN: Duration = Duration::from_mins(1);
/// How often the widget looks whether it is time to.
const BEAT: Duration = Duration::from_secs(20);

mod press {
    pub const AGAIN: &str = "again";
    pub const BACK: &str = "back";
    pub const ONE: &str = "one-";
}

/// The list, `None` while it is read.
type Known = Option<CompanyRead<PriceCommodities>>;

/// The panel of either widget.
pub struct CommoditiesPanel {
    kind: Kind,
    h: WidgetHandles,
    engine: Entity<EngineLink>,
    link: LinkColour,
    /// The code of the one looked at.
    on: Option<String>,
    known: Known,
    generation: Option<u64>,
    /// When it was asked for, and whether it came.
    asked: Option<(Instant, bool)>,
    reading: Option<Task<()>>,
    on_show: OnShow,
    mount: Option<Mount>,
    focus: FocusHandle,
    _beat: Task<()>,
    _subs: Vec<Subscription>,
}

impl CommoditiesPanel {
    /// A widget restored from `saved`, or a new one on `default_link`.
    pub fn new(
        kind: Kind,
        h: &WidgetHandles,
        saved: Option<&Value>,
        default_link: LinkColour,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let engine = h.practice.read(cx).engine().clone();
        Following::until_closed(h, cx);
        let beat = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(BEAT).await;
                let beaten = this.update(cx, |this, cx| {
                    // A hidden one does not read.
                    if this.on_show.seen() {
                        this.ask(cx);
                        cx.notify();
                    }
                });
                if beaten.is_err() {
                    break;
                }
            }
        });
        let mut panel = Self {
            kind,
            h: h.clone(),
            link: super::saved_link(saved, default_link),
            on: None,
            known: None,
            generation: None,
            asked: None,
            reading: None,
            on_show: OnShow::default(),
            mount: None,
            focus: cx.focus_handle(),
            _beat: beat,
            _subs: vec![
                cx.observe(&h.appearance, |_, _, cx| cx.notify()),
                cx.observe(&h.market, |_, _, cx| cx.notify()),
                cx.observe(&engine, |this, _, cx| this.follow_engine(cx)),
            ],
            engine,
        };
        panel.follow_engine(cx);
        panel
    }

    /// A new sign-in reads the list again.
    fn follow_engine(&mut self, cx: &mut Context<'_, Self>) {
        let now = self.engine.read(cx).reader().map(|r| r.generation);
        if now != self.generation {
            self.generation = now;
            self.known = None;
            self.asked = None;
            self.reading = None;
        }
        self.ask(cx);
        cx.notify();
    }

    /// Asks for the list when it was not read lately.
    fn ask(&mut self, cx: &mut Context<'_, Self>) {
        let stands = self.asked.is_some_and(|(at, came)| {
            // Another day has other hours and other last days.
            let today = !came || self.day() == Some(now_ist().date());
            today && at.elapsed() < if came { FRESH } else { AGAIN }
        });
        if stands || self.reading.is_some() {
            return;
        }
        let Some(reader) = self.engine.read(cx).reader() else {
            return;
        };
        let generation = reader.generation;
        let kind = self.kind;
        let job = cx.background_executor().spawn(async move {
            match kind {
                Kind::Commodities => reader.client.price_commodities(&reader.session),
                Kind::Currency => reader.client.price_currencies(&reader.session),
            }
        });
        self.reading = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                if this.generation != Some(generation) {
                    return;
                }
                this.reading = None;
                let read = match result {
                    Ok(read) => read,
                    Err(error) => {
                        let engine = this.engine.clone();
                        engine.update(cx, |link, cx| link.read_failed(generation, &error, cx));
                        CompanyRead::Later
                    }
                };
                let came = matches!(read, CompanyRead::Read(_));
                // One that fails keeps the list read before.
                if came || !matches!(this.known, Some(CompanyRead::Read(_))) {
                    this.known = Some(read);
                }
                this.asked = Some((Instant::now(), came));
                this.stream(cx);
                cx.notify();
            });
        }));
    }

    fn list(&self) -> Option<&PriceCommodities> {
        match &self.known {
            Some(CompanyRead::Read(list)) => Some(list),
            _ => None,
        }
    }

    fn day(&self) -> Option<time::Date> {
        self.list().map(|list| list.day.0)
    }

    /// Has the futures listed streamed.
    fn stream(&self, cx: &mut Context<'_, Self>) {
        let wanted: Option<BTreeSet<Instrument>> = self.list().map(|list| {
            let listed = list.commodities.iter();
            listed
                .filter_map(|one| Underlying::new(&one.code))
                .map(Instrument::future)
                .collect()
        });
        let id = cx.entity_id().as_u64();
        self.h
            .links
            .update(cx, |l, cx| l.chain_shows(id, wanted, cx));
    }

    /// Looks at the one coded `code`, on the link colour too.
    fn look_at(&mut self, code: &str, cx: &mut Context<'_, Self>) {
        self.on = Some(code.to_owned());
        if self.link != LinkColour::Unlinked
            && let Some(on) = Underlying::new(code)
        {
            let link = self.link;
            self.h
                .links
                .update(cx, |l, cx| l.set(link, Instrument::future(on), cx));
        }
        cx.notify();
    }

    fn set_link(&mut self, link: LinkColour, cx: &mut Context<'_, Self>) {
        if link != self.link {
            self.link = link;
            self.h.save.update(cx, |_, cx| cx.notify());
            cx.notify();
        }
    }

    /// The prices the live feed has, by code.
    fn prices(&self, cx: &App) -> BTreeMap<String, Quote> {
        let live = &self.h.market.read(cx).live;
        let listed = self.list().into_iter().flat_map(|list| &list.commodities);
        listed
            .filter_map(|one| {
                let quote = live.quote(Instrument::future(Underlying::new(&one.code)?))?;
                Some((one.code.clone(), quote))
            })
            .collect()
    }
}

/// The widget's page at `now`. `known` is `None` when the desk is not signed
/// in to the engine, `on` is the code of the one looked at, and `linked` says
/// whether the widget has a link colour.
#[must_use]
pub fn page(
    kind: Kind,
    known: Option<&Known>,
    prices: &BTreeMap<String, Quote>,
    on: Option<&str>,
    linked: bool,
    now: IstDateTime,
) -> Page {
    let mut b = Builder::widget();
    let of = kind.words();
    let Some(known) = known else {
        b.empty("nothing", of.needs_engine, w::NEEDS_ENGINE_DETAIL);
        return b.finish();
    };
    b.place(format!("{on:?}"));
    let list = match known {
        Some(CompanyRead::Read(list)) => list,
        None => {
            b.empty("why", of.reading, "");
            return b.finish();
        }
        Some(CompanyRead::Later | CompanyRead::SignIn) => {
            b.empty("why", of.later, w::LATER_DETAIL);
            b.controls(
                "retry",
                vec![button(press::AGAIN, w::AGAIN, Look::Outline, false)],
            );
            return b.finish();
        }
        Some(CompanyRead::None | CompanyRead::Never) => {
            b.empty("why", w::NEVER, w::NEVER_DETAIL);
            return b.finish();
        }
    };
    let looked = on.and_then(|on| list.commodities.iter().find(|one| one.code == on));
    if let Some(one) = looked {
        b.controls(
            "back",
            vec![button(press::BACK, of.back, Look::Outline, false)],
        );
        one_commodity(&mut b, kind, one, prices.get(&one.code), linked, now);
        return b.finish();
    }
    b.quiet("hours", day(&of, list, now));
    if list.commodities.is_empty() {
        b.empty("none", w::NONE, of.none_detail);
        return b.finish();
    }
    let rows = list.commodities.iter().filter_map(|one| {
        let future = front(one, now.date())?;
        let mut name = noted(
            one.name.as_str(),
            Some(en_in::day_month(future.expiry.0)),
            Tone::Plain,
        );
        name.press = Some(format!("{}{}", press::ONE, one.code));
        let quote = prices.get(&one.code);
        let price = quote.map_or_else(|| desk::NO_VALUE.to_owned(), |quote| kind.price(quote.last));
        Some(vec![
            name,
            noted(price, Some(w::per(&one.per)), Tone::Plain),
            Cell::toned(
                quote.map_or_else(|| desk::NO_VALUE.to_owned(), Quote::change_pct_text),
                moved(quote),
            ),
        ])
    });
    let table = Table {
        columns: vec![
            column(of.column, 146.0, true),
            column(w::PRICE, 110.0, false),
            column(w::CHANGE, 76.0, false),
        ],
        rows: rows.collect(),
    };
    b.table("list", table);
    b.quiet("note", w::LIST_NOTE);
    b.finish()
}

/// Whether it rose or fell.
fn moved(quote: Option<&Quote>) -> Tone {
    match quote.and_then(Quote::up) {
        Some(true) => Tone::Up,
        Some(false) => Tone::Down,
        None => Tone::Muted,
    }
}

/// The market's hours, in words.
fn day(of: &w::Of, list: &PriceCommodities, now: IstDateTime) -> String {
    match hours(list, now) {
        Hours::Unknown => of.hours_unknown.to_owned(),
        Hours::Shut => w::shut(of.market),
        Hours::Opens(at) => w::opens(of.market, &en_in::time_hm(at)),
        Hours::Until(at) => w::until(of.market, &en_in::time_hm(at)),
        Hours::Closed(at) => w::closed(of.market, &en_in::time_hm(at)),
    }
}

fn one_commodity(
    b: &mut Builder,
    kind: Kind,
    one: &ListedCommodity,
    quote: Option<&Quote>,
    linked: bool,
    now: IstDateTime,
) {
    let of = kind.words();
    b.heading("who", &one.name, Some(one.code.clone()));
    b.figure(
        "price",
        &quote.map_or_else(|| desk::NO_VALUE.to_owned(), |quote| kind.price(quote.last)),
        &quote.map_or_else(
            || w::per(&one.per),
            |quote| format!("{} · {}", quote.change_pct_text(), w::per(&one.per)),
        ),
        moved(quote),
    );
    let today = now.date();
    let mut lines = Vec::new();
    let mut line = |label: &'static str, value: String| {
        lines.push(Line {
            label,
            value,
            detail: None,
            tone: Default::default(),
        });
    };
    line(w::LOT, one.lot.clone());
    let worth = quote.and_then(|quote| lot_value(one, quote.last));
    line(
        w::LOT_VALUE,
        worth.map_or_else(
            || desk::NO_VALUE.to_owned(),
            |worth| en_in::rupees(worth, 0),
        ),
    );
    let blocks = quote.and_then(|quote| lot_margin(one, quote.last));
    line(
        w::MARGIN,
        blocks.map_or_else(
            || desk::NO_VALUE.to_owned(),
            |blocks| en_in::rupees(blocks, 0),
        ),
    );
    line(w::RUPEE, en_in::rupees(Decimal::from(one.price_units), 0));
    line(
        w::ENDS,
        if one.delivers {
            w::IN_GOODS
        } else {
            w::IN_CASH
        }
        .to_owned(),
    );
    line(
        w::OPTIONS,
        one.options
            .map_or_else(|| w::NO_OPTIONS.to_owned(), |day| en_in::date(day.0)),
    );
    b.line_list("lines", &lines);
    let rows = one.futures.iter().map(|future| {
        let last = match left(future.last_day.0, today) {
            Left::Until(day) if day == today => Cell::toned(en_in::date(day), Tone::Warn),
            Left::Until(day) => Cell::plain(en_in::date(day)),
            Left::Over => Cell::toned(w::OVER, Tone::Muted),
        };
        vec![Cell::plain(en_in::date(future.expiry.0)), last]
    });
    b.heading("futures", w::LATER_ONES, None);
    let table = Table {
        columns: vec![
            column(w::EXPIRES, 150.0, true),
            column(w::LAST_DAY, 150.0, false),
        ],
        rows: rows.collect(),
    };
    b.table("futures-list", table);
    b.quiet(
        "end",
        if one.delivers {
            w::GOODS_NOTE
        } else {
            of.cash_note
        },
    );
    b.quiet(
        "trade",
        if linked {
            of.linked_note
        } else {
            of.unlinked_note
        },
    );
    b.quiet("margin", of.margin_note);
    if let Some(rule) = of.rule_note {
        b.quiet("rule", rule);
    }
}

impl ScreenPanel for CommoditiesPanel {
    fn on_show(&mut self) -> Option<&mut OnShow> {
        Some(&mut self.on_show)
    }

    fn screen(&self, cx: &App) -> Screen {
        let signed_in = self.engine.read(cx).reader().is_some();
        Screen::Page(Box::new(page(
            self.kind,
            signed_in.then_some(&self.known),
            &self.prices(cx),
            self.on.as_deref(),
            self.link != LinkColour::Unlinked,
            now_ist(),
        )))
    }

    fn act(&mut self, action: Action, _: &mut Window, cx: &mut Context<'_, Self>) {
        let Action::Press { id } = action else {
            return;
        };
        match id.as_str() {
            press::AGAIN => {
                self.asked = None;
                self.known = None;
                self.ask(cx);
                cx.notify();
            }
            press::BACK => {
                self.on = None;
                cx.notify();
            }
            _ => {
                if let Some(code) = id.strip_prefix(press::ONE) {
                    self.look_at(code, cx);
                }
            }
        }
    }
}

impl EventEmitter<PanelEvent> for CommoditiesPanel {}
impl Focusable for CommoditiesPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}
impl BasePanel for CommoditiesPanel {
    fn panel_name(&self) -> &'static str {
        match self.kind {
            Kind::Commodities => NAME,
            Kind::Currency => CURRENCY,
        }
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        let saved = serde_json::json!({});
        state.info = PanelInfo::panel(super::with_link(saved, self.link));
        state
    }
}
impl Panel for CommoditiesPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(self.kind.title(), self.link, &self.h.appearance, cx)
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(self.kind.title().into())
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

impl Render for CommoditiesPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        self.on_show.drawn();
        let mut mount = self.mount.take();
        let shown = screen_host::mounted(
            self,
            &mut mount,
            &self.h.appearance.clone(),
            self.kind.title(),
            window,
            cx,
        );
        self.mount = mount;
        shown
    }
}

#[cfg(test)]
mod tests {
    use flinttrade_screens::tracking::page::Part as Block;
    use flinttrade_view::engine::{CommodityFuture, CommoditySession, ListedDay};
    use time::macros::{date, time};

    use super::*;

    fn now() -> IstDateTime {
        IstDateTime::new(date!(2026 - 12 - 30), time!(19:00))
    }

    fn future(instrument: &str, expiry: time::Date, last_day: time::Date) -> CommodityFuture {
        CommodityFuture {
            instrument: instrument.into(),
            expiry: ListedDay(expiry),
            last_day: ListedDay(last_day),
        }
    }

    fn known() -> Known {
        let row = |code: &str, name: &str, units, delivers, futures| ListedCommodity {
            code: code.into(),
            name: name.into(),
            lot: "100 barrels".into(),
            per: "barrel".into(),
            price_units: units,
            margin_pct: 35,
            delivers,
            futures,
            options: None,
        };
        Some(CompanyRead::Read(PriceCommodities {
            day: ListedDay(date!(2026 - 12 - 30)),
            session: Some(CommoditySession {
                opens: Some("09:00".into()),
                closes: Some("23:55".into()),
            }),
            commodities: vec![
                row(
                    "CRUDEOIL",
                    "Crude Oil",
                    100,
                    false,
                    vec![future(
                        "MCX:1",
                        date!(2027 - 01 - 18),
                        date!(2027 - 01 - 18),
                    )],
                ),
                row(
                    "ZINC",
                    "Zinc",
                    5_000,
                    true,
                    vec![
                        future("MCX:2", date!(2026 - 12 - 31), date!(2026 - 12 - 28)),
                        future("MCX:3", date!(2027 - 01 - 29), date!(2027 - 01 - 26)),
                    ],
                ),
            ],
        }))
    }

    fn prices() -> BTreeMap<String, Quote> {
        let quote = Quote {
            last: Decimal::from(6_060),
            prev_close: Some(Decimal::from(6_000)),
        };
        BTreeMap::from([("CRUDEOIL".to_owned(), quote)])
    }

    fn rows(page: &Page, id: &str) -> Vec<Vec<Cell>> {
        page.blocks
            .iter()
            .find(|block| block.id == id)
            .map(|block| match &block.part {
                Block::Table { table } => table.rows.clone(),
                other => panic!("{other:?}"),
            })
            .unwrap_or_default()
    }

    fn has(page: &Page, id: &str) -> bool {
        page.blocks.iter().any(|block| block.id == id)
    }

    #[::core::prelude::v1::test]
    fn each_row_is_the_nearest_future_one_can_still_hold() {
        let shown = page(
            Kind::Commodities,
            Some(&known()),
            &prices(),
            None,
            true,
            now(),
        );
        let list = rows(&shown, "list");
        assert_eq!(list.len(), 2);
        assert_eq!(list[0][0].text, "Crude Oil");
        assert_eq!(list[0][0].press.as_deref(), Some("one-CRUDEOIL"));
        assert_eq!(list[0][2].tone, Tone::Up);
        // Zinc's nearest is in its delivery days, and it has no price.
        assert_eq!(list[1][0].note.as_deref(), Some("29 Jan"));
        assert_eq!(list[1][1].text, desk::NO_VALUE);
        assert!(has(&shown, "hours"));
    }

    #[::core::prelude::v1::test]
    fn one_says_what_a_lot_is_worth_and_until_when_it_is_held() {
        let shown = page(
            Kind::Commodities,
            Some(&known()),
            &prices(),
            Some("ZINC"),
            true,
            now(),
        );
        let futures = rows(&shown, "futures-list");
        assert_eq!(futures[0][1].text, w::OVER);
        assert_eq!(futures[1][1].text, "26 Jan 2027");
        let crude = page(
            Kind::Commodities,
            Some(&known()),
            &prices(),
            Some("CRUDEOIL"),
            true,
            now(),
        );
        let text = format!("{crude:?}");
        assert!(text.contains("₹6,06,000"), "{text}");
        assert!(text.contains("₹2,12,100"), "{text}");
        assert!(text.contains(w::COMMODITIES.cash_note));
        // One no longer listed shows the list.
        let gone = page(
            Kind::Commodities,
            Some(&known()),
            &prices(),
            Some("GONE"),
            true,
            now(),
        );
        assert!(has(&gone, "list"));
    }

    #[::core::prelude::v1::test]
    fn a_list_that_is_not_there_says_why() {
        let none = BTreeMap::new();
        assert!(has(
            &page(Kind::Commodities, None, &none, None, true, now()),
            "nothing"
        ));
        let later = Some(CompanyRead::Later);
        assert!(has(
            &page(Kind::Commodities, Some(&later), &none, None, true, now()),
            "retry"
        ));
        for known in [None, Some(CompanyRead::Never)] {
            let shown = page(Kind::Commodities, Some(&known), &none, None, true, now());
            assert!(has(&shown, "why") && !has(&shown, "retry"));
        }
    }

    #[::core::prelude::v1::test]
    fn a_currency_says_who_may_trade_it_and_shows_its_four_decimals() {
        let known = Some(CompanyRead::Read(PriceCommodities {
            day: ListedDay(date!(2026 - 12 - 30)),
            session: Some(CommoditySession {
                opens: Some("09:00".into()),
                closes: Some("17:00".into()),
            }),
            commodities: vec![ListedCommodity {
                code: "USDINR".into(),
                name: "US Dollar".into(),
                lot: "1,000 dollars".into(),
                per: "dollar".into(),
                price_units: 1_000,
                margin_pct: 3,
                delivers: false,
                futures: vec![future(
                    "CDS:1",
                    date!(2027 - 01 - 27),
                    date!(2027 - 01 - 27),
                )],
                options: None,
            }],
        }));
        let quote = Quote {
            last: Decimal::new(9_386, 2),
            prev_close: None,
        };
        let prices = BTreeMap::from([("USDINR".to_owned(), quote)]);
        let list = page(Kind::Currency, Some(&known), &prices, None, true, now());
        assert_eq!(rows(&list, "list")[0][1].text, "93.8600");
        assert!(format!("{list:?}").contains("currency market closed at 17:00"));
        let one = page(
            Kind::Currency,
            Some(&known),
            &prices,
            Some("USDINR"),
            true,
            now(),
        );
        assert!(has(&one, "rule"));
        assert!(format!("{one:?}").contains("₹2,816"));
    }
}
