//! Measure successful surface presents while scrolling the fixture.
use std::{
    cell::Cell,
    time::{Duration, Instant},
};

use crate::gpu::{frame_info, take_metrics};

thread_local! {
    static SUCCESS: Cell<bool> = const { Cell::new(false) };
}

pub(crate) fn result() -> Result<(), &'static str> {
    if SUCCESS.get() {
        Ok(())
    } else {
        Err("GPU benchmark did not meet the required frame rate and validation checks")
    }
}

pub(crate) struct Bench {
    phase: u8,
    launch: Option<Instant>,
    start: Option<Instant>,
    samples: Vec<Instant>,
    supported: bool,
    reported: bool,
}
impl Default for Bench {
    fn default() -> Self {
        Self {
            phase: 0,
            launch: None,
            start: None,
            samples: Vec::new(),
            supported: true,
            reported: false,
        }
    }
}

pub(crate) enum Step {
    Scroll(f32),
    Toggle,
    Done,
}

impl Bench {
    pub fn step(&mut self, now: Instant, max: f32, visible: usize) -> Step {
        if self.reported {
            return Step::Done;
        }
        let launched = *self.launch.get_or_insert(now);
        if now.saturating_duration_since(launched) > Duration::from_secs(20) {
            eprintln!("GPU benchmark did not finish within the measurement deadline");
            self.reported = true;
            return Step::Done;
        }
        let Some(last) = frame_info() else {
            return Step::Scroll(max);
        };
        if last.scale < 2. || last.width < 3000 || last.height < 1600 {
            self.start = None;
            if now.saturating_duration_since(last.at) > Duration::from_secs(3) {
                eprintln!("GPU benchmark did not acquire the full HiDPI window");
                self.reported = true;
                return Step::Done;
            }
            return Step::Scroll(max);
        }
        let start = *self.start.get_or_insert(now);
        let elapsed = now.saturating_duration_since(start);
        let warm = Duration::from_millis(if self.phase == 0 { 2550 } else { 1250 });
        let end = warm + Duration::from_secs(4);
        let frames = take_metrics();
        for frame in frames {
            if frame.at >= start + warm
                && frame.at <= start + end
                && frame.blur == (self.phase == 1)
            {
                self.samples.push(frame.at);
                if frame.errors != 0 {
                    self.supported = false;
                }
            }
        }
        if elapsed < end {
            return Step::Scroll((max - 2200. * elapsed.as_secs_f32()).max(0.));
        }
        let mut intervals: Vec<f64> = self
            .samples
            .windows(2)
            .map(|w| w[1].duration_since(w[0]).as_secs_f64() * 1000.)
            .collect();
        let time = intervals.iter().sum::<f64>() / 1000.;
        let sampled_window = (end - warm).as_secs_f64();
        let fps = self.samples.len() as f64 / sampled_window;
        intervals.sort_by(f64::total_cmp);
        let p = |q: f64| {
            intervals
                .get(((intervals.len().saturating_sub(1)) as f64 * q).round() as usize)
                .copied()
                .unwrap_or_default()
        };
        println!(
            "gpu_blur={} window={}x{} scale={:.2} frames={} window_s={sampled_window:.3} first_to_last_s={time:.3} fps={fps:.2} p50_ms={:.3} p95_ms={:.3} visible_items={visible} validation_errors={}",
            self.phase == 1,
            last.width,
            last.height,
            last.scale,
            self.samples.len(),
            p(0.5),
            p(0.95),
            last.errors
        );
        self.supported &= fps >= 110. && last.scale >= 2. && last.errors == 0;
        if self.phase == 0 {
            self.phase = 1;
            self.start = None;
            self.samples.clear();
            Step::Toggle
        } else {
            SUCCESS.set(self.supported);
            self.reported = true;
            Step::Done
        }
    }
}
