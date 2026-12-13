//! Property tests for the chart and link-bus contracts: whatever Rust writes,
//! it reads back unchanged, strictly and through the terminal-compatible
//! normaliser alike.

use flinttrade_core::Decimal;
use flinttrade_core::chart::drawing::{
    self, Drawing, DrawingKind, DrawingSet, DrawingStyle, Figure, LineStyle, LineWidth, Note,
    Point, Rgb, Segment, Triple,
};
use flinttrade_core::chart::indicator::{IndicatorOutput, SeriesRole, SubSeries};
use flinttrade_core::contract::{self, Fault, MAX_TIME, MIN_TIME};
use proptest::prelude::*;

fn price() -> impl Strategy<Value = Decimal> {
    // Up to 13 significant digits and 4 decimals: every such price survives
    // the trip through a JSON number.
    (-1_000_000_000_000_i64..1_000_000_000_000, 0_u32..=4).prop_map(|(m, s)| Decimal::new(m, s))
}

fn time() -> impl Strategy<Value = i64> {
    MIN_TIME..MAX_TIME
}

fn point() -> impl Strategy<Value = Point> {
    (time(), price()).prop_map(|(time, price)| Point { time, price })
}

fn style() -> impl Strategy<Value = Option<DrawingStyle>> {
    proptest::option::of(
        (any::<[u8; 3]>(), 1_u8..=4, 0_usize..3).prop_map(|(rgb, width, line)| DrawingStyle {
            color: Rgb::new(rgb[0], rgb[1], rgb[2]),
            line_width: LineWidth::new(width).expect("1 to 4"),
            line_style: LineStyle::ALL[line],
        }),
    )
}

fn figure() -> impl Strategy<Value = Figure> {
    let segment = || (point(), point()).prop_map(|(p1, p2)| Segment { p1, p2 });
    let triple = || (point(), point(), point()).prop_map(|(p1, p2, p3)| Triple { p1, p2, p3 });
    let note = || (point(), "[ -~]{0,12}").prop_map(|(point, label)| Note { point, label });
    prop_oneof![
        price().prop_map(Figure::HLine),
        time().prop_map(Figure::VLine),
        segment().prop_map(Figure::Trendline),
        segment().prop_map(Figure::Fib),
        segment().prop_map(Figure::Measure),
        triple().prop_map(Figure::ParallelChannel),
        triple().prop_map(Figure::LongPosition),
        proptest::collection::vec(point(), 6).prop_map(Figure::ElliottImpulse),
        proptest::collection::vec(point(), 2..8).prop_map(Figure::Brush),
        note().prop_map(Figure::Text),
        note().prop_map(Figure::Callout),
        point().prop_map(Figure::PriceLabel),
    ]
}

fn drawing() -> impl Strategy<Value = Drawing> {
    (
        "[a-z0-9]{1,8}",
        figure(),
        proptest::option::of(Just(true)),
        proptest::option::of(Just(true)),
        style(),
    )
        .prop_map(|(id, figure, hidden, locked, style)| Drawing {
            id,
            figure,
            hidden,
            locked,
            style,
        })
}

proptest! {
    #[test]
    fn drawings_round_trip_strictly(drawings in proptest::collection::vec(drawing(), 0..6)) {
        let set = DrawingSet::new(drawings);
        let text = contract::to_json(&set);
        prop_assert_eq!(drawing::parse_set(&text).expect("parse"), set);
    }

    #[test]
    fn normalise_keeps_whatever_rust_writes(drawings in proptest::collection::vec(drawing(), 0..6)) {
        let set = DrawingSet::new(drawings);
        let out = drawing::normalise(&contract::to_json(&set));
        prop_assert_eq!(out.refused, None);
        prop_assert!(out.dropped.is_empty());
        prop_assert_eq!(out.set, set);
    }

    #[test]
    fn validation_never_panics_and_orders_positions(entry in price(), up in 1_i64..10_000, down in 1_i64..10_000, t in time()) {
        let at = |price: Decimal| Point { time: t, price };
        let long = Drawing {
            id: "p".into(),
            figure: Figure::LongPosition(Triple {
                p1: at(entry),
                p2: at(entry + Decimal::from(up)),
                p3: at(entry - Decimal::from(down)),
            }),
            hidden: None,
            locked: None,
            style: None,
        };
        prop_assert_eq!(drawing::validate(&long), Ok(()));
        let mut short = long.clone();
        if let Figure::LongPosition(triple) = long.figure {
            short.figure = Figure::ShortPosition(triple);
        }
        prop_assert_eq!(drawing::validate(&short), Err(Fault::PositionOrder));
    }

    #[test]
    fn indicator_outputs_round_trip(values in proptest::collection::vec(proptest::option::of(-1e12_f64..1e12), 1..40)) {
        let n = values.len();
        let single = IndicatorOutput::Values(values.clone());
        let text = contract::to_json(&single);
        prop_assert_eq!(contract::parse::<IndicatorOutput>(&text).expect("parse"), single);
        let lines = IndicatorOutput::Lines(
            [
                (SeriesRole::Upper, SubSeries::Values(values.clone())),
                (SeriesRole::Lower, SubSeries::Values(values)),
                (SeriesRole::SqueezeOn, SubSeries::Flags(vec![true; n])),
            ]
            .into_iter()
            .collect(),
        );
        let text = contract::to_json(&lines);
        let back = contract::parse::<IndicatorOutput>(&text).expect("parse");
        prop_assert_eq!(back.validate(n), Ok(()));
        prop_assert_eq!(back, lines);
    }
}

#[test]
fn every_drawing_kind_has_a_default_style() {
    for &kind in DrawingKind::ALL {
        let style = kind.default_style();
        assert!((1..=4).contains(&style.line_width.get()), "{}", kind.code());
    }
}
