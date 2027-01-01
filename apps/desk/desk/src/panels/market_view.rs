//! The Market widget: how the whole market stands. How many of NSE's shares
//! rise and fall, the indices and the sectors with India VIX, what foreign
//! and Indian funds bought and sold, and which kind of trader holds the open
//! futures and options ([`flinttrade_view::market`]).
//!
//! It only reads, and it says when its figures are the last close and not
//! live. Its screen is NSH's ([`crate::screen_host`]): a page of blocks.

use std::time::Duration;

use flinttrade_core::Decimal;
use flinttrade_screens::tracking::{
    Action, Screen, Tone,
    board::{Cell, Table},
    page::{Look, Page, Part as Block, Tile},
};
use flinttrade_view::company::{crore, day};
use flinttrade_view::market::{
    FundDay, Funds, Index, IndexOf, MarketNow, OpenContracts, Sides, Traded, Who,
};
use flinttrade_view::words::market as w;
use flinttrade_view::{en_in, theme::LinkColour, words::desk};
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState};
use gpui_kit::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::WidgetHandles;
use super::asking::{self, Asking, Asks, keep};
use crate::{
    engine::{
        Reader,
        client::{CompanyRead, LinkError},
    },
    page::{Builder, button, column, figure, noted, tab},
    screen_host::{self, Mount, OnShow, ScreenPanel},
};

/// The name the layout knows this panel by.
pub const NAME: &str = "Market";

/// The most days of the funds shown.
const DAYS: usize = 30;

mod press {
    pub const TODAY: &str = "today";
    pub const FUNDS: &str = "funds";
    pub const OPEN: &str = "open";
    pub const AGAIN: &str = "again";
}

/// What is shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tab {
    /// The shares and the sectors.
    #[default]
    Today,
    /// What the funds bought and sold.
    Funds,
    /// Who holds the open futures and options.
    Open,
}

/// One read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Ask {
    /// How the market stands.
    Market,
    /// What the funds did.
    Funds,
}

/// What came of it.
pub enum Answer {
    /// Of [`Ask::Market`].
    Market(CompanyRead<MarketNow>),
    /// Of [`Ask::Funds`].
    Funds(CompanyRead<Funds>),
}

/// What has been read; `None` while it is.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Known {
    /// How the market stands.
    pub market: Option<CompanyRead<MarketNow>>,
    /// What the funds did.
    pub funds: Option<CompanyRead<Funds>>,
}

/// The market panel.
pub struct MarketPanel {
    h: WidgetHandles,
    tab: Tab,
    known: Known,
    asking: Asking<Ask>,
    mount: Option<Mount>,
    focus: FocusHandle,
    _looks: Subscription,
}

impl MarketPanel {
    /// A widget restored from `saved`, or a new one.
    pub fn new(h: &WidgetHandles, saved: Option<&Value>, cx: &mut Context<'_, Self>) -> Self {
        let engine = h.practice.read(cx).engine().clone();
        let mut panel = Self {
            h: h.clone(),
            tab: saved
                .and_then(|saved| serde_json::from_value(saved.get("tab")?.clone()).ok())
                .unwrap_or_default(),
            known: Known::default(),
            asking: Asking::new(&engine, cx),
            mount: None,
            focus: cx.focus_handle(),
            _looks: cx.observe(&h.appearance, |_, _, cx| cx.notify()),
        };
        asking::follow(&mut panel, cx);
        panel
    }

    fn show(&mut self, tab: Tab, cx: &mut Context<'_, Self>) {
        self.tab = tab;
        self.h.save.update(cx, |_, cx| cx.notify());
        asking::ask(self, cx);
        cx.notify();
    }
}

impl Asks for MarketPanel {
    type Ask = Ask;
    type Answer = Answer;

    fn asking(&mut self) -> &mut Asking<Ask> {
        &mut self.asking
    }

    fn needs(&self, _: &App) -> Vec<Ask> {
        vec![match self.tab {
            Tab::Today => Ask::Market,
            Tab::Funds | Tab::Open => Ask::Funds,
        }]
    }

    fn lasts(ask: &Ask) -> Duration {
        match ask {
            Ask::Market => Duration::from_secs(30),
            Ask::Funds => Duration::from_mins(15),
        }
    }

    fn read(reader: &Reader, ask: Ask) -> Result<Answer, LinkError> {
        let (client, session) = (&reader.client, &reader.session);
        Ok(match ask {
            Ask::Market => Answer::Market(client.price_market(session)?),
            Ask::Funds => Answer::Funds(client.price_funds(session)?),
        })
    }

    fn take(&mut self, ask: &Ask, answer: Option<Answer>) -> bool {
        match (ask, answer) {
            (_, Some(Answer::Market(read))) => keep(&mut self.known.market, Some(read)),
            (_, Some(Answer::Funds(read))) => keep(&mut self.known.funds, Some(read)),
            (Ask::Market, None) => keep(&mut self.known.market, None),
            (Ask::Funds, None) => keep(&mut self.known.funds, None),
        }
    }

    fn forget(&mut self) {
        self.known = Known::default();
    }
}

/// The widget's page; `known` is `None` when the desk is not signed in to
/// the engine.
#[must_use]
pub fn page(known: Option<&Known>, shown: Tab) -> Page {
    let mut b = Builder::widget();
    let Some(known) = known else {
        b.empty("nothing", w::NEEDS_ENGINE, w::NEEDS_ENGINE_DETAIL);
        return b.finish();
    };
    b.place(format!("{shown:?}"));
    b.controls(
        "tabs",
        vec![
            tab(press::TODAY, w::TAB_TODAY, shown == Tab::Today),
            tab(press::FUNDS, w::TAB_FUNDS, shown == Tab::Funds),
            tab(press::OPEN, w::TAB_OPEN, shown == Tab::Open),
        ],
    );
    match shown {
        Tab::Today => {
            if let Some(now) = answered(&mut b, known.market.as_ref()) {
                market(&mut b, now);
            }
        }
        Tab::Funds => {
            if let Some(read) = answered(&mut b, known.funds.as_ref()) {
                funds(&mut b, read);
            }
        }
        Tab::Open => {
            if let Some(read) = answered(&mut b, known.funds.as_ref()) {
                match &read.open {
                    Some(open) => open_contracts(&mut b, open),
                    None => why(&mut b, (w::NO_OPEN, w::NO_OPEN_DETAIL), true),
                }
            }
        }
    }
    b.finish()
}

/// Why there is nothing, and a button to ask again where that can help.
fn why(b: &mut Builder, (heading, detail): (&str, &str), again: bool) {
    b.empty("why", heading, detail);
    if again {
        b.controls(
            "retry",
            vec![button(press::AGAIN, w::AGAIN, Look::Outline, false)],
        );
    }
}

fn answered<'a, T>(b: &mut Builder, told: Option<&'a CompanyRead<T>>) -> Option<&'a T> {
    match told {
        Some(CompanyRead::Read(read)) => return Some(read),
        None => why(b, (w::READING, w::READING_DETAIL), false),
        Some(CompanyRead::Later | CompanyRead::SignIn) => {
            why(b, (w::LATER, w::LATER_DETAIL), true);
        }
        Some(CompanyRead::None | CompanyRead::Never) => {
            why(b, (w::NEVER, w::NEVER_DETAIL), false);
        }
    }
    None
}

fn sign(value: Decimal) -> Tone {
    match value {
        v if v > Decimal::ZERO => Tone::Up,
        v if v < Decimal::ZERO => Tone::Down,
        _ => Tone::Plain,
    }
}

fn tile(label: &str, value: String, tone: Tone, detail: Option<String>) -> Tile {
    Tile {
        label: label.to_owned(),
        value,
        tone,
        detail,
    }
}

fn changed(index: &Index) -> Cell {
    index.change_percent.map_or_else(
        || Cell::toned(desk::NO_VALUE, Tone::Muted),
        |change| Cell::toned(format!("{}%", en_in::signed(change, 2)), sign(change)),
    )
}

fn market(b: &mut Builder, now: &MarketNow) {
    let when = if now.live {
        now.as_of.map_or_else(
            || w::LIVE.to_owned(),
            |at| w::live_at(&en_in::time_hm(at.time())),
        )
    } else {
        day(&now.day).map_or_else(
            || now.day.clone(),
            |day| w::at_close(day, now.why_not_live.as_deref()),
        )
    };
    b.quiet("when", when);
    let of = &now.breadth;
    let count = |count: u32| en_in::quantity(count.into());
    let all = Some(w::of_all(of));
    let mut tiles = vec![
        tile(w::UP, count(of.up), Tone::Up, all.clone()),
        tile(w::DOWN, count(of.down), Tone::Down, all),
        tile(w::SAME, count(of.same), Tone::Plain, None),
    ];
    if !now.missing.iter().any(|lack| lack == "year_range") {
        tiles.push(tile(w::YEAR_HIGHS, count(of.year_highs), Tone::Plain, None));
        tiles.push(tile(w::YEAR_LOWS, count(of.year_lows), Tone::Plain, None));
    }
    if let Some(vix) = now.vix() {
        let change = vix
            .change_percent
            .map(|change| format!("{}%", en_in::signed(change, 2)));
        // Neither way is good or bad by itself.
        tiles.push(tile(
            w::VIX,
            en_in::number(vix.last, 2),
            Tone::Plain,
            change,
        ));
    }
    b.add("breadth", Block::Tiles { tiles });
    for (id, kind, list) in [
        ("indices", IndexOf::Market, now.market().collect::<Vec<_>>()),
        ("sectors", IndexOf::Sector, now.sectors()),
    ] {
        if list.is_empty() {
            continue;
        }
        b.heading(id, w::heading(kind), None);
        let rows = list
            .into_iter()
            .map(|index| {
                vec![
                    Cell::plain(w::index(&index.name)),
                    Cell::plain(en_in::number(index.last, 2)),
                    changed(index),
                ]
            })
            .collect();
        b.table(
            &format!("{id}-list"),
            Table {
                columns: vec![
                    column(w::INDEX, 130.0, true),
                    figure(w::LEVEL, 96.0),
                    figure(w::CHANGE, 76.0),
                ],
                rows,
            },
        );
    }
    for lack in now.missing.iter().filter_map(|code| w::lacks(code)) {
        b.warning(lack, lack);
    }
    if of.left_out > 0 {
        b.quiet("left-out", w::left_out(of.left_out));
    }
    if now.vix().is_some() {
        b.quiet("vix-note", w::VIX_NOTE);
    }
}

/// A month's net of foreign and of Indian funds, each with its days.
type MonthNet = [Option<(Decimal, usize)>; 2];

/// The days added up by month, the newest first as the days are.
fn by_month(days: &[FundDay]) -> Vec<(String, MonthNet)> {
    let mut months: Vec<(String, MonthNet)> = Vec::new();
    for of in days {
        let Some(on) = day(&of.day) else { continue };
        let name = format!("{} {}", en_in::month(on.month()), on.year());
        if months.last().is_none_or(|(last, _)| *last != name) {
            months.push((name, [None; 2]));
        }
        let Some((_, sums)) = months.last_mut() else {
            continue;
        };
        for (sum, traded) in sums.iter_mut().zip([&of.foreign, &of.indian]) {
            if let Some(traded) = traded {
                let (net, count) = sum.unwrap_or_default();
                *sum = Some((net + traded.net, count + 1));
            }
        }
    }
    months
}

fn funds(b: &mut Builder, read: &Funds) {
    let Some(days) = &read.days else {
        match read.why_no_days.as_deref() {
            Some("sign_in") => why(b, (w::FUNDS_SIGN_IN, w::FUNDS_SIGN_IN_DETAIL), true),
            _ => why(b, (w::LATER, w::LATER_DETAIL), true),
        }
        return;
    };
    let Some(last) = days.first() else {
        why(b, (w::NO_FUND_DAYS, w::NO_FUND_DAYS_DETAIL), false);
        return;
    };
    if let Some(reason) = read.why_no_days.as_deref() {
        let newest = day(&last.day).map_or_else(|| last.day.clone(), en_in::date);
        b.quiet("saved", w::saved_until(&newest, reason == "sign_in"));
        b.controls(
            "retry",
            vec![button(press::AGAIN, w::AGAIN, Look::Outline, false)],
        );
    }
    let signed = |net: Decimal| {
        let text = crore(Some(net.abs()));
        match sign(net) {
            Tone::Up => format!("+{text}"),
            Tone::Down => format!("-{text}"),
            _ => text,
        }
    };
    let of = |label: &str, traded: Option<&Traded>| {
        let on = day(&last.day).map(w::net_on);
        traded.map(|traded| tile(label, signed(traded.net), sign(traded.net), on))
    };
    let tiles: Vec<Tile> = [
        of(w::FOREIGN, last.foreign.as_ref()),
        of(w::INDIAN, last.indian.as_ref()),
    ]
    .into_iter()
    .flatten()
    .collect();
    if !tiles.is_empty() {
        b.add("latest", Block::Tiles { tiles });
    }
    b.heading("days", w::FUND_DAYS, None);
    let cell = |traded: Option<&Traded>| {
        traded.map_or_else(
            || Cell::toned(desk::NO_VALUE, Tone::Muted),
            |traded| {
                let both = w::both_sides(&crore(Some(traded.bought)), &crore(Some(traded.sold)));
                noted(signed(traded.net), Some(both), sign(traded.net))
            },
        )
    };
    let row = |of: &FundDay| {
        let on = day(&of.day).map_or_else(|| of.day.clone(), en_in::day_month);
        vec![
            Cell::plain(on),
            cell(of.foreign.as_ref()),
            cell(of.indian.as_ref()),
        ]
    };
    b.table(
        "days-list",
        Table {
            columns: vec![
                column(w::DAY, 64.0, false),
                column(w::FOREIGN, 150.0, true),
                column(w::INDIAN, 150.0, true),
            ],
            rows: days.iter().take(DAYS).map(row).collect(),
        },
    );
    b.heading("months", w::FUND_MONTHS, None);
    let total = |sum: Option<(Decimal, usize)>| {
        sum.map_or_else(
            || Cell::toned(desk::NO_VALUE, Tone::Muted),
            |(net, days)| noted(signed(net), Some(w::over_days(days)), sign(net)),
        )
    };
    b.table(
        "months-list",
        Table {
            columns: vec![
                column(w::MONTH, 84.0, false),
                column(w::FOREIGN, 150.0, true),
                column(w::INDIAN, 150.0, true),
            ],
            rows: by_month(days)
                .into_iter()
                .map(|(month, [foreign, indian])| {
                    vec![Cell::plain(month), total(foreign), total(indian)]
                })
                .collect(),
        },
    );
    b.quiet("note", w::FUNDS_NOTE);
}

fn open_contracts(b: &mut Builder, open: &OpenContracts) {
    if let Some(on) = day(&open.day) {
        b.quiet("when", w::at_end(on));
    }
    let foreign = open.held.iter().find(|held| held.who == Who::Foreign);
    if let Some(part) = foreign.and_then(|held| held.index_futures.long_percent()) {
        b.add(
            "foreign",
            Block::Tiles {
                tiles: vec![tile(
                    w::FOREIGN_LONG,
                    en_in::percent(part, 1),
                    Tone::Plain,
                    Some(w::PART_BOUGHT.to_owned()),
                )],
            },
        );
    }
    let whole = |count: i64| en_in::signed(count.into(), 0);
    let cell = |sides: Sides| {
        noted(
            whole(sides.net),
            sides.change().map(|change| w::on_the_day(&whole(change))),
            sign(sides.net.into()),
        )
    };
    for (id, heading, of) in [("indices", w::ON_INDICES, 0), ("shares", w::ON_SHARES, 1)] {
        b.heading(id, heading, None);
        let rows = open
            .held
            .iter()
            .map(|held| {
                let sides = if of == 0 {
                    [held.index_futures, held.index_calls, held.index_puts]
                } else {
                    [held.share_futures, held.share_calls, held.share_puts]
                };
                std::iter::once(Cell::plain(w::who(held.who)))
                    .chain(sides.map(cell))
                    .collect()
            })
            .collect();
        b.table(
            &format!("{id}-held"),
            Table {
                columns: vec![
                    column(w::WHO, 104.0, true),
                    figure(w::FUTURES, 112.0),
                    figure(w::CALLS, 112.0),
                    figure(w::PUTS, 112.0),
                ],
                rows,
            },
        );
    }
    b.quiet("note", w::OPEN_NOTE);
}

impl ScreenPanel for MarketPanel {
    fn on_show(&mut self) -> Option<&mut OnShow> {
        Some(self.asking.on_show())
    }

    fn screen(&self, cx: &App) -> Screen {
        let known = self.asking.signed_in(cx).then_some(&self.known);
        Screen::Page(Box::new(page(known, self.tab)))
    }

    fn act(&mut self, action: Action, _: &mut Window, cx: &mut Context<'_, Self>) {
        let Action::Press { id } = action else {
            return;
        };
        match id.as_str() {
            press::TODAY => self.show(Tab::Today, cx),
            press::FUNDS => self.show(Tab::Funds, cx),
            press::OPEN => self.show(Tab::Open, cx),
            press::AGAIN => asking::again(self, cx),
            _ => {}
        }
    }
}

impl EventEmitter<PanelEvent> for MarketPanel {}
impl Focusable for MarketPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}
impl BasePanel for MarketPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        state.info = PanelInfo::panel(serde_json::json!({ "tab": self.tab }));
        state
    }
}
impl Panel for MarketPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(
            desk::WIDGET_MARKET,
            LinkColour::Unlinked,
            &self.h.appearance,
            cx,
        )
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::WIDGET_MARKET.into())
    }
}

impl Render for MarketPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        self.asking.on_show().drawn();
        let mut mount = self.mount.take();
        let shown = screen_host::mounted(
            self,
            &mut mount,
            &self.h.appearance.clone(),
            desk::WIDGET_MARKET,
            window,
            cx,
        );
        self.mount = mount;
        shown
    }
}

#[cfg(test)]
mod tests {
    use flinttrade_view::market::{Breadth, HeldBy};

    use super::*;

    fn index(name: &str, of: IndexOf, change: i64) -> Index {
        Index {
            name: name.into(),
            of,
            last: Decimal::from(100),
            change_percent: Some(Decimal::new(change, 2)),
        }
    }

    fn rows(page: &Page, id: &str) -> Vec<Vec<Cell>> {
        let block = page.blocks.iter().find(|block| block.id == id);
        match &block.unwrap_or_else(|| panic!("{id}")).part {
            Block::Table { table } => table.rows.clone(),
            other => panic!("{other:?}"),
        }
    }

    fn words(page: &Page) -> String {
        serde_json::to_string(page).expect("json")
    }

    #[::core::prelude::v1::test]
    fn the_last_close_is_never_shown_as_live() {
        let mut now = MarketNow {
            why_not_live: Some("sign_in".into()),
            day: "2026-12-29".into(),
            breadth: Breadth {
                up: 1_220,
                down: 1_853,
                same: 80,
                left_out: 1,
                ..Breadth::default()
            },
            indices: vec![
                index("India VIX", IndexOf::Vix, 500),
                index("Nifty IT", IndexOf::Sector, -150),
                index("Nifty Bank", IndexOf::Sector, 200),
            ],
            ..MarketNow::default()
        };
        let shown = |now: &MarketNow| {
            let known = Known {
                market: Some(CompanyRead::Read(now.clone())),
                funds: None,
            };
            page(Some(&known), Tab::Today)
        };
        let closed = shown(&now);
        let text = words(&closed);
        assert!(text.contains("At the close of 29 Dec 2026. Sign in"));
        assert!(!text.contains("Live at"));
        assert!(text.contains("of 3,153 shares") && text.contains("1 share is left out"));
        let sectors = rows(&closed, "sectors-list");
        assert_eq!(sectors[0][0].text, "Banks");
        assert_eq!(sectors[1][2].tone, Tone::Down);
        // Highs and lows not read in full are not shown as few.
        now.live = true;
        now.missing = vec!["year_range".into()];
        let text = words(&shown(&now));
        assert!(!text.contains(w::YEAR_HIGHS) && text.contains(w::lacks("year_range").unwrap()));
    }

    #[::core::prelude::v1::test]
    fn the_funds_need_upstox_and_the_contracts_do_not() {
        let sides = Sides {
            long: 30,
            short: 90,
            net: -60,
            net_before: Some(-50),
        };
        let mut read = Funds {
            days: None,
            why_no_days: Some("sign_in".into()),
            open: Some(OpenContracts {
                day: "2026-12-29".into(),
                before: None,
                held: vec![HeldBy {
                    who: Who::Foreign,
                    index_futures: sides,
                    index_calls: sides,
                    index_puts: sides,
                    share_futures: sides,
                    share_calls: sides,
                    share_puts: sides,
                }],
            }),
        };
        let shown = |read: &Funds, tab| {
            let known = Known {
                market: None,
                funds: Some(CompanyRead::Read(read.clone())),
            };
            page(Some(&known), tab)
        };
        assert!(words(&shown(&read, Tab::Funds)).contains(w::FUNDS_SIGN_IN));
        let open = shown(&read, Tab::Open);
        assert!(words(&open).contains("25.0%"));
        let first = &rows(&open, "indices-held")[0];
        assert_eq!(first[1].tone, Tone::Down);
        let change = first[1].note.as_deref().expect("a change");
        assert!(change.ends_with("10 on the day"), "{change}");

        let traded = |bought: i64, sold: i64| Traded {
            bought: bought.into(),
            sold: sold.into(),
            net: (bought - sold).into(),
        };
        read.days = Some(vec![FundDay {
            day: "2026-12-29".into(),
            foreign: Some(traded(10_000, 12_000)),
            indian: None,
        }]);
        let days = rows(&shown(&read, Tab::Funds), "days-list");
        assert_eq!(days[0][1].text, "-2,000");
        assert_eq!(
            days[0][1].note.as_deref(),
            Some("bought 10,000, sold 12,000")
        );
        assert_eq!(days[0][2].text, desk::NO_VALUE);
        // Saved days show with no account, and say they are not the newest.
        let text = words(&shown(&read, Tab::Funds));
        assert!(
            text.contains("The newest saved day is 29 Dec 2026"),
            "{text}"
        );
        read.why_no_days = None;
        let text = words(&shown(&read, Tab::Funds));
        assert!(!text.contains("newest saved day"), "{text}");
    }

    #[::core::prelude::v1::test]
    fn the_funds_are_added_up_by_month() {
        let traded = |net: i64| Traded {
            bought: (net + 100).into(),
            sold: 100.into(),
            net: net.into(),
        };
        let on = |day: &str, foreign: i64, indian: Option<i64>| FundDay {
            day: day.into(),
            foreign: Some(traded(foreign)),
            indian: indian.map(traded),
        };
        let funds = Funds {
            days: Some(vec![
                on("2027-01-01", 40, Some(5)),
                on("2026-12-31", -30, None),
                on("2026-12-30", -20, Some(7)),
            ]),
            why_no_days: None,
            open: None,
        };
        let known = Known {
            market: None,
            funds: Some(CompanyRead::Read(funds)),
        };
        let months = rows(&page(Some(&known), Tab::Funds), "months-list");
        assert_eq!(months.len(), 2);
        assert_eq!(months[0][0].text, "Jan 2027");
        assert_eq!(months[0][1].text, "+40.00");
        assert_eq!(months[1][1].text, "-50.00");
        // A day not had is left out, and the count says so.
        assert_eq!(months[1][1].note.as_deref(), Some("over 2 days"));
        assert_eq!(months[1][2].text, "+7.00");
        assert_eq!(months[1][2].note.as_deref(), Some("over 1 day"));
    }

    #[::core::prelude::v1::test]
    fn nothing_read_says_why() {
        assert!(words(&page(None, Tab::Today)).contains(w::NEEDS_ENGINE));
        let mut known = Known::default();
        assert!(words(&page(Some(&known), Tab::Today)).contains(w::READING));
        known.market = Some(CompanyRead::Later);
        assert!(words(&page(Some(&known), Tab::Today)).contains(press::AGAIN));
    }
}
