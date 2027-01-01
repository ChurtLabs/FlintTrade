//! The Scalper widget: call, spot and put charts side by side over a
//! two-sided order panel.
//!
//! It trades the options of the index or share its link colour follows, or
//! its own when it is not linked. The call and the put start at the listed
//! strike nearest the future and stay there until moved along the listed
//! strikes with the strike buttons. Each side has Buy and
//! Sell buttons and its own lots field, from 1 to the limit. With the hotkeys on
//! in Settings, Shift with an arrow key buys or sells while the widget has
//! focus. Every order, from a button or a key, goes through the desk's one
//! order function ([`order_gate::submit`]), which in Practice sends it to
//! the engine's Practice account at the live price and otherwise sends
//! nothing. The widget reads the live prices the engine streams in
//! Practice ([`Market::live`]): the future, the two options, the option
//! expiry and its lot, as the engine named them. With no prices it shows
//! its empty state. The tests also run it on the test market.
//!
//! Its screen is NSH's ([`crate::screen_host`]): the screen only asks; a
//! press of Buy or Sell, or a hotkey, comes back here as a request and goes
//! to the order gate from here, the hotkeys only while they are on in
//! Settings.

use std::collections::BTreeSet;

use flinttrade_core::{
    Decimal,
    codes::{OptionKind, Side},
};
use flinttrade_desk_core::{candles::decimal, exits::Exits, ticket_view::read_price};
use flinttrade_screens::tracking::{
    Action, ChartInput, Screen,
    candles::Toolbar,
    order_note::{self, OrderNote},
    scalper::{Card, Leg as ScreenLeg, PRESET_STOP, Scalper, ScalperChart, Side as ScreenSide},
};
use flinttrade_view::{
    en_in,
    theme::LinkColour,
    words::{self, desk, glossary, practice as practice_words, prices as prices_words, top_bar},
};
use gpui_kit::component::{
    WindowExt as _,
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    menu::PopupMenu,
    notification::Notification,
};
use gpui_kit::*;
use serde_json::{Value, json};

use super::{SaveRequest, open_interest::shown_underlying};
use crate::{
    app::Desk,
    chain_view::wanted,
    chart_screen::{Changed, LiveChart},
    feed::LOT,
    hotkeys::hotkey_for,
    instrument::{Instrument, LinkBus},
    look::Appearance,
    market::Market,
    order_gate::{self, DeskOrder, Intent, MIN_LOTS, Source, max_lots, read_lots},
    practice::PracticeDesk,
    screen_host::{self, Mount, ScreenPanel},
    shortcuts,
    stats::FrameStats,
    underlying::{Strike, Underlying, step_along},
};

/// The name the layout knows this widget by.
pub const NAME: &str = "Scalper";
/// The name of the order panel it replaced. A layout saved with that panel
/// opens this widget in its place.
pub const OLD_NAME: &str = "Order";

/// What `lots` lots of `lot` units cost at `price`: `Value ₹16,852.50`.
#[must_use]
pub fn value_line(lots: u32, lot: u32, price: Decimal) -> String {
    let units = Decimal::from(i64::from(lots) * i64::from(lot));
    format!("{} {}", desk::VALUE, en_in::rupees(units * price, 2))
}

/// The lots each side saved, held to the limits; one where none was saved.
#[must_use]
pub fn saved_lots(saved: Option<&Value>, side: &str) -> u32 {
    saved
        .and_then(|v| v.get("lots")?.get(side)?.as_i64())
        .map_or(MIN_LOTS, order_gate::clamp_lots)
}

/// The underlying a scalper saved as its own; NIFTY where none was.
fn saved_underlying(saved: Option<&Value>) -> Underlying {
    saved
        .and_then(|v| serde_json::from_value(v.get("underlying")?.clone()).ok())
        .unwrap_or_default()
}

/// The preset stop the widget saved.
fn saved_stop(saved: Option<&Value>) -> String {
    let text = saved.and_then(|v| v.get("stop")?.as_str());
    text.unwrap_or_default().to_owned()
}

/// What goes with an order while the preset stop's box says `stop`; `None`
/// when that does not read, and then nothing may be sent. In Live it is not
/// offered yet, and the foot says so.
#[must_use]
pub fn preset(stop: &str, in_live: bool) -> Option<Exits> {
    if in_live || stop.trim().is_empty() {
        return Some(Exits::default());
    }
    Some(Exits {
        stop_gap: Some(read_price(stop, None).ok()?),
        ..Exits::default()
    })
}

/// The prices the widget shows: the future, the options' expiry, each
/// leg's price and the options' lot. A price or a lot the engine has not
/// sent is `None`, never made up.
struct Quotes {
    spot: Option<Decimal>,
    expiry: Option<String>,
    legs: [Option<Decimal>; 2],
    lot: Option<u32>,
}

/// The quotes for `underlying`'s future and `legs` on `market`: the test
/// market in the tests, which has NIFTY's, else the live prices; `None` with
/// no prices at all.
fn quotes_of(
    market: &Market,
    underlying: Underlying,
    legs: [Option<Instrument>; 2],
) -> Option<Quotes> {
    if let Some(feed) = market.feed.as_ref().filter(|_| underlying.is_nifty()) {
        return Some(Quotes {
            spot: Some(decimal(feed.ltp)),
            expiry: Some(en_in::date_time(feed.expiry)),
            legs: legs.map(|leg| leg.map(|leg| decimal(feed.price(leg)))),
            lot: Some(LOT),
        });
    }
    if !market.live.has_prices() {
        return None;
    }
    let book = market.live.book().and_then(|book| book.chain(underlying));
    Some(Quotes {
        spot: market.quote(Instrument::future(underlying)).map(|q| q.last),
        expiry: book.and_then(|b| b.option_expiry).map(en_in::date),
        legs: legs.map(|leg| market.quote(leg?).map(|q| q.last)),
        lot: book.and_then(|b| b.option_lot),
    })
}

/// One side of the scalper: the call or the put.
struct Leg {
    kind: OptionKind,
    /// `None` until the market has said where the money is.
    strike: Option<Strike>,
    lots: u32,
    live: LiveChart,
}

impl Leg {
    fn instrument(&self, underlying: Underlying) -> Option<Instrument> {
        Some(Instrument::option(underlying, self.kind, self.strike?))
    }

    /// The option by name: `24,000 CE`, or `ATM CE` before it has a strike.
    fn name(&self, underlying: Underlying) -> String {
        self.instrument(underlying).map_or_else(
            || format!("{} {}", desk::ATM, words::option_kind(self.kind)),
            Instrument::short,
        )
    }
}

/// The side a screen names.
const fn kind_of(leg: ScreenLeg) -> OptionKind {
    match leg {
        ScreenLeg::Call => OptionKind::Call,
        ScreenLeg::Put => OptionKind::Put,
    }
}

/// The order a press on the screen asks the order gate for: the side's
/// option, buy or sell, and where it came from. A hotkey's goes only while
/// the hotkeys are `on`; a button's always goes to the gate, which decides.
#[must_use]
pub const fn order_of(
    leg: ScreenLeg,
    side: ScreenSide,
    hotkey: bool,
    on: bool,
) -> Option<(OptionKind, Side, Source)> {
    if hotkey && !on {
        return None;
    }
    let side = match side {
        ScreenSide::Buy => Side::Buy,
        ScreenSide::Sell => Side::Sell,
    };
    let source = if hotkey {
        Source::Hotkey
    } else {
        Source::Button
    };
    Some((kind_of(leg), side, source))
}

/// The Scalper widget.
pub struct ScalperPanel {
    market: Entity<Market>,
    appearance: Entity<Appearance>,
    links: Entity<LinkBus>,
    save: Entity<SaveRequest>,
    stats: Entity<FrameStats>,
    link: LinkColour,
    /// Its own underlying, for while it is not linked.
    own: Underlying,
    /// The one it shows.
    underlying: Underlying,
    spot: LiveChart,
    legs: [Leg; 2],
    /// The chart last drawn on, which Undo and Redo are for.
    drew: usize,
    /// Why the user places the orders, as typed; every order carries it
    /// until it is changed. Never saved.
    note: String,
    /// How far from its fill each order's stop is, in rupees, as typed; kept
    /// with the widget. Empty for none.
    stop: String,
    mount: Option<Mount>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl ScalperPanel {
    /// A Scalper restored from `saved`, or a new one on `default_link`.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        market: Entity<Market>,
        appearance: Entity<Appearance>,
        links: Entity<LinkBus>,
        save: Entity<SaveRequest>,
        stats: Entity<FrameStats>,
        saved: Option<&Value>,
        default_link: LinkColour,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let chart_state = |name: &str| saved.and_then(|v| v.get("charts")?.get(name));
        let scale = appearance.read(cx).text_scale();
        let spot = LiveChart::new(chart_state("spot"), scale);
        let leg = |kind: OptionKind, key: &str| Leg {
            kind,
            strike: None,
            lots: saved_lots(saved, key),
            live: LiveChart::new(chart_state(key), scale),
        };
        let legs = [leg(OptionKind::Call, "call"), leg(OptionKind::Put, "put")];
        // The live prices stop streaming its options once it closes.
        let id = cx.entity_id().as_u64();
        let bus = links.downgrade();
        cx.on_release(move |_, cx| {
            let _ = bus.update(cx, |l, cx| {
                l.chain_shows(id, None, cx);
                l.past_shows(id, None, cx);
            });
        })
        .detach();
        let mut subs = vec![
            cx.observe(&market, |this, _, cx| this.refresh(cx)),
            cx.observe(&links, |this, _, cx| {
                if this.follow(cx) {
                    this.refresh(cx);
                }
            }),
        ];
        if let Some(practice) = PracticeDesk::global(cx) {
            subs.push(cx.observe(&practice, |_, _, cx| cx.notify()));
        }
        subs.push(cx.observe(&appearance, |this, appearance, cx| {
            let scale = appearance.read(cx).text_scale();
            this.spot.set_scale(scale);
            for leg in &mut this.legs {
                leg.live.set_scale(scale);
            }
            cx.notify();
        }));
        // The hotkeys switch lives in the desk's settings.
        if let Some(desk) = Desk::try_global(cx) {
            subs.push(cx.observe(&desk, |_, _, cx| cx.notify()));
        }
        let own = saved_underlying(saved);
        let mut this = Self {
            market,
            appearance,
            links,
            save,
            stats,
            link: super::saved_link(saved, default_link),
            own,
            underlying: own,
            spot,
            legs,
            drew: 1,
            note: String::new(),
            stop: saved_stop(saved),
            mount: None,
            focus: cx.focus_handle(),
            _subs: subs,
        };
        this.follow(cx);
        this.refresh(cx);
        this
    }

    /// Shows what its colour follows; another underlying's strikes start at
    /// its own money. Returns whether that changed anything.
    fn follow(&mut self, cx: &App) -> bool {
        let shown = shown_underlying(self.links.read(cx), self.link, self.own);
        let changed = shown != self.underlying;
        if changed {
            self.underlying = shown;
            for leg in &mut self.legs {
                leg.strike = None;
            }
        }
        changed
    }

    fn leg(&self, kind: OptionKind) -> &Leg {
        match kind {
            OptionKind::Call => &self.legs[0],
            OptionKind::Put => &self.legs[1],
        }
    }

    fn leg_mut(&mut self, kind: OptionKind) -> &mut Leg {
        match kind {
            OptionKind::Call => &mut self.legs[0],
            OptionKind::Put => &mut self.legs[1],
        }
    }

    fn refresh(&mut self, cx: &mut Context<'_, Self>) {
        let underlying = self.underlying;
        let market = self.market.read(cx);
        // Strikes that started with no prices go to the money.
        let atm = market.atm_strike(underlying);
        self.spot.show(market, Instrument::future(underlying));
        for leg in &mut self.legs {
            leg.strike = leg.strike.or(atm);
            if let Some(instrument) = leg.instrument(underlying) {
                leg.live.show(market, instrument);
            }
        }
        // Its two options and the future they are written on.
        let strikes: BTreeSet<Strike> = self.legs.iter().filter_map(|leg| leg.strike).collect();
        let (id, wanted) = (cx.entity_id().as_u64(), wanted(underlying, None, &strikes));
        let charts: BTreeSet<Instrument> = self
            .legs
            .iter()
            .filter_map(|leg| leg.instrument(underlying))
            .chain([Instrument::future(underlying)])
            .collect();
        self.links.update(cx, |l, cx| {
            l.chain_shows(id, Some(wanted), cx);
            l.past_shows(id, Some(charts), cx);
        });
        cx.notify();
    }

    /// Whether the hotkeys are on in Settings (off unless turned on).
    fn hotkeys_on(cx: &App) -> bool {
        Desk::try_global(cx).is_some_and(|d| d.read(cx).prefs.scalper_hotkeys)
    }

    /// Moves `kind`'s strike `steps` strikes, or back to the money for none.
    fn move_strike(&mut self, kind: OptionKind, steps: i32, cx: &mut Context<'_, Self>) {
        let market = self.market.read(cx);
        let atm = market.atm_strike(self.underlying);
        let listed = market.strikes(self.underlying);
        let leg = self.leg_mut(kind);
        leg.strike = if steps == 0 {
            atm.or(leg.strike)
        } else {
            leg.strike
                .map(|strike| step_along(&listed, strike, i64::from(steps)))
        };
        self.refresh(cx);
    }

    /// `kind`'s lots, held to the limits.
    fn set_lots(&mut self, kind: OptionKind, lots: u32, cx: &mut Context<'_, Self>) {
        let lots = order_gate::clamp_lots(i64::from(lots));
        let leg = self.leg_mut(kind);
        if leg.lots != lots {
            leg.lots = lots;
            self.save.update(cx, |_, cx| cx.notify());
        }
        cx.notify();
    }

    /// Sends one order through the desk's order function, which decides.
    fn trade(
        &mut self,
        kind: OptionKind,
        side: Side,
        source: Source,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let leg = self.leg(kind);
        // With no strike yet there is nothing to order.
        let Some(instrument) = leg.instrument(self.underlying) else {
            window.push_notification(Notification::warning(prices_words::NO_LIVE_PRICE), cx);
            return;
        };
        let intent = Intent::Trade {
            instrument,
            side,
            lots: leg.lots,
        };
        // In Live a press goes just past the best price, so it fills at once.
        let live = PracticeDesk::global(cx).is_some_and(|p| p.read(cx).in_live());
        let Some(exits) = preset(&self.stop, live) else {
            window.push_notification(Notification::warning(desk::PRESET_STOP_NOT_READ), cx);
            return;
        };
        let order = DeskOrder::new(intent, source)
            .with_note(&self.note)
            .at_market(live)
            .with_exits(exits);
        order_gate::submit(order, window, cx);
        cx.notify();
    }

    fn set_link(&mut self, link: LinkColour, cx: &mut Context<'_, Self>) {
        // Leaving a colour keeps what it showed as the widget's own.
        self.own = self.underlying;
        self.link = link;
        if self.follow(cx) {
            self.refresh(cx);
        }
        self.save.update(cx, |_, cx| cx.notify());
        cx.notify();
    }

    /// What the strips around the charts offer. They stand for all three,
    /// which are set alike; Undo and Redo are the chart's last drawn on,
    /// and Clear is there while any has a drawing.
    fn toolbar(&self, overlay: Option<String>) -> Toolbar {
        let mut bar = self.spot.toolbar(overlay);
        let charts = [&self.legs[0].live, &self.spot, &self.legs[1].live].map(|c| c.toolbar(None));
        if let Some(drew) = charts.get(self.drew) {
            bar.undo = drew.undo.clone();
            bar.redo = drew.redo.clone();
        }
        bar.clear.enabled = charts.iter().any(|c| c.clear.enabled);
        bar.latest.enabled = charts.iter().any(|c| c.latest.enabled);
        bar
    }

    /// A press on the strips around the charts: it goes to all three.
    fn on_every_chart(&mut self, input: &ChartInput) -> Changed {
        let mut all = Changed::default();
        for chart in 0..3 {
            if let Some(live) = self.chart_mut(chart) {
                let changed = live.input(input.clone());
                all.shown |= changed.shown;
                all.saved |= changed.saved;
            }
        }
        all
    }

    /// The chart `chart` of the widget: 0 the call's, 1 the future's, 2
    /// the put's.
    fn chart_mut(&mut self, chart: usize) -> Option<&mut LiveChart> {
        match chart {
            0 => Some(&mut self.legs[0].live),
            1 => Some(&mut self.spot),
            2 => Some(&mut self.legs[1].live),
            _ => None,
        }
    }
}

/// One side's card on the screen: `underlying`'s option, `price` and `lot` when the
/// market has them, with the hotkeys' keys while they are `hotkeys`.
fn card(
    leg: &Leg,
    underlying: Underlying,
    price: Option<Decimal>,
    lot: Option<u32>,
    hotkeys: bool,
) -> Card {
    let kind = leg.kind;
    let (buy, sell, side) = match kind {
        OptionKind::Call => (desk::BUY_CALL, desk::SELL_CALL, ScreenLeg::Call),
        OptionKind::Put => (desk::BUY_PUT, desk::SELL_PUT, ScreenLeg::Put),
    };
    let mac = cfg!(target_os = "macos");
    let keys = |s: Side| hotkeys.then(|| shortcuts::display(hotkey_for(kind, s).keys, mac));
    Card {
        leg: side,
        name: leg.name(underlying),
        price: price.map_or_else(|| desk::NOT_AVAILABLE.to_owned(), |p| en_in::rupees(p, 2)),
        buy: buy.to_owned(),
        sell: sell.to_owned(),
        buy_keys: keys(Side::Buy),
        sell_keys: keys(Side::Sell),
        strike_names: [desk::STRIKE_DOWN, desk::STRIKE_ATM, desk::STRIKE_UP].map(str::to_owned),
        atm: desk::ATM.to_owned(),
        lots: leg.lots.to_string(),
        lots_name: glossary::LOTS.to_owned(),
        fewer: leg.lots > MIN_LOTS,
        more: leg.lots < max_lots(),
        lots_line: format!(
            "{} ({} {})",
            glossary::LOTS,
            glossary::LOT_SIZE,
            lot.map_or_else(
                || desk::NOT_AVAILABLE.to_owned(),
                |lot| en_in::quantity(i64::from(lot))
            )
        ),
        value: match (price, lot) {
            (Some(price), Some(lot)) => value_line(leg.lots, lot, price),
            _ => String::new(),
        },
    }
}

impl ScreenPanel for ScalperPanel {
    fn screen(&self, cx: &App) -> Screen {
        let on = self.underlying;
        let legs = self.legs.each_ref().map(|leg| leg.instrument(on));
        let Some(quotes) = quotes_of(self.market.read(cx), on, legs) else {
            return super::payoff::no_market_data();
        };
        let practice = PracticeDesk::global(cx);
        let mode = practice.as_ref().and_then(|p| p.read(cx).mode());
        let in_practice = practice.is_some_and(|p| p.read(cx).in_practice());
        let in_live = mode == Some(flinttrade_core::codes::Mode::Live);
        let hotkeys = Self::hotkeys_on(cx);
        let shown = |price: Option<Decimal>| {
            price.map_or_else(|| desk::NOT_AVAILABLE.to_owned(), |p| en_in::rupees(p, 2))
        };
        let overlay = super::chart::overlay(self.stats.read(cx));
        // The charts show the options' best prices; the cards place orders.
        let market = self.market.read(cx);
        let corner = |id: usize| match id {
            0 => super::chart::quotes(market, legs[0]?, false),
            2 => super::chart::quotes(market, legs[1]?, false),
            _ => None,
        };
        let column = |label: String, side: &str, live: &LiveChart, id: usize| ScalperChart {
            label,
            side: side.to_owned(),
            chart: live.screen(id, corner(id)),
            no_price: prices_words::NO_LIVE_PRICE.to_owned(),
        };
        let [call, put] = &self.legs;
        Screen::Scalper(Box::new(Scalper {
            banner: in_practice.then(|| practice_words::BANNER.to_owned()),
            expiry: format!(
                "{} {}",
                glossary::EXPIRY,
                quotes
                    .expiry
                    .clone()
                    .unwrap_or_else(|| desk::NOT_AVAILABLE.to_owned())
            ),
            bar: self.toolbar(overlay),
            charts: vec![
                column(
                    format!("{} · {}", call.name(on), shown(quotes.legs[0])),
                    desk::CALL_CHART,
                    &call.live,
                    0,
                ),
                column(
                    format!(
                        "{} · {} · {}",
                        desk::SPOT,
                        Instrument::future(on).symbol(),
                        shown(quotes.spot)
                    ),
                    desk::SPOT,
                    &self.spot,
                    1,
                ),
                column(
                    format!("{} · {}", put.name(on), shown(quotes.legs[1])),
                    desk::PUT_CHART,
                    &put.live,
                    2,
                ),
            ],
            cards: vec![
                card(call, on, quotes.legs[0], quotes.lot, hotkeys),
                card(put, on, quotes.legs[1], quotes.lot, hotkeys),
            ],
            mode: mode.map_or(top_bar::NO_MODE, words::mode).to_owned(),
            mode_detail: mode
                .map_or(top_bar::NO_MODE_DETAIL, words::mode_detail)
                .to_owned(),
            hotkeys,
            hotkeys_line: if hotkeys {
                desk::HOTKEYS_ON
            } else {
                desk::HOTKEYS_OFF
            }
            .to_owned(),
            note: super::order_note(&self.note, 0),
            stop: (!in_live).then(|| OrderNote {
                label: desk::PRESET_STOP.to_owned(),
                hint: desk::PRESET_STOP_HINT.to_owned(),
                text: self.stop.clone(),
                reset: 0,
            }),
            foot: if in_live && !self.stop.trim().is_empty() {
                desk::ORDERS_FOOTNOTE_LIVE_NO_STOP
            } else if in_live {
                desk::ORDERS_FOOTNOTE_LIVE
            } else {
                desk::ORDERS_FOOTNOTE
            }
            .to_owned(),
        }))
    }

    fn act(&mut self, action: Action, window: &mut Window, cx: &mut Context<'_, Self>) {
        match action {
            Action::Trade { leg, side, hotkey } => {
                if let Some((kind, side, source)) =
                    order_of(leg, side, hotkey, Self::hotkeys_on(cx))
                {
                    self.trade(kind, side, source, window, cx);
                }
            }
            Action::Strike { leg, steps } => self.move_strike(kind_of(leg), steps.signum(), cx),
            Action::Lots { leg, text } => {
                if let Some(lots) = read_lots(&text) {
                    self.set_lots(kind_of(leg), lots, cx);
                }
            }
            Action::LotsBy { leg, by } => {
                let kind = kind_of(leg);
                let lots = i64::from(self.leg(kind).lots) + i64::from(by.signum());
                self.set_lots(kind, order_gate::clamp_lots(lots), cx);
            }
            Action::Field { id, text } if id == order_note::ID => {
                self.note = order_gate::read_note(&text);
                cx.notify();
            }
            Action::Field { id, text } if id == PRESET_STOP => {
                if self.stop != text {
                    self.stop = text;
                    self.save.update(cx, |_, cx| cx.notify());
                }
            }
            Action::Chart { chart, input } => {
                let changed = if matches!(input, ChartInput::Undo | ChartInput::Redo) {
                    let drew = self.drew;
                    self.chart_mut(drew)
                        .map_or_else(Changed::default, |live| live.input(input))
                } else if input.from_strips() {
                    self.on_every_chart(&input)
                } else {
                    let Some(live) = self.chart_mut(chart) else {
                        return;
                    };
                    let grabbed = matches!(input, ChartInput::Grab { .. });
                    let changed = live.input(input);
                    if grabbed && changed.saved {
                        self.drew = chart;
                    }
                    changed
                };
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

impl EventEmitter<PanelEvent> for ScalperPanel {}
impl Focusable for ScalperPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}
impl BasePanel for ScalperPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        state.info = PanelInfo::panel(super::with_link(
            json!({
                "underlying": self.own,
                "stop": self.stop,
                "lots": { "call": self.legs[0].lots, "put": self.legs[1].lots },
                "charts": {
                    "call": self.legs[0].live.saved_state(),
                    "spot": self.spot.saved_state(),
                    "put": self.legs[1].live.saved_state(),
                },
            }),
            self.link,
        ));
        state
    }
}
impl Panel for ScalperPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(
            format!("{} · {}", desk::SCALPER, self.underlying.as_str()),
            self.link,
            &self.appearance,
            cx,
        )
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::SCALPER.into())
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

impl Render for ScalperPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let mut mount = self.mount.take();
        let appearance = self.appearance.clone();
        let shown = screen_host::mounted(self, &mut mount, &appearance, desk::SCALPER, window, cx);
        self.mount = mount;
        shown
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    fn d(text: &str) -> Decimal {
        Decimal::from_str(text).expect("decimal")
    }

    #[::core::prelude::v1::test]
    fn lines_read_in_en_in() {
        assert_eq!(value_line(2, 75, d("112.35")), "Value ₹16,852.50");
        assert_eq!(value_line(500, 75, d("300")), "Value ₹1,12,50,000.00");
        assert_eq!(value_line(2, 65, d("112.35")), "Value ₹14,605.50");
    }

    #[::core::prelude::v1::test]
    fn a_press_asks_the_gate_and_a_hotkey_only_while_they_are_on() {
        assert_eq!(
            order_of(ScreenLeg::Call, ScreenSide::Buy, false, false),
            Some((OptionKind::Call, Side::Buy, Source::Button))
        );
        assert_eq!(
            order_of(ScreenLeg::Put, ScreenSide::Sell, false, true),
            Some((OptionKind::Put, Side::Sell, Source::Button))
        );
        // A hotkey's order while they are off (as they are by default):
        // nothing reaches the gate.
        assert!(!crate::settings::Prefs::default().scalper_hotkeys);
        assert_eq!(order_of(ScreenLeg::Put, ScreenSide::Buy, true, false), None);
        assert_eq!(
            order_of(ScreenLeg::Put, ScreenSide::Buy, true, true),
            Some((OptionKind::Put, Side::Buy, Source::Hotkey))
        );
    }

    #[::core::prelude::v1::test]
    fn the_preset_stop_goes_with_each_practice_order_or_nothing_goes() {
        let gap = |stop: &str| preset(stop, false).map(|exits| exits.stop_gap);
        assert_eq!(gap(" "), Some(None));
        assert_eq!(gap("10.5"), Some(Some(d("10.5"))));
        for unread in ["0", "x", "-5"] {
            assert_eq!(gap(unread), None, "{unread}: no order without its stop");
        }
        // Live has none yet, and says so.
        assert_eq!(preset("10.5", true), Some(Exits::default()));
        assert_eq!(saved_stop(Some(&json!({ "stop": "12" }))), "12");
        assert_eq!(saved_stop(Some(&json!({ "lots": {} }))), "");
    }

    #[::core::prelude::v1::test]
    fn the_cards_say_what_the_market_has_and_never_make_up_a_price() {
        let leg = Leg {
            kind: OptionKind::Call,
            strike: Some(Strike::rupees(24_000)),
            lots: 2,
            live: LiveChart::new(None, 1.0),
        };
        let shown = card(&leg, Underlying::NIFTY, Some(d("112.35")), Some(75), false);
        assert_eq!(shown.leg, ScreenLeg::Call);
        assert_eq!(shown.name, "24,000 CE");
        assert_eq!(shown.price, "₹112.35");
        assert_eq!(shown.value, "Value ₹16,852.50");
        assert_eq!(shown.lots, "2");
        assert!(shown.fewer && shown.more);
        assert!(
            shown.buy_keys.is_none(),
            "no keys while the hotkeys are off"
        );
        // No price and no lot: words, never a figure.
        let bare = card(&leg, Underlying::NIFTY, None, None, true);
        assert_eq!(bare.price, desk::NOT_AVAILABLE);
        assert_eq!(bare.value, "");
        assert!(
            bare.lots_line
                .ends_with(&format!("{})", desk::NOT_AVAILABLE))
        );
        assert!(bare.buy_keys.is_some());
        let one = Leg {
            lots: MIN_LOTS,
            strike: None,
            ..leg
        };
        assert!(!card(&one, Underlying::NIFTY, None, None, false).fewer);
    }

    #[::core::prelude::v1::test]
    fn a_scalper_keeps_its_own_underlying() {
        assert_eq!(saved_underlying(None), Underlying::NIFTY);
        // One saved before there were others.
        let old = json!({ "lots": { "call": 1 } });
        assert_eq!(saved_underlying(Some(&old)), Underlying::NIFTY);
        let itc = json!({ "underlying": "ITC" });
        assert_eq!(saved_underlying(Some(&itc)).as_str(), "ITC");
        // Before its strike is known, a side has no option to order.
        let leg = Leg {
            kind: OptionKind::Put,
            strike: None,
            lots: 1,
            live: LiveChart::new(None, 1.0),
        };
        let on = saved_underlying(Some(&itc));
        assert_eq!(leg.instrument(on), None);
        assert_eq!(leg.name(on), "ATM PE");
    }

    #[::core::prelude::v1::test]
    fn lots_saved_by_each_side_are_held_to_the_limits() {
        let saved = json!({ "lots": { "call": 4, "put": 9000 } });
        assert_eq!(saved_lots(Some(&saved), "call"), 4);
        assert_eq!(saved_lots(Some(&saved), "put"), max_lots());
        assert_eq!(
            saved_lots(Some(&json!({ "lots": { "call": 0 } })), "call"),
            1
        );
        // The order panel this replaced saved nothing: one lot each.
        assert_eq!(saved_lots(Some(&Value::Null), "call"), 1);
        assert_eq!(saved_lots(None, "put"), 1);
    }
}
