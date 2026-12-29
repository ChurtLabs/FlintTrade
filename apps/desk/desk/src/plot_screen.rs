//! The options widgets' plots as their NSH screens draw them
//! ([`flinttrade_screens::tracking::plot`]): the lines or bars, scaled here
//! on the core's sums ([`flinttrade_desk_core::plot_scale`]) and every
//! tick and label worded here, with `flinttrade_view::en_in`, so the screen
//! only draws. Same spans, ticks and marks as the GPUI Kit plots
//! (`flinttrade_ui::plot`).

use flinttrade_desk_core::plot_scale::{nice_ticks, span, widen};
use flinttrade_screens::tracking::plot::{Axis, Badge, BarSet, Mark, Plot, Ring, Series, Tick};

/// How many ticks a side axis aims for.
const TICKS: usize = 5;

/// Words an axis figure.
pub type Format<'a> = &'a dyn Fn(f64) -> String;

/// A plot being put together.
pub struct PlotSpec<'a> {
    plot: Plot,
    left: Format<'a>,
    right: Option<Format<'a>>,
    min_span: f64,
}

impl<'a> PlotSpec<'a> {
    /// Lines over `slots` positions, the left axis worded by `left`.
    #[must_use]
    pub fn lines(slots: usize, lines: Vec<Series>, left: Format<'a>) -> Self {
        Self {
            plot: Plot {
                slots,
                lines,
                ..Plot::default()
            },
            left,
            right: None,
            min_span: 0.0,
        }
    }

    /// Bars in `slots`, the left axis worded by `left`.
    #[must_use]
    pub fn bars(slots: usize, bars: Vec<BarSet>, left: Format<'a>) -> Self {
        Self {
            plot: Plot {
                slots,
                bars,
                ..Plot::default()
            },
            left,
            right: None,
            min_span: 0.0,
        }
    }

    /// A right axis worded by `format`, for lines marked right.
    #[must_use]
    pub fn right(mut self, format: Format<'a>) -> Self {
        self.right = Some(format);
        self
    }

    /// Each side axis covers at least `span`.
    #[must_use]
    pub const fn min_span(mut self, span: f64) -> Self {
        self.min_span = span;
        self
    }

    /// Labels under the plot, at slot positions.
    #[must_use]
    pub fn x_labels(mut self, labels: Vec<(f64, String)>) -> Self {
        self.plot.x_labels = labels
            .into_iter()
            .map(|(at, text)| Tick { at, text })
            .collect();
        self
    }

    /// Level marks at values.
    #[must_use]
    pub fn levels(mut self, marks: Vec<Mark>) -> Self {
        self.plot.levels = marks;
        self
    }

    /// Upright marks that follow the figures.
    #[must_use]
    pub fn upright(mut self, marks: Vec<Mark>) -> Self {
        self.plot.upright = marks;
        self
    }

    /// Tags over the tops of bars.
    #[must_use]
    pub fn badges(mut self, badges: Vec<Badge>) -> Self {
        self.plot.badges = badges;
        self
    }

    /// Rings on a line.
    #[must_use]
    pub fn rings(mut self, rings: Vec<Ring>) -> Self {
        self.plot.rings = rings;
        self
    }

    /// Upright marks that move with every price.
    #[must_use]
    pub fn live(mut self, marks: Vec<Mark>) -> Self {
        self.plot.live = marks;
        self
    }

    /// The plot, its axes scaled and worded: bars always hold zero; each
    /// axis spans its lines and levels with a margin.
    #[must_use]
    pub fn finish(self) -> Plot {
        let mut plot = self.plot;
        let bars = plot.is_bars();
        let values = |right: bool| -> Vec<f64> {
            if bars {
                return plot
                    .bars
                    .iter()
                    .flat_map(|b| b.values.iter().flatten().copied())
                    .collect();
            }
            plot.lines
                .iter()
                .filter(|l| l.right == right)
                .flat_map(|l| l.values.iter().flatten().copied())
                .chain(
                    plot.levels
                        .iter()
                        .filter(|m| m.right == right)
                        .map(|m| m.at),
                )
                .collect()
        };
        let zero = bars.then_some(0.0);
        let axis = |span: Option<(f64, f64)>, format: Format<'_>| {
            span.map(|(lo, hi)| Axis {
                lo,
                hi,
                ticks: nice_ticks(lo, hi, TICKS)
                    .into_iter()
                    .map(|at| Tick {
                        at,
                        text: format(at),
                    })
                    .collect(),
            })
        };
        plot.left = axis(
            span(values(false), zero).map(|r| widen(r, self.min_span)),
            self.left,
        );
        let has_right = !bars && plot.lines.iter().any(|l| l.right);
        plot.right = match (self.right, has_right) {
            (Some(format), true) => axis(
                span(values(true), None).map(|r| widen(r, self.min_span)),
                format,
            ),
            _ => None,
        };
        plot
    }
}

/// `(slot, value)` pairs as one value per slot.
#[must_use]
pub fn per_slot(points: &[(f64, f64)], slots: usize) -> Vec<Option<f64>> {
    let mut out = vec![None; slots];
    for &(at, v) in points {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let i = at.round() as usize;
        if let Some(slot) = out.get_mut(i) {
            *slot = Some(v);
        }
    }
    out
}

/// Each value of `values`, a gap where it is not finite.
#[must_use]
pub fn finite(values: &[f64]) -> Vec<Option<f64>> {
    values.iter().map(|v| v.is_finite().then_some(*v)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use flinttrade_screens::tracking::plot::Ink;

    #[::core::prelude::v1::test]
    fn axes_are_scaled_and_worded_as_the_kit_plot_did() {
        let words = |v: f64| format!("{v:.0}");
        let plot = PlotSpec::lines(
            3,
            vec![
                Series {
                    values: vec![Some(0.0), Some(50.0), Some(100.0)],
                    ..Series::default()
                },
                Series {
                    values: vec![Some(10.0), None, Some(12.0)],
                    right: true,
                    ..Series::default()
                },
            ],
            &words,
        )
        .right(&words)
        .levels(vec![Mark {
            at: 0.0,
            ink: Ink::Dim,
            ..Mark::default()
        }])
        .finish();
        let left = plot.left.expect("a left axis");
        assert_eq!(
            (left.lo, left.hi),
            span([0.0, 50.0, 100.0, 0.0], None).unwrap()
        );
        assert_eq!(
            left.ticks
                .iter()
                .map(|t| t.text.as_str())
                .collect::<Vec<_>>(),
            ["0", "20", "40", "60", "80", "100"]
        );
        let right = plot.right.expect("a right axis");
        assert!(right.lo < 10.0 && right.hi > 12.0);
        // Bars hold zero; no right axis without a line on it.
        let bars = PlotSpec::bars(
            2,
            vec![BarSet {
                values: vec![Some(10.0), Some(40.0)],
                ..BarSet::default()
            }],
            &words,
        )
        .right(&words)
        .finish();
        assert_eq!(bars.left.expect("left").lo, 0.0);
        assert!(bars.right.is_none());
        // A flat line is widened to the least span.
        let flat = PlotSpec::lines(
            2,
            vec![Series {
                values: vec![Some(13.0), Some(13.0)],
                ..Series::default()
            }],
            &words,
        )
        .min_span(1.0)
        .finish();
        let axis = flat.left.expect("left");
        assert!(axis.hi - axis.lo >= 1.0);
    }

    #[::core::prelude::v1::test]
    fn values_fill_their_slots() {
        let slots = per_slot(&[(0.0, 10.0), (2.0, 12.0), (500.0, 1.0)], 4);
        assert_eq!(slots, vec![Some(10.0), None, Some(12.0), None]);
        assert_eq!(finite(&[1.0, f64::NAN]), vec![Some(1.0), None]);
    }
}
