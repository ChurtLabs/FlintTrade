//! The engine's sentences for a layer's refusal, worded from the
//! refusal's values the way the Python words them. Shared by the safety
//! vector replays.

#![allow(dead_code)]

use flinttrade_core::Decimal;
use flinttrade_core::safety::{KillReason, MarketHours, Refusal};
use time::Time;

// ---------------------------------------------------------------------------
// The Python's sentences
// ---------------------------------------------------------------------------

/// Python's `repr(float)` for the values the vectors hold.
pub fn py_float(value: f64) -> String {
    if value.is_nan() {
        return "nan".into();
    }
    if value.is_infinite() {
        return if value > 0.0 { "inf" } else { "-inf" }.into();
    }
    let text = format!("{value}");
    if text.contains('.') {
        text
    } else {
        format!("{text}.0")
    }
}

pub fn decimal_float(value: Decimal) -> String {
    py_float(value.to_string().parse::<f64>().expect("float"))
}

/// Python's `f"{x:.1f}"` of the exact value.
pub fn one_place(value: Decimal) -> String {
    let mut rounded =
        value.round_dp_with_strategy(1, rust_decimal::RoundingStrategy::MidpointNearestEven);
    rounded.rescale(1);
    rounded.to_string()
}

pub fn py_str_repr(text: &str) -> String {
    if text.contains('\'') && !text.contains('"') {
        format!("\"{text}\"")
    } else {
        format!("'{}'", text.replace('\'', "\\'"))
    }
}

pub fn hhmm(t: Time) -> String {
    format!("{:02}:{:02}", t.hour(), t.minute())
}

pub fn hours_text(hours: MarketHours) -> String {
    match hours {
        MarketHours::UnknownExpiry => "closed until the expiry is confirmed".into(),
        MarketHours::ClosedToday(reason) => format!("closed today ({})", reason.code()),
        MarketHours::Unknown => "unknown".into(),
        MarketHours::Window {
            open,
            close,
            cash_auctions,
        } => {
            let window = format!("{}–{} IST", hhmm(open), hhmm(close));
            if cash_auctions {
                format!("{window}, with the pre-open from 09:00 and the closing auction after")
            } else {
                window
            }
        }
    }
}

pub fn reason_text(refusal: &Refusal) -> String {
    match refusal {
        Refusal::KillSwitchActive { reason } => format!(
            "Kill switch active: {}",
            match reason {
                KillReason::Given(text) => text.as_str(),
                KillReason::RestoredEpisode => "restored durable emergency episode",
            }
        ),
        Refusal::DailyPnlUnavailable => "Current daily P&L is unavailable".into(),
        Refusal::DailyLossLatchUnavailable => {
            "Durable daily-loss latch is unavailable — manual reset required".into()
        }
        Refusal::DailyLossStateUnavailable => {
            "Opening risk capital or durable daily-loss state is unavailable".into()
        }
        Refusal::DailyLossHardStopActive => {
            "Daily-loss hard stop active — manual reset required".into()
        }
        Refusal::DailyLossPauseActive => {
            "Trading paused due to daily P&L limit — manual reset required".into()
        }
        Refusal::DailyLossHardStop {
            loss_pct,
            limit_pct,
        } => format!(
            "Hard stop triggered: daily loss {}% exceeds {}%",
            one_place(*loss_pct),
            py_float(*limit_pct)
        ),
        Refusal::DailyLossPause {
            loss_pct,
            limit_pct,
        } => format!(
            "Pause triggered: daily loss {}% exceeds {}%",
            one_place(*loss_pct),
            py_float(*limit_pct)
        ),
        Refusal::ExchangeNotTradeable { exchange } => {
            format!("Exchange {exchange} is not tradeable")
        }
        Refusal::MarketClosed {
            exchange,
            at,
            hours,
        } => format!(
            "{exchange} is open {}. Current time: {}. Market closed.",
            hours_text(*hours),
            hhmm(*at)
        ),
        Refusal::LimitOrdersOnly { exchange } => format!(
            "{exchange} takes only limit orders now. Market orders are not taken in the last \
             minutes of the pre-open or the closing auction."
        ),
        Refusal::SymbolEmpty => "Symbol is empty".into(),
        Refusal::QuantityNotPositive { quantity } => {
            format!("Quantity must be positive, got {quantity}")
        }
        Refusal::QuantityAboveLimit {
            quantity,
            exchange,
            limit,
        } => format!("Quantity {quantity} exceeds {exchange} limit of {limit}"),
        Refusal::SecondLegNotInteger => "Second-leg quantity must be an integer".into(),
        Refusal::SecondLegNotPositive { quantity } => {
            format!("Second-leg quantity must be positive, got {quantity}")
        }
        Refusal::SecondLegAboveLimit {
            quantity,
            exchange,
            limit,
        } => format!("Second-leg quantity {quantity} exceeds {exchange} limit of {limit}"),
        Refusal::ValidityUnknown { validity } => format!(
            "Validity {} is not one of ['DAY', 'EOS', 'GTC', 'GTD', 'IOC']",
            py_str_repr(validity)
        ),
        Refusal::PriceOutsideBand {
            price,
            ltp,
            deviation_pct,
            limit_pct,
        } => format!(
            "Price {} deviates {}% from LTP {} (max {}%)",
            decimal_float(*price),
            one_place(*deviation_pct),
            decimal_float(*ltp),
            py_float(*limit_pct)
        ),
        Refusal::PriceUnbounded { ltp, limit_pct } => format!(
            "Price inf deviates inf% from LTP {} (max {}%)",
            decimal_float(*ltp),
            py_float(*limit_pct)
        ),
        Refusal::PositionsAtLimit { open, limit, .. } => {
            format!("Already at max positions ({open}/{limit})")
        }
        Refusal::MarginAtLimit {
            margin_pct,
            limit_pct,
        } => format!(
            "Margin usage {}% exceeds limit of {}%",
            one_place(*margin_pct),
            py_float(*limit_pct)
        ),
        Refusal::NetDeltaAboveLimit { delta, limit } => format!(
            "Net delta {delta:.1} exceeds limit of ±{}",
            py_float(*limit)
        ),
        Refusal::NetVegaAboveLimit { vega, limit } => {
            format!("Net vega {vega:.1} exceeds limit of ±{}", py_float(*limit))
        }
    }
}
