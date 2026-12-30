//! The margin a Practice order or position blocks: notional over the
//! leverage the account's policy sets for its instrument class.

use rust_decimal::Decimal;

use super::config::{LeverageSetting, PracticeConfig};
use crate::codes::{Product, Side};
use crate::orders::symbol::{parse_future_symbol, parse_option_symbol};

/// Exchanges whose every contract counts as a derivative for margin.
const DERIVATIVE_EXCHANGES: &[&str] = &["NFO", "BFO", "MCX", "CDS", "CRYPTO"];

/// Exchanges a position is read as a future on when its symbol is not an
/// option (the funds view's ledger leaves futures out).
const FUTURES_EXCHANGES: &[&str] = &[
    "NFO",
    "BFO",
    "MCX",
    "CDS",
    "NSE_FNO",
    "BSE_FNO",
    "MCX_COMM",
    "NSE_CURRENCY",
    "BSE_CURRENCY",
    "CRYPTO",
];

/// Which leverage setting applies to a contract: an option by side, then a
/// future (by symbol or derivatives exchange) or any NRML product, then
/// cash equity.
#[must_use]
pub fn leverage_class(
    symbol: &str,
    exchange: &str,
    side: Side,
    product: Product,
) -> LeverageSetting {
    let symbol = symbol.trim().to_uppercase();
    let exchange = exchange.trim().to_uppercase();
    if parse_option_symbol(&symbol).is_some() {
        return match side {
            Side::Buy => LeverageSetting::OptionBuy,
            Side::Sell => LeverageSetting::OptionSell,
        };
    }
    let derivative =
        parse_future_symbol(&symbol).is_some() || DERIVATIVE_EXCHANGES.contains(&exchange.as_str());
    if derivative || product == Product::Nrml {
        LeverageSetting::Futures
    } else {
        LeverageSetting::Equity
    }
}

fn leverage(config: &PracticeConfig, setting: LeverageSetting) -> Decimal {
    Decimal::from(match setting {
        LeverageSetting::Equity => config.equity_leverage,
        LeverageSetting::Futures => config.futures_leverage,
        LeverageSetting::OptionBuy => config.option_buy_leverage,
        LeverageSetting::OptionSell => config.option_sell_leverage,
    })
}

/// Margin for `quantity` at `price`: the notional's size over the leverage.
///
/// A leverage of zero, which [`PracticeConfig::validate`] refuses, counts as
/// one.
#[must_use]
pub fn estimate_margin(
    config: &PracticeConfig,
    quantity: u64,
    price: Decimal,
    symbol: &str,
    exchange: &str,
    side: Side,
    product: Product,
) -> Decimal {
    let notional = (Decimal::from(quantity) * price).abs();
    let divisor =
        leverage(config, leverage_class(symbol, exchange, side, product)).max(Decimal::ONE);
    notional / divisor
}

/// Whether a symbol reads as an option: a spelling the option parser takes,
/// or any compact symbol with a digit that ends in CE or PE.
#[must_use]
pub fn is_option_symbol(symbol: &str) -> bool {
    if parse_option_symbol(symbol).is_some() {
        return true;
    }
    let compact: String = symbol.trim().to_uppercase().split_whitespace().collect();
    compact.chars().any(|c| c.is_ascii_digit())
        && (compact.ends_with("CE") || compact.ends_with("PE"))
}

/// Whether a position is a future rather than an option or cash equity:
/// a future's spelling, a symbol ending in FUT, or a derivatives exchange.
#[must_use]
pub fn is_future_position(symbol: &str, exchange: &str) -> bool {
    if is_option_symbol(symbol) {
        return false;
    }
    if parse_future_symbol(symbol).is_some() {
        return true;
    }
    let compact: String = symbol.trim().to_uppercase().split_whitespace().collect();
    if compact.ends_with("FUT") {
        return true;
    }
    FUTURES_EXCHANGES.contains(&exchange.trim().to_uppercase().as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(text: &str) -> Decimal {
        text.parse().expect("decimal")
    }

    #[test]
    fn classes_follow_the_engine() {
        let class =
            |symbol, exchange, side, product| leverage_class(symbol, exchange, side, product);
        assert_eq!(
            class("NIFTY29DEC2624000CE", "NFO", Side::Buy, Product::Mis),
            LeverageSetting::OptionBuy
        );
        assert_eq!(
            class("NIFTY29DEC2624000PE", "NFO", Side::Sell, Product::Nrml),
            LeverageSetting::OptionSell
        );
        assert_eq!(
            class("NIFTY26DECFUT", "NSE", Side::Buy, Product::Mis),
            LeverageSetting::Futures
        );
        assert_eq!(
            class("RELIANCE", "NFO", Side::Buy, Product::Mis),
            LeverageSetting::Futures
        );
        assert_eq!(
            class("SBIN", "NSE", Side::Buy, Product::Nrml),
            LeverageSetting::Futures
        );
        assert_eq!(
            class("SBIN", "NSE", Side::Buy, Product::Cnc),
            LeverageSetting::Equity
        );
    }

    #[test]
    fn margin_is_notional_over_leverage() {
        let config = PracticeConfig {
            futures_leverage: 4,
            ..PracticeConfig::default()
        };
        let margin = estimate_margin(
            &config,
            75,
            d("24000"),
            "NIFTY26DECFUT",
            "NFO",
            Side::Buy,
            Product::Nrml,
        );
        assert_eq!(margin, d("450000"));
        let short = estimate_margin(
            &config,
            10,
            d("-3"),
            "SBIN",
            "NSE",
            Side::Sell,
            Product::Mis,
        );
        assert_eq!(short, d("30"));
    }

    #[test]
    fn futures_for_the_ledger() {
        assert!(is_future_position("NIFTY26DECFUT", "NSE"));
        assert!(is_future_position("NIFTY FUT", "NSE"));
        assert!(is_future_position("USDINR", "NSE_CURRENCY"));
        assert!(!is_future_position("NIFTY29DEC2624000CE", "NFO"));
        assert!(!is_future_position("XYZ1CE", "NFO"));
        assert!(!is_future_position("RELIANCE", "NSE"));
    }
}
