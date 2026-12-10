//! Short-window gesture velocity for the pager and the zoom pan.
//!
//! A last-delta estimate made a finger that decelerated in its final frame look
//! slow or reversed even after a fast flick. Average the last ~100 ms on both
//! axes instead; lifting after a pause still reads as zero, and samples that
//! share a timestamp keep the newest position rather than dividing by a fake
//! millisecond.

use std::collections::VecDeque;

const WINDOW_SECS: f64 = 0.1;
const MAX_SAMPLES: usize = 16;
const SAME_TIME_SECS: f64 = 1e-6;
const MIN_SPAN_SECS: f64 = 1e-4;

#[derive(Clone, Copy)]
struct Sample {
    x: f32,
    y: f32,
    time: f64,
}

#[derive(Default)]
pub(crate) struct VelocityTracker {
    samples: VecDeque<Sample>,
}

impl VelocityTracker {
    pub(crate) fn reset(&mut self) {
        self.samples.clear();
    }

    pub(crate) fn push(&mut self, x: f32, y: f32, time: f64) {
        if !x.is_finite() || !y.is_finite() || !time.is_finite() {
            return;
        }
        if let Some(back) = self.samples.back_mut() {
            let elapsed = time - back.time;
            if elapsed <= SAME_TIME_SECS {
                if elapsed >= -SAME_TIME_SECS {
                    back.x = x;
                    back.y = y;
                }
                return;
            }
        }
        self.samples.push_back(Sample { x, y, time });
        while self.samples.len() > 2 {
            let Some(front) = self.samples.front() else {
                break;
            };
            if time - front.time <= WINDOW_SECS {
                break;
            }
            self.samples.pop_front();
        }
        while self.samples.len() > MAX_SAMPLES {
            self.samples.pop_front();
        }
    }

    /// px/s over the retained window; positive is right/down.
    pub(crate) fn velocity(&self) -> [f32; 2] {
        let (Some(front), Some(back)) = (self.samples.front(), self.samples.back()) else {
            return [0.0; 2];
        };
        let dt = back.time - front.time;
        if dt < MIN_SPAN_SECS {
            return [0.0; 2];
        }
        [
            ((back.x - front.x) / dt as f32).clamp(-8000.0, 8000.0),
            ((back.y - front.y) / dt as f32).clamp(-8000.0, 8000.0),
        ]
    }

    /// px/s along x; positive is right.
    pub(crate) fn velocity_x(&self) -> f32 {
        self.velocity()[0]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) {
        assert!((a - b).abs() < 1.0, "expected {b}, got {a}");
    }

    #[test]
    fn averages_the_recent_window() {
        let mut tracker = VelocityTracker::default();
        tracker.push(0.0, 0.0, 0.0);
        tracker.push(50.0, 0.0, 0.05);
        tracker.push(100.0, 0.0, 0.1);
        close(tracker.velocity_x(), 1000.0);
    }

    #[test]
    fn tracks_both_axes() {
        let mut tracker = VelocityTracker::default();
        tracker.push(0.0, 0.0, 0.0);
        tracker.push(50.0, -25.0, 0.05);
        tracker.push(100.0, -50.0, 0.1);
        let [vx, vy] = tracker.velocity();
        close(vx, 1000.0);
        close(vy, -500.0);
    }

    #[test]
    fn a_pause_before_lifting_reads_as_zero() {
        let mut tracker = VelocityTracker::default();
        tracker.push(0.0, 0.0, 0.0);
        tracker.push(400.0, 200.0, 0.05);
        tracker.push(400.0, 200.0, 0.6);
        let [vx, vy] = tracker.velocity();
        assert!(vx.abs() < 5.0, "x read {vx}");
        assert!(vy.abs() < 5.0, "y read {vy}");
    }

    #[test]
    fn a_decelerating_drag_keeps_its_dominant_velocity() {
        let mut tracker = VelocityTracker::default();
        tracker.push(0.0, 0.0, 0.0);
        tracker.push(120.0, 60.0, 0.02);
        tracker.push(210.0, 105.0, 0.04);
        tracker.push(270.0, 135.0, 0.06);
        tracker.push(300.0, 150.0, 0.08);
        tracker.push(310.0, 155.0, 0.09);
        tracker.push(312.0, 156.0, 0.1);
        let [vx, vy] = tracker.velocity();
        close(vx, 3120.0);
        close(vy, 1560.0);
        assert!(vx > 0.0 && vy > 0.0);
    }

    #[test]
    fn a_final_backwards_jitter_does_not_reverse_the_coast() {
        let mut tracker = VelocityTracker::default();
        tracker.push(0.0, 0.0, 0.0);
        tracker.push(120.0, 60.0, 0.02);
        tracker.push(210.0, 105.0, 0.04);
        tracker.push(270.0, 135.0, 0.06);
        tracker.push(290.0, 145.0, 0.08);
        tracker.push(289.0, 144.0, 0.09);
        tracker.push(288.0, 144.0, 0.1);
        let [vx, vy] = tracker.velocity();
        assert!(vx > 0.0, "a one-pixel pullback reversed x to {vx}");
        assert!(vy > 0.0, "a one-pixel pullback reversed y to {vy}");
    }

    #[test]
    fn repeated_timestamps_do_not_explode_the_velocity() {
        let mut tracker = VelocityTracker::default();
        tracker.push(0.0, 0.0, 1.0);
        tracker.push(500.0, 300.0, 1.0);
        tracker.push(1000.0, 600.0, 1.0);
        assert_eq!(tracker.velocity(), [0.0, 0.0]);

        tracker.push(1000.0, 600.0, 1.016);
        let [vx, vy] = tracker.velocity();
        assert!(vx.abs() < 8000.0 && vy.abs() < 8000.0);
    }

    #[test]
    fn reset_clears_both_axes() {
        let mut tracker = VelocityTracker::default();
        tracker.push(0.0, 0.0, 0.0);
        tracker.push(100.0, 50.0, 0.1);
        tracker.reset();
        assert_eq!(tracker.velocity(), [0.0, 0.0]);
    }
}
