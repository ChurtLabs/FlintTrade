//! The net Greeks of the positions held, one line for each thing they are
//! written on. Each option's Greeks are the broker's, from the same stream
//! as its price; a future or the share itself moves one for one. They are
//! added by `flinttrade-core`'s [`exposures`].
//!
//! Only what has an option in it is shown, and only once every one of its
//! options has its Greeks: a total with a leg missing would mislead.

use std::collections::BTreeMap;

use flinttrade_core::{
    Decimal,
    options::chain::portfolio::{PositionIn, exposures},
};
use flinttrade_view::{en_in, words::desk};

use crate::{close_position::Held, instrument::Instrument, live::prices::LivePrices};

/// One underlying's legs while they are gathered.
#[derive(Default)]
struct Legs {
    legs: Vec<PositionIn>,
    options: bool,
    missing: bool,
}

/// The net Greeks of `held` in words, or `None` when no option is held or
/// none of them has its Greeks yet.
#[must_use]
pub fn words(held: &[Held], live: &LivePrices) -> Option<String> {
    let mut by_name: BTreeMap<String, Legs> = BTreeMap::new();
    for one in held {
        let Some(named) = one.named() else {
            continue;
        };
        let Some(on) = named.underlying() else {
            continue;
        };
        let legs = by_name.entry(on.as_str().to_owned()).or_default();
        legs.options |= named.as_option().is_some();
        // One of an expiry the desk does not know has no Greeks here.
        let leg = one
            .watched(live.book())
            .and_then(|instrument| leg(instrument, one.units(), live));
        match leg {
            Some(leg) => legs.legs.push(leg),
            None => legs.missing = true,
        }
    }
    let lines: Vec<String> = by_name
        .iter()
        .filter(|(_, legs)| legs.options && !legs.missing)
        .map(|(name, legs)| {
            let net = exposures(&legs.legs);
            let signed =
                |v: f64, places| en_in::signed(Decimal::try_from(v).unwrap_or_default(), places);
            desk::net_greeks(
                name,
                &signed(net.net_delta, 2),
                &signed(net.net_gamma, 3),
                &signed(net.net_theta, 0),
                &signed(net.net_vega, 0),
            )
        })
        .collect();
    (!lines.is_empty()).then(|| format!("{}: {}", desk::NET_GREEKS, lines.join(" ")))
}

/// The leg `units` of `instrument` add, or `None` while an option's Greeks
/// are missing.
fn leg(instrument: Instrument, units: i64, live: &LivePrices) -> Option<PositionIn> {
    if instrument.as_option().is_none() {
        return Some(PositionIn {
            delta: 1.0,
            gamma: 0.0,
            theta: 0.0,
            vega: 0.0,
            weight: units,
        });
    }
    let greeks = live.detail(instrument)?.greeks.filter(|greeks| {
        [greeks.delta, greeks.gamma, greeks.theta, greeks.vega]
            .iter()
            .all(|value| value.is_finite())
    })?;
    Some(PositionIn {
        delta: greeks.delta,
        gamma: greeks.gamma,
        theta: greeks.theta,
        vega: greeks.vega,
        weight: units,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live::book::{IdBook, Target, testing::engine_answer};
    use flinttrade_core::ist::IstDateTime;
    use flinttrade_view::engine::{AccountPosition, PriceGreeks, PriceQuote};

    const CALL: &str = "NIFTY22DEC2626000CE";
    const PUT: &str = "NIFTY22DEC2626000PE";
    const FUTURE: &str = "NIFTY29DEC26FUT";

    fn held(symbol: &str, units: i64) -> Held {
        Held::broker(&AccountPosition {
            symbol: symbol.to_owned(),
            contract: Some(symbol.to_owned()),
            exchange: "NFO".to_owned(),
            product: "NRML".to_owned(),
            quantity: units.into(),
            average_price: None,
            last_price: None,
            realised: None,
            unrealised: None,
            pnl: None,
            currency: None,
        })
        .expect("open")
    }

    fn live() -> LivePrices {
        let mut live = LivePrices::default();
        live.set_book(IdBook::from_engine(&engine_answer()));
        live
    }

    fn send(live: &mut LivePrices, one: Instrument, delta: f64) {
        let id = live
            .book()
            .and_then(|b| b.id_of(Target::Instrument(one)))
            .expect("named");
        let quote: PriceQuote = serde_json::from_value(serde_json::json!({
            "instrument": id,
            "greeks": PriceGreeks { iv: 0.13, delta, gamma: 0.001, theta: -10.0, vega: 12.0 },
        }))
        .expect("a quote");
        let time = time::Time::from_hms(10, 20, 0).expect("time");
        live.apply(
            &quote,
            IstDateTime::new(time::macros::date!(2026 - 12 - 15), time),
        );
    }

    #[test]
    fn a_hedged_position_adds_up_on_what_it_is_written_on() {
        let mut live = live();
        let all = [held(CALL, -65), held(PUT, -65), held(FUTURE, 65)];
        // A leg without its Greeks holds the total back.
        send(&mut live, Instrument::nifty_call(26_000), 0.52);
        assert_eq!(words(&all, &live), None);
        send(&mut live, Instrument::nifty_put(26_000), -0.48);
        // -65 x 0.52 + 65 x 0.48 + 65; the others short both options.
        assert_eq!(
            words(&all, &live).as_deref(),
            Some(
                "Net Greeks: NIFTY delta +62.40, gamma -0.130, theta +1,300 a day, \
                 vega -1,560 for 1% in IV."
            )
        );
    }

    #[test]
    fn futures_alone_or_an_expiry_not_known_show_nothing() {
        let mut live = live();
        assert_eq!(words(&[], &live), None);
        assert_eq!(words(&[held(FUTURE, 65)], &live), None);
        send(&mut live, Instrument::nifty_call(26_000), 0.52);
        assert!(words(&[held(CALL, 65)], &live).is_some());
        let far = held("NIFTY26JAN2726000CE", -65);
        assert_eq!(words(&[held(CALL, 65), far], &live), None);
    }
}
