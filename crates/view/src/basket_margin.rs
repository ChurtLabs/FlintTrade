//! What a broker would block for several orders placed together, as the
//! engine passes it on ([`crate::engine::route::BASKET_MARGIN`]).

use flinttrade_core::Decimal;
use serde::Deserialize;

/// The broker's answer, inside an [`Answer`](crate::engine::Answer).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct BasketMargin {
    /// What is blocked for all of them, with the hedge counted.
    pub together: Decimal,
    /// The same without the hedge; `None` where the broker does not say.
    #[serde(default)]
    pub apart: Option<Decimal>,
}

impl BasketMargin {
    /// What the hedge takes off, when the broker says and it is anything.
    #[must_use]
    pub fn saved(&self) -> Option<Decimal> {
        let saved = self.apart? - self.together;
        (saved > Decimal::ZERO).then_some(saved)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hedge_saves_only_what_the_broker_says_it_does() {
        let read = |text: &str| serde_json::from_str::<BasketMargin>(text).expect("reads");
        let both = read(r#"{"together":"48200.5","apart":"112400.5"}"#);
        assert_eq!(both.saved(), Some(Decimal::from(64_200)));
        assert_eq!(read(r#"{"together":"1","apart":null}"#).saved(), None);
        assert_eq!(read(r#"{"together":"1","apart":"1"}"#).saved(), None);
    }
}
