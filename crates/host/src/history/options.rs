//! The options on an index or a share, those that have expired and those
//! that trade now alike, for a strategy that chooses its own.

use flinttrade_core::Decimal;
use flinttrade_core::codes::OptionKind;
use flinttrade_core::instrument::symbol::format_option_symbol;
use flinttrade_engine::market::Exchange;
use flinttrade_feed::history::Length;
use flinttrade_feed::model::InstrumentId;
use flinttrade_strategy::file::Right;
use flinttrade_strategy::legs::OptionContract;
use time::Date;

use super::expired::{Contract, Kind, PastOption, Underlying};
use super::{Ask, Fault, History};
use crate::listed::ListedBook;

/// The step an option's prices move in when no list says.
const STEP: Decimal = Decimal::from_parts(5, 0, 0, false, 2);

/// The options on one index or share.
#[derive(Debug, Clone)]
pub(crate) struct Chains {
    spot: InstrumentId,
    on: Underlying,
    /// The days they expire on.
    pub expiries: Vec<Date>,
}

/// An option of today's list.
pub(crate) struct Trading {
    pub contract: OptionContract,
    pub instrument: InstrumentId,
}

impl ListedBook {
    /// The options on `spot` that expire on `expiry`, from today's list, and
    /// what they are on, as `NFO` and `NIFTY`.
    pub(crate) fn options_trading(
        &self,
        spot: &InstrumentId,
        expiry: Date,
        today: Date,
    ) -> Option<Vec<Trading>> {
        let (on, _) = self.options_on(spot, today)?;
        let listed = self.contracts_list(exchange(on.venue), today)?;
        let (_, underlying) = listed.options_on(spot)?;
        let options = underlying.options.get(&expiry)?;
        let found = options.contracts.iter().map(|option| {
            let kind = Kind::Option {
                strike: option.strike,
                put: !option.call,
            };
            Some(Trading {
                contract: contract(&on, expiry, kind, options.lot_size, option.price_step)?,
                instrument: option.instrument.clone(),
            })
        });
        found.collect()
    }

    /// What the options on `spot` are called, and the days they expire on,
    /// from today's lists.
    fn options_on(&self, spot: &InstrumentId, today: Date) -> Option<(Underlying, Vec<Date>)> {
        ["NFO", "BFO"].into_iter().find_map(|venue| {
            let listed = self.contracts_list(exchange(venue), today)?;
            let (symbol, underlying) = listed.options_on(spot)?;
            let on = Underlying {
                venue,
                symbol: symbol.to_owned(),
            };
            Some((on, underlying.expiries(today).collect()))
        })
    }

    /// The days options on `spot` expire on from today.
    pub(crate) fn coming_expiries(&self, spot: &InstrumentId, today: Date) -> Option<Vec<Date>> {
        Some(self.options_on(spot, today)?.1)
    }
}

/// The code an order names `option` with, and its exchange:
/// `NIFTY24NOV2626000CE` on `NFO`.
pub(crate) fn order_code(option: &OptionContract) -> Option<(String, String)> {
    let mut name = option.name.split(':');
    let (venue, symbol) = (name.next()?, name.next()?);
    let day = option.expiry;
    let month = day.month().to_string();
    let expiry = format!(
        "{:02}{}{:02}",
        day.day(),
        &month[..3],
        day.year().rem_euclid(100)
    );
    let kind = match option.right {
        Right::Call => OptionKind::Call,
        Right::Put => OptionKind::Put,
    };
    let code = format_option_symbol(symbol, &expiry, option.strike, kind);
    Some((venue.to_owned(), code))
}

fn exchange(venue: &str) -> Exchange {
    if venue == "BFO" {
        Exchange::Bse
    } else {
        Exchange::Nse
    }
}

/// `None` for a future, and for one whose lot is not known.
fn contract(
    on: &Underlying,
    expiry: Date,
    kind: Kind,
    lot_size: u32,
    step: Option<Decimal>,
) -> Option<OptionContract> {
    let Kind::Option { strike, put } = kind else {
        return None;
    };
    let name = Contract {
        on: on.clone(),
        expiry,
        kind,
    };
    (lot_size > 0).then(|| OptionContract {
        name: name.to_string(),
        right: if put { Right::Put } else { Right::Call },
        strike,
        expiry,
        lot_size: Decimal::from(lot_size),
        tick: Some(step.unwrap_or(STEP)),
    })
}

impl History {
    /// The options on `spot`, with every day they expired on since `from`.
    ///
    /// # Errors
    ///
    /// The code [`super::HISTORY_PATH`] answers with, `no_options` when there
    /// are none on it, and `options_too_old` when Upstox no longer names
    /// those of `from`.
    pub(crate) async fn chains(
        &self,
        spot: &InstrumentId,
        from: Date,
    ) -> Result<Chains, (&'static str, Option<Date>)> {
        let today = self.today();
        let (on, coming) = self
            .book
            .options_on(spot, today)
            .ok_or(("no_options", None))?;
        let mut expiries = Vec::new();
        if from < today {
            let past = self.past_expiries(&on).await;
            expiries = past.map_err(|code| (code, None))?;
            if expiries.is_empty() {
                return Err((Fault::Unknown.code().1, None));
            }
            if let Some(first) = expiries.first().filter(|first| from < **first) {
                return Err(("options_too_old", Some(*first)));
            }
        }
        expiries.extend(coming);
        Ok(Chains {
            spot: spot.clone(),
            on,
            expiries,
        })
    }

    /// The options of `chains` that expire on `expiry`.
    ///
    /// # Errors
    ///
    /// The code [`super::HISTORY_PATH`] answers with.
    pub(crate) async fn options(
        &self,
        chains: &Chains,
        expiry: Date,
    ) -> Result<Vec<OptionContract>, &'static str> {
        let today = self.today();
        if expiry >= today {
            let trading = self.book.options_trading(&chains.spot, expiry, today);
            let trading = trading.ok_or(Fault::Unlisted.code().1)?;
            return Ok(trading.into_iter().map(|one| one.contract).collect());
        }
        let expired = self.past_options(&chains.on, expiry).await?;
        let found = expired.iter().filter_map(|option| {
            let PastOption {
                strike,
                put,
                lot_size,
            } = *option;
            contract(
                &chains.on,
                expiry,
                Kind::Option { strike, put },
                lot_size,
                None,
            )
        });
        Ok(found.collect())
    }

    /// The finished candles of `option` on `days`, none after its last.
    ///
    /// # Errors
    ///
    /// The code [`super::HISTORY_PATH`] answers with.
    pub(crate) async fn option_candles(
        &self,
        chains: &Chains,
        option: &OptionContract,
        length: Length,
        (from, to): (Date, Date),
    ) -> Result<Vec<flinttrade_backtest::replay::Candle>, &'static str> {
        let today = self.today();
        let days = (from, to.min(option.expiry));
        let code = |fault: Fault| fault.code().1;
        if option.expiry < today {
            let contract = Contract::read(&option.name).ok_or(code(Fault::Unknown))?;
            let filled = self.fill_expired(&contract, length, days).await;
            filled.map_err(code)?;
        } else {
            let trading = self
                .book
                .options_trading(&chains.spot, option.expiry, today);
            let trading = trading.into_iter().flatten();
            let found = trading
                .filter(|one| one.contract == *option)
                .map(|one| one.instrument)
                .next();
            let ask = Ask {
                instrument: found.ok_or(code(Fault::Unlisted))?,
                length,
                from: days.0,
                to: days.1,
            };
            self.fill(&option.name, &ask).await.map_err(code)?;
        }
        let seen = self.named_as_seen(option.name.clone(), length.interval(), days);
        Ok(seen.await?.0.candles)
    }
}
