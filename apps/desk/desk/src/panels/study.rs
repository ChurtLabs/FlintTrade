//! The widgets that study past prices: Seasonality, Volatility, Pairs and
//! Sector rotation, four kinds of one panel. Each reads the daily closes it
//! needs from the engine, works its figures out once
//! ([`flinttrade_core::study`]) and shows them as a page
//! ([`super::study_pages`]). Volatility also shows what the options are
//! priced for by strike and expiry ([`crate::surface_view`]), on the live
//! prices. None of them places an order.
//!
//! The first three follow their link colour, to a share or to an index; the
//! second of a pair is the widget's own. Sector rotation has no colour: it
//! always shows every sector.

use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

use flinttrade_core::codes::Exchange;
use flinttrade_core::instrument::index::{IndexEntry, resolve_index};
use flinttrade_core::study::{
    Close,
    pair::{self, Pair},
    rotation, season,
    swings::{self, Swings},
};
use flinttrade_screens::tracking::{
    Action, Screen,
    page::{Field, NotedField, Page},
};
use flinttrade_view::engine::PastCandle;
use flinttrade_view::words::study as w;
use flinttrade_view::{theme::LinkColour, words::desk};
use gpui_kit::component::{
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    menu::PopupMenu,
};
use gpui_kit::*;
use serde_json::Value;
use time::{Date, Weekday};

use super::WidgetHandles;
use super::company::share_of;
use super::payoff::Following;
use super::study_pages::{self as pages, Priced, Seasons, Sector, press};
use crate::{
    chain_view,
    engine::{EngineLink, client::PastRead, now_ist},
    instrument::Instrument,
    page::Builder,
    screen_host::{self, Mount, OnShow, ScreenPanel},
    share::{Share, typed},
    surface_view::{self, Surface},
    underlying::{Strike, Underlying},
};

/// The name the layout knows Seasonality by.
pub const SEASONALITY: &str = "Seasonality";
/// The name the layout knows Volatility by.
pub const VOLATILITY: &str = "Volatility";
/// The name the layout knows Pairs by.
pub const PAIRS: &str = "Pairs";
/// The name the layout knows Sector rotation by.
pub const ROTATION: &str = "SectorRotation";

/// How long the days read stand: one is added a day.
const FRESH: Duration = Duration::from_mins(30);
/// How long until a read that failed is tried again.
const AGAIN: Duration = Duration::from_mins(1);
/// How often the widget looks whether it is time to.
const BEAT: Duration = Duration::from_secs(20);
/// Strikes either side of the money, for the IV there.
const NEAR: usize = 3;
/// The weeks shown of a sector.
const WEEKS: u16 = 12;
/// The market the sectors are held against.
const MARKET: &str = "NIFTY";
/// The most of a watchlist held against each other.
const LISTED: usize = 8;
/// The most watchlists offered.
const LISTS: usize = 4;

/// Which of them it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// By month and by weekday.
    Seasonality,
    /// How much it swings.
    Volatility,
    /// Two that move together.
    Pairs,
    /// Sectors against the market.
    Rotation,
}

impl Kind {
    const fn title(self) -> &'static str {
        match self {
            Self::Seasonality => desk::WIDGET_SEASONALITY,
            Self::Volatility => desk::WIDGET_VOLATILITY,
            Self::Pairs => desk::WIDGET_PAIRS,
            Self::Rotation => desk::WIDGET_ROTATION,
        }
    }

    const fn name(self) -> &'static str {
        match self {
            Self::Seasonality => SEASONALITY,
            Self::Volatility => VOLATILITY,
            Self::Pairs => PAIRS,
            Self::Rotation => ROTATION,
        }
    }

    /// The days of closes it reads.
    fn days(self) -> i64 {
        match self {
            // Ten years, the most the engine gives at once.
            Self::Seasonality => 3_650,
            Self::Volatility => 5 * 365,
            Self::Pairs => 2 * 365,
            Self::Rotation => rotation::days_for(WEEKS),
        }
    }
}

/// What is studied: a share or an index.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Subject {
    /// A share.
    Share(Share),
    /// An index.
    Index(&'static IndexEntry),
}

impl Subject {
    /// What `text` names: an index by any of its names, else a share's code.
    #[must_use]
    pub fn typed(text: &str) -> Option<Self> {
        resolve_index(text)
            .map(Self::Index)
            .or_else(|| typed(text).map(Self::Share))
    }

    /// What `instrument` is, or is written on. Commodities, currencies and
    /// the like have none.
    fn of(instrument: Instrument) -> Option<Self> {
        let index = instrument
            .written_on()
            .filter(|on| on.is_index())
            .and_then(|on| resolve_index(on.as_str()));
        index
            .map(Self::Index)
            .or_else(|| share_of(instrument).map(Self::Share))
    }

    /// Its id at the engine, which knows an index by FlintTrade's code.
    #[must_use]
    pub fn key(self) -> String {
        match self {
            Self::Share(share) => share.key(),
            Self::Index(index) => {
                let at = if index.exchange == Exchange::BseIndex {
                    "BSE_INDEX"
                } else {
                    "NSE_INDEX"
                };
                format!("{at}:{}", index.code)
            }
        }
    }

    /// Its code.
    #[must_use]
    pub fn code(&self) -> &str {
        match self {
            Self::Share(share) => share.symbol.as_str(),
            Self::Index(index) => index.code,
        }
    }

    /// What its options are written on, when it can have any.
    fn underlying(self) -> Option<Underlying> {
        match self {
            Self::Share(share) => Underlying::of_share(share),
            Self::Index(index) => Underlying::new(index.code).filter(|on| on.is_index()),
        }
    }

    /// What a link colour can carry of it: a share, or an index's future.
    fn instrument(self) -> Option<Instrument> {
        match self {
            Self::Share(share) => Some(Instrument::Share(share)),
            Self::Index(_) => self.underlying().map(Instrument::future),
        }
    }
}

/// A box that takes a share's or an index's code.
#[derive(Clone, Debug, Default)]
struct CodeBox {
    text: String,
    wrong: bool,
    emptied: u64,
}

impl CodeBox {
    /// What was asked for, when `action` is Enter in the box `id`.
    fn act(&mut self, id: &str, action: &Action) -> Option<Subject> {
        match action {
            Action::Field { id: at, text } if at == id => {
                self.text.clone_from(text);
                self.wrong = false;
                None
            }
            Action::Press { id: at } if at.strip_suffix("-go") == Some(id) => {
                let subject = Subject::typed(&self.text);
                self.wrong = subject.is_none();
                if subject.is_some() {
                    self.text.clear();
                    self.emptied += 1;
                }
                subject
            }
            _ => None,
        }
    }

    fn shown(&self, id: &str, label: Option<&str>) -> NotedField {
        NotedField {
            id: id.to_owned(),
            field: Field {
                label: label.map(ToOwned::to_owned),
                hint: if label.is_some() {
                    w::SHORT_HINT
                } else {
                    w::HINT
                }
                .to_owned(),
                value: Some(self.text.clone()),
                error: self.wrong.then(|| w::NOT_A_CODE.to_owned()),
                submit: Some(format!("{id}-go")),
                reset: self.emptied,
                ..Field::default()
            },
            note: None,
        }
    }
}

const ONE: &str = "one-code";
const OTHER: &str = "other-code";

/// The closes of one price, as far as they were read.
#[derive(Clone, Debug)]
enum Days {
    Later,
    Never,
    Read(Vec<Close>),
}

/// What the closes say, worked out when they are read: a live price moves
/// many times a second, and these don't.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Studied {
    /// They are on their way.
    #[default]
    Reading,
    /// They can't be read now.
    Later,
    /// They can't be read at all, for the one of this code.
    Never(String),
    /// There are too few.
    TooNew,
    /// Months and weekdays.
    Seasons(Box<Seasons>),
    /// Swings over each span.
    Swings(Vec<Swings>),
    /// A pair.
    Pair(Pair),
    /// A watchlist's shares beside each other.
    Together(pages::Together),
    /// Every sector.
    Sectors(Vec<Sector>),
}

/// The widget that studies past prices.
pub struct StudyPanel {
    kind: Kind,
    h: WidgetHandles,
    engine: Entity<EngineLink>,
    link: LinkColour,
    /// What the colour showed when it was last followed.
    followed: Option<Instrument>,
    one: Option<Subject>,
    other: Option<Subject>,
    /// A watchlist whose shares stand beside each other, in place of a pair.
    list: Option<u32>,
    one_box: CodeBox,
    other_box: CodeBox,
    /// By weekday, and the month or weekday looked at.
    by_day: bool,
    at: Option<usize>,
    /// The sector looked at.
    sector: Option<String>,
    generation: Option<u64>,
    /// What `days` and `studied` are of.
    read_for: Vec<String>,
    days: BTreeMap<String, Days>,
    studied: Studied,
    asked: Option<Instant>,
    reading: Option<Task<()>>,
    streamed: std::collections::BTreeSet<Strike>,
    /// Volatility shows its options by strike and expiry, at these strikes.
    by_strike: bool,
    strikes: Vec<Strike>,
    on_show: OnShow,
    mount: Option<Mount>,
    focus: FocusHandle,
    _beat: Task<()>,
    _subs: Vec<Subscription>,
}

/// The closes of daily `candles`, oldest first.
fn closes(candles: &[PastCandle]) -> Vec<Close> {
    candles
        .iter()
        .filter_map(|candle| {
            let price = f64::try_from(candle.4).ok().filter(|price| *price > 0.0)?;
            Some(Close {
                day: candle.0.date(),
                price,
            })
        })
        .collect()
}

/// The weekdays after `today` up to `expiry`, at least one.
fn weekdays_until(today: Date, expiry: Date) -> usize {
    let mut day = today;
    let mut count = 0;
    while day < expiry {
        let Some(next) = day.next_day() else {
            break;
        };
        day = next;
        if !matches!(day.weekday(), Weekday::Saturday | Weekday::Sunday) {
            count += 1;
        }
    }
    count.max(1)
}

/// What `kind` says of the `wanted` prices, once all of them were tried.
fn study(kind: Kind, wanted: &[Subject], days: &BTreeMap<String, Days>, today: Date) -> Studied {
    let of = |subject: &Subject| days.get(&subject.key());
    if kind == Kind::Rotation {
        return sectors(days);
    }
    let mut read = Vec::new();
    for subject in wanted {
        match of(subject) {
            None => return Studied::Reading,
            Some(Days::Later) => return Studied::Later,
            Some(Days::Never) => return Studied::Never(subject.code().to_owned()),
            Some(Days::Read(closes)) => read.push(closes.as_slice()),
        }
    }
    match (kind, read.as_slice()) {
        (Kind::Seasonality, [one]) => {
            let (Some(first), months) = (one.first(), season::months(one, today)) else {
                return Studied::TooNew;
            };
            if months.iter().all(Option::is_none) {
                return Studied::TooNew;
            }
            Studied::Seasons(Box::new(Seasons {
                months,
                weekdays: season::weekdays(one),
                since: first.day,
            }))
        }
        (Kind::Volatility, [one]) => {
            let swings = swings::swings(one);
            if swings.is_empty() {
                Studied::TooNew
            } else {
                Studied::Swings(swings)
            }
        }
        (Kind::Pairs, [one, other]) => {
            pair::compare(one, other).map_or(Studied::TooNew, Studied::Pair)
        }
        _ => Studied::Reading,
    }
}

/// The `wanted` of a watchlist beside each other, those without closes left
/// out.
fn together(wanted: &[Subject], days: &BTreeMap<String, Days>) -> Studied {
    let (mut read, mut without, mut later) = (Vec::new(), Vec::new(), false);
    for subject in wanted {
        match days.get(&subject.key()) {
            None => return Studied::Reading,
            Some(Days::Read(closes)) => read.push((subject.code(), closes.as_slice())),
            Some(kept) => {
                later |= matches!(kept, Days::Later);
                without.push(subject.code().to_owned());
            }
        }
    }
    let agree = |one: &str, a: &[Close], other: &str, b: &[Close]| {
        (one != other).then(|| pair::agree(a, b)).flatten()
    };
    let (kept, short): (Vec<_>, Vec<_>) = read.iter().partition(|(code, closes)| {
        read.iter()
            .any(|(other, others)| agree(code, closes, other, others).is_some())
    });
    without.extend(short.iter().map(|(code, _)| (*code).to_owned()));
    if kept.is_empty() {
        return if later {
            Studied::Later
        } else {
            Studied::TooNew
        };
    }
    Studied::Together(pages::Together {
        codes: kept.iter().map(|(code, _)| (*code).to_owned()).collect(),
        agree: kept
            .iter()
            .map(|(code, closes)| {
                kept.iter()
                    .map(|(other, others)| agree(code, closes, other, others))
                    .collect()
            })
            .collect(),
        without,
    })
}

/// Every sector against the market, those not read left without weeks.
fn sectors(days: &BTreeMap<String, Days>) -> Studied {
    let closes = |code: &str| {
        let index = resolve_index(code).map(Subject::Index)?;
        days.get(&index.key())
    };
    let market = match closes(MARKET) {
        None => return Studied::Reading,
        Some(Days::Later) => return Studied::Later,
        Some(Days::Never) => return Studied::Never(MARKET.to_owned()),
        Some(Days::Read(market)) => market,
    };
    let sectors: Vec<Sector> = w::SECTORS
        .iter()
        .map(|&(code, name)| Sector {
            code,
            name,
            weeks: match closes(code) {
                Some(Days::Read(sector)) => rotation::tail(sector, market, usize::from(WEEKS)),
                _ => Vec::new(),
            },
        })
        .collect();
    if sectors.iter().all(|s| s.weeks.is_empty()) {
        return Studied::Later;
    }
    Studied::Sectors(sectors)
}

impl StudyPanel {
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
        let subject = |key: &str| Subject::typed(saved?.get(key)?.as_str()?);
        let mut panel = Self {
            kind,
            h: h.clone(),
            link: if kind == Kind::Rotation {
                LinkColour::Unlinked
            } else {
                super::saved_link(saved, default_link)
            },
            followed: None,
            one: subject("one"),
            other: subject("other"),
            list: saved
                .and_then(|saved| saved.get("list")?.as_u64())
                .and_then(|id| u32::try_from(id).ok())
                .filter(|_| kind == Kind::Pairs),
            one_box: CodeBox::default(),
            other_box: CodeBox::default(),
            by_day: false,
            at: None,
            sector: None,
            generation: None,
            read_for: Vec::new(),
            days: BTreeMap::new(),
            studied: Studied::default(),
            asked: None,
            reading: None,
            streamed: std::collections::BTreeSet::new(),
            by_strike: saved
                .and_then(|saved| saved.get("by_strike")?.as_bool())
                .unwrap_or_default(),
            strikes: Vec::new(),
            on_show: OnShow::default(),
            mount: None,
            focus: cx.focus_handle(),
            _beat: beat,
            _subs: vec![
                cx.observe(&h.links, |this, _, cx| this.follow(cx)),
                cx.observe(&h.appearance, |_, _, cx| cx.notify()),
                cx.observe(&h.watch, |this, _, cx| {
                    if this.kind == Kind::Pairs {
                        this.follow(cx);
                    }
                }),
                cx.observe(&h.market, |this, _, cx| {
                    if this.kind == Kind::Volatility {
                        // Its contracts may have just been named.
                        let named = if this.by_strike {
                            !this.strikes.is_empty()
                        } else {
                            !this.streamed.is_empty()
                        };
                        if !named {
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

    /// What the page is of, when all of it is chosen.
    fn wanted(&self, cx: &App) -> Option<Vec<Subject>> {
        if let Some((_, mut listed)) = self.listed(cx) {
            listed.truncate(LISTED);
            return (listed.len() > 1).then_some(listed);
        }
        match self.kind {
            Kind::Seasonality | Kind::Volatility => Some(vec![self.one?]),
            Kind::Pairs => {
                let (one, other) = (self.one?, self.other?);
                (one != other).then(|| vec![one, other])
            }
            Kind::Rotation => Some(
                std::iter::once(MARKET)
                    .chain(w::SECTORS.iter().map(|(code, _)| *code))
                    .filter_map(resolve_index)
                    .map(Subject::Index)
                    .collect(),
            ),
        }
    }

    /// The id of the watchlist shown and the shares and indices in it, each
    /// once; `None` while a pair is shown, or once the list is gone.
    fn listed(&self, cx: &App) -> Option<(u32, Vec<Subject>)> {
        let id = self.list?;
        let list = self.h.watch.read(cx).lists.list(id)?;
        let mut listed: Vec<Subject> = Vec::new();
        for subject in list.items.iter().copied().filter_map(Subject::of) {
            if !listed.contains(&subject) {
                listed.push(subject);
            }
        }
        Some((id, listed))
    }

    /// Follows the colour and the engine: another price, or a new sign-in,
    /// forgets what was read and asks again.
    fn follow(&mut self, cx: &mut Context<'_, Self>) {
        if self.link != LinkColour::Unlinked {
            let links = &self.h.links.read(cx).links;
            let shown = links.follow(self.link, Instrument::NIFTY_FUT);
            // An index no colour can carry stays until the colour moves.
            if self.followed != Some(shown) {
                self.followed = Some(shown);
                self.one = Subject::of(shown);
            }
        }
        let generation = self.engine.read(cx).reader().map(|r| r.generation);
        let keys: Vec<String> = self
            .wanted(cx)
            .unwrap_or_default()
            .into_iter()
            .map(Subject::key)
            .collect();
        if generation != self.generation || keys != self.read_for {
            if generation != self.generation {
                self.days.clear();
            }
            self.generation = generation;
            // One of a pair may have been read already.
            self.days.retain(|key, _| keys.contains(key));
            self.read_for = keys;
            self.studied = Studied::Reading;
            self.asked = None;
            self.reading = None;
            self.streamed.clear();
            self.strikes.clear();
        }
        self.ask(cx);
        cx.notify();
    }

    /// Reads the closes when it is time to.
    fn ask(&mut self, cx: &mut Context<'_, Self>) {
        self.stream(cx);
        let whole = self.read_for.iter().all(|key| {
            let days = self.days.get(key);
            matches!(days, Some(Days::Read(_) | Days::Never))
        });
        let stands = if whole { FRESH } else { AGAIN };
        if self.reading.is_some()
            || self.read_for.is_empty()
            || self.asked.is_some_and(|at| at.elapsed() < stands)
        {
            return;
        }
        let Some(reader) = self.engine.read(cx).reader() else {
            return;
        };
        let generation = reader.generation;
        // After a failure, only what is missing.
        let keys: Vec<String> = self
            .read_for
            .iter()
            .filter(|key| whole || !matches!(self.days.get(*key), Some(Days::Read(_))))
            .cloned()
            .collect();
        self.asked = Some(Instant::now());
        let length = self.kind.days();
        let job = cx.background_executor().spawn(async move {
            let to = now_ist().date();
            let from = to.saturating_sub(time::Duration::days(length));
            let mut read = Vec::new();
            for key in keys {
                let answer = reader
                    .client
                    .price_history(&reader.session, &key, "1d", from, to);
                // The rest would fail the same way.
                let failed = answer.is_err();
                read.push((key, answer));
                if failed {
                    break;
                }
            }
            read
        });
        self.reading = Some(cx.spawn(async move |this, cx| {
            let read = job.await;
            let _ = this.update(cx, |this, cx| {
                this.reading = None;
                for (key, answer) in read {
                    let days = match answer {
                        Ok(PastRead::Read(read)) => Days::Read(closes(&read.candles)),
                        Ok(PastRead::Never) => Days::Never,
                        Ok(PastRead::Later) => Days::Later,
                        Err(error) => {
                            let engine = this.engine.clone();
                            engine.update(cx, |link, cx| link.read_failed(generation, &error, cx));
                            Days::Later
                        }
                    };
                    // What was read before still says as much as it did.
                    let had = matches!(this.days.get(&key), Some(Days::Read(_)));
                    if !(had && matches!(days, Days::Later)) {
                        this.days.insert(key, days);
                    }
                }
                this.work_out(cx);
                cx.notify();
            });
        }));
    }

    fn work_out(&mut self, cx: &App) {
        let Some(wanted) = self.wanted(cx) else {
            return;
        };
        if self.listed(cx).is_some() {
            self.studied = together(&wanted, &self.days);
        } else {
            self.studied = study(self.kind, &wanted, &self.days, now_ist().date());
        }
    }

    /// Has the strikes at the money streamed, for what the options are
    /// priced for, or those of every expiry shown.
    fn stream(&mut self, cx: &mut Context<'_, Self>) {
        if self.kind != Kind::Volatility {
            return;
        }
        let wanted = self.one.and_then(Subject::underlying).map(|on| {
            let live = &self.h.market.read(cx).live;
            if self.by_strike {
                self.strikes = surface_view::strikes(live, on, &self.strikes);
                return surface_view::asked(live, on, &self.strikes);
            }
            self.streamed = chain_view::near_money(live, on, None, NEAR, &self.streamed);
            chain_view::wanted(on, None, &self.streamed)
        });
        let id = cx.entity_id().as_u64();
        self.h
            .links
            .update(cx, |l, cx| l.chain_shows(id, wanted, cx));
    }

    /// What the options of the one shown are priced for.
    fn priced(&self, cx: &App) -> Option<Priced> {
        let on = self.one?.underlying()?;
        let now = now_ist();
        let live = &self.h.market.read(cx).live;
        let view = chain_view::build_live(live, on, None, NEAR, now)?;
        let expiry = view.expiry.date();
        Some(Priced {
            iv: view.atm_iv()? * 100.0,
            expiry,
            days: weekdays_until(now.date(), expiry),
        })
    }

    /// What they are priced for by strike and expiry.
    fn surface(&self, cx: &App) -> Option<Surface> {
        let live = &self.h.market.read(cx).live;
        surface_view::build(live, self.one?.underlying()?, &self.strikes, now_ist())
    }

    fn set_link(&mut self, link: LinkColour, cx: &mut Context<'_, Self>) {
        if link != self.link {
            self.link = link;
            self.followed = None;
            self.h.save.update(cx, |_, cx| cx.notify());
            self.follow(cx);
        }
    }

    /// Shows the first one typed, here and on the widget's colour.
    fn show_one(&mut self, subject: Subject, cx: &mut Context<'_, Self>) {
        self.one = Some(subject);
        if self.link != LinkColour::Unlinked
            && let Some(instrument) = subject.instrument()
        {
            let link = self.link;
            self.h.links.update(cx, |l, cx| l.set(link, instrument, cx));
        }
        self.h.save.update(cx, |_, cx| cx.notify());
        self.follow(cx);
    }

    fn show_other(&mut self, subject: Subject, cx: &mut Context<'_, Self>) {
        self.other = Some(subject);
        self.h.save.update(cx, |_, cx| cx.notify());
        self.follow(cx);
    }

    /// The boxes it needs now: the first while no colour names one, and a
    /// pair's second always.
    fn boxes(&self) -> Vec<NotedField> {
        let mut boxes = Vec::new();
        if self.kind == Kind::Rotation {
            return boxes;
        }
        let pair = self.kind == Kind::Pairs;
        if self.link == LinkColour::Unlinked || self.one.is_none() {
            boxes.push(self.one_box.shown(ONE, pair.then_some(w::FIRST)));
        }
        if pair {
            boxes.push(self.other_box.shown(OTHER, Some(w::SECOND)));
        }
        boxes
    }

    /// Its name, else its code.
    fn named(&self, subject: Subject, cx: &App) -> String {
        subject
            .instrument()
            .filter(|_| matches!(subject, Subject::Share(_)))
            .and_then(|on| {
                self.h
                    .market
                    .read(cx)
                    .company(on)
                    .map(|n| n.trim().to_owned())
            })
            .unwrap_or_else(|| subject.code().to_owned())
    }

    fn page(&self, cx: &App) -> Page {
        let mut b = Builder::widget();
        if self.engine.read(cx).reader().is_none() {
            b.empty("nothing", w::NEEDS_ENGINE, w::NEEDS_ENGINE_DETAIL);
            return b.finish();
        }
        let listed = self.listed(cx);
        if self.kind == Kind::Pairs {
            let lists: Vec<(u32, String)> = self
                .h
                .watch
                .read(cx)
                .lists
                .lists
                .iter()
                .filter(|list| list.scan.is_none())
                .take(LISTS)
                .map(|list| (list.id, list.name.clone()))
                .collect();
            pages::pair_tabs(&mut b, &lists, listed.as_ref().map(|(id, _)| *id));
        }
        let boxes = if listed.is_some() {
            Vec::new()
        } else {
            self.boxes()
        };
        if !boxes.is_empty() {
            b.pair("boxes", boxes);
        }
        b.place(format!("{:?}{:?}", self.read_for, self.sector));
        let heading = match (self.kind, self.one, self.other) {
            (Kind::Rotation, ..) => None,
            _ if listed.as_ref().is_some_and(|(_, all)| all.len() < 2) => {
                b.empty("nothing", w::LIST_SHORT, w::LIST_SHORT_DETAIL);
                return b.finish();
            }
            _ if listed.is_some() => None,
            (_, None, _) => {
                b.empty("nothing", w::PICK, w::PICK_DETAIL);
                return b.finish();
            }
            (Kind::Pairs, Some(one), None) => {
                b.heading("who", &self.named(one, cx), None);
                b.empty("nothing", w::PICK_OTHER, w::PICK_OTHER_DETAIL);
                return b.finish();
            }
            (Kind::Pairs, Some(one), Some(other)) if one == other => {
                b.empty("nothing", w::SAME, w::PICK_OTHER_DETAIL);
                return b.finish();
            }
            (Kind::Pairs, Some(one), Some(other)) => {
                Some((one.code().to_owned(), Some(other.code().to_owned())))
            }
            (_, Some(one), _) => {
                let name = self.named(one, cx);
                let code = (name != one.code()).then(|| one.code().to_owned());
                Some((name, code))
            }
        };
        if let Some((name, aside)) = heading {
            b.heading("who", &name, aside);
        }
        if self.kind == Kind::Volatility {
            pages::volatility_tabs(&mut b, self.by_strike);
            if self.by_strike {
                if self.one.and_then(Subject::underlying).is_some() {
                    pages::surface(&mut b, self.surface(cx).as_ref());
                } else {
                    b.empty("why", w::WITHOUT_OPTIONS, w::WITHOUT_OPTIONS_DETAIL);
                }
                return b.finish();
            }
        }
        match &self.studied {
            Studied::Reading => {
                b.empty("why", w::READING, w::READING_DETAIL);
            }
            Studied::Later => {
                b.empty("why", w::LATER, w::LATER_DETAIL);
            }
            Studied::Never(code) => {
                b.empty("why", &w::never(code), w::NEVER_DETAIL);
            }
            Studied::TooNew => {
                b.empty("why", w::TOO_NEW, w::TOO_NEW_DETAIL);
            }
            Studied::Seasons(of) => pages::seasons(&mut b, of, self.by_day, self.at()),
            Studied::Swings(of) => pages::cone(&mut b, of, self.priced(cx)),
            Studied::Pair(of) => {
                if let (Some(one), Some(other)) = (&self.one, &self.other) {
                    pages::pair(&mut b, one.code(), other.code(), of);
                }
            }
            Studied::Together(of) => {
                pages::together(&mut b, of, listed.map_or(0, |(_, all)| all.len()));
            }
            Studied::Sectors(of) => pages::rotation(&mut b, of, self.sector.as_deref()),
        }
        b.finish()
    }

    /// The month or weekday looked at: today's until another is chosen.
    fn at(&self) -> usize {
        self.at.unwrap_or_else(|| {
            let today = now_ist().date();
            if self.by_day {
                // At the weekend, the Monday to come.
                match usize::from(today.weekday().number_days_from_monday()) {
                    day @ 0..=4 => day,
                    _ => 0,
                }
            } else {
                usize::from(u8::from(today.month())) - 1
            }
        })
    }

    fn press(&mut self, id: &str) {
        match id {
            press::MONTHS | press::WEEKDAYS => {
                self.by_day = id == press::WEEKDAYS;
                self.at = None;
            }
            press::BEFORE => self.at = Some(self.at().saturating_sub(1)),
            press::AFTER => {
                let last = if self.by_day { 4 } else { 11 };
                self.at = Some((self.at() + 1).min(last));
            }
            press::SECTORS => self.sector = None,
            press::TWO => self.list = None,
            press::PAST | press::SURFACE => self.by_strike = id == press::SURFACE,
            _ => {
                if let Some(code) = id.strip_prefix(press::SECTOR) {
                    self.sector = Some(code.to_owned());
                } else if let Some(id) = id.strip_prefix(press::LIST) {
                    self.list = id.parse().ok();
                }
            }
        }
    }
}

impl ScreenPanel for StudyPanel {
    fn on_show(&mut self) -> Option<&mut OnShow> {
        Some(&mut self.on_show)
    }

    fn screen(&self, cx: &App) -> Screen {
        Screen::Page(Box::new(self.page(cx)))
    }

    fn act(&mut self, action: Action, _: &mut Window, cx: &mut Context<'_, Self>) {
        if let Some(subject) = self.one_box.act(ONE, &action) {
            self.show_one(subject, cx);
        }
        if let Some(subject) = self.other_box.act(OTHER, &action) {
            self.show_other(subject, cx);
        }
        if let Action::Press { id } = &action {
            self.press(id);
            if matches!(id.as_str(), press::PAST | press::SURFACE) {
                self.stream(cx);
                self.h.save.update(cx, |_, cx| cx.notify());
            } else if id == press::TWO || id.starts_with(press::LIST) {
                self.h.save.update(cx, |_, cx| cx.notify());
                self.follow(cx);
            }
        }
        cx.notify();
    }
}

impl EventEmitter<PanelEvent> for StudyPanel {}
impl Focusable for StudyPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}
impl BasePanel for StudyPanel {
    fn panel_name(&self) -> &'static str {
        self.kind.name()
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        let named = |subject: Option<Subject>| {
            subject.map(|subject| match subject {
                Subject::Share(share) => share.key(),
                Subject::Index(index) => index.code.to_owned(),
            })
        };
        let mut saved = serde_json::json!({
            "one": named(self.one), "other": named(self.other),
        });
        if self.by_strike {
            saved["by_strike"] = true.into();
        }
        if let Some(list) = self.list {
            saved["list"] = list.into();
        }
        state.info = PanelInfo::panel(super::with_link(saved, self.link));
        state
    }
}
impl Panel for StudyPanel {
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
        if self.kind == Kind::Rotation {
            return menu;
        }
        let this = cx.entity().downgrade();
        super::link_menu(menu, self.link, move |link, cx| {
            let _ = this.update(cx, |p, cx| p.set_link(link, cx));
        })
    }
}

impl Render for StudyPanel {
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
    use super::*;
    use time::macros::date;

    fn subject(text: &str) -> Subject {
        Subject::typed(text).expect(text)
    }

    #[::core::prelude::v1::test]
    fn a_code_names_an_index_or_a_share() {
        assert_eq!(subject("nifty it").key(), "NSE_INDEX:NIFTYIT");
        assert_eq!(subject("SENSEX").key(), "BSE_INDEX:SENSEX");
        assert_eq!(subject("bse:tcs").key(), "BSE:TCS");
        assert_eq!(subject("TCS").key(), "NSE:TCS");
        assert_eq!(Subject::typed("not a code"), None);
        // A colour carries a share and an index with a future.
        assert_eq!(Subject::of(Instrument::NIFTY_FUT), Some(subject("NIFTY")));
        for code in ["BANKNIFTY", "RELIANCE"] {
            let shown = subject(code).instrument().expect("on a colour");
            assert_eq!(Subject::of(shown), Some(subject(code)));
        }
        assert_eq!(subject("NIFTYIT").instrument(), None);
    }

    #[::core::prelude::v1::test]
    fn every_sector_is_an_index_the_engine_knows() {
        for (code, _) in w::SECTORS {
            assert_eq!(resolve_index(code).map(|index| index.code), Some(code));
        }
    }

    #[::core::prelude::v1::test]
    fn an_index_has_no_open_interest_and_still_reads() {
        let candles: Vec<PastCandle> = serde_json::from_value(serde_json::json!([
            [
                "2026-12-29T00:00:00+05:30",
                "1",
                "3",
                "1",
                "2.5",
                null,
                null
            ],
            ["2026-12-30T00:00:00+05:30", "0", "0", "0", "0", "10", "0"],
        ]))
        .expect("candles");
        // A close of nothing is no price.
        let read = closes(&candles);
        assert_eq!(read.len(), 1);
        assert_eq!(read[0].day, date!(2026 - 12 - 29));
    }

    #[::core::prelude::v1::test]
    fn an_expiry_is_counted_in_weekdays() {
        let friday = date!(2027 - 01 - 01);
        assert_eq!(weekdays_until(friday, friday), 1);
        assert_eq!(weekdays_until(friday, date!(2027 - 01 - 05)), 2);
        assert_eq!(weekdays_until(friday, date!(2027 - 01 - 08)), 5);
    }

    /// `count` days that rise a little and swing.
    fn days(count: i64, swing: f64) -> Days {
        Days::Read(
            (0..count)
                .filter_map(|n| {
                    let day = date!(2024 - 01 - 01) + time::Duration::days(n);
                    #[expect(clippy::cast_precision_loss, reason = "a small count")]
                    let at = n as f64;
                    (!matches!(day.weekday(), Weekday::Saturday | Weekday::Sunday)).then(|| Close {
                        day,
                        price: 100.0 + at * 0.05 + (at * swing).sin() * 4.0,
                    })
                })
                .collect(),
        )
    }

    #[::core::prelude::v1::test]
    fn what_is_not_read_is_said_before_any_figure() {
        let today = date!(2026 - 12 - 30);
        let (one, other) = (subject("TCS"), subject("INFY"));
        let both = [one, other];
        let mut read = BTreeMap::new();
        let of = |read: &BTreeMap<_, _>| study(Kind::Pairs, &both, read, today);
        assert_eq!(of(&read), Studied::Reading);
        read.insert(one.key(), days(400, 0.3));
        read.insert(other.key(), Days::Later);
        assert_eq!(of(&read), Studied::Later);
        read.insert(other.key(), Days::Never);
        assert_eq!(of(&read), Studied::Never("INFY".into()));
        read.insert(other.key(), days(20, 0.2));
        assert_eq!(of(&read), Studied::TooNew);
        read.insert(other.key(), days(400, 0.2));
        assert!(matches!(of(&read), Studied::Pair(_)));
        assert!(matches!(
            study(Kind::Seasonality, &[one], &read, today),
            Studied::Seasons(_)
        ));
        assert!(matches!(
            study(Kind::Volatility, &[one], &read, today),
            Studied::Swings(_)
        ));
    }

    #[::core::prelude::v1::test]
    fn sectors_not_read_are_left_out_of_the_rest() {
        let mut read = BTreeMap::new();
        assert_eq!(sectors(&read), Studied::Reading);
        read.insert(subject("NIFTY").key(), days(900, 0.05));
        // No sector at all is a failure, not an empty page.
        assert_eq!(sectors(&read), Studied::Later);
        read.insert(subject("NIFTYIT").key(), days(900, 0.31));
        let Studied::Sectors(all) = sectors(&read) else {
            panic!("no sectors");
        };
        let with_weeks: Vec<_> = all.iter().filter(|s| !s.weeks.is_empty()).collect();
        assert_eq!(with_weeks.len(), 1);
        assert_eq!(with_weeks[0].name, "IT");
    }

    #[::core::prelude::v1::test]
    fn a_list_shows_who_moves_together_and_names_who_is_left_out() {
        let wanted = ["TCS", "INFY", "ITC", "NEWCO", "GONE"].map(subject);
        let mut read = BTreeMap::new();
        assert_eq!(together(&wanted, &read), Studied::Reading);
        read.insert(wanted[0].key(), days(400, 0.3));
        read.insert(wanted[1].key(), days(400, 0.3));
        read.insert(wanted[2].key(), days(400, 0.9));
        read.insert(wanted[3].key(), days(20, 0.3));
        read.insert(wanted[4].key(), Days::Never);
        let Studied::Together(all) = together(&wanted, &read) else {
            panic!("no table");
        };
        assert_eq!(all.codes, ["TCS", "INFY", "ITC"]);
        assert_eq!(all.without, ["GONE", "NEWCO"]);
        let same = all.agree[0][1].expect("same moves");
        assert!((same - 1.0).abs() < 1e-9);
        assert_eq!(all.agree[0][0], None, "not with itself");
        assert_eq!(all.agree[0][2], all.agree[2][0]);
        assert!(all.agree[0][2].expect("other moves") < 0.5);
        // None of them read is a failure, not an empty table.
        let later = wanted.iter().map(|s| (s.key(), Days::Later)).collect();
        assert_eq!(together(&wanted, &later), Studied::Later);
    }
}
