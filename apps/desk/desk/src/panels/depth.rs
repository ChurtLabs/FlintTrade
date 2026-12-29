//! The depth widget: the five-level book of the instrument on its
//! link colour, bids beside asks with their quantities and orders, the
//! total quantity each side, the spread and the day's open, high, low and
//! previous close.
//!
//! Like the chart, a depth widget on a link colour shows what that colour
//! follows, and one that is not linked keeps its own pick. Nothing here
//! places an order.
//!
//! In Practice with Upstox connected it reads the live prices: the five
//! levels Upstox sends in full mode ([`depth_view::build_live`]). It tells
//! the live prices what it shows ([`LinkBus::depth_shows`]), so the stream
//! carries that instrument's five levels and no other's. With no prices it
//! shows its empty state; once the market closes it keeps the last book.
//! In the tests the book is the test market's ([`crate::depth`]). Its
//! screen is NSH's ([`crate::screen_host`]): a tick changes each level in
//! place.

use flinttrade_core::codes::OptionKind;
use flinttrade_screens::tracking::{
    Action, Choice, Choices, Figure, Group, Screen, Tone,
    depth::{Depth, Level},
};
use flinttrade_view::{
    theme::LinkColour,
    words::{self, desk, glossary},
};
use gpui_kit::component::{
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    menu::PopupMenu,
};
use gpui_kit::*;
use serde_json::Value;

use super::SaveRequest;
use crate::{
    depth_view::{self, DepthView},
    feed::OptionCandles,
    instrument::{Instrument, LinkBus},
    look::Appearance,
    market::Market,
    screen_host::{self, Mount, ScreenPanel},
};

/// The name the layout knows this panel by.
pub const NAME: &str = "Depth";

/// The depth panel.
pub struct DepthPanel {
    market: Entity<Market>,
    links: Entity<LinkBus>,
    appearance: Entity<Appearance>,
    save: Entity<SaveRequest>,
    link: LinkColour,
    /// The widget's own pick, kept for when it is not linked.
    own: Instrument,
    cache: OptionCandles,
    /// What the widget shows; none while the market has no prices.
    view: Option<DepthView>,
    mount: Option<Mount>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl DepthPanel {
    /// A depth widget restored from `saved`, or a new one on `default_link`.
    pub fn new(
        market: Entity<Market>,
        appearance: Entity<Appearance>,
        links: Entity<LinkBus>,
        save: Entity<SaveRequest>,
        saved: Option<&Value>,
        default_link: LinkColour,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let link = super::saved_link(saved, default_link);
        let own = super::chart::saved_instrument(saved);
        let on_tick = cx.observe(&market, |this, _, cx| this.refresh(cx));
        let on_links = cx.observe(&links, |this, _, cx| this.refresh(cx));
        let on_look = cx.observe(&appearance, |_, _, cx| cx.notify());
        // The live prices stop streaming this widget's five levels once it
        // closes.
        let id = cx.entity_id().as_u64();
        let bus = links.downgrade();
        cx.on_release(move |_, cx| {
            let _ = bus.update(cx, |l, cx| l.depth_shows(id, None, cx));
        })
        .detach();
        let mut this = Self {
            market,
            links,
            appearance,
            save,
            link,
            own,
            cache: OptionCandles::default(),
            view: None,
            mount: None,
            focus: cx.focus_handle(),
            _subs: vec![on_tick, on_links, on_look],
        };
        this.refresh(cx);
        this
    }

    /// What the widget shows now.
    fn shown(&self, cx: &App) -> Instrument {
        self.links.read(cx).links.follow(self.link, self.own)
    }

    fn refresh(&mut self, cx: &mut Context<'_, Self>) {
        let shown = self.shown(cx);
        let id = cx.entity_id().as_u64();
        self.links
            .update(cx, |l, cx| l.depth_shows(id, Some(shown), cx));
        let market = self.market.read(cx);
        let view = match market.feed.as_ref() {
            Some(feed) if !feed.has(shown) => None,
            Some(feed) => {
                let series = feed.series_for(shown, &mut self.cache);
                Some(depth_view::build(feed, shown, &series))
            }
            None => depth_view::build_live(&market.live, shown, crate::top_bar::now()),
        };
        if view != self.view {
            self.view = view;
            cx.notify();
        }
    }

    /// Shows `instrument`, on this widget's colour.
    fn pick(&mut self, instrument: Instrument, cx: &mut Context<'_, Self>) {
        self.own = instrument;
        let link = self.link;
        self.links.update(cx, |l, cx| l.set(link, instrument, cx));
        self.refresh(cx);
        self.save.update(cx, |_, cx| cx.notify());
    }

    fn set_link(&mut self, link: LinkColour, cx: &mut Context<'_, Self>) {
        if link == self.link {
            return;
        }
        // Leaving a colour keeps what it showed as the widget's own.
        self.own = self.shown(cx);
        self.link = link;
        self.refresh(cx);
        self.save.update(cx, |_, cx| cx.notify());
    }
}

/// The instruments a widget showing `shown` offers: the future of what it
/// is written on, and the call and put at the money when `market` has them.
/// A share comes first, before its own; one with no futures or options now,
/// before NIFTY's.
#[must_use]
pub fn choices(market: &Market, shown: Instrument) -> Vec<(Instrument, String)> {
    let share = shown.as_share().map(|share| (shown, share.label()));
    let underlying = shown
        .underlying()
        .filter(|&on| share.is_none() || market.has_chain(on))
        .unwrap_or_default();
    let mut out: Vec<(Instrument, String)> = share.into_iter().collect();
    out.push((
        Instrument::future(underlying),
        Instrument::future(underlying).short(),
    ));
    if let Some(atm) = market.atm_strike(underlying) {
        for kind in [OptionKind::Call, OptionKind::Put] {
            out.push((
                Instrument::option(underlying, kind, atm),
                format!("{} {}", desk::ATM, words::option_kind(kind)),
            ));
        }
    }
    out
}

/// The depth widget's screen: `v`, showing `shown`, with `offered` the
/// instruments on offer.
#[must_use]
pub fn screen(v: &DepthView, shown: Instrument, offered: &[(Instrument, String)]) -> Depth {
    let tone = match v.up {
        Some(true) => Tone::Up,
        Some(false) => Tone::Down,
        None => Tone::Plain,
    };
    Depth {
        picker_label: desk::INSTRUMENT.to_owned(),
        picker: Some(Choices {
            group: Group::Instrument,
            choices: offered
                .iter()
                .map(|(i, label)| Choice {
                    label: label.clone(),
                    chosen: *i == shown,
                })
                .collect(),
        }),
        name: v.name.clone(),
        ltp: v.ltp.clone(),
        change: v.change.clone(),
        change_tone: tone,
        day: vec![
            Figure::new(desk::OPEN, v.open.clone()),
            Figure::new(desk::PREV_CLOSE, v.prev_close.clone()),
            Figure::new(desk::DAYS_LOW, v.low.clone()),
            Figure::new(desk::DAYS_HIGH, v.high.clone()),
        ],
        in_day: v.in_day,
        note: (!v.has_book()).then(|| desk::NO_BOOK.to_owned()),
        orders: v.counts_orders(),
        columns: [
            desk::ORDERS,
            glossary::QUANTITY,
            desk::BID,
            desk::ASK,
            glossary::QUANTITY,
            desk::ORDERS,
        ]
        .map(str::to_owned)
        .to_vec(),
        rows: v
            .rows
            .iter()
            .map(|r| Level {
                bid_orders: r.bid_orders.clone(),
                bid_quantity: r.bid_quantity.clone(),
                bid: r.bid.clone(),
                ask: r.ask.clone(),
                ask_quantity: r.ask_quantity.clone(),
                ask_orders: r.ask_orders.clone(),
                bid_fill: r.bid_fill,
                ask_fill: r.ask_fill,
            })
            .collect(),
        totals: vec![
            Figure::new(desk::TOTAL_BID, v.total_bid.clone()).toned(Tone::Up),
            Figure::new(desk::SPREAD, v.spread.clone()),
            Figure::new(desk::TOTAL_ASK, v.total_ask.clone()).toned(Tone::Down),
        ]
        .into_iter()
        // The live stream sends no totals for the whole book.
        .filter(|f| f.value != desk::NOT_AVAILABLE)
        .collect(),
        bid_share: v.bid_share,
        shares: v.shares.clone(),
    }
}

impl ScreenPanel for DepthPanel {
    fn screen(&self, cx: &App) -> Screen {
        let Some(v) = self.view.as_ref() else {
            return super::payoff::no_market_data();
        };
        let offered = choices(self.market.read(cx), self.shown(cx));
        Screen::Depth(Box::new(screen(v, self.shown(cx), &offered)))
    }

    fn act(&mut self, action: Action, _: &mut Window, cx: &mut Context<'_, Self>) {
        if let Action::Choose {
            group: Group::Instrument,
            index,
        } = action
        {
            let offered = choices(self.market.read(cx), self.shown(cx));
            if let Some((instrument, _)) = offered.get(index) {
                self.pick(*instrument, cx);
            }
        }
    }
}

impl EventEmitter<PanelEvent> for DepthPanel {}
impl Focusable for DepthPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}
impl BasePanel for DepthPanel {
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
impl Panel for DepthPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(
            format!("{} · {}", desk::WIDGET_DEPTH, self.shown(cx).short()),
            self.link,
            &self.appearance,
            cx,
        )
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::WIDGET_DEPTH.into())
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

impl Render for DepthPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let mut mount = self.mount.take();
        let appearance = self.appearance.clone();
        let shown = screen_host::mounted(
            self,
            &mut mount,
            &appearance,
            desk::WIDGET_DEPTH,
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
    use crate::feed::Feed;

    #[::core::prelude::v1::test]
    fn the_screen_shows_five_levels_the_day_and_the_choices() {
        let feed = Feed::test_market(
            5,
            time::Date::from_calendar_date(2026, time::Month::December, 14).expect("date"),
        );
        let mut cache = OptionCandles::default();
        let series = feed.series_for(Instrument::NIFTY_FUT, &mut cache);
        let v = depth_view::build(&feed, Instrument::NIFTY_FUT, &series);
        let market = Market {
            feed: Some(feed),
            ..Market::empty()
        };
        let offered = choices(&market, Instrument::NIFTY_FUT);
        let shown = screen(&v, Instrument::NIFTY_FUT, &offered);
        assert_eq!(shown.rows.len(), 5);
        assert_eq!(shown.rows[0].bid, v.rows[0].bid);
        assert_eq!(shown.columns.len(), 6);
        assert_eq!(
            shown
                .day
                .iter()
                .map(|f| f.value.as_str())
                .collect::<Vec<_>>(),
            [&v.open, &v.prev_close, &v.low, &v.high].map(String::as_str)
        );
        let picker = shown.picker.expect("the choices");
        assert_eq!(picker.choices.len(), 3);
        assert!(picker.choices[0].chosen);
        assert_eq!(picker.choices[1].label, format!("{} CE", desk::ATM));
        // Without a money strike only the future is offered.
        assert_eq!(choices(&Market::empty(), Instrument::NIFTY_FUT).len(), 1);
        // A share comes first; with no contracts of its own, before NIFTY's.
        let amber = Instrument::test_share(0);
        let offered: Vec<Instrument> = choices(&market, amber).iter().map(|(i, _)| *i).collect();
        assert_eq!(offered[..2], [amber, Instrument::NIFTY_FUT]);
        // Another index's future, before its strikes are known.
        let bank =
            Instrument::future(crate::underlying::Underlying::new("BANKNIFTY").expect("index"));
        assert_eq!(choices(&market, bank), [(bank, "BANKNIFTY FUT".to_owned())]);
        assert_eq!(shown.totals[0].tone, Tone::Up);
        assert_eq!(shown.totals[2].tone, Tone::Down);
    }
}
