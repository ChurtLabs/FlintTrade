//! Frame timing for the smoothness check.
//!
//! The chart records the time between its paints and how long each paint
//! took. `--bench` prints a summary of both and exits.

use std::time::{Duration, Instant};

#[derive(Default)]
pub struct FrameStats {
    last_paint: Option<Instant>,
    /// Time between consecutive paints, in microseconds.
    pub intervals: Vec<u32>,
    /// Time spent painting the chart, in microseconds.
    pub paint_costs: Vec<u32>,
    /// Smoothed frames per second for the overlay.
    pub fps: f32,
    /// The display's refresh period, when the platform reports it.
    pub refresh: Option<Duration>,
}

impl FrameStats {
    pub fn new(refresh: Option<Duration>) -> Self {
        Self {
            refresh,
            ..Default::default()
        }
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
    }
}
