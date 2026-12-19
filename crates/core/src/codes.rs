//! Stable codes for the market model.
//!
//! Each enum has one code per variant, the same string FlintTrade's Python
//! models and its HTTP API use today, so values cross the PyO3 and JSON
//! boundaries unchanged. None of these types formats display text: the UI
//! turns a code into words.

/// A code that was not recognised.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownCode {
    /// What kind of code was expected, such as `exchange`.
    pub kind: &'static str,
    /// The input that did not match.
    pub value: String,
}

impl std::error::Error for UnknownCode {}

impl std::fmt::Display for UnknownCode {
    // A diagnostic for logs and errors, not UI text.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "unknown {} code {:?}", self.kind, self.value)
    }
}

macro_rules! codes {
    (
        $(#[$meta:meta])*
        $name:ident, $kind:literal {
            $( $(#[$vmeta:meta])* $variant:ident => $code:literal ),+ $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, ::serde::Serialize, ::serde::Deserialize)]
        pub enum $name {
            $( $(#[$vmeta])* #[serde(rename = $code)] $variant ),+
        }

        impl $name {
            /// Every variant, in declaration order.
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            /// The stable code for this value.
            #[must_use]
            pub const fn code(self) -> &'static str {
                match self { $(Self::$variant => $code),+ }
            }

            /// Parses a code exactly as [`Self::code`] writes it.
            ///
            /// # Errors
            ///
            /// [`UnknownCode`](crate::codes::UnknownCode) when `code` is not one of [`Self::ALL`]'s codes.
            pub fn from_code(code: &str) -> Result<Self, $crate::codes::UnknownCode> {
                match code {
                    $($code => Ok(Self::$variant),)+
                    _ => Err($crate::codes::UnknownCode { kind: $kind, value: code.to_owned() }),
                }
            }
        }

        impl std::str::FromStr for $name {
            type Err = $crate::codes::UnknownCode;
            fn from_str(s: &str) -> Result<Self, Self::Err> {
                Self::from_code(s)
            }
        }
    };
}

// Other modules declare their own code enums with the same macro.
pub(crate) use codes;

codes! {
    /// An exchange segment, as FlintTrade names it.
    Exchange, "exchange" {
        /// NSE cash.
        Nse => "NSE",
        /// BSE cash.
        Bse => "BSE",
        /// NSE futures and options.
        Nfo => "NFO",
        /// BSE futures and options.
        Bfo => "BFO",
        /// MCX commodities.
        Mcx => "MCX",
        /// NSE currency derivatives.
        Cds => "CDS",
        /// BSE currency derivatives.
        Bcd => "BCD",
        /// NCDEX commodities.
        Ncdex => "NCDEX",
        /// NSE commodities.
        Nco => "NCO",
        /// NSE indices (quote only).
        NseIndex => "NSE_INDEX",
        /// BSE indices (quote only).
        BseIndex => "BSE_INDEX",
        /// MCX indices (quote only).
        McxIndex => "MCX_INDEX",
        /// Global indices (quote only).
        GlobalIndex => "GLOBAL_INDEX",
        /// Crypto derivatives.
        Crypto => "CRYPTO",
    }
}

impl Exchange {
    /// Whether instruments here can only be quoted, never traded.
    #[must_use]
    pub const fn is_quote_only(self) -> bool {
        matches!(
            self,
            Self::NseIndex | Self::BseIndex | Self::McxIndex | Self::GlobalIndex
        )
    }
}

codes! {
    /// Buy or sell.
    Side, "side" {
        /// Buy.
        Buy => "BUY",
        /// Sell.
        Sell => "SELL",
    }
}

impl Side {
    /// The other side.
    #[must_use]
    pub const fn opposite(self) -> Self {
        match self {
            Self::Buy => Self::Sell,
            Self::Sell => Self::Buy,
        }
    }

    /// +1 for a buy and -1 for a sell, for signed quantities.
    #[must_use]
    pub const fn sign(self) -> i64 {
        match self {
            Self::Buy => 1,
            Self::Sell => -1,
        }
    }
}

codes! {
    /// How an order is priced.
    OrderType, "order type" {
        /// At the market.
        Market => "MARKET",
        /// At a limit price.
        Limit => "LIMIT",
        /// Stop-loss with a limit price.
        StopLimit => "SL",
        /// Stop-loss at the market.
        StopMarket => "SL-M",
    }
}

codes! {
    /// The product an order is placed under.
    Product, "product" {
        /// Intraday.
        Mis => "MIS",
        /// Cash and carry (delivery).
        Cnc => "CNC",
        /// Normal (carry-forward derivatives).
        Nrml => "NRML",
        /// Margin trading facility. An intention, not an eligibility grant.
        Mtf => "MTF",
    }
}

codes! {
    /// Call or put.
    OptionKind, "option kind" {
        /// Call.
        Call => "CE",
        /// Put.
        Put => "PE",
    }
}

codes! {
    /// The app's trading mode. The Mode chip shows it on every screen.
    ///
    /// There are two, and both need a connected broker. The codes are the
    /// ones the order routes use today. Any other code, the old example
    /// mode's included, is unknown.
    Mode, "mode" {
        /// Real market data from a connected broker, simulated fills at real
        /// prices.
        Practice => "practice",
        /// Real orders through the safety chain.
        Live => "live",
    }
}

impl Mode {
    /// Whether orders in this mode reach a broker.
    #[must_use]
    pub const fn sends_to_broker(self) -> bool {
        matches!(self, Self::Live)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip<T>(
        all: &[T],
        code: fn(T) -> &'static str,
        parse: fn(&str) -> Result<T, UnknownCode>,
    ) where
        T: Copy + PartialEq + std::fmt::Debug,
    {
        let mut seen = std::collections::BTreeSet::new();
        for &value in all {
            assert!(seen.insert(code(value)), "duplicate code {}", code(value));
            assert_eq!(parse(code(value)), Ok(value));
        }
    }

    #[test]
    fn every_code_round_trips_and_is_unique() {
        round_trip(Exchange::ALL, Exchange::code, Exchange::from_code);
        round_trip(Side::ALL, Side::code, Side::from_code);
        round_trip(OrderType::ALL, OrderType::code, OrderType::from_code);
        round_trip(Product::ALL, Product::code, Product::from_code);
        round_trip(OptionKind::ALL, OptionKind::code, OptionKind::from_code);
        round_trip(Mode::ALL, Mode::code, Mode::from_code);
    }

    #[test]
    fn unknown_codes_are_refused_not_guessed() {
        assert!(Exchange::from_code("nse").is_err());
        assert!(OrderType::from_code("SLM").is_err());
        assert!(Side::from_code("").is_err());
        // The example mode is gone; its old code reads like any unknown one.
        assert!(Mode::from_code("explore").is_err());
        assert_eq!(Mode::ALL, &[Mode::Practice, Mode::Live]);
    }

    #[test]
    fn serde_uses_the_codes() {
        assert_eq!(
            serde_json::to_string(&OrderType::StopMarket).unwrap(),
            "\"SL-M\""
        );
        assert_eq!(
            serde_json::from_str::<Exchange>("\"NSE_INDEX\"").unwrap(),
            Exchange::NseIndex
        );
    }

    #[test]
    fn side_helpers() {
        assert_eq!(Side::Buy.opposite(), Side::Sell);
        assert_eq!(Side::Sell.sign(), -1);
        assert!(Exchange::NseIndex.is_quote_only());
        assert!(!Exchange::Nfo.is_quote_only());
    }
}
