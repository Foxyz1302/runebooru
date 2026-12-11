//! Pinch / pan / double-tap zoom state for detail media.
//!
//! Ported from `crates/leaf-widgets/src/zoomable.rs`. Geometry follows the
//! Flutter reference: `scale` is relative to the contained (fit) size, so 1.0 is
//! rest, and `tx`/`ty` are a translation in logical pixels from the centred
//! resting place. Pan is clamped to the image overflow per axis with no rubber
//! band.

use std::time::Duration;

use crate::detail::pager::Point;

const MIN_SCALE: f32 = 1.0;
/// Fixed zoom ceiling for videos (unchanged): a live decoded surface is
/// GPU-bound and there is no pixel-peeping need. Also the default
/// fallback for a `Zoom` with no per-post ceiling installed.
pub(crate) const FIXED_MAX_SCALE: f32 = 5.0;
/// Floor for the dynamic image ceiling, and the ceiling for images
/// whose dimensions are missing. The previous 5x floor let a 480 px
/// image contained at 1280 pt zoom to 6400 pt wide — 13x past its own
/// pixels, all blur. 3x keeps a useful inspection zoom on small images
/// without pretending there is detail to chase.
pub(crate) const DYNAMIC_MIN_SCALE: f32 = 3.0;
/// Hard cap for the dynamic image ceiling. At 24x the pan area /
/// texture transform stays bounded for pathological pairings (a
/// 10000 px panorama in a 360 pt phone viewport would otherwise allow
/// ~28x to 1:1, ~56x with headroom), while real panoramas can now
/// actually reach 1:1 of what the tiers deliver.
const DYNAMIC_MAX_SCALE: f32 = 24.0;
/// Headroom past 1:1 of the *delivered* resolution: pinch inspection
/// traditionally goes a stop or two past native so single pixels are
/// comfortable to look at. 2x past delivered 1:1, still bounded by
/// [`DYNAMIC_MAX_SCALE`].
const DYNAMIC_HEADROOM: f32 = 2.0;
const DOUBLE_TAP_SCALE: f32 = 2.5;
const ZOOM_DURATION: f32 = 0.2;
const MAX_STEP: f32 = 0.033;
const ZOOMED_EPS: f32 = 1.001;
/// Release velocity below this (logical px/s) is not a fling.
const FLING_MIN_VELOCITY: f32 = 60.0;
/// A pan speed below this (logical px/s) has settled.
const FLING_STOP_VELOCITY: f32 = 12.0;
/// Exponential decay rate for the release fling (1/s). At 4/s a 2000 px/s
/// fling is down to the stop threshold in ~0.5 s: a short, one-shot coast.
const PAN_FRICTION: f32 = 4.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Size {
    pub width: f32,
    pub height: f32,
}

impl Size {
    pub const fn new(width: f32, height: f32) -> Self {
        Self { width, height }
    }
}

/// A media rectangle inside the viewport, in logical pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }
}

struct ZoomAnim {
    from_scale: f32,
    from_tx: f32,
    from_ty: f32,
    to_scale: f32,
    to_tx: f32,
    to_ty: f32,
    elapsed: f32,
}

/// A release-velocity pan coast: translation advances at a decaying velocity
/// until it is slow or hits a clamp edge.
#[derive(Clone, Copy)]
struct PanInertia {
    vx: f32,
    vy: f32,
}

#[derive(Clone, Copy)]
struct PinchAnchor {
    /// Content-local pixel under the gesture's focal point.
    point: Point,
}

/// The zoom transform and its animation state. The app owns one inside its
/// detail view and renders the media rect from [`Zoom::image_bounds`].
pub struct Zoom {
    scale: f32,
    tx: f32,
    ty: f32,
    viewport: Size,
    /// Size of the media at scale 1.0 (contained in the viewport).
    content: Size,
    /// Native pixel size of the current image, when the caller has one
    /// (images only; videos and unknown sizes keep the fixed ceiling).
    native: Option<Size>,
    /// Longest edge the decode tiers will actually deliver for the
    /// current image (see `detail::media::delivered_max_px`): the
    /// ceiling derives from this, not the file size, so zoom stops a
    /// headroom past what is really on screen instead of upscaling a
    /// 1600 px Display decode as if it were the 10000 px file.
    delivered_max: Option<f32>,
    /// Ceiling used while no native size is installed: the fixed video
    /// cap, or [`DYNAMIC_MIN_SCALE`] for images with missing dims (the
    /// caller decides; see `update_zoom_bounds`).
    fallback_max: f32,
    /// Current ceiling: `fallback_max` or the dynamic per-post value.
    max_scale: f32,
    anim: Option<ZoomAnim>,
    pinch: Option<PinchAnchor>,
    inertia: Option<PanInertia>,
}

/// The delivered long edge a ceiling derives from: the file's own long
/// edge capped by what the tiers deliver (`None` = deliver the file).
/// A non-positive/non-finite cap delivers nothing and falls back to the
/// file edge, so a bogus cap can never zero the ceiling.
fn effective_native_max(native_max: f32, delivered_max: Option<f32>) -> f32 {
    match delivered_max {
        Some(cap) if cap.is_finite() && cap > 0.0 => native_max.min(cap),
        _ => native_max,
    }
}

/// Dynamic zoom ceiling for an image:
/// `clamp(effective_native_max / contained_max_at_fit * HEADROOM,
/// DYNAMIC_MIN_SCALE, DYNAMIC_MAX_SCALE)`, where the effective native
/// is the file long edge capped by `delivered_max` (what the tiers
/// actually decode — see `detail::media::delivered_max_px`). Invalid
/// sizes (missing dims, zero contained size before first layout) fall
/// back to [`DYNAMIC_MIN_SCALE`].
pub(crate) fn dynamic_max_scale(native: Size, contained: Size, delivered_max: Option<f32>) -> f32 {
    let native_max = native.width.max(native.height);
    let contained_max = contained.width.max(contained.height);
    if !native_max.is_finite()
        || !contained_max.is_finite()
        || native_max <= 0.0
        || contained_max <= 0.0
    {
        return DYNAMIC_MIN_SCALE;
    }
    let effective = effective_native_max(native_max, delivered_max);
    (effective / contained_max * DYNAMIC_HEADROOM).clamp(DYNAMIC_MIN_SCALE, DYNAMIC_MAX_SCALE)
}

fn validated_native(native: Option<Size>) -> Option<Size> {
    native.filter(|size| {
        size.width.is_finite() && size.height.is_finite() && size.width > 0.0 && size.height > 0.0
    })
}

/// A fallback ceiling must stay a usable zoom bound: finite and at
/// least the rest scale. Anything else is the fixed video cap.
fn validated_fallback_max(fallback_max: f32) -> f32 {
    if fallback_max.is_finite() && fallback_max >= MIN_SCALE {
        fallback_max
    } else {
        FIXED_MAX_SCALE
    }
}

impl Default for Zoom {
    fn default() -> Self {
        Self::new()
    }
}

impl Zoom {
    pub fn new() -> Self {
        Self {
            scale: 1.0,
            tx: 0.0,
            ty: 0.0,
            viewport: Size::new(0.0, 0.0),
            content: Size::new(0.0, 0.0),
            native: None,
            delivered_max: None,
            fallback_max: FIXED_MAX_SCALE,
            max_scale: FIXED_MAX_SCALE,
            anim: None,
            pinch: None,
            inertia: None,
        }
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// The current zoom ceiling (fixed, or dynamic for a native-size image).
    pub fn max_scale(&self) -> f32 {
        self.max_scale
    }

    /// Set the current image's native pixel size, or `None` for the
    /// fallback ceiling (`fallback_max`: the fixed video cap, or the
    /// dynamic floor for dimension-less images). `delivered_max` is the
    /// longest edge the tiers will deliver (see
    /// `detail::media::delivered_max_px`); `None` delivers the file.
    /// Recomputes the dynamic ceiling from the current contained size
    /// and clamps the current scale (and any in-flight double-tap
    /// target) to it.
    pub fn set_native_size(
        &mut self,
        native: Option<Size>,
        delivered_max: Option<f32>,
        fallback_max: f32,
    ) {
        self.native = validated_native(native);
        self.delivered_max = delivered_max.filter(|cap| cap.is_finite() && *cap > 0.0);
        self.fallback_max = validated_fallback_max(fallback_max);
        self.recompute_max_scale();
    }

    /// Atomic post-change update: set the new contained size, native
    /// size, delivered cap and fallback ceiling together, then recompute
    /// the ceiling once. Updating them in separate calls would recompute
    /// with a mismatched old/new pair in between and could clamp a kept
    /// zoom against the wrong ceiling.
    pub fn set_bounds_and_native(
        &mut self,
        viewport: Size,
        contained: Size,
        native: Option<Size>,
        delivered_max: Option<f32>,
        fallback_max: f32,
    ) {
        self.native = validated_native(native);
        self.delivered_max = delivered_max.filter(|cap| cap.is_finite() && *cap > 0.0);
        self.fallback_max = validated_fallback_max(fallback_max);
        self.set_bounds(viewport, contained);
    }

    /// Recompute the ceiling from the stored native size and contained
    /// size, clamping the live scale and any animation target into it.
    /// Called whenever either input changes (post change, layout).
    fn recompute_max_scale(&mut self) {
        self.max_scale = match self.native {
            Some(native) => dynamic_max_scale(native, self.content, self.delivered_max),
            None => self.fallback_max,
        };
        if self.scale > self.max_scale {
            self.scale = self.max_scale;
        }
        if let Some(anim) = &mut self.anim {
            anim.to_scale = anim.to_scale.clamp(MIN_SCALE, self.max_scale);
            // `clamp_at` inlined: it borrows `self`, the animation target
            // borrows it mutably.
            let half_x =
                ((self.content.width * anim.to_scale - self.viewport.width) * 0.5).max(0.0);
            let half_y =
                ((self.content.height * anim.to_scale - self.viewport.height) * 0.5).max(0.0);
            anim.to_tx = if half_x == 0.0 {
                0.0
            } else {
                anim.to_tx.clamp(-half_x, half_x)
            };
            anim.to_ty = if half_y == 0.0 {
                0.0
            } else {
                anim.to_ty.clamp(-half_y, half_y)
            };
        }
        self.clamp_translation();
    }

    /// Scale at which the media reaches 1:1 of the *delivered* pixels
    /// (in contained logical terms), or [`DOUBLE_TAP_SCALE`] when no
    /// native size is known. Double-tap lands here (past the 2.5 step
    /// when that is further): actual pixels, no upscaled blur yet;
    /// pinch/wheel can continue to the headroom ceiling.
    fn one_to_one_scale(&self) -> f32 {
        let Some(native) = self.native else {
            return DOUBLE_TAP_SCALE;
        };
        let native_max = native.width.max(native.height);
        let contained_max = self.content.width.max(self.content.height);
        if !native_max.is_finite()
            || !contained_max.is_finite()
            || native_max <= 0.0
            || contained_max <= 0.0
        {
            return DOUBLE_TAP_SCALE;
        }
        effective_native_max(native_max, self.delivered_max) / contained_max
    }

    /// True when the media is zoomed in enough that vertical drags should pan
    /// instead of dismiss, and horizontal drags should pan instead of page.
    pub fn is_zoomed(&self) -> bool {
        self.scale > 1.001
    }

    /// True when the full native-resolution tier should be shown.
    pub fn wants_full_res(&self) -> bool {
        self.scale > 1.1
    }

    /// True while a double-tap zoom or a release fling still needs ticks.
    pub fn is_animating(&self) -> bool {
        self.anim.is_some() || self.inertia.is_some()
    }

    #[cfg(test)]
    pub(crate) fn test_inertia_velocity(&self) -> Option<[f32; 2]> {
        self.inertia.map(|inertia| [inertia.vx, inertia.vy])
    }

    pub fn set_bounds(&mut self, viewport: Size, contained: Size) {
        self.viewport = Size::new(viewport.width.max(0.0), viewport.height.max(0.0));
        self.content = Size::new(contained.width.max(0.0), contained.height.max(0.0));
        // The contained size is an input to the dynamic ceiling.
        self.recompute_max_scale();
        self.pinch = None;
        if (self.scale - 1.0).abs() < 1e-6 {
            self.scale = 1.0;
            self.tx = 0.0;
            self.ty = 0.0;
        }
        self.clamp_translation();
    }

    /// The media rect for arbitrary contained media at this zoom's current
    /// scale/translation. Neighbour pages use it so a zoomed handoff keeps the
    /// same transform until the settle re-bounds the new current post.
    pub fn bounds_for(&self, content: Size) -> Rect {
        let width = content.width * self.scale;
        let height = content.height * self.scale;
        let x = (self.viewport.width - width) * 0.5 + self.tx;
        let y = (self.viewport.height - height) * 0.5 + self.ty;
        Rect::new(x, y, width, height)
    }

    /// The media rect inside the viewport at the current scale/translation.
    pub fn image_bounds(&self) -> Rect {
        self.bounds_for(self.content)
    }

    /// Reset the transform only: the native size and dynamic ceiling are
    /// per-post facts, not gesture state, so they survive (an Escape
    /// zoom-reset must not silently drop a high-res image back to the
    /// fixed cap; the next bounds/native update replaces them).
    pub fn reset(&mut self) {
        self.scale = 1.0;
        self.tx = 0.0;
        self.ty = 0.0;
        self.anim = None;
        self.pinch = None;
        self.inertia = None;
    }

    /// Stop a release-velocity pan without moving anything (a new gesture is
    /// taking over).
    pub fn stop_pan(&mut self) {
        self.inertia = None;
    }

    /// A two-finger gesture began around `center` (viewport-local).
    pub fn begin_pinch(&mut self, center: Point) {
        if self.scale <= 0.0 {
            return;
        }
        self.anim = None;
        self.inertia = None;
        let (origin_x, origin_y) = self.image_origin();
        let point = Point::new(
            (center.x - origin_x) / self.scale,
            (center.y - origin_y) / self.scale,
        );
        self.pinch = Some(PinchAnchor { point });
    }

    /// Relative scale factor since the previous sample (1.02 = 2 % larger).
    pub fn pinch(&mut self, center: Point, factor: f32) {
        if !factor.is_finite() || factor <= 0.0 {
            return;
        }
        if self.pinch.is_none() {
            self.begin_pinch(center);
        }
        let Some(anchor) = self.pinch else {
            return;
        };
        let new_scale = (self.scale * factor).clamp(MIN_SCALE, self.max_scale);
        self.anim = None;
        // Keep the content point that was under the focal point at gesture
        // start under the current focal point. This is the centre-based focal
        // anchor written in content coordinates; for a stationary focal point
        // it is algebraically `t' = (F - vpc)(1 - k) + t·k` with vpc the
        // viewport centre. It additionally follows a moving two-finger
        // centroid, which the reference's focal term intends.
        let width = self.content.width * new_scale;
        let height = self.content.height * new_scale;
        self.scale = new_scale;
        self.tx = center.x - anchor.point.x * new_scale - (self.viewport.width - width) * 0.5;
        self.ty = center.y - anchor.point.y * new_scale - (self.viewport.height - height) * 0.5;
        self.clamp_translation();
    }

    pub fn end_pinch(&mut self) {
        self.pinch = None;
        if self.scale <= ZOOMED_EPS {
            self.reset();
        } else {
            self.scale = self.scale.clamp(MIN_SCALE, self.max_scale);
            self.clamp_translation();
        }
    }

    /// One-finger pan while zoomed. Returns false when the requested axis
    /// cannot move (hand the gesture back to the pager).
    pub fn pan(&mut self, delta: Point) -> bool {
        let dx = delta.x;
        let dy = delta.y;
        if !dx.is_finite() || !dy.is_finite() || (dx == 0.0 && dy == 0.0) {
            return false;
        }
        self.anim = None;
        self.inertia = None;
        let mut moved = false;
        let mut blocked = false;
        if dx != 0.0 {
            if self.can_pan_x() {
                self.tx += dx;
                moved = true;
            } else {
                blocked = true;
            }
        }
        if dy != 0.0 {
            if self.can_pan_y() {
                self.ty += dy;
                moved = true;
            } else {
                blocked = true;
            }
        }
        self.clamp_translation();
        moved && !blocked
    }

    pub fn can_pan_x(&self) -> bool {
        self.content.width * self.scale > self.viewport.width
    }

    pub fn can_pan_y(&self) -> bool {
        self.content.height * self.scale > self.viewport.height
    }

    /// Double tap: toggle between 1.0 and the zoom-in step around `at`,
    /// animated. The step is `max(2.5, delivered-1:1 scale)` clamped to
    /// the current ceiling: the 2.5 inspection step for ordinary
    /// images, a jump straight to 1:1 of the delivered pixels for
    /// high-res ones (never past the dynamic ceiling, so a tiny
    /// viewport caps at 24x instead of chasing a 1:1 the cap forbids
    /// pinch/wheel from reaching either; pinch can still continue past
    /// 1:1 to the headroom ceiling). Returns true when the state changed.
    pub fn double_tap(&mut self, at: Point, reduced_motion: bool) -> bool {
        let (to_scale, mut to_tx, mut to_ty) = if self.scale > ZOOMED_EPS {
            (MIN_SCALE, 0.0, 0.0)
        } else {
            let step = DOUBLE_TAP_SCALE.max(self.one_to_one_scale());
            let to_scale = step.clamp(MIN_SCALE, self.max_scale);
            let k = to_scale / self.scale;
            let vpc_x = self.viewport.width * 0.5;
            let vpc_y = self.viewport.height * 0.5;
            (
                to_scale,
                (at.x - vpc_x) * (1.0 - k) + self.tx * k,
                (at.y - vpc_y) * (1.0 - k) + self.ty * k,
            )
        };
        (to_tx, to_ty) = self.clamp_at(to_scale, to_tx, to_ty);
        if (to_scale - self.scale).abs() < f32::EPSILON
            && (to_tx - self.tx).abs() < 1e-6
            && (to_ty - self.ty).abs() < 1e-6
        {
            return false;
        }
        self.pinch = None;
        self.inertia = None;
        if reduced_motion {
            self.scale = to_scale;
            self.tx = to_tx;
            self.ty = to_ty;
            self.clamp_translation();
            self.anim = None;
        } else {
            self.anim = Some(ZoomAnim {
                from_scale: self.scale,
                from_tx: self.tx,
                from_ty: self.ty,
                to_scale,
                to_tx,
                to_ty,
                elapsed: 0.0,
            });
        }
        true
    }

    /// Keyboard zoom step: multiply the scale by `factor`, anchored at the
    /// viewport centre (the translation scales with the zoom so the centre
    /// content point stays centred), animated like a double-tap zoom.
    /// Rapid repeats chain from the in-flight animation target. Returns
    /// true when the target scale changed.
    pub fn step_zoom(&mut self, factor: f32, reduced_motion: bool) -> bool {
        if !factor.is_finite() || factor <= 0.0 {
            return false;
        }
        let base = self.anim.as_ref().map_or(self.scale, |anim| anim.to_scale);
        // The per-post ceiling, not the fixed constant: keyboard zoom
        // must be able to reach (and not exceed) the same bound pinch,
        // wheel and double-tap use.
        let mut to_scale = (base * factor).clamp(MIN_SCALE, self.max_scale);
        if (to_scale - base).abs() < f32::EPSILON {
            return false;
        }
        let (mut to_tx, mut to_ty) = if to_scale <= ZOOMED_EPS {
            to_scale = MIN_SCALE;
            (0.0, 0.0)
        } else {
            let k = to_scale / base.max(f32::EPSILON);
            (self.tx * k, self.ty * k)
        };
        (to_tx, to_ty) = self.clamp_at(to_scale, to_tx, to_ty);
        self.pinch = None;
        self.inertia = None;
        if reduced_motion {
            self.scale = to_scale;
            self.tx = to_tx;
            self.ty = to_ty;
            self.clamp_translation();
            self.anim = None;
        } else {
            self.anim = Some(ZoomAnim {
                from_scale: self.scale,
                from_tx: self.tx,
                from_ty: self.ty,
                to_scale,
                to_tx,
                to_ty,
                elapsed: 0.0,
            });
        }
        true
    }

    /// Pointer released with velocity `velocity` (logical px/s, positive =
    /// right/down). Continues the pan with a decaying velocity, clamped to the
    /// same per-axis bounds as `pan`. Returns true when a coast starts.
    pub fn fling(&mut self, velocity: Point, reduced_motion: bool) -> bool {
        if !self.is_zoomed() || reduced_motion {
            self.inertia = None;
            return false;
        }
        let mut vx = velocity.x;
        let mut vy = velocity.y;
        if !vx.is_finite() || !vy.is_finite() {
            self.inertia = None;
            return false;
        }
        // A component that cannot pan, or that is already flush with the edge
        // in its direction, contributes nothing.
        if !self.can_pan_x() || self.at_x_edge(vx) {
            vx = 0.0;
        }
        if !self.can_pan_y() || self.at_y_edge(vy) {
            vy = 0.0;
        }
        if vx.hypot(vy) < FLING_MIN_VELOCITY {
            self.inertia = None;
            return false;
        }
        self.anim = None;
        self.pinch = None;
        self.inertia = Some(PanInertia { vx, vy });
        true
    }

    fn max_tx(&self) -> f32 {
        ((self.content.width * self.scale - self.viewport.width) * 0.5).max(0.0)
    }

    fn max_ty(&self) -> f32 {
        ((self.content.height * self.scale - self.viewport.height) * 0.5).max(0.0)
    }

    pub(crate) fn at_x_edge(&self, vx: f32) -> bool {
        let max = self.max_tx();
        max <= 0.0 || (vx > 0.0 && self.tx >= max - 0.5) || (vx < 0.0 && self.tx <= -max + 0.5)
    }

    fn at_y_edge(&self, vy: f32) -> bool {
        let max = self.max_ty();
        max <= 0.0 || (vy > 0.0 && self.ty >= max - 0.5) || (vy < 0.0 && self.ty <= -max + 0.5)
    }

    /// Advance any animation. Returns true while it still runs.
    pub fn tick(&mut self, dt: Duration, reduced_motion: bool) -> bool {
        if self.anim.is_some() {
            return self.tick_zoom(dt, reduced_motion);
        }
        self.tick_inertia(dt, reduced_motion)
    }

    fn tick_zoom(&mut self, dt: Duration, reduced_motion: bool) -> bool {
        let Some(anim) = self.anim.as_ref() else {
            return false;
        };
        if reduced_motion {
            let (scale, tx, ty) = (anim.to_scale, anim.to_tx, anim.to_ty);
            self.scale = scale;
            self.tx = tx;
            self.ty = ty;
            self.clamp_translation();
            self.anim = None;
            return false;
        }
        let step = dt.as_secs_f32().clamp(0.0, MAX_STEP);
        let Some(anim) = self.anim.as_mut() else {
            return false;
        };
        anim.elapsed += step;
        let t = (anim.elapsed / ZOOM_DURATION).clamp(0.0, 1.0);
        let eased = ease_out_quint(t);
        self.scale = lerp(anim.from_scale, anim.to_scale, eased);
        self.tx = lerp(anim.from_tx, anim.to_tx, eased);
        self.ty = lerp(anim.from_ty, anim.to_ty, eased);
        if t >= 1.0 {
            self.scale = anim.to_scale;
            self.tx = anim.to_tx;
            self.ty = anim.to_ty;
            self.anim = None;
            self.clamp_translation();
            false
        } else {
            true
        }
    }

    fn tick_inertia(&mut self, dt: Duration, reduced_motion: bool) -> bool {
        let Some(mut inertia) = self.inertia else {
            return false;
        };
        if reduced_motion {
            self.inertia = None;
            return false;
        }
        let step = dt.as_secs_f32().clamp(0.0, MAX_STEP);
        if step <= 0.0 {
            return true;
        }
        let dx = inertia.vx * step;
        let dy = inertia.vy * step;
        let (tx, ty) = self.clamp_at(self.scale, self.tx + dx, self.ty + dy);
        // Hitting a bound kills that component, so the coast settles instead of
        // pushing against the edge for the rest of the decay.
        if (tx - (self.tx + dx)).abs() > 0.01 {
            inertia.vx = 0.0;
        }
        if (ty - (self.ty + dy)).abs() > 0.01 {
            inertia.vy = 0.0;
        }
        self.tx = tx;
        self.ty = ty;
        let decay = (-PAN_FRICTION * step).exp();
        inertia.vx *= decay;
        inertia.vy *= decay;
        if inertia.vx.abs() < FLING_STOP_VELOCITY && inertia.vy.abs() < FLING_STOP_VELOCITY {
            self.inertia = None;
            return false;
        }
        self.inertia = Some(inertia);
        true
    }

    fn image_origin(&self) -> (f32, f32) {
        let width = self.content.width * self.scale;
        let height = self.content.height * self.scale;
        (
            (self.viewport.width - width) * 0.5 + self.tx,
            (self.viewport.height - height) * 0.5 + self.ty,
        )
    }

    /// Translation that keeps `content * scale` centred plus `tx`/`ty`,
    /// clamped to the per-axis overflow.
    pub fn clamp_at(&self, scale: f32, tx: f32, ty: f32) -> (f32, f32) {
        let half_x = ((self.content.width * scale - self.viewport.width) * 0.5).max(0.0);
        let half_y = ((self.content.height * scale - self.viewport.height) * 0.5).max(0.0);
        let tx = if half_x == 0.0 {
            0.0
        } else {
            tx.clamp(-half_x, half_x)
        };
        let ty = if half_y == 0.0 {
            0.0
        } else {
            ty.clamp(-half_y, half_y)
        };
        (tx, ty)
    }

    fn clamp_translation(&mut self) {
        let (tx, ty) = self.clamp_at(self.scale, self.tx, self.ty);
        self.tx = tx;
        self.ty = ty;
    }
}

fn lerp(from: f32, to: f32, t: f32) -> f32 {
    from + (to - from) * t
}

fn ease_out_quint(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(5)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_close(a: f32, b: f32) {
        assert!((a - b).abs() < 1e-3, "expected {b}, got {a}");
    }

    fn run_animation(zoom: &mut Zoom) {
        for _ in 0..1000 {
            if !zoom.tick(Duration::from_millis(16), false) {
                return;
            }
        }
        panic!("zoom animation did not finish");
    }

    fn zoom_state(viewport: (f32, f32), content: (f32, f32)) -> Zoom {
        let mut zoom = Zoom::new();
        zoom.set_bounds(
            Size::new(viewport.0, viewport.1),
            Size::new(content.0, content.1),
        );
        zoom
    }

    /// The content-local point under a screen point, using the current rect.
    fn content_point(zoom: &Zoom, at: (f32, f32)) -> (f32, f32) {
        let bounds = zoom.image_bounds();
        (
            (at.0 - bounds.x) / zoom.scale(),
            (at.1 - bounds.y) / zoom.scale(),
        )
    }

    fn screen_point(zoom: &Zoom, content: (f32, f32)) -> (f32, f32) {
        let bounds = zoom.image_bounds();
        (
            bounds.x + content.0 * zoom.scale(),
            bounds.y + content.1 * zoom.scale(),
        )
    }

    #[test]
    fn image_bounds_centres_the_contained_content() {
        let zoom = zoom_state((800.0, 600.0), (400.0, 200.0));
        let bounds = zoom.image_bounds();
        assert_close(bounds.x, 200.0);
        assert_close(bounds.y, 200.0);
        assert_close(bounds.width, 400.0);
        assert_close(bounds.height, 200.0);
    }

    #[test]
    fn pinch_keeps_the_point_under_the_fingers_fixed() {
        let mut zoom = zoom_state((800.0, 600.0), (400.0, 300.0));
        let focal = (350.0, 280.0);
        let anchored = content_point(&zoom, focal);
        assert_close(anchored.0, 150.0);
        assert_close(anchored.1, 130.0);
        zoom.begin_pinch(Point::new(focal.0, focal.1));
        zoom.pinch(Point::new(focal.0, focal.1), 2.5);
        zoom.end_pinch();
        assert_close(zoom.scale(), 2.5);
        let after = screen_point(&zoom, anchored);
        assert_close(after.0, focal.0);
        assert_close(after.1, focal.1);
    }

    #[test]
    fn pinch_scale_is_clamped() {
        let mut zoom = zoom_state((800.0, 600.0), (200.0, 150.0));
        zoom.begin_pinch(Point::new(400.0, 300.0));
        zoom.pinch(Point::new(400.0, 300.0), 0.1);
        assert_close(zoom.scale(), 1.0);
        zoom.pinch(Point::new(400.0, 300.0), 100.0);
        assert_close(zoom.scale(), 5.0);
        zoom.pinch(Point::new(400.0, 300.0), f32::NAN);
        assert_close(zoom.scale(), 5.0);
    }

    /// `set_native_size` shorthand for the table tests: the file itself
    /// is delivered, the fixed cap is the no-size fallback.
    fn native(zoom: &mut Zoom, size: Size) {
        zoom.set_native_size(Some(size), None, FIXED_MAX_SCALE);
    }

    #[test]
    fn dynamic_max_scale_table() {
        // Desktop containment 1280x720. Ceiling =
        // clamp(effective/contained * 2 headroom, 3 floor, 24 cap).
        // Tiny image already upscaled by fit: floor (was 5x — the
        // small-image over-zoom the owner felt).
        assert_close(
            dynamic_max_scale(Size::new(480.0, 270.0), Size::new(1280.0, 720.0), None),
            DYNAMIC_MIN_SCALE,
        );
        // 1080p: 1:1 at 1.5x, headroom ceiling exactly 3x.
        assert_close(
            dynamic_max_scale(Size::new(1920.0, 1080.0), Size::new(1280.0, 720.0), None),
            3.0,
        );
        // 4K: 1:1 at 3x, ceiling 6x.
        assert_close(
            dynamic_max_scale(Size::new(3840.0, 2160.0), Size::new(1280.0, 720.0), None),
            6.0,
        );
        // 6400: 1:1 at 5x, ceiling 10x.
        assert_close(
            dynamic_max_scale(Size::new(6400.0, 3600.0), Size::new(1280.0, 720.0), None),
            10.0,
        );
        // Huge panorama delivered whole: 10000/1280 = 7.8125 to 1:1,
        // 15.625 with headroom.
        assert_close(
            dynamic_max_scale(Size::new(10000.0, 1250.0), Size::new(1280.0, 160.0), None),
            15.625,
        );
        // Same panorama through the desktop Large tier (8192 px
        // delivered): 8192/1280 = 6.4 to delivered 1:1, 12.8 ceiling.
        assert_close(
            dynamic_max_scale(
                Size::new(10000.0, 2813.0),
                Size::new(1280.0, 360.0),
                Some(8192.0),
            ),
            12.8,
        );
        // Phone-contained panorama on the Android Display tier
        // (1600 pt at 2.625 scale = 4200 px delivered, 390 pt wide):
        // 4200/390 * 2 = 21.5x — past the old 16x hard stop.
        assert_close(
            dynamic_max_scale(
                Size::new(10000.0, 1250.0),
                Size::new(390.0, 49.0),
                Some(4200.0),
            ),
            4200.0 / 390.0 * 2.0,
        );
        // Tall image in a narrow viewport would allow 50x: hard ceiling.
        assert_close(
            dynamic_max_scale(Size::new(4000.0, 20000.0), Size::new(160.0, 800.0), None),
            DYNAMIC_MAX_SCALE,
        );
        // A delivered cap above the file changes nothing; a bogus cap
        // falls back to the file edge.
        assert_close(
            dynamic_max_scale(
                Size::new(3840.0, 2160.0),
                Size::new(1280.0, 720.0),
                Some(16_384.0),
            ),
            6.0,
        );
        assert_close(
            dynamic_max_scale(
                Size::new(3840.0, 2160.0),
                Size::new(1280.0, 720.0),
                Some(0.0),
            ),
            6.0,
        );
        // Missing/invalid dimensions fall back to the dynamic floor.
        assert_close(
            dynamic_max_scale(Size::new(0.0, 0.0), Size::new(1280.0, 720.0), None),
            DYNAMIC_MIN_SCALE,
        );
        assert_close(
            dynamic_max_scale(Size::new(10000.0, 1250.0), Size::new(0.0, 0.0), None),
            DYNAMIC_MIN_SCALE,
        );
        assert_close(
            dynamic_max_scale(Size::new(f32::NAN, 1250.0), Size::new(1280.0, 160.0), None),
            DYNAMIC_MIN_SCALE,
        );
    }

    #[test]
    fn pinch_respects_the_dynamic_max_and_reset_keeps_it() {
        let mut zoom = zoom_state((800.0, 600.0), (400.0, 200.0));
        // 4000x2000 contained at 400x200: 1:1 at 10x, ceiling 20x.
        native(&mut zoom, Size::new(4000.0, 2000.0));
        assert_close(zoom.max_scale(), 20.0);
        zoom.begin_pinch(Point::new(400.0, 300.0));
        zoom.pinch(Point::new(400.0, 300.0), 100.0);
        assert_close(zoom.scale(), 20.0);
        zoom.end_pinch();
        assert_close(zoom.scale(), 20.0);
        // Reset (Escape) drops the transform, not the per-post ceiling.
        zoom.reset();
        assert_close(zoom.scale(), 1.0);
        assert_close(zoom.max_scale(), 20.0);
        zoom.begin_pinch(Point::new(400.0, 300.0));
        zoom.pinch(Point::new(400.0, 300.0), 100.0);
        assert_close(zoom.scale(), 20.0);
    }

    #[test]
    fn shrinking_the_max_clamps_the_current_scale() {
        // Page change keeping zoom: the new post's native size (here a
        // small image, then no size at all) must pull an over-ceiling
        // scale back to the new ceiling.
        let mut zoom = zoom_state((800.0, 600.0), (400.0, 200.0));
        native(&mut zoom, Size::new(4000.0, 2000.0));
        zoom.begin_pinch(Point::new(400.0, 300.0));
        zoom.pinch(Point::new(400.0, 300.0), 100.0);
        zoom.end_pinch();
        assert_close(zoom.scale(), 20.0);
        // 800x400 at 400 containment: 1:1 at 2x, ceiling 4x.
        native(&mut zoom, Size::new(800.0, 400.0));
        assert_close(zoom.max_scale(), 4.0);
        assert_close(zoom.scale(), 4.0);
        // No size at all: the fixed fallback ceiling (scale already under it).
        zoom.set_native_size(None, None, FIXED_MAX_SCALE);
        assert_close(zoom.max_scale(), FIXED_MAX_SCALE);
        assert_close(zoom.scale(), 4.0);
    }

    #[test]
    fn set_bounds_recomputes_the_dynamic_max() {
        let mut zoom = zoom_state((800.0, 600.0), (400.0, 200.0));
        native(&mut zoom, Size::new(4000.0, 2000.0));
        assert_close(zoom.max_scale(), 20.0);
        zoom.begin_pinch(Point::new(400.0, 300.0));
        zoom.pinch(Point::new(400.0, 300.0), 100.0);
        zoom.end_pinch();
        // Same native size, larger containment (layout): 1:1 drops to
        // 5x, the headroom ceiling to 10x.
        zoom.set_bounds(Size::new(1600.0, 1200.0), Size::new(800.0, 400.0));
        assert_close(zoom.max_scale(), 10.0);
        assert_close(zoom.scale(), 10.0);
    }

    #[test]
    fn bounds_and_native_update_atomically_on_page_change() {
        let mut zoom = zoom_state((800.0, 600.0), (400.0, 200.0));
        native(&mut zoom, Size::new(4000.0, 2000.0));
        zoom.begin_pinch(Point::new(400.0, 300.0));
        zoom.pinch(Point::new(400.0, 300.0), 100.0);
        zoom.end_pinch();
        assert_close(zoom.scale(), 20.0);
        // Aspect-changing step keeping zoom: tall huge post, ceiling 24x.
        // A mismatched intermediate recompute (old native 4000 against the
        // new 160x800 containment) would wrongly clamp the kept scale.
        zoom.set_bounds_and_native(
            Size::new(360.0, 800.0),
            Size::new(160.0, 800.0),
            Some(Size::new(4000.0, 20000.0)),
            None,
            FIXED_MAX_SCALE,
        );
        assert_close(zoom.max_scale(), DYNAMIC_MAX_SCALE);
        assert_close(zoom.scale(), 20.0);
        // And to a small post: clamped once, against the final ceiling.
        zoom.set_bounds_and_native(
            Size::new(1280.0, 800.0),
            Size::new(1280.0, 720.0),
            Some(Size::new(640.0, 360.0)),
            None,
            FIXED_MAX_SCALE,
        );
        assert_close(zoom.max_scale(), DYNAMIC_MIN_SCALE);
        assert_close(zoom.scale(), DYNAMIC_MIN_SCALE);
    }

    #[test]
    fn double_tap_targets_one_to_one_when_it_is_further_than_the_step() {
        // 1:1 at 3x (3840 native, 1280 contained): beyond the 2.5 step.
        let mut zoom = Zoom::new();
        zoom.set_bounds(Size::new(1280.0, 800.0), Size::new(1280.0, 720.0));
        native(&mut zoom, Size::new(3840.0, 2160.0));
        assert!(zoom.double_tap(Point::new(640.0, 400.0), true));
        assert_close(zoom.scale(), 3.0);
        // Huge panorama delivered whole: double-tap goes to 1:1.
        let mut zoom = Zoom::new();
        zoom.set_bounds(Size::new(1280.0, 800.0), Size::new(1280.0, 160.0));
        native(&mut zoom, Size::new(10000.0, 1250.0));
        assert!(zoom.double_tap(Point::new(640.0, 400.0), true));
        assert_close(zoom.scale(), 7.8125);
        // Same panorama through the Large tier (8192 delivered): the
        // double-tap lands on delivered 1:1 (6.4x), not the file's.
        let mut zoom = Zoom::new();
        zoom.set_bounds(Size::new(1280.0, 800.0), Size::new(1280.0, 360.0));
        zoom.set_native_size(
            Some(Size::new(10000.0, 2813.0)),
            Some(8192.0),
            FIXED_MAX_SCALE,
        );
        assert!(zoom.double_tap(Point::new(640.0, 400.0), true));
        assert_close(zoom.scale(), 6.4);
        // Past the ceiling, double-tap stops at the ceiling with pinch.
        let mut zoom = Zoom::new();
        zoom.set_bounds(Size::new(360.0, 800.0), Size::new(160.0, 800.0));
        native(&mut zoom, Size::new(4000.0, 20000.0));
        assert!(zoom.double_tap(Point::new(180.0, 400.0), true));
        assert_close(zoom.scale(), DYNAMIC_MAX_SCALE);
        // No native size (video/missing): the 2.5 step, unchanged.
        let mut zoom = zoom_state((800.0, 600.0), (400.0, 300.0));
        assert!(zoom.double_tap(Point::new(400.0, 300.0), true));
        assert_close(zoom.scale(), 2.5);
    }

    #[test]
    fn shrinking_the_max_clamps_an_in_flight_double_tap() {
        let mut zoom = Zoom::new();
        zoom.set_bounds(Size::new(1280.0, 800.0), Size::new(1280.0, 160.0));
        native(&mut zoom, Size::new(10000.0, 1250.0));
        assert!(zoom.double_tap(Point::new(640.0, 400.0), false));
        zoom.set_native_size(None, None, FIXED_MAX_SCALE);
        run_animation(&mut zoom);
        assert_close(zoom.scale(), FIXED_MAX_SCALE);
    }

    #[test]
    fn step_zoom_respects_the_dynamic_max() {
        // Keyboard steps clamp to the same per-post ceiling as pinch:
        // 4000x2000 at 400 containment tops out at 20x, not the fixed 5x.
        let mut zoom = zoom_state((800.0, 600.0), (400.0, 200.0));
        native(&mut zoom, Size::new(4000.0, 2000.0));
        for _ in 0..10 {
            zoom.step_zoom(2.0, true);
        }
        assert_close(zoom.scale(), 20.0);
        assert!(
            !zoom.step_zoom(2.0, true),
            "stepping in at the cap is a no-op"
        );
    }

    #[test]
    fn pan_clamps_to_the_overflow_per_axis() {
        let mut zoom = zoom_state((800.0, 600.0), (400.0, 300.0));
        zoom.begin_pinch(Point::new(400.0, 300.0));
        zoom.pinch(Point::new(400.0, 300.0), 2.5);
        zoom.end_pinch();
        assert_close(zoom.image_bounds().x, -100.0);
        assert!(zoom.pan(Point::new(10_000.0, 0.0)));
        assert_close(zoom.image_bounds().x, 0.0);
        assert!(zoom.pan(Point::new(-10_000.0, 0.0)));
        assert_close(zoom.image_bounds().x, -200.0);
        assert!(zoom.pan(Point::new(0.0, 10_000.0)));
        assert_close(zoom.image_bounds().y, 0.0);
        assert!(zoom.pan(Point::new(0.0, -10_000.0)));
        assert_close(zoom.image_bounds().y, -150.0);
    }

    #[test]
    fn pan_reports_a_blocked_axis_for_handoff() {
        let mut zoom = zoom_state((800.0, 600.0), (800.0, 300.0));
        zoom.begin_pinch(Point::new(400.0, 300.0));
        zoom.pinch(Point::new(400.0, 300.0), 2.0);
        zoom.end_pinch();
        assert!(zoom.can_pan_x());
        assert!(!zoom.can_pan_y());
        assert!(!zoom.pan(Point::new(0.0, 10.0)));
        assert!(zoom.pan(Point::new(10.0, 0.0)));

        let mut identity = zoom_state((800.0, 600.0), (400.0, 300.0));
        assert!(!identity.can_pan_x());
        assert!(!identity.can_pan_y());
        assert!(!identity.pan(Point::new(10.0, 0.0)));
    }

    #[test]
    fn pan_ignores_non_finite_deltas() {
        let mut zoom = zoom_state((800.0, 600.0), (400.0, 300.0));
        zoom.begin_pinch(Point::new(400.0, 300.0));
        zoom.pinch(Point::new(400.0, 300.0), 2.5);
        zoom.end_pinch();
        let before = zoom.image_bounds();
        assert!(!zoom.pan(Point::new(f32::NAN, 0.0)));
        assert!(!zoom.pan(Point::new(0.0, f32::INFINITY)));
        assert_eq!(zoom.image_bounds(), before);
    }

    #[test]
    fn double_tap_toggles_and_anchors_at_the_tap() {
        let mut zoom = zoom_state((800.0, 600.0), (400.0, 300.0));
        let tap = (350.0, 280.0);
        let anchored = content_point(&zoom, tap);
        assert!(zoom.double_tap(Point::new(tap.0, tap.1), false));
        assert!(zoom.tick(Duration::from_millis(16), false));
        run_animation(&mut zoom);
        assert_close(zoom.scale(), 2.5);
        assert!(zoom.is_zoomed());
        assert!(zoom.wants_full_res());
        let after = screen_point(&zoom, anchored);
        assert_close(after.0, tap.0);
        assert_close(after.1, tap.1);

        assert!(zoom.double_tap(Point::new(100.0, 100.0), false));
        run_animation(&mut zoom);
        assert_close(zoom.scale(), 1.0);
        assert_close(zoom.image_bounds().x, 200.0);
        assert_close(zoom.image_bounds().y, 150.0);
        assert!(!zoom.is_zoomed());
        assert!(!zoom.wants_full_res());
    }

    #[test]
    fn reduce_motion_jumps_to_the_target() {
        let mut zoom = zoom_state((800.0, 600.0), (400.0, 300.0));
        let tap = (350.0, 280.0);
        let anchored = content_point(&zoom, tap);
        assert!(zoom.double_tap(Point::new(tap.0, tap.1), true));
        assert_close(zoom.scale(), 2.5);
        assert!(!zoom.tick(Duration::from_millis(16), true));
        let after = screen_point(&zoom, anchored);
        assert_close(after.0, tap.0);
        assert_close(after.1, tap.1);
    }

    #[test]
    fn end_pinch_below_rest_resets_to_identity() {
        let mut zoom = zoom_state((800.0, 600.0), (400.0, 300.0));
        zoom.begin_pinch(Point::new(400.0, 300.0));
        zoom.pinch(Point::new(400.0, 300.0), 1.0005);
        zoom.end_pinch();
        assert_close(zoom.scale(), 1.0);
    }

    #[test]
    fn a_tiny_release_velocity_does_not_fling() {
        let mut zoom = zoom_state((800.0, 600.0), (400.0, 300.0));
        zoom.begin_pinch(Point::new(400.0, 300.0));
        zoom.pinch(Point::new(400.0, 300.0), 2.5);
        zoom.end_pinch();
        assert!(!zoom.fling(Point::new(5.0, 1.0), false));

        // At rest there is nothing to pan and no coast may start.
        let mut identity = zoom_state((800.0, 600.0), (400.0, 300.0));
        assert!(!identity.fling(Point::new(2000.0, 0.0), false));
    }

    #[test]
    fn fling_coasts_then_settles_at_the_clamp() {
        let mut zoom = zoom_state((800.0, 600.0), (400.0, 300.0));
        zoom.begin_pinch(Point::new(400.0, 300.0));
        zoom.pinch(Point::new(400.0, 300.0), 2.5);
        zoom.end_pinch();
        // Content is 1000 x 750 in an 800 x 600 viewport: max translation 100
        // on each axis, so the resting rect starts at -100.
        assert_close(zoom.image_bounds().x, -100.0);
        assert!(zoom.fling(Point::new(2000.0, 0.0), false));
        let mut steps = 0;
        while zoom.tick(Duration::from_millis(8), false) {
            steps += 1;
            assert!(steps < 1000, "fling did not settle");
        }
        // Flinging right stops flush with the left viewport edge.
        assert_close(zoom.image_bounds().x, 0.0);
        assert!(!zoom.tick(Duration::from_millis(8), false));
    }

    #[test]
    fn fling_stops_at_a_wall_and_leaves_the_other_axis() {
        let mut zoom = zoom_state((800.0, 600.0), (400.0, 300.0));
        zoom.begin_pinch(Point::new(400.0, 300.0));
        zoom.pinch(Point::new(400.0, 300.0), 2.5);
        zoom.end_pinch();
        // Down-left at 2000 px/s traverses ~500 px, far past both 100/75 px
        // overflow bounds, so each axis stops flush with its clamp.
        assert!(zoom.fling(Point::new(-2000.0, 2000.0), false));
        let mut steps = 0;
        while zoom.tick(Duration::from_millis(8), false) {
            steps += 1;
            assert!(steps < 1000, "fling did not settle");
        }
        let bounds = zoom.image_bounds();
        assert_close(bounds.x, -200.0);
        assert_close(bounds.y, 0.0);
    }

    #[test]
    fn fling_kills_only_the_axis_at_its_wall() {
        let mut zoom = zoom_state((800.0, 600.0), (400.0, 300.0));
        zoom.begin_pinch(Point::new(400.0, 300.0));
        zoom.pinch(Point::new(400.0, 300.0), 2.5);
        zoom.end_pinch();
        // Flush with the right wall: only a leftward coast can move x, while
        // y is centred with its full 75 px of overflow free.
        assert!(zoom.pan(Point::new(10_000.0, 0.0)));
        assert!(zoom.fling(Point::new(2000.0, 1000.0), false));
        let inertia = zoom.inertia.expect("the y axis still coasts");
        assert_eq!(inertia.vx, 0.0);
        assert!(inertia.vy > 0.0);
    }

    #[test]
    fn bounds_for_reuses_the_zoom_transform_for_another_aspect() {
        let mut zoom = zoom_state((800.0, 600.0), (400.0, 300.0));
        zoom.begin_pinch(Point::new(400.0, 300.0));
        zoom.pinch(Point::new(400.0, 300.0), 2.5);
        zoom.end_pinch();
        assert!(zoom.pan(Point::new(30.0, -20.0)));
        assert_eq!(
            zoom.bounds_for(Size::new(400.0, 300.0)),
            zoom.image_bounds()
        );
        let wider = zoom.bounds_for(Size::new(800.0, 300.0));
        assert_close(wider.width, 2000.0);
        assert_close(wider.height, 750.0);
        assert_close(wider.x, -570.0);
        assert_close(wider.y, -95.0);
    }

    #[test]
    fn stop_pan_ends_a_coast_without_moving_further() {
        let mut zoom = zoom_state((800.0, 600.0), (400.0, 300.0));
        zoom.begin_pinch(Point::new(400.0, 300.0));
        zoom.pinch(Point::new(400.0, 300.0), 2.5);
        zoom.end_pinch();
        assert!(zoom.fling(Point::new(-2000.0, 0.0), false));
        assert!(zoom.tick(Duration::from_millis(8), false));
        zoom.stop_pan();
        let coasted = zoom.image_bounds().x;
        assert!(!zoom.tick(Duration::from_millis(8), false));
        assert_close(zoom.image_bounds().x, coasted);
    }

    #[test]
    fn clamp_at_stays_inside_the_overflow() {
        let mut zoom = zoom_state((800.0, 600.0), (400.0, 300.0));
        zoom.begin_pinch(Point::new(400.0, 300.0));
        zoom.pinch(Point::new(400.0, 300.0), 2.5);
        zoom.end_pinch();
        assert_eq!(zoom.clamp_at(2.5, 10_000.0, -10_000.0), (100.0, -75.0));
        assert_eq!(zoom.clamp_at(1.0, 10.0, -10.0), (0.0, 0.0));
    }

    #[test]
    fn ease_out_quint_is_monotonic_and_hits_its_endpoints() {
        assert_close(ease_out_quint(0.0), 0.0);
        assert_close(ease_out_quint(1.0), 1.0);
        assert_close(ease_out_quint(0.5), 0.96875);
        let mut previous = 0.0;
        for step in 0..=100 {
            let value = ease_out_quint(step as f32 / 100.0);
            assert!(value >= previous - 1e-6, "easing went backwards");
            previous = value;
        }
    }

    #[test]
    fn step_zoom_multiplies_clamps_and_resets_at_rest() {
        let mut zoom = zoom_state((800.0, 600.0), (400.0, 300.0));
        assert!(!zoom.step_zoom(0.8, false), "stepping out at rest is a no-op");
        assert!(zoom.step_zoom(1.25, false));
        run_animation(&mut zoom);
        assert_close(zoom.scale(), 1.25);
        for _ in 0..10 {
            zoom.step_zoom(2.0, false);
            run_animation(&mut zoom);
        }
        assert_close(zoom.scale(), 5.0);
        assert!(!zoom.step_zoom(2.0, false), "stepping in at the cap is a no-op");
        for _ in 0..10 {
            zoom.step_zoom(0.5, false);
            run_animation(&mut zoom);
        }
        assert_close(zoom.scale(), 1.0);
        assert!(!zoom.is_zoomed());
        assert!(!zoom.step_zoom(f32::NAN, false));
        assert!(!zoom.step_zoom(0.0, false));
    }

    #[test]
    fn step_zoom_reduced_motion_is_instant_and_chains_mid_animation() {
        let mut zoom = zoom_state((800.0, 600.0), (400.0, 300.0));
        assert!(zoom.step_zoom(1.25, true));
        assert_close(zoom.scale(), 1.25,);
        assert!(!zoom.is_animating());
        // Mid-animation repeats chain from the target, not the midpoint.
        let mut animated = zoom_state((800.0, 600.0), (400.0, 300.0));
        assert!(animated.step_zoom(2.0, false));
        assert!(animated.tick(Duration::from_millis(16), false));
        assert!(animated.step_zoom(2.0, false), "chains toward 4.0 from the 2.0 target");
        run_animation(&mut animated);
        assert_close(animated.scale(), 4.0);
    }

    #[test]
    fn reset_returns_to_identity_and_stops_animations() {
        let mut zoom = zoom_state((800.0, 600.0), (400.0, 300.0));
        zoom.begin_pinch(Point::new(400.0, 300.0));
        zoom.pinch(Point::new(400.0, 300.0), 2.5);
        zoom.end_pinch();
        assert!(zoom.fling(Point::new(-2000.0, 2000.0), false));
        zoom.reset();
        assert_close(zoom.scale(), 1.0);
        assert!(!zoom.is_zoomed());
        assert!(!zoom.is_animating());
        assert_close(zoom.image_bounds().x, 200.0);
        assert_close(zoom.image_bounds().y, 150.0);
    }
}
