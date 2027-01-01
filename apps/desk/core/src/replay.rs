//! A past day played again, minute by minute, and traded as if it were
//! going on.
//!
//! A [`Replay`] is a value in the desk's memory: the day's one-minute
//! candles as the engine kept them, how far they were shown, and an account
//! of its own. That account is a [`PracticeBook`], so its charges, margins
//! and order rules are the Practice account's, but it is never that account:
//! nothing here reaches the engine, a broker or the disk, and it is gone
//! when the replay is. This file therefore names no client, session or order
//! gate, and a test keeps it so.
//!
//! Only candles already shown can be seen from outside, so nothing tells
//! what comes next.
//!
//! ## How an order fills
//! - At the market: the last price shown, and [`SLIPPAGE`] against the
//!   trader, as in Practice. An option, which takes no market order, goes as
//!   a limit just past the last price and fills at that price.
//! - One that rests: a candle says where the price went within its minute,
//!   but not in which order. It is taken to open, go to one end, then to the
//!   other, then to its close. The end that hurts an open position comes
//!   first; with none open, the end nearer to the opening price. Each
//!   resting order is met at its own price on the way, or at the opening
//!   price when a stop was jumped over.
//! - One that only makes the position smaller can never turn it round: it is
//!   cut to what is open, or cancelled when nothing is.
//!
//! When the day ends, what is open is closed at its last price.

use flinttrade_core::Decimal;
use flinttrade_core::codes::{OrderType, Side};
use flinttrade_core::instrument::commodity::Dated;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::expiry_history::{monthly_expiry, next_weekly_expiry};
use flinttrade_core::orders::tick::{TickRounding, round_to_tick};
use flinttrade_core::practice::PlaceRequest;
use flinttrade_core::practice::config::PracticeConfig;
use flinttrade_core::practice::margin::is_future_position;
use flinttrade_core::practice::{
    PracticeBook, PracticeOrder, PracticePosition, PracticeStatus, PriceSource, Refusal,
};
use flinttrade_view::engine::PastCandle;
use time::{Date, Time, Weekday};

use crate::candles::Candle;
use crate::live::book::Contract;
use crate::practice_order::{limit_way, market_limit};

/// What a market fill gives away against the trader: 0.1% of the price, as
/// in Practice.
pub const SLIPPAGE: Decimal = Decimal::from_parts(1, 0, 0, false, 3);

/// About how much of a contract's worth a broker blocks for a future, or an
/// option sold: 15%. The real margin of a past day is not kept anywhere.
pub const MARGIN_SHARE: Decimal = Decimal::from_parts(15, 0, 0, false, 2);

/// The step a price moves in when the engine named none.
const LEAST_STEP: Decimal = Decimal::from_parts(5, 0, 0, false, 2);

/// What is traded: the contract the engine named.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Traded {
    /// FlintTrade's symbol.
    pub symbol: String,
    /// The exchange segment.
    pub exchange: &'static str,
    /// Units in one lot; 1 for a share.
    pub lot_size: u32,
    /// An option's strike; `None` for a share or a future.
    pub strike: Option<Decimal>,
    /// The step its prices move in, when the engine named one.
    pub price_step: Option<Decimal>,
}

impl Traded {
    /// `contract`, an option's at `strike`.
    #[must_use]
    pub fn new(contract: &Contract, strike: Option<Decimal>) -> Self {
        Self {
            symbol: contract.symbol.clone(),
            exchange: contract.exchange,
            lot_size: contract.lot_size.max(1),
            strike: strike.filter(|_| contract.option),
            price_step: contract.price_step,
        }
    }

    /// Whether `side` blocks [`MARGIN_SHARE`] of the worth rather than the
    /// price: a future, or an option sold.
    #[must_use]
    pub fn estimated(&self, side: Side) -> bool {
        is_future_position(&self.symbol, self.exchange)
            || (self.strike.is_some() && side == Side::Sell)
    }

    /// What one unit opened at `price` blocks: a commodity's own share of
    /// its worth where FlintTrade knows it, [`MARGIN_SHARE`] for other
    /// contracts, and the whole price of a share.
    fn unit_margin(&self, side: Side, price: Decimal) -> Option<Decimal> {
        if !self.estimated(side) {
            return Some(price);
        }
        let worth = self.strike.unwrap_or(price);
        let block = match Dated::read(self.exchange, &self.symbol) {
            Some(dated) => dated.commodity.unit_margin(worth)?,
            None => worth.checked_mul(MARGIN_SHARE)?,
        };
        // An option's seller also leaves its price behind.
        let left = self.strike.map_or(Decimal::ZERO, |_| price);
        block.checked_add(left)
    }

    /// `price` on a whole step, moved the given `way`.
    fn on_step(&self, price: Decimal, way: TickRounding) -> Decimal {
        self.price_step
            .and_then(|step| round_to_tick(price, step, way).ok().map(|on| on.max(step)))
            .unwrap_or(price)
    }
}

/// How an order is priced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How {
    /// At the last price shown.
    Market,
    /// At this price or better.
    Limit(Decimal),
    /// At the market once the price gets to this one.
    Stop(Decimal),
}

/// Why an order is not taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// The day is over.
    Ended,
    /// No lots were given, or too many.
    NoLots,
    /// A stop on this side would go off at once: one to buy belongs above
    /// the last price, one to sell below it.
    StopSide(Side),
    /// The account's own reason.
    Book(Refusal),
}

/// What the day came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Summary {
    /// Before charges, what is open counted at the last price.
    pub gross: Decimal,
    /// Estimated charges.
    pub charges: Decimal,
    /// After charges.
    pub net: Decimal,
    /// Trades finished: from nothing held to nothing held.
    pub trades: usize,
    /// Those that made money after charges.
    pub won: usize,
    /// Those that did not.
    pub lost: usize,
}

/// The days of `candles` that can be played: those with at least two
/// one-minute candles, oldest first.
#[must_use]
pub fn days(candles: &[PastCandle]) -> Vec<Date> {
    let mut out: Vec<(Date, usize)> = Vec::new();
    for candle in candles {
        let day = candle.0.date();
        match out.last_mut() {
            Some((last, count)) if *last == day => *count += 1,
            _ => out.push((day, 1)),
        }
    }
    out.retain(|(_, count)| *count >= 2);
    out.into_iter().map(|(day, _)| day).collect()
}

/// Which of `days` contracts on `underlying` expired on, at `exchange`
/// (`NFO` or `BFO`): weekly or monthly. A weekday missing among `days` was a
/// holiday, which moves an expiry to the day before.
#[must_use]
pub fn expiry_days(days: &[Date], underlying: &str, exchange: &str) -> Vec<Date> {
    let (Some(first), Some(last)) = (days.first(), days.last()) else {
        return Vec::new();
    };
    let mut holidays = Vec::new();
    let mut day = *first;
    while day < *last {
        let weekend = matches!(day.weekday(), Weekday::Saturday | Weekday::Sunday);
        if !weekend && !days.contains(&day) {
            holidays.push(day);
        }
        let Some(next) = day.next_day() else { break };
        day = next;
    }
    let expires = |day: &Date| {
        let weekly = next_weekly_expiry(underlying, exchange, *day, &holidays);
        let monthly = monthly_expiry(underlying, exchange, day.year(), day.month(), &holidays);
        [weekly, monthly]
            .into_iter()
            .any(|expiry| expiry.ok().flatten() == Some(*day))
    };
    days.iter().copied().filter(expires).collect()
}

/// A past day being played.
#[derive(Debug, Clone)]
pub struct Replay {
    traded: Traded,
    day: Date,
    /// The day's candles, those not shown yet among them.
    minutes: Vec<PastCandle>,
    /// How many of them were shown.
    shown: usize,
    /// What the chart draws: the days before, then the candles shown.
    candles: Vec<Candle>,
    book: PracticeBook,
    ended: bool,
}

impl Replay {
    /// `day` of `candles`, one-minute candles oldest first, from its first
    /// minute. The days before it are shown from the start and later ones
    /// never. `None` when the day has nothing to play.
    #[must_use]
    pub fn new(traded: Traded, candles: &[PastCandle], day: Date) -> Option<Self> {
        let mut book = PracticeBook::new(PracticeConfig::default()).ok()?;
        book.slippage = SLIPPAGE;
        let whole = |candle: &&PastCandle| candle.3 > Decimal::ZERO;
        let minutes: Vec<PastCandle> = candles
            .iter()
            .filter(|candle| candle.0.date() == day)
            .filter(whole)
            .cloned()
            .collect();
        if minutes.len() < 2 {
            return None;
        }
        let before = candles.iter().filter(|candle| candle.0.date() < day);
        let mut replay = Self {
            traded,
            day,
            candles: before.filter(whole).map(Candle::from).collect(),
            minutes,
            shown: 0,
            book,
            ended: false,
        };
        replay.step();
        Some(replay)
    }

    /// The same day from its first minute, with a new account.
    #[must_use]
    pub fn again(&self) -> Self {
        let mut again = self.clone();
        let days_before = self.candles.len() - self.shown;
        again.candles.truncate(days_before);
        again.shown = 0;
        again.ended = false;
        if let Ok(mut book) = PracticeBook::new(PracticeConfig::default()) {
            book.slippage = SLIPPAGE;
            again.book = book;
        }
        again.step();
        again
    }

    /// The day played.
    #[must_use]
    pub const fn day(&self) -> Date {
        self.day
    }

    /// What is traded.
    #[must_use]
    pub const fn traded(&self) -> &Traded {
        &self.traded
    }

    /// The candles shown, the days before among them, oldest first.
    #[must_use]
    pub fn candles(&self) -> &[Candle] {
        &self.candles
    }

    /// How many of the day's minutes were shown, and how many there are.
    #[must_use]
    pub const fn shown(&self) -> (usize, usize) {
        (self.shown, self.minutes.len())
    }

    /// The newest minute shown. There always is one.
    fn newest(&self) -> &PastCandle {
        &self.minutes[self.shown.clamp(1, self.minutes.len()) - 1]
    }

    /// The last price shown.
    #[must_use]
    pub fn last(&self) -> Decimal {
        self.newest().4
    }

    /// The time it is in the replay: the end of the newest minute shown.
    #[must_use]
    pub fn clock(&self) -> IstDateTime {
        let end = self.newest().0.unix_millis() + 60_000;
        IstDateTime::from_unix_millis(end).unwrap_or(self.newest().0)
    }

    /// Whether the day is over.
    #[must_use]
    pub const fn ended(&self) -> bool {
        self.ended
    }

    /// The replay's own account.
    #[must_use]
    pub const fn book(&self) -> &PracticeBook {
        &self.book
    }

    /// What is held, when anything is.
    #[must_use]
    pub fn position(&self) -> Option<&PracticePosition> {
        self.book.positions.iter().find(|p| p.net_qty != 0)
    }

    /// The orders waiting for their price, oldest first.
    #[must_use]
    pub fn resting(&self) -> Vec<&PracticeOrder> {
        let waits = |order: &&PracticeOrder| order.status == PracticeStatus::Pending;
        self.book.orders.iter().filter(waits).collect()
    }

    /// Shows the next minute and fills what it meets. The day's last minute
    /// ends it. `false` when it had ended.
    pub fn step(&mut self) -> bool {
        if self.ended {
            return false;
        }
        let Some(minute) = self.minutes.get(self.shown).cloned() else {
            return false;
        };
        self.shown += 1;
        self.candles.push(Candle::from(&minute));
        self.play(&minute);
        if self.shown == self.minutes.len() {
            self.finish();
        }
        true
    }

    /// Plays on until it is `time`, or the day ends.
    pub fn run_to(&mut self, time: Time) {
        while !self.ended && self.clock().date() == self.day && self.clock().time() < time {
            self.step();
        }
    }

    /// Takes the account through one minute's prices.
    fn play(&mut self, minute: &PastCandle) {
        let PastCandle(time, open, high, low, close, ..) = *minute;
        let held = self.position().map_or(0, |p| p.net_qty);
        let low_first = match held {
            0 => open - low <= high - open,
            held => held > 0,
        };
        let (first, second) = if low_first { (low, high) } else { (high, low) };
        self.tick(open, time);
        let mut at = open;
        for next in [first, second, close] {
            for level in self.levels(at, next) {
                self.tick(level, time);
            }
            self.tick(next, time);
            at = next;
        }
    }

    /// The resting orders' prices strictly between `from` and `to`, in the
    /// order the price meets them.
    fn levels(&self, from: Decimal, to: Decimal) -> Vec<Decimal> {
        let (low, high) = (from.min(to), from.max(to));
        let mut levels: Vec<Decimal> = self
            .resting()
            .into_iter()
            .flat_map(|order| [order.price, order.trigger_price])
            .filter(|level| low < *level && *level < high)
            .collect();
        levels.sort_unstable();
        levels.dedup();
        if to < from {
            levels.reverse();
        }
        levels
    }

    fn tick(&mut self, price: Decimal, at: IstDateTime) {
        let Traded {
            symbol, exchange, ..
        } = &self.traded;
        self.book.process_tick(exchange, symbol, price, at);
    }

    /// Places an order for `lots`; answers its number. One that only makes
    /// the position smaller can only do that, however long it rests.
    ///
    /// # Errors
    ///
    /// [`Refused`]; nothing was placed.
    pub fn place(&mut self, side: Side, lots: u32, how: How) -> Result<u64, Refused> {
        if self.ended {
            return Err(Refused::Ended);
        }
        let units = i64::from(lots)
            .checked_mul(i64::from(self.traded.lot_size))
            .filter(|units| *units > 0)
            .ok_or(Refused::NoLots)?;
        let now = self.clock();
        let order = self.request(side, units, how)?;
        let placed = self.book.place(&order, now).map_err(Refused::Book)?;
        // An order filled at the price shown is worth that price at once.
        self.mark();
        Ok(placed.order_id)
    }

    /// The order as the account takes it.
    fn request(&self, side: Side, units: i64, how: How) -> Result<PlaceRequest, Refused> {
        let last = self.last();
        let option = self.traded.strike.is_some();
        let Traded {
            symbol, exchange, ..
        } = &self.traded;
        let mut order = PlaceRequest::market(symbol, exchange, side, units, last);
        order.price_source = Some(PriceSource::Ltp);
        let past = |price: Decimal| {
            let step = self.traded.price_step.unwrap_or(LEAST_STEP);
            market_limit(side, price, step).unwrap_or(price)
        };
        match how {
            How::Market if !option => {}
            How::Market | How::Limit(_) => {
                order.order_type = OrderType::Limit;
                order.price = match how {
                    How::Limit(price) => self.traded.on_step(price, limit_way(side)),
                    _ => past(last),
                };
                order.fill_price =
                    self.book
                        .crossing_fill(exchange, symbol, side, order.price, last);
            }
            How::Stop(at) => {
                let at = self.traded.on_step(at, TickRounding::Nearest);
                let waits = match side {
                    Side::Buy => at > last,
                    Side::Sell => at < last,
                };
                if !waits {
                    return Err(Refused::StopSide(side));
                }
                order.trigger_price = at;
                (order.order_type, order.price) = if option {
                    (OrderType::StopLimit, past(at))
                } else {
                    (OrderType::StopMarket, Decimal::ZERO)
                };
            }
        }
        order.exit_only = self.book.reduces(&order);
        if self.book.margin_units(&order) > 0 {
            let price = match how {
                How::Market => last,
                How::Limit(price) | How::Stop(price) => price,
            };
            order.unit_margin = self.traded.unit_margin(side, price);
        }
        Ok(order)
    }

    fn mark(&mut self) {
        let (price, now) = (self.last(), self.clock());
        for position in &mut self.book.positions {
            if position.net_qty != 0 {
                position.unrealised_pnl =
                    (price - position.avg_price) * Decimal::from(position.net_qty);
                position.last_mark = Some(price);
                position.updated_at = now;
            }
        }
    }

    /// Cancels the resting order `id`.
    ///
    /// # Errors
    ///
    /// The account's refusal when it is not resting.
    pub fn cancel(&mut self, id: u64) -> Result<(), Refused> {
        let now = self.clock();
        self.book.cancel(id, now).map_err(Refused::Book)
    }

    /// Cancels every resting order, then closes what is open at the last
    /// price shown.
    ///
    /// # Errors
    ///
    /// The account's refusal; the orders stay cancelled.
    pub fn close(&mut self) -> Result<(), Refused> {
        if self.ended {
            return Err(Refused::Ended);
        }
        self.square_off()
    }

    fn square_off(&mut self) -> Result<(), Refused> {
        let now = self.clock();
        self.book.cancel_all(now);
        let Some(net) = self.position().map(|p| p.net_qty) else {
            return Ok(());
        };
        let side = if net > 0 { Side::Sell } else { Side::Buy };
        let order = self.request(side, net.saturating_abs(), How::Market)?;
        self.book.place(&order, now).map_err(Refused::Book)?;
        Ok(())
    }

    /// Ends the day here: cancels what rests and closes what is open at the
    /// last price shown. Nothing can be traded after it.
    pub fn finish(&mut self) {
        // A closing order at a price that was traded is not refused; were it
        // ever, the position stays in the summary at that price.
        if self.square_off().is_err() {
            self.mark();
        }
        self.ended = true;
    }

    /// What the day has come to so far.
    #[must_use]
    pub fn summary(&self) -> Summary {
        let pnl = self.book.pnl();
        let results = self.results();
        let won = results.iter().filter(|net| **net > Decimal::ZERO).count();
        Summary {
            gross: pnl.gross,
            charges: pnl.charges,
            net: pnl.net,
            trades: results.len(),
            won,
            lost: results.len() - won,
        }
    }

    /// What each finished trade made after charges, from nothing held to
    /// nothing held. A fill that turns the position round ends one trade
    /// and begins the next, its charges shared by the units.
    fn results(&self) -> Vec<Decimal> {
        let mut out = Vec::new();
        let (mut net, mut cash) = (0_i64, Decimal::ZERO);
        for trade in &self.book.trades {
            let units = i64::try_from(trade.quantity).unwrap_or(i64::MAX);
            let signed = match trade.side {
                Side::Buy => units,
                Side::Sell => -units,
            };
            let each = trade.charges.total() / Decimal::from(units.max(1));
            let closes = if (net > 0) == (signed > 0) {
                0
            } else {
                signed.signum() * units.min(net.abs())
            };
            for part in [closes, signed - closes] {
                if part == 0 {
                    continue;
                }
                cash -= Decimal::from(part) * trade.price;
                cash -= each * Decimal::from(part.abs());
                net += part;
                if net == 0 {
                    out.push(std::mem::take(&mut cash));
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::Month;

    fn day(day: u8) -> Date {
        Date::from_calendar_date(2026, Month::December, day).expect("day")
    }

    fn dec(text: &str) -> Decimal {
        text.parse().expect("a decimal")
    }

    /// One-minute candles from 9:15, each `open high low close`.
    fn minutes(on: Date, rows: &[&str]) -> Vec<PastCandle> {
        let open = IstDateTime::new(on, Time::from_hms(9, 15, 0).expect("time"));
        rows.iter()
            .enumerate()
            .map(|(k, row)| {
                let p: Vec<Decimal> = row.split(' ').map(dec).collect();
                let at = open.unix_millis() + i64::try_from(k).expect("few") * 60_000;
                let at = IstDateTime::from_unix_millis(at).expect("a time");
                PastCandle(at, p[0], p[1], p[2], p[3], dec("100"), Decimal::ZERO)
            })
            .collect()
    }

    fn share() -> Traded {
        Traded {
            symbol: "RELIANCE".to_owned(),
            exchange: "NSE",
            lot_size: 1,
            strike: None,
            price_step: Some(dec("0.05")),
        }
    }

    fn future() -> Traded {
        Traded {
            symbol: "NIFTY29DEC26FUT".to_owned(),
            exchange: "NFO",
            lot_size: 65,
            strike: None,
            price_step: Some(dec("0.05")),
        }
    }

    fn option() -> Traded {
        Traded {
            symbol: "NIFTY29DEC2624000CE".to_owned(),
            exchange: "NFO",
            lot_size: 65,
            strike: Some(dec("24000")),
            price_step: Some(dec("0.05")),
        }
    }

    fn replay(traded: Traded, rows: &[&str]) -> Replay {
        Replay::new(traded, &minutes(day(28), rows), day(28)).expect("a day")
    }

    fn held(replay: &Replay) -> i64 {
        replay.position().map_or(0, |p| p.net_qty)
    }

    fn fills(replay: &Replay) -> Vec<(Side, u64, Decimal)> {
        let trades = replay.book().trades.iter();
        trades.map(|t| (t.side, t.quantity, t.price)).collect()
    }

    #[test]
    fn only_what_was_shown_can_be_seen() {
        let mut all = minutes(day(24), &["90 91 89 90", "90 92 90 91"]);
        all.extend(minutes(
            day(28),
            &["100 101 99 100", "100 200 100 150", "150 151 10 20"],
        ));
        let mut replay = Replay::new(share(), &all, day(28)).expect("a day");
        // The day before is there from the start, and its own first minute.
        let closes = |r: &Replay| r.candles().iter().map(|c| c.close).collect::<Vec<_>>();
        assert_eq!(closes(&replay), [90.0, 91.0, 100.0]);
        assert_eq!(replay.last(), dec("100"));
        assert_eq!(replay.clock().time(), Time::from_hms(9, 16, 0).expect("t"));
        assert_eq!(replay.shown(), (1, 3));
        assert!(replay.step());
        assert_eq!(closes(&replay), [90.0, 91.0, 100.0, 150.0]);
        assert!(!replay.ended());
        assert!(replay.step());
        assert!(replay.ended());
        assert!(!replay.step(), "the day is over");
    }

    #[test]
    fn a_day_is_offered_only_when_there_is_something_to_play() {
        let mut all = minutes(day(24), &["90 91 89 90", "90 92 90 91"]);
        all.extend(minutes(day(25), &["90 91 89 90"]));
        all.extend(minutes(day(28), &["1 1 1 1", "1 1 1 1"]));
        assert_eq!(days(&all), [day(24), day(28)]);
        assert!(Replay::new(share(), &all, day(25)).is_none());
        assert!(Replay::new(share(), &all, day(26)).is_none());
    }

    #[test]
    fn a_market_order_fills_at_the_price_shown_and_pays_charges() {
        let mut replay = replay(share(), &["1000 1001 999 1000", "1000 1020 1000 1010"]);
        replay.place(Side::Buy, 10, How::Market).expect("bought");
        assert_eq!(fills(&replay), [(Side::Buy, 10, dec("1001"))], "0.1% worse");
        replay.step();
        // The day ended, and with it the position, at 1010 less 0.1%.
        assert_eq!(held(&replay), 0);
        let end = replay.summary();
        assert_eq!(end.gross, dec("79.5"), "ten at 1008.95 against 1001");
        assert!(end.charges > Decimal::ZERO);
        assert_eq!(end.net, end.gross - end.charges);
        assert_eq!((end.trades, end.won, end.lost), (1, 1, 0));
    }

    #[test]
    fn a_stop_fills_before_the_target_when_one_minute_meets_both() {
        let mut replay = replay(
            share(),
            &[
                "1000 1000 1000 1000",
                "1000 1050 950 1040",
                "1040 1041 1039 1040",
            ],
        );
        replay.place(Side::Buy, 1, How::Market).expect("bought");
        replay
            .place(Side::Sell, 1, How::Limit(dec("1030")))
            .expect("target");
        replay
            .place(Side::Sell, 1, How::Stop(dec("980")))
            .expect("stop");
        replay.step();
        // The stop, at its own price less 0.1%, and not the target.
        assert_eq!(held(&replay), 0);
        assert_eq!(fills(&replay)[1], (Side::Sell, 1, dec("979")));
        // The target is no order to sell short once nothing is held.
        assert_eq!(fills(&replay).len(), 2);
        assert!(replay.resting().is_empty());
    }

    #[test]
    fn a_short_is_hurt_first_too() {
        let mut replay = replay(
            share(),
            &[
                "1000 1000 1000 1000",
                "1000 1050 950 960",
                "960 961 959 960",
            ],
        );
        replay
            .place(Side::Sell, 1, How::Market)
            .expect("sold short");
        replay
            .place(Side::Buy, 1, How::Limit(dec("960")))
            .expect("target");
        replay
            .place(Side::Buy, 1, How::Stop(dec("1020")))
            .expect("stop");
        replay.step();
        assert_eq!(held(&replay), 0);
        assert_eq!(fills(&replay)[1].2, dec("1021.05"));
    }

    #[test]
    fn a_stop_jumped_over_fills_at_the_opening_price() {
        let mut replay = replay(
            share(),
            &["1000 1000 1000 1000", "900 910 890 905", "905 905 905 905"],
        );
        replay.place(Side::Buy, 1, How::Market).expect("bought");
        replay
            .place(Side::Sell, 1, How::Stop(dec("980")))
            .expect("stop");
        replay.step();
        assert_eq!(fills(&replay)[1], (Side::Sell, 1, dec("899.1")));
    }

    #[test]
    fn a_limit_rests_until_its_price_comes_and_can_be_cancelled() {
        let mut replay = replay(
            share(),
            &[
                "1000 1000 1000 1000",
                "1000 1001 995 1000",
                "1000 1000 985 990",
                "990 990 990 990",
            ],
        );
        let far = replay
            .place(Side::Buy, 1, How::Limit(dec("900")))
            .expect("rests");
        replay
            .place(Side::Buy, 2, How::Limit(dec("990")))
            .expect("rests");
        replay.step();
        assert_eq!((held(&replay), replay.resting().len()), (0, 2));
        replay.step();
        assert_eq!(fills(&replay), [(Side::Buy, 2, dec("990"))]);
        assert_eq!(replay.resting().len(), 1);
        replay.cancel(far).expect("cancelled");
        assert!(replay.resting().is_empty());
        assert!(replay.cancel(far).is_err());
    }

    #[test]
    fn a_limit_the_price_has_met_fills_at_the_price_not_the_limit() {
        let mut replay = replay(share(), &["1000 1000 1000 1000", "1000 1000 1000 1000"]);
        replay
            .place(Side::Buy, 1, How::Limit(dec("1100")))
            .expect("fills");
        assert_eq!(fills(&replay), [(Side::Buy, 1, dec("1001"))]);
    }

    #[test]
    fn a_stop_on_the_wrong_side_of_the_price_is_refused() {
        let mut replay = replay(share(), &["1000 1000 1000 1000", "1000 1000 1000 1000"]);
        for (side, at) in [
            (Side::Buy, "990"),
            (Side::Sell, "1010"),
            (Side::Buy, "1000"),
        ] {
            assert_eq!(
                replay.place(side, 1, How::Stop(dec(at))),
                Err(Refused::StopSide(side))
            );
        }
        assert_eq!(
            replay.place(Side::Buy, 0, How::Market),
            Err(Refused::NoLots)
        );
    }

    #[test]
    fn an_option_trades_in_lots_without_a_market_order() {
        let mut replay = replay(
            option(),
            &["100 100 100 100", "100 101 79 82", "82 82 82 82"],
        );
        replay.place(Side::Buy, 2, How::Market).expect("bought");
        assert_eq!(fills(&replay), [(Side::Buy, 130, dec("100.1"))]);
        // A stop on an option carries a limit past it, but fills at the
        // price that set it off, less the slippage.
        replay
            .place(Side::Sell, 2, How::Stop(dec("90")))
            .expect("stop");
        replay.step();
        assert_eq!(held(&replay), 0);
        assert_eq!(fills(&replay)[1], (Side::Sell, 130, dec("89.90")));
    }

    #[test]
    fn futures_and_options_sold_block_an_estimated_margin() {
        let mut replay = replay(future(), &["24000 24000 24000 24000"; 2]);
        replay.place(Side::Buy, 1, How::Market).expect("bought");
        let used = |r: &Replay| r.book().capital_view().used_margin;
        assert_eq!(used(&replay), dec("234000"), "15% of 65 at 24,000");
        assert!(matches!(
            replay.place(Side::Buy, 4, How::Market),
            Err(Refused::Book(Refusal::InsufficientCapital { .. }))
        ));
        let mut replay = self::replay(option(), &["100 100 100 100"; 2]);
        replay.place(Side::Sell, 1, How::Market).expect("sold");
        // 15% of the strike, and the price of the option itself.
        assert_eq!(used(&replay), dec("240500"));
    }

    #[test]
    fn closing_drops_the_orders_that_rest() {
        let mut replay = replay(option(), &["100 100 100 100"; 3]);
        assert!(replay.close().is_ok(), "nothing to close is no fault");
        replay.place(Side::Buy, 1, How::Market).expect("bought");
        replay
            .place(Side::Sell, 1, How::Limit(dec("150")))
            .expect("target");
        replay.close().expect("closed");
        assert_eq!((held(&replay), replay.resting().len()), (0, 0));
    }

    #[test]
    fn expiry_days_are_found_and_a_holiday_moves_one_back() {
        // Tuesdays in December 2026, as if the 22nd had been a holiday.
        let on =
            |d: u8| !matches!(day(d).weekday(), Weekday::Saturday | Weekday::Sunday) && d != 22;
        let days: Vec<Date> = (1..=31).filter(|d| on(*d)).map(day).collect();
        let found = |name: &str| -> Vec<u8> {
            expiry_days(&days, name, "NFO")
                .iter()
                .map(|d| d.day())
                .collect()
        };
        assert_eq!(found("NIFTY"), [1, 8, 15, 21, 29]);
        assert_eq!(found("RELIANCE"), [29], "a share's contracts are monthly");
        assert_eq!(expiry_days(&[], "NIFTY", "NFO"), []);
    }

    #[test]
    fn it_plays_on_to_a_time() {
        let mut replay = replay(share(), &["1000 1000 1000 1000"; 30]);
        replay.run_to(Time::from_hms(9, 30, 0).expect("time"));
        assert_eq!(replay.clock().time(), Time::from_hms(9, 30, 0).expect("t"));
        replay.run_to(Time::from_hms(9, 20, 0).expect("time"));
        assert_eq!(replay.clock().time(), Time::from_hms(9, 30, 0).expect("t"));
    }

    #[test]
    fn stopping_early_closes_what_is_open_and_takes_no_more_orders() {
        let mut replay = replay(share(), &["1000 1000 1000 1000"; 5]);
        replay.place(Side::Buy, 1, How::Market).expect("bought");
        replay
            .place(Side::Buy, 1, How::Limit(dec("900")))
            .expect("rests");
        replay.finish();
        assert!(replay.ended());
        assert_eq!((held(&replay), replay.resting().len()), (0, 0));
        assert_eq!(replay.place(Side::Buy, 1, How::Market), Err(Refused::Ended));
        assert!(!replay.step());
        assert_eq!(replay.summary().lost, 1, "the charges and the 0.1%");
    }

    #[test]
    fn the_same_day_starts_again_with_a_new_account() {
        let mut all = minutes(day(24), &["90 91 89 90", "90 92 90 91"]);
        all.extend(minutes(day(28), &["100 101 99 100", "100 200 100 150"]));
        let mut played = Replay::new(share(), &all, day(28)).expect("a day");
        played.place(Side::Buy, 1, How::Market).expect("bought");
        played.step();
        let again = played.again();
        assert_eq!((again.shown(), again.candles().len()), ((1, 2), 3));
        assert!(!again.ended() && again.book().orders.is_empty());
        assert_eq!(again.summary(), Summary::default());
    }

    #[test]
    fn a_position_turned_round_counts_as_two_trades() {
        let mut replay = replay(
            share(),
            &[
                "1000 1000 1000 1000",
                "1000 1100 1000 1100",
                "1100 1100 1100 1100",
            ],
        );
        replay.place(Side::Buy, 10, How::Market).expect("bought");
        replay.step();
        replay.place(Side::Sell, 20, How::Market).expect("turned");
        replay.finish();
        let end = replay.summary();
        assert_eq!((end.trades, end.won, end.lost), (2, 1, 1));
    }

    /// Nothing here may reach the engine, a broker or the disk.
    #[test]
    fn a_replay_stays_in_memory() {
        let code = include_str!("replay.rs");
        let code = code.split("#[cfg(test)]").next().expect("code");
        for word in [
            "EngineClient",
            "Session",
            "order_gate",
            "Ticket",
            "std::fs",
            "route::",
        ] {
            assert!(!code.contains(word), "{word}");
        }
    }
}
