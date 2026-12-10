//! Continuous-coordinate horizontal pager modelled on Flutter's `PageView` /
//! `PageScrollPhysics`.
//!
//! Ported from `crates/leaf-widgets/src/pager.rs`. The single source of truth is
//! [`Pager::page`], a continuous coordinate in `0..=count-1` measured in pages. A
//! drag applies the finger offset from the gesture start to it, the release
//! selects one integer target from the current coordinate plus release velocity,
//! and an interruptible spring settles there. No offset/target pair is ever
//! stored.

use std::time::Duration;

const AXIS_SLOP: f32 = 4.0;
const VERTICAL_RATIO: f32 = 1.9;
const MAX_STEP: f32 = 0.033;
const SETTLE_POS_EPS: f32 = 1e-3;
const SETTLE_VEL_EPS: f32 = 0.01;

const SPRING_STIFFNESS: f32 = 100.0;
const SPRING_DAMPING: f32 = 15.556_35;
const SPRING_MASS: f32 = 0.5;
const CRITICAL_DAMPING_TOLERANCE: f32 = 1e-4;

/// A logical-pixel point shared by the pager and zoom modules.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

impl Point {
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PagerPhase {
    Idle,
    Dragging,
    Settling,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragAxis {
    Undecided,
    Horizontal,
    Vertical,
}

/// One rendered page slot: which item, and its left edge in page-width
/// fractions (`-1.0..=count`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slot {
    pub index: usize,
    pub left: f32,
}

/// The pager's entire retained state. The app owns one inside its detail view
/// and feeds it pointer samples; it never allocates per frame.
pub struct Pager {
    count: usize,
    width: f32,
    scale_factor: f32,
    page: f32,
    phase: PagerPhase,
    start: Point,
    start_page: f32,
    axis: DragAxis,
    target: f32,
    velocity: f32,
}

impl Default for Pager {
    fn default() -> Self {
        Self::new()
    }
}

impl Pager {
    pub fn new() -> Self {
        Self {
            count: 0,
            width: 0.0,
            scale_factor: 1.0,
            page: 0.0,
            phase: PagerPhase::Idle,
            start: Point::new(0.0, 0.0),
            start_page: 0.0,
            axis: DragAxis::Undecided,
            target: 0.0,
            velocity: 0.0,
        }
    }

    pub fn count(&self) -> usize {
        self.count
    }

    pub fn page(&self) -> f32 {
        self.page
    }

    pub fn current(&self) -> usize {
        self.page.round().max(0.0) as usize
    }

    /// The page the current settle is heading to.
    pub fn target_page(&self) -> f32 {
        self.target
    }

    pub fn phase(&self) -> PagerPhase {
        self.phase
    }

    /// The axis the current drag locked to. `Undecided` before the slop is
    /// crossed, and `Horizontal` for any gesture that can move the page.
    pub fn axis(&self) -> DragAxis {
        self.axis
    }

    pub fn is_animating(&self) -> bool {
        self.phase == PagerPhase::Settling
    }

    /// Window scale factor. Flutter's release tolerance is
    /// `1 / (0.050 * devicePixelRatio)` logical px/s.
    pub fn set_scale_factor(&mut self, scale: f32) {
        self.scale_factor = if scale.is_finite() {
            scale.max(0.1)
        } else {
            1.0
        };
    }

    pub fn scale_factor(&self) -> f32 {
        self.scale_factor
    }

    fn max_page(&self) -> f32 {
        if self.count == 0 {
            0.0
        } else {
            (self.count - 1) as f32
        }
    }

    fn clamp_page(&self, page: f32) -> f32 {
        if page.is_finite() {
            page.clamp(0.0, self.max_page())
        } else {
            self.page
        }
    }

    pub fn set_count(&mut self, count: usize) {
        self.count = count;
        self.page = self.clamp_page(self.page);
        self.target = self.clamp_page(self.target);
        if count <= 1 {
            self.phase = PagerPhase::Idle;
            self.velocity = 0.0;
            self.target = self.page;
        }
    }

    pub fn set_width(&mut self, width: f32) {
        self.width = if width.is_finite() {
            width.max(0.0)
        } else {
            0.0
        };
        // The pointer coordinate space changed: drop the gesture and settle but
        // keep the fractional page (Flutter preserves the page on resize).
        self.phase = PagerPhase::Idle;
        self.axis = DragAxis::Undecided;
        self.velocity = 0.0;
        self.target = self.page;
    }

    /// Stop any in-flight settle and keep the current fractional position.
    pub fn cancel_momentum(&mut self) {
        self.phase = PagerPhase::Idle;
        self.velocity = 0.0;
        self.target = self.page;
        self.axis = DragAxis::Undecided;
    }

    /// Begin (or take over) a gesture. A running settle is dropped at the
    /// currently painted fractional page: nothing needs grabbing because `page`
    /// already is what is on screen.
    pub fn begin_drag(&mut self, pos: Point) {
        self.phase = PagerPhase::Dragging;
        self.start = pos;
        self.start_page = self.page;
        self.axis = DragAxis::Undecided;
        self.velocity = 0.0;
        self.target = self.page;
    }

    /// Apply a move sample; returns true when the page coordinate changed.
    pub fn drag(&mut self, pos: Point) -> bool {
        if self.phase != PagerPhase::Dragging {
            return false;
        }
        let dx = pos.x - self.start.x;
        let dy = pos.y - self.start.y;
        if self.axis == DragAxis::Undecided {
            if dx.abs() <= AXIS_SLOP && dy.abs() <= AXIS_SLOP {
                return false;
            }
            self.axis = if dy.abs() > VERTICAL_RATIO * dx.abs() {
                DragAxis::Vertical
            } else {
                DragAxis::Horizontal
            };
        }
        if self.axis != DragAxis::Horizontal || self.width <= 0.0 {
            return false;
        }
        // Flutter: pixels -= primaryDelta, anchored at the gesture start so a
        // clamped end cannot accumulate debt against a reversal.
        let next = self.clamp_page(self.start_page - dx / self.width);
        if (next - self.page).abs() > f32::EPSILON {
            self.page = next;
            true
        } else {
            false
        }
    }

    /// Apply a move sample once the gesture is known to belong to the pager:
    /// skip the slop/axis decision and treat it as horizontal. The detail input
    /// uses this after a zoom pan hands the gesture over.
    pub fn pan(&mut self, pos: Point) -> bool {
        if self.phase != PagerPhase::Dragging {
            return false;
        }
        self.axis = DragAxis::Horizontal;
        self.drag(pos)
    }

    /// Finger lifted. `velocity_x` is px/s (positive = finger moving right).
    /// Returns true when a settle animation starts.
    pub fn end_drag(&mut self, velocity_x: f32, reduced_motion: bool) -> bool {
        if self.phase != PagerPhase::Dragging {
            return false;
        }
        if self.count == 0 {
            self.page = 0.0;
            self.phase = PagerPhase::Idle;
            self.velocity = 0.0;
            return false;
        }
        let max = self.max_page();
        let v_scroll = -velocity_x;
        let tol = 1.0 / (0.05 * self.scale_factor);
        let (target, v_pages);
        if self.axis == DragAxis::Vertical {
            // A vertical gesture never moved the page; snap back without
            // carrying horizontal velocity.
            target = self.page.round().clamp(0.0, max);
            v_pages = 0.0;
        } else if (self.page <= 0.0 && v_scroll <= 0.0) || (self.page >= max && v_scroll >= 0.0) {
            // ClampingScrollPhysics: outward motion at an end does nothing at
            // all, not even a snap back.
            target = self.page;
            v_pages = 0.0;
        } else {
            // `_getTargetPixels`: nudge by half a page in the release
            // direction, then round (Rust rounds half away from zero, like
            // Dart). At most one page per release.
            let mut p = self.page;
            if v_scroll < -tol {
                p -= 0.5;
            } else if v_scroll > tol {
                p += 0.5;
            }
            target = p.round().clamp(0.0, max);
            v_pages = if self.width > 0.0 {
                v_scroll / self.width
            } else {
                0.0
            };
        }
        self.begin_settle(target, v_pages, reduced_motion)
    }

    /// Gesture cancelled: return to where the drag began (the slider-cancel
    /// analogue), not to whichever page rounding would pick.
    pub fn cancel(&mut self, reduced_motion: bool) -> bool {
        if self.phase != PagerPhase::Dragging {
            return false;
        }
        if self.count == 0 {
            self.page = 0.0;
            self.phase = PagerPhase::Idle;
            self.velocity = 0.0;
            return false;
        }
        self.axis = DragAxis::Undecided;
        let target = self.clamp_page(self.start_page);
        self.begin_settle(target, 0.0, reduced_motion)
    }

    /// Advance any settle animation. Returns true while it still runs.
    pub fn tick(&mut self, dt: Duration, reduced_motion: bool) -> bool {
        if self.phase != PagerPhase::Settling {
            return false;
        }
        if reduced_motion {
            self.page = self.target;
            self.velocity = 0.0;
            self.phase = PagerPhase::Idle;
            return false;
        }
        let dt = dt.as_secs_f32().clamp(0.0, MAX_STEP);
        if dt <= 0.0 {
            return true;
        }
        let next = spring_step(
            SpringState {
                position: self.page,
                velocity: self.velocity,
            },
            self.target,
            dt,
        );
        self.page = self.clamp_page(next.position);
        self.velocity = next.velocity;
        if (self.page - self.target).abs() < SETTLE_POS_EPS && self.velocity.abs() < SETTLE_VEL_EPS
        {
            self.page = self.target;
            self.velocity = 0.0;
            self.phase = PagerPhase::Idle;
            false
        } else {
            true
        }
    }

    /// Animate to `page` with the settle spring (chevron/keyboard steps):
    /// the background blend follows the fractional page 1:1 instead of
    /// switching instantly at the jump.
    pub fn animate_to(&mut self, page: f32, reduced_motion: bool) -> bool {
        self.axis = DragAxis::Undecided;
        self.begin_settle(page, 0.0, reduced_motion)
    }

    pub fn jump_to(&mut self, page: f32) {
        self.page = self.clamp_page(page);
        self.target = self.page;
        self.velocity = 0.0;
        self.phase = PagerPhase::Idle;
        self.axis = DragAxis::Undecided;
    }

    /// The slots to render: `floor(page) - 1 ..= floor(page) + 2`, clamped to
    /// valid indices. `left` is in page-width fractions (`index - page`).
    pub fn slots(&self) -> impl Iterator<Item = Slot> + '_ {
        let page = self.page;
        let count = self.count as isize;
        let anchor = page.floor() as isize;
        ((anchor - 1)..=(anchor + 2)).filter_map(move |index| {
            (index >= 0 && index < count).then(|| Slot {
                index: index as usize,
                left: index as f32 - page,
            })
        })
    }

    fn begin_settle(&mut self, target: f32, velocity: f32, reduced_motion: bool) -> bool {
        let target = self.clamp_page(target);
        self.target = target;
        self.velocity = if velocity.is_finite() { velocity } else { 0.0 };
        if (target - self.page).abs() < SETTLE_POS_EPS || reduced_motion {
            self.page = target;
            self.velocity = 0.0;
            self.phase = PagerPhase::Idle;
            return false;
        }
        self.phase = PagerPhase::Settling;
        true
    }
}

/// Flutter's default scroll spring: mass 0.5, stiffness 100, damping ratio 1.1
/// (damping = 2 * 1.1 * sqrt(100 * 0.5) = 15.556). This is the closed-form
/// propagator used by the GPUI source, not a numerical integrator.
#[derive(Clone, Copy)]
struct SpringState {
    position: f32,
    velocity: f32,
}

fn spring_step(state: SpringState, target: f32, delta_time: f32) -> SpringState {
    let natural_frequency = (SPRING_STIFFNESS / SPRING_MASS).sqrt();
    let damping_ratio = SPRING_DAMPING / (2.0 * (SPRING_STIFFNESS * SPRING_MASS).sqrt());
    let propagator = spring_propagator(natural_frequency, damping_ratio, delta_time);
    let displacement = state.position - target;

    SpringState {
        position: target + propagator[0][0] * displacement + propagator[0][1] * state.velocity,
        velocity: propagator[1][0] * displacement + propagator[1][1] * state.velocity,
    }
}

fn spring_propagator(natural_frequency: f32, damping_ratio: f32, delta_time: f32) -> [[f32; 2]; 2] {
    if damping_ratio < 1.0 - CRITICAL_DAMPING_TOLERANCE {
        let decay = damping_ratio * natural_frequency;
        let damped_frequency = natural_frequency * (1.0 - damping_ratio * damping_ratio).sqrt();
        let exponential = (-decay * delta_time).exp();
        let (sine, cosine) = (damped_frequency * delta_time).sin_cos();
        let sine_over_frequency = sine / damped_frequency;

        [
            [
                exponential * (cosine + decay * sine_over_frequency),
                exponential * sine_over_frequency,
            ],
            [
                -exponential * natural_frequency * natural_frequency * sine_over_frequency,
                exponential * (cosine - decay * sine_over_frequency),
            ],
        ]
    } else if damping_ratio > 1.0 + CRITICAL_DAMPING_TOLERANCE {
        let root = (damping_ratio * damping_ratio - 1.0).sqrt();
        let root_sum = damping_ratio + root;
        let slow_root = -natural_frequency / root_sum;
        let fast_root = -natural_frequency * root_sum;
        let denominator = slow_root - fast_root;
        let slow_exponential = (slow_root * delta_time).exp();
        let fast_exponential = (fast_root * delta_time).exp();

        [
            [
                (-fast_root * slow_exponential + slow_root * fast_exponential) / denominator,
                (slow_exponential - fast_exponential) / denominator,
            ],
            [
                slow_root * fast_root * (fast_exponential - slow_exponential) / denominator,
                (slow_root * slow_exponential - fast_root * fast_exponential) / denominator,
            ],
        ]
    } else {
        let exponential = (-natural_frequency * delta_time).exp();

        [
            [
                exponential * (1.0 + natural_frequency * delta_time),
                exponential * delta_time,
            ],
            [
                -exponential * natural_frequency * natural_frequency * delta_time,
                exponential * (1.0 - natural_frequency * delta_time),
            ],
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) {
        assert!((a - b).abs() < 1e-4, "expected {b}, got {a}");
    }

    fn settle(p: &mut Pager) {
        for _ in 0..1000 {
            if !p.tick(Duration::from_millis(16), false) {
                return;
            }
        }
        panic!("pager did not settle");
    }

    fn ready(count: usize) -> Pager {
        let mut p = Pager::new();
        p.set_count(count);
        p.set_width(100.0);
        p
    }

    fn at(x: f32, y: f32) -> Point {
        Point::new(x, y)
    }

    #[test]
    fn page_clamps_at_both_ends() {
        let mut p = ready(3);
        p.begin_drag(at(0., 0.));
        p.drag(at(500., 0.));
        close(p.page(), 0.0);
        p.drag(at(-500., 0.));
        close(p.page(), 2.0);
        p.drag(at(1000., 0.));
        close(p.page(), 0.0);
    }

    #[test]
    fn release_snaps_by_direction_and_rounds_half_away() {
        let mut p = ready(3);
        p.begin_drag(at(0., 0.));
        assert!(p.drag(at(-10., 0.)));
        close(p.page(), 0.1);
        assert!(p.end_drag(-500.0, false));
        settle(&mut p);
        close(p.page(), 1.0);

        let mut p = ready(3);
        p.jump_to(0.5);
        p.begin_drag(at(0., 0.));
        assert!(p.end_drag(0.0, false));
        settle(&mut p);
        close(p.page(), 1.0);

        let mut p = ready(3);
        p.jump_to(0.49);
        p.begin_drag(at(0., 0.));
        assert!(p.end_drag(0.0, false));
        settle(&mut p);
        close(p.page(), 0.0);
    }

    #[test]
    fn outward_release_at_an_end_is_a_no_op() {
        let mut p = ready(3);
        p.begin_drag(at(0., 0.));
        p.drag(at(20., 0.));
        close(p.page(), 0.0);
        assert!(!p.end_drag(500.0, false));
        assert_eq!(p.phase(), PagerPhase::Idle);

        p.jump_to(2.0);
        p.begin_drag(at(0., 0.));
        p.drag(at(-20., 0.));
        close(p.page(), 2.0);
        assert!(!p.end_drag(-500.0, false));
        assert_eq!(p.phase(), PagerPhase::Idle);
    }

    #[test]
    fn a_release_moves_at_most_one_page() {
        let mut p = ready(10);
        p.jump_to(0.1);
        p.begin_drag(at(0., 0.));
        assert!(p.end_drag(-100_000.0, false));
        settle(&mut p);
        close(p.page(), 1.0);
    }

    #[test]
    fn vertical_gesture_never_changes_page() {
        let mut p = ready(3);
        p.begin_drag(at(0., 0.));
        assert!(!p.drag(at(2., 20.)));
        p.drag(at(-500., 40.));
        close(p.page(), 0.0);
        assert!(!p.end_drag(-2000.0, false));
        close(p.page(), 0.0);
    }

    #[test]
    fn axis_locks_to_the_first_commit() {
        let mut p = ready(3);
        p.begin_drag(at(0., 0.));
        assert!(!p.drag(at(0., 10.)));
        assert!(!p.drag(at(-50., 10.)));
        close(p.page(), 0.0);

        let mut p = ready(3);
        p.begin_drag(at(0., 0.));
        assert!(p.drag(at(-10., 0.)));
        close(p.page(), 0.1);
        assert!(!p.drag(at(-10., 40.)));
        close(p.page(), 0.1);
    }

    #[test]
    fn a_new_drag_interrupts_a_settle_at_the_fractional_page() {
        let mut p = ready(3);
        p.begin_drag(at(0., 0.));
        p.drag(at(-10., 0.));
        assert!(p.end_drag(-500.0, false));
        assert!(p.is_animating());
        for _ in 0..3 {
            p.tick(Duration::from_millis(16), false);
        }
        let painted = p.page();
        assert!(painted > 0.0 && painted < 1.0);
        p.begin_drag(at(0., 0.));
        assert!(!p.is_animating());
        close(p.page(), painted);
        assert!(p.drag(at(-10., 0.)));
        close(p.page(), (painted + 0.1).min(1.0));
    }

    #[test]
    fn slots_cover_the_anchor_plus_two_and_skip_out_of_range() {
        let mut p = ready(5);
        p.jump_to(1.5);
        let slots: Vec<_> = p.slots().collect();
        let layout: Vec<_> = slots.iter().map(|s| (s.index, s.left)).collect();
        assert_eq!(layout.len(), 4);
        assert_eq!(layout[0].0, 0);
        close(layout[0].1, -1.5);
        assert_eq!(layout[3].0, 3);
        close(layout[3].1, 1.5);

        p.jump_to(0.0);
        let slots: Vec<_> = p.slots().map(|s| (s.index, s.left)).collect();
        assert_eq!(slots.len(), 3);
        assert_eq!(slots[0], (0, 0.0));
        assert_eq!(slots[2].0, 2);

        p.jump_to(4.0);
        let slots: Vec<_> = p.slots().map(|s| (s.index, s.left)).collect();
        assert_eq!(slots.len(), 2);
        assert_eq!(slots[0].0, 3);
        close(slots[0].1, -1.0);
        assert_eq!(slots[1], (4, 0.0));
    }

    #[test]
    fn reduce_motion_commits_without_animating() {
        let mut p = ready(3);
        p.begin_drag(at(0., 0.));
        p.drag(at(-10., 0.));
        assert!(!p.end_drag(-500.0, true));
        close(p.page(), 1.0);
        assert_eq!(p.phase(), PagerPhase::Idle);
    }

    #[test]
    fn animate_to_settles_on_the_target_page() {
        let mut p = ready(5);
        assert!(p.animate_to(2.0, false), "a distant page animates");
        assert!(p.is_animating());
        settle(&mut p);
        close(p.page(), 2.0);
        assert!(!p.animate_to(2.0, false), "already there: no animation");
        assert!(!p.animate_to(4.0, true), "reduced motion jumps");
        close(p.page(), 4.0);
    }

    #[test]
    fn spring_settles_without_overshoot() {
        let mut p = ready(3);
        p.jump_to(0.2);
        assert!(p.begin_settle(1.0, 0.0, false));
        let mut highest = p.page();
        let mut ticks = 0;
        while p.tick(Duration::from_millis(16), false) {
            ticks += 1;
            highest = highest.max(p.page());
            assert!(ticks < 1000, "spring did not settle");
        }
        assert!(ticks > 1, "spring should animate");
        close(p.page(), 1.0);
        assert!(
            highest <= 1.0 + 1e-4,
            "overdamped spring overshot to {highest}"
        );
        assert_eq!(p.phase(), PagerPhase::Idle);
    }

    #[test]
    fn pan_after_a_handoff_skips_the_slop() {
        let mut p = ready(3);
        p.begin_drag(at(0., 0.));
        assert!(!p.drag(at(-2., 0.)));
        assert!(p.pan(at(-10., 0.)));
        close(p.page(), 0.1);
    }

    #[test]
    fn pager_cancel_restores_pre_drag_value() {
        let mut p = ready(3);
        p.jump_to(1.0);
        p.begin_drag(at(0., 0.));
        p.drag(at(-60., 0.));
        close(p.page(), 1.6);
        assert!(p.cancel(false));
        settle(&mut p);
        close(p.page(), 1.0);

        // A gesture that began during a settle returns to that fractional
        // position, not to whichever page rounding would pick.
        let mut p = ready(3);
        p.jump_to(1.4);
        p.begin_drag(at(0., 0.));
        p.drag(at(-20., 0.));
        close(p.page(), 1.6);
        assert!(p.cancel(false));
        settle(&mut p);
        close(p.page(), 1.4);
    }

    #[test]
    fn set_count_clamps_and_an_empty_pager_rests() {
        let mut p = ready(5);
        p.jump_to(3.2);
        p.set_count(2);
        close(p.page(), 1.0);
        p.set_count(0);
        close(p.page(), 0.0);
        assert_eq!(p.phase(), PagerPhase::Idle);
        assert_eq!(p.current(), 0);
    }

    #[test]
    fn set_width_drops_the_gesture_and_keeps_the_page() {
        let mut p = ready(3);
        p.begin_drag(at(0., 0.));
        p.drag(at(-50., 0.));
        close(p.page(), 0.5);
        p.set_width(200.0);
        assert_eq!(p.phase(), PagerPhase::Idle);
        close(p.page(), 0.5);
        assert!(!p.drag(at(-10., 0.)));
    }
}
