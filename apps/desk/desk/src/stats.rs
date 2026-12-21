//! Frame timing for the smoothness check.
//!
//! One chart records the time between its paints and how long each paint
//! took. `--bench` prints a summary of both and exits. With several charts
//! open (a chart widget and the scalper's three, say), the first to paint
//! is measured; another takes over only when that one has not painted for
//! [`HANDOVER`], as when it was closed.

use std::time::{Duration, Instant};

/// How long the measured chart may go without painting before another
/// chart is measured instead.
pub const HANDOVER: Duration = Duration::from_secs(1);

#[derive(Default)]
pub struct FrameStats {
    last_paint: Option<Instant>,
    /// The chart being measured.
    measured: Option<u64>,
    /// Time between consecutive paints, in microseconds.
    pub intervals: Vec<u32>,
    /// Time spent painting the chart, in microseconds.
    pub paint_costs: Vec<u32>,
    /// Smoothed frames per second for the overlay.
    pub fps: f32,
    /// The display's refresh period, when the platform reports it.
    pub refresh: Option<Duration>,
    /// When the main window last drew, under `--bench`.
    last_window: Option<Instant>,
    /// Time between the main window's draws under `--bench`, in
    /// microseconds: the whole window, frame, bars, dock and widgets.
    pub window_intervals: Vec<u32>,
}

impl FrameStats {
    pub fn new(refresh: Option<Duration>) -> Self {
        Self {
            refresh,
            ..Default::default()
        }
    }

    /// Records a paint by the chart `chart`, if it is the one measured.
    pub fn record_from(&mut self, chart: u64, started: Instant, finished: Instant) {
        let other = self.measured.is_some_and(|m| m != chart);
        let recent = self
            .last_paint
            .is_some_and(|last| started.saturating_duration_since(last) < HANDOVER);
        if other && recent {
            return;
        }
        if other {
            // A new chart: the gap since the old one's last paint is not a frame.
            self.last_paint = None;
        }
        self.measured = Some(chart);
        self.record(started, finished);
    }

    pub fn record(&mut self, started: Instant, finished: Instant) {
        if let Some(prev) = self.last_paint {
            let gap = started.saturating_duration_since(prev);
            self.intervals.push(micros(gap));
            let secs = gap.as_secs_f32();
            if secs > 0.0 {
                self.fps = if self.fps == 0.0 {
                    1.0 / secs
                } else {
                    self.fps * 0.9 + 0.1 / secs
                };
            }
        }
        self.last_paint = Some(started);
        self.paint_costs
            .push(micros(finished.saturating_duration_since(started)));
    }

    /// Records a draw of the whole main window, at `at`.
    pub fn record_window(&mut self, at: Instant) {
        if let Some(prev) = self.last_window {
            self.window_intervals
                .push(micros(at.saturating_duration_since(prev)));
        }
        self.last_window = Some(at);
    }

    /// A plain-text summary of everything recorded so far.
    pub fn report(&self, seconds: f64) -> String {
        let frames = self.intervals.len();
        let budget = self.refresh.unwrap_or(Duration::from_micros(16_667));
        let late = self
            .intervals
            .iter()
            .filter(|&&us| f64::from(us) > budget.as_micros() as f64 * 1.5)
            .count();
        let mut out = String::new();
        out.push_str(&format!(
            "frames            {frames} in {seconds:.1} s ({:.1} fps)\n",
            frames as f64 / seconds.max(1e-9)
        ));
        out.push_str(&format!(
            "display refresh   {:.2} ms{}\n",
            budget.as_secs_f64() * 1e3,
            if self.refresh.is_some() {
                ""
            } else {
                " (not reported, assumed 60 Hz)"
            }
        ));
        out.push_str(&format!("frame interval    {}\n", summary(&self.intervals)));
        out.push_str(&format!(
            "chart paint cost  {}\n",
            summary(&self.paint_costs)
        ));
        out.push_str(&format!(
            "late frames       {late} ({:.2}%) over 1.5x the refresh period\n",
            100.0 * late as f64 / frames.max(1) as f64
        ));
        out.push_str(&format!(
            "window frames     {} in {seconds:.1} s ({:.1} fps)\n",
            self.window_intervals.len(),
            self.window_intervals.len() as f64 / seconds.max(1e-9)
        ));
        out.push_str(&format!(
            "window interval   {}\n",
            summary(&self.window_intervals)
        ));
        out
    }
}

fn micros(d: Duration) -> u32 {
    u32::try_from(d.as_micros()).unwrap_or(u32::MAX)
}

fn summary(samples: &[u32]) -> String {
    if samples.is_empty() {
        return "no samples".into();
    }
    let mut s = samples.to_vec();
    s.sort_unstable();
    let pick = |q: f64| f64::from(s[((s.len() - 1) as f64 * q).round() as usize]) / 1e3;
    format!(
        "p50 {:.2} ms  p95 {:.2} ms  p99 {:.2} ms  max {:.2} ms",
        pick(0.50),
        pick(0.95),
        pick(0.99),
        f64::from(*s.last().unwrap_or(&0)) / 1e3
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn report_counts_late_frames() {
        let mut stats = FrameStats::new(Some(Duration::from_millis(10)));
        let t0 = Instant::now();
        for gap in [0u64, 10, 20, 50, 60] {
            let at = t0 + Duration::from_millis(gap);
            stats.record(at, at + Duration::from_millis(1));
        }
        let report = stats.report(0.06);
        assert!(report.contains("frames            4"), "{report}");
        assert!(report.contains("late frames       1"), "{report}");
        assert!(report.contains("window frames     0"), "{report}");
    }

    #[::core::prelude::v1::test]
    fn window_draws_are_counted_apart_from_the_chart() {
        let mut stats = FrameStats::new(None);
        let t0 = Instant::now();
        for gap in [0u64, 16, 33, 50] {
            stats.record_window(t0 + Duration::from_millis(gap));
        }
        assert_eq!(stats.window_intervals.len(), 3);
        assert!(stats.intervals.is_empty());
        let report = stats.report(0.05);
        assert!(report.contains("window frames     3"), "{report}");
    }

    #[::core::prelude::v1::test]
    fn one_chart_is_measured_at_a_time() {
        let mut stats = FrameStats::new(None);
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        stats.record_from(1, at(0), at(1));
        stats.record_from(2, at(5), at(6));
        stats.record_from(1, at(16), at(17));
        stats.record_from(2, at(21), at(22));
        assert_eq!(stats.intervals, vec![16_000]);
        assert_eq!(stats.paint_costs.len(), 2);
        // Chart 1 stops painting: chart 2 takes over after the hand-over.
        stats.record_from(2, at(1_100), at(1_101));
        stats.record_from(2, at(1_116), at(1_117));
        assert_eq!(stats.intervals, vec![16_000, 16_000]);
        stats.record_from(1, at(1_120), at(1_121));
        assert_eq!(stats.intervals.len(), 2);
    }
}
