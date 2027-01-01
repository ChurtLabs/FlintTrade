//! The Company widget: the share on its link colour, read once a share is
//! there. Its results by quarter or year, what NSE told of its company in
//! the last month (dividends, splits, bonuses, board meetings), how much of
//! its trading was delivered, how far it moved on its results days beside
//! what its options price in now, who owns it by quarter, and over them its price band, its price step
//! and the surveillance it is under.
//!
//! The engine reads each from NSE's daily files or Upstox. A first read of
//! the files can take most of a minute, so the widget asks for one slow
//! thing and one quick thing at a time and keeps what it read while the
//! share stays. An index has no company, and a figure that was not given is
//! said so. Nothing here places an order.
//!
//! Its screen is NSH's ([`crate::screen_host`]): a page of blocks
//! ([`page`]) worked out from what was read
//! ([`flinttrade_view::company`]).

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::Arc,
    time::{Duration, Instant},
};

use flinttrade_core::Decimal;
use flinttrade_screens::tracking::{
    Action, Screen, Tone,
    board::{Cell, Table},
    page::{BarRow, Look, NotedField, Page, Part as Block, Tile},
};
use flinttrade_view::company::{
    CompanyEvent, CompanyEvents, CompanyResults, DeliveryDays, Every, Owners, crore, day, grown,
    missing_line,
};
use flinttrade_view::engine::{PastCandle, PriceShare};
use flinttrade_view::words::company as w;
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
    engine::{
        EngineLink, Reader,
        client::{BrokerRead, CompanyRead, LinkError, PastRead},
        now_ist,
    },
    instrument::Instrument,
    page::{Builder, button, column, figure, note, noted, tab},
    results_moves::{self, Move, SEASONS, Stretch},
    screen_host::{self, Mount, ScreenPanel},
    share::{Listed, Share},
    underlying::{Strike, Underlying},
};

/// The name the layout knows this panel by.
pub const NAME: &str = "Company";

/// The days asked for, today included: the most the engine reads at once.
const DAYS: i64 = 31;

/// How long an answer is shown before it is asked for again.
const FRESH: Duration = Duration::from_mins(15);

/// The most periods drawn as bars.
const BARS: usize = 8;

/// The days of closes read for the moves: past the oldest results looked at.
const CLOSES: i64 = 500;

/// Strikes either side of the money, for the call and the put there.
const NEAR: usize = 3;

mod press {
    pub const RESULTS: &str = "tab-results";
    pub const EVENTS: &str = "tab-events";
    pub const DELIVERY: &str = "tab-delivery";
    pub const MOVES: &str = "tab-moves";
    pub const OWNERS: &str = "tab-owners";
    pub const QUARTERS: &str = "quarters";
    pub const YEARS: &str = "years";
    pub const AGAIN: &str = "again";
}

/// What the widget shows of the company.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tab {
    /// Its results.
    #[default]
    Results,
    /// What NSE told of it.
    Events,
    /// How much was delivered.
    Delivery,
    /// How far it moves when results come.
    Moves,
    /// Who owns it.
    Owners,
}

/// One thing the engine is asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Ask {
    /// The share itself.
    Listed,
    Results(Every),
    Events,
    Delivery,
    Owners,
    /// Its closes.
    Closes,
    /// The events of one of [`Known::stretches`].
    Sent(usize),
}

impl Ask {
    /// Whether the engine may have to download files for it.
    const fn slow(self) -> bool {
        matches!(self, Self::Events | Self::Delivery | Self::Sent(_))
    }
}

/// What came of a read.
pub type Told<T> = Option<CompanyRead<T>>;

/// What was read of one share; `None` for what was not read yet.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Known {
    /// The share as its exchange lists it.
    pub listed: Option<PriceShare>,
    /// Its results by quarter.
    pub quarters: Told<CompanyResults>,
    /// Its results by year.
    pub years: Told<CompanyResults>,
    /// Its company's events.
    pub events: Told<CompanyEvents>,
    /// Its delivery.
    pub delivery: Told<DeliveryDays>,
    /// Who owns it.
    pub owners: Told<Owners>,
    /// Its daily candles.
    pub closes: Told<Vec<PastCandle>>,
    /// The days its past results came in.
    pub stretches: Vec<Stretch>,
    /// What each of them said, by its place; `None` when it can't be read.
    pub sent: BTreeMap<usize, Option<Sent>>,
    /// How far it moved on them, the newest first.
    pub moves: Vec<Move>,
}

/// What one stretch of days said.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sent {
    /// The day results came, if one did.
    pub on: Option<Date>,
    /// Every day's file was read.
    pub whole: bool,
}

/// What its options price in now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Priced {
    /// It has none.
    NoOptions,
    /// They are not priced, or not read yet.
    Waiting,
    /// None ends after the results.
    NoExpiry,
    /// This much, as a part of its price, by this day.
    By(Decimal, Date),
}

/// An answer on its way into [`Known`].
enum Answer {
    Listed(Option<PriceShare>),
    Results(Every, CompanyRead<CompanyResults>),
    Events(CompanyRead<CompanyEvents>),
    Delivery(CompanyRead<DeliveryDays>),
    Owners(CompanyRead<Owners>),
    Closes(CompanyRead<Vec<PastCandle>>),
    Sent(usize, Option<Sent>),
}

impl Known {
    /// Nothing read yet, on `today`.
    fn on(today: Date) -> Self {
        Self {
            stretches: results_moves::stretches(today),
            ..Self::default()
        }
    }

    /// The day the next results are planned for.
    fn next_results(&self, today: Date) -> Option<Date> {
        let Some(CompanyRead::Read(events)) = &self.events else {
            return None;
        };
        let around = events.around(today);
        let mut coming = around.coming.iter();
        coming.find(|event| event.for_results)?.on()
    }

    /// The days its results came, a quarter each, the newest first.
    fn results_days(&self) -> Vec<Date> {
        let mut by_quarter = BTreeMap::new();
        for (at, stretch) in self.stretches.iter().enumerate() {
            if let Some(Some(Sent { on: Some(day), .. })) = self.sent.get(&at) {
                let first = by_quarter.entry(stretch.quarter).or_insert(*day);
                *first = (*first).min(*day);
            }
        }
        by_quarter.into_values().rev().take(SEASONS).collect()
    }

    /// The next stretch to read: none once enough quarters have their day.
    /// The rest of a quarter whose day is known is left out.
    fn next_stretch(&self) -> Option<usize> {
        if self.results_days().len() >= SEASONS {
            return None;
        }
        let known = |quarter: Date| {
            self.sent.iter().any(|(at, sent)| {
                sent.is_some_and(|sent| sent.on.is_some())
                    && self
                        .stretches
                        .get(*at)
                        .is_some_and(|s| s.quarter == quarter)
            })
        };
        (0..self.stretches.len())
            .find(|at| !self.sent.contains_key(at) && !known(self.stretches[*at].quarter))
    }

    /// Works the moves out again from what was read.
    fn work_out(&mut self) {
        let Some(CompanyRead::Read(candles)) = &self.closes else {
            return;
        };
        self.moves = self
            .results_days()
            .into_iter()
            .filter_map(|day| results_moves::around(candles, day))
            .collect();
    }

    fn take(&mut self, answer: Answer) {
        match answer {
            Answer::Listed(listed) => self.listed = listed,
            Answer::Results(Every::Quarter, read) => self.quarters = Some(read),
            Answer::Results(Every::Year, read) => self.years = Some(read),
            Answer::Events(read) => self.events = Some(read),
            Answer::Delivery(read) => self.delivery = Some(read),
            Answer::Owners(read) => self.owners = Some(read),
            Answer::Closes(read) => {
                self.closes = Some(read);
                self.work_out();
            }
            Answer::Sent(at, sent) => {
                self.sent.insert(at, sent);
                self.work_out();
            }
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
    /// This share, as far as it was read.
    Of(Share, Arc<Known>, Priced),
}

/// The company panel.
pub struct CompanyPanel {
    h: WidgetHandles,
    engine: Entity<EngineLink>,
    link: LinkColour,
    tab: Tab,
    every: Every,
    /// What it shows; kept when it is unlinked.
    share: Option<Share>,
    share_box: ShareBox,
    /// The link generation and the share `known` was read for.
    read_for: Option<(u64, Share)>,
    known: Arc<Known>,
    /// The day `known` was begun on.
    begun: Date,
    /// The strikes streamed for [`Tab::Moves`].
    streamed: BTreeSet<Strike>,
    /// When each was last asked for.
    asked: HashMap<Ask, Instant>,
    /// The quick read and the slow one on their way. They are kept until
    /// they end, whatever share is chosen since, so that passing through a
    /// list of shares never piles up reads.
    quick: Option<Task<()>>,
    slow: Option<Task<()>>,
    mount: Option<Mount>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

fn read(
    reader: &Reader,
    share: Share,
    ask: Ask,
    stretch: Option<Stretch>,
) -> Result<Answer, LinkError> {
    let (client, session) = (&reader.client, &reader.session);
    let symbol = share.symbol.as_str();
    let id = format!("{}:{symbol}", share.exchange.code());
    let to = now_ist().date();
    let from = to.saturating_sub(time::Duration::days(DAYS - 1));
    Ok(match ask {
        Ask::Listed => Answer::Listed(match client.price_shares(session, &[id])? {
            BrokerRead::Read(found) => found.shares.into_iter().next(),
            BrokerRead::NotAllowed | BrokerRead::Unavailable => None,
        }),
        Ask::Results(every) => Answer::Results(every, client.price_results(session, &id, every)?),
        Ask::Events => Answer::Events(client.price_events(session, symbol, from, to)?),
        Ask::Delivery => Answer::Delivery(client.price_delivery(session, symbol, from, to)?),
        Ask::Owners => Answer::Owners(client.price_holders(session, &id)?),
        Ask::Closes => {
            let from = to.saturating_sub(time::Duration::days(CLOSES));
            let read = client.price_history(session, &share.key(), "1d", from, to)?;
            Answer::Closes(match read {
                PastRead::Read(history) => CompanyRead::Read(history.candles),
                PastRead::Later => CompanyRead::Later,
                PastRead::Never => CompanyRead::Never,
            })
        }
        Ask::Sent(at) => {
            let read = match stretch {
                Some(days) => client.price_events(session, symbol, days.from, days.to)?,
                None => CompanyRead::Never,
            };
            Answer::Sent(
                at,
                match read {
                    CompanyRead::Read(told) => Some(Sent {
                        on: results_moves::day_sent(&told),
                        // Today's file comes in the evening.
                        whole: told
                            .missing
                            .iter()
                            .all(|missing| day(missing).is_some_and(|day| day >= to)),
                    }),
                    _ => None,
                },
            )
        }
    })
}

/// The share an instrument shows the company of: itself, or the one its
/// contract is written on.
#[must_use]
pub fn share_of(instrument: Instrument) -> Option<Share> {
    instrument
        .as_share()
        .or_else(|| instrument.written_on()?.share())
}

fn saved_as<T: for<'a> Deserialize<'a>>(saved: Option<&Value>, key: &str) -> Option<T> {
    serde_json::from_value(saved?.get(key)?.clone()).ok()
}

impl CompanyPanel {
    /// A company widget restored from `saved`, or a new one on
    /// `default_link`.
    pub fn new(
        h: &WidgetHandles,
        saved: Option<&Value>,
        default_link: LinkColour,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let engine = h.practice.read(cx).engine().clone();
        Following::until_closed(h, cx);
        let mut panel = Self {
            h: h.clone(),
            link: super::saved_link(saved, default_link),
            tab: saved_as(saved, "tab").unwrap_or_default(),
            every: Every::default(),
            share: saved_as(saved, "share"),
            share_box: ShareBox::default(),
            read_for: None,
            known: Arc::default(),
            begun: Date::MIN,
            streamed: BTreeSet::new(),
            asked: HashMap::new(),
            quick: None,
            slow: None,
            mount: None,
            focus: cx.focus_handle(),
            _subs: vec![
                cx.observe(&h.links, |this, _, cx| this.follow(cx)),
                cx.observe(&h.appearance, |_, _, cx| cx.notify()),
                cx.observe(&h.market, |this, _, cx| {
                    // Only this tab shows a live price.
                    if this.tab == Tab::Moves {
                        // Its contracts may have just been named.
                        if this.streamed.is_empty() {
                            this.stream(cx);
                        }
                        cx.notify();
                    }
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
            self.share = share_of(links.follow(self.link, Instrument::NIFTY_FUT));
        }
        let now = self
            .engine
            .read(cx)
            .reader()
            .map(|r| r.generation)
            .zip(self.share);
        let today = now_ist().date();
        if now != self.read_for || today != self.begun {
            self.read_for = now;
            self.begun = today;
            self.known = Arc::new(Known::on(today));
            self.asked.clear();
            self.streamed.clear();
        }
        self.stream(cx);
        self.ask(cx);
        cx.notify();
    }

    /// The options that say what is priced in: the share, and the expiry as
    /// the market names it, `None` for the nearest.
    fn options(&self, cx: &App) -> Result<(Underlying, Option<Date>, Date), Priced> {
        let on = self
            .share
            .and_then(Underlying::of_share)
            .ok_or(Priced::NoOptions)?;
        let live = &self.h.market.read(cx).live;
        let chain = live
            .book()
            .and_then(|book| book.chain(on))
            .ok_or(Priced::Waiting)?;
        let expiries = chain.expiries();
        if expiries.is_empty() {
            return Err(Priced::Waiting);
        }
        let results = self.known.next_results(self.begun);
        let expiry = results_moves::expiry_after(&expiries, results).ok_or(Priced::NoExpiry)?;
        Ok((on, chain.named(expiry), expiry))
    }

    /// Has the strikes at the money streamed while the moves are shown.
    fn stream(&mut self, cx: &mut Context<'_, Self>) {
        let on = self.share.and_then(Underlying::of_share);
        let wanted = on.filter(|_| self.tab == Tab::Moves).map(|on| {
            // Before its contracts are named, asking has them read.
            let expiry = self.options(cx).ok().and_then(|(_, named, _)| named);
            let live = &self.h.market.read(cx).live;
            self.streamed = chain_view::near_money(live, on, expiry, NEAR, &self.streamed);
            chain_view::wanted(on, expiry, &self.streamed)
        });
        let id = cx.entity_id().as_u64();
        self.h
            .links
            .update(cx, |l, cx| l.chain_shows(id, wanted, cx));
    }

    fn priced(&self, cx: &App) -> Priced {
        let (on, named, expiry) = match self.options(cx) {
            Ok(found) => found,
            Err(why) => return why,
        };
        let live = &self.h.market.read(cx).live;
        let spot = on
            .share()
            .and_then(|share| live.live_quote(Instrument::Share(share)))
            .or_else(|| live.live_quote(Instrument::future(on)));
        chain_view::build_live(live, on, named, NEAR, now_ist())
            .zip(spot)
            .and_then(|(view, spot)| results_moves::priced(&view, spot.last))
            .map_or(Priced::Waiting, |part| Priced::By(part, expiry))
    }

    /// What the page needs that was not asked for lately, first things
    /// first.
    fn wanted(&self, slow: bool) -> Option<Ask> {
        let (_, share) = self.read_for?;
        let shown = match self.tab {
            Tab::Results => vec![Ask::Results(self.every)],
            Tab::Events => vec![Ask::Events],
            Tab::Delivery => vec![Ask::Delivery],
            Tab::Owners => vec![Ask::Owners],
            Tab::Moves => {
                let mut asks = vec![Ask::Closes, Ask::Events];
                asks.extend(self.known.next_stretch().map(Ask::Sent));
                asks
            }
        };
        std::iter::once(Ask::Listed)
            .chain(shown)
            .filter(|ask| ask.slow() == slow)
            .filter(|ask| !ask.slow() || share.exchange == Listed::Nse)
            .find(|ask| self.asked.get(ask).is_none_or(|at| at.elapsed() >= FRESH))
    }

    /// Asks for what is wanted, one quick and one slow thing at a time.
    fn ask(&mut self, cx: &mut Context<'_, Self>) {
        for slow in [false, true] {
            let busy = if slow { &self.slow } else { &self.quick };
            if busy.is_some() {
                continue;
            }
            let (Some(ask), Some((generation, share)), Some(reader)) = (
                self.wanted(slow),
                self.read_for,
                self.engine.read(cx).reader(),
            ) else {
                continue;
            };
            self.asked.insert(ask, Instant::now());
            let stretch = match ask {
                Ask::Sent(at) => self.known.stretches.get(at).copied(),
                _ => None,
            };
            let job = cx
                .background_executor()
                .spawn(async move { read(&reader, share, ask, stretch) });
            let task = cx.spawn(async move |this, cx| {
                let result = job.await;
                let _ = this.update(cx, |this, cx| {
                    if slow {
                        this.slow = None;
                    } else {
                        this.quick = None;
                    }
                    if this.read_for == Some((generation, share)) {
                        match result {
                            Ok(answer) => {
                                Arc::make_mut(&mut this.known).take(answer);
                                if ask == Ask::Events {
                                    // The results day chooses the expiry.
                                    this.streamed.clear();
                                    this.stream(cx);
                                }
                            }
                            Err(error) => {
                                this.failed(ask);
                                let engine = this.engine.clone();
                                engine.update(cx, |link, cx| {
                                    link.read_failed(generation, &error, cx);
                                });
                            }
                        }
                    }
                    this.ask(cx);
                    cx.notify();
                });
            });
            if slow {
                self.slow = Some(task);
            } else {
                self.quick = Some(task);
            }
        }
    }

    /// An answer that never came: the page offers to try again.
    fn failed(&mut self, ask: Ask) {
        Arc::make_mut(&mut self.known).take(match ask {
            Ask::Listed => return,
            Ask::Results(every) => Answer::Results(every, CompanyRead::Later),
            Ask::Events => Answer::Events(CompanyRead::Later),
            Ask::Delivery => Answer::Delivery(CompanyRead::Later),
            Ask::Owners => Answer::Owners(CompanyRead::Later),
            Ask::Closes => Answer::Closes(CompanyRead::Later),
            Ask::Sent(at) => Answer::Sent(at, None),
        });
    }

    /// Forgets what the tab shows and asks for it again.
    fn again(&mut self, cx: &mut Context<'_, Self>) {
        if self.known.listed.is_none() {
            self.asked.remove(&Ask::Listed);
        }
        let known = Arc::make_mut(&mut self.known);
        match self.tab {
            Tab::Results => {
                self.asked.remove(&Ask::Results(self.every));
                match self.every {
                    Every::Quarter => known.quarters = None,
                    Every::Year => known.years = None,
                }
            }
            Tab::Events => {
                self.asked.remove(&Ask::Events);
                known.events = None;
            }
            Tab::Delivery => {
                self.asked.remove(&Ask::Delivery);
                known.delivery = None;
            }
            Tab::Owners => {
                self.asked.remove(&Ask::Owners);
                known.owners = None;
            }
            Tab::Moves => {
                self.asked.remove(&Ask::Closes);
                known.closes = None;
                self.asked.retain(|ask, _| !matches!(ask, Ask::Sent(_)));
                known
                    .sent
                    .retain(|_, sent| sent.is_some_and(|sent| sent.whole));
            }
        }
        self.ask(cx);
        cx.notify();
    }

    fn show(&mut self, tab: Tab, cx: &mut Context<'_, Self>) {
        self.tab = tab;
        self.stream(cx);
        self.h.save.update(cx, |_, cx| cx.notify());
        self.ask(cx);
        cx.notify();
    }

    fn by(&mut self, every: Every, cx: &mut Context<'_, Self>) {
        self.every = every;
        self.ask(cx);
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
        self.share.map_or(Sight::NoShare, |share| {
            // Only one tab shows what is priced in, and it costs a chain.
            let priced = if self.tab == Tab::Moves {
                self.priced(cx)
            } else {
                Priced::Waiting
            };
            Sight::Of(share, Arc::clone(&self.known), priced)
        })
    }
}

fn sign(value: Option<Decimal>) -> Tone {
    match value {
        Some(v) if v > Decimal::ZERO => Tone::Up,
        Some(v) if v < Decimal::ZERO => Tone::Down,
        Some(_) => Tone::Plain,
        None => Tone::Muted,
    }
}

/// The widget's page on `today`, with the box that asks for a share, if any.
#[must_use]
pub fn page(
    sight: &Sight,
    shown: Tab,
    every: Every,
    today: Date,
    asked: Option<NotedField>,
) -> Page {
    let mut b = Builder::widget();
    if let Some(asked) = asked.filter(|_| *sight != Sight::NoEngine) {
        b.pair("share", vec![asked]);
    }
    let (share, known, priced) = match sight {
        Sight::NoEngine => {
            b.empty("nothing", w::NEEDS_ENGINE, w::NEEDS_ENGINE_DETAIL);
            return b.finish();
        }
        Sight::NoShare => {
            b.empty("nothing", w::PICK, w::PICK_DETAIL);
            return b.finish();
        }
        Sight::Of(share, known, priced) => (share, known, priced),
    };
    b.place(format!(
        "{} {} {shown:?}",
        share.exchange.code(),
        share.symbol.as_str()
    ));
    who(&mut b, *share, known);
    b.controls(
        "tabs",
        vec![
            tab(press::RESULTS, w::TAB_RESULTS, shown == Tab::Results),
            tab(press::EVENTS, w::TAB_EVENTS, shown == Tab::Events),
            tab(press::DELIVERY, w::TAB_DELIVERY, shown == Tab::Delivery),
            tab(press::MOVES, w::TAB_MOVES, shown == Tab::Moves),
            tab(press::OWNERS, w::TAB_OWNERS, shown == Tab::Owners),
        ],
    );
    match shown {
        Tab::Results => {
            let told = match every {
                Every::Quarter => &known.quarters,
                Every::Year => &known.years,
            };
            b.controls(
                "every",
                vec![
                    tab(press::QUARTERS, w::QUARTERS, every == Every::Quarter),
                    tab(press::YEARS, w::YEARS, every == Every::Year),
                ],
            );
            if let Some(read) = answered(&mut b, told.as_ref(), (w::READING, "")) {
                results(&mut b, read);
            }
        }
        Tab::Owners => {
            let none = match &known.owners {
                Some(CompanyRead::SignIn) => Some((w::OWNERS_SIGN_IN, w::OWNERS_SIGN_IN_DETAIL)),
                Some(CompanyRead::None) => Some((w::NO_OWNERS, w::NO_OWNERS_DETAIL)),
                _ => None,
            };
            if let Some((heading, detail)) = none {
                b.empty("why", heading, detail);
                if known.owners == Some(CompanyRead::SignIn) {
                    b.controls(
                        "retry",
                        vec![button(press::AGAIN, w::AGAIN, Look::Outline, false)],
                    );
                }
            } else if let Some(read) = answered(&mut b, known.owners.as_ref(), (w::READING, "")) {
                owners(&mut b, read);
            }
        }
        Tab::Events | Tab::Delivery | Tab::Moves if share.exchange != Listed::Nse => {
            b.empty("nse-only", w::NSE_ONLY, w::NSE_ONLY_DETAIL);
        }
        Tab::Events => {
            let wait = (w::READING_FILES, w::READING_FILES_DETAIL);
            if let Some(read) = answered(&mut b, known.events.as_ref(), wait) {
                events(&mut b, read, today);
            }
        }
        Tab::Delivery => {
            let wait = (w::READING_FILES, w::READING_FILES_DETAIL);
            if let Some(read) = answered(&mut b, known.delivery.as_ref(), wait) {
                delivery(&mut b, read);
            }
        }
        Tab::Moves => moves(&mut b, known, *priced, today),
    }
    b.finish()
}

/// The company, and what its exchange says of the share today.
fn who(b: &mut Builder, share: Share, known: &Known) {
    let code = w::code_on(share.symbol.as_str(), share.exchange.code());
    let Some(listed) = &known.listed else {
        b.heading(
            "who",
            share.symbol.as_str(),
            Some(share.exchange.code().into()),
        );
        return;
    };
    b.heading("who", listed.company.trim(), Some(code));
    let mut says = Vec::new();
    if let Some(band) = &listed.band {
        says.push(note(
            band.percent.map_or_else(|| w::NO_BAND.to_owned(), w::band),
            Tone::Muted,
        ));
    }
    if let Some(step) = listed.price_step.as_deref().and_then(|s| s.parse().ok()) {
        says.push(note(w::step(step), Tone::Muted));
    }
    let Some(watch) = &listed.surveillance else {
        if !says.is_empty() {
            b.controls("says", says);
        }
        return;
    };
    let measures = watch.measures();
    if measures.is_empty() && !watch.delivery_only {
        says.push(note(w::NOT_WATCHED, Tone::Muted));
    }
    b.controls("says", says);
    if !measures.is_empty() {
        b.text("watched", w::WATCHED, Tone::Warn);
        for (n, measure) in measures.iter().enumerate() {
            b.warning(&format!("measure-{n}"), measure);
        }
        b.quiet("watched-detail", w::WATCHED_DETAIL);
    }
    if watch.delivery_only {
        b.warning("delivery-only", w::DELIVERY_ONLY);
    }
}

/// The answer, or the words for why it is not there.
fn answered<'a, T>(
    b: &mut Builder,
    told: Option<&'a CompanyRead<T>>,
    wait: (&str, &str),
) -> Option<&'a T> {
    let (heading, detail) = match told {
        Some(CompanyRead::Read(read)) => return Some(read),
        None => wait,
        Some(CompanyRead::None) => (w::NO_RESULTS, w::NO_RESULTS_DETAIL),
        Some(CompanyRead::SignIn) => (w::RESULTS_SIGN_IN, w::RESULTS_SIGN_IN_DETAIL),
        Some(CompanyRead::Later) => (w::LATER, w::LATER_DETAIL),
        Some(CompanyRead::Never) => (w::NEVER, w::NEVER_DETAIL),
    };
    b.empty("why", heading, detail);
    if matches!(told, Some(CompanyRead::Later | CompanyRead::SignIn)) {
        b.controls(
            "retry",
            vec![button(press::AGAIN, w::AGAIN, Look::Outline, false)],
        );
    }
    None
}

fn results(b: &mut Builder, read: &CompanyResults) {
    let Some(last) = read.results.last() else {
        b.empty("why", w::NO_RESULTS, w::NO_RESULTS_DETAIL);
        return;
    };
    let before = read.year_before(last);
    let tile = |label: &str, now: Option<Decimal>, then: Option<Decimal>, tone: Tone| Tile {
        label: label.to_owned(),
        value: crore(now),
        tone,
        detail: grown(now, then).map(w::on_a_year_ago),
    };
    b.heading("latest", &w::latest(&last.period()), None).add(
        "figures",
        Block::Tiles {
            tiles: vec![
                tile(
                    w::REVENUE,
                    last.revenue,
                    before.and_then(|r| r.revenue),
                    Tone::Plain,
                ),
                tile(
                    w::OPERATING,
                    last.operating_profit,
                    before.and_then(|r| r.operating_profit),
                    Tone::Plain,
                ),
                tile(
                    w::NET,
                    last.net_profit,
                    before.and_then(|r| r.net_profit),
                    match last.net_profit {
                        Some(net) if net < Decimal::ZERO => Tone::Down,
                        _ => Tone::Plain,
                    },
                ),
            ],
        },
    );
    let newest = || read.results.iter().rev();
    let most = newest()
        .take(BARS)
        .filter_map(|r| r.net_profit)
        .map(|net| net.abs())
        .max()
        .unwrap_or_default();
    if most > Decimal::ZERO {
        b.heading("net", w::NET, None).add(
            "net-bars",
            Block::Bars {
                rows: newest()
                    .take(BARS)
                    .map(|r| BarRow {
                        label: r.period(),
                        // Only the bar's length.
                        share: r
                            .net_profit
                            .and_then(|net| net.abs().checked_div(most))
                            .and_then(|part| part.to_string().parse().ok())
                            .unwrap_or_default(),
                        value: crore(r.net_profit),
                        tone: sign(r.net_profit),
                        note: None,
                    })
                    .collect(),
            },
        );
    }
    let rows = newest()
        .map(|r| {
            let change = grown(r.net_profit, read.year_before(r).and_then(|y| y.net_profit));
            vec![
                Cell::plain(r.period()),
                Cell::plain(crore(r.revenue)),
                Cell::plain(crore(r.operating_profit)),
                Cell::plain(crore(r.net_profit)),
                Cell::toned(
                    change.map_or_else(
                        || desk::NO_VALUE.to_owned(),
                        |c| format!("{}%", en_in::signed(c, 1)),
                    ),
                    sign(change),
                ),
            ]
        })
        .collect();
    b.table(
        "results",
        Table {
            columns: vec![
                column(w::PERIOD, 76.0, true),
                figure(w::REVENUE, 86.0),
                figure(w::OPERATING, 104.0),
                figure(w::NET, 80.0),
                figure(w::GROWN, 92.0),
            ],
            rows,
        },
    )
    .quiet("results-note", w::RESULTS_NOTE);
}

fn event_table(b: &mut Builder, id: &str, events: &[&CompanyEvent], quiet: bool) {
    let rows = events
        .iter()
        .map(|e| {
            let day = e
                .on()
                .map_or_else(|| desk::NO_VALUE.to_owned(), en_in::date);
            let detail = Some(e.detail()).filter(|d| !d.is_empty());
            vec![
                Cell::toned(day, Tone::Muted),
                noted(
                    e.title(),
                    detail,
                    if quiet { Tone::Muted } else { Tone::Plain },
                ),
            ]
        })
        .collect();
    b.table(
        id,
        Table {
            columns: vec![column(w::DAY, 92.0, false), column(w::WHAT, 180.0, true)],
            rows,
        },
    );
}

fn events(b: &mut Builder, read: &CompanyEvents, today: Date) {
    let around = read.around(today);
    b.heading("coming", w::COMING, None);
    if around.coming.is_empty() {
        b.quiet("coming-none", w::NOTHING_COMING);
    } else {
        event_table(b, "coming-list", &around.coming, false);
    }
    for (id, heading, list) in [
        ("undated", w::UNDATED, &around.undated),
        ("past", w::PAST, &around.past),
    ] {
        if !list.is_empty() {
            b.heading(id, heading, None);
            event_table(b, &format!("{id}-list"), list, false);
        }
    }
    if !read.replaced.is_empty() {
        let list: Vec<&CompanyEvent> = read.replaced.iter().collect();
        b.heading("replaced", w::REPLACED, None)
            .quiet("replaced-detail", w::REPLACED_DETAIL);
        event_table(b, "replaced-list", &list, true);
    }
    b.quiet("events-note", w::EVENTS_NOTE);
    not_in(b, &read.missing);
}

fn delivery(b: &mut Builder, read: &DeliveryDays) {
    let Some(last) = read.days.last() else {
        b.empty("why", w::NO_TRADES, w::NO_TRADES_DETAIL);
        not_in(b, &read.missing);
        return;
    };
    let percent =
        |p: Option<Decimal>| p.map_or_else(|| w::NOT_GIVEN.to_owned(), |p| en_in::percent(p, 1));
    let named = |text: &str| day(text).map_or_else(|| text.to_owned(), en_in::day_month);
    let tile = |label: &str, value: String, detail: Option<String>| Tile {
        label: label.to_owned(),
        value,
        tone: Tone::Plain,
        detail,
    };
    b.add(
        "figures",
        Block::Tiles {
            tiles: vec![
                tile(
                    w::DELIVERED,
                    percent(last.percent()),
                    Some(named(&last.day)),
                ),
                tile(w::MONTH, percent(read.overall()), None),
            ],
        },
    );
    let rows = read
        .days
        .iter()
        .rev()
        .map(|d| {
            vec![
                noted(
                    named(&d.day),
                    (d.series != "EQ").then(|| d.series.clone()),
                    Tone::Plain,
                ),
                Cell::plain(en_in::quantity(d.traded)),
                Cell::plain(
                    d.delivered
                        .map_or_else(|| w::NOT_GIVEN.to_owned(), en_in::quantity),
                ),
                Cell::plain(percent(d.percent())),
            ]
        })
        .collect();
    b.table(
        "delivery",
        Table {
            columns: vec![
                column(w::DAY, 70.0, true),
                figure(w::TRADED, 108.0),
                figure(w::DELIVERED, 108.0),
                figure("%", 64.0),
            ],
            rows,
        },
    )
    .quiet("delivery-note", w::DELIVERY_NOTE);
    not_in(b, &read.missing);
}

/// Who owns the company, now and by quarter.
fn owners(b: &mut Builder, read: &Owners) {
    let Some(last) = read.quarters.last() else {
        b.empty("why", w::NO_OWNERS, w::NO_OWNERS_DETAIL);
        return;
    };
    let before = read.quarters.iter().rev().nth(1);
    let percent = |part: Option<Decimal>| {
        part.map_or_else(|| desk::NO_VALUE.to_owned(), |part| en_in::percent(part, 2))
    };
    let tiles = w::OWNERS
        .iter()
        .zip(last.shares())
        .enumerate()
        .map(|(at, (name, part))| Tile {
            label: (*name).to_owned(),
            value: percent(part),
            tone: Tone::Plain,
            detail: part
                .zip(before.and_then(|before| before.shares()[at]))
                .map(|(now, was)| w::on_quarter_before(now - was)),
        })
        .collect();
    b.heading("owned", &w::owned_at(&last.period()), None)
        .add("owners", Block::Tiles { tiles })
        .heading("owners-before", w::OWNERS_BEFORE, None);
    let rows = read.quarters.iter().rev().map(|quarter| {
        let parts = quarter.shares().map(|part| {
            Cell::plain(
                part.map_or_else(|| desk::NO_VALUE.to_owned(), |part| en_in::number(part, 2)),
            )
        });
        std::iter::once(Cell::plain(quarter.period()))
            .chain(parts)
            .collect()
    });
    let columns = std::iter::once(column(w::PERIOD, 76.0, true))
        .chain(
            [82.0, 104.0, 98.0, 132.0, 70.0]
                .iter()
                .zip(w::OWNERS)
                .map(|(width, name)| figure(name, *width)),
        )
        .collect();
    b.table(
        "owners-list",
        Table {
            columns,
            rows: rows.collect(),
        },
    )
    .quiet("owners-note", w::OWNERS_NOTE);
}

/// The next results day, what options price in, and the moves on past ones.
fn moves(b: &mut Builder, known: &Known, priced: Priced, today: Date) {
    let percent = |part: Decimal| en_in::percent((part * Decimal::ONE_HUNDRED).abs(), 1);
    match (&known.events, known.next_results(today)) {
        (_, Some(day)) => {
            b.heading("next", &w::next_results(day), None)
                .quiet("next-detail", w::NEXT_DETAIL);
        }
        (None, None) => {
            b.quiet("next-reading", w::READING_FILES);
        }
        (Some(CompanyRead::Read(_)), None) => {
            b.heading("next", w::NO_NEXT, None)
                .quiet("next-detail", w::NO_NEXT_DETAIL);
        }
        (Some(_), None) => {
            b.warning("next-later", w::SOME_UNREAD);
        }
    }
    let tile = |label: &str, value: String, detail: String| Tile {
        label: label.to_owned(),
        value,
        tone: Tone::Plain,
        detail: Some(detail),
    };
    let mut tiles = Vec::new();
    if let Priced::By(part, day) = priced {
        tiles.push(tile(
            w::PRICED,
            format!("±{}", percent(part)),
            w::priced_by(day),
        ));
    }
    if let Some(usual) = results_moves::usual(&known.moves) {
        tiles.push(tile(
            w::USUAL_MOVE,
            format!("±{}", percent(usual)),
            w::middle_of(known.moves.len()),
        ));
    }
    if let Some(largest) = known.moves.iter().max_by_key(|m| m.both.abs()) {
        tiles.push(tile(
            w::LARGEST_MOVE,
            signed(largest.both),
            en_in::date(largest.day),
        ));
    }
    if !tiles.is_empty() {
        b.add("figures", Block::Tiles { tiles });
    }
    match priced {
        Priced::NoOptions => b.quiet("priced", w::NO_OPTIONS),
        Priced::Waiting => b.quiet("priced", w::NOT_PRICED),
        Priced::NoExpiry => b.quiet("priced", w::NO_EXPIRY),
        Priced::By(..) => b,
    };
    b.heading("past-moves", w::PAST_MOVES, None);
    past_moves(b, known);
    b.quiet("moves-note", w::MOVES_NOTE);
}

/// `+2.4%`, from a part of the price.
fn signed(part: Decimal) -> String {
    format!("{}%", en_in::signed(part * Decimal::ONE_HUNDRED, 1))
}

fn past_moves(b: &mut Builder, known: &Known) {
    if !known.moves.is_empty() {
        let cell = |part: Option<Decimal>| {
            Cell::toned(
                part.map_or_else(|| desk::NO_VALUE.to_owned(), signed),
                sign(part),
            )
        };
        let rows = known
            .moves
            .iter()
            .map(|m| {
                vec![
                    Cell::plain(en_in::date(m.day)),
                    cell(Some(m.that_day)),
                    cell(m.next_day),
                    cell(Some(m.both)),
                ]
            })
            .collect();
        b.table(
            "moves",
            Table {
                columns: vec![
                    column(w::RESULTS_DAY, 104.0, true),
                    figure(w::THAT_DAY, 76.0),
                    figure(w::NEXT_DAY, 76.0),
                    figure(w::BOTH_DAYS, 70.0),
                ],
                rows,
            },
        );
    }
    let looking = known.next_stretch().is_some();
    if looking {
        b.quiet(
            "looking",
            w::looking(known.sent.len(), known.stretches.len()),
        )
        .quiet("looking-detail", w::LOOKING_DETAIL);
    } else if known.results_days().is_empty() {
        b.quiet("none-found", w::NONE_FOUND);
    }
    let no_closes = matches!(known.closes, Some(CompanyRead::Later | CompanyRead::Never));
    if no_closes {
        b.warning("no-closes", w::NO_CLOSES);
    }
    let unread = known
        .sent
        .values()
        .any(|sent| sent.is_none_or(|sent| !sent.whole));
    if unread {
        b.warning("some-unread", w::SOME_UNREAD);
    }
    if no_closes || unread && !looking {
        b.controls(
            "retry",
            vec![button(press::AGAIN, w::AGAIN, Look::Outline, false)],
        );
    }
}

fn not_in(b: &mut Builder, missing: &[String]) {
    if let Some(line) = missing_line(missing) {
        b.quiet("missing", line);
    }
}

impl ScreenPanel for CompanyPanel {
    fn screen(&self, cx: &App) -> Screen {
        Screen::Page(Box::new(page(
            &self.sight(cx),
            self.tab,
            self.every,
            now_ist().date(),
            self.share_box.needed(self.link, self.share),
        )))
    }

    fn act(&mut self, action: Action, _: &mut Window, cx: &mut Context<'_, Self>) {
        if let Some(share) = self.share_box.act(&action) {
            self.show_share(share, cx);
        }
        cx.notify();
        let Action::Press { id } = action else {
            return;
        };
        match id.as_str() {
            press::RESULTS => self.show(Tab::Results, cx),
            press::EVENTS => self.show(Tab::Events, cx),
            press::DELIVERY => self.show(Tab::Delivery, cx),
            press::MOVES => self.show(Tab::Moves, cx),
            press::OWNERS => self.show(Tab::Owners, cx),
            press::QUARTERS => self.by(Every::Quarter, cx),
            press::YEARS => self.by(Every::Year, cx),
            press::AGAIN => self.again(cx),
            _ => {}
        }
    }
}

impl EventEmitter<PanelEvent> for CompanyPanel {}
impl Focusable for CompanyPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}
impl BasePanel for CompanyPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        let saved = serde_json::json!({ "tab": self.tab, "share": self.share });
        state.info = PanelInfo::panel(super::with_link(saved, self.link));
        state
    }
}
impl Panel for CompanyPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(desk::WIDGET_COMPANY, self.link, &self.h.appearance, cx)
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::WIDGET_COMPANY.into())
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

impl Render for CompanyPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let mut mount = self.mount.take();
        let shown = screen_host::mounted(
            self,
            &mut mount,
            &self.h.appearance.clone(),
            desk::WIDGET_COMPANY,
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
    use crate::underlying::Underlying;
    use flinttrade_view::company::{
        DeliveryDay, OwnersQuarter, PeriodResult, PriceBand, Surveillance,
    };
    use time::Month;

    fn page(sight: &Sight, shown: Tab, every: Every, today: Date) -> Page {
        super::page(sight, shown, every, today, None)
    }

    fn today() -> Date {
        Date::from_calendar_date(2026, Month::December, 30).expect("day")
    }

    fn share(exchange: Listed) -> Share {
        Share::new(exchange, "DUNE").expect("share")
    }

    fn of(known: Known) -> Sight {
        Sight::Of(share(Listed::Nse), Arc::new(known), Priced::Waiting)
    }

    fn ids(page: &Page) -> Vec<&str> {
        page.blocks.iter().map(|b| b.id.as_str()).collect()
    }

    fn empty(page: &Page) -> Option<&str> {
        page.blocks.iter().find_map(|b| match &b.part {
            Block::Empty { heading, .. } => Some(heading.as_str()),
            _ => None,
        })
    }

    fn table<'a>(page: &'a Page, id: &str) -> &'a Table {
        match &page.blocks.iter().find(|b| b.id == id).expect("block").part {
            Block::Table { table } => table,
            _ => panic!("not a table"),
        }
    }

    #[::core::prelude::v1::test]
    fn a_contract_shows_the_share_it_is_written_on_and_an_index_none() {
        let on = Underlying::new("DUNE").expect("underlying");
        assert_eq!(share_of(Instrument::future(on)), Some(share(Listed::Nse)));
        let bse = share(Listed::Bse);
        assert_eq!(share_of(Instrument::Share(bse)), Some(bse));
        assert_eq!(share_of(Instrument::NIFTY_FUT), None);
    }

    #[::core::prelude::v1::test]
    fn each_reason_for_nothing_has_its_words() {
        let shown = |sight: &Sight, tab| {
            let page = page(sight, tab, Every::Quarter, today());
            empty(&page).map(str::to_owned)
        };
        let results = |read| {
            of(Known {
                quarters: read,
                ..Known::default()
            })
        };
        for (sight, tab, words) in [
            (Sight::NoEngine, Tab::Results, w::NEEDS_ENGINE),
            (Sight::NoShare, Tab::Results, w::PICK),
            (results(None), Tab::Results, w::READING),
            (results(None), Tab::Events, w::READING_FILES),
            (results(None), Tab::Delivery, w::READING_FILES),
            (
                results(Some(CompanyRead::SignIn)),
                Tab::Results,
                w::RESULTS_SIGN_IN,
            ),
            (
                results(Some(CompanyRead::None)),
                Tab::Results,
                w::NO_RESULTS,
            ),
            (results(Some(CompanyRead::Later)), Tab::Results, w::LATER),
            (results(Some(CompanyRead::Never)), Tab::Results, w::NEVER),
            (
                Sight::Of(share(Listed::Bse), Arc::default(), Priced::Waiting),
                Tab::Events,
                w::NSE_ONLY,
            ),
        ] {
            assert_eq!(shown(&sight, tab).as_deref(), Some(words));
        }
        let later = page(
            &results(Some(CompanyRead::Later)),
            Tab::Results,
            Every::Quarter,
            today(),
        );
        assert!(ids(&later).contains(&"retry"));
    }

    #[::core::prelude::v1::test]
    fn results_show_the_newest_first_and_never_a_made_up_zero() {
        let period = |ended: &str, net: Option<i64>| PeriodResult {
            ended: ended.into(),
            revenue: Some(1_000.into()),
            operating_profit: None,
            net_profit: net.map(Decimal::from),
        };
        let page = page(
            &of(Known {
                quarters: Some(CompanyRead::Read(CompanyResults {
                    company: "Dune".into(),
                    statement: "consolidated".into(),
                    unit: "crore".into(),
                    results: vec![
                        period("2025-09", Some(100)),
                        period("2026-06", None),
                        period("2026-09", Some(-50)),
                    ],
                })),
                ..Known::default()
            }),
            Tab::Results,
            Every::Quarter,
            today(),
        );
        let rows = &table(&page, "results").rows;
        let texts: Vec<Vec<&str>> = rows
            .iter()
            .map(|r| r.iter().map(|c| c.text.as_str()).collect())
            .collect();
        assert_eq!(
            texts[0],
            ["Sep 2026", "1,000", w::NOT_GIVEN, "-50.00", "-150.0%"]
        );
        assert_eq!(texts[1][3], w::NOT_GIVEN);
        assert_eq!(texts[2][4], desk::NO_VALUE);
        assert_eq!(rows[0][4].tone, Tone::Down);
    }

    #[::core::prelude::v1::test]
    fn surveillance_shows_over_every_tab() {
        let listed = PriceShare {
            exchange: "NSE".into(),
            symbol: "DUNE".into(),
            company: "Dune Mills".into(),
            instrument: "NSE:X".into(),
            price_step: Some("0.05".into()),
            band: Some(PriceBand {
                day: "2026-12-29".into(),
                percent: Some(5),
            }),
            surveillance: Some(Surveillance {
                gsm: Some(2),
                delivery_only: true,
                ..Surveillance::default()
            }),
        };
        let sight = of(Known {
            listed: Some(listed),
            ..Known::default()
        });
        for shown in [Tab::Results, Tab::Events, Tab::Delivery, Tab::Moves] {
            let page = page(&sight, shown, Every::Quarter, today());
            let ids = ids(&page);
            assert!(ids.contains(&"measure-0") && ids.contains(&"delivery-only"));
            let tabs = ids.iter().position(|&id| id == "tabs");
            assert!(ids.iter().position(|&id| id == "watched") < tabs);
        }
    }

    #[::core::prelude::v1::test]
    fn delivery_shows_the_newest_day_first_and_what_is_not_in() {
        let traded = |day: &str, delivered| DeliveryDay {
            day: day.into(),
            series: "EQ".into(),
            traded: 200,
            delivered,
        };
        let page = page(
            &of(Known {
                delivery: Some(CompanyRead::Read(DeliveryDays {
                    days: vec![traded("2026-12-28", Some(50)), traded("2026-12-29", None)],
                    missing: vec!["2026-12-30".into()],
                })),
                ..Known::default()
            }),
            Tab::Delivery,
            Every::Quarter,
            today(),
        );
        let rows = &table(&page, "delivery").rows;
        assert_eq!(rows[0][0].text, "29 Dec");
        assert_eq!(rows[0][3].text, w::NOT_GIVEN);
        assert_eq!(rows[1][3].text, "25.0%");
        assert!(ids(&page).contains(&"missing"));
    }

    fn closes(rows: &[(&str, &str)]) -> CompanyRead<Vec<PastCandle>> {
        CompanyRead::Read(
            rows.iter()
                .map(|(day, close)| {
                    let row = serde_json::json!([
                        format!("{day}T09:00:00+05:30"),
                        "1",
                        "1",
                        "1",
                        close,
                        10,
                        0
                    ]);
                    serde_json::from_value(row).expect("candle")
                })
                .collect(),
        )
    }

    #[::core::prelude::v1::test]
    fn past_results_are_looked_for_until_each_quarter_has_its_day() {
        let mut known = Known::on(today());
        let sent = |on: Option<&str>| {
            Some(Sent {
                on: on.and_then(day),
                whole: true,
            })
        };
        assert_eq!(known.next_stretch(), Some(0));
        // Found in October, so November is not read.
        known.take(Answer::Sent(0, sent(Some("2026-10-16"))));
        assert_eq!(known.next_stretch(), Some(2));
        known.take(Answer::Sent(2, sent(None)));
        assert_eq!(known.next_stretch(), Some(3));
        // One that can't be read is passed over, and said.
        known.take(Answer::Sent(3, None));
        assert_eq!(known.next_stretch(), Some(4));
        known.take(Answer::Closes(closes(&[
            ("2026-10-15", "100"),
            ("2026-10-16", "102"),
            ("2026-10-19", "95"),
        ])));
        assert_eq!(known.moves.len(), 1);
        let page = page(&of(known), Tab::Moves, Every::Quarter, today());
        let row: Vec<&str> = table(&page, "moves").rows[0]
            .iter()
            .map(|c| c.text.as_str())
            .collect();
        assert_eq!(row, ["16 Oct 2026", "+2.0%", "-6.9%", "-5.0%"]);
        let ids = ids(&page);
        assert!(ids.contains(&"looking") && ids.contains(&"some-unread"));
        assert!(!ids.contains(&"none-found") && !ids.contains(&"retry"));
    }

    #[::core::prelude::v1::test]
    fn the_next_results_day_and_what_options_price_in_are_shown() {
        let meeting = CompanyEvent {
            kind: "meeting".into(),
            day: Some("2027-01-15".into()),
            for_results: true,
            ..CompanyEvent::default()
        };
        let known = Known {
            events: Some(CompanyRead::Read(CompanyEvents {
                events: vec![meeting],
                ..CompanyEvents::default()
            })),
            ..Known::on(today())
        };
        let by = Date::from_calendar_date(2027, Month::January, 26).expect("day");
        let part = Decimal::new(52, 3);
        let sight = |priced| Sight::Of(share(Listed::Nse), Arc::new(known.clone()), priced);
        let page = |priced| page(&sight(priced), Tab::Moves, Every::Quarter, today());
        let priced = page(Priced::By(part, by));
        let Some(Block::Tiles { tiles }) = priced
            .blocks
            .iter()
            .find(|b| b.id == "figures")
            .map(|b| &b.part)
        else {
            panic!("no tiles");
        };
        assert_eq!(tiles[0].value, "±5.2%");
        assert_eq!(tiles[0].detail.as_deref(), Some("either way by 26 Jan"));
        assert!(!ids(&priced).contains(&"priced"));
        let without = page(Priced::NoOptions);
        assert!(ids(&without).contains(&"priced") && !ids(&without).contains(&"figures"));
    }

    #[::core::prelude::v1::test]
    fn events_keep_what_was_taken_back_apart() {
        let event = |day: &str| CompanyEvent {
            kind: "action".into(),
            day: Some(day.into()),
            does: vec!["dividend".into()],
            ..CompanyEvent::default()
        };
        let page = page(
            &of(Known {
                events: Some(CompanyRead::Read(CompanyEvents {
                    events: vec![event("2026-12-10"), event("2027-01-05")],
                    replaced: vec![event("2026-12-11")],
                    missing: Vec::new(),
                })),
                ..Known::default()
            }),
            Tab::Events,
            Every::Quarter,
            today(),
        );
        assert_eq!(table(&page, "coming-list").rows[0][0].text, "5 Jan 2027");
        assert_eq!(table(&page, "past-list").rows.len(), 1);
        assert_eq!(table(&page, "replaced-list").rows.len(), 1);
    }

    #[::core::prelude::v1::test]
    fn its_owners_stand_beside_the_quarter_before() {
        let quarter = |ended: &str, promoters: i64| OwnersQuarter {
            ended: ended.into(),
            promoters: Some(Decimal::new(promoters, 2)),
            ..OwnersQuarter::default()
        };
        let known = Known {
            owners: Some(CompanyRead::Read(Owners {
                quarters: vec![quarter("2026-06", 5_001), quarter("2026-09", 5_000)],
            })),
            ..Known::default()
        };
        let shown = page(&of(known), Tab::Owners, Every::Quarter, today());
        let tiles = shown.blocks.iter().find_map(|block| match &block.part {
            Block::Tiles { tiles } => Some(tiles.clone()),
            _ => None,
        });
        let tiles = tiles.expect("tiles");
        assert_eq!(tiles[0].value, "50.00%");
        let change = tiles[0].detail.as_deref();
        assert_eq!(change, Some("-0.01 on the quarter before"));
        // What was not given is not a zero.
        assert_eq!(tiles[1].value, desk::NO_VALUE);
        assert_eq!(table(&shown, "owners-list").rows[0][0].text, "Sep 2026");
        let known = Known {
            owners: Some(CompanyRead::SignIn),
            ..Known::default()
        };
        let shown = page(&of(known), Tab::Owners, Every::Quarter, today());
        assert_eq!(empty(&shown), Some(w::OWNERS_SIGN_IN));
    }
}
