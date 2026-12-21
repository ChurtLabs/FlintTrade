//! Property tests for the Practice book: whatever orders and live prices
//! arrive, the book stays consistent with itself.

use flinttrade_core::Decimal;
use flinttrade_core::codes::{OrderType, Product, Side};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::practice::{
    ModifyRequest, PlaceRequest, PracticeBook, PracticeConfig, PracticeStatus,
};
use proptest::prelude::*;

const CONTRACTS: &[(&str, &str)] = &[
    ("SBIN", "NSE"),
    ("NIFTY26DECFUT", "NFO"),
    ("NIFTY29DEC2624000CE", "NFO"),
];

#[derive(Debug, Clone)]
enum Step {
    Place {
        contract: usize,
        side: Side,
        quantity: i64,
        price: Decimal,
        order_type: OrderType,
        trigger: Decimal,
        product: Product,
        exit_only: bool,
    },
    Tick {
        contract: usize,
        ltp: Decimal,
    },
    Cancel(u64),
    Modify {
        order: u64,
        quantity: i64,
        price: Decimal,
    },
    CancelAll,
}

/// Prices from 95.00 to 105.00 on a 0.05 grid, so live prices often meet
/// resting orders.
fn price() -> impl Strategy<Value = Decimal> {
    (1_900_i64..=2_100).prop_map(|steps| Decimal::new(steps * 5, 2))
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        6 => (
            0..CONTRACTS.len(),
            prop_oneof![Just(Side::Buy), Just(Side::Sell)],
            -1_i64..20,
            price(),
            prop_oneof![
                Just(OrderType::Market),
                Just(OrderType::Limit),
                Just(OrderType::StopLimit),
                Just(OrderType::StopMarket)
            ],
            price(),
            prop_oneof![Just(Product::Mis), Just(Product::Nrml)],
            prop::bool::weighted(0.1),
        )
            .prop_map(
                |(contract, side, quantity, price, order_type, trigger, product, exit_only)| Step::Place {
                    contract,
                    side,
                    quantity,
                    price,
                    order_type,
                    trigger,
                    product,
                    exit_only,
                }
            ),
        4 => (0..CONTRACTS.len(), price()).prop_map(|(contract, ltp)| Step::Tick { contract, ltp }),
        1 => (1_u64..20).prop_map(Step::Cancel),
        1 => (1_u64..20, 1_i64..60, price()).prop_map(|(order, quantity, price)| Step::Modify {
            order,
            quantity,
            price,
        }),
        1 => Just(Step::CancelAll),
    ]
}

fn apply(book: &mut PracticeBook, step: &Step, now: IstDateTime) -> bool {
    match step {
        Step::Place {
            contract,
            side,
            quantity,
            price,
            order_type,
            trigger,
            product,
            exit_only,
        } => {
            let (symbol, exchange) = CONTRACTS[*contract];
            let mut request = PlaceRequest::market(symbol, exchange, *side, *quantity, *price);
            request.order_type = *order_type;
            request.trigger_price =
                if matches!(order_type, OrderType::StopLimit | OrderType::StopMarket) {
                    *trigger
                } else {
                    Decimal::ZERO
                };
            if *order_type == OrderType::StopMarket {
                request.price = Decimal::ZERO;
            }
            request.product = *product;
            request.exit_only = *exit_only;
            book.place(&request, now).is_ok()
        }
        Step::Tick { contract, ltp } => {
            let (symbol, exchange) = CONTRACTS[*contract];
            book.process_tick(exchange, symbol, *ltp, now);
            true
        }
        Step::Cancel(order) => book.cancel(*order, now).is_ok(),
        Step::Modify {
            order,
            quantity,
            price,
        } => {
            let request = ModifyRequest {
                quantity: Some(*quantity),
                price: Some(*price),
                ..ModifyRequest::default()
            };
            book.modify(*order, &request, now).is_ok()
        }
        Step::CancelAll => {
            book.cancel_all(now);
            true
        }
    }
}

fn check(book: &PracticeBook) {
    // The stored margin is what the book would work out now.
    let mut fresh = book.clone();
    fresh.refresh_used_margin();
    assert_eq!(fresh.capital.used_margin, book.capital.used_margin);
    // Capital moves only by realised P&L. An average that does not end (a
    // third) is held to 28 significant digits, so the sums may part in the
    // last of them.
    let realised: Decimal = book.positions.iter().map(|p| p.realised_pnl).sum();
    let gap = (book.capital.current - (book.capital.initial + realised)).abs();
    assert!(
        gap <= Decimal::new(1, 18),
        "capital {} against {}",
        book.capital.current,
        realised
    );
    // Each position nets its own fills, and Practice never opens a short.
    for position in &book.positions {
        let net: i64 = book
            .trades
            .iter()
            .filter(|t| {
                t.symbol == position.symbol
                    && t.exchange == position.exchange
                    && t.product == position.product
            })
            .map(|t| i64::try_from(t.quantity).expect("quantity") * t.side.sign())
            .sum();
        assert_eq!(net, position.net_qty);
        assert!(position.net_qty >= 0);
        assert_eq!(
            position.buy_qty - position.sell_qty,
            position.net_qty.unsigned_abs()
        );
    }
    // Resting sells never exceed the long position they sell.
    for position in &book.positions {
        let resting: u64 = book
            .orders
            .iter()
            .filter(|o| {
                o.status == PracticeStatus::Pending
                    && o.side == Side::Sell
                    && o.symbol == position.symbol
                    && o.exchange == position.exchange
                    && o.product == position.product
            })
            .map(|o| o.quantity)
            .sum();
        assert!(resting <= position.net_qty.unsigned_abs());
    }
    // Every completed order has exactly one fill, at its fill price.
    for order in &book.orders {
        let fills: Vec<_> = book
            .trades
            .iter()
            .filter(|t| t.order_id == order.id)
            .collect();
        if order.status == PracticeStatus::Complete {
            assert_eq!(fills.len(), 1);
            assert_eq!(Some(fills[0].price), order.fill_price);
            assert_eq!(order.filled_qty, order.quantity);
        } else {
            assert!(fills.is_empty());
            assert_eq!(order.filled_qty, 0);
        }
    }
    assert!(book.capital_view().available >= Decimal::ZERO);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn the_book_stays_consistent(steps in prop::collection::vec(step(), 1..100)) {
        let config = PracticeConfig {
            futures_leverage: 5,
            ..PracticeConfig::with_capital(Decimal::new(20_000, 0))
        };
        let mut book = PracticeBook::new(config).expect("config");
        let start = 1_797_827_400_i64;
        for (index, step) in steps.iter().enumerate() {
            let now = IstDateTime::from_unix_millis((start + 60 * i64::try_from(index).expect("index")) * 1000)
                .expect("time");
            let before = book.clone();
            let accepted = apply(&mut book, step, now);
            if !accepted {
                // A refusal leaves the book as it was.
                prop_assert_eq!(&before, &book);
            }
            check(&book);
        }
    }
}
