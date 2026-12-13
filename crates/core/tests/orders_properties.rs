//! Property tests for the order maths: freeze chunks and tick rounding.

use flinttrade_core::Decimal;
use flinttrade_core::codes::Side;
use flinttrade_core::orders::charges::{ChargeExchange, Segment, calculate_leg};
use flinttrade_core::orders::freeze::{MAX_CHUNKS, QuantityRefusal, freeze_chunks};
use flinttrade_core::orders::tick::{TickRounding, is_on_tick, round_to_tick};
use proptest::prelude::*;
use time::macros::date;

fn rounding() -> impl Strategy<Value = TickRounding> {
    prop_oneof![
        Just(TickRounding::Down),
        Just(TickRounding::Up),
        Just(TickRounding::Nearest)
    ]
}

/// Ticks the exchanges use: 0.01, 0.05, 0.10, 0.25, 0.5, 1, 5.
fn tick() -> impl Strategy<Value = Decimal> {
    prop_oneof![
        Just(Decimal::new(1, 2)),
        Just(Decimal::new(5, 2)),
        Just(Decimal::new(10, 2)),
        Just(Decimal::new(25, 2)),
        Just(Decimal::new(5, 1)),
        Just(Decimal::ONE),
        Just(Decimal::new(5, 0)),
    ]
}

/// Prices from 0.0001 to about 10 lakh rupees, up to four places.
fn price() -> impl Strategy<Value = Decimal> {
    (0_i64..10_000_000_000).prop_map(|units| Decimal::new(units, 4))
}

proptest! {
    #[test]
    fn freeze_chunks_are_whole_lots_within_the_freeze(
        lot in 1_u64..2_000,
        freeze_lots in 1_u64..200,
        extra in 0_u64..2_000,
        lots in 1_u64..5_000,
    ) {
        // A freeze that need not be a whole number of lots.
        let freeze = lot * freeze_lots + extra % lot;
        let quantity = lot * lots;
        match freeze_chunks(quantity, lot, freeze) {
            Ok(chunks) => {
                prop_assert_eq!(chunks.iter().sum::<u64>(), quantity);
                prop_assert!(u64::try_from(chunks.len()).unwrap() <= MAX_CHUNKS);
                for chunk in chunks {
                    prop_assert!(chunk > 0);
                    prop_assert_eq!(chunk % lot, 0);
                    prop_assert!(chunk <= freeze);
                }
            }
            Err(QuantityRefusal::TooManyOrders { orders }) => prop_assert!(orders > MAX_CHUNKS),
            Err(other) => prop_assert!(false, "refused {:?}", other),
        }
    }

    #[test]
    fn freeze_chunks_refuse_what_cannot_be_split(
        lot in 2_u64..2_000,
        quantity in 1_u64..1_000_000,
        freeze in 0_u64..4_000,
    ) {
        let found = freeze_chunks(quantity, lot, freeze);
        if freeze < lot || !quantity.is_multiple_of(lot) {
            prop_assert!(found.is_err());
        }
    }

    #[test]
    fn tick_rounding_lands_on_the_grid_and_is_idempotent(
        value in price(),
        step in tick(),
        how in rounding(),
    ) {
        let once = round_to_tick(value, step, how).unwrap();
        prop_assert!(is_on_tick(once, step).unwrap());
        prop_assert_eq!(round_to_tick(once, step, how).unwrap(), once);
        // Never more than one tick away, and on the asked-for side.
        prop_assert!((once - value).abs() < step);
        match how {
            TickRounding::Down => prop_assert!(once <= value),
            TickRounding::Up => prop_assert!(once >= value),
            TickRounding::Nearest => prop_assert!((once - value).abs() * Decimal::TWO <= step),
        }
    }

    /// The breakdown adds up, and GST is 18% of the taxable services
    /// (exchange charges, SEBI fee, brokerage), worked out here by hand.
    #[test]
    fn charge_legs_add_up(
        paise in 1_i64..1_000_000_000,
        buy in any::<bool>(),
        segment in prop_oneof![
            Just(Segment::EquityDelivery),
            Just(Segment::EquityIntraday),
            Just(Segment::EquityFutures),
            Just(Segment::EquityOptions),
        ],
        brokerage in 0_i64..5_000,
    ) {
        let value = Decimal::new(paise, 2);
        let side = if buy { Side::Buy } else { Side::Sell };
        let leg = calculate_leg(
            ChargeExchange::Nse, segment, value, side, date!(2026 - 04 - 01),
            Decimal::new(brokerage, 2), 0,
        ).unwrap();
        prop_assert_eq!(
            leg.total,
            leg.stt + leg.exchange_charges + leg.sebi_fee + leg.stamp_duty + leg.gst + leg.brokerage
        );
        let gst = (leg.exchange_charges + leg.sebi_fee + leg.brokerage) * Decimal::new(18, 2);
        // Each part is rounded to the paisa before GST, so allow one paisa.
        prop_assert!((leg.gst - gst).abs() <= Decimal::new(1, 2), "{} vs {}", leg.gst, gst);
        prop_assert!(leg.stt >= Decimal::ZERO && leg.stamp_duty >= Decimal::ZERO);
        if buy {
            // No STT on buying futures or options.
            if matches!(segment, Segment::EquityFutures | Segment::EquityOptions) {
                prop_assert_eq!(leg.stt, Decimal::ZERO);
            }
        } else {
            // Stamp duty is charged to the buyer only.
            prop_assert_eq!(leg.stamp_duty, Decimal::ZERO);
        }
    }
}
