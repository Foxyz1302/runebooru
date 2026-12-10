//! Drag-to-scroll state shared by the scroll viewport and every tile, so a drag that starts on a
//! post scrolls like one that starts in a gap. `offset` is the grid's live scroll offset.

use std::cell::Cell;
use std::rc::Rc;

use rune::{Drag, Phase, Tx};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GestureOwner {
    Tile,
    Viewport,
}

pub struct DragScroll {
    pub enabled: Cell<bool>,
    offset: Rc<Cell<f32>>,
    start: Cell<f32>,
    last_dy: Cell<f32>,
    last_t: Cell<f64>,
    now: Cell<f64>,
    velocity: Cell<f32>,
    momentum: Cell<f32>,
    owner: Cell<Option<GestureOwner>>,
}

impl DragScroll {
    pub fn new(enabled: bool, offset: Rc<Cell<f32>>) -> Self {
        Self {
            enabled: Cell::new(enabled),
            offset,
            start: Cell::new(0.0),
            last_dy: Cell::new(0.0),
            last_t: Cell::new(0.0),
            now: Cell::new(0.0),
            velocity: Cell::new(0.0),
            momentum: Cell::new(0.0),
            owner: Cell::new(None),
        }
    }

    pub fn set_now(&self, now: f64) {
        self.now.set(now);
    }

    /// A drag that started on a tile. The first handler to see `Down` owns the
    /// whole gesture; the other stepping path ignores it until `Up`.
    pub fn step_tile(&self, drag: &Drag, tx: &mut Tx) {
        self.step_owned(GestureOwner::Tile, drag, tx);
    }

    /// A drag that started in a gutter, the footer or another gap.
    pub fn step_viewport(&self, drag: &Drag, tx: &mut Tx) {
        self.step_owned(GestureOwner::Viewport, drag, tx);
    }

    fn step_owned(&self, owner: GestureOwner, drag: &Drag, tx: &mut Tx) {
        if !self.enabled.get() {
            return;
        }
        match drag.phase {
            Phase::Down => {
                if self.owner.get().is_some() {
                    return;
                }
                self.owner.set(Some(owner));
                self.start.set(self.offset.get());
                self.last_dy.set(drag.dy);
                // Event timestamps, not the poll clock: several moves can
                // land between polls sharing one poll `now`, which made
                // segment velocities garbage (spiky or ~0).
                self.last_t.set(drag.time());
                self.velocity.set(0.0);
                self.momentum.set(0.0);
            }
            Phase::Move => {
                if self.owner.get() != Some(owner) {
                    return;
                }
                let dy = drag.dy;
                let delta = dy - self.last_dy.get();
                let t = drag.time();
                let dt = (t - self.last_t.get()).clamp(0.001, 0.05);
                let instant = -delta / dt as f32;
                // Smooth mouse-segment jitter; a fling reads the trend.
                self.velocity.set(self.velocity.get() * 0.65 + instant * 0.35);
                self.last_dy.set(dy);
                self.last_t.set(t);
                self.momentum.set(0.0);
                let target = (self.start.get() - dy).max(0.0);
                // Direct tracking: an animated scroll_to would lag and replace the drag physics.
                tx.scroll_to_instant("grid-scroll", 0.0, target);
            }
            Phase::Up => {
                if self.owner.get() != Some(owner) {
                    return;
                }
                self.owner.set(None);
                let v = self.velocity.get();
                self.momentum.set(if v.abs() > 60.0 { v } else { 0.0 });
                // Momentum ticks run on the poll clock: rebase last_t to it
                // (the in-gesture timestamps above are event-clock based).
                self.last_t.set(self.now.get());
            }
        }
    }

    /// Advance momentum; returns a new scroll offset while coasting.
    pub fn tick(&self, now: f64, max_offset: f32) -> Option<f32> {
        let mut momentum = self.momentum.get();
        if momentum.abs() < 30.0 {
            self.momentum.set(0.0);
            self.last_t.set(now);
            return None;
        }
        let dt = (now - self.last_t.get()).clamp(0.0, 0.05);
        self.last_t.set(now);
        let current = self.offset.get();
        let next = (current + momentum * dt as f32).clamp(0.0, max_offset.max(0.0));
        if (next - current).abs() < 0.01 || next <= 0.0 || next >= max_offset.max(0.0) {
            momentum = 0.0;
        } else {
            momentum *= (-2.5 * dt as f32).exp();
        }
        self.momentum.set(momentum);
        Some(next)
    }
}
