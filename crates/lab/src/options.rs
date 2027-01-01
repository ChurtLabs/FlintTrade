//! The option a trader could have bought or sold on a day, by the expiry days
//! of that time, and what its index settled at.

use flinttrade_backtest::replay::Candle;
use flinttrade_backtest::replay::spread::{Chain, Contract};
use flinttrade_core::Decimal;
use flinttrade_core::codes::Exchange;
use flinttrade_core::data::time::BarInterval;
use flinttrade_core::instrument::{Instrument, InstrumentId, InstrumentKind, SettlementKind};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::expiry_history::{
    Cycle, MinuteCandle, index_settles_at_its_close, monthly_expiry, next_weekly_expiry,
    settlement_estimate,
};
use time::{Date, Duration};

use crate::{Ask, Lab, LabError};

/// Options on one index, of one strike.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pick<'a> {
    /// The index, as its options name it: such as `NIFTY`.
    pub underlying: &'a str,
    /// The index's own lasting name in the price history.
    pub index: &'a str,
    /// Where its options trade: NFO or BFO.
    pub exchange: Exchange,
    /// The nearest option of the week, or of the month.
    pub cycle: Cycle,
    /// The strike price.
    pub strike: Decimal,
    /// A call or a put.
    pub kind: InstrumentKind,
}

/// The options on one index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IndexOptions<'a> {
    /// As in [`Pick`].
    pub underlying: &'a str,
    /// As in [`Pick`].
    pub index: &'a str,
    /// As in [`Pick`].
    pub exchange: Exchange,
    /// As in [`Pick`].
    pub cycle: Cycle,
    /// The points between two strikes: 50 for NIFTY near its price.
    pub gap: Decimal,
    /// The candles' length.
    pub interval: BarInterval,
    /// The exchange's holidays.
    pub holidays: &'a [Date],
}

/// [`IndexOptions`] over the kept prices. An option whose candles are not all
/// downloaded counts as one that is not there.
#[derive(Debug)]
pub struct IndexChain<'a> {
    lab: &'a Lab,
    options: IndexOptions<'a>,
    as_of: IstDateTime,
    prices: Vec<Candle>,
}

impl IndexChain<'_> {
    const fn pick(&self, strike: Decimal, kind: InstrumentKind) -> Pick<'_> {
        Pick {
            underlying: self.options.underlying,
            index: self.options.index,
            exchange: self.options.exchange,
            cycle: self.options.cycle,
            strike,
            kind,
        }
    }
}

impl Chain for IndexChain<'_> {
    type Error = LabError;

    fn prices(&self) -> &[Candle] {
        &self.prices
    }

    fn expiry(&mut self, on: Date, days_left: i64) -> Result<Option<Date>, LabError> {
        let Some(from) = on.checked_add(Duration::days(days_left)) else {
            return Ok(None);
        };
        let pick = self.pick(Decimal::ZERO, InstrumentKind::Call);
        nearest(pick, from, self.options.holidays)
    }

    fn strike(
        &mut self,
        _on: Date,
        _expiry: Date,
        near: Decimal,
        up: i32,
    ) -> Result<Option<Decimal>, LabError> {
        let gap = self.options.gap;
        let strike = near
            .checked_div(gap)
            .and_then(|steps| steps.round().checked_add(up.into()))
            .and_then(|steps| steps.checked_mul(gap));
        Ok(strike.filter(|strike| *strike > Decimal::ZERO))
    }

    fn contract(
        &mut self,
        (on, until): (Date, Date),
        expiry: Date,
        strike: Decimal,
        kind: InstrumentKind,
    ) -> Result<Option<Contract>, LabError> {
        let side = side(kind)?;
        let pick = self.pick(strike, kind);
        let option = self.lab.expiring(pick, side, (on, expiry), self.as_of)?;
        let ask = Ask {
            contract: &option.contract,
            interval: self.options.interval,
            days: (on, until),
            as_of: self.as_of,
        };
        match self.lab.history(ask) {
            Ok(history) => Ok(Some(Contract {
                instrument: option.instrument,
                candles: history.candles,
                settled: option.settled.map(|(level, _)| level),
            })),
            Err(LabError::NotDownloaded { .. }) => Ok(None),
            Err(error) => Err(error),
        }
    }
}

fn side(kind: InstrumentKind) -> Result<&'static str, LabError> {
    match kind {
        InstrumentKind::Call => Ok("CE"),
        InstrumentKind::Put => Ok("PE"),
        _ => Err(LabError::NotAnIndexOption),
    }
}

/// How the price an option settled against is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LevelFrom {
    /// The exchange's own file of the expiry day.
    Exchange,
    /// The index's daily close, which was that level until 6 December 2026.
    Close,
    /// Worked out from the index's minutes, so it can be some points away.
    Estimate,
}

/// An option as it was on a day.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickedOption {
    /// Its lasting name, to read its prices by.
    pub contract: String,
    /// The day it expired on.
    pub expiry: Date,
    /// The option, with its lot size on each day up to its expiry. The
    /// exchange's number for it is not known, so its id holds its name.
    pub instrument: Instrument,
    /// What its index settled at, for
    /// [`Setup::settlement_price`](flinttrade_backtest::replay::Setup), and
    /// how that is known. `None` when nothing kept says it.
    pub settled: Option<(Decimal, LevelFrom)>,
}

impl Lab {
    /// The option `pick` names that was nearest to its expiry on the day
    /// `on`. Its expiry day is the one in force at the time, moved earlier
    /// for `holidays`, and never today's weekday for an older date. `None`
    /// where no such option traded or its expiry days are not known.
    ///
    /// # Errors
    ///
    /// When the files or the tables cannot be read, and
    /// [`LabError::NotAnIndexOption`] for a pick that is no option of NSE's
    /// or BSE's.
    pub fn option(
        &self,
        pick: Pick<'_>,
        on: Date,
        holidays: &[Date],
        as_of: IstDateTime,
    ) -> Result<Option<PickedOption>, LabError> {
        let side = side(pick.kind)?;
        if !matches!(pick.exchange, Exchange::Nfo | Exchange::Bfo) {
            return Err(LabError::NotAnIndexOption);
        }
        let Some(expiry) = nearest(pick, on, holidays)? else {
            return Ok(None);
        };
        self.expiring(pick, side, (on, expiry), as_of).map(Some)
    }

    /// The option of `pick` that expires on the last of `days`, with its lots
    /// over them.
    fn expiring(
        &self,
        pick: Pick<'_>,
        side: &str,
        (on, expiry): (Date, Date),
        as_of: IstDateTime,
    ) -> Result<PickedOption, LabError> {
        let token = format!(
            "{}:{expiry}:{}:{side}",
            pick.underlying,
            pick.strike.normalize()
        );
        let contract = format!("{}:{token}", pick.exchange.code());
        let symbol = format!(
            "{}{:02}{}{:02}{}{side}",
            pick.underlying,
            expiry.day(),
            expiry.month().to_string()[..3].to_uppercase(),
            expiry.year() % 100,
            pick.strike.normalize()
        );
        let lots = self.lots(&contract, (on, expiry), as_of)?;
        let settled = match self.final_level(&contract, expiry, as_of)? {
            Some(level) => Some((level, LevelFrom::Exchange)),
            None => self.index_level(pick.index, expiry, as_of)?,
        };
        Ok(PickedOption {
            instrument: Instrument {
                id: InstrumentId::new(pick.exchange, &token)?,
                symbol,
                underlying: pick.underlying.to_owned(),
                kind: pick.kind,
                expiry: Some(expiry),
                strike: Some(pick.strike),
                tick_size: Decimal::new(5, 2),
                settlement: Some(SettlementKind::Cash),
                lots,
                broker_quantities: Vec::new(),
            },
            contract,
            expiry,
            settled,
        })
    }

    /// Every option on one index over `days`, to play a strategy of several
    /// legs on with [`play`](flinttrade_backtest::replay::spread::play).
    ///
    /// # Errors
    ///
    /// As [`Lab::history`], for the index's own candles.
    pub fn index_options<'a>(
        &'a self,
        options: IndexOptions<'a>,
        days: (Date, Date),
        as_of: IstDateTime,
    ) -> Result<IndexChain<'a>, LabError> {
        let prices = self.history(Ask {
            contract: options.index,
            interval: options.interval,
            days,
            as_of,
        })?;
        Ok(IndexChain {
            lab: self,
            options,
            as_of,
            prices: prices.candles,
        })
    }

    /// What options on `index` that expired on `expiry` settled at, by the
    /// index's own candles.
    fn index_level(
        &self,
        index: &str,
        expiry: Date,
        as_of: IstDateTime,
    ) -> Result<Option<(Decimal, LevelFrom)>, LabError> {
        let by_close = index_settles_at_its_close(expiry);
        let ask = Ask {
            contract: index,
            interval: if by_close {
                BarInterval::DAY
            } else {
                crate::MINUTE
            },
            days: (expiry, expiry),
            as_of,
        };
        let candles = match self.history(ask) {
            Ok(history) => history.candles,
            Err(LabError::NotDownloaded { .. }) => return Ok(None),
            Err(error) => return Err(error),
        };
        if by_close {
            let close = candles.last().map(|day| day.bar.close);
            return Ok(close.map(|close| (close, LevelFrom::Close)));
        }
        let minutes: Vec<MinuteCandle> = candles
            .iter()
            .map(|minute| MinuteCandle {
                start: minute.open_at.time(),
                high: minute.bar.high,
                low: minute.bar.low,
                close: minute.bar.close,
                volume: minute.bar.volume.unwrap_or_default(),
            })
            .collect();
        Ok(settlement_estimate(expiry, &minutes)?.map(|level| (level, LevelFrom::Estimate)))
    }
}

/// The first expiry of `pick`'s cycle on or after `on`.
fn nearest(pick: Pick<'_>, on: Date, holidays: &[Date]) -> Result<Option<Date>, LabError> {
    let exchange = pick.exchange.code();
    if pick.cycle == Cycle::Weekly {
        return Ok(next_weekly_expiry(pick.underlying, exchange, on, holidays)?);
    }
    let month = |year, month| monthly_expiry(pick.underlying, exchange, year, month, holidays);
    if let Some(expiry) = month(on.year(), on.month())?
        && expiry >= on
    {
        return Ok(Some(expiry));
    }
    let next = on.month().next();
    let year = on.year() + i32::from(next == time::Month::January);
    Ok(month(year, next)?.filter(|expiry| *expiry >= on))
}
