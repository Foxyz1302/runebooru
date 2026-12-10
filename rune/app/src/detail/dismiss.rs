//! Swipe-dismiss physics for the detail page.
//!
//! The drag follows the finger through a rubber band, a release either springs
//! the media back to rest or carries it off-screen, and only then closes the
//! post. The state is the current offset (points, positive down) and its
//! velocity; a critically damped spring supplies both animations.

use std::time::Duration;

const MAX_STEP: f32 = 0.033;
/// Travel (points) before the media starts following the finger.
const DRAG_SLOP: f32 = 8.0;
/// The rubber band asymptote, as a fraction of the viewport height.
const RUBBER_LIMIT: f32 = 0.55;
const SPRING_BACK_OMEGA: f32 = 26.0;
const SLIDE_OUT_OMEGA: f32 = 16.0;
/// Minimum speed (points/s) a released dismiss carries away with.
const SLIDE_OUT_KICK: f32 = 700.0;
const SLIDE_OUT_MARGIN: f32 = 120.0;
const REST_OFFSET: f32 = 0.5;
const REST_VELOCITY: f32 = 12.0;
const MAX_RELEASE_VELOCITY: f32 = 6000.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DismissPhase {
    #[default]
    Idle,
    Dragging,
    SpringBack,
    Out,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DismissStep {
    Idle,
    Moving,
    Close,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Dismiss {
    offset: f32,
    velocity: f32,
    phase: DismissPhase,
    target: f32,
    height: f32,
    /// Painted offset when a gesture re-grabbed a springing-back page.
    base: f32,
}

impl Dismiss {
    pub fn offset(&self) -> f32 {
        self.offset
    }

    pub fn phase(&self) -> DismissPhase {
        self.phase
    }

    pub fn is_animating(&self) -> bool {
        matches!(self.phase, DismissPhase::SpringBack | DismissPhase::Out)
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Start a gesture. `enabled` is false while zoomed or with the sheet open:
    /// the offset stays at rest and no release can dismiss. A gesture that
    /// catches a springing-back page keeps the painted offset as its base, so
    /// the media does not snap to rest under the finger.
    pub fn begin(&mut self, height: f32, enabled: bool) {
        let base = if self.phase == DismissPhase::SpringBack {
            self.offset
        } else {
            0.0
        };
        *self = Self {
            base,
            height: height.max(1.0),
            offset: if enabled { base } else { 0.0 },
            ..Self::default()
        };
        if enabled {
            self.phase = DismissPhase::Dragging;
        } else {
            self.base = 0.0;
        }
    }

    /// Follow the finger's vertical travel from the gesture start. Returns
    /// whether the painted offset changed.
    pub fn drag(&mut self, dy: f32, height: f32) -> bool {
        if self.phase != DismissPhase::Dragging {
            return false;
        }
        self.height = height.max(1.0);
        let next = self.base + rubber(dy, self.height);
        if (next - self.offset).abs() <= f32::EPSILON {
            return false;
        }
        self.offset = next;
        true
    }

    /// End the drag. Returns `true` when the caller must close immediately
    /// (Reduce Motion); otherwise the offset animates through [`Self::tick`].
    /// A dismiss always animates out before the post closes.
    pub fn release(
        &mut self,
        dismiss: bool,
        velocity_y: f32,
        height: f32,
        reduced_motion: bool,
    ) -> bool {
        if self.phase != DismissPhase::Dragging {
            return false;
        }
        self.height = height.max(1.0);
        self.velocity = if velocity_y.is_finite() {
            velocity_y.clamp(-MAX_RELEASE_VELOCITY, MAX_RELEASE_VELOCITY)
        } else {
            0.0
        };
        if dismiss {
            if reduced_motion {
                self.reset();
                return true;
            }
            let sign = if self.offset < 0.0 { -1.0 } else { 1.0 };
            let along = if self.velocity * sign > 0.0 {
                self.velocity.abs()
            } else {
                0.0
            };
            self.velocity = sign * along.max(SLIDE_OUT_KICK);
            self.target = sign * (self.height * 1.15 + SLIDE_OUT_MARGIN);
            self.phase = DismissPhase::Out;
            false
        } else {
            if reduced_motion || self.offset == 0.0 {
                self.reset();
                return false;
            }
            self.target = 0.0;
            self.phase = DismissPhase::SpringBack;
            false
        }
    }

    /// Advance a running animation.
    pub fn tick(&mut self, dt: Duration, reduced_motion: bool) -> DismissStep {
        match self.phase {
            DismissPhase::SpringBack => {
                if reduced_motion {
                    self.reset();
                    return DismissStep::Idle;
                }
                let dt = dt.as_secs_f32().clamp(0.0, MAX_STEP);
                if dt <= 0.0 {
                    return DismissStep::Moving;
                }
                self.spring(SPRING_BACK_OMEGA, dt);
                if self.offset.abs() < REST_OFFSET && self.velocity.abs() < REST_VELOCITY {
                    self.reset();
                    DismissStep::Idle
                } else {
                    DismissStep::Moving
                }
            }
            DismissPhase::Out => {
                if reduced_motion {
                    self.reset();
                    return DismissStep::Close;
                }
                // On Close the offset stays travelled (media fully out):
                // the caller's close unmounts from that frame, so the exit
                // continues seamlessly instead of snapping back to rest.
                // `close_detail` resets the state right after.
                if self.offset.abs() >= self.height {
                    return DismissStep::Close;
                }
                let dt = dt.as_secs_f32().clamp(0.0, MAX_STEP);
                if dt <= 0.0 {
                    return DismissStep::Moving;
                }
                self.spring(SLIDE_OUT_OMEGA, dt);
                if self.offset.abs() >= self.height {
                    DismissStep::Close
                } else {
                    DismissStep::Moving
                }
            }
            DismissPhase::Idle | DismissPhase::Dragging => DismissStep::Idle,
        }
    }

    fn spring(&mut self, omega: f32, dt: f32) {
        let x = self.offset - self.target;
        let decay = (-omega * dt).exp();
        let c = self.velocity + omega * x;
        self.offset = self.target + (x + c * dt) * decay;
        self.velocity = (self.velocity - omega * c * dt) * decay;
    }
}

/// Follow the finger with a rubber band past a small slop. The asymptote is a
/// fraction of the viewport, so a long drag cannot push the media entirely
/// away before the release decision.
fn rubber(dy: f32, height: f32) -> f32 {
    if !dy.is_finite() {
        return 0.0;
    }
    let over = dy.abs() - DRAG_SLOP;
    if over <= 0.0 {
        return 0.0;
    }
    let limit = (height * RUBBER_LIMIT).max(1.0);
    let resisted = over * limit / (limit + over);
    if dy < 0.0 { -resisted } else { resisted }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: Duration = Duration::from_millis(16);

    #[test]
    fn rubber_band_resists_past_the_slop() {
        assert_eq!(rubber(5.0, 800.0), 0.0);
        assert_eq!(rubber(-5.0, 800.0), 0.0);
        let offset = rubber(200.0, 800.0);
        assert!(offset > 60.0, "the drag must still move: {offset}");
        assert!(offset < 200.0, "the drag must be resisted: {offset}");
        assert!((offset + rubber(-200.0, 800.0)).abs() < 1e-6);
        assert!(rubber(10_000.0, 800.0) < 800.0 * RUBBER_LIMIT);
    }

    #[test]
    fn short_drag_springs_back_to_rest() {
        let mut dismiss = Dismiss::default();
        dismiss.begin(800.0, true);
        assert!(dismiss.drag(60.0, 800.0));
        assert!(dismiss.offset() > 0.0);
        assert!(!dismiss.release(false, 200.0, 800.0, false));
        assert_eq!(dismiss.phase(), DismissPhase::SpringBack);
        let released = dismiss.offset();
        let mut steps = 0;
        loop {
            steps += 1;
            assert!(steps < 120, "the spring did not settle");
            match dismiss.tick(FRAME, false) {
                DismissStep::Moving => assert!(dismiss.offset().abs() < released),
                DismissStep::Idle => break,
                DismissStep::Close => panic!("a short drag must not close"),
            }
        }
        assert_eq!(dismiss.offset(), 0.0);
        assert_eq!(dismiss.phase(), DismissPhase::Idle);
    }

    #[test]
    fn long_drag_slides_out_before_closing() {
        let mut dismiss = Dismiss::default();
        dismiss.begin(800.0, true);
        assert!(dismiss.drag(200.0, 800.0));
        assert!(!dismiss.release(true, 1400.0, 800.0, false));
        assert_eq!(dismiss.phase(), DismissPhase::Out);
        assert_eq!(
            dismiss.tick(FRAME, false),
            DismissStep::Moving,
            "the first tick after the drop must paint a moving frame"
        );
        let mut steps = 0;
        loop {
            steps += 1;
            assert!(steps < 60, "the slide-out did not finish");
            match dismiss.tick(FRAME, false) {
                DismissStep::Moving => {}
                DismissStep::Close => break,
                DismissStep::Idle => panic!("the slide-out ended without closing"),
            }
        }
        assert!(steps > 1, "the close waits for the slide-out to travel");
        assert!(
            dismiss.offset().abs() >= 800.0,
            "the offset stays travelled at Close so the exit continues \
             off-screen instead of snapping back: {}",
            dismiss.offset()
        );
    }

    #[test]
    fn a_dismiss_flicking_up_leaves_through_the_top() {
        let mut dismiss = Dismiss::default();
        dismiss.begin(800.0, true);
        assert!(dismiss.drag(-180.0, 800.0));
        assert!(!dismiss.release(true, -1100.0, 800.0, false));
        let mut negative = false;
        let mut steps = 0;
        loop {
            steps += 1;
            assert!(steps < 60);
            negative |= dismiss.offset() < 0.0;
            match dismiss.tick(FRAME, false) {
                DismissStep::Moving => {}
                DismissStep::Close => break,
                DismissStep::Idle => panic!("must close"),
            }
        }
        assert!(negative, "the upward release animates upward");
    }

    #[test]
    fn reduce_motion_closes_without_animating() {
        let mut dismiss = Dismiss::default();
        dismiss.begin(800.0, true);
        dismiss.drag(200.0, 800.0);
        assert!(dismiss.release(true, 0.0, 800.0, true));
        assert_eq!(dismiss.phase(), DismissPhase::Idle);
        assert!(!dismiss.is_animating());
    }

    #[test]
    fn a_new_drag_keeps_a_springing_offset() {
        let mut dismiss = Dismiss::default();
        dismiss.begin(800.0, true);
        assert!(dismiss.drag(140.0, 800.0));
        assert!(!dismiss.release(false, 100.0, 800.0, false));
        assert_eq!(dismiss.tick(FRAME, false), DismissStep::Moving);
        let held = dismiss.offset();
        assert!(held > 0.0);
        dismiss.begin(800.0, true);
        assert!(
            (dismiss.offset() - held).abs() < 1e-6,
            "re-grabbing a springing page keeps its offset: {} -> {}",
            held,
            dismiss.offset()
        );
        assert!(!dismiss.drag(0.0, 800.0));
    }

    #[test]
    fn a_disabled_begin_never_moves() {
        let mut dismiss = Dismiss::default();
        dismiss.begin(800.0, false);
        assert!(!dismiss.drag(200.0, 800.0));
        assert_eq!(dismiss.offset(), 0.0);
        assert!(!dismiss.release(true, 2000.0, 800.0, false));
    }
}
