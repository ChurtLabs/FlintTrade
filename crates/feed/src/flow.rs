//! What traded at each price, minute by minute, and the best five prices as
//! they stood: order flow, kept for the instruments whose five levels stream.
//!
//! The broker sends prices and the day's running volume, not each trade. So
//! one entry here is what the volume grew by between two updates, at the
//! last price of the later one. Who was the hurried side is worked out: at
//! or above the offer that stood before, somebody bought; at or below the
//! bid, somebody sold; between them, a price above the one before counts as
//! bought and one below as sold, and an unchanged one as whatever came
//! before it. These are estimates, and a client must say so.
//!
//! What traded while the instrument was not streaming is added up in
//! [`Flow::missed`], and belongs to no price.

use std::collections::{BTreeMap, VecDeque};

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use time::{Date, Time};

use crate::model::{DepthLevel, Detail, InstrumentId, Quote};

/// The most instruments kept; the one quiet the longest makes room.
pub const MOST: usize = 40;
/// The most trades kept, newest first.
pub const TRADES: usize = 300;
/// The most pictures of the five levels kept.
pub const BOOKS: usize = 360;
/// How many seconds one picture of the five levels stands for.
pub const BOOK_SECONDS: u8 = 5;

/// Who was in the hurry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hurried {
    /// The buyer took what was offered.
    Buyer,
    /// The seller took what was bid.
    Seller,
}

/// What traded, split by who was in the hurry.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Traded {
    /// Units bought at the offer.
    pub bought: u64,
    /// Units sold at the bid.
    pub sold: u64,
    /// Units nothing tells of.
    pub unsure: u64,
}

impl Traded {
    /// All of it.
    #[must_use]
    pub const fn total(self) -> u64 {
        self.bought
            .saturating_add(self.sold)
            .saturating_add(self.unsure)
    }

    /// How many more were bought than sold; below zero, sold than bought.
    #[must_use]
    pub fn difference(self) -> i64 {
        let units = |count| i64::try_from(count).unwrap_or(i64::MAX);
        units(self.bought).saturating_sub(units(self.sold))
    }

    fn add(&mut self, units: u64, hurried: Option<Hurried>) {
        let part = match hurried {
            Some(Hurried::Buyer) => &mut self.bought,
            Some(Hurried::Seller) => &mut self.sold,
            None => &mut self.unsure,
        };
        *part = part.saturating_add(units);
    }

    fn take(&mut self, other: Self) {
        self.add(other.bought, Some(Hurried::Buyer));
        self.add(other.sold, Some(Hurried::Seller));
        self.add(other.unsure, None);
    }
}

/// What traded between two updates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Print {
    /// The last of its trades.
    pub at: IstDateTime,
    /// The price then.
    pub price: Decimal,
    /// Units.
    pub units: u64,
    /// Who was in the hurry, where it can be told.
    pub hurried: Option<Hurried>,
}

/// The best five prices as they stood.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    /// When, to [`BOOK_SECONDS`].
    pub at: IstDateTime,
    /// The levels, best first.
    pub levels: Vec<DepthLevel>,
}

/// One stretch of time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stretch {
    /// Its start.
    pub from: Time,
    /// All that traded in it.
    pub traded: Traded,
    /// How many more were bought than sold since the count began, at its
    /// end.
    pub running: i64,
    /// What traded at each of [`Footprint::prices`]; empty for a stretch
    /// too old to be shown by price.
    pub at_prices: Vec<Traded>,
}

/// What traded by price and time.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Footprint {
    /// How far each price reaches up.
    pub step: Decimal,
    /// The prices, highest first; each is the lowest of its step.
    pub prices: Vec<Decimal>,
    /// Every stretch something traded in, oldest first.
    pub stretches: Vec<Stretch>,
}

/// One stretch of [`Standing`]: the units on each of its prices.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Moment {
    /// Its start.
    pub from: Time,
    /// Units bid.
    pub bids: Vec<u64>,
    /// Units offered.
    pub offers: Vec<u64>,
}

/// The five levels over time.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Standing {
    /// How far each price reaches up.
    pub step: Decimal,
    /// The prices, highest first; each is the lowest of its step.
    pub prices: Vec<Decimal>,
    /// Oldest first.
    pub moments: Vec<Moment>,
}

/// One instrument's day so far.
#[derive(Debug, Clone)]
pub struct Flow {
    since: IstDateTime,
    seen: IstDateTime,
    total: u64,
    missed: u64,
    last: Option<Decimal>,
    hurried: Option<Hurried>,
    best: (Option<Decimal>, Option<Decimal>),
    minutes: BTreeMap<Time, BTreeMap<Decimal, Traded>>,
    trades: VecDeque<Print>,
    books: VecDeque<Picture>,
}

impl Flow {
    fn new(quote: &Quote, total: u64, now: IstDateTime) -> Self {
        Self {
            since: now,
            seen: now,
            total,
            missed: 0,
            last: quote.last_price,
            hurried: None,
            best: best(quote),
            minutes: BTreeMap::new(),
            trades: VecDeque::new(),
            books: VecDeque::new(),
        }
    }

    /// When the count began.
    #[must_use]
    pub const fn since(&self) -> IstDateTime {
        self.since
    }

    /// The last update.
    #[must_use]
    pub const fn seen(&self) -> IstDateTime {
        self.seen
    }

    /// Units that traded since the count began while nothing streamed.
    #[must_use]
    pub const fn missed(&self) -> u64 {
        self.missed
    }

    /// What traded, newest first.
    pub fn trades(&self) -> impl Iterator<Item = &Print> {
        self.trades.iter()
    }

    /// The five levels as they stood, oldest first.
    pub fn pictures(&self) -> impl Iterator<Item = &Picture> {
        self.books.iter()
    }

    /// The five levels over the newest `columns` stretches of `seconds`,
    /// each as it last stood in the stretch, on at most `rows` prices.
    #[must_use]
    pub fn standing(&self, seconds: u8, columns: usize, rows: usize) -> Standing {
        let seconds = seconds.max(1);
        let mut kept: BTreeMap<Time, &Picture> = BTreeMap::new();
        for picture in &self.books {
            let time = picture.at.time();
            let second = time.second() / seconds * seconds;
            let from = Time::from_hms(time.hour(), time.minute(), second).unwrap_or(time);
            kept.insert(from, picture);
        }
        while kept.len() > columns {
            kept.pop_first();
        }
        let mut seen: Vec<Decimal> = kept
            .values()
            .flat_map(|picture| &picture.levels)
            .flat_map(|level| [level.bid_price, level.ask_price])
            .flatten()
            .collect();
        seen.sort_unstable();
        seen.dedup();
        let step = step_for(&seen, rows);
        let prices = prices_of(&seen, step);
        let moments = kept
            .into_iter()
            .map(|(from, picture)| {
                let mut moment = Moment {
                    from,
                    bids: vec![0; prices.len()],
                    offers: vec![0; prices.len()],
                };
                for level in &picture.levels {
                    let bid = (level.bid_price, level.bid_quantity, &mut moment.bids);
                    let offer = (level.ask_price, level.ask_quantity, &mut moment.offers);
                    for (price, units, into) in [bid, offer] {
                        if let Some(at) = price.and_then(|price| row_of(&prices, price, step))
                            && let Some(cell) = into.get_mut(at)
                        {
                            *cell = cell.saturating_add(units);
                        }
                    }
                }
                moment
            })
            .collect();
        Standing {
            step,
            prices,
            moments,
        }
    }

    fn push(&mut self, quote: &Quote, total: u64, snapshot: bool, now: IstDateTime) {
        self.seen = now;
        // A smaller total is the broker's correction: counted from anew.
        let units = total.saturating_sub(self.total);
        self.total = total;
        if snapshot {
            self.missed = self.missed.saturating_add(units);
            // The price before is from another time: nothing follows from it.
            self.hurried = None;
        } else if units > 0
            && let (Some(price), Some(at)) = (quote.last_price, quote.last_traded_at)
            && at.date() == now.date()
        {
            self.hurried = self.who(price);
            self.trade(Print {
                at,
                price,
                units,
                hurried: self.hurried,
            });
        }
        self.last = quote.last_price.or(self.last);
        self.best = best(quote);
        self.picture(quote, now);
    }

    fn who(&self, price: Decimal) -> Option<Hurried> {
        let (bid, offer) = self.best;
        if offer.is_some_and(|offer| price >= offer) {
            return Some(Hurried::Buyer);
        }
        if bid.is_some_and(|bid| price <= bid) {
            return Some(Hurried::Seller);
        }
        match price.cmp(&self.last?) {
            std::cmp::Ordering::Greater => Some(Hurried::Buyer),
            std::cmp::Ordering::Less => Some(Hurried::Seller),
            std::cmp::Ordering::Equal => self.hurried,
        }
    }

    fn trade(&mut self, print: Print) {
        let minute = stretch_of(print.at.time(), 1);
        self.minutes
            .entry(minute)
            .or_default()
            .entry(print.price)
            .or_default()
            .add(print.units, print.hurried);
        self.trades.push_front(print);
        self.trades.truncate(TRADES);
    }

    fn picture(&mut self, quote: &Quote, now: IstDateTime) {
        let time = now.time();
        let second = time.second() / BOOK_SECONDS * BOOK_SECONDS;
        let at = Time::from_hms(time.hour(), time.minute(), second).unwrap_or(time);
        let picture = Picture {
            at: IstDateTime::new(now.date(), at),
            levels: quote.depth.clone(),
        };
        match self.books.back_mut() {
            Some(last) if last.at == picture.at => *last = picture,
            _ => {
                self.books.push_back(picture);
                if self.books.len() > BOOKS {
                    self.books.pop_front();
                }
            }
        }
    }

    /// What traded in stretches of `every` minutes; the newest `columns` of
    /// them by price too, on at most `rows` prices.
    #[must_use]
    pub fn footprint(&self, every: u8, columns: usize, rows: usize) -> Footprint {
        let mut stretches: BTreeMap<Time, BTreeMap<Decimal, Traded>> = BTreeMap::new();
        for (minute, prices) in &self.minutes {
            let into = stretches.entry(stretch_of(*minute, every)).or_default();
            for (price, traded) in prices {
                into.entry(*price).or_default().take(*traded);
            }
        }
        let first = stretches.len().saturating_sub(columns);
        let mut seen: Vec<Decimal> = stretches
            .values()
            .skip(first)
            .flat_map(|prices| prices.keys().copied())
            .collect();
        seen.sort_unstable();
        seen.dedup();
        let step = step_for(&seen, rows);
        let prices = prices_of(&seen, step);
        let mut running = 0_i64;
        let stretches = stretches
            .into_iter()
            .enumerate()
            .map(|(at, (from, traded))| {
                let mut all = Traded::default();
                let mut at_prices =
                    vec![Traded::default(); if at < first { 0 } else { prices.len() }];
                for (price, one) in traded {
                    all.take(one);
                    if let Some(row) = row_of(&prices, price, step)
                        && let Some(cell) = at_prices.get_mut(row)
                    {
                        cell.take(one);
                    }
                }
                running = running.saturating_add(all.difference());
                Stretch {
                    from,
                    traded: all,
                    running,
                    at_prices,
                }
            })
            .collect();
        Footprint {
            step,
            prices,
            stretches,
        }
    }
}

/// Every instrument's flow.
#[derive(Debug, Clone, Default)]
pub struct FlowBook {
    flows: BTreeMap<InstrumentId, Flow>,
}

impl FlowBook {
    /// Adds an update that carries the five levels and the day's volume;
    /// any other is passed over. A `snapshot` repeats what stood when the
    /// instrument was subscribed, and starts the count.
    pub fn push(&mut self, quote: &Quote, snapshot: bool, now: IstDateTime) {
        // An option of a chain carries its best bid and ask alone, and there are
        // hundreds of them: only the five levels say that somebody looks here.
        let five = quote.detail == Some(Detail::Depth) && !quote.depth.is_empty();
        let Some(total) = quote.volume.filter(|_| five) else {
            return;
        };
        if let Some(flow) = self
            .flows
            .get_mut(&quote.instrument)
            .filter(|flow| flow.since.date() == now.date())
        {
            flow.push(quote, total, snapshot, now);
            return;
        }
        let mut flow = Flow::new(quote, total, now);
        flow.picture(quote, now);
        self.flows.insert(quote.instrument.clone(), flow);
        if self.flows.len() > MOST
            && let Some(quiet) = self
                .flows
                .iter()
                .min_by_key(|(_, flow)| flow.seen)
                .map(|(instrument, _)| instrument.clone())
        {
            self.flows.remove(&quiet);
        }
    }

    /// The flow of `instrument` on `day`, if any was kept.
    #[must_use]
    pub fn of(&self, instrument: &InstrumentId, day: Date) -> Option<&Flow> {
        self.flows
            .get(instrument)
            .filter(|flow| flow.since.date() == day)
    }
}

fn best(quote: &Quote) -> (Option<Decimal>, Option<Decimal>) {
    let first = quote.depth.first();
    (
        first.and_then(|level| level.bid_price),
        first.and_then(|level| level.ask_price),
    )
}

/// The start of the stretch of `every` minutes `time` is in.
fn stretch_of(time: Time, every: u8) -> Time {
    let every = u16::from(every.max(1));
    let minute = (u16::from(time.hour()) * 60 + u16::from(time.minute())) / every * every;
    let part = |value: u16| u8::try_from(value).unwrap_or(0);
    Time::from_hms(part(minute / 60), part(minute % 60), 0).unwrap_or(time)
}

fn floor(price: Decimal, step: Decimal) -> Decimal {
    price
        .checked_div(step)
        .map_or(price, |steps| steps.floor() * step)
}

/// Which of `prices` the one at `price` falls on.
fn row_of(prices: &[Decimal], price: Decimal, step: Decimal) -> Option<usize> {
    let low = floor(price, step);
    prices.iter().position(|price| *price == low)
}

/// The smallest round number of the instrument's own price steps that puts
/// `seen` (rising) on at most `rows` prices.
fn step_for(seen: &[Decimal], rows: usize) -> Decimal {
    let own = seen
        .windows(2)
        .map(|two| two[1] - two[0])
        .min()
        .unwrap_or(Decimal::ONE);
    let (Some(low), Some(high)) = (seen.first(), seen.last()) else {
        return own;
    };
    let most = Decimal::from(rows.max(1));
    let mut size = own;
    loop {
        for times in [1, 2, 5] {
            let step = size * Decimal::from(times);
            let Some(apart) = (floor(*high, step) - floor(*low, step)).checked_div(step) else {
                return own;
            };
            if apart < most {
                return step;
            }
        }
        size *= Decimal::TEN;
    }
}

/// Every price from the highest of `seen` to the lowest, `step` apart.
fn prices_of(seen: &[Decimal], step: Decimal) -> Vec<Decimal> {
    let (Some(low), Some(high)) = (seen.first(), seen.last()) else {
        return Vec::new();
    };
    let (low, mut price) = (floor(*low, step), floor(*high, step));
    let mut prices = Vec::new();
    while price >= low {
        prices.push(price.normalize());
        price -= step;
    }
    prices
}
