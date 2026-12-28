//! The Practice account's policy: starting capital, leverage by instrument
//! class and the intraday square-off times.

use rust_decimal::Decimal;
use time::Time;

use crate::ist::IstDateTime;

/// Starting capital of a new Practice account: ₹10,00,000.
pub const DEFAULT_STARTING_CAPITAL: Decimal = Decimal::from_parts(1_000_000, 0, 0, false, 0);

/// The largest starting capital or capital adjustment the book takes:
/// ₹10^15. Every amount the book works out stays far inside a decimal's
/// range below it.
pub const MAX_CAPITAL: Decimal = Decimal::from_parts(2_764_472_320, 232_830, 0, false, 0);

const fn clock(hour: u8, minute: u8) -> Time {
    match Time::from_hms(hour, minute, 0) {
        Ok(time) => time,
        Err(_) => panic!("a valid clock time"),
    }
}

/// The intraday (MIS) square-off time on shares the Practice account starts
/// with, IST: Upstox's.
pub const DEFAULT_SQUARE_OFF: Time = clock(15, 20);

/// The square-off time on share and index futures and options the Practice
/// account starts with, IST: Upstox's.
pub const DEFAULT_FNO_SQUARE_OFF: Time = clock(15, 25);

/// The square-off time on MCX the Practice account starts with, IST: Upstox's.
pub const DEFAULT_MCX_SQUARE_OFF: Time = clock(23, 25);

/// Which leverage setting a refusal names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeverageSetting {
    /// Cash equity.
    Equity,
    /// Futures, and NRML on any instrument that is not an option.
    Futures,
    /// Option buying.
    OptionBuy,
    /// Option selling.
    OptionSell,
}

impl LeverageSetting {
    /// The setting's stable code, as the stored configuration names it.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Equity => "equity_leverage",
            Self::Futures => "futures_leverage",
            Self::OptionBuy => "option_buy_leverage",
            Self::OptionSell => "option_sell_leverage",
        }
    }
}

/// Why a configuration is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigRefusal {
    /// The starting capital is not positive, or is past [`MAX_CAPITAL`].
    StartingCapital,
    /// A leverage is not a positive whole number.
    Leverage(LeverageSetting),
}

/// The single Practice account's policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PracticeConfig {
    /// Capital the account starts with, in rupees.
    pub starting_capital: Decimal,
    /// Notional divided by this is the margin on cash equity.
    pub equity_leverage: u32,
    /// The same for futures, and for NRML on anything but an option.
    pub futures_leverage: u32,
    /// The same for buying an option.
    pub option_buy_leverage: u32,
    /// The same for selling an option.
    pub option_sell_leverage: u32,
    /// When intraday positions in shares are squared off, IST.
    pub square_off: Time,
    /// When intraday positions in NSE and BSE futures and options are squared
    /// off, IST.
    pub fno_square_off: Time,
    /// When intraday positions on MCX are squared off, IST.
    pub mcx_square_off: Time,
}

impl Default for PracticeConfig {
    fn default() -> Self {
        Self {
            starting_capital: DEFAULT_STARTING_CAPITAL,
            equity_leverage: 1,
            futures_leverage: 1,
            option_buy_leverage: 1,
            option_sell_leverage: 1,
            square_off: DEFAULT_SQUARE_OFF,
            fno_square_off: DEFAULT_FNO_SQUARE_OFF,
            mcx_square_off: DEFAULT_MCX_SQUARE_OFF,
        }
    }
}

impl PracticeConfig {
    /// A default policy with this starting capital.
    #[must_use]
    pub fn with_capital(starting_capital: Decimal) -> Self {
        Self {
            starting_capital,
            ..Self::default()
        }
    }

    /// Checks the policy in the order the engine does: the capital, then
    /// each leverage.
    ///
    /// # Errors
    ///
    /// The first [`ConfigRefusal`] found.
    pub fn validate(&self) -> Result<(), ConfigRefusal> {
        if self.starting_capital <= Decimal::ZERO || self.starting_capital > MAX_CAPITAL {
            return Err(ConfigRefusal::StartingCapital);
        }
        for (setting, value) in [
            (LeverageSetting::Equity, self.equity_leverage),
            (LeverageSetting::Futures, self.futures_leverage),
            (LeverageSetting::OptionBuy, self.option_buy_leverage),
            (LeverageSetting::OptionSell, self.option_sell_leverage),
        ] {
            if value == 0 {
                return Err(ConfigRefusal::Leverage(setting));
            }
        }
        Ok(())
    }

    /// The intraday square-off time on `exchange`: MCX has its own, and so
    /// do the futures and options exchanges; every other exchange has the
    /// shares'.
    #[must_use]
    pub fn square_off_time(&self, exchange: &str) -> Time {
        match exchange.trim().to_ascii_uppercase().as_str() {
            "MCX" | "MCX_COMM" => self.mcx_square_off,
            "NFO" | "BFO" | "CDS" | "BCD" | "NSE_FNO" | "BSE_FNO" | "NSE_CURRENCY"
            | "BSE_CURRENCY" => self.fno_square_off,
            _ => self.square_off,
        }
    }

    /// Whether intraday positions on `exchange` are due to be squared off at
    /// `now`: from the square-off time to the end of that IST day.
    #[must_use]
    pub fn square_off_due(&self, exchange: &str, now: IstDateTime) -> bool {
        now.time() >= self.square_off_time(exchange)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::date;

    #[test]
    fn the_defaults_are_upstoxs() {
        let config = PracticeConfig::default();
        assert_eq!(config.starting_capital, Decimal::from(1_000_000));
        assert_eq!(MAX_CAPITAL, Decimal::from(1_000_000_000_000_000_i64));
        assert_eq!(config.square_off_time("NSE"), DEFAULT_SQUARE_OFF);
        assert_eq!(config.square_off_time("nfo"), DEFAULT_FNO_SQUARE_OFF);
        for exchange in ["BFO", "BCD", "NSE_CURRENCY", "BSE_CURRENCY"] {
            assert_eq!(config.square_off_time(exchange), DEFAULT_FNO_SQUARE_OFF);
        }
        assert_eq!(config.square_off_time(" mcx "), DEFAULT_MCX_SQUARE_OFF);
        assert_eq!(config.validate(), Ok(()));
    }

    #[test]
    fn square_off_is_due_from_its_minute() {
        let early = clock(14, 50);
        let mcx = clock(23, 0);
        let config = PracticeConfig {
            square_off: clock(14, 0),
            fno_square_off: early,
            mcx_square_off: mcx,
            ..PracticeConfig::default()
        };
        let at = |time| IstDateTime::new(date!(2026 - 12 - 21), time);
        let second_before = |time: Time| time - time::Duration::SECOND;
        assert!(!config.square_off_due("NFO", at(second_before(early))));
        assert!(config.square_off_due("NFO", at(early)));
        assert!(!config.square_off_due("MCX", at(second_before(mcx))));
        assert!(config.square_off_due("MCX", at(mcx)));
        let default = PracticeConfig::default();
        assert!(!default.square_off_due("NSE", at(second_before(DEFAULT_SQUARE_OFF))));
        assert!(default.square_off_due("NSE", at(DEFAULT_SQUARE_OFF)));
    }

    #[test]
    fn refusals_come_in_the_engines_order() {
        let mut config = PracticeConfig::with_capital(Decimal::ZERO);
        config.equity_leverage = 0;
        assert_eq!(config.validate(), Err(ConfigRefusal::StartingCapital));
        config.starting_capital = Decimal::ONE;
        assert_eq!(
            config.validate(),
            Err(ConfigRefusal::Leverage(LeverageSetting::Equity))
        );
        config.equity_leverage = 1;
        config.option_sell_leverage = 0;
        assert_eq!(
            config.validate(),
            Err(ConfigRefusal::Leverage(LeverageSetting::OptionSell))
        );
        config.option_sell_leverage = 1;
        config.starting_capital = MAX_CAPITAL + Decimal::ONE;
        assert_eq!(config.validate(), Err(ConfigRefusal::StartingCapital));
    }
}
