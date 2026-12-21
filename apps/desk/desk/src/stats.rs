//! Frame timing for the smoothness check.
//!
//! Under `--bench` the main window draws every frame, and each draw is
//! recorded here: the time between draws, which `--bench` prints a summary
//! of before it exits, and the frame rate the charts show beside their
//! tools. The charts are NSH screens now, drawn with the rest of the
//! window, so the window's draws are what is timed.

use std::time::{Duration, Instant};

#[derive(Default)]
pub struct FrameStats {
    /// Smoothed frames per second, beside the charts' tools; nothing
    /// shows while it is zero.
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

    /// Records a draw of the whole main window, at `at`.
    pub fn record_window(&mut self, at: Instant) {
        if let Some(prev) = self.last_window {
            let gap = at.saturating_duration_since(prev);
            self.window_intervals.push(micros(gap));
            let secs = gap.as_secs_f32();
            if secs > 0.0 {
                self.fps = if self.fps == 0.0 {
                    1.0 / secs
                } else {
                    self.fps * 0.9 + 0.1 / secs
                };
            }
        }
        self.last_window = Some(at);
    }

    /// A plain-text summary of everything recorded so far.
    pub fn report(&self, seconds: f64) -> String {
        let frames = self.window_intervals.len();
        let budget = self.refresh.unwrap_or(Duration::from_micros(16_667));
        let late = self
            .window_intervals
            .iter()
            .filter(|&&us| f64::from(us) > budget.as_micros() as f64 * 1.5)
            .count();
        let mut out = String::new();
        out.push_str(&format!(
            "display refresh   {:.2} ms{}\n",
            budget.as_secs_f64() * 1e3,
            if self.refresh.is_some() {
                ""
            } else {
                " (not reported, assumed 60 Hz)"
            }
        ));
        out.push_str(&format!(
            "late frames       {late} ({:.2}%) over 1.5x the refresh period\n",
            100.0 * late as f64 / frames.max(1) as f64
        ));
        out.push_str(&format!(
            "window frames     {frames} in {seconds:.1} s ({:.1} fps)\n",
            frames as f64 / seconds.max(1e-9)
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
    fn report_counts_the_windows_frames_and_late_ones() {
        let mut stats = FrameStats::new(Some(Duration::from_millis(10)));
        let t0 = Instant::now();
        for gap in [0u64, 10, 20, 50, 60] {
            stats.record_window(t0 + Duration::from_millis(gap));
        }
        let report = stats.report(0.06);
        assert!(report.contains("window frames     4"), "{report}");
        assert!(report.contains("late frames       1"), "{report}");
    }

    #[::core::prelude::v1::test]
    fn the_frame_rate_follows_the_windows_draws() {
        let mut stats = FrameStats::new(None);
        assert_eq!(stats.fps, 0.0);
        let t0 = Instant::now();
        for gap in [0u64, 16, 33, 50] {
            stats.record_window(t0 + Duration::from_millis(gap));
        }
        assert_eq!(stats.window_intervals.len(), 3);
        assert!((50.0..70.0).contains(&stats.fps), "{}", stats.fps);
    }
}
