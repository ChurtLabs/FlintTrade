//! An option's IV and Greeks, worked out here for a broker that sends none.
//!
//! They come from the option's own last price and a forward on the day's
//! expiry: the future an MCX option is on, or put-call parity at the strike
//! whose call and put both traded just now, or else the index's or share's
//! own price. Interest is left out, which over the weeks these options live
//! moves delta by a few hundredths.

use std::collections::HashMap;
use std::sync::Arc;

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::options::black76::Black76;
use flinttrade_core::options::expiry::years_to_expiry;
use flinttrade_core::options::forward::{ParityQuote, choose};
use flinttrade_core::options::{OptionKind, RiskFreeRate};
use flinttrade_feed::model::{Detail, Greeks, InstrumentId, Quote};

use super::source::Wants;

/// How long ago a call or put may have traded to take part in parity.
const TRADED_WITHIN: time::Duration = time::Duration::minutes(2);
/// How far from the underlying's own price a strike, or the forward found
/// from it, may be.
const NEAR: f64 = 0.05;
/// How long until an instrument that is in no chain is looked up again.
const LOOK_AGAIN: time::Duration = time::Duration::seconds(30);

/// One strike's call and put.
#[derive(Debug, Clone, PartialEq)]
pub struct Strike {
    /// The strike.
    pub strike: f64,
    /// Its call.
    pub call: Option<InstrumentId>,
    /// Its put.
    pub put: Option<InstrumentId>,
}

/// The options on one underlying that expire together.
#[derive(Debug, Clone, PartialEq)]
pub struct Chain {
    /// The index or share they are on, or the future for a commodity's.
    pub on: InstrumentId,
    /// When they expire.
    pub expires: IstDateTime,
    /// The strikes.
    pub strikes: Vec<Strike>,
}

impl Chain {
    /// `instrument`'s strike, and whether it is the call or the put.
    fn option(&self, instrument: &InstrumentId) -> Option<(f64, OptionKind)> {
        self.strikes.iter().find_map(|strike| {
            if strike.call.as_ref() == Some(instrument) {
                Some((strike.strike, OptionKind::Call))
            } else if strike.put.as_ref() == Some(instrument) {
                Some((strike.strike, OptionKind::Put))
            } else {
                None
            }
        })
    }

    /// Whether `instrument` is one of these options.
    #[must_use]
    pub fn holds(&self, instrument: &InstrumentId) -> bool {
        self.option(instrument).is_some()
    }
}

/// The chain an option is in; `None` for anything else, or while the
/// exchanges' lists are not in.
pub type Chains = Arc<dyn Fn(&InstrumentId) -> Option<Arc<Chain>> + Send + Sync>;

/// What one feed's Greeks are worked out from.
#[derive(Default)]
pub(super) struct Worked {
    chains: Option<Chains>,
    known: HashMap<InstrumentId, Arc<Chain>>,
    unknown: HashMap<InstrumentId, IstDateTime>,
    lasts: HashMap<InstrumentId, (f64, Option<IstDateTime>)>,
}

impl Worked {
    /// Finds options by `chains` from now on.
    pub(super) fn by(&mut self, chains: Chains) {
        *self = Self {
            chains: Some(chains),
            ..Self::default()
        };
    }

    fn chain(&mut self, instrument: &InstrumentId, now: IstDateTime) -> Option<Arc<Chain>> {
        if let Some(chain) = self.known.get(instrument) {
            return Some(Arc::clone(chain));
        }
        let chains = self.chains.as_ref()?;
        if let Some(looked) = self.unknown.get(instrument)
            && (now.as_offset() - looked.as_offset()).abs() < LOOK_AGAIN
        {
            return None;
        }
        let Some(chain) = chains(instrument) else {
            self.unknown.insert(instrument.clone(), now);
            return None;
        };
        // The whole chain at once: its other options come next.
        let options = (chain.strikes.iter()).flat_map(|s| [&s.call, &s.put]);
        for option in options.flatten() {
            self.unknown.remove(option);
            self.known.insert(option.clone(), Arc::clone(&chain));
        }
        Some(chain)
    }

    /// What must be streamed beside `wants` for their Greeks.
    pub(super) fn beside(&mut self, wants: &Wants, now: IstDateTime) -> Wants {
        if self.chains.is_none() {
            return Wants::new();
        }
        wants
            .iter()
            .filter(|(_, detail)| **detail >= Detail::Greeks)
            .filter_map(|(instrument, _)| self.chain(instrument, now))
            .map(|chain| (chain.on.clone(), Detail::Last))
            .collect()
    }

    /// Takes in the last prices of `quotes`.
    pub(super) fn saw(&mut self, quotes: &[Quote]) {
        if self.chains.is_none() {
            return;
        }
        for quote in quotes {
            if let Some(last) = quote.last_price.and_then(float) {
                self.lasts
                    .insert(quote.instrument.clone(), (last, quote.last_traded_at));
            }
        }
    }

    /// Forgets what is streamed no more: its last price only ages.
    pub(super) fn keep(&mut self, wants: &Wants) {
        self.lasts
            .retain(|instrument, _| wants.contains_key(instrument));
        self.known.retain(|_, chain| wants.contains_key(&chain.on));
    }

    /// The IV and Greeks of the option `quote` is of.
    pub(super) fn greeks(&mut self, quote: &Quote, now: IstDateTime) -> Option<Greeks> {
        let chain = self.chain(&quote.instrument, now)?;
        let (strike, kind) = chain.option(&quote.instrument)?;
        let last = quote.last_price.and_then(float)?;
        let years = years_to_expiry(now, chain.expires);
        let rate = RiskFreeRate::new(0.0, now.date()).ok()?;
        let spot = self.lasts.get(&chain.on)?.0;
        let forward = self.forward(&chain, spot, years, rate, now)?;
        let option = Black76::new(kind, forward, strike, years, rate).ok()?;
        let iv = option.implied_volatility(last).ok()?;
        let greeks = option.greeks(iv).ok()?;
        Some(Greeks {
            iv,
            delta: greeks.delta,
            gamma: greeks.gamma,
            theta: greeks.theta,
            vega: greeks.vega,
        })
    }

    fn forward(
        &self,
        chain: &Chain,
        spot: f64,
        years: f64,
        rate: RiskFreeRate,
        now: IstDateTime,
    ) -> Option<f64> {
        let near = |price: f64| (price - spot).abs() <= spot * NEAR;
        let traded = |option: &Option<InstrumentId>| {
            let (last, at) = self.lasts.get(option.as_ref()?)?;
            let age = now.as_offset() - (*at)?.as_offset();
            (age <= TRADED_WITHIN).then_some(*last)
        };
        let pairs: Vec<ParityQuote> = chain
            .strikes
            .iter()
            .filter(|strike| near(strike.strike))
            .filter_map(|strike| {
                Some(ParityQuote {
                    strike: strike.strike,
                    call: traded(&strike.call)?,
                    put: traded(&strike.put)?,
                })
            })
            .collect();
        choose(None, &pairs, Some(spot), rate, 0.0, years)
            .map(|forward| forward.price)
            .filter(|forward| near(*forward))
            .or(Some(spot))
    }
}

fn float(price: Decimal) -> Option<f64> {
    f64::try_from(price).ok()
}

#[cfg(test)]
mod tests {
    use time::macros::{date, time};

    use super::*;

    const FORWARD: f64 = 26_130.0;

    fn id(text: &str) -> InstrumentId {
        text.parse().expect("an id")
    }

    fn now() -> IstDateTime {
        IstDateTime::new(date!(2026 - 12 - 18), time!(10:30))
    }

    fn chain() -> Chain {
        let strikes = [26_000, 26_100, 26_200];
        Chain {
            on: id("NSE_INDEX:Nifty 50"),
            expires: IstDateTime::new(date!(2026 - 12 - 29), time!(15:30)),
            strikes: strikes
                .iter()
                .map(|strike| Strike {
                    strike: f64::from(*strike),
                    call: Some(id(&format!("NFO:{strike}1"))),
                    put: Some(id(&format!("NFO:{strike}2"))),
                })
                .collect(),
        }
    }

    fn quote(instrument: &str, price: f64, at: IstDateTime) -> Quote {
        Quote {
            instrument: id(instrument),
            detail: Some(Detail::Greeks),
            last_price: flinttrade_feed::price::read(price),
            last_quantity: None,
            last_traded_at: Some(at),
            previous_close: None,
            volume: None,
            open_interest: None,
            greeks: None,
            depth: Vec::new(),
        }
    }

    /// The price at 14% volatility on [`FORWARD`].
    fn priced(kind: OptionKind, strike: f64) -> f64 {
        let years = years_to_expiry(now(), chain().expires);
        let rate = RiskFreeRate::new(0.0, now().date()).expect("rate");
        let option = Black76::new(kind, FORWARD, strike, years, rate).expect("option");
        option.price(0.14).expect("price")
    }

    fn worked() -> Worked {
        let mut worked = Worked::default();
        worked.by(Arc::new(|instrument: &InstrumentId| {
            let chain = chain();
            chain.holds(instrument).then(|| Arc::new(chain))
        }));
        worked
    }

    #[test]
    fn a_strikes_call_and_put_give_the_forward_where_both_just_traded() {
        let mut worked = worked();
        let call = quote("NFO:261001", priced(OptionKind::Call, 26_100.0), now());
        let put = quote("NFO:261002", priced(OptionKind::Put, 26_100.0), now());
        // The index itself is well under the forward.
        worked.saw(&[
            quote("NSE_INDEX:Nifty 50", 26_050.0, now()),
            call.clone(),
            put.clone(),
        ]);
        for quote in [call, put] {
            let greeks = worked.greeks(&quote, now()).expect("greeks");
            assert!((greeks.iv - 0.14).abs() < 1e-3, "{greeks:?}");
        }
    }

    #[test]
    fn a_put_that_last_traded_long_ago_gives_no_forward() {
        let mut worked = worked();
        let call = quote("NFO:261001", priced(OptionKind::Call, 26_100.0), now());
        let early = IstDateTime::new(date!(2026 - 12 - 18), time!(9:20));
        worked.saw(&[
            quote("NSE_INDEX:Nifty 50", FORWARD, now()),
            call.clone(),
            quote("NFO:261002", 400.0, early),
        ]);
        let greeks = worked.greeks(&call, now()).expect("greeks");
        assert!((greeks.iv - 0.14).abs() < 1e-3, "{greeks:?}");
    }

    #[test]
    fn nothing_is_made_up_where_a_price_is_missing_or_cannot_be_right() {
        let mut worked = worked();
        let call = quote("NFO:260001", 200.0, now());
        assert_eq!(worked.greeks(&call, now()), None, "no index price");
        worked.saw(&[quote("NSE_INDEX:Nifty 50", FORWARD, now())]);
        let below = quote("NFO:260001", 20.0, now());
        assert_eq!(worked.greeks(&below, now()), None, "under its own worth");
        let share = quote("NSE:INE002A01018", 1_400.0, now());
        assert_eq!(worked.greeks(&share, now()), None);
    }
}
