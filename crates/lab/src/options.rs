//! The option a trader could have bought or sold on a day, by the expiry days
//! of that time, and what its index settled at.

use flinttrade_core::Decimal;
use flinttrade_core::codes::Exchange;
use flinttrade_core::data::time::BarInterval;
use flinttrade_core::instrument::{Instrument, InstrumentId, InstrumentKind, SettlementKind};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::orders::expiry_history::{
    Cycle, MinuteCandle, index_settles_at_its_close, monthly_expiry, next_weekly_expiry,
    settlement_estimate,
};
use time::Date;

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
        let side = match pick.kind {
            InstrumentKind::Call => "CE",
            InstrumentKind::Put => "PE",
            _ => return Err(LabError::NotAnIndexOption),
        };
        if !matches!(pick.exchange, Exchange::Nfo | Exchange::Bfo) {
            return Err(LabError::NotAnIndexOption);
        }
        let Some(expiry) = nearest(pick, on, holidays)? else {
            return Ok(None);
        };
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
        Ok(Some(PickedOption {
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
        }))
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
