//! The Overnight risk widget: how far the share on its link colour opened
//! from the close before, night by night, and how many shares keep a bad
//! one within the amount typed ([`flinttrade_desk_core::overnight_gap`]).
//!
//! The past days come from the engine, a quarter of an hour apart at most;
//! the price is the live one where the desk has it, else the last close.
//! Where the share has options, the one-day move they are priced for stands
//! beside its own nights. Nothing here places an order.
//!
//! Its screen is NSH's ([`crate::screen_host`]): a page of blocks
//! ([`page`]).

use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};

use flinttrade_core::{Decimal, codes::Side};
use flinttrade_screens::tracking::{
    Action, Screen, Tone,
    page::{Field, NotedField, Page, Part as Block, Tile},
};
use flinttrade_view::engine::PastCandle;
use flinttrade_view::words::overnight_gap as w;
use flinttrade_view::{en_in, theme::LinkColour, words::desk};
use gpui_kit::component::{
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    menu::PopupMenu,
};
use gpui_kit::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use time::Date;

use super::WidgetHandles;
use super::payoff::Following;
use super::share_box::{ShareBox, share_on_link};
use crate::{
    chain_view,
    engine::{EngineLink, client::PastRead, now_ist},
    instrument::Instrument,
    overnight_gap::{Nights, nights, shares_for},
    page::{Builder, tab},
    screen_host::{self, Mount, OnShow, ScreenPanel},
    share::Share,
    underlying::{Strike, Underlying},
};

/// The name the layout knows this panel by.
pub const NAME: &str = "OvernightRisk";

/// The days read: a little over a year.
const DAYS: i64 = 400;
/// How long they stand before they are read again.
const FRESH: Duration = Duration::from_mins(15);
/// How long until a read that failed is tried again.
const AGAIN: Duration = Duration::from_mins(1);
/// How often the widget looks whether it is time to.
const BEAT: Duration = Duration::from_secs(20);
/// Strikes either side of the money, for the IV there.
const NEAR: usize = 3;

mod press {
    pub const BOUGHT: &str = "bought";
    pub const SOLD: &str = "sold";
    pub const BAD: &str = "by-bad";
    pub const WORST: &str = "by-worst";
    pub const BEAR: &str = "bear";
}

/// Which night the size is worked out for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum By {
    /// The one that one night in twenty passed.
    #[default]
    Bad,
    /// The worst one read.
    Worst,
}

/// What the widget is set to; saved with the layout.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Chosen {
    /// Sold, and not held.
    pub sold: bool,
    /// The night it is sized for.
    pub by: By,
    /// What was typed as the most to lose.
    pub bear: String,
}

impl Default for Chosen {
    fn default() -> Self {
        Self {
            sold: false,
            by: By::Bad,
            bear: "10000".to_owned(),
        }
    }
}

impl Chosen {
    /// The amount typed, when it is one above nothing.
    fn amount(&self) -> Option<Decimal> {
        let text: String = self
            .bear
            .chars()
            .filter(|c| !matches!(c, ',' | '₹' | ' '))
            .collect();
        text.parse().ok().filter(|d: &Decimal| *d > Decimal::ZERO)
    }
}

/// What is known of the share.
#[derive(Clone, Debug, PartialEq)]
pub struct Known {
    /// Its name, else its code.
    pub name: String,
    /// Its past days.
    pub past: Past,
    /// Its live price.
    pub live: Option<Decimal>,
    /// The one-day move its options are priced for, as a part of the price.
    pub expected: Option<Decimal>,
    /// Shares in one lot of its future.
    pub lot: Option<u32>,
}

/// Its past days, as far as they were read.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Past {
    /// They are on their way.
    #[default]
    Reading,
    /// They can't be read now.
    Later,
    /// They can't be read at all.
    Never,
    /// What they say.
    Read(Days),
}

/// What the past days say, worked out once: a live price moves many times
/// a second, and these don't.
#[derive(Clone, Debug, PartialEq)]
pub struct Days {
    /// The nights, for shares held.
    held: Option<Nights>,
    /// And for shares sold.
    sold: Option<Nights>,
    /// The last close, and its day.
    last: Option<(Decimal, Date)>,
}

impl Days {
    /// Reads daily `candles`, oldest first.
    #[must_use]
    pub fn of(candles: &[PastCandle]) -> Self {
        Self {
            held: nights(candles, Side::Buy),
            sold: nights(candles, Side::Sell),
            last: candles.last().map(|last| (last.4, last.0.date())),
        }
    }
}

/// What the widget has to show.
#[derive(Clone, Debug, PartialEq)]
pub enum Sight {
    /// The desk is not signed in to the engine.
    NoEngine,
    /// No share is chosen.
    NoShare,
    /// This share.
    Of(Share, Box<Known>),
}

/// The overnight risk panel.
pub struct OvernightRiskPanel {
    h: WidgetHandles,
    engine: Entity<EngineLink>,
    link: LinkColour,
    chosen: Chosen,
    share: Option<Share>,
    share_box: ShareBox,
    /// The link generation and share `past` was read for.
    read_for: Option<(u64, Share)>,
    past: Past,
    asked: Option<Instant>,
    reading: Option<Task<()>>,
    streamed: BTreeSet<Strike>,
    on_show: OnShow,
    mount: Option<Mount>,
    focus: FocusHandle,
    _beat: Task<()>,
    _subs: Vec<Subscription>,
}

impl OvernightRiskPanel {
    /// A widget restored from `saved`, or a new one on `default_link`.
    pub fn new(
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
        let part = |key: &str| saved.and_then(|saved| saved.get(key)).cloned();
        let mut panel = Self {
            h: h.clone(),
            link: super::saved_link(saved, default_link),
            chosen: part("chosen")
                .and_then(|v| serde_json::from_value(v).ok())
                .unwrap_or_default(),
            share: part("share").and_then(|v| serde_json::from_value(v).ok()),
            share_box: ShareBox::default(),
            read_for: None,
            past: Past::default(),
            asked: None,
            reading: None,
            streamed: BTreeSet::new(),
            on_show: OnShow::default(),
            mount: None,
            focus: cx.focus_handle(),
            _beat: beat,
            _subs: vec![
                cx.observe(&h.links, |this, _, cx| this.follow(cx)),
                cx.observe(&h.appearance, |_, _, cx| cx.notify()),
                cx.observe(&h.market, |this, _, cx| {
                    // Its contracts may have just been named.
                    if this.streamed.is_empty() {
                        this.stream(cx);
                    }
                    cx.notify();
                }),
                cx.observe(&engine, |this, _, cx| this.follow(cx)),
            ],
            engine,
        };
        panel.follow(cx);
        panel
    }

    /// Follows the colour and the engine: a new share, or a new sign-in,
    /// forgets what was read and asks again.
    fn follow(&mut self, cx: &mut Context<'_, Self>) {
        if self.link != LinkColour::Unlinked {
            let links = &self.h.links.read(cx).links;
            self.share = super::company::share_of(links.follow(self.link, Instrument::NIFTY_FUT));
        }
        let now = self
            .engine
            .read(cx)
            .reader()
            .map(|r| r.generation)
            .zip(self.share);
        if now != self.read_for {
            self.read_for = now;
            self.past = Past::Reading;
            self.asked = None;
            self.reading = None;
            self.streamed.clear();
        }
        self.ask(cx);
        cx.notify();
    }

    /// Reads the past days when it is time to, and has the strikes at the
    /// money streamed.
    fn ask(&mut self, cx: &mut Context<'_, Self>) {
        self.stream(cx);
        let stands = if matches!(self.past, Past::Read(_)) {
            FRESH
        } else {
            AGAIN
        };
        if self.reading.is_some() || self.asked.is_some_and(|at| at.elapsed() < stands) {
            return;
        }
        let (Some((generation, share)), Some(reader)) =
            (self.read_for, self.engine.read(cx).reader())
        else {
            return;
        };
        self.asked = Some(Instant::now());
        let job = cx.background_executor().spawn(async move {
            let to = now_ist().date();
            let from = to.saturating_sub(time::Duration::days(DAYS));
            reader
                .client
                .price_history(&reader.session, &share.key(), "1d", from, to)
        });
        self.reading = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.reading = None;
                // What was read before still says as much as it did.
                let had = matches!(this.past, Past::Read(_));
                match result {
                    Ok(PastRead::Read(read)) => this.past = Past::Read(Days::of(&read.candles)),
                    Ok(PastRead::Never) => this.past = Past::Never,
                    Ok(PastRead::Later) if had => {}
                    Ok(PastRead::Later) => this.past = Past::Later,
                    Err(error) => {
                        if !had {
                            this.past = Past::Later;
                        }
                        let engine = this.engine.clone();
                        engine.update(cx, |link, cx| link.read_failed(generation, &error, cx));
                    }
                }
                cx.notify();
            });
        }));
    }

    fn stream(&mut self, cx: &mut Context<'_, Self>) {
        let wanted = self.share.and_then(Underlying::of_share).map(|on| {
            let live = &self.h.market.read(cx).live;
            self.streamed = chain_view::near_money(live, on, None, NEAR, &self.streamed);
            chain_view::wanted(on, None, &self.streamed)
        });
        let id = cx.entity_id().as_u64();
        self.h
            .links
            .update(cx, |l, cx| l.chain_shows(id, wanted, cx));
    }

    /// Changes what is wanted and keeps it with the layout.
    fn choose(&mut self, change: impl FnOnce(&mut Chosen), cx: &mut Context<'_, Self>) {
        change(&mut self.chosen);
        self.h.save.update(cx, |_, cx| cx.notify());
        cx.notify();
    }

    fn set_link(&mut self, link: LinkColour, cx: &mut Context<'_, Self>) {
        if link != self.link {
            self.link = link;
            self.h.save.update(cx, |_, cx| cx.notify());
            self.follow(cx);
        }
    }

    /// Shows the share typed, here and on the widget's colour.
    fn show_share(&mut self, share: Share, cx: &mut Context<'_, Self>) {
        self.share = Some(share);
        share_on_link(&self.h, self.link, share, cx);
        self.h.save.update(cx, |_, cx| cx.notify());
        self.follow(cx);
    }

    fn sight(&self, cx: &App) -> Sight {
        if self.engine.read(cx).reader().is_none() {
            return Sight::NoEngine;
        }
        let Some(share) = self.share else {
            return Sight::NoShare;
        };
        let market = self.h.market.read(cx);
        let instrument = Instrument::Share(share);
        let on = Underlying::of_share(share);
        let chain = on.and_then(|on| market.live.book()?.chain(on));
        let expected = on
            .and_then(|on| chain_view::build_live(&market.live, on, None, NEAR, now_ist()))
            .and_then(|view| view.atm_iv())
            .and_then(|iv| Decimal::try_from(iv * (1.0_f64 / 365.0).sqrt()).ok());
        Sight::Of(
            share,
            Box::new(Known {
                name: market
                    .company(instrument)
                    .map_or_else(|| share.symbol.as_str().to_owned(), |n| n.trim().to_owned()),
                past: self.past.clone(),
                live: market.quote(instrument).map(|q| q.last),
                expected,
                lot: chain.and_then(|chain| chain.future_lot.or(chain.option_lot)),
            }),
        )
    }
}

/// A part of the price as a percentage, `4.1%`, without its sign.
fn percent(part: Decimal) -> String {
    en_in::percent((part * Decimal::ONE_HUNDRED).abs(), 1)
}

/// The widget's page, with the box that asks for a share, if any.
#[must_use]
pub fn page(sight: &Sight, chosen: &Chosen, asked: Option<NotedField>) -> Page {
    let mut b = Builder::widget();
    if let Some(asked) = asked.filter(|_| *sight != Sight::NoEngine) {
        b.pair("share", vec![asked]);
    }
    let (share, known) = match sight {
        Sight::NoEngine => {
            b.empty("nothing", w::NEEDS_ENGINE, w::NEEDS_ENGINE_DETAIL);
            return b.finish();
        }
        Sight::NoShare => {
            b.empty("nothing", w::PICK, w::PICK_DETAIL);
            return b.finish();
        }
        Sight::Of(share, known) => (share, known),
    };
    b.place(share.key());
    b.heading("who", &known.name, Some(share.label()));
    let days = match &known.past {
        Past::Read(days) => days,
        Past::Reading => {
            b.empty("why", w::READING, "");
            return b.finish();
        }
        Past::Later => {
            b.empty("why", w::LATER, w::LATER_DETAIL);
            return b.finish();
        }
        Past::Never => {
            b.empty("why", w::NEVER, w::NEVER_DETAIL);
            return b.finish();
        }
    };
    let nights = if chosen.sold { &days.sold } else { &days.held };
    let (Some(read), Some((close, day))) = (nights, days.last) else {
        b.empty("why", w::TOO_NEW, w::TOO_NEW_DETAIL);
        return b.finish();
    };
    b.controls(
        "how",
        vec![
            tab(press::BOUGHT, w::BOUGHT, !chosen.sold),
            tab(press::SOLD, w::SOLD, chosen.sold),
            tab(press::BAD, w::BY_BAD, chosen.by == By::Bad),
            tab(press::WORST, w::BY_WORST, chosen.by == By::Worst),
        ],
    );
    b.pair(
        "bear",
        vec![NotedField {
            id: press::BEAR.to_owned(),
            field: Field {
                label: Some(w::BEAR.to_owned()),
                value: Some(chosen.bear.clone()),
                numeric: true,
                error: chosen.amount().is_none().then(|| w::BAD_AMOUNT.to_owned()),
                ..Field::default()
            },
            note: None,
        }],
    );
    let price = known.live.unwrap_or(close);
    size(&mut b, chosen, read, price, known.lot);
    tiles(&mut b, read, price, known, day);
    b.quiet(
        "counted",
        w::counted(&en_in::number(Decimal::from(read.count), 0)),
    );
    if !read.odd.is_empty() {
        let days: Vec<String> = read.odd.iter().map(|n| en_in::date(n.day)).collect();
        b.warning("odd", w::odd(&days.join(", ")));
    }
    if chosen.sold {
        b.quiet("sold", w::SOLD_NOTE);
    }
    b.quiet("stop", w::STOP_NOTE);
    b.finish()
}

/// How many shares keep the night chosen within the amount.
fn size(b: &mut Builder, chosen: &Chosen, read: &Nights, price: Decimal, lot: Option<u32>) {
    let Some(amount) = chosen.amount() else {
        return;
    };
    let jump = match chosen.by {
        By::Bad => read.bad,
        By::Worst if chosen.sold => read.worst.jump.max(Decimal::ZERO),
        By::Worst => (-read.worst.jump).max(Decimal::ZERO),
    };
    let Some(shares) = shares_for(amount, price, jump) else {
        b.text(
            "size",
            w::never_that_bad(&en_in::number(Decimal::from(read.count), 0)),
            Tone::Plain,
        );
        return;
    };
    let units = Decimal::from(shares);
    if shares == 0 {
        b.text("size", w::NOT_ONE, Tone::Warn);
        return;
    }
    b.figure(
        "size",
        &en_in::number(units, 0),
        &w::at_most(
            &en_in::rupees(units * price * jump, 0),
            &percent(jump),
            !chosen.sold,
        ),
        Tone::Plain,
    );
    if let Some(lot) = lot.filter(|lot| *lot > 0) {
        let in_lot = en_in::number(Decimal::from(lot), 0);
        let whole = shares / u64::from(lot);
        b.quiet(
            "lots",
            if whole == 0 {
                w::under_a_lot(&in_lot)
            } else {
                w::lots(&en_in::number(Decimal::from(whole), 0), &in_lot)
            },
        );
    }
}

fn tiles(b: &mut Builder, read: &Nights, price: Decimal, known: &Known, last: Date) {
    let tile = |label: &str, value: String, detail: String| Tile {
        label: label.to_owned(),
        value,
        tone: Tone::Plain,
        detail: Some(detail),
    };
    let signed = |jump: Decimal| format!("{}%", en_in::signed(jump * Decimal::ONE_HUNDRED, 1));
    let mut tiles = vec![
        tile(
            w::PRICE,
            en_in::rupees(price, 2),
            if known.live.is_some() {
                w::PRICE_NOW.to_owned()
            } else {
                w::price_of(&en_in::day_month(last))
            },
        ),
        tile(w::USUAL, percent(read.usual), w::EITHER_WAY.to_owned()),
        tile(w::BAD, percent(read.bad), w::OR_WORSE.to_owned()),
        tile(
            w::WORST,
            signed(read.worst.jump),
            en_in::date(read.worst.day),
        ),
    ];
    if let Some(expected) = known.expected {
        tiles.push(tile(
            w::EXPECTED,
            format!("±{}", percent(expected)),
            w::EXPECTED_MEANS.to_owned(),
        ));
    }
    b.add("nights", Block::Tiles { tiles });
}

impl ScreenPanel for OvernightRiskPanel {
    fn on_show(&mut self) -> Option<&mut OnShow> {
        Some(&mut self.on_show)
    }

    fn screen(&self, cx: &App) -> Screen {
        Screen::Page(Box::new(page(
            &self.sight(cx),
            &self.chosen,
            self.share_box.needed(self.link, self.share),
        )))
    }

    fn act(&mut self, action: Action, _: &mut Window, cx: &mut Context<'_, Self>) {
        if let Some(share) = self.share_box.act(&action) {
            self.show_share(share, cx);
        }
        cx.notify();
        match action {
            Action::Press { id } => match id.as_str() {
                press::BOUGHT => self.choose(|c| c.sold = false, cx),
                press::SOLD => self.choose(|c| c.sold = true, cx),
                press::BAD => self.choose(|c| c.by = By::Bad, cx),
                press::WORST => self.choose(|c| c.by = By::Worst, cx),
                _ => {}
            },
            Action::Field { id, text } if id == press::BEAR => {
                self.choose(|c| c.bear = text, cx);
            }
            _ => {}
        }
    }
}

impl EventEmitter<PanelEvent> for OvernightRiskPanel {}
impl Focusable for OvernightRiskPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}
impl BasePanel for OvernightRiskPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        let saved = serde_json::json!({ "chosen": self.chosen, "share": self.share });
        state.info = PanelInfo::panel(super::with_link(saved, self.link));
        state
    }
}
impl Panel for OvernightRiskPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(desk::WIDGET_OVERNIGHT, self.link, &self.h.appearance, cx)
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::WIDGET_OVERNIGHT.into())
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

impl Render for OvernightRiskPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        self.on_show.drawn();
        let mut mount = self.mount.take();
        let shown = screen_host::mounted(
            self,
            &mut mount,
            &self.h.appearance.clone(),
            desk::WIDGET_OVERNIGHT,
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
    use crate::share::Listed;

    fn share() -> Share {
        Share::new(Listed::Nse, "RELIANCE").expect("share")
    }

    /// 101 days that close at 1,000: ten nights open lower, 1% to 10%.
    fn candles() -> Vec<PastCandle> {
        (0..101_i64)
            .map(|n| {
                let day = time::macros::date!(2026 - 01 - 01) + time::Duration::days(n);
                let open = if n > 90 { 1_000 - (n - 90) * 10 } else { 1_000 };
                serde_json::from_value(serde_json::json!([
                    format!("{day}T09:00:00+05:30"),
                    open.to_string(),
                    "1000",
                    "900",
                    "1000",
                    1,
                    0
                ]))
                .expect("candle")
            })
            .collect()
    }

    fn known(past: Past) -> Known {
        Known {
            name: "Reliance Industries".into(),
            past,
            live: None,
            expected: None,
            lot: Some(500),
        }
    }

    fn of(known: Known, chosen: &Chosen) -> Page {
        page(&Sight::Of(share(), Box::new(known)), chosen, None)
    }

    fn part<'a>(page: &'a Page, id: &str) -> Option<&'a Block> {
        page.blocks.iter().find(|b| b.id == id).map(|b| &b.part)
    }

    #[::core::prelude::v1::test]
    fn the_size_keeps_the_night_chosen_within_the_amount() {
        let mut chosen = Chosen {
            bear: "₹50,000".into(),
            ..Chosen::default()
        };
        // One in twenty: 5% of ₹1,000 is ₹50 a share.
        let bad = of(known(Past::Read(Days::of(&candles()))), &chosen);
        let Some(Block::Figure { value, text, .. }) = part(&bad, "size") else {
            panic!("no size");
        };
        assert_eq!(value, "1,000");
        assert_eq!(text, "shares lose about ₹50,000 if it opens 5.0% lower");
        assert!(matches!(part(&bad, "lots"), Some(Block::Text { text, .. })
            if text.contains("2 lots")));
        // The worst: 10%.
        chosen.by = By::Worst;
        let worst = of(known(Past::Read(Days::of(&candles()))), &chosen);
        assert!(
            matches!(part(&worst, "size"), Some(Block::Figure { value, .. }) if value == "500")
        );
        // Sold: it never opened higher, so no size is made up.
        chosen.sold = true;
        let sold = of(known(Past::Read(Days::of(&candles()))), &chosen);
        assert!(matches!(part(&sold, "size"), Some(Block::Text { .. })));
        assert!(part(&sold, "sold").is_some());
    }

    #[::core::prelude::v1::test]
    fn an_amount_that_does_not_read_gives_no_size_and_is_said() {
        for bear in ["", "0", "-5", "ten"] {
            let chosen = Chosen {
                bear: bear.into(),
                ..Chosen::default()
            };
            let page = of(known(Past::Read(Days::of(&candles()))), &chosen);
            assert!(part(&page, "size").is_none());
            let Some(Block::Pair { boxes }) = part(&page, "bear") else {
                panic!("no box");
            };
            assert_eq!(boxes[0].field.error.as_deref(), Some(w::BAD_AMOUNT));
        }
    }

    #[::core::prelude::v1::test]
    fn what_is_missing_is_said() {
        let chosen = Chosen::default();
        for (past, words) in [
            (Past::Reading, w::READING),
            (Past::Later, w::LATER),
            (Past::Never, w::NEVER),
            (Past::Read(Days::of(&[])), w::TOO_NEW),
        ] {
            let page = of(known(past), &chosen);
            assert!(matches!(part(&page, "why"),
                Some(Block::Empty { heading, .. }) if heading == words));
        }
        for (sight, words) in [
            (Sight::NoEngine, w::NEEDS_ENGINE),
            (Sight::NoShare, w::PICK),
        ] {
            assert!(matches!(part(&page(&sight, &chosen, None), "nothing"),
                Some(Block::Empty { heading, .. }) if heading == words));
        }
    }

    #[::core::prelude::v1::test]
    fn an_old_price_is_named_and_a_live_one_used() {
        let price = |known| {
            let page = of(known, &Chosen::default());
            let Some(Block::Tiles { tiles }) = part(&page, "nights") else {
                panic!("no tiles");
            };
            (tiles[0].value.clone(), tiles[0].detail.clone(), tiles.len())
        };
        let (value, detail, count) = price(known(Past::Read(Days::of(&candles()))));
        assert_eq!((value.as_str(), count), ("₹1,000.00", 4));
        assert!(detail.is_some_and(|d| d.starts_with("close of")));
        let live = Known {
            live: Some(Decimal::from(1_100)),
            expected: Some(Decimal::new(19, 3)),
            ..known(Past::Read(Days::of(&candles())))
        };
        let (value, detail, count) = price(live);
        assert_eq!((value.as_str(), count), ("₹1,100.00", 5));
        assert_eq!(detail.as_deref(), Some(w::PRICE_NOW));
    }
}
