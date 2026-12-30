//! The option-chain widget: the chain on one of its expiries, repriced on
//! every tick, as a table, an IV smile or a Greeks heatmap.
//!
//! In Practice with Upstox connected it reads the live prices: the nearest
//! expiry's strikes around the money, each side's last price, change,
//! best bid and ask, volume, open interest, and the IV and Greeks Upstox
//! sends ([`chain_view::build_live`]). It tells the live prices which
//! strikes it shows ([`crate::instrument::LinkBus::chain_shows`]), so the
//! stream carries their Greeks and no others', in the chain's place in the
//! order of priority. With no prices (no broker, not in Practice) it shows
//! its empty state; once the market closes it keeps the last values. In
//! the tests the figures come from the test market: the core's Black-76 on
//! the synthetic future from put-call parity. A press on a call's or a
//! put's price adds a leg to the basket the options tools share, bought or
//! sold as the widget's switch says; nothing here places an order. There
//! is one underlying, so the chain reads the same on every link colour;
//! its colour is kept for when there are more.
//!
//! Its screen is NSH's ([`crate::screen_host`]): the controls, the figures
//! and the view chosen, every cell worded here from the core's view
//! ([`chain_view`]). A tick changes the table's cells and the heatmap's in
//! place, and moves only the smile's live mark (the synthetic future).
//!
//! Beside the synthetic future and the ATM IV, the **Model signal** figure
//! gives the adopted signal model's call on the future's newest closed
//! candle ([`crate::signals`]): long, short or flat, or why there is none.
//! The model scores the underlying's candles, not each strike or expiry,
//! so the chain shows one call for the underlying rather than a column.
//! It is worked out once a candle closes or the model changes, never on a
//! tick, and it is a reading only: nothing here places an order.

use std::collections::BTreeSet;

use flinttrade_core::Decimal;
use flinttrade_core::codes::{OptionKind, Side as TradeSide};
use flinttrade_core::ist::IstDateTime;
use flinttrade_desk_core::candles::decimal;
use flinttrade_desk_core::signals::{Adopted, BarSignals, Signal};
use flinttrade_screens::tracking::{
    Action, Chart, Choice, Choices, Dial, Figure, Group, Key, Screen, Stepper, Swatch, Tone,
    chain::{
        Cell, Chain, ChainBody, ChainTable, Flag, FlagButton, HeatCell, HeatGrid, HeatRow, Ladder,
        LegButtons, Money, OptionSide, Quoted, Row, Rung, Side,
    },
    plot::{Ink, Mark, Series},
};
use flinttrade_view::{
    en_in,
    theme::LinkColour,
    words::{desk, glossary, option_kind, practice, signals as signal_words},
};
use gpui_kit::component::{
    WindowExt as _,
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    menu::PopupMenu,
    notification::Notification,
};
use gpui_kit::*;
use serde_json::{Value, json};
use time::Date;

use super::WidgetHandles;
use super::open_interest::{shown_underlying, underlying_choices};
use crate::analytics::Iv;
use crate::chain_view::{
    self, ChainLook, ChainRow, ChainSettings, ChainView, Column, HEAT_COLUMNS, MAX_EACH_SIDE,
    MIN_EACH_SIDE, OiUnit,
};
use crate::feed::OptionCandles;
use crate::instrument::Instrument;
use crate::payoff_view::slot_of;
use crate::plot_screen::PlotSpec;
use crate::screen_host::{self, Mount, ScreenPanel};
use crate::underlying::{Strike, Underlying, offered};
use flinttrade_desk_core::quotes::Quote;

/// The name the layout knows this panel by.
pub const NAME: &str = "Chain";

/// Words `chain` for an underlying other than NIFTY: a press on a price
/// shows the option on the colour's other widgets, and its B and S buttons
/// add it to the basket.
fn press_shows(chain: &mut Chain) {
    chain.flags.retain(|f| f.flag != Flag::ClickSells);
    if let Some(note) = chain.notes.last_mut() {
        desk::PRESS_SHOWS_OPTION.clone_into(note);
    }
}

/// Empties `chain` of all but its choices of underlying and says there are
/// no options to show.
fn no_contracts(chain: &mut Chain) {
    chain.views.choices.clear();
    chain.expiries.choices.clear();
    chain.flags.clear();
    chain.figures.clear();
    chain.notes.clear();
    chain.body = ChainBody::Smile {
        key: Vec::new(),
        chart: Chart::Unavailable {
            heading: desk::NO_CONTRACTS.to_owned(),
            detail: Some(desk::NO_CONTRACTS_DETAIL.to_owned()),
        },
    };
}

/// The panel's title: `Option chain · NIFTY · 15 Dec`, short so
/// the tabs beside it stay in sight. The panel shows the expiry in full.
#[must_use]
pub fn title(underlying: Underlying, expiry: IstDateTime) -> String {
    format!(
        "{} · {} · {}",
        glossary::OPTION_CHAIN,
        underlying.as_str(),
        en_in::day_month(expiry.date())
    )
}

/// The figures of `kind` in `row`, in the order of `cols`.
fn screen_side(
    row: &ChainRow,
    kind: OptionKind,
    cols: &[Column],
    settings: &ChainSettings,
) -> Side {
    let side = row.side(kind);
    let cells = cols
        .iter()
        .map(|&column| Cell {
            text: side.cell_text(column, settings.oi_unit),
            tone: match side.rose(column) {
                Some(true) => Tone::Up,
                Some(false) => Tone::Down,
                None => Tone::Plain,
            },
        })
        .collect();
    Side {
        itm: side.itm,
        cells,
    }
}

/// The table of `view` with `settings`.
#[must_use]
pub fn screen_table(view: &ChainView, settings: &ChainSettings) -> ChainTable {
    let cols = chain_view::columns(settings.greeks);
    let price_column = cols.iter().position(|&c| c == Column::Ltp).unwrap_or(0);
    ChainTable {
        calls: format!("{} ({})", desk::CALLS, option_kind(OptionKind::Call)),
        puts: format!("{} ({})", desk::PUTS, option_kind(OptionKind::Put)),
        strike: glossary::STRIKE.to_owned(),
        columns: cols.iter().map(|c| c.heading().to_owned()).collect(),
        price_column,
        rows: view
            .rows
            .iter()
            .map(|row| Row {
                strike: row.strike_text(),
                atm: row.atm,
                call: screen_side(row, OptionKind::Call, &cols, settings),
                put: screen_side(row, OptionKind::Put, &cols, settings),
            })
            .collect(),
    }
}

/// The prices of `view` by strike, with the buttons that add a leg.
#[must_use]
pub fn ladder(view: &ChainView) -> Ladder {
    let quoted = |row: &ChainRow, kind: OptionKind| {
        let side = row.side(kind);
        Quoted {
            price: side.ltp_text(),
            change: side.change_text(),
            tone: match side.rose(Column::Change) {
                Some(true) => Tone::Up,
                Some(false) => Tone::Down,
                None => Tone::Muted,
            },
            itm: side.itm,
        }
    };
    let button = |letter: &str, name: &str| (letter.to_owned(), name.to_owned());
    Ladder {
        heads: [desk::CALL_LTP, glossary::STRIKE, desk::PUT_LTP].map(str::to_owned),
        rungs: view
            .rows
            .iter()
            .zip(chain_view::oi_shares(&view.rows))
            .map(|(row, (call_oi, put_oi))| Rung {
                strike: row.strike_text(),
                atm: row.atm,
                call: quoted(row, OptionKind::Call),
                put: quoted(row, OptionKind::Put),
                call_oi,
                put_oi,
            })
            .collect(),
        money: None,
        legs: Some(LegButtons {
            buy: button(desk::BUY_SHORT, desk::ADD_BUY_LEG),
            sell: button(desk::SELL_SHORT, desk::ADD_SELL_LEG),
        }),
    }
}

/// Where the underlying stands in `view`: the future's price and its change
/// on the day, between the strikes either side of the money. `None` before
/// the future has a price.
#[must_use]
pub fn money(view: &ChainView, future: Option<&Quote>) -> Option<Money> {
    let quote = future?;
    Some(Money {
        after: chain_view::under_the_money(&view.rows),
        words: format!(
            "{}  {}  {} ({})",
            desk::FUT,
            quote.last_text(),
            quote.change_text(),
            quote.change_pct_text()
        ),
    })
}

/// An IV in percent, as the smile's axis words it: `13.3%`.
fn percent(v: f64) -> String {
    en_in::percent(decimal(v), 1)
}

/// The IV smile of `view`: the call's and the put's IV by strike as dots,
/// the synthetic future's mark apart, so a tick moves only it.
#[must_use]
pub fn smile(view: &ChainView) -> ChainBody {
    let (strikes, calls, puts) = chain_view::smile(view);
    let slots = strikes.len().max(2);
    let mark = view
        .forward
        .and_then(|f| slot_of(&strikes, f))
        .map(|at| Mark {
            at,
            ink: Ink::Ink,
            label: format!("{} {}", desk::SYNTHETIC_FUTURE, view.forward_text()),
            ..Mark::default()
        });
    let line = |values: Vec<Option<f64>>, ink: Ink| Series {
        values,
        ink,
        dots: true,
        ..Series::default()
    };
    let key = |label: &str, ink: Ink| Key {
        label: label.to_owned(),
        ink,
        swatch: Swatch::None,
    };
    ChainBody::Smile {
        key: vec![key(desk::CALL_IV, Ink::Down), key(desk::PUT_IV, Ink::Up)],
        chart: Chart::Plot(Box::new(
            PlotSpec::lines(
                slots,
                vec![line(calls, Ink::Down), line(puts, Ink::Up)],
                &percent,
            )
            .min_span(1.0)
            .x_labels(chain_view::smile_labels(&strikes))
            .live(mark.into_iter().collect())
            .finish(),
        )),
    }
}

/// The Greeks heatmap of `view`: each column shaded from its own lowest to
/// its highest; a strike with no IV shows dashes, unshaded.
#[must_use]
pub fn heatmap(view: &ChainView) -> HeatGrid {
    let heat = chain_view::heatmap(view);
    HeatGrid {
        strike: glossary::STRIKE.to_owned(),
        columns: HEAT_COLUMNS
            .iter()
            .map(|&c| chain_view::heat_heading(c))
            .collect(),
        rows: view
            .rows
            .iter()
            .zip(&heat)
            .map(|(row, cells)| HeatRow {
                strike: row.strike_text(),
                atm: row.atm,
                cells: cells
                    .iter()
                    .zip(HEAT_COLUMNS)
                    .map(|(h, (_, greek))| HeatCell {
                        text: h
                            .value
                            .map_or_else(|| desk::NO_VALUE.to_owned(), |v| greek.text(v)),
                        #[allow(clippy::cast_possible_truncation)]
                        shade: h.value.map(|_| h.shade as f32),
                    })
                    .collect(),
            })
            .collect(),
    }
}

/// The table's switches.
fn table_flags(s: &ChainSettings) -> Vec<FlagButton> {
    vec![
        FlagButton {
            flag: Flag::Greeks,
            label: desk::GREEKS.to_owned(),
            on: s.greeks,
        },
        FlagButton {
            flag: Flag::OiUnit,
            label: OiUnit::Quantity.name().to_owned(),
            on: s.oi_unit == OiUnit::Quantity,
        },
        FlagButton {
            flag: Flag::ClickSells,
            label: desk::CLICK_ADDS_SELL.to_owned(),
            on: s.click_sells,
        },
    ]
}

/// What the chain's screen shows: `view` with `settings`, its expiries
/// `expiries`, under the Practice banner `banner` when there is one; `live`
/// when the figures are the live prices'.
#[must_use]
pub fn screen(
    view: &ChainView,
    settings: &ChainSettings,
    expiries: &[IstDateTime],
    banner: Option<&str>,
    live: bool,
) -> Chain {
    let s = settings;
    let shown_expiry = s.expiry.min(expiries.len().saturating_sub(1));
    let atm_iv = view.atm_iv().map_or_else(
        || desk::NO_IV.to_owned(),
        |v| chain_view::iv_text(Iv::Value(v)),
    );
    let mut notes = Vec::new();
    if s.mode == ChainLook::Prices {
        notes.push(desk::CHAIN_PRICES_DETAIL.to_owned());
    }
    if s.mode == ChainLook::Heatmap {
        notes.push(desk::HEATMAP_SHADING.to_owned());
    }
    if !view.tradable {
        notes.push(desk::LATER_EXPIRY_NOTE.to_owned());
    }
    notes.push(
        if live {
            desk::CHAIN_LIVE_DETAIL
        } else {
            desk::CHAIN_DETAIL
        }
        .to_owned(),
    );
    notes.push(desk::PRESS_ADDS_LEG.to_owned());
    Chain {
        underlyings: None,
        banner: banner.map(str::to_owned),
        views: Choices {
            group: Group::Tab,
            choices: ChainLook::ALL
                .iter()
                .map(|&mode| Choice {
                    label: mode.name().to_owned(),
                    chosen: mode == s.mode,
                })
                .collect(),
        },
        expiries: Choices {
            group: Group::Expiry,
            choices: expiries
                .iter()
                .enumerate()
                .map(|(i, e)| Choice {
                    label: chain_view::expiry_text(*e),
                    chosen: i == shown_expiry,
                })
                .collect(),
        },
        // The switches say what the table's columns hold.
        flags: if s.mode == ChainLook::Table {
            table_flags(s)
        } else {
            Vec::new()
        },
        strikes: Stepper {
            dial: Dial::Strikes,
            label: String::new(),
            value: format!(
                "{} {}",
                en_in::number(Decimal::from(s.each_side), 0),
                desk::STRIKES_EACH_SIDE
            ),
            down: s.each_side > MIN_EACH_SIDE,
            up: s.each_side < MAX_EACH_SIDE,
            names: Some((
                desk::FEWER_STRIKES.to_owned(),
                desk::MORE_STRIKES.to_owned(),
            )),
        },
        figures: vec![
            Figure::new(desk::SYNTHETIC_FUTURE, view.forward_text()),
            Figure::new(desk::ATM_IV, atm_iv),
        ],
        body: match s.mode {
            ChainLook::Prices => ChainBody::Prices(ladder(view)),
            ChainLook::Table => ChainBody::Table(screen_table(view, s)),
            ChainLook::Smile => smile(view),
            ChainLook::Heatmap => ChainBody::Heatmap(heatmap(view)),
        },
        notes,
    }
}

/// What the adopted model holds, as the chain's figure tells it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelState {
    /// No adopted model.
    Missing,
    /// Its files are there but refused.
    Refused,
    /// A model scores the future.
    Ready,
}

impl ModelState {
    /// The state of `adopted`.
    #[must_use]
    pub const fn of(adopted: &Adopted) -> Self {
        match adopted {
            Adopted::Missing => Self::Missing,
            Adopted::Refused(_) => Self::Refused,
            Adopted::Ready(_) => Self::Ready,
        }
    }
}

/// The Model signal figure: the call on the future's newest closed candle
/// in the rise's or the fall's colour, or, quietly, why there is none.
#[must_use]
pub fn model_figure(state: ModelState, calls: &BarSignals) -> Figure {
    let (value, tone) = match (state, calls.latest()) {
        (ModelState::Missing, _) => (signal_words::NO_MODEL, Tone::Muted),
        (ModelState::Refused, _) => (signal_words::REFUSED, Tone::Muted),
        (ModelState::Ready, Some(Signal::Long)) => (signal_words::LONG, Tone::Up),
        (ModelState::Ready, Some(Signal::Short)) => (signal_words::SHORT, Tone::Down),
        (ModelState::Ready, Some(Signal::Flat)) => (signal_words::FLAT, Tone::Plain),
        (ModelState::Ready, None) => (signal_words::WARMING_UP, Tone::Muted),
    };
    Figure {
        tone,
        ..Figure::new(signal_words::CHAIN_FIGURE, value)
    }
}

/// The settings after `action`, or `None` when it changes none.
#[must_use]
pub fn acted(s: ChainSettings, action: &Action) -> Option<ChainSettings> {
    Some(match *action {
        Action::Choose {
            group: Group::Tab,
            index,
        } => ChainSettings {
            mode: *ChainLook::ALL.get(index)?,
            ..s
        },
        Action::Choose {
            group: Group::Expiry,
            index,
        } => ChainSettings { expiry: index, ..s },
        Action::Flip { flag: Flag::Greeks } => ChainSettings {
            greeks: !s.greeks,
            ..s
        },
        Action::Flip { flag: Flag::OiUnit } => ChainSettings {
            oi_unit: s.oi_unit.other(),
            ..s
        },
        Action::Flip {
            flag: Flag::ClickSells,
        } => ChainSettings {
            click_sells: !s.click_sells,
            ..s
        },
        Action::Nudge {
            dial: Dial::Strikes,
            by,
        } => ChainSettings {
            each_side: if by < 0 {
                s.each_side.saturating_sub(1).max(MIN_EACH_SIDE)
            } else {
                (s.each_side + 1).min(MAX_EACH_SIDE)
            },
            ..s
        },
        _ => return None,
    })
}

/// The option-chain panel.
pub struct ChainPanel {
    h: WidgetHandles,
    link: LinkColour,
    settings: ChainSettings,
    expiries: Vec<IstDateTime>,
    /// The expiry shown as an instrument names it: `None` for the nearest.
    expiry: Option<Date>,
    view: ChainView,
    /// Whether there is a chain to show: the test market's, or the live
    /// prices' once the contracts and a price have arrived.
    shown: bool,
    /// The strikes whose Greeks the live prices are asked for.
    streamed: BTreeSet<Strike>,
    /// What the options shown are written on.
    underlying: Underlying,
    /// The adopted model, as the figure tells it.
    model: ModelState,
    /// The model's calls on the future's closed candles.
    calls: BarSignals,
    /// The test market's option candles; the chain reads the future's.
    candles: OptionCandles,
    mount: Option<Mount>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl ChainPanel {
    /// A chain widget restored from `saved`, or a new one on
    /// `default_link`.
    pub fn new(
        h: &WidgetHandles,
        saved: Option<&Value>,
        default_link: LinkColour,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let settings = ChainSettings::saved(saved);
        let on_tick = cx.observe(&h.market, |this: &mut Self, _, cx| this.rebuild(cx));
        let on_look = cx.observe(&h.appearance, |_, _, cx| cx.notify());
        // The live prices stop streaming this chain's strikes' Greeks once
        // it closes.
        let id = cx.entity_id().as_u64();
        let bus = h.links.downgrade();
        cx.on_release(move |_, cx| {
            let _ = bus.update(cx, |l, cx| l.chain_shows(id, None, cx));
        })
        .detach();
        let mut this = Self {
            h: h.clone(),
            link: super::saved_link(saved, default_link),
            settings,
            expiries: Vec::new(),
            expiry: None,
            view: ChainView::empty(crate::top_bar::now()),
            shown: false,
            streamed: BTreeSet::new(),
            underlying: settings.underlying,
            model: ModelState::Missing,
            calls: BarSignals::default(),
            candles: OptionCandles::default(),
            mount: None,
            focus: cx.focus_handle(),
            _subs: vec![
                on_tick,
                on_look,
                cx.observe(&h.links, |this: &mut Self, _, cx| {
                    if this.follow(cx) {
                        this.rebuild(cx);
                        cx.notify();
                    }
                }),
                cx.observe(&h.practice, |_, _, cx| cx.notify()),
                cx.observe(&h.signals, |this: &mut Self, _, cx| this.rebuild(cx)),
            ],
        };
        this.follow(cx);
        this.rebuild(cx);
        this
    }

    /// Follows the link colour's underlying; `true` when it changed.
    fn follow(&mut self, cx: &App) -> bool {
        let shown = shown_underlying(self.h.links.read(cx), self.link, self.settings.underlying);
        let changed = shown != self.underlying;
        self.underlying = shown;
        changed
    }

    /// Scores the future's closed candles with the adopted model when a
    /// candle closed or the model changed; returns whether the figure
    /// changed.
    fn follow_model(&mut self, cx: &mut Context<'_, Self>) -> bool {
        let adopted = self.h.signals.read(cx).adopted().clone();
        let state = ModelState::of(&adopted);
        let series = self
            .h
            .market
            .read(cx)
            .series(Instrument::NIFTY_FUT, &mut self.candles);
        let before = model_figure(self.model, &self.calls);
        self.model = state;
        match series {
            Some(series) => {
                let closed = &series.candles[..series.candles.len().saturating_sub(1)];
                self.calls
                    .update(adopted.model().map(|m| &**m), closed, series.first_index);
            }
            None => {
                self.calls.update(None, &[], 0);
            }
        }
        model_figure(self.model, &self.calls) != before
    }

    fn rebuild(&mut self, cx: &mut Context<'_, Self>) {
        if self.follow_model(cx) {
            cx.notify();
        }
        let underlying = self.underlying;
        let market = self.h.market.read(cx);
        if let Some(feed) = market.feed.as_ref().filter(|_| underlying.is_nifty()) {
            // The expiries roll when one passes.
            self.expiries = feed.expiries();
            let i = self
                .settings
                .expiry
                .min(self.expiries.len().saturating_sub(1));
            self.expiry = (i > 0).then(|| self.expiries[i].date());
            self.view = chain_view::build(feed, self.expiries[i], self.settings.each_side);
            self.shown = true;
            cx.notify();
            return;
        }
        let live = &market.live;
        let now = crate::top_bar::now();
        let chain = live.book().and_then(|book| book.chain(underlying));
        let days = chain.map(|chain| chain.expiries()).unwrap_or_default();
        let i = self.settings.expiry.min(days.len().saturating_sub(1));
        let expiry = days
            .get(i)
            .and_then(|day| chain.and_then(|c| c.named(*day)));
        let each_side = self.settings.each_side;
        let view = chain_view::build_live(live, underlying, expiry, each_side, now);
        // The strikes to stream with their Greeks: kept while the shown
        // ones stay among them.
        let streamed = chain_view::near_money(live, underlying, expiry, each_side, &self.streamed);
        let days: Vec<IstDateTime> = days
            .into_iter()
            .map(|day| chain_view::expiry_cutoff(self.underlying, day))
            .collect();
        let changed_view = self.expiries != days
            || self.shown != view.is_some()
            || view.as_ref().is_some_and(|v| *v != self.view);
        self.expiries = days;
        self.expiry = expiry;
        match view {
            Some(view) => {
                self.view = view;
                self.shown = true;
            }
            None => {
                self.view = ChainView::empty(now);
                self.shown = false;
            }
        }
        self.streamed = streamed;
        let wanted = chain_view::wanted(underlying, expiry, &self.streamed);
        let id = cx.entity_id().as_u64();
        self.h
            .links
            .update(cx, |l, cx| l.chain_shows(id, Some(wanted), cx));
        if changed_view {
            cx.notify();
        }
    }

    fn change(&mut self, settings: ChainSettings, cx: &mut Context<'_, Self>) {
        if settings == self.settings {
            return;
        }
        self.settings = settings;
        self.rebuild(cx);
        self.h.save.update(cx, |_, cx| cx.notify());
        cx.notify();
    }

    /// Shows the `kind` option at `strike` on the widgets of the chain's
    /// colour.
    fn show_option(
        &self,
        kind: OptionKind,
        strike: Strike,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let link = self.link;
        if link == LinkColour::Unlinked {
            window.push_notification(Notification::info(desk::LINK_TO_CHART), cx);
            return;
        }
        let option = Instrument::option_on(self.underlying, kind, strike, self.expiry);
        self.h.links.update(cx, |l, cx| l.set(link, option, cx));
    }

    /// Adds the `kind` option at `strike` to the basket, bought or sold.
    fn add_leg(
        &self,
        trade: TradeSide,
        kind: OptionKind,
        strike: Strike,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let leg = chain_view::leg_for(self.underlying, trade, kind, strike, self.view.expiry);
        let added = self.h.basket.update(cx, |b, cx| b.add(leg, cx));
        window.push_notification(super::basket::added_notice(added), cx);
    }

    fn set_link(&mut self, link: LinkColour, cx: &mut Context<'_, Self>) {
        if link != self.link {
            self.settings.underlying = self.underlying;
            self.link = link;
            if self.follow(cx) {
                self.rebuild(cx);
            }
            self.h.save.update(cx, |_, cx| cx.notify());
            cx.notify();
        }
    }
}

impl EventEmitter<PanelEvent> for ChainPanel {}
impl Focusable for ChainPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}
impl BasePanel for ChainPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        state.info = PanelInfo::panel(super::with_link(json!(self.settings), self.link));
        state
    }
}
impl Panel for ChainPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let text = if self.shown {
            title(self.underlying, self.view.expiry)
        } else {
            glossary::OPTION_CHAIN.to_owned()
        };
        super::title(text, self.link, &self.h.appearance, cx)
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(glossary::OPTION_CHAIN.into())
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
impl ScreenPanel for ChainPanel {
    fn screen(&self, cx: &App) -> Screen {
        if !self.shown && (self.underlying.is_nifty() || !self.h.market.read(cx).has_prices()) {
            return super::payoff::no_market_data();
        }
        let banner = self
            .h
            .practice
            .read(cx)
            .in_practice()
            .then_some(practice::BANNER);
        let live = self.h.market.read(cx).feed.is_none();
        let mut chain = screen(&self.view, &self.settings, &self.expiries, banner, live);
        chain.underlyings = Some(underlying_choices(self.underlying));
        if let ChainBody::Prices(ladder) = &mut chain.body {
            let future = self
                .h
                .market
                .read(cx)
                .quote(Instrument::future(self.underlying));
            ladder.money = money(&self.view, future.as_ref());
        }
        if self.underlying.is_nifty() {
            // The model reads NIFTY's future.
            chain.figures.push(model_figure(self.model, &self.calls));
        } else {
            press_shows(&mut chain);
        }
        if !self.shown {
            no_contracts(&mut chain);
        }
        Screen::Chain(Box::new(chain))
    }

    fn act(&mut self, action: Action, window: &mut Window, cx: &mut Context<'_, Self>) {
        let picked = match action {
            // NIFTY's prices add a leg; any other's show the option.
            Action::Pick { row, side } => {
                let sold = self.settings.click_side();
                Some((row, side, self.underlying.is_nifty().then_some(sold)))
            }
            Action::AddLeg { row, side, sell } => Some((
                row,
                side,
                Some(if sell {
                    TradeSide::Sell
                } else {
                    TradeSide::Buy
                }),
            )),
            _ => None,
        };
        if let Some((row, side, trade)) = picked {
            // The row as the view holds it now: the screen is sent each
            // view as it changes.
            let strike = self.view.rows.get(row).and_then(|r| {
                let price = Decimal::try_from(r.strike).ok()?;
                Strike::new(price.round_dp(2))
            });
            if let Some(strike) = strike {
                let kind = match side {
                    OptionSide::Call => OptionKind::Call,
                    OptionSide::Put => OptionKind::Put,
                };
                match trade {
                    Some(trade) => self.add_leg(trade, kind, strike, window, cx),
                    None => self.show_option(kind, strike, window, cx),
                }
            }
            return;
        }
        if let Action::Choose {
            group: Group::Underlying,
            index,
        } = action
        {
            let Some(&underlying) = offered(self.underlying).get(index) else {
                return;
            };
            let link = self.link;
            self.h
                .links
                .update(cx, |l, cx| l.set(link, Instrument::future(underlying), cx));
            self.change(
                ChainSettings {
                    underlying,
                    ..self.settings
                },
                cx,
            );
            if self.follow(cx) {
                self.rebuild(cx);
                cx.notify();
            }
            return;
        }
        if let Some(next) = acted(self.settings, &action) {
            self.change(next, cx);
        }
    }
}

impl Render for ChainPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let mut mount = self.mount.take();
        let appearance = self.h.appearance.clone();
        let shown = screen_host::mounted(
            self,
            &mut mount,
            &appearance,
            glossary::OPTION_CHAIN,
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
    use flinttrade_screens::tracking::plot::Plot;
    use time::{Date, Month, Time};

    fn feed() -> crate::feed::Feed {
        crate::feed::Feed::test_market(
            5,
            Date::from_calendar_date(2026, Month::December, 14).expect("date"),
        )
    }

    #[::core::prelude::v1::test]
    fn the_model_signal_figure_gives_the_futures_latest_call_or_why_there_is_none() {
        use flinttrade_desk_core::signals::testing;

        let missing = model_figure(ModelState::Missing, &BarSignals::default());
        assert_eq!(missing.label, signal_words::CHAIN_FIGURE);
        assert_eq!(
            (missing.value.as_str(), missing.tone),
            (signal_words::NO_MODEL, Tone::Muted)
        );
        let refused = model_figure(ModelState::Refused, &BarSignals::default());
        assert_eq!(refused.value, signal_words::REFUSED);

        // The test market's future, scored with the test model.
        let mut cache = OptionCandles::default();
        let series = feed().series_for(Instrument::NIFTY_FUT, &mut cache);
        let closed = &series.candles[..series.candles.len() - 1];
        let model = testing::model();
        let mut calls = BarSignals::default();
        calls.update(Some(&model), closed, series.first_index);
        let figure = model_figure(ModelState::Ready, &calls);
        let latest = model
            .score(closed)
            .expect("scored")
            .last()
            .copied()
            .flatten();
        let (value, tone) = match latest.expect("enough candles to score") {
            Signal::Long => (signal_words::LONG, Tone::Up),
            Signal::Short => (signal_words::SHORT, Tone::Down),
            Signal::Flat => (signal_words::FLAT, Tone::Plain),
        };
        assert_eq!((figure.value.as_str(), figure.tone), (value, tone));

        // Too few candles yet.
        let mut early = BarSignals::default();
        early.update(Some(&model), &closed[..5], series.first_index);
        assert_eq!(
            model_figure(ModelState::Ready, &early).value,
            signal_words::WARMING_UP
        );
    }

    #[::core::prelude::v1::test]
    fn the_title_names_the_expiry() {
        let expiry = IstDateTime::new(
            Date::from_calendar_date(2026, Month::December, 15).expect("date"),
            Time::from_hms(15, 30, 0).expect("time"),
        );
        assert_eq!(
            title(Underlying::NIFTY, expiry),
            "Option chain · NIFTY · 15 Dec"
        );
    }

    #[::core::prelude::v1::test]
    fn the_table_gets_every_strike_and_figure() {
        let feed = feed();
        let view = chain_view::build(&feed, feed.expiry, 3);
        let settings = ChainSettings {
            greeks: true,
            ..ChainSettings::default()
        };
        let table = screen_table(&view, &settings);
        let cols = chain_view::columns(true);
        assert_eq!(table.columns.len(), cols.len());
        assert_eq!(table.columns[table.price_column], Column::Ltp.heading());
        assert_eq!(table.rows.len(), view.rows.len());
        assert_eq!(table.rows.iter().filter(|r| r.atm).count(), 1);
        for (row, shown) in view.rows.iter().zip(&table.rows) {
            assert_eq!(shown.strike, row.strike_text());
            for (kind, side) in [
                (OptionKind::Call, &shown.call),
                (OptionKind::Put, &shown.put),
            ] {
                assert_eq!(side.cells.len(), cols.len());
                assert_eq!(side.itm, row.side(kind).itm);
                assert_eq!(
                    side.cells[table.price_column].text,
                    row.side(kind).ltp_text()
                );
                // Only the change on the day is coloured, by its sign.
                let change = cols.iter().position(|c| *c == Column::Change).unwrap();
                let want = match row.side(kind).change_pct {
                    Some(c) if c.is_sign_negative() => Tone::Down,
                    Some(_) => Tone::Up,
                    None => Tone::Plain,
                };
                assert_eq!(side.cells[change].tone, want);
                assert_eq!(side.cells[table.price_column].tone, Tone::Plain);
            }
        }
    }

    #[::core::prelude::v1::test]
    fn each_view_has_its_body_and_the_forward_moves_apart_on_the_smile() {
        let feed = feed();
        let view = chain_view::build(&feed, feed.expiry, 5);
        let expiries = feed.expiries();
        for mode in ChainLook::ALL {
            let settings = ChainSettings {
                mode,
                ..ChainSettings::default()
            };
            let chain = screen(&view, &settings, &expiries, None, false);
            assert_eq!(
                chain.views.choices.iter().position(|c| c.chosen),
                ChainLook::ALL.iter().position(|m| *m == mode)
            );
            assert_eq!(chain.expiries.choices.len(), expiries.len());
            assert_eq!(chain.expiries.group, Group::Expiry);
            assert_eq!(chain.banner, None);
            assert_eq!(
                chain.notes[chain.notes.len() - 2..],
                [desk::CHAIN_DETAIL, desk::PRESS_ADDS_LEG]
            );
            match (mode, &chain.body) {
                (ChainLook::Prices, ChainBody::Prices(p)) => {
                    assert_eq!(p.rungs.len(), view.rows.len());
                    assert_eq!(p.rungs.iter().filter(|r| r.atm).count(), 1);
                }
                (ChainLook::Table, ChainBody::Table(t)) => {
                    assert_eq!(t.rows.len(), view.rows.len());
                }
                (ChainLook::Smile, ChainBody::Smile { key, chart }) => {
                    assert_eq!(key.len(), 2);
                    let Chart::Plot(p) = chart else {
                        panic!("a plot")
                    };
                    let p: &Plot = p;
                    assert_eq!(p.slots, view.rows.len());
                    assert_eq!(p.lines.len(), 2);
                    assert!(p.lines.iter().all(|l| l.dots));
                    // The forward is the live mark, nothing else is.
                    assert!(p.upright.is_empty());
                    assert_eq!(p.live.len(), 1);
                    assert!(p.live[0].label.starts_with(desk::SYNTHETIC_FUTURE));
                    assert!(p.left.as_ref().is_some_and(|a| a.hi - a.lo >= 1.0));
                }
                (ChainLook::Heatmap, ChainBody::Heatmap(h)) => {
                    assert_eq!(h.columns.len(), HEAT_COLUMNS.len());
                    assert_eq!(h.rows.len(), view.rows.len());
                    assert!(h.rows.iter().all(|r| r.cells.len() == HEAT_COLUMNS.len()));
                    assert!(
                        h.rows
                            .iter()
                            .flat_map(|r| &r.cells)
                            .all(|c| c.shade.is_none_or(|s| (0.0..=1.0).contains(&s)))
                    );
                    assert_eq!(chain.notes[0], desk::HEATMAP_SHADING);
                }
                (mode, body) => panic!("{mode:?}: {body:?}"),
            }
        }
        // A later expiry says it cannot be traded; Practice shows its
        // banner; the live prices say where they come from.
        let later = chain_view::build(&feed, expiries[1], 5);
        let chain = screen(
            &later,
            &ChainSettings {
                expiry: 1,
                mode: ChainLook::Table,
                ..ChainSettings::default()
            },
            &expiries,
            Some(practice::BANNER),
            true,
        );
        assert!(chain.notes.contains(&desk::LATER_EXPIRY_NOTE.to_owned()));
        assert_eq!(chain.notes[chain.notes.len() - 2], desk::CHAIN_LIVE_DETAIL);
        assert_eq!(chain.banner.as_deref(), Some(practice::BANNER));
        // A press on another underlying's price only shows it.
        let mut other = chain.clone();
        press_shows(&mut other);
        assert!(other.flags.iter().all(|f| f.flag != Flag::ClickSells));
        assert_eq!(other.flags.len() + 1, chain.flags.len());
        assert_eq!(
            other.notes.last().map(String::as_str),
            Some(desk::PRESS_SHOWS_OPTION)
        );
        // One with no contracts keeps only its choices of underlying.
        other.underlyings = Some(underlying_choices(Underlying::NIFTY));
        no_contracts(&mut other);
        assert!(other.underlyings.is_some());
        assert!(other.figures.is_empty() && other.flags.is_empty() && other.notes.is_empty());
        assert!(matches!(
            other.body,
            ChainBody::Smile {
                chart: Chart::Unavailable { .. },
                ..
            }
        ));
        assert_eq!(
            chain.expiries.choices.iter().position(|c| c.chosen),
            Some(1)
        );
    }

    #[::core::prelude::v1::test]
    fn presses_change_the_settings_and_stay_in_range() {
        let s = ChainSettings::default();
        let choose = |group, index| Action::Choose { group, index };
        assert_eq!(
            acted(s, &choose(Group::Tab, 3)).map(|s| s.mode),
            Some(ChainLook::Heatmap)
        );
        assert_eq!(acted(s, &choose(Group::Tab, 9)), None);
        assert_eq!(
            acted(s, &choose(Group::Expiry, 1)).map(|s| s.expiry),
            Some(1)
        );
        assert_eq!(
            acted(s, &Action::Flip { flag: Flag::Greeks }).map(|s| s.greeks),
            Some(true)
        );
        assert_eq!(
            acted(s, &Action::Flip { flag: Flag::OiUnit }).map(|s| s.oi_unit),
            Some(s.oi_unit.other())
        );
        assert_eq!(
            acted(
                s,
                &Action::Flip {
                    flag: Flag::ClickSells
                }
            )
            .map(|s| s.click_side()),
            Some(flinttrade_core::codes::Side::Sell)
        );
        let nudge = |each_side, by| {
            acted(
                ChainSettings { each_side, ..s },
                &Action::Nudge {
                    dial: Dial::Strikes,
                    by,
                },
            )
            .map(|s| s.each_side)
        };
        assert_eq!(nudge(MIN_EACH_SIDE, -1), Some(MIN_EACH_SIDE));
        assert_eq!(nudge(MAX_EACH_SIDE, 1), Some(MAX_EACH_SIDE));
        assert_eq!(nudge(5, 1), Some(6));
        // A pick is the panel's, never a setting.
        assert_eq!(
            acted(
                s,
                &Action::Pick {
                    row: 0,
                    side: OptionSide::Call
                }
            ),
            None
        );
    }
}
