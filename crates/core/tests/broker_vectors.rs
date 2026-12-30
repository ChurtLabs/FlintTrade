//! Broker field mappings: golden vectors recorded from the Python adapters
//! before they moved to this crate, and properties that hold for every broker.
//!
//! The vectors live in `tests/vectors/brokers/<broker>.json`. Their recorder
//! ran the Python copies, which are gone, so the files are fixed. Each case
//! holds what the Python adapter answered and what the Rust port answers
//! (`expected`); they differ only on cases that name a row of the
//! Known-failures register in docs/RUST.md.

use std::path::Path;

use flinttrade_core::brokers::{
    Broker, MapErrorKind, OrderStatus, Validity, delta, dhan, groww, indmoney, kotakneo,
    quantity_convention, status_key, upstox, wire,
};
use flinttrade_core::codes::{Exchange, OrderType, Product, Side};
use flinttrade_core::instrument::QuantityConvention;
use rust_decimal::Decimal;
use serde_json::Value;

fn vectors() -> Vec<(Broker, Value)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/vectors/brokers");
    let mut out = Vec::new();
    for (broker, _) in wire::OPERATIONS {
        let path = dir.join(format!("{}.json", broker.code()));
        let text = std::fs::read_to_string(&path).unwrap_or_else(|_| panic!("{}", path.display()));
        out.push((*broker, serde_json::from_str(&text).expect("vector JSON")));
    }
    out
}

fn answer(broker: Broker, op: &str, args: &[&str]) -> Value {
    match wire::call(broker, op, args) {
        Ok(values) => Value::from(values),
        Err(error) => serde_json::json!({ "error": error.code() }),
    }
}

#[test]
fn every_broker_replays_its_golden_vectors() {
    let register =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/RUST.md"))
            .expect("read docs/RUST.md");
    let mut total = 0;
    let mut failures = Vec::new();
    for (broker, data) in vectors() {
        assert_eq!(data["broker"], broker.code());
        let cases = data["cases"].as_array().expect("cases");
        assert!(cases.len() > 40, "{} has too few cases", broker.code());
        for case in cases {
            let op = case["op"].as_str().expect("op");
            let args: Vec<&str> = case["args"]
                .as_array()
                .expect("args")
                .iter()
                .map(|a| a.as_str().expect("string arg"))
                .collect();
            let got = answer(broker, op, &args);
            if got != case["expected"] {
                failures.push(format!(
                    "{} {op} {args:?}: expected {} got {got}",
                    broker.code(),
                    case["expected"]
                ));
            }
            let python_refused = case["python"].get("refused").is_some();
            let agrees = case["python"] == case["expected"]
                || (python_refused && case["expected"].get("error").is_some());
            match case.get("register").and_then(Value::as_str) {
                Some(key) => assert!(
                    register.contains(&format!("`{key}`")),
                    "register row `{key}` is missing from docs/RUST.md"
                ),
                None => assert!(
                    agrees,
                    "{} {op} {args:?} differs from Python without a register row",
                    broker.code()
                ),
            }
            total += 1;
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert!(total > 700, "only {total} cases");
}

#[test]
fn every_operation_is_covered_by_a_vector_or_a_property() {
    // Operations with no Python counterpart to record from are covered by the
    // properties below instead.
    let property_only = [
        "to_quantity",
        "to_instrument",
        "to_instrument_key",
        "from_validity",
        "from_order_type",
        "from_side",
        "from_product",
        "to_exchange",
    ];
    for (broker, data) in vectors() {
        let recorded: Vec<&str> = data["cases"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["op"].as_str().unwrap())
            .collect();
        let ops = wire::OPERATIONS
            .iter()
            .find(|(b, _)| *b == broker)
            .map(|(_, ops)| *ops)
            .unwrap();
        for (op, _) in ops {
            assert!(
                recorded.contains(op) || property_only.contains(op),
                "{} {op} has no vectors",
                broker.code()
            );
        }
    }
}

/// Exhaustive round trips: every FlintTrade code a broker accepts reads back
/// as itself. The listed exceptions are the documented lossy folds.
#[test]
fn codes_round_trip_for_every_broker() {
    for &exchange in Exchange::ALL {
        if let Ok(seg) = dhan::to_dhan_exchange(exchange) {
            match dhan::from_dhan_exchange(seg) {
                Ok(back) => assert_eq!(back, exchange),
                Err(e) => assert_eq!(e.kind, MapErrorKind::AmbiguousExchange),
            }
        }
        if let Ok(seg) = kotakneo::to_kotakneo_exchange(exchange) {
            let back = kotakneo::from_kotakneo_exchange(seg).unwrap();
            // Index quotes ride the cash segments.
            let folded = match exchange {
                Exchange::NseIndex => Exchange::Nse,
                Exchange::BseIndex => Exchange::Bse,
                other => other,
            };
            assert_eq!(back, folded);
        }
        if let Ok(seg) = upstox::to_upstox_exchange(exchange) {
            assert_eq!(upstox::from_upstox_exchange(seg), Ok(exchange));
            let key = upstox::to_upstox_instrument_key(exchange, "12345").unwrap();
            assert_eq!(
                upstox::from_upstox_instrument_key(&key),
                Ok((exchange, "12345"))
            );
        }
        if let Ok((ex, seg)) = indmoney::to_indmoney_exchange(exchange) {
            assert_eq!(indmoney::from_indmoney_exchange(ex, seg), Ok(exchange));
        }
        if let Ok(code) = indmoney::to_indmoney_scrip_code(exchange, "3045") {
            assert_eq!(
                indmoney::from_indmoney_scrip_code(&code),
                Ok((exchange, "3045"))
            );
        }
        assert_eq!(
            delta::to_delta_exchange(exchange).is_ok(),
            exchange == Exchange::Crypto
        );
        if let Ok((ex, seg)) = groww::to_groww_exchange(exchange) {
            // Index quotes ride the cash segments.
            let folded = match exchange {
                Exchange::NseIndex => Exchange::Nse,
                Exchange::BseIndex => Exchange::Bse,
                other => other,
            };
            assert_eq!(groww::from_groww_exchange(ex, seg), Ok(folded));
            let key = groww::to_groww_exchange_symbol(exchange, "RELIANCE").unwrap();
            assert_eq!(key, format!("{ex}_RELIANCE"));
        }
    }
    for &side in Side::ALL {
        assert_eq!(dhan::from_dhan_side(dhan::to_dhan_side(side)), Ok(side));
        assert_eq!(
            kotakneo::from_kotakneo_side(kotakneo::to_kotakneo_side(side)),
            Ok(side)
        );
        assert_eq!(
            upstox::from_upstox_side(upstox::to_upstox_side(side)),
            Ok(side)
        );
        assert_eq!(
            indmoney::from_indmoney_side(indmoney::to_indmoney_side(side)),
            Ok(side)
        );
        assert_eq!(delta::from_delta_side(delta::to_delta_side(side)), Ok(side));
        assert_eq!(groww::from_groww_side(groww::to_groww_side(side)), Ok(side));
    }
    for &product in Product::ALL {
        assert_eq!(
            dhan::from_dhan_product(dhan::to_dhan_product(product)),
            Ok(product)
        );
        assert_eq!(
            kotakneo::from_kotakneo_product(kotakneo::to_kotakneo_product(product)),
            Ok(product)
        );
        if let Ok(code) = upstox::to_upstox_product(product) {
            // `D` reads back by the instrument's exchange.
            let exchange = if product == Product::Nrml {
                Exchange::Nfo
            } else {
                Exchange::Nse
            };
            assert_eq!(upstox::from_upstox_product(code, exchange), Ok(product));
        }
        if let Ok(code) = indmoney::to_indmoney_product(product) {
            assert_eq!(indmoney::from_indmoney_product(code), Ok(product));
        }
        match groww::to_groww_product(product) {
            Ok(code) => assert_eq!(groww::from_groww_product(code), Ok(product)),
            Err(e) => assert_eq!(e.kind, MapErrorKind::UnsupportedProduct),
        }
    }
    for &order_type in OrderType::ALL {
        assert_eq!(
            dhan::from_dhan_order_type(dhan::to_dhan_order_type(order_type)),
            Ok(order_type)
        );
        assert_eq!(
            kotakneo::from_kotakneo_order_type(kotakneo::to_kotakneo_order_type(order_type)),
            Ok(order_type)
        );
        assert_eq!(
            upstox::from_upstox_order_type(upstox::to_upstox_order_type(order_type)),
            Ok(order_type)
        );
        if let Ok(code) = indmoney::to_indmoney_order_type(order_type) {
            assert_eq!(indmoney::from_indmoney_order_type(code), Ok(order_type));
        }
        let (kind, stop) = delta::to_delta_order_type(order_type);
        assert_eq!(
            delta::from_delta_order_type(kind, stop.unwrap_or("")),
            Ok(order_type)
        );
        assert_eq!(
            groww::from_groww_order_type(groww::to_groww_order_type(order_type)),
            Ok(order_type)
        );
    }
    for &validity in Validity::ALL {
        assert_eq!(
            dhan::from_dhan_validity(dhan::to_dhan_validity(validity)),
            Ok(validity)
        );
        if let Ok(code) = kotakneo::to_kotakneo_validity(validity, Exchange::Nfo) {
            assert_eq!(kotakneo::from_kotakneo_validity(code), Ok(validity));
        }
        if let Ok(code) = upstox::to_upstox_validity(validity) {
            assert_eq!(upstox::from_upstox_validity(code), Ok(validity));
        }
        match groww::to_groww_validity(validity) {
            Ok(code) => assert_eq!(groww::from_groww_validity(code), Ok(validity)),
            Err(e) => assert_eq!(e.kind, MapErrorKind::UnsupportedValidity),
        }
    }
}

type StatusTable = &'static [(&'static str, OrderStatus)];
type StatusReader =
    fn(&str, Decimal, Decimal) -> Result<OrderStatus, flinttrade_core::brokers::BrokerMapError>;

/// Every status in a broker's table maps to that status, and partial
/// promotion only ever turns OPEN into PARTIALLY_FILLED.
#[test]
fn status_tables_are_consistent() {
    let ten = Decimal::from(10);
    let four = Decimal::from(4);
    let tables: [(StatusTable, StatusReader); 5] = [
        (dhan::STATUSES, dhan::from_dhan_order_status),
        (kotakneo::STATUSES, kotakneo::from_kotakneo_order_status),
        (upstox::STATUSES, upstox::from_upstox_order_status),
        (indmoney::STATUSES, indmoney::from_indmoney_order_status),
        (groww::STATUSES, groww::from_groww_order_status),
    ];
    for (table, map) in tables {
        let mut keys = std::collections::BTreeSet::new();
        for &(name, status) in table {
            assert_eq!(status_key(name), name, "table keys are already keys");
            assert!(keys.insert(name), "duplicate {name}");
            assert_eq!(map(name, Decimal::ZERO, Decimal::ZERO), Ok(status));
            assert_eq!(
                map(
                    &name.to_lowercase().replace('_', " "),
                    Decimal::ZERO,
                    Decimal::ZERO
                ),
                Ok(status)
            );
            let partial = map(name, ten, four).unwrap();
            if status == OrderStatus::Open {
                assert_eq!(partial, OrderStatus::PartiallyFilled);
            } else {
                assert_eq!(partial, status);
            }
        }
    }
}

/// A small deterministic generator, so the properties below need no extra
/// crate and fail the same way every run.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        usize::try_from(self.next() % n as u64).unwrap()
    }

    fn text(&mut self) -> String {
        const ALPHABET: &[char] = &[
            'a', 'B', 'z', 'N', 'S', 'E', '_', '-', ' ', '|', ':', '0', '7', '9', 'é', 'İ', '\t',
            'O', 'P', 'D', 'I', 'C', 'M',
        ];
        let len = self.below(12);
        (0..len)
            .map(|_| ALPHABET[self.below(ALPHABET.len())])
            .collect()
    }
}

/// Random strings never panic a reader, and a reader only accepts what its
/// broker documents: anything accepted maps back to the same broker value.
#[test]
fn readers_fail_closed_on_arbitrary_input() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    for _ in 0..20_000 {
        let text = rng.text();
        if let Ok(exchange) = dhan::from_dhan_exchange(&text) {
            assert_eq!(dhan::to_dhan_exchange(exchange), Ok(text.as_str()));
        }
        if let Ok(product) = dhan::from_dhan_product(&text) {
            assert!(
                dhan::to_dhan_product(product) == text || text == "CO" || text == "BO",
                "{text:?}"
            );
        }
        if let Ok(exchange) = upstox::from_upstox_exchange(&text) {
            assert_eq!(upstox::to_upstox_exchange(exchange), Ok(text.as_str()));
        }
        if let Ok((exchange, token)) = upstox::from_upstox_instrument_key(&text) {
            assert_eq!(
                upstox::to_upstox_instrument_key(exchange, token).unwrap(),
                text
            );
        }
        if let Ok((exchange, token)) = indmoney::from_indmoney_scrip_code(&text) {
            assert!(token.len() < text.len());
            assert!(indmoney::to_indmoney_exchange(exchange).is_ok() || exchange.is_quote_only());
        }
        if let Ok(token) = kotakneo::to_kotakneo_token(&text) {
            assert!(token.bytes().all(|b| b.is_ascii_digit()));
        }
        for status in [
            dhan::from_dhan_order_status(&text, Decimal::ZERO, Decimal::ZERO),
            kotakneo::from_kotakneo_order_status(&text, Decimal::ZERO, Decimal::ZERO),
            upstox::from_upstox_order_status(&text, Decimal::ZERO, Decimal::ZERO),
            indmoney::from_indmoney_order_status(&text, Decimal::ZERO, Decimal::ZERO),
            groww::from_groww_order_status(&text, Decimal::ZERO, Decimal::ZERO),
        ]
        .into_iter()
        .flatten()
        {
            assert!(OrderStatus::ALL.contains(&status));
            assert!(!status_key(&text).is_empty());
        }
        let key = status_key(&text);
        assert_eq!(status_key(&key), key, "status_key is idempotent");
        let _ = delta::from_delta_contracts(&text, true, false);
        let _ = delta::to_delta_symbol(&text);
        let _ = dhan::dhan_rejection(&text, &text);
        // Groww readers accept only its documented values, in any case.
        if let Ok(product) = groww::from_groww_product(&text) {
            assert_eq!(
                groww::to_groww_product(product),
                Ok(text.to_uppercase().as_str())
            );
        }
        if let Ok(order_type) = groww::from_groww_order_type(&text) {
            assert_eq!(groww::to_groww_order_type(order_type), text.to_uppercase());
        }
        if let Ok(side) = groww::from_groww_side(&text) {
            assert_eq!(groww::to_groww_side(side), text.to_uppercase());
        }
        for (ex, seg) in [
            (text.as_str(), "CASH"),
            (text.as_str(), "fno"),
            ("nse", text.as_str()),
            ("BSE", text.as_str()),
        ] {
            if let Ok(exchange) = groww::from_groww_exchange(ex, seg) {
                let pair = groww::to_groww_exchange(exchange).unwrap();
                assert_eq!(
                    pair,
                    (ex.to_uppercase().as_str(), seg.to_uppercase().as_str())
                );
            }
        }
        if let Ok(key) = groww::to_groww_exchange_symbol(Exchange::Nse, &text) {
            assert_eq!(key, format!("NSE_{text}"));
            assert_eq!(key.trim(), key);
        }
        let _ = groww::groww_error_kind(400, &text, &text);
    }
}

/// A derivative quantity is accepted exactly when it is a whole number of
/// lots; cash quantities need no lot.
#[test]
fn quantities_are_units_in_whole_lots() {
    let mut rng = Rng(42);
    for _ in 0..5_000 {
        let lot = (rng.next() % 1800) + 1;
        let units = rng.next() % 20_000;
        for exchange in [Exchange::Nfo, Exchange::Bfo] {
            let accepted = [
                dhan::to_dhan_quantity(exchange, units, Some(lot)),
                kotakneo::to_kotakneo_quantity(exchange, units, Some(lot)),
                upstox::to_upstox_quantity(exchange, units, Some(lot)),
            ];
            let groww = groww::to_groww_quantity(exchange, units, Some(lot));
            assert_eq!(groww.is_ok(), units > 0 && units.is_multiple_of(lot));
            for result in accepted {
                if units > 0 && units.is_multiple_of(lot) {
                    assert_eq!(result, Ok(units));
                } else {
                    assert!(result.is_err());
                }
            }
            assert_eq!(
                dhan::to_dhan_quantity(exchange, lot, None)
                    .unwrap_err()
                    .kind,
                MapErrorKind::MissingLotSize
            );
        }
        if units > 0 {
            assert_eq!(
                dhan::to_dhan_quantity(Exchange::Nse, units, None),
                Ok(units)
            );
            assert_eq!(
                indmoney::to_indmoney_quantity(Exchange::Nse, units, None),
                Ok(units)
            );
            assert_eq!(delta::to_delta_quantity(units), Ok(units));
        }
    }
    assert!(indmoney::to_indmoney_quantity(Exchange::Mcx, 10, Some(10)).is_err());
    assert!(groww::to_groww_quantity(Exchange::Mcx, 10, Some(10)).is_err());
}

/// No broker is proven to count a commodity or currency order in units rather
/// than lots, so each refuses the quantity whatever it is.
#[test]
fn a_commodity_or_currency_quantity_is_refused_at_every_broker() {
    for exchange in [
        Exchange::Mcx,
        Exchange::Ncdex,
        Exchange::Nco,
        Exchange::Cds,
        Exchange::Bcd,
    ] {
        for &broker in Broker::ALL {
            assert_eq!(quantity_convention(broker, exchange), None);
        }
        for refused in [
            dhan::to_dhan_quantity(exchange, 100, Some(100)),
            kotakneo::to_kotakneo_quantity(exchange, 100, Some(100)),
            upstox::to_upstox_quantity(exchange, 100, Some(100)),
        ] {
            let kind = refused.expect_err("refused").kind;
            assert!(
                matches!(
                    kind,
                    MapErrorKind::QuantityUnitUnproven | MapErrorKind::UnsupportedExchange
                ),
                "{exchange:?} {kind:?}"
            );
        }
    }
    assert_eq!(
        upstox::to_upstox_quantity(Exchange::Mcx, 100, Some(100))
            .expect_err("refused")
            .kind,
        MapErrorKind::QuantityUnitUnproven
    );
    assert_eq!(
        quantity_convention(Broker::Upstox, Exchange::Nfo),
        Some(QuantityConvention::Units)
    );
}

/// Kotak Neo position accounting: net is buy minus sell, and the realised
/// P&L of a flat position is the whole amount difference.
#[test]
fn kotakneo_positions_add_up() {
    let mut rng = Rng(7);
    let one = Decimal::ONE;
    for _ in 0..2_000 {
        let q = |rng: &mut Rng| Decimal::from(rng.next() % 500);
        let legs = kotakneo::KotakNeoPositionLegs {
            carry_buy: q(&mut rng),
            day_buy: q(&mut rng),
            carry_sell: q(&mut rng),
            day_sell: q(&mut rng),
        };
        let quantities = kotakneo::from_kotakneo_position_quantities(legs).unwrap();
        assert_eq!(quantities.net, quantities.buy - quantities.sell);
        let price = Decimal::from(100 + rng.next() % 50);
        let amounts = kotakneo::KotakNeoPositionAmounts {
            carry_buy: legs.carry_buy * price,
            day_buy: legs.day_buy * price,
            carry_sell: legs.carry_sell * (price + one),
            day_sell: legs.day_sell * (price + one),
        };
        let factors = kotakneo::KotakNeoPriceFactors {
            gen_num: one,
            gen_den: one,
            prc_num: one,
            prc_den: one,
            multiplier: one,
            precision: Decimal::from(2),
        };
        let prices = kotakneo::from_kotakneo_position_prices(legs, amounts, factors).unwrap();
        let matched = quantities.buy.min(quantities.sell);
        assert_eq!(prices.realised_pnl, matched.round_dp(2));
    }
}
