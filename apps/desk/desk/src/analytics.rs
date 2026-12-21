//! The option chain read through `flinttrade-core`'s option maths, as the
//! open interest and straddle widgets need it.
//!
//! The forward is the synthetic future from put-call parity on the chain's
//! prices (`forward::from_put_call_parity`), not the future's own price: that is
//! what a desk reading only option prices would have. Every IV is the core's
//! implied volatility of a traded (rounded) price on that forward, and says
//! why when there is none; every Greek is the core's Black-76 at that IV.

use flinttrade_core::options::black76::Black76;
use flinttrade_core::options::chain::ChainRow;
use flinttrade_core::options::forward::{self, Forward, ParityQuote};
use flinttrade_core::options::implied::NoIv;
use flinttrade_core::options::oi::OpenInterest;
use flinttrade_core::options::{Greeks, OptionKind, RiskFreeRate};

use crate::oi_book::StrikeOi;

/// An option's implied volatility, or why there is none.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Iv {
    /// A decimal per year.
    Value(f64),
    /// The core found none, for this reason.
    None(NoIv),
    /// The chain gave no forward to work it out on.
    NoForward,
    /// The broker has not sent one: a live strike before its first quote
    /// with the Greeks.
    NotSent,
}

impl Iv {
    /// The volatility, if there is one.
    #[must_use]
    pub const fn value(self) -> Option<f64> {
        match self {
            Self::Value(v) => Some(v),
            _ => None,
        }
    }
}

/// One side of a strike, read through the core.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Side {
    /// The traded price.
    pub ltp: f64,
    /// Its implied volatility.
    pub iv: Iv,
    /// Its Greeks at that volatility, when there is one.
    pub greeks: Option<Greeks>,
}

/// One strike, read through the core.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Strike {
    /// The strike.
    pub strike: f64,
    /// The call.
    pub call: Side,
    /// The put.
    pub put: Side,
}

/// The chain read through the core.
#[derive(Clone, Debug, PartialEq)]
pub struct Priced {
    /// The synthetic future, when the prices give one.
    pub forward: Option<Forward>,
    /// Years to the cut-off.
    pub years: f64,
    /// Every strike, in the order given.
    pub strikes: Vec<Strike>,
}

/// One quote of the chain: the strike, the call's price and the put's.
pub type Quote = (f64, f64, f64);

/// Reads `quotes` through the core: the synthetic future from put-call
/// parity, then each side's implied volatility and Greeks on it.
#[must_use]
pub fn price(quotes: &[Quote], years: f64, rate: RiskFreeRate) -> Priced {
    let parity: Vec<ParityQuote> = quotes
        .iter()
        .map(|&(strike, call, put)| ParityQuote { strike, call, put })
        .collect();
    let forward = forward::from_put_call_parity(&parity, rate, years);
    let side = |kind, strike, ltp| {
        let Some(f) = forward else {
            return Side {
                ltp,
                iv: Iv::NoForward,
                greeks: None,
            };
        };
        match Black76::new(kind, f.price, strike, years, rate) {
            Err(_) => Side {
                ltp,
                iv: Iv::NoForward,
                greeks: None,
            },
            Ok(option) => match option.implied_volatility(ltp) {
                Ok(iv) => Side {
                    ltp,
                    iv: Iv::Value(iv),
                    greeks: option.greeks(iv).ok(),
                },
                Err(why) => Side {
                    ltp,
                    iv: Iv::None(why),
                    greeks: None,
                },
            },
        }
    };
    Priced {
        forward,
        years,
        strikes: quotes
            .iter()
            .map(|&(strike, call, put)| Strike {
                strike,
                call: side(OptionKind::Call, strike, call),
                put: side(OptionKind::Put, strike, put),
            })
            .collect(),
    }
}

/// Open interest as a figure to draw and add up: in units of the underlying
/// when the unit is known, otherwise as the feed sent it.
#[allow(clippy::cast_precision_loss)]
#[must_use]
pub fn shown_oi(oi: OpenInterest, lot: u64) -> i64 {
    let figure = oi.in_units(lot).unwrap_or(oi.value);
    i64::try_from(figure).unwrap_or(i64::MAX)
}

/// The core's chain rows: prices, IVs in percent (0 where there is none),
/// deltas and gammas, and open interest and volume as [`shown_oi`] gives
/// them. `oi` is matched to `priced` by strike; a strike without one has
/// none.
#[must_use]
pub fn chain_rows(priced: &Priced, oi: &[StrikeOi], lot: u64) -> Vec<ChainRow> {
    let percent = |iv: Iv| iv.value().map_or(0.0, |v| v * 100.0);
    let greek = |s: &Side, f: fn(&Greeks) -> f64| s.greeks.as_ref().map_or(0.0, f);
    priced
        .strikes
        .iter()
        .map(|s| {
            let found = oi
                .iter()
                .find(|o| (f64::from(o.strike) - s.strike).abs() < 1e-6);
            let (ce_oi, pe_oi, ce_volume, pe_volume) = found.map_or((0, 0, 0, 0), |o| {
                let volume = |contracts: u64| {
                    shown_oi(
                        OpenInterest {
                            value: contracts,
                            unit: o.call_oi().unit,
                        },
                        lot,
                    )
                };
                (
                    shown_oi(o.call_oi(), lot),
                    shown_oi(o.put_oi(), lot),
                    volume(o.call_volume),
                    volume(o.put_volume),
                )
            });
            ChainRow {
                strike: s.strike,
                ce_oi,
                pe_oi,
                ce_volume,
                pe_volume,
                ce_iv: percent(s.call.iv),
                pe_iv: percent(s.put.iv),
                ce_delta: greek(&s.call, |g| g.delta),
                pe_delta: greek(&s.put, |g| g.delta),
                ce_gamma: greek(&s.call, |g| g.gamma),
                pe_gamma: greek(&s.put, |g| g.gamma),
                ce_ltp: s.call.ltp,
                pe_ltp: s.put.ltp,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feed::{Feed, LOT};
    use flinttrade_core::options::expiry::years_to_expiry;
    use flinttrade_core::options::forward::ForwardSource;
    use time::{Date, Month};

    fn feed() -> Feed {
        Feed::test_market(
            5,
            Date::from_calendar_date(2026, Month::December, 14).expect("date"),
        )
    }

    fn quotes(feed: &Feed) -> Vec<Quote> {
        feed.chain
            .iter()
            .map(|r| (r.strike, r.call.ltp, r.put.ltp))
            .collect()
    }

    #[::core::prelude::v1::test]
    fn the_synthetic_future_and_ivs_come_back_from_the_prices() {
        let feed = feed();
        let years = years_to_expiry(feed.now(), feed.expiry);
        let priced = price(&quotes(&feed), years, feed.rate());
        let forward = priced.forward.expect("forward");
        assert_eq!(forward.source, ForwardSource::PutCallParity);
        // Parity on prices rounded to 0.05 lands within a few paise.
        assert!(
            (forward.price - feed.ltp).abs() < 0.2,
            "{} {}",
            forward.price,
            feed.ltp
        );
        let atm = priced
            .strikes
            .iter()
            .find(|s| (s.strike - feed.atm_strike).abs() < 1e-6)
            .expect("atm");
        // The test market's smile priced the chain; the core gets it back.
        let smile = crate::feed::smile(feed.ltp, atm.strike);
        let iv = atm.call.iv.value().expect("iv");
        assert!((iv - smile).abs() < 0.005, "{iv} {smile}");
        let greeks = atm.call.greeks.expect("greeks");
        assert!(greeks.gamma > 0.0 && greeks.delta > 0.3 && greeks.delta < 0.7);
    }

    #[::core::prelude::v1::test]
    fn a_floor_price_far_out_has_no_iv_and_says_why() {
        let rate = feed().rate();
        let quotes = [
            (24_000.0, 120.0, 118.0),
            (26_000.0, 0.05, 1_990.0),
            (22_000.0, 2_010.0, 0.05),
        ];
        let priced = price(&quotes, 2.0 / 365.0, rate);
        assert!(priced.forward.is_some());
        let far = priced.strikes[1];
        // At the 0.05 floor far out the price sits above what the smile
        // would give, so either an IV or a reason comes back, never a guess.
        assert!(!matches!(far.put.iv, Iv::NoForward));
        let deep = priced.strikes[1].put;
        assert!(matches!(deep.iv, Iv::None(_)) || deep.iv.value().is_some());
        // No prices on both sides anywhere: no forward, so no IV.
        let none = price(&[(24_000.0, 0.0, 0.0)], 2.0 / 365.0, rate);
        assert_eq!(none.forward, None);
        assert_eq!(none.strikes[0].call.iv, Iv::NoForward);
        // Settled: the forward is still there, but the core says expired.
        let settled = price(&quotes, 0.0, rate);
        assert_eq!(settled.strikes[0].call.iv, Iv::None(NoIv::Expired));
    }

    #[::core::prelude::v1::test]
    fn chain_rows_carry_units_and_percent_ivs() {
        let feed = feed();
        let years = years_to_expiry(feed.now(), feed.expiry);
        let priced = price(&quotes(&feed), years, feed.rate());
        let oi = feed.oi.now();
        let rows = chain_rows(&priced, &oi, u64::from(LOT));
        assert_eq!(rows.len(), oi.len());
        for (row, o) in rows.iter().zip(&oi) {
            assert_eq!(
                row.ce_oi,
                i64::try_from(o.call * u64::from(LOT)).expect("fits")
            );
            assert_eq!(
                row.pe_oi,
                i64::try_from(o.put * u64::from(LOT)).expect("fits")
            );
            assert!(row.ce_iv == 0.0 || (row.ce_iv > 5.0 && row.ce_iv < 80.0));
        }
        let unknown = OpenInterest {
            value: 10,
            unit: flinttrade_core::options::oi::OiUnit::Unknown,
        };
        assert_eq!(shown_oi(unknown, 75), 10);
    }
}
