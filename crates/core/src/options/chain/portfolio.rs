//! A portfolio's Greeks: each position's signed exposure and their totals.

/// One position's Greeks per unit and its signed size (lots times lot size,
/// negative when sold).
#[derive(Debug, Clone, Copy, PartialEq, serde::Deserialize)]
pub struct PositionIn {
    /// Delta per unit.
    pub delta: f64,
    /// Gamma per unit.
    pub gamma: f64,
    /// Theta per unit.
    pub theta: f64,
    /// Vega per unit.
    pub vega: f64,
    /// Signed units.
    pub weight: i64,
}

/// A position's exposures.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct Exposure {
    /// Delta times the signed size.
    pub delta: f64,
    /// Gamma times the signed size.
    pub gamma: f64,
    /// Theta times the signed size.
    pub theta: f64,
    /// Vega times the signed size.
    pub vega: f64,
}

/// Every position's exposure and the totals.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Exposures {
    /// In input order.
    pub positions: Vec<Exposure>,
    /// Total delta.
    pub net_delta: f64,
    /// Total gamma.
    pub net_gamma: f64,
    /// Total theta.
    pub net_theta: f64,
    /// Total vega.
    pub net_vega: f64,
    /// Whether net delta is within 5 either side of 0.
    pub is_delta_neutral: bool,
}

/// Signed exposures and their totals.
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn exposures(positions: &[PositionIn]) -> Exposures {
    let scaled: Vec<Exposure> = positions
        .iter()
        .map(|p| {
            let w = p.weight as f64;
            Exposure {
                delta: p.delta * w,
                gamma: p.gamma * w,
                theta: p.theta * w,
                vega: p.vega * w,
            }
        })
        .collect();
    let net_delta = scaled.iter().map(|e| e.delta).sum::<f64>();
    Exposures {
        net_gamma: scaled.iter().map(|e| e.gamma).sum(),
        net_theta: scaled.iter().map(|e| e.theta).sum(),
        net_vega: scaled.iter().map(|e| e.vega).sum(),
        is_delta_neutral: net_delta.abs() < 5.0,
        net_delta,
        positions: scaled,
    }
}
