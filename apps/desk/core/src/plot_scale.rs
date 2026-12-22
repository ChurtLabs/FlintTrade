//! The scaling of the options widgets' small plots, with no UI: round
//! ticks for an axis, a padded span of the values, a span widened to a
//! least size, and where a slot sits across the plot. The GPUI Kit plots
//! (`flinttrade_ui::plot`, the journal window's) and the NSH screens' plots
//! are both drawn on it, so an axis reads the same in either.

/// Round steps for an axis from `lo` to `hi`, at most about `count` of
/// them, all inside the range.
#[must_use]
pub fn nice_ticks(lo: f64, hi: f64, count: usize) -> Vec<f64> {
    if !(lo.is_finite() && hi.is_finite()) || hi <= lo || count == 0 {
        return Vec::new();
    }
    #[allow(clippy::cast_precision_loss)]
    let step = nice_step((hi - lo) / count as f64);
    let first = (lo / step).ceil();
    let last = (hi / step).floor();
    let mut out = Vec::new();
    let mut i = first;
    while i <= last + 1e-9 && out.len() <= count * 2 + 2 {
        // Snap to the step so 0.30000000000000004 reads as 0.3.
        let v = i * step;
        out.push(if v.abs() < step * 1e-9 { 0.0 } else { v });
        i += 1.0;
    }
    out
}

/// A round step near `raw`: 1, 2 or 5 times a power of ten.
#[must_use]
pub fn nice_step(raw: f64) -> f64 {
    let pow = 10f64.powf(raw.max(1e-12).log10().floor());
    let f = raw / pow;
    pow * if f < 1.5 {
        1.0
    } else if f < 3.5 {
        2.0
    } else if f < 7.5 {
        5.0
    } else {
        10.0
    }
}

/// The lowest and highest of `values` with a margin, widened to hold
/// `with` (such as zero for bars). `None` with nothing to show.
#[must_use]
pub fn span(values: impl IntoIterator<Item = f64>, with: Option<f64>) -> Option<(f64, f64)> {
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    for v in values.into_iter().chain(with).filter(|v| v.is_finite()) {
        lo = lo.min(v);
        hi = hi.max(v);
    }
    if !lo.is_finite() {
        return None;
    }
    if (hi - lo).abs() < f64::EPSILON {
        let pad = if hi == 0.0 { 1.0 } else { hi.abs() * 0.01 };
        return Some((lo - pad, hi + pad));
    }
    let pad = (hi - lo) * 0.06;
    let lo = if with == Some(lo) { lo } else { lo - pad };
    let hi = if with == Some(hi) { hi } else { hi + pad };
    Some((lo, hi))
}

/// `range` widened about its middle to at least `least`.
#[must_use]
pub fn widen(range: (f64, f64), least: f64) -> (f64, f64) {
    let (lo, hi) = range;
    if hi - lo >= least {
        return range;
    }
    let mid = (lo + hi) / 2.0;
    (mid - least / 2.0, mid + least / 2.0)
}

/// The x of slot position `at` in a plot `width` wide: lines put the first
/// and last slot on the edges, bars put each slot's middle.
#[must_use]
pub fn slot_x(at: f64, slots: usize, width: f32, lines: bool) -> f32 {
    #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
    {
        let n = slots.max(1) as f64;
        let w = f64::from(width);
        let x = if lines {
            if slots <= 1 {
                w / 2.0
            } else {
                at * w / (n - 1.0)
            }
        } else {
            (at + 0.5) * w / n
        };
        x as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn ticks_are_round_and_inside() {
        assert_eq!(
            nice_ticks(0.0, 10.0, 5),
            vec![0.0, 2.0, 4.0, 6.0, 8.0, 10.0]
        );
        assert_eq!(nice_ticks(-3.2, 4.9, 4), vec![-2.0, 0.0, 2.0, 4.0]);
        assert_eq!(
            nice_ticks(23_910.0, 24_260.0, 5),
            vec![
                23_950.0, 24_000.0, 24_050.0, 24_100.0, 24_150.0, 24_200.0, 24_250.0
            ]
        );
        let small = nice_ticks(0.11, 0.39, 3);
        assert_eq!(small.len(), 2);
        assert!((small[0] - 0.2).abs() < 1e-12 && (small[1] - 0.3).abs() < 1e-12);
        // Nothing to step over gives nothing.
        assert!(nice_ticks(1.0, 1.0, 5).is_empty());
        assert!(nice_ticks(f64::NAN, 1.0, 5).is_empty());
        assert!(nice_ticks(0.0, 1.0, 0).is_empty());
    }

    #[::core::prelude::v1::test]
    fn spans_pad_but_keep_zero_on_the_edge() {
        // Bars keep zero as the floor, with room above.
        let (lo, hi) = span([10.0, 40.0], Some(0.0)).expect("span");
        assert_eq!(lo, 0.0);
        assert!((hi - 42.4).abs() < 1e-9);
        // Lines pad both ends.
        let (lo, hi) = span([100.0, 200.0], None).expect("span");
        assert!((lo - 94.0).abs() < 1e-9 && (hi - 206.0).abs() < 1e-9);
        // A flat line still gets a height; gaps are skipped.
        let (lo, hi) = span([50.0, f64::NAN, 50.0], None).expect("span");
        assert!(lo < 50.0 && hi > 50.0);
        assert_eq!(span([0.0], None), Some((-1.0, 1.0)));
        assert_eq!(span(std::iter::empty(), None), None);
    }

    #[::core::prelude::v1::test]
    fn a_flat_range_is_widened_about_its_middle() {
        assert_eq!(widen((12.9, 13.1), 1.0), (12.5, 13.5));
        assert_eq!(widen((10.0, 20.0), 1.0), (10.0, 20.0));
        assert_eq!(widen((10.0, 20.0), 0.0), (10.0, 20.0));
    }

    #[::core::prelude::v1::test]
    fn slots_map_to_x() {
        // Lines run edge to edge.
        assert_eq!(slot_x(0.0, 5, 400.0, true), 0.0);
        assert_eq!(slot_x(4.0, 5, 400.0, true), 400.0);
        assert_eq!(slot_x(2.5, 6, 500.0, true), 250.0);
        // Bars sit in the middle of their slot.
        assert_eq!(slot_x(0.0, 4, 400.0, false), 50.0);
        assert_eq!(slot_x(3.0, 4, 400.0, false), 350.0);
        assert_eq!(slot_x(0.0, 1, 100.0, true), 50.0);
    }
}
