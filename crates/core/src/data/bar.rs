//! The bar check: prices, range, volume and open interest.

use rust_decimal::Decimal;

use super::fault_enum;
use crate::instrument::PriceSign;
use crate::ist::IstDateTime;

/// One bar's prices, volume and open interest.
///
/// The bar's time label (its open, see [`super::time::bar_open`]) travels
/// beside it; this check is about the numbers only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bar {
    /// First traded price in the bar.
    pub open: Decimal,
    /// Highest traded price in the bar.
    pub high: Decimal,
    /// Lowest traded price in the bar.
    pub low: Decimal,
    /// Last traded price in the bar.
    pub close: Decimal,
    /// Traded quantity, when the source gives one. Crypto volume can be
    /// fractional, so this is a decimal.
    pub volume: Option<Decimal>,
    /// Open interest at the bar's close, when the source gives one.
    pub oi: Option<Decimal>,
}

fault_enum! {
    /// Why a bar was refused. [`check_bar`] reports the first that applies,
    /// in this order.
    BarFault, "bar_fault" {
        /// A price, volume or open interest is NaN or infinite. Decimals
        /// cannot be, so [`check_bar`] never returns this; callers that turn
        /// floats into a [`Bar`] use it at that boundary.
        NotFinite => "not_finite",
        /// A price is zero or negative on an instrument whose prices are
        /// positive ([`PriceSign::Positive`]).
        PriceNotPositive => "price_not_positive",
        /// The high is below the low.
        HighBelowLow => "high_below_low",
        /// The open lies outside `[low, high]`.
        OpenOutsideRange => "open_outside_range",
        /// The close lies outside `[low, high]`.
        CloseOutsideRange => "close_outside_range",
        /// The volume is negative.
        VolumeNegative => "volume_negative",
        /// The open interest is negative.
        OiNegative => "oi_negative",
    }
}

fault_enum! {
    /// Why a bar's place in a series was refused.
    SeriesFault, "series_fault" {
        /// The bar does not open strictly after the bar before it: a repeat
        /// or a step back in time.
        NotAscending => "not_ascending",
    }
}

/// Checks one bar of an instrument whose prices have sign `sign`.
///
/// Every price must be one the instrument can trade at: positive, except for
/// commodity futures ([`PriceSign::Any`], from the instrument's exchange and
/// kind), whose prices may be zero or below. The open and the close must lie
/// inside `[low, high]` (equal to either end is fine); volume and open
/// interest, when given, must not be negative.
///
/// # Errors
///
/// The first [`BarFault`] that applies.
pub fn check_bar(bar: &Bar, sign: PriceSign) -> Result<(), BarFault> {
    if [bar.open, bar.high, bar.low, bar.close]
        .iter()
        .any(|price| !sign.allows(*price))
    {
        return Err(BarFault::PriceNotPositive);
    }
    if bar.high < bar.low {
        return Err(BarFault::HighBelowLow);
    }
    if bar.open < bar.low || bar.open > bar.high {
        return Err(BarFault::OpenOutsideRange);
    }
    if bar.close < bar.low || bar.close > bar.high {
        return Err(BarFault::CloseOutsideRange);
    }
    if bar.volume.is_some_and(|volume| volume < Decimal::ZERO) {
        return Err(BarFault::VolumeNegative);
    }
    if bar.oi.is_some_and(|oi| oi < Decimal::ZERO) {
        return Err(BarFault::OiNegative);
    }
    Ok(())
}

/// Checks that a bar opening at `open` may follow one that opened at
/// `previous_open`.
///
/// # Errors
///
/// [`SeriesFault::NotAscending`] unless `open` is strictly later.
pub fn check_ascending(previous_open: IstDateTime, open: IstDateTime) -> Result<(), SeriesFault> {
    if open > previous_open {
        Ok(())
    } else {
        Err(SeriesFault::NotAscending)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dec(value: i64) -> Decimal {
        Decimal::from(value)
    }

    fn check_bar_positive(bar: &Bar) -> Result<(), BarFault> {
        check_bar(bar, PriceSign::Positive)
    }

    fn bar(open: Decimal, high: Decimal, low: Decimal, close: Decimal) -> Bar {
        Bar {
            open,
            high,
            low,
            close,
            volume: Some(dec(10)),
            oi: None,
        }
    }

    #[test]
    fn equal_ends_pass() {
        assert_eq!(
            check_bar_positive(&bar(dec(1), dec(1), dec(1), dec(1))),
            Ok(())
        );
        assert_eq!(
            check_bar_positive(&bar(dec(2), dec(2), dec(1), dec(1))),
            Ok(())
        );
    }

    #[test]
    fn faults_come_in_order() {
        // Zero price wins over a broken range.
        assert_eq!(
            check_bar_positive(&bar(dec(0), dec(1), dec(2), dec(3))),
            Err(BarFault::PriceNotPositive)
        );
        assert_eq!(
            check_bar_positive(&bar(dec(5), dec(1), dec(2), dec(9))),
            Err(BarFault::HighBelowLow)
        );
        assert_eq!(
            check_bar_positive(&bar(dec(5), dec(4), dec(2), dec(9))),
            Err(BarFault::OpenOutsideRange)
        );
        let mut negative = bar(dec(3), dec(4), dec(2), dec(3));
        negative.volume = Some(dec(-1));
        negative.oi = Some(dec(-1));
        assert_eq!(check_bar_positive(&negative), Err(BarFault::VolumeNegative));
        negative.volume = None;
        assert_eq!(check_bar_positive(&negative), Err(BarFault::OiNegative));
    }

    #[test]
    fn commodity_futures_may_price_at_or_below_zero() {
        use crate::codes::Exchange;
        use crate::instrument::InstrumentKind;

        // MCX crude oil, 20 April 2020: settled at -37.63 a barrel.
        let crude = bar(dec(-10), dec(5), dec(-40), dec(-37));
        let future = PriceSign::of(Exchange::Mcx, InstrumentKind::Future);
        assert_eq!(check_bar(&crude, future), Ok(()));
        assert_eq!(
            check_bar(&bar(dec(0), dec(1), dec(0), dec(1)), future),
            Ok(())
        );
        // The range checks still apply below zero.
        assert_eq!(
            check_bar(&bar(dec(-1), dec(-2), dec(-1), dec(-1)), future),
            Err(BarFault::HighBelowLow)
        );
        assert_eq!(
            check_bar(&bar(dec(-50), dec(5), dec(-40), dec(-37)), future),
            Err(BarFault::OpenOutsideRange)
        );
        // Everywhere else a price at or below zero is refused.
        for (exchange, kind) in [
            (Exchange::Mcx, InstrumentKind::Call),
            (Exchange::Mcx, InstrumentKind::Put),
            (Exchange::Nfo, InstrumentKind::Future),
            (Exchange::Nse, InstrumentKind::Equity),
            (Exchange::Cds, InstrumentKind::Future),
            (Exchange::Crypto, InstrumentKind::Future),
            (Exchange::NseIndex, InstrumentKind::Index),
        ] {
            let sign = PriceSign::of(exchange, kind);
            assert_eq!(check_bar(&crude, sign), Err(BarFault::PriceNotPositive));
            assert_eq!(
                check_bar(&bar(dec(0), dec(1), dec(0), dec(1)), sign),
                Err(BarFault::PriceNotPositive)
            );
        }
    }
}
