//! The option-chain widget: the chain on one of its expiries, repriced on
//! every tick, as a table, an IV smile or a Greeks heatmap.
//!
//! In Practice with Upstox connected it reads the live prices: the nearest
//! expiry's strikes around the money, each side's last price, change,
//! best bid and ask, volume, open interest, and the IV and Greeks Upstox
//! sends ([`chain_view::build_live`]). It tells the live prices which
//! strikes it shows ([`crate::instrument::LinkBus::chain_shows`]), so the
//! stream carries their Greeks and no others'. With no prices (no broker,
//! not in Practice) it shows its empty state; once the market closes it
//! keeps the last values. In the tests the figures come from the test
//! market: the core's Black-76 on the synthetic future from put-call
//! parity. A click on a call's or a put's
//! price adds a leg to the basket the options tools share, bought or sold
//! as the widget's toggle says; nothing here places an order. There is one
//! underlying, so the chain reads the same on every link colour; its colour
//! is kept for when there are more.

use std::collections::BTreeSet;
use std::rc::Rc;

use flinttrade_core::Decimal;
use flinttrade_core::codes::OptionKind;
use flinttrade_core::ist::IstDateTime;
use flinttrade_ui::{
    chart::decimal,
    plot::{Body, Line, Mark, Plot},
    widgets::numbers_family,
};
use flinttrade_view::{
    en_in,
    theme::LinkColour,
    words::{desk, glossary, option_kind},
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    h_flex,
    menu::PopupMenu,
    notification::Notification,
    v_flex,
};
use gpui_kit::{prelude::FluentBuilder as _, *};
use serde_json::{Value, json};

use flinttrade_screens::chain::{
    self as chain_screen, CHAIN_EVENT, Cell, ChainTable, OptionSide, PICK_POST, Pick, Row, Side,
    Tone,
};
use flinttrade_screens::theme::{Tokens, theme_json};
use nsh_platform_gpui::{App as NshApp, AppOptions, AppView};

use super::WidgetHandles;
use crate::analytics::Iv;
use crate::chain_view::{
    self, ChainLook, ChainRow, ChainSettings, ChainView, Greek, HEAT_COLUMNS, MAX_EACH_SIDE,
    MIN_EACH_SIDE, OiUnit, SideCell,
};
use crate::look::Appearance;
use crate::payoff_view::slot_of;

/// The name the layout knows this panel by.
pub const NAME: &str = "Chain";

/// A number column's width in the heatmap.
const COL_W: f32 = 66.;
/// The strike column's width in the heatmap.
const STRIKE_W: f32 = 76.;

/// The id the desk's NSH screens run under.
pub(super) const SCREEN_APP_ID: &str = "com.churtlabs.flinttrade.desk";

/// `c` as a CSS colour, `#rrggbb` or `#rrggbbaa`.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub(super) fn css(c: Hsla) -> String {
    let c = c.to_rgb();
    let [r, g, b, a] = [c.r, c.g, c.b, c.a].map(|v| (v.clamp(0., 1.) * 255.).round() as u8);
    if a == u8::MAX {
        format!("#{r:02x}{g:02x}{b:02x}")
    } else {
        format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
    }
}

/// The desk's colours for an NSH screen: the GPUI Kit theme's, with the
/// chart's rise and fall colours as `up` and `down`.
pub(super) fn screen_tokens(appearance: &Entity<Appearance>, cx: &App) -> Tokens {
    let theme = cx.theme().clone();
    let colours = appearance.read(cx).chart_colours();
    Tokens {
        background: css(theme.background),
        foreground: css(theme.foreground),
        muted: css(theme.muted),
        muted_foreground: css(theme.muted_foreground),
        border: css(theme.border),
        input: css(theme.input),
        primary: css(theme.primary),
        primary_foreground: css(theme.primary_foreground),
        secondary: css(theme.secondary),
        secondary_foreground: css(theme.secondary_foreground),
        accent: css(theme.accent),
        popover: css(theme.popover),
        up: css(colours.up),
        down: css(colours.down),
        font_sans: Some(theme.font_family.to_string()),
        font_mono: Some(numbers_family(cx).to_string()),
    }
}

/// The NSH screen that draws the table look, and what it was sent.
struct Screen {
    view: Entity<AppView>,
    /// The chain it was sent last.
    sent: Option<ChainTable>,
    /// The strike of each row it was sent last, for its picks.
    strikes: Vec<f64>,
    /// The theme file it was sent last.
    theme: String,
    _picks: Task<()>,
}

/// The panel's title: `Option chain · Expiry 15 Dec 2026, 15:30 IST`.
#[must_use]
pub fn title(expiry: IstDateTime) -> String {
    format!(
        "{} · {} {}",
        glossary::OPTION_CHAIN,
        glossary::EXPIRY,
        en_in::date_time(expiry)
    )
}

/// The table's number columns on one side, from the strike outwards, with
/// the Greeks when they are shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Column {
    Ltp,
    Change,
    Bid,
    Ask,
    Iv,
    Greek(Greek),
    TimeValue,
    Intrinsic,
    Volume,
    Oi,
    OiChange,
}

fn columns(greeks: bool) -> Vec<Column> {
    let mut out = vec![
        Column::Ltp,
        Column::Change,
        Column::Bid,
        Column::Ask,
        Column::Iv,
    ];
    if greeks {
        out.extend(Greek::ALL.map(Column::Greek));
    }
    out.extend([
        Column::TimeValue,
        Column::Intrinsic,
        Column::Volume,
        Column::Oi,
        Column::OiChange,
    ]);
    out
}

const fn heading(column: Column) -> &'static str {
    match column {
        Column::Ltp => glossary::LTP,
        Column::Change => desk::CHANGE_PCT,
        Column::Bid => desk::BID,
        Column::Ask => desk::ASK,
        Column::Volume => desk::VOLUME,
        Column::Iv => glossary::IV,
        Column::Greek(g) => g.name(),
        Column::TimeValue => desk::TIME_VALUE,
        Column::Intrinsic => desk::INTRINSIC,
        Column::Oi => glossary::OI,
        Column::OiChange => desk::OI_CHANGE,
    }
}

/// One figure of `side` as the table shows it.
fn cell_text(side: &SideCell, column: Column, unit: OiUnit) -> String {
    match column {
        Column::Ltp => side.ltp_text(),
        Column::Change => side.change_text(),
        Column::Bid => side.bid_text(),
        Column::Ask => side.ask_text(),
        Column::Volume => side.volume_text(),
        Column::Iv => side.iv_text(),
        Column::Greek(g) => side.greek_text(g),
        Column::TimeValue => side.time_value_text(),
        Column::Intrinsic => side.intrinsic_text(),
        Column::Oi => side.oi_text(unit),
        Column::OiChange => side.oi_change_text(unit),
    }
}

/// The figures of `kind` in `row`, in the order of `cols`.
fn screen_side(row: &ChainRow, kind: OptionKind, cols: &[Column], unit: OiUnit) -> Side {
    let side = *row.side(kind);
    let cells = cols
        .iter()
        .map(|&column| {
            let tone = match (column, side.change_pct) {
                (Column::Change, Some(c)) if c.is_sign_negative() => Tone::Down,
                (Column::Change, Some(_)) => Tone::Up,
                _ => Tone::Plain,
            };
            Cell {
                text: cell_text(&side, column, unit),
                tone,
            }
        })
        .collect();
    Side {
        itm: side.itm,
        cells,
    }
}

/// `view` as the NSH screen draws it with `settings`, and each row's
/// strike, for the screen's picks.
fn screen_table(view: &ChainView, settings: &ChainSettings) -> (ChainTable, Vec<f64>) {
    let cols = columns(settings.greeks);
    let unit = settings.oi_unit;
    let price_column = cols.iter().position(|&c| c == Column::Ltp).unwrap_or(0);
    let rows = view
        .rows
        .iter()
        .map(|row| Row {
            strike: row.strike_text(),
            atm: row.atm,
            call: screen_side(row, OptionKind::Call, &cols, unit),
            put: screen_side(row, OptionKind::Put, &cols, unit),
        })
        .collect();
    let table = ChainTable {
        calls: format!("{} ({})", desk::CALLS, option_kind(OptionKind::Call)),
        puts: format!("{} ({})", desk::PUTS, option_kind(OptionKind::Put)),
        strike: glossary::STRIKE.to_owned(),
        columns: cols.iter().map(|&c| heading(c).to_owned()).collect(),
        price_column,
        rows,
    };
    (table, view.rows.iter().map(|r| r.strike).collect())
}

/// The option-chain panel.
pub struct ChainPanel {
    h: WidgetHandles,
    link: LinkColour,
    settings: ChainSettings,
    expiries: Vec<IstDateTime>,
    view: ChainView,
    /// Whether there is a chain to show: the test market's, or the live
    /// prices' once the contracts and a price have arrived.
    shown: bool,
    /// The strikes whose Greeks the live prices are asked for.
    streamed: BTreeSet<u32>,
    screen: Option<Screen>,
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
            view: ChainView::empty(crate::top_bar::now()),
            shown: false,
            streamed: BTreeSet::new(),
            screen: None,
            focus: cx.focus_handle(),
            _subs: vec![
                on_tick,
                on_look,
                cx.observe(&h.practice, |_, _, cx| cx.notify()),
            ],
        };
        this.rebuild(cx);
        this
    }

    fn rebuild(&mut self, cx: &mut Context<'_, Self>) {
        let market = self.h.market.read(cx);
        if let Some(feed) = market.feed.as_ref() {
            // The expiries roll when one passes.
            self.expiries = feed.expiries();
            let i = self
                .settings
                .expiry
                .min(self.expiries.len().saturating_sub(1));
            self.view = chain_view::build(feed, self.expiries[i], self.settings.each_side);
            self.shown = true;
            cx.notify();
            return;
        }
        let live = &market.live;
        let now = crate::top_bar::now();
        let view = chain_view::build_live(live, self.settings.each_side, now);
        // The strikes to stream with their Greeks: kept while the shown
        // ones stay among them.
        let streamed = match (live.book(), live.atm_strike()) {
            (Some(book), Some(centre)) => chain_view::streamed_strikes(
                &book.strikes(),
                centre,
                self.settings.each_side,
                &self.streamed,
            ),
            _ => BTreeSet::new(),
        };
        let changed_view =
            self.shown != view.is_some() || view.as_ref().is_some_and(|v| *v != self.view);
        match view {
            Some(view) => {
                self.expiries = vec![view.expiry];
                self.view = view;
                self.shown = true;
            }
            None => {
                self.expiries.clear();
                self.shown = false;
            }
        }
        if streamed != self.streamed {
            self.streamed = streamed;
            let options =
                (!self.streamed.is_empty()).then(|| chain_view::options_at(&self.streamed));
            let id = cx.entity_id().as_u64();
            self.h
                .links
                .update(cx, |l, cx| l.chain_shows(id, options, cx));
        }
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
    }

    /// Adds the `kind` option at `strike` to the basket.
    fn add_leg(
        &mut self,
        kind: OptionKind,
        strike: f64,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let leg = chain_view::leg_for(
            self.settings.click_side(),
            kind,
            strike,
            self.view.expiry,
            1,
        );
        let added = self.h.basket.update(cx, |b, cx| {
            let mut added = None;
            b.change(cx, |basket| added = basket.add(leg));
            added
        });
        let notice = if added.is_some() {
            Notification::info(desk::LEG_ADDED)
        } else {
            Notification::warning(desk::BASKET_FULL)
        };
        window.push_notification(notice, cx);
    }

    fn set_link(&mut self, link: LinkColour, cx: &mut Context<'_, Self>) {
        if link != self.link {
            self.link = link;
            self.h.save.update(cx, |_, cx| cx.notify());
            cx.notify();
        }
    }

    fn controls(&self, cx: &mut Context<'_, Self>) -> Div {
        let s = self.settings;
        let modes = h_flex()
            .gap_1()
            .children(ChainLook::ALL.iter().map(|&mode| {
                let chosen = mode == s.mode;
                Button::new(("chain-mode", mode as usize))
                    .xsmall()
                    .when(chosen, |b| b.primary())
                    .when(!chosen, |b| b.ghost())
                    .selected(chosen)
                    .label(mode.name())
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.change(ChainSettings { mode, ..s }, cx);
                    }))
            }));
        let shown_expiry = s.expiry.min(self.expiries.len().saturating_sub(1));
        let expiries = h_flex()
            .gap_1()
            .children(self.expiries.iter().enumerate().map(|(i, e)| {
                let chosen = i == shown_expiry;
                Button::new(("chain-expiry", i))
                    .xsmall()
                    .when(chosen, |b| b.primary())
                    .when(!chosen, |b| b.ghost())
                    .selected(chosen)
                    .label(chain_view::expiry_text(*e))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.change(ChainSettings { expiry: i, ..s }, cx);
                    }))
            }));
        let fewer = s.each_side.saturating_sub(1).max(MIN_EACH_SIDE);
        let more = (s.each_side + 1).min(MAX_EACH_SIDE);
        h_flex()
            .flex_none()
            .flex_wrap()
            .gap_x_3()
            .gap_y_1()
            .px_2()
            .py_1()
            .items_center()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(modes)
            .child(expiries)
            .child(
                Button::new("chain-greeks")
                    .xsmall()
                    .outline()
                    .selected(s.greeks)
                    .label(desk::GREEKS)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        let greeks = !s.greeks;
                        this.change(ChainSettings { greeks, ..s }, cx);
                    })),
            )
            .child(
                Button::new("chain-oi-unit")
                    .xsmall()
                    .outline()
                    .label(s.oi_unit.name())
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        let oi_unit = s.oi_unit.other();
                        this.change(ChainSettings { oi_unit, ..s }, cx);
                    })),
            )
            .child(
                Button::new("chain-click")
                    .xsmall()
                    .outline()
                    .label(if s.click_sells {
                        desk::CLICK_ADDS_SELL
                    } else {
                        desk::CLICK_ADDS_BUY
                    })
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        let click_sells = !s.click_sells;
                        this.change(ChainSettings { click_sells, ..s }, cx);
                    })),
            )
            .child(
                h_flex()
                    .gap_1()
                    .items_center()
                    .child(
                        Button::new("chain-fewer")
                            .xsmall()
                            .ghost()
                            .label("−")
                            .tooltip(desk::FEWER_STRIKES)
                            .disabled(s.each_side <= MIN_EACH_SIDE)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.change(
                                    ChainSettings {
                                        each_side: fewer,
                                        ..s
                                    },
                                    cx,
                                );
                            })),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_family(numbers_family(cx))
                            .child(format!(
                                "{} {}",
                                en_in::number(Decimal::from(s.each_side), 0),
                                desk::STRIKES_EACH_SIDE
                            )),
                    )
                    .child(
                        Button::new("chain-more")
                            .xsmall()
                            .ghost()
                            .label("+")
                            .tooltip(desk::MORE_STRIKES)
                            .disabled(s.each_side >= MAX_EACH_SIDE)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.change(
                                    ChainSettings {
                                        each_side: more,
                                        ..s
                                    },
                                    cx,
                                );
                            })),
                    ),
            )
    }

    /// The NSH option-chain screen, started the first time it is shown.
    fn screen(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> Entity<AppView> {
        if let Some(screen) = &self.screen {
            return screen.view.clone();
        }
        let options = AppOptions {
            inline_root: true,
            app_id: SCREEN_APP_ID.to_owned(),
            title: glossary::OPTION_CHAIN.to_owned(),
            ..AppOptions::default()
        };
        let view = cx.new(|cx| AppView::new(options, window, cx));
        let (tx, rx) = async_channel::unbounded::<Pick>();
        // On the engine thread: hand the press to the panel.
        view.read(cx).host().handle(PICK_POST, move |call| {
            match serde_json::from_value::<Pick>(call.data().clone()) {
                Ok(pick) => {
                    let _ = tx.try_send(pick);
                }
                Err(e) => log::warn!("{PICK_POST}: {e}"),
            }
        });
        view.read(cx).load(NshApp::Rust(chain_screen::root()));
        let picks = cx.spawn_in(window, async move |this, cx| {
            while let Ok(pick) = rx.recv().await {
                if this
                    .update_in(cx, |this, window, cx| this.pick(pick, window, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        self.screen = Some(Screen {
            view: view.clone(),
            sent: None,
            strikes: Vec::new(),
            theme: String::new(),
            _picks: picks,
        });
        view
    }

    /// A press on a price in the NSH screen: that option goes to the
    /// basket, as a click did in the table it replaced.
    fn pick(&mut self, pick: Pick, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(strike) = self
            .screen
            .as_ref()
            .and_then(|s| s.strikes.get(pick.row).copied())
        else {
            return;
        };
        let kind = match pick.side {
            OptionSide::Call => OptionKind::Call,
            OptionSide::Put => OptionKind::Put,
        };
        self.add_leg(kind, strike, window, cx);
    }

    /// The table look: the NSH screen, sent the chain and the desk's
    /// colours whenever either changes.
    fn table(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> AnyElement {
        let view = self.screen(window, cx);
        let (table, strikes) = screen_table(&self.view, &self.settings);
        let theme = theme_json(&screen_tokens(&self.h.appearance, cx));
        if let Some(screen) = self.screen.as_mut() {
            if screen.theme != theme {
                if let Err(e) = view.update(cx, |v, cx| v.set_theme_json(&theme, cx)) {
                    log::warn!("chain screen theme: {e}");
                }
                screen.theme = theme;
            }
            if screen.sent.as_ref() != Some(&table) {
                match serde_json::to_value(&table) {
                    Ok(data) => {
                        if let Err(e) = view.read(cx).host().send(CHAIN_EVENT, data) {
                            log::warn!("{CHAIN_EVENT}: {e}");
                        }
                    }
                    Err(e) => log::warn!("{CHAIN_EVENT}: {e}"),
                }
                screen.sent = Some(table);
                screen.strikes = strikes;
            }
        }
        div()
            .id("chain-table")
            .flex_1()
            .min_h_0()
            .child(view)
            .into_any_element()
    }

    fn smile(&self, cx: &App) -> AnyElement {
        let look = *self.h.appearance.read(cx);
        let colours = look.chart_colours();
        let (strikes, calls, puts) = chain_view::smile(&self.view);
        let slots = strikes.len().max(2);
        let mut marks = Vec::new();
        if let Some(at) = self.view.forward.and_then(|f| slot_of(&strikes, f)) {
            marks.push(Mark {
                at,
                colour: colours.ink,
                label: format!("{} {}", desk::SYNTHETIC_FUTURE, self.view.forward_text()),
                right: false,
            });
        }
        let every = (strikes.len() / 6).max(1);
        #[allow(clippy::cast_precision_loss)]
        let labels = strikes
            .iter()
            .enumerate()
            .filter(|(i, _)| i % every == 0)
            .map(|(i, s)| (i as f64, en_in::number(decimal(*s), 0)))
            .collect();
        v_flex()
            .flex_1()
            .min_h_0()
            .p_2()
            .gap_1()
            .child(
                h_flex()
                    .gap_3()
                    .text_xs()
                    .child(div().text_color(colours.down).child(desk::CALL_IV))
                    .child(div().text_color(colours.up).child(desk::PUT_IV)),
            )
            .child(
                div().flex_1().min_h_0().child(
                    Plot::new(
                        "chain-smile",
                        Body::Lines(vec![
                            Line::new(calls, colours.down).dots(),
                            Line::new(puts, colours.up).dots(),
                        ]),
                        slots,
                        Rc::new(|v| en_in::percent(decimal(v), 1)),
                        colours,
                    )
                    .x_labels(labels)
                    .upright(marks)
                    .min_span(1.0)
                    .text_scale(look.text_scale()),
                ),
            )
            .into_any_element()
    }

    fn heatmap(&self, cx: &App) -> AnyElement {
        let theme = cx.theme().clone();
        let numbers = numbers_family(cx);
        let heat = chain_view::heatmap(&self.view);
        let header = h_flex()
            .py_1()
            .text_xs()
            .text_color(theme.muted_foreground)
            .border_b_1()
            .border_color(theme.border)
            .child(div().w(px(STRIKE_W)).flex_none().child(glossary::STRIKE))
            .children(HEAT_COLUMNS.iter().map(|(kind, greek)| {
                div()
                    .w(px(COL_W))
                    .flex_none()
                    .px_1()
                    .text_right()
                    .child(format!("{} {}", option_kind(*kind), greek.name()))
            }));
        let mut grid = v_flex().child(header);
        for (row, cells) in self.view.rows.iter().zip(&heat) {
            grid = grid.child(
                h_flex()
                    .text_sm()
                    .font_family(numbers.clone())
                    .child(
                        div()
                            .w(px(STRIKE_W))
                            .flex_none()
                            .when(row.atm, |d| {
                                d.text_color(theme.primary).font_weight(FontWeight::BOLD)
                            })
                            .child(row.strike_text()),
                    )
                    .children(cells.iter().zip(HEAT_COLUMNS).map(|(h, (_, greek))| {
                        div()
                            .w(px(COL_W))
                            .flex_none()
                            .px_1()
                            .py_0p5()
                            .text_right()
                            .when(h.value.is_some(), |d| {
                                #[allow(clippy::cast_possible_truncation)]
                                let alpha = (0.08 + 0.62 * h.shade) as f32;
                                d.bg(theme.primary.opacity(alpha))
                            })
                            .child(
                                h.value
                                    .map_or_else(|| desk::NO_VALUE.to_owned(), |v| greek.text(v)),
                            )
                    })),
            );
        }
        v_flex()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .id("chain-heatmap")
                    .flex_1()
                    .min_h_0()
                    .overflow_scroll()
                    .p_2()
                    .child(grid),
            )
            .child(super::foot_note(desk::HEATMAP_SHADING, cx))
            .into_any_element()
    }
}

impl EventEmitter<PanelEvent> for ChainPanel {}
impl Focusable for ChainPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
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
            title(self.view.expiry)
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
impl ChainPanel {
    fn render_market(
        &mut self,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> impl IntoElement {
        let atm_iv = self.view.atm_iv().map_or_else(
            || desk::NO_IV.to_owned(),
            |v| chain_view::iv_text(Iv::Value(v)),
        );
        let figures = h_flex()
            .flex_none()
            .flex_wrap()
            .gap_x_4()
            .gap_y_1()
            .px_2()
            .py_1()
            .child(super::figure(
                desk::SYNTHETIC_FUTURE,
                self.view.forward_text(),
                None,
                cx,
            ))
            .child(super::figure(desk::ATM_IV, atm_iv, None, cx));
        let body = match self.settings.mode {
            ChainLook::Table => self.table(window, cx),
            ChainLook::Smile => self.smile(cx),
            ChainLook::Heatmap => self.heatmap(cx),
        };
        v_flex()
            .size_full()
            .child(self.controls(cx))
            .child(figures)
            .child(body)
            .when(!self.view.tradable, |d| {
                d.child(super::foot_note(desk::LATER_EXPIRY_NOTE, cx))
            })
            .child(super::foot_note(
                if self.h.market.read(cx).feed.is_some() {
                    desk::CHAIN_DETAIL
                } else {
                    desk::CHAIN_LIVE_DETAIL
                },
                cx,
            ))
    }
}

impl Render for ChainPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        if !self.shown {
            return super::empty_state(desk::NO_MARKET_DATA, desk::NO_MARKET_DATA_DETAIL, cx)
                .into_any_element();
        }
        let practice = self.h.practice.read(cx).in_practice();
        if practice {
            return v_flex()
                .size_full()
                .child(crate::practice_view::banner(
                    flinttrade_view::words::practice::BANNER,
                    cx,
                ))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .child(self.render_market(window, cx)),
                )
                .into_any_element();
        }
        self.render_market(window, cx).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::{Date, Month, Time};

    #[::core::prelude::v1::test]
    fn the_title_names_the_expiry() {
        let expiry = IstDateTime::new(
            Date::from_calendar_date(2026, Month::December, 15).expect("date"),
            Time::from_hms(15, 30, 0).expect("time"),
        );
        assert_eq!(
            title(expiry),
            "Option chain · Expiry 15 Dec 2026, 15:30 IST"
        );
    }

    #[::core::prelude::v1::test]
    fn the_table_mirrors_its_columns_and_shows_greeks_on_request() {
        let plain = columns(false);
        assert_eq!(plain.first(), Some(&Column::Ltp));
        assert!(!plain.iter().any(|c| matches!(c, Column::Greek(_))));
        let greeks = columns(true);
        assert_eq!(greeks.len(), plain.len() + 4);
        let headings: Vec<&str> = greeks.iter().map(|c| heading(*c)).collect();
        assert!(headings.contains(&"Gamma") && headings.contains(&"Intrinsic"));
    }

    #[::core::prelude::v1::test]
    fn the_screen_gets_every_strike_and_figure_the_table_showed() {
        let feed = crate::feed::Feed::test_market(
            5,
            Date::from_calendar_date(2026, Month::December, 14).expect("date"),
        );
        let view = chain_view::build(&feed, feed.expiry, 3);
        let settings = ChainSettings {
            greeks: true,
            ..ChainSettings::default()
        };
        let (table, strikes) = screen_table(&view, &settings);
        let cols = columns(true);
        assert_eq!(table.columns.len(), cols.len());
        assert_eq!(table.columns[table.price_column], heading(Column::Ltp));
        assert_eq!(table.rows.len(), view.rows.len());
        assert_eq!(
            strikes,
            view.rows.iter().map(|r| r.strike).collect::<Vec<_>>()
        );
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
            }
        }
        // The event carries it as JSON.
        let json = serde_json::to_value(&table).expect("to json");
        let back: ChainTable = serde_json::from_value(json).expect("from json");
        assert_eq!(back, table);
    }

    #[::core::prelude::v1::test]
    fn colours_go_to_the_screen_as_css() {
        assert_eq!(css(hsla(0., 0., 1., 1.)), "#ffffff");
        assert_eq!(css(hsla(0., 0., 0., 0.5)), "#00000080");
    }
}
