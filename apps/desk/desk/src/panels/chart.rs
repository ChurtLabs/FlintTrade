//! The chart widget: candles of the future or one of its options,
//! with the chart's own drawing tools.
//!
//! A chart on a link colour shows what that colour follows: pick the call
//! on one Blue chart and every Blue chart shows the call. A chart that is
//! not linked keeps its own pick. In Practice with Upstox connected the
//! candles are the live one-minute candles ([`crate::live`]); in the tests
//! they come from the test market, where option candles are repriced from
//! the future's with the core's Black-76. Its screen is NSH's
//! ([`crate::screen_host`], [`crate::chart_screen`]): the screen draws the
//! candles and tells the widget what the pointer does; the widget keeps
//! the zoom, pan, tool and drawings.
//!
//! Beside the tools, the Model signals switch shows the adopted signal
//! model's call on each closed candle of the future
//! ([`crate::signals`], [`LiveChart::follow_model`]). It is off until
//! turned on, kept with the layout, and cannot be turned on while there is
//! no adopted model. A call is a reading on the chart: nothing here places
//! an order.

use flinttrade_core::Decimal;
use flinttrade_core::codes::Side as TradeSide;
use flinttrade_desk_core::{
    basket::NewLeg,
    candles::Series,
    chain_view,
    chart_orders::{self, Menu as OpenMenu, Row, Waiting},
    chart_view::Pointed,
    ladder, ticket_view,
    underlying::INDICES,
};
use flinttrade_screens::tracking::{
    Action, CandleWidget, ChartInput, Choice, Choices, Group, Screen,
    candles::{Menu, OrderLine, OrderMenu, Quotes, Tag},
};
use flinttrade_view::{
    en_in,
    theme::LinkColour,
    words::{chart_orders as order_words, desk as words_desk, prices as prices_words},
};
use gpui_kit::component::{
    WindowExt as _,
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    menu::PopupMenu,
};
use gpui_kit::*;
use serde_json::Value;

use super::SaveRequest;
use crate::{
    basket::BasketStore,
    chart_screen::LiveChart,
    feed::OptionCandles,
    instrument::{Instrument, LinkBus},
    live::book::Contract,
    look::Appearance,
    market::Market,
    order_gate,
    practice::PracticeDesk,
    screen_host::{self, Mount, ScreenPanel},
    signals::SignalDesk,
    stats::FrameStats,
    watchlist::WatchStore,
};

/// The name the layout knows this panel by.
pub const NAME: &str = "Chart";

/// The frame rate beside the chart's tools: `60 fps`.
#[must_use]
pub fn fps_label(fps: f32) -> String {
    let whole = if fps.is_finite() {
        fps.round() as i64
    } else {
        0
    };
    format!(
        "{} {}",
        en_in::number(Decimal::from(whole), 0),
        words_desk::FRAMES_PER_SECOND
    )
}

/// The instrument a chart saved, or the future.
#[must_use]
pub fn saved_instrument(saved: Option<&Value>) -> Instrument {
    saved
        .and_then(|v| v.get("instrument"))
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default()
}

/// What a chart draws for `instrument`, and whether the market has prices
/// for it. With none it draws an empty chart: never the candles of the
/// instrument it showed before, under the new symbol.
#[must_use]
pub fn series_for(
    market: &Market,
    instrument: Instrument,
    cache: &mut OptionCandles,
) -> (Series, bool) {
    match market.series(instrument, cache) {
        Some(series) => (series, true),
        None => (
            Series {
                bar_seconds: 60,
                ..Series::default()
            },
            false,
        ),
    }
}

/// Whether a chart saved its model signals' switch on.
#[must_use]
pub fn saved_signals(saved: Option<&Value>) -> bool {
    saved
        .and_then(|v| v.get("signals"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

/// The chart widget.
pub struct ChartPanel {
    market: Entity<Market>,
    links: Entity<LinkBus>,
    appearance: Entity<Appearance>,
    save: Entity<SaveRequest>,
    stats: Entity<FrameStats>,
    signals: Entity<SignalDesk>,
    basket: Entity<BasketStore>,
    watch: Entity<WatchStore>,
    practice: Entity<PracticeDesk>,
    live: LiveChart,
    /// The menu a right click opened, and where.
    menu: Option<((f32, f32), OpenMenu)>,
    /// How many lots or shares its rows order.
    lots: u32,
    link: LinkColour,
    /// The chart's own pick, kept for when it is not linked.
    own: Instrument,
    mount: Option<Mount>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl ChartPanel {
    /// A chart widget restored from `saved`, or a new one on `default_link`.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        market: Entity<Market>,
        appearance: Entity<Appearance>,
        links: Entity<LinkBus>,
        save: Entity<SaveRequest>,
        stats: Entity<FrameStats>,
        signals: Entity<SignalDesk>,
        basket: Entity<BasketStore>,
        watch: Entity<WatchStore>,
        practice: Entity<PracticeDesk>,
        saved: Option<&Value>,
        default_link: LinkColour,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let mut live = LiveChart::new(saved, appearance.read(cx).text_scale());
        live.offer_signals(saved_signals(saved));
        live.compare_with(saved_compared(saved));
        let on_tick = cx.observe(&market, |this, _, cx| this.refresh(cx));
        let on_model = cx.observe(&signals, |this, _, cx| this.refresh(cx));
        let on_links = cx.observe(&links, |this, _, cx| this.refresh(cx));
        // Its orders and position are lines here; another mode has others.
        let mode = practice.read(cx).mode();
        let on_practice = cx.observe(&practice, {
            let mut before = mode;
            move |this, practice, cx| {
                let mode = practice.read(cx).mode();
                if mode != before {
                    before = mode;
                    this.menu = None;
                }
                cx.notify();
            }
        });
        let on_look = cx.observe(&appearance, |this, appearance, cx| {
            let scale = appearance.read(cx).text_scale();
            this.live.set_scale(scale);
            cx.notify();
        });
        let pointing = links.read(cx).pointing.clone();
        let on_pointer = pointing.map(|pointing| {
            cx.observe(&pointing, |this, pointing, cx| {
                let id = cx.entity_id().as_u64();
                if this.live.link(pointing.read(cx).follow(this.link, id)) {
                    cx.notify();
                }
            })
        });
        // The live prices stream what this chart shows, linked or not, and
        // stop once it closes.
        let id = cx.entity_id().as_u64();
        let bus = links.downgrade();
        cx.on_release(move |_, cx| {
            let _ = bus.update(cx, |l, cx| {
                l.chart_shows(id, None, cx);
                l.past_shows(id, None, cx);
            });
        })
        .detach();
        let mut this = Self {
            market,
            links,
            appearance,
            save,
            stats,
            signals,
            basket,
            watch,
            practice,
            live,
            menu: None,
            lots: order_gate::MIN_LOTS,
            link: super::saved_link(saved, default_link),
            own: saved_instrument(saved),
            mount: None,
            focus: cx.focus_handle(),
            _subs: [on_tick, on_links, on_look, on_model, on_practice]
                .into_iter()
                .chain(on_pointer)
                .collect(),
        };
        // A chart joining a colour that follows nothing yet brings its own.
        if this
            .links
            .read(cx)
            .links
            .follow(this.link, Instrument::NIFTY_FUT)
            == Instrument::NIFTY_FUT
            && this.own != Instrument::NIFTY_FUT
        {
            let (link, own) = (this.link, this.own);
            this.links.update(cx, |l, cx| l.set(link, own, cx));
        }
        this.refresh(cx);
        this
    }

    /// What the chart shows now.
    fn shown(&self, cx: &App) -> Instrument {
        self.links.read(cx).links.follow(self.link, self.own)
    }

    fn refresh(&mut self, cx: &mut Context<'_, Self>) {
        let shown = self.shown(cx);
        // A menu is for what the chart showed when it opened.
        if self
            .menu
            .as_ref()
            .is_some_and(|(_, menu)| menu.shown() != shown)
        {
            self.menu = None;
        }
        let id = cx.entity_id().as_u64();
        self.links
            .update(cx, |l, cx| l.chart_shows(id, Some(shown), cx));
        let compared = self.live.compared().map(|other| [other].into());
        self.links
            .update(cx, |l, cx| l.past_shows(id, compared, cx));
        self.live.show(self.market.read(cx), shown);
        let adopted = self.signals.read(cx).adopted().clone();
        self.live
            .follow_model(&adopted, shown == Instrument::NIFTY_FUT);
        cx.notify();
    }

    /// Shows `instrument`, on this chart's colour.
    fn pick(&mut self, instrument: Instrument, cx: &mut Context<'_, Self>) {
        self.own = instrument;
        let link = self.link;
        self.links.update(cx, |l, cx| l.set(link, instrument, cx));
        self.refresh(cx);
        self.save.update(cx, |_, cx| cx.notify());
    }

    /// Adds what the chart shows to the basket, one lot, bought or sold as
    /// `trade` says. The basket's own button is what places orders.
    fn add_leg(&mut self, trade: TradeSide, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(leg) = basket_leg(self.market.read(cx), self.shown(cx), trade) else {
            return;
        };
        let added = self.basket.update(cx, |b, cx| b.add(leg, cx));
        window.push_notification(super::basket::added_notice(added), cx);
    }

    /// The contract shown, as the engine names it, and the user's waiting
    /// Practice orders in it.
    fn own(&self, cx: &App) -> Option<(Contract, Vec<Waiting>)> {
        let shown = self.shown(cx);
        let contract = self.market.read(cx).live.book()?.contract(shown)?;
        let practice = self.practice.read(cx);
        let waiting = if practice.in_practice() {
            chart_orders::waiting(practice.book(), &contract)
        } else {
            Vec::new()
        };
        Some((contract, waiting))
    }

    /// The user's waiting orders and position in what the chart shows.
    fn own_lines(&self, cx: &App) -> Vec<OrderLine> {
        let practice = self.practice.read(cx);
        let Some((contract, waiting)) = self.own(cx).filter(|_| practice.in_practice()) else {
            return Vec::new();
        };
        let held = ladder::practice_held(practice.positions(), &contract);
        order_lines(chart_orders::lines(
            &waiting,
            &held,
            self.shown(cx),
            &contract,
        ))
    }

    /// Opens the menu for a right click at `at`, or closes it where there is
    /// no price to order at.
    fn open_menu(&mut self, at: (f32, f32), cx: &App) {
        let shown = self.shown(cx);
        self.menu = self
            .live
            .price_at(at)
            .and_then(|price| Decimal::try_from(price).ok())
            .map(|price| {
                let own = self.own(cx);
                let (contract, waiting) = own
                    .as_ref()
                    .map_or((None, &[][..]), |(c, w)| (Some(c), w.as_slice()));
                let last = self.market.read(cx).live.quote(shown).map(|q| q.last);
                let mode = self.practice.read(cx).mode();
                (
                    at,
                    chart_orders::menu(price, last, shown, contract, mode, waiting),
                )
            });
        self.lots = self.lots.min(order_gate::most_of(shown));
    }

    /// Does what the menu's row `index` says, and closes it.
    fn press_row(&mut self, index: usize, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some((_, menu)) = self.menu.take() else {
            return;
        };
        match menu.rows(self.lots).into_iter().nth(index) {
            Some((Row::Place(side, kind), _)) => {
                if let Some(order) = menu.order(side, kind, self.lots) {
                    order_gate::submit(order, window, cx);
                }
            }
            Some((Row::Cancel(id), _)) => order_gate::cancel(&id, window, cx),
            None => {}
        }
    }

    /// What the chart can be compared with.
    fn comparable(&self, cx: &App) -> Vec<Instrument> {
        let watch = self.watch.read(cx);
        let watched = watch.lists.list_or_first(None);
        let near: Vec<Instrument> = self
            .links
            .read(cx)
            .links
            .all()
            .into_iter()
            .chain(watched.into_iter().flat_map(|l| l.items.iter().copied()))
            .collect();
        comparable(self.shown(cx), self.live.compared(), &near)
    }

    /// Tells the linked charts where the pointer is, or that it left.
    fn point(&self, on: Option<Pointed>, cx: &mut Context<'_, Self>) {
        let (link, id) = (self.link, cx.entity_id().as_u64());
        let Some(pointing) = self.links.read(cx).pointing.clone() else {
            return;
        };
        pointing.update(cx, |p, cx| {
            if p.set(link, id, on) {
                cx.notify();
            }
        });
    }

    fn set_link(&mut self, link: LinkColour, cx: &mut Context<'_, Self>) {
        if link == self.link {
            return;
        }
        self.point(None, cx);
        self.live.link(None);
        // Leaving a colour keeps what it showed as the chart's own.
        self.own = self.shown(cx);
        self.link = link;
        self.refresh(cx);
        self.save.update(cx, |_, cx| cx.notify());
        cx.notify();
    }
}

/// `lines` as the chart's screen draws them.
pub fn order_lines(lines: Vec<chart_orders::Line>) -> Vec<OrderLine> {
    lines
        .into_iter()
        .filter_map(|line| {
            Some(OrderLine {
                tag: Tag {
                    at: f64::try_from(line.price).ok()?,
                    text: line.tag,
                },
                words: line.words,
                buy: line.buy,
                held: line.held,
            })
        })
        .collect()
}

/// `menu`, opened at `at` for orders of `lots`, as the screen draws it.
fn drawn_menu(at: (f32, f32), menu: &OpenMenu, lots: u32) -> OrderMenu {
    let shown = menu.shown();
    OrderMenu {
        at,
        title: menu.title(),
        why: menu.why.to_owned(),
        count: ticket_view::count(shown, lots),
        can: (
            lots > order_gate::MIN_LOTS,
            lots < order_gate::most_of(shown),
        ),
        names: (order_words::FEWER.to_owned(), order_words::MORE.to_owned()),
        rows: menu
            .rows(lots)
            .into_iter()
            .map(|(row, words)| {
                let buy = match row {
                    Row::Place(side, _) => Some(side == TradeSide::Buy),
                    Row::Cancel(_) => None,
                };
                (words, buy)
            })
            .collect(),
    }
}

/// The instrument a chart saved to compare with.
#[must_use]
pub fn saved_compared(saved: Option<&Value>) -> Option<Instrument> {
    serde_json::from_value(saved?.get("compare")?.clone()).ok()
}

/// What a chart showing `shown` offers to compare with: what it is compared
/// with now, what the link colours follow, the first watchlist and the
/// indices' futures.
fn comparable(
    shown: Instrument,
    now: Option<Instrument>,
    followed: &[Instrument],
) -> Vec<Instrument> {
    let indices = INDICES.into_iter().map(Instrument::future);
    let mut out: Vec<Instrument> = Vec::new();
    for one in now
        .into_iter()
        .chain(followed.iter().copied())
        .chain(indices)
    {
        if one != shown && !out.contains(&one) {
            out.push(one);
        }
    }
    // In one order, so a row stays put once it is chosen.
    out.sort_unstable();
    out
}

/// One lot of `shown` for the basket, bought or sold as `trade` says: an
/// option, on its own expiry.
fn basket_leg(market: &Market, shown: Instrument, trade: TradeSide) -> Option<NewLeg> {
    let underlying = shown.written_on()?;
    let (kind, strike) = shown.as_option()?;
    let expiry = match market.feed.as_ref() {
        Some(feed) => feed.expiry_of(shown),
        None => {
            let chain = market.live.book()?.chain(underlying)?;
            chain_view::expiry_cutoff(underlying, shown.expiry().or(chain.option_expiry)?)
        }
    };
    Some(chain_view::leg_for(underlying, trade, kind, strike, expiry))
}

/// The best prices of `shown` for the chart's corner, when it has both. On
/// an option a press adds that side to the basket, where the chart
/// takes a `press`; elsewhere they only show the prices.
pub fn quotes(market: &Market, shown: Instrument, press: bool) -> Option<Quotes> {
    let (Some(bid), Some(ask)) = market.live.detail(shown)?.best() else {
        return None;
    };
    let legs = press && basket_leg(market, shown, TradeSide::Buy).is_some();
    let word = |leg: &str, only: &str| if legs { leg } else { only }.to_owned();
    Some(Quotes {
        sell: (
            en_in::price(bid),
            word(words_desk::SELL_WORD, words_desk::BID),
        ),
        buy: (
            en_in::price(ask),
            word(words_desk::BUY_WORD, words_desk::ASK),
        ),
        gap: en_in::price(ask - bid),
        press: legs.then(|| {
            (
                words_desk::ADD_SELL_LEG.to_owned(),
                words_desk::ADD_BUY_LEG.to_owned(),
            )
        }),
    })
}

/// The frame rate beside a chart's tools, while there is one to show
/// (the window is timed under `--bench`).
#[must_use]
pub fn overlay(stats: &FrameStats) -> Option<String> {
    (stats.fps > 0.0).then(|| fps_label(stats.fps))
}

impl ScreenPanel for ChartPanel {
    fn screen(&self, cx: &App) -> Screen {
        let shown = self.shown(cx);
        let market = self.market.read(cx);
        if !market.has_prices() {
            return super::payoff::no_market_data();
        }
        let mut bar = self.live.toolbar(overlay(self.stats.read(cx)));
        bar.picker = Some(Choices {
            group: Group::Instrument,
            choices: super::depth::choices(market, shown)
                .into_iter()
                .map(|(i, label)| Choice {
                    label,
                    chosen: i == shown,
                })
                .collect(),
        });
        let compared = self.live.compared();
        let none = Choice {
            label: words_desk::COMPARE_NONE.to_owned(),
            chosen: compared.is_none(),
        };
        bar.compare = Some(Menu {
            label: words_desk::COMPARE.to_owned(),
            rows: std::iter::once(none)
                .chain(self.comparable(cx).into_iter().map(|one| Choice {
                    label: one.symbol(),
                    chosen: compared == Some(one),
                }))
                .collect(),
        });
        let chart = self.live.screen(0, quotes(market, shown, true));
        let chart = chart.map(|mut chart| {
            chart.orders = self.own_lines(cx);
            chart.menu = self
                .menu
                .as_ref()
                .map(|(at, menu)| drawn_menu(*at, menu, self.lots));
            chart
        });
        Screen::Candles(Box::new(CandleWidget {
            bar,
            chart,
            no_price: prices_words::NO_LIVE_PRICE.to_owned(),
        }))
    }

    fn act(&mut self, action: Action, window: &mut Window, cx: &mut Context<'_, Self>) {
        match action {
            Action::Choose {
                group: Group::Instrument,
                index,
            } => {
                let offered = super::depth::choices(self.market.read(cx), self.shown(cx));
                if let Some((instrument, _)) = offered.get(index) {
                    self.pick(*instrument, cx);
                }
            }
            Action::Chart {
                chart: 0,
                input: ChartInput::Quote { sell },
            } => {
                let trade = if sell {
                    TradeSide::Sell
                } else {
                    TradeSide::Buy
                };
                self.add_leg(trade, window, cx);
            }
            Action::Chart {
                chart: 0,
                input: ChartInput::Compare { index },
            } => {
                let other = index
                    .checked_sub(1)
                    .and_then(|k| self.comparable(cx).get(k).copied());
                self.live.compare_with(other);
                self.refresh(cx);
                self.save.update(cx, |_, cx| cx.notify());
            }
            Action::Chart {
                chart: 0,
                input: ChartInput::Order { index },
            } => {
                self.press_row(index, window, cx);
                cx.notify();
            }
            Action::Chart {
                chart: 0,
                input: ChartInput::Lots { by },
            } => {
                let shown = self.shown(cx);
                self.lots = order_gate::clamp_of(shown, i64::from(self.lots) + i64::from(by));
                cx.notify();
            }
            Action::Chart { chart: 0, input } => {
                match input {
                    ChartInput::Menu { x, y } => self.open_menu((x, y), cx),
                    // The pointer moving over the chart leaves the menu open;
                    // anything else done to the chart closes it.
                    ChartInput::Hover { .. }
                    | ChartInput::Leave
                    | ChartInput::Release
                    | ChartInput::Area { .. } => {}
                    _ => self.menu = None,
                }
                let switched = matches!(input, ChartInput::Signals | ChartInput::Interval { .. });
                let changed = self.live.input(input);
                self.point(self.live.pointed(), cx);
                if switched && changed.shown {
                    self.refresh(cx);
                }
                if changed.saved {
                    self.save.update(cx, |_, cx| cx.notify());
                }
                if changed.shown {
                    cx.notify();
                }
            }
            _ => {}
        }
    }
}

impl EventEmitter<PanelEvent> for ChartPanel {}
impl Focusable for ChartPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}
impl BasePanel for ChartPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        let mut saved = super::with_link(self.live.saved_state(), self.link);
        if let Value::Object(map) = &mut saved {
            map.insert("instrument".to_owned(), serde_json::json!(self.own));
            map.insert(
                "signals".to_owned(),
                serde_json::json!(self.live.signals_on()),
            );
            if let Some(other) = self.live.compared() {
                map.insert("compare".to_owned(), serde_json::json!(other));
            }
        }
        state.info = PanelInfo::panel(saved);
        state
    }
}
impl Panel for ChartPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(self.shown(cx).symbol(), self.link, &self.appearance, cx)
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(words_desk::CHART.into())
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
impl Render for ChartPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let mut mount = self.mount.take();
        let appearance = self.appearance.clone();
        let shown =
            screen_host::mounted(self, &mut mount, &appearance, words_desk::CHART, window, cx);
        self.mount = mount;
        shown
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[::core::prelude::v1::test]
    fn the_frame_rate_reads_in_words() {
        assert_eq!(fps_label(59.6), "60 fps");
        assert_eq!(fps_label(f32::NAN), "0 fps");
        assert_eq!(fps_label(1234.0), "1,234 fps");
    }

    #[::core::prelude::v1::test]
    fn a_symbol_with_no_price_draws_an_empty_chart_not_the_last_ones() {
        use crate::live::book::{IdBook, testing::engine_answer};
        use flinttrade_core::ist::IstDateTime;
        use flinttrade_view::engine::PriceQuote;
        use time::{Date, Month, Time};

        let at = |m: u8| {
            IstDateTime::new(
                Date::from_calendar_date(2026, Month::December, 14).expect("day"),
                Time::from_hms(10, m, 0).expect("time"),
            )
        };
        let mut market = Market::empty();
        market.live.set_book(IdBook::from_engine(&engine_answer()));
        for (price, minute) in [("26100.05", 1), ("26110.00", 2)] {
            let quote = PriceQuote {
                instrument: "NFO:49229".to_owned(),
                detail: Some("last".to_owned()),
                snapshot: false,
                last_price: Some(price.parse().expect("price")),
                last_quantity: Some(75),
                last_traded_at: Some(at(minute)),
                previous_close: None,
                volume: None,
                open_interest: None,
                greeks: None,
                depth: Vec::new(),
            };
            market.live.apply(&quote, at(minute));
        }
        let mut cache = OptionCandles::default();
        let (future, priced) = series_for(&market, Instrument::NIFTY_FUT, &mut cache);
        assert!(priced);
        assert_eq!(future.candles.len(), 2);
        // The put has no quote yet: an empty chart, not the future's.
        let (put, priced) = series_for(&market, Instrument::nifty_put(25_950), &mut cache);
        assert!(!priced);
        assert!(put.candles.is_empty());
        assert_eq!(put.bar_seconds, 60);
    }

    #[::core::prelude::v1::test]
    fn a_chart_remembers_its_instrument() {
        assert_eq!(saved_instrument(None), Instrument::NIFTY_FUT);
        // A chart saved before it had a pick shows the future.
        assert_eq!(
            saved_instrument(Some(&json!({ "bar_w": 8.0, "drawings": {} }))),
            Instrument::NIFTY_FUT
        );
        assert_eq!(
            saved_instrument(Some(
                &json!({ "instrument": { "kind": "put", "strike": 23950 } })
            )),
            Instrument::nifty_put(23_950)
        );
        assert_eq!(
            saved_instrument(Some(&json!({ "instrument": { "kind": "swap" } }))),
            Instrument::NIFTY_FUT
        );
    }

    #[::core::prelude::v1::test]
    fn only_an_option_can_be_added_to_the_basket_from_the_chart() {
        use flinttrade_core::options::payoff::LegKind;

        let mut market = Market::empty();
        // No prices: nothing to add.
        let call = Instrument::nifty_call(24_000);
        assert!(basket_leg(&market, call, TradeSide::Buy).is_none());
        assert!(quotes(&market, call, true).is_none());
        market.feed = Some(crate::feed::Feed::test_market(
            5,
            time::Date::from_calendar_date(2026, time::Month::December, 14).expect("date"),
        ));
        let leg = basket_leg(&market, call, TradeSide::Sell).expect("a leg");
        assert_eq!(
            (leg.kind, leg.strike, leg.lots, leg.side),
            (
                LegKind::Call,
                crate::underlying::Strike::rupees(24_000),
                1,
                TradeSide::Sell
            )
        );
        for other in [Instrument::NIFTY_FUT, Instrument::test_share(0)] {
            assert!(basket_leg(&market, other, TradeSide::Buy).is_none());
        }
    }

    #[::core::prelude::v1::test]
    fn a_chart_offers_every_other_instrument_once_to_compare_with() {
        let share = Instrument::test_share(0);
        let followed = [Instrument::NIFTY_FUT, share, share];
        let offered = comparable(Instrument::NIFTY_FUT, None, &followed);
        assert!(!offered.contains(&Instrument::NIFTY_FUT));
        assert_eq!(offered.iter().filter(|i| **i == share).count(), 1);
        assert_eq!(offered.len(), INDICES.len());
        // Choosing one moves no row.
        let chosen = comparable(Instrument::NIFTY_FUT, Some(offered[1]), &followed);
        assert_eq!(chosen, offered);
        let saved = json!({ "compare": share });
        assert_eq!(saved_compared(Some(&saved)), Some(share));
        assert_eq!(saved_compared(Some(&json!({}))), None);
    }
}
