//! OI walls, the strikes with the most gamma exposure and the gamma density
//! surface (the parts of the screener's `gex` and `gamma_density` that the
//! core's [`gamma_exposure`](crate::options::oi::gamma_exposure) does not
//! already give).

use super::ChainRow;
use super::num::{head, py_max, py_min, py_round, py_sum, sorted_by_key, sorted_by_key_desc};
use crate::codes::codes;
use crate::options::black76::Black76;
use crate::options::expiry::years_from_days;
use crate::options::forward::{self, ForwardSource, ParityQuote};
use crate::options::{InputError, OptionKind, RiskFreeRate};

/// A strike with heavy OI on one side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct OiWall {
    /// The row's position.
    pub index: usize,
    /// Call or put.
    pub option_type: OptionKind,
}

/// The `n` strikes with the most call OI, then the `n` with the most put OI,
/// keeping only positive OI (equal OI in chain order).
#[must_use]
pub fn oi_walls(rows: &[ChainRow], n: i64) -> Vec<OiWall> {
    let mut walls = Vec::new();
    for (kind, oi) in [
        (
            OptionKind::Call,
            rows.iter().map(|r| r.ce_oi).collect::<Vec<_>>(),
        ),
        (
            OptionKind::Put,
            rows.iter().map(|r| r.pe_oi).collect::<Vec<_>>(),
        ),
    ] {
        let order = sorted_by_key_desc(&oi);
        for &i in &order[head(order.len(), n)] {
            if oi[i] > 0 {
                walls.push(OiWall {
                    index: i,
                    option_type: kind,
                });
            }
        }
    }
    walls
}

/// The positions of the `n` strikes with the largest absolute net gamma
/// exposure (a missing figure counts as 0; equals in chain order).
#[must_use]
pub fn top_gamma(nets: &[Option<f64>], n: i64) -> Vec<usize> {
    let keys: Vec<f64> = nets
        .iter()
        .map(|g| match g {
            Some(v) if *v != 0.0 => v.abs(),
            _ => 0.0,
        })
        .collect();
    let order = sorted_by_key_desc(&keys);
    order[head(order.len(), n)].to_vec()
}

codes! {
    /// Why the intraday gamma view is missing.
    IntradayGap, "intraday gap" {
        /// No risk-free rate was given.
        RateNotSet => "RATE_NOT_SET",
        /// The chain's quotes give no forward.
        ForwardUnavailable => "FORWARD_UNAVAILABLE",
    }
}

/// The one-sigma and two-sigma expected move around spot.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct MoveBand {
    /// `spot * iv * sqrt(t)`, to 2 places.
    pub sigma_move: f64,
    /// Spot less one sigma, to 2 places.
    pub one_sigma_low: f64,
    /// Spot plus one sigma.
    pub one_sigma_high: f64,
    /// Spot less two sigma.
    pub two_sigma_low: f64,
    /// Spot plus two sigma.
    pub two_sigma_high: f64,
}

fn band(spot: f64, iv: f64, years: f64) -> MoveBand {
    let sigma = spot * iv * py_max(years, 1e-9).sqrt();
    MoveBand {
        sigma_move: py_round(sigma, 2),
        one_sigma_low: py_round(spot - sigma, 2),
        one_sigma_high: py_round(spot + sigma, 2),
        two_sigma_low: py_round(spot - 2.0 * sigma, 2),
        two_sigma_high: py_round(spot + 2.0 * sigma, 2),
    }
}

/// One strike's gamma density.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct DensityStrike {
    /// Strike price.
    pub strike: f64,
    /// Call OI.
    pub ce_oi: i64,
    /// Put OI.
    pub pe_oi: i64,
    /// The strike's blended IV in percent, to 2 places; 0 without one.
    pub iv: f64,
    /// Gamma times OI over one day, to 4 places; `None` without a forward.
    pub density_intraday: Option<f64>,
    /// The chain's own gamma times OI, to 4 places.
    pub density_expiry: f64,
}

/// The gamma density of a chain.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct GammaDensity {
    /// The ATM strike as given.
    pub atm_strike: f64,
    /// ATM IV in percent, to 2 places.
    pub atm_iv: f64,
    /// The first strike with the most intraday density, if any is positive.
    pub peak_intraday_strike: Option<f64>,
    /// The first strike with the most to-expiry density.
    pub peak_expiry_strike: Option<f64>,
    /// The expected move over one day.
    pub intraday_band: MoveBand,
    /// The expected move to expiry.
    pub expiry_band: MoveBand,
    /// Strikes above 0, in chain order.
    pub strikes: Vec<DensityStrike>,
    /// The forward the intraday view priced on.
    pub forward: Option<f64>,
    /// Where it came from.
    pub forward_source: Option<ForwardSource>,
    /// Why there is no intraday view.
    pub intraday_unavailable_reason: Option<IntradayGap>,
}

/// The IV used when no strike has one, as a decimal.
pub const FALLBACK_IV: f64 = 0.15;

/// The mean of the positive IVs in percent, as a decimal; `None` without one.
#[allow(clippy::cast_precision_loss)]
fn blended(ce_iv: f64, pe_iv: f64) -> Option<f64> {
    let sides: Vec<f64> = [ce_iv, pe_iv]
        .into_iter()
        .filter(|v| *v != 0.0 && *v > 0.0)
        .collect();
    py_sum(&sides).map(|sum| sum / sides.len() as f64 / 100.0)
}

/// Gamma density at two horizons: to expiry from the chain's own gammas,
/// and over one day from Black-76 gammas on the forward put-call parity
/// gives (only with a `rate`), each times OI. ATM IV is the ATM strike's
/// blended IV, else the median usable IV, else [`FALLBACK_IV`]. `None`
/// without strikes or with spot at or below 0.
///
/// # Errors
///
/// [`InputError`] when Black-76 refuses a strike's IV (a negative IV).
#[allow(clippy::cast_precision_loss)]
pub fn gamma_density(
    rows: &[ChainRow],
    atm_strike: f64,
    spot: f64,
    days: f64,
    rate: Option<RiskFreeRate>,
) -> Result<Option<GammaDensity>, InputError> {
    if rows.is_empty() || spot <= 0.0 {
        return Ok(None);
    }
    let one_day = years_from_days(1.0);
    let years = years_from_days(days);
    let intraday_years = if years > 0.0 {
        py_min(years, one_day)
    } else {
        one_day
    };

    let mut usable = Vec::new();
    let mut atm_iv = None;
    for s in rows {
        if let Some(iv) = blended(s.ce_iv, s.pe_iv) {
            usable.push(iv);
            if atm_strike != 0.0 && s.strike == atm_strike {
                atm_iv = Some(iv);
            }
        }
    }
    let atm_iv = atm_iv.unwrap_or_else(|| {
        let sorted: Vec<f64> = sorted_by_key(&usable)
            .into_iter()
            .map(|i| usable[i])
            .collect();
        sorted.get(sorted.len() / 2).copied().unwrap_or(FALLBACK_IV)
    });

    let (mut chosen, mut gap) = (None, None);
    match rate {
        None => gap = Some(IntradayGap::RateNotSet),
        Some(rate) => {
            let quotes: Vec<ParityQuote> = rows
                .iter()
                .map(|s| ParityQuote {
                    strike: s.strike,
                    call: s.ce_ltp,
                    put: s.pe_ltp,
                })
                .collect();
            chosen = forward::choose(None, &quotes, None, rate, f64::NAN, intraday_years);
            if chosen.is_none() {
                gap = Some(IntradayGap::ForwardUnavailable);
            }
        }
    }

    let mut strikes = Vec::with_capacity(rows.len());
    let (mut max_intraday, mut max_expiry) = (0.0, 0.0);
    let (mut peak_intraday, mut peak_expiry) = (None, None);
    for s in rows {
        let k = s.strike;
        if k <= 0.0 {
            continue;
        }
        let expiry = s.ce_gamma * s.ce_oi as f64 + s.pe_gamma * s.pe_oi as f64;
        let side_iv = |iv: f64| {
            let dec = iv / 100.0;
            if dec == 0.0 { atm_iv } else { dec }
        };
        let intraday = match (chosen, rate) {
            (Some(fwd), Some(rate)) => {
                let gamma = |kind, iv| -> Result<f64, InputError> {
                    Ok(Black76::new(kind, fwd.price, k, intraday_years, rate)?
                        .greeks(iv)?
                        .gamma)
                };
                let call = gamma(OptionKind::Call, side_iv(s.ce_iv))? * s.ce_oi as f64;
                let put = gamma(OptionKind::Put, side_iv(s.pe_iv))? * s.pe_oi as f64;
                Some(call + put)
            }
            _ => None,
        };
        if expiry > max_expiry {
            max_expiry = expiry;
            peak_expiry = Some(k);
        }
        if let Some(d) = intraday.filter(|d| *d > max_intraday) {
            max_intraday = d;
            peak_intraday = Some(k);
        }
        strikes.push(DensityStrike {
            strike: k,
            ce_oi: s.ce_oi,
            pe_oi: s.pe_oi,
            iv: blended(s.ce_iv, s.pe_iv).map_or(0.0, |b| py_round(b * 100.0, 2)),
            density_intraday: intraday.map(|d| py_round(d, 4)),
            density_expiry: py_round(expiry, 4),
        });
    }
    Ok(Some(GammaDensity {
        atm_strike,
        atm_iv: py_round(atm_iv * 100.0, 2),
        peak_intraday_strike: peak_intraday,
        peak_expiry_strike: peak_expiry,
        intraday_band: band(spot, atm_iv, one_day),
        expiry_band: band(spot, atm_iv, years),
        strikes,
        forward: chosen.map(|f| f.price),
        forward_source: chosen.map(|f| f.source),
        intraday_unavailable_reason: gap,
    }))
}
