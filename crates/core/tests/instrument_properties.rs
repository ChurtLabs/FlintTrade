//! Property tests for the instrument model.

use flinttrade_core::Decimal;
use flinttrade_core::codes::Exchange;
use flinttrade_core::instrument::expiry::{ExpiryFormat, format_day_month_year, parse_expiry};
use flinttrade_core::instrument::index::INDICES;
use flinttrade_core::instrument::symbol::{
    ContractExpiry, ContractSymbol, classify_symbol, format_contract, normalise_symbol,
    parse_canonical_future, parse_canonical_option, parse_contract, parse_exchange_contract,
    parse_symbol,
};
use flinttrade_core::instrument::{
    InstrumentKind, LotRevision, LotSchedule, LotTerms, QuantityConvention, SymbolStyle,
};
use proptest::prelude::*;
use time::{Date, Month};

fn date_in(years: std::ops::RangeInclusive<i32>) -> impl Strategy<Value = Date> {
    (years, 1u8..=12, 1u8..=31).prop_filter_map("a real date", |(year, month, day)| {
        Date::from_calendar_date(year, Month::try_from(month).ok()?, day).ok()
    })
}

fn underlying() -> impl Strategy<Value = String> {
    prop_oneof![
        proptest::sample::select(
            INDICES
                .iter()
                .map(|entry| entry.code.to_owned())
                .collect::<Vec<_>>()
        ),
        "[A-Z]{2,10}",
        "[A-Z]{1,4}&[A-Z]{1,4}",
        "[A-Z]{2,6}-[A-Z]{2,6}",
    ]
}

fn strike() -> impl Strategy<Value = Decimal> {
    (1u64..200_000, prop_oneof![Just(0u32), 1u32..100]).prop_map(|(whole, hundredths)| {
        (Decimal::from(whole) + Decimal::new(i64::from(hundredths), 2)).normalize()
    })
}

fn kind() -> impl Strategy<Value = InstrumentKind> {
    proptest::sample::select(vec![
        InstrumentKind::Future,
        InstrumentKind::Call,
        InstrumentKind::Put,
    ])
}

fn contract(
    expiry: impl Strategy<Value = ContractExpiry>,
) -> impl Strategy<Value = ContractSymbol> {
    (underlying(), expiry, kind(), strike()).prop_map(|(underlying, expiry, kind, strike)| {
        ContractSymbol {
            underlying,
            expiry_token: String::new(),
            expiry,
            kind,
            strike: (kind != InstrumentKind::Future).then_some(strike),
        }
    })
}

fn month_expiry() -> impl Strategy<Value = ContractExpiry> {
    (2000i32..=2099, 1u8..=12).prop_map(|(year, month)| ContractExpiry::Month {
        year,
        month: Month::try_from(month).expect("month"),
    })
}

fn same_contract(a: &ContractSymbol, b: &ContractSymbol) -> bool {
    a.underlying == b.underlying && a.expiry == b.expiry && a.kind == b.kind && a.strike == b.strike
}

proptest! {
    // No regression files: a failure is turned into a named unit test instead.
    #![proptest_config(ProptestConfig {
        cases: 512,
        failure_persistence: None,
        ..ProptestConfig::default()
    })]

    #[test]
    fn canonical_round_trips(
        contract in prop_oneof![
            contract(date_in(2000..=2099).prop_map(ContractExpiry::Date)),
            contract(month_expiry()),
        ]
    ) {
        let text = format_contract(SymbolStyle::Canonical, &contract).expect("format");
        let parsed = parse_contract(SymbolStyle::Canonical, &text).expect("parse");
        prop_assert!(same_contract(&parsed, &contract), "{text}: {parsed:?}");
        prop_assert_eq!(format_contract(SymbolStyle::Canonical, &parsed).expect("format"), text);
    }

    #[test]
    fn exchange_round_trips(
        contract in prop_oneof![
            contract(month_expiry()),
            contract(date_in(2000..=2099).prop_map(ContractExpiry::Date))
                .prop_filter("futures are monthly", |c| c.kind != InstrumentKind::Future),
        ]
    ) {
        let text = format_contract(SymbolStyle::Exchange, &contract).expect("format");
        let parsed = parse_exchange_contract(&text).expect("parse");
        prop_assert!(same_contract(&parsed, &contract), "{text}: {parsed:?}");
    }

    #[test]
    fn day_month_year_round_trips(date in date_in(2000..=2099)) {
        let text = format_day_month_year(date);
        prop_assert_eq!(parse_expiry(&text, &[ExpiryFormat::DayMonthYear]), Ok(date));
    }

    #[test]
    fn cash_segments_hold_only_equity(symbol in "\\PC{1,24}", style in proptest::sample::select(SymbolStyle::ALL)) {
        for exchange in [Exchange::Nse, Exchange::Bse] {
            if let Ok(parsed) = parse_symbol(exchange, &symbol, style) {
                prop_assert_eq!(parsed.kind, InstrumentKind::Equity);
                prop_assert!(parsed.contract.is_none());
            }
        }
    }

    #[test]
    fn readers_never_panic(symbol in "\\PC{0,32}") {
        let _ = parse_canonical_option(&symbol);
        let _ = parse_canonical_future(&symbol);
        let _ = parse_exchange_contract(&symbol);
        let _ = classify_symbol(&symbol);
        let _ = normalise_symbol(&symbol);
        let _ = parse_expiry(&symbol, ExpiryFormat::ALL);
        for exchange in Exchange::ALL {
            let _ = parse_symbol(*exchange, &symbol, SymbolStyle::Canonical);
            let _ = parse_symbol(*exchange, &symbol, SymbolStyle::Exchange);
        }
    }

    #[test]
    fn normalising_is_idempotent(symbol in "[ A-Za-z0-9&_-]{0,20}") {
        let once = normalise_symbol(&symbol);
        prop_assert_eq!(normalise_symbol(&once), once.clone());
    }

    #[test]
    fn broker_quantities_round_trip(lot_size in 1u64..10_000, lots in 0u64..100_000, extra in 1u64..10_000) {
        let terms = LotTerms::per_unit(lot_size);
        for convention in QuantityConvention::ALL {
            let quantity = terms.broker_quantity(lots, *convention).expect("fits");
            prop_assert_eq!(terms.lots_from_broker(quantity, *convention), Ok(lots));
        }
        let ragged = lots * lot_size + extra % lot_size;
        if extra % lot_size != 0 {
            prop_assert!(terms.lots_from_broker(ragged, QuantityConvention::Units).is_err());
        }
    }

    #[test]
    fn schedule_uses_the_latest_revision_in_force(
        days in proptest::collection::btree_set(0i32..3_000, 1..6),
        probe in 0i32..3_200,
    ) {
        let start = Date::from_calendar_date(2020, Month::January, 1).expect("date");
        let revisions: Vec<LotRevision> = days
            .iter()
            .enumerate()
            .map(|(at, offset)| LotRevision {
                effective_from: start + time::Duration::days(i64::from(*offset)),
                terms: LotTerms::per_unit(u64::try_from(at).expect("small") + 1),
            })
            .collect();
        let schedule = LotSchedule::new(revisions.clone()).expect("schedule");
        let day = start + time::Duration::days(i64::from(probe));
        let want = revisions.iter().filter(|r| r.effective_from <= day).max_by_key(|r| r.effective_from).map(|r| r.terms);
        prop_assert_eq!(schedule.on(day).copied(), want);
    }
}
