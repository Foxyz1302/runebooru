//! Per-post 64 px ambient preparation and the single blended `Pixels` texture.
//!
//! A custom element shader was considered for the base/next blend: a 128x64
//! atlas sampled with `rune_sample_srgb` at `uv.x * 2.0` / `uv.x * 2.0 - 1.0`
//! and a `Live<f32>` `rune_param(0)`. With a simple `.scale()`/uniform
//! `scale_xy`/ancestor scale, Rune isolates the shader at the **presented**
//! full-window rect (`begin_layer` receives the scaled `[r[0], r[1], w, h]`),
//! adding a full-window offscreen and a shader pass. A non-uniform/affine
//! transform on the shader element can keep that target small, but the simple
//! CPU path is cheaper and avoids the extra pass here: one 64x64 blend into one
//! `Pixels` texture and a single full-window quad. The blend runs only when the
//! (base, next, t) key changes; at rest the texture and the view do no work.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use leafbooru_core::models::PostId;
use rune::{Image, Pixels};

use crate::detail::ambient::{self, AMBIENT_SIZE, AmbientImage};
use crate::detail::dismiss::{Dismiss, DismissPhase};
use crate::detail::pager::{Pager, PagerPhase};
use crate::state::Shell;

#[cfg(not(target_os = "android"))]
use super::VideoState;

/// Live video ambience sampling period: ~10 fps. The video itself runs
/// uncapped; the glow only needs to track colour changes, and one sample
/// costs a 64x64 centre-sample + box blur (~0.3 ms).
pub(crate) const AMBIENT_VIDEO_INTERVAL_SECS: f64 = 0.1;
/// Cross-blend duration between successive live samples. Slightly longer
/// than the 100 ms sample interval, so during continuous playback the glow
/// is always mid-blend and scene cuts flow instead of swapping hard.
pub(crate) const AMBIENT_BLEND_SECS: f64 = 0.14;
/// Wake cadence while a live blend is running: one rebuild per frame tick
/// is plenty for a 64x64 blend (~9 rebuilds per blend).
const AMBIENT_BLEND_FRAME_SECS: f64 = 1.0 / 60.0;
/// How far the pager page may sit from the settled integer page and still
/// count as settled for ambilight sampling.
const SETTLED_PAGE_EPS: f32 = 1e-3;

/// The latest sampled video frame for one post (desktop ambilight). `sig`
/// is `(pixels_handle_id, frame_seq)`: the handle id distinguishes sessions
/// (a reopened post starts its frame counter over), the sequence says
/// whether a newer frame has been published since the sample.
#[derive(Clone, Debug)]
struct LiveAmbient {
    post: PostId,
    sig: (u64, u64),
    /// `ui.now` at the sample.
    at: f64,
    /// Monotonic revision of the live image; part of the blend key so a
    /// changed sample rebuilds the texture exactly once.
    rev: u64,
    image: AmbientImage,
}

/// An in-flight cross-blend between the previously displayed live image
/// (`from`, usually the raw bake of an interrupted earlier blend) and the
/// current `live` target. Only ever created on a settled page; a pager or
/// dismiss drag folds it (see `fold_live_blend`) instead of layering a
/// second blend under the pager's.
#[derive(Clone, Debug)]
struct LiveBlend {
    post: PostId,
    from: AmbientImage,
    /// `ui.now` when the target sample landed and the blend started.
    started_at: f64,
}

/// Quantized (0..=255) live-blend progress at `now`: 0 at the start, 255
/// once [`AMBIENT_BLEND_SECS`] have elapsed, clamped outside the window.
#[cfg_attr(target_os = "android", allow(dead_code))]
fn live_blend_t(started_at: f64, now: f64) -> u8 {
    if now <= started_at {
        return 0;
    }
    let progress = (now - started_at) / AMBIENT_BLEND_SECS;
    (progress * 255.0).round().clamp(0.0, 255.0) as u8
}

/// Whether a frame with `sig` for `post` may be sampled now: always for a
/// first sample (new post or new session), never for the frame already
/// sampled, and at most every [`AMBIENT_VIDEO_INTERVAL_SECS`] within one
/// session.
#[cfg_attr(target_os = "android", allow(dead_code))]
fn ambilight_due(live: Option<&LiveAmbient>, now: f64, post: PostId, sig: (u64, u64)) -> bool {
    let Some(live) = live else {
        return true;
    };
    if live.post != post || live.sig.0 != sig.0 {
        return true;
    }
    if live.sig == sig {
        return false;
    }
    now - live.at >= AMBIENT_VIDEO_INTERVAL_SECS
}

/// The wake deadline for a newer frame that arrived inside the throttle
/// window of the current session, if one is pending.
#[cfg_attr(target_os = "android", allow(dead_code))]
fn ambilight_pending_wake(
    live: Option<&LiveAmbient>,
    post: PostId,
    sig: (u64, u64),
) -> Option<f64> {
    let live = live?;
    (live.post == post && live.sig.0 == sig.0 && live.sig != sig)
        .then_some(live.at + AMBIENT_VIDEO_INTERVAL_SECS)
}

/// Sampling is only allowed on a settled current page: the pager is idle
/// at an integer page (not dragging, not settling, not parked mid-page by
/// a jump) and no dismiss gesture owns the page. While either moves, the
/// ambient blend is driven by the pager fraction instead and must not
/// fight it with live updates.
#[cfg_attr(target_os = "android", allow(dead_code))]
fn ambilight_settled(pager: &Pager, dismiss: &Dismiss) -> bool {
    pager.phase() == PagerPhase::Idle
        && dismiss.phase() == DismissPhase::Idle
        && (pager.page() - pager.page().round()).abs() <= SETTLED_PAGE_EPS
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AmbientKey {
    base: PostId,
    next: PostId,
    /// Quantized 0..=255 page fraction.
    t: u8,
    base_ready: bool,
    next_ready: bool,
    /// Revision of the base post's live video sample (0 when none applies).
    live_rev: u64,
    /// Quantized live-blend progress while a sample-to-sample cross-blend
    /// runs on a settled page (0 when none applies). Changes every frame
    /// tick during the blend, so the texture rebuilds per tick; at rest it
    /// is 0 and the key is stable. `blend_active` distinguishes the blend
    /// start (active, t=0, showing the *from* image) from rest/promotion
    /// (inactive, t=0, showing the target): without it those keys collide
    /// and the promoted texture would never rebuild.
    blend_t: u8,
    blend_active: bool,
}

pub(crate) struct DetailAmbient {
    sources: HashMap<PostId, AmbientImage>,
    /// Handles whose 64 px decode is still in flight. Keeping them alive keeps
    /// the cache request alive; `to_rgba` is retried when the cache wakes.
    pending: HashMap<PostId, Image>,
    failed: HashSet<PostId>,
    /// The current post's live video sample (desktop ambilight), when one
    /// has landed. Preferred over the poster's static source for the base
    /// side of the blend; the poster source is kept untouched underneath.
    live: Option<LiveAmbient>,
    /// In-flight sample-to-sample blend toward `live`, when the last
    /// sample landed on a settled page mid-session. `live` stays the
    /// blend *target* (its sig/at/rev keep driving the throttle and the
    /// identical-frame guard); this holds where the blend started from.
    live_blend: Option<LiveBlend>,
    live_rev: u64,
    /// Absolute `ui.now` deadline a throttled newer frame is waiting on, so
    /// poll can arm exactly one wake for it (paused seeks land here).
    live_wake_at: Option<f64>,
    pixels: Pixels,
    scratch: Vec<u8>,
    key: Option<AmbientKey>,
    showing: bool,
}

impl Default for DetailAmbient {
    fn default() -> Self {
        Self {
            sources: HashMap::new(),
            pending: HashMap::new(),
            failed: HashSet::new(),
            live: None,
            live_blend: None,
            live_rev: 0,
            live_wake_at: None,
            pixels: Pixels::new(),
            scratch: Vec::new(),
            key: None,
            showing: false,
        }
    }
}

impl DetailAmbient {
    /// The single background texture, once a source exists.
    pub(crate) fn pixels(&self) -> Option<&Pixels> {
        self.showing.then_some(&self.pixels)
    }

    pub(crate) fn clear(&mut self) {
        if self.showing {
            self.scratch = self.pixels.replace(0, 0, Vec::new());
            self.showing = false;
        }
        self.sources.clear();
        self.pending.clear();
        self.failed.clear();
        self.live = None;
        self.live_blend = None;
        self.live_rev = 0;
        self.live_wake_at = None;
        self.key = None;
    }
}

impl Shell {
    /// Rebuild the ambient texture when the (base, next, quantized t) key
    /// changes. Called from `poll` while the detail page is open, so a drag or
    /// settle updates per frame and a resting page costs a key comparison.
    pub(crate) fn refresh_detail_ambient(&mut self) -> bool {
        if self.page != crate::state::Page::Detail {
            return false;
        }
        let count = self.post_count();
        if count == 0 {
            return self.clear_detail_ambient();
        }
        let page = self.detail.pager.page();
        let base_index = page.floor().max(0.0) as usize;
        let next_index = (base_index + 1).min(count - 1);
        let t = (page - base_index as f32).clamp(0.0, 1.0);
        // Tiles are built one per model post in the same order; reading their
        // ids avoids cloning a whole `Post` (and its tags) every poll.
        let ids = {
            let tiles = self.grid.tiles.borrow();
            tiles
                .get(base_index)
                .map(|tile| (tile.id, tiles.get(next_index).map(|next| next.id)))
        };
        let Some((base, next)) = ids else {
            return self.clear_detail_ambient();
        };
        let next = next.unwrap_or(base);

        // Desktop ambilight: sample the settled current video frame before
        // the key is computed, so a changed sample (new live revision)
        // rebuilds the texture in this same refresh.
        self.poll_video_ambilight();
        let live_enabled = self.video_ambience();
        let now = self.ui.now;

        // Live-blend precedence: the blend only runs on a settled page.
        // - settled + finished: promote (drop the blend; the target image
        //   becomes the plain base, which renders identically at t=255);
        // - settled + stale (target evicted or another post's): drop it;
        // - not settled (pager/dismiss owns the page): fold the blend at
        //   its current progress into the live image, so the pager
        //   crossfade continues from exactly what was on screen;
        // - ambience toggled off: drop it (the poster takes over below).
        if !live_enabled {
            self.detail.ambient.live_blend = None;
        } else if ambilight_settled(&self.detail.pager, &self.detail.dismiss) {
            let stale = self
                .detail
                .ambient
                .live_blend
                .as_ref()
                .is_some_and(|blend| {
                    self.detail
                        .ambient
                        .live
                        .as_ref()
                        .is_none_or(|live| live.post != blend.post)
                });
            let finished = self
                .detail
                .ambient
                .live_blend
                .as_ref()
                .is_some_and(|blend| live_blend_t(blend.started_at, now) >= 255);
            if stale || finished {
                self.detail.ambient.live_blend = None;
            }
        } else {
            self.fold_live_blend(now, base);
        }

        let mut t_q = (t * 255.0).round() as u8;
        self.ensure_detail_ambient_source(base);
        if next != base {
            self.ensure_detail_ambient_source(next);
        }
        let base_live = live_enabled
            && self
                .detail
                .ambient
                .live
                .as_ref()
                .is_some_and(|live| live.post == base);
        let base_ready = base_live || self.detail.ambient.sources.contains_key(&base);
        let next_ready = next != base && self.detail.ambient.sources.contains_key(&next);
        // A held base makes t irrelevant; a next-only page fades from black.
        if base_ready && !next_ready {
            t_q = 0;
        }
        let live_rev = if base_live {
            self.detail
                .ambient
                .live
                .as_ref()
                .map(|live| live.rev)
                .unwrap_or(0)
        } else {
            0
        };
        // A live blend only exists for the base post on a settled page
        // (the state handling above folds or drops it otherwise), so its
        // progress simply replaces the pager fraction for this key.
        let active_blend = if base_live {
            self.detail
                .ambient
                .live_blend
                .as_ref()
                .filter(|blend| blend.post == base)
        } else {
            None
        };
        let blend_t = active_blend.map_or(0, |blend| live_blend_t(blend.started_at, now));
        let blend_from = active_blend.map(|blend| blend.from.clone());
        let key = AmbientKey {
            base,
            next,
            t: t_q,
            base_ready,
            next_ready,
            live_rev,
            blend_t,
            blend_active: active_blend.is_some(),
        };
        if self.detail.ambient.key == Some(key) {
            return false;
        }
        self.evict_detail_ambient(base);
        let visible = base_ready || (next_ready && t_q > 0);
        if !visible {
            let changed = self.detail.ambient.showing;
            if changed {
                self.detail.ambient.scratch = self.detail.ambient.pixels.replace(0, 0, Vec::new());
                self.detail.ambient.showing = false;
            }
            self.detail.ambient.key = Some(key);
            return changed;
        }

        let mut scratch = std::mem::take(&mut self.detail.ambient.scratch);
        // The live video sample (when the base post has one) replaces the
        // poster on the base side; at rest t_q is 0, so the blend is the
        // live image alone, and a pager drag away crossfades from the last
        // sampled frame just like it would from the poster.
        let live_image = if base_live {
            self.detail
                .ambient
                .live
                .as_ref()
                .filter(|live| live.post == base)
                .map(|live| &live.image)
        } else {
            None
        };
        let base_image = live_image.or_else(|| self.detail.ambient.sources.get(&base));
        // On a settled page with a live blend running, the blend replaces
        // the pager fraction entirely: bake `from -> live target` at the
        // blend progress (the neighbour poster plays no part at rest).
        let painted = if let (Some(from), Some(target)) = (&blend_from, live_image) {
            ambient::render(Some(from), Some(target), blend_t, &mut scratch)
        } else {
            match (base_image, self.detail.ambient.sources.get(&next)) {
                (Some(base), Some(next)) => {
                    ambient::render(Some(base), Some(next), t_q, &mut scratch)
                }
                (Some(base), None) => ambient::render(Some(base), None, t_q, &mut scratch),
                (None, Some(next)) => ambient::render(None, Some(next), t_q, &mut scratch),
                (None, None) => false,
            }
        };
        if !painted {
            self.detail.ambient.scratch = scratch;
            let changed = self.detail.ambient.showing;
            if changed {
                self.detail.ambient.scratch = self.detail.ambient.pixels.replace(0, 0, Vec::new());
                self.detail.ambient.showing = false;
            }
            self.detail.ambient.key = Some(key);
            return changed;
        }
        self.detail.ambient.scratch =
            self.detail
                .ambient
                .pixels
                .replace(AMBIENT_SIZE, AMBIENT_SIZE, scratch);
        self.detail.ambient.showing = true;
        self.detail.ambient.key = Some(key);
        true
    }

    /// Fold an in-flight live blend into the live image at its current
    /// progress and drop the blend. Called when the pager/dismiss takes
    /// over the page: the pager crossfade then runs from the baked image,
    /// which is exactly what was on screen, so neither a jump back to the
    /// blend start nor to the blend target is visible. A finished blend
    /// needs no bake (the target is already displayed).
    fn fold_live_blend(&mut self, now: f64, base: PostId) {
        let Some(blend) = self.detail.ambient.live_blend.take() else {
            return;
        };
        if blend.post != base {
            return;
        }
        let t = live_blend_t(blend.started_at, now);
        if t >= 255 {
            return;
        }
        let Some(live) = self.detail.ambient.live.as_mut() else {
            return;
        };
        if live.post != base {
            return;
        }
        if let Some(baked) = ambient::blend_raw(&blend.from, &live.image, t) {
            live.image = baked;
        }
        // The image changed without a new sample: bump the revision so
        // the blend key can never hit the pre-fold texture.
        self.detail.ambient.live_rev = self.detail.ambient.live_rev.wrapping_add(1);
        live.rev = self.detail.ambient.live_rev;
    }

    fn clear_detail_ambient(&mut self) -> bool {
        let changed = self.detail.ambient.showing || self.detail.ambient.key.is_some();
        self.detail.ambient.clear();
        changed
    }

    /// Drop prepared decodes and pending handles outside the pager window. The
    /// map is small (64x64 x a few posts) and held only while detail is open.
    fn evict_detail_ambient(&mut self, current: PostId) {
        let mut window = vec![current];
        {
            let tiles = self.grid.tiles.borrow();
            for slot in self.detail.pager.slots() {
                if let Some(tile) = tiles.get(slot.index) {
                    window.push(tile.id);
                }
            }
        }
        self.detail
            .ambient
            .sources
            .retain(|id, _| window.contains(id));
        self.detail
            .ambient
            .pending
            .retain(|id, _| window.contains(id));
        self.detail.ambient.failed.retain(|id| window.contains(id));
        if self
            .detail
            .ambient
            .live
            .as_ref()
            .is_some_and(|live| !window.contains(&live.post))
        {
            self.detail.ambient.live = None;
            self.detail.ambient.live_blend = None;
            self.detail.ambient.live_wake_at = None;
        }
    }

    /// How long poll should sleep until a throttled live frame is due, if
    /// one is pending. `None` at rest, mid-drag, and on Android. While a
    /// live blend runs on a settled page, also wake at frame cadence (and
    /// exactly at the blend end) so its progress actually animates; the
    /// earlier of the two deadlines wins.
    pub(crate) fn detail_ambient_wake_due(&self, now: f64) -> Option<Duration> {
        let mut due = self
            .detail
            .ambient
            .live_wake_at
            .map(|at| Duration::from_secs_f64((at - now).max(0.0)));
        if ambilight_settled(&self.detail.pager, &self.detail.dismiss) {
            if let Some(blend) = &self.detail.ambient.live_blend {
                let end = blend.started_at + AMBIENT_BLEND_SECS;
                let at = (now + AMBIENT_BLEND_FRAME_SECS).min(end);
                let tick = Duration::from_secs_f64((at - now).max(0.0));
                due = Some(due.map_or(tick, |sample| sample.min(tick)));
            }
        }
        due
    }

    /// Fold one prepared live frame into the ambient state. Returns whether
    /// the live image actually changed (a re-rendered identical frame —
    /// paused seek to the same picture — advances the sampled signature
    /// without touching the texture, so there is no flicker swap).
    /// `eligible` is the settled-current-page gate from the caller.
    #[cfg_attr(target_os = "android", allow(dead_code))]
    fn update_live_ambient(
        &mut self,
        now: f64,
        post: PostId,
        sig: (u64, u64),
        prepared: AmbientImage,
        eligible: bool,
    ) -> bool {
        self.detail.ambient.live_wake_at = None;
        if !eligible {
            return false;
        }
        if !ambilight_due(self.detail.ambient.live.as_ref(), now, post, sig) {
            self.detail.ambient.live_wake_at =
                ambilight_pending_wake(self.detail.ambient.live.as_ref(), post, sig);
            return false;
        }
        let unchanged = self
            .detail
            .ambient
            .live
            .as_ref()
            .is_some_and(|live| live.post == post && live.image.rgba == prepared.rgba);
        if unchanged {
            if let Some(live) = &mut self.detail.ambient.live {
                live.sig = sig;
                live.at = now;
            }
            return false;
        }
        // Successive sample in the same session: cross-blend from what is
        // on screen now. Mid-blend that is the raw bake of the running
        // blend at `now`, not the previous target, so retargeting never
        // jumps backwards. A first sample for a post/session has no
        // previous live image and lands instantly (over the poster).
        let previous = self
            .detail
            .ambient
            .live
            .as_ref()
            .filter(|live| live.post == post && live.sig.0 == sig.0);
        let blend_from = previous.map(|live| {
            let running = self
                .detail
                .ambient
                .live_blend
                .as_ref()
                .filter(|blend| blend.post == post);
            match running {
                Some(blend) => {
                    let t = live_blend_t(blend.started_at, now);
                    if t >= 255 {
                        live.image.clone()
                    } else {
                        ambient::blend_raw(&blend.from, &live.image, t)
                            .unwrap_or_else(|| live.image.clone())
                    }
                }
                None => live.image.clone(),
            }
        });
        self.detail.ambient.live_rev = self.detail.ambient.live_rev.wrapping_add(1);
        let rev = self.detail.ambient.live_rev;
        self.detail.ambient.live = Some(LiveAmbient {
            post,
            sig,
            at: now,
            rev,
            image: prepared,
        });
        self.detail.ambient.live_blend = blend_from.map(|from| LiveBlend {
            post,
            from,
            started_at: now,
        });
        true
    }

    /// Desktop ambilight sampling: when the settled current post owns a
    /// visible video session, sample its latest frame (centre-sampled
    /// through [`AmbientImage::prepare_sampled`] off the borrowed
    /// `Pixels` bytes — no full-frame copy) at most every
    /// [`AMBIENT_VIDEO_INTERVAL_SECS`], and only for a frame the session
    /// actually published since the last sample.
    #[cfg(not(target_os = "android"))]
    fn poll_video_ambilight(&mut self) {
        self.detail.ambient.live_wake_at = None;
        if !self.video_ambience() {
            return;
        }
        let eligible = ambilight_settled(&self.detail.pager, &self.detail.dismiss)
            && matches!(
                self.detail.video_state,
                VideoState::Playing | VideoState::Paused | VideoState::Ended
            );
        let Some(post) = self.current_detail_id() else {
            return;
        };
        let Some((id, session)) = &self.detail.video else {
            return;
        };
        if *id != post || !session.has_frame() {
            return;
        }
        // (handle id, frame_seq): a new session restarts the sequence, and
        // its handle id is fresh, so a stale sample from a previous viewing
        // of this post can never pose as the new session's frame.
        let sig = (session.pixels().signature().0, session.frame_seq());
        if !eligible {
            return;
        }
        let now = self.ui.now;
        if !ambilight_due(self.detail.ambient.live.as_ref(), now, post, sig) {
            self.detail.ambient.live_wake_at =
                ambilight_pending_wake(self.detail.ambient.live.as_ref(), post, sig);
            return;
        }
        let prepared = session
            .pixels()
            .with_rgba(|width, height, bytes| AmbientImage::prepare_sampled(width, height, bytes))
            .flatten();
        let Some(prepared) = prepared else {
            return;
        };
        if self
            .detail
            .ambient
            .live
            .as_ref()
            .is_some_and(|live| live.post == post && live.sig.0 != sig.0)
        {
            // First frame of a new session: drop the previous viewing's
            // sample so the poster shows until this one lands below.
            self.detail.ambient.live = None;
            self.detail.ambient.live_blend = None;
        }
        self.update_live_ambient(now, post, sig, prepared, true);
    }

    /// Android keeps the static poster ambient: frames arrive as
    /// `AHardwareBuffer`s in a `NativeSurface` with no CPU pixels, and a
    /// GPU readback/blit per sample would cost far more than the glow is
    /// worth on the phone GPUs this targets. Revisit only with a cheap
    /// readback path (see AGENTS.md gotcha).
    #[cfg(target_os = "android")]
    fn poll_video_ambilight(&mut self) {
        self.detail.ambient.live_wake_at = None;
    }

    /// Resolve one post's 64 px ambient source. A thumbload is preferred; a
    /// ready decoded detail image is the fallback. Nothing here starts a
    /// network download or requests full media.
    fn ensure_detail_ambient_source(&mut self, id: PostId) {
        if self.detail.ambient.sources.contains_key(&id) || self.detail.ambient.failed.contains(&id)
        {
            return;
        }
        if let Some(image) = self.detail.ambient.pending.get(&id).cloned() {
            self.finish_detail_ambient_source(id, image);
            return;
        }
        if let Some(image) = self.ambient_source_image(id) {
            self.finish_detail_ambient_source(id, image);
        }
    }

    fn finish_detail_ambient_source(&mut self, id: PostId, image: Image) {
        if let Some((width, height, rgba)) = image.to_rgba() {
            if let Some(prepared) = AmbientImage::prepare(width, height, &rgba) {
                self.detail.ambient.pending.remove(&id);
                self.detail.ambient.sources.insert(id, prepared);
                return;
            }
            self.detail.ambient.pending.remove(&id);
            self.detail.ambient.failed.insert(id);
            return;
        }
        if image.error().is_some() {
            self.detail.ambient.pending.remove(&id);
            self.detail.ambient.failed.insert(id);
            return;
        }
        // Still decoding: hold the handle so the cache request stays alive.
        if !self.detail.ambient.failed.contains(&id) {
            self.detail.ambient.pending.insert(id, image);
        }
    }

    fn ambient_source_image(&self, id: PostId) -> Option<Image> {
        let scale = self.ui.scale.get().max(0.1);
        if let Some(index) = self.tile_index_of(id) {
            let path = self
                .grid
                .tiles
                .borrow()
                .get(index)
                .and_then(|tile| tile.thumb_path.clone());
            if let (Some(path), Some(cache)) = (path, self.grid.cache.clone()) {
                return Some(cache.file_scaled_with_limits(
                    &path,
                    AMBIENT_SIZE as f32 / scale,
                    scale,
                    crate::detail::media::detail_source_limits(),
                ));
            }
        }
        let ready = self
            .detail
            .full_image
            .as_ref()
            .filter(|(post, image)| {
                *post == id && crate::detail::media::image_decoded_ok(image)
            })
            .map(|(_, image)| image.clone())
            .or_else(|| {
                self.detail
                    .images
                    .get(&id)
                    .filter(|image| crate::detail::media::image_decoded_ok(image))
                    .cloned()
            });
        let image = ready?;
        if image.size().is_some_and(|[w, h]| w.max(h) <= 512) {
            return Some(image);
        }
        // A large decoded image would cost a big readback; prefer the detail
        // file at 64 px when its path is already known.
        if let Some(Ok(path)) = self.detail.paths.get(&id)
            && let Some(cache) = self.grid.cache.clone()
        {
            return Some(cache.file_scaled_with_limits(
                path,
                AMBIENT_SIZE as f32 / scale,
                scale,
                crate::detail::media::detail_source_limits(),
            ));
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use crate::detail::pager::Point;
    use crate::tests::TestEnv;

    use super::*;

    fn live(post: PostId, sig: (u64, u64), at: f64, colour: [u8; 4]) -> LiveAmbient {
        LiveAmbient {
            post,
            sig,
            at,
            rev: 1,
            image: AmbientImage::prepare_sampled(64, 64, &colour.repeat(64 * 64))
                .expect("prepares"),
        }
    }

    fn sampled(colour: [u8; 4]) -> AmbientImage {
        AmbientImage::prepare_sampled(64, 64, &colour.repeat(64 * 64)).expect("prepares")
    }

    fn solid_detail_image(shell: &mut Shell, index: usize, colour: [u8; 4]) {
        let post = shell
            .model()
            .and_then(|model| model.post_at(index))
            .expect("post");
        let cache = shell.grid.cache.clone().expect("image cache");
        let image = cache.rgba(64, 64, colour.repeat(64 * 64));
        image.wait().expect("rgba decodes");
        shell.store_detail_image(post.id, image);
    }

    fn centre(shell: &Shell) -> [u8; 4] {
        let (width, height, rgba) = shell
            .detail
            .ambient
            .pixels()
            .expect("the ambient texture exists")
            .to_rgba()
            .expect("the ambient texture reads back");
        let at = (((height / 2) * width + width / 2) * 4) as usize;
        [rgba[at], rgba[at + 1], rgba[at + 2], rgba[at + 3]]
    }

    fn post_id(shell: &Shell, index: usize) -> PostId {
        shell
            .model()
            .and_then(|model| model.post_at(index))
            .expect("post")
            .id
    }

    #[test]
    fn ambilight_due_throttles_within_a_session() {
        let live = live(11, (7, 3), 10.0, [0, 180, 0, 255]);
        assert!(!ambilight_due(Some(&live), 10.5, 11, (7, 3)), "same frame");
        assert!(
            !ambilight_due(Some(&live), 10.05, 11, (7, 4)),
            "a newer frame inside the window waits"
        );
        assert!(
            ambilight_due(Some(&live), 10.11, 11, (7, 4)),
            "past the window is due"
        );
        assert!(
            ambilight_due(Some(&live), 10.01, 12, (7, 4)),
            "a new post is immediate"
        );
        assert!(
            ambilight_due(Some(&live), 10.01, 11, (9, 1)),
            "a new session (same post) is immediate"
        );
        assert!(ambilight_due(None, 0.0, 11, (7, 1)), "no sample yet");

        assert_eq!(
            ambilight_pending_wake(Some(&live), 11, (7, 4)),
            Some(10.0 + AMBIENT_VIDEO_INTERVAL_SECS),
            "a throttled newer frame arms one wake"
        );
        assert_eq!(ambilight_pending_wake(Some(&live), 11, (7, 3)), None);
        assert_eq!(ambilight_pending_wake(Some(&live), 12, (7, 4)), None);
        assert_eq!(ambilight_pending_wake(None, 11, (7, 4)), None);
    }

    #[test]
    fn ambilight_settled_requires_an_idle_integer_page_and_no_dismiss() {
        let mut pager = Pager::new();
        pager.set_count(3);
        pager.set_width(100.0);
        let mut dismiss = Dismiss::default();
        assert!(ambilight_settled(&pager, &dismiss), "idle at page 0");

        pager.begin_drag(Point::new(50.0, 0.0));
        assert!(!ambilight_settled(&pager, &dismiss), "dragging pauses");
        pager.jump_to(1.0);
        assert!(ambilight_settled(&pager, &dismiss), "settled on page 1");

        pager.jump_to(0.5);
        assert!(
            !ambilight_settled(&pager, &dismiss),
            "a fractional idle page waits"
        );
        pager.jump_to(1.0);
        assert!(pager.animate_to(2.0, false));
        assert!(!ambilight_settled(&pager, &dismiss), "settling pauses");

        pager.jump_to(1.0);
        dismiss.begin(800.0, true);
        assert!(
            !ambilight_settled(&pager, &dismiss),
            "a dismiss drag pauses"
        );
        dismiss.reset();
        assert!(ambilight_settled(&pager, &dismiss), "back at rest");
    }

    #[test]
    fn a_live_frame_replaces_the_poster_and_an_identical_frame_holds() {
        let env = TestEnv::new("ambilight-live-frame");
        let mut shell = env.shell_with_posts(3);
        let id = post_id(&shell, 0);
        solid_detail_image(&mut shell, 0, [220, 30, 30, 255]);
        shell.open_detail(0);
        let poster = centre(&shell);
        assert!(
            poster[0] > poster[1] && poster[0] > poster[2],
            "poster red (washed): {poster:?}"
        );

        shell.ui.now = 10.0;
        assert!(
            shell.update_live_ambient(10.0, id, (7, 1), sampled([0, 180, 0, 255]), true),
            "the first frame changes the live image"
        );
        assert!(shell.refresh_detail_ambient(), "the blend rebuilds once");
        let green = centre(&shell);
        assert!(
            green[1] > green[0] && green[1] > green[2],
            "live green (washed): {green:?}"
        );

        // Same picture, newer sequence (a paused frame re-render): sampled
        // signature advances but the texture must not swap.
        assert!(
            !shell.update_live_ambient(10.2, id, (7, 2), sampled([0, 180, 0, 255]), true),
            "an identical frame is not a change"
        );
        assert!(
            !shell.refresh_detail_ambient(),
            "no flicker swap for the same frame"
        );
        assert_eq!(centre(&shell), green);

        // Inside the throttle window the next colour waits, with one wake.
        assert!(
            !shell.update_live_ambient(10.25, id, (7, 3), sampled([30, 30, 220, 255]), true),
            "throttled"
        );
        let due = shell
            .detail_ambient_wake_due(10.25)
            .expect("a throttled frame arms its wake");
        assert!(
            (due.as_secs_f64() - 0.05).abs() < 1e-6,
            "due at the window edge: {due:?}"
        );
        assert_eq!(centre(&shell), green, "still green until the window opens");

        assert!(
            shell.update_live_ambient(10.31, id, (7, 3), sampled([30, 30, 220, 255]), true),
            "due now"
        );
        // The new sample cross-blends from the displayed frame instead of
        // swapping: at the blend start the texture is still green, in the
        // middle it mixes, and at the end it promotes to plain blue.
        shell.ui.now = 10.31;
        assert!(
            shell.refresh_detail_ambient(),
            "the blend rebuilds at its start"
        );
        assert_eq!(
            centre(&shell),
            green,
            "the blend starts from the displayed frame"
        );
        shell.ui.now = 10.31 + AMBIENT_BLEND_SECS / 2.0;
        assert!(shell.refresh_detail_ambient(), "mid-blend rebuilds");
        let mid = centre(&shell);
        assert!(
            mid[1] > mid[0] && mid[2] > mid[0],
            "mid-blend mixes green into blue (washed): {mid:?}"
        );
        shell.ui.now = 10.31 + AMBIENT_BLEND_SECS;
        assert!(shell.refresh_detail_ambient(), "promotion rebuilds once");
        let blue = centre(&shell);
        assert!(
            blue[2] > blue[0] && blue[2] > blue[1],
            "live blue (washed): {blue:?}"
        );
        assert!(
            shell.detail.ambient.live_blend.is_none(),
            "the finished blend promotes and clears"
        );
        assert!(!shell.refresh_detail_ambient(), "at rest again");
    }

    #[test]
    fn a_pager_drag_pauses_live_updates_until_the_settle_lands() {
        let env = TestEnv::new("ambilight-pager-pause");
        let mut shell = env.shell_with_posts(3);
        let id = post_id(&shell, 0);
        solid_detail_image(&mut shell, 0, [220, 30, 30, 255]);
        shell.open_detail(0);
        shell.ui.now = 10.0;
        assert!(shell.update_live_ambient(10.0, id, (7, 1), sampled([0, 180, 0, 255]), true));
        assert!(shell.refresh_detail_ambient());

        shell.detail.pager.set_width(1280.0);
        shell.detail.pager.begin_drag(Point::new(640.0, 400.0));
        assert!(shell.detail.pager.drag(Point::new(540.0, 400.0)));
        let mid_drag = ambilight_settled(&shell.detail.pager, &shell.detail.dismiss);
        assert!(!mid_drag, "the drag gate is closed");
        assert!(
            !shell.update_live_ambient(10.5, id, (7, 2), sampled([30, 30, 220, 255]), mid_drag),
            "no sampling mid-drag"
        );
        assert_eq!(
            shell.detail.ambient.live.as_ref().expect("live").sig,
            (7, 1),
            "the sampled frame is untouched mid-drag"
        );

        // Release back to page 0 and let the settle finish.
        assert!(shell.detail.pager.cancel(false));
        for _ in 0..300 {
            if !shell.detail.pager.tick(Duration::from_millis(16), false) {
                break;
            }
        }
        assert!(
            ambilight_settled(&shell.detail.pager, &shell.detail.dismiss),
            "settled again"
        );
        assert!(
            shell.update_live_ambient(
                11.0,
                id,
                (7, 2),
                sampled([30, 30, 220, 255]),
                ambilight_settled(&shell.detail.pager, &shell.detail.dismiss),
            ),
            "sampling resumes after the settle"
        );
        shell.ui.now = 11.0;
        assert!(shell.refresh_detail_ambient());
        let pre_blend = centre(&shell);
        assert!(
            pre_blend[1] > pre_blend[2],
            "the post-settle sample blends in from green instead of swapping: {pre_blend:?}"
        );
        shell.ui.now = 11.0 + AMBIENT_BLEND_SECS;
        assert!(shell.refresh_detail_ambient());
        let blue = centre(&shell);
        assert!(
            blue[2] > blue[0] && blue[2] > blue[1],
            "live blue after settle and blend: {blue:?}"
        );
    }

    #[test]
    fn paging_to_an_image_post_stops_live_updates() {
        let env = TestEnv::new("ambilight-page-away");
        let mut shell = env.shell_with_posts(3);
        let video_id = post_id(&shell, 0);
        solid_detail_image(&mut shell, 0, [220, 30, 30, 255]);
        solid_detail_image(&mut shell, 1, [30, 30, 220, 255]);
        shell.open_detail(0);
        shell.ui.now = 10.0;
        assert!(shell.update_live_ambient(10.0, video_id, (7, 1), sampled([0, 180, 0, 255]), true));

        shell.jump_detail(1);
        let image = centre(&shell);
        assert!(
            image[2] > image[0] && image[2] > image[1],
            "the image post shows its poster: {image:?}"
        );

        // The desktop wrapper only samples when the session owns the
        // current post; off that post nothing updates the live image and
        // the displayed ambient is the image post's own source.
        assert!(
            !shell.update_live_ambient(11.0, video_id, (7, 2), sampled([255, 255, 0, 255]), false),
            "not eligible off the video post"
        );
        assert!(
            !shell.refresh_detail_ambient(),
            "page 1 ambient is unchanged"
        );
        assert_eq!(centre(&shell), image);
    }

    #[test]
    fn live_blend_t_scales_clamps_and_starts_at_zero() {
        assert_eq!(live_blend_t(10.0, 9.0), 0, "before the start");
        assert_eq!(live_blend_t(10.0, 10.0), 0, "at the start");
        let mid = live_blend_t(10.0, 10.0 + AMBIENT_BLEND_SECS / 2.0);
        assert!((i32::from(mid) - 127).abs() <= 1, "halfway is ~127: {mid}");
        assert_eq!(
            live_blend_t(10.0, 10.0 + AMBIENT_BLEND_SECS),
            255,
            "at the end"
        );
        assert_eq!(live_blend_t(10.0, 99.0), 255, "past the end clamps");
        let mut previous = 0u8;
        for step in 0..=20 {
            let t = live_blend_t(10.0, 10.0 + AMBIENT_BLEND_SECS * f64::from(step) / 20.0);
            assert!(t >= previous, "monotonic at step {step}");
            previous = t;
        }
    }

    #[test]
    fn an_identical_sample_mid_blend_keeps_the_running_blend() {
        let env = TestEnv::new("ambilight-blend-identical");
        let mut shell = env.shell_with_posts(3);
        let id = post_id(&shell, 0);
        shell.open_detail(0);
        shell.ui.now = 10.0;
        assert!(shell.update_live_ambient(10.0, id, (7, 1), sampled([0, 180, 0, 255]), true));
        assert!(shell.refresh_detail_ambient());
        assert!(
            shell.detail.ambient.live_blend.is_none(),
            "the first sample lands instantly, no blend"
        );
        assert!(shell.update_live_ambient(10.2, id, (7, 2), sampled([30, 30, 220, 255]), true));
        assert_eq!(
            shell
                .detail
                .ambient
                .live_blend
                .as_ref()
                .expect("blending")
                .started_at,
            10.2
        );
        // Same picture as the blend target, newer sequence: the guard
        // holds and the running blend is not restarted.
        assert!(
            !shell.update_live_ambient(10.31, id, (7, 3), sampled([30, 30, 220, 255]), true),
            "identical to the target"
        );
        assert_eq!(
            shell
                .detail
                .ambient
                .live_blend
                .as_ref()
                .expect("still blending")
                .started_at,
            10.2,
            "the blend keeps its original start"
        );
        shell.ui.now = 10.2 + AMBIENT_BLEND_SECS;
        assert!(
            shell.refresh_detail_ambient(),
            "the blend completes on schedule"
        );
        let blue = centre(&shell);
        assert!(
            blue[2] > blue[0] && blue[2] > blue[1],
            "live blue: {blue:?}"
        );
        assert!(shell.detail.ambient.live_blend.is_none(), "promoted");
    }

    #[test]
    fn a_new_sample_mid_blend_retargets_from_the_displayed_mix_without_a_jump() {
        let env = TestEnv::new("ambilight-blend-retarget");
        let mut shell = env.shell_with_posts(3);
        let id = post_id(&shell, 0);
        shell.open_detail(0);
        shell.ui.now = 10.0;
        assert!(shell.update_live_ambient(10.0, id, (7, 1), sampled([0, 180, 0, 255]), true));
        assert!(shell.refresh_detail_ambient());
        assert!(shell.update_live_ambient(10.2, id, (7, 2), sampled([30, 30, 220, 255]), true));
        shell.ui.now = 10.32;
        assert!(
            shell.refresh_detail_ambient(),
            "the green->blue blend rebuilds"
        );
        let displayed = centre(&shell);
        // Scene cuts again before the blend finishes: the new blend must
        // start from the mix on screen at 10.32, not jump back to green.
        assert!(shell.update_live_ambient(10.32, id, (7, 3), sampled([220, 200, 30, 255]), true));
        assert!(
            shell.refresh_detail_ambient(),
            "the retarget rebuilds at t=0"
        );
        let after = centre(&shell);
        for channel in 0..3 {
            assert!(
                (i32::from(after[channel]) - i32::from(displayed[channel])).abs() <= 2,
                "no jump at the retarget (channel {channel}): {displayed:?} -> {after:?}"
            );
        }
        shell.ui.now = 10.32 + AMBIENT_BLEND_SECS;
        assert!(shell.refresh_detail_ambient());
        let yellow = centre(&shell);
        assert!(
            yellow[0] > yellow[2] && yellow[1] > yellow[2],
            "the retargeted blend lands on the new sample: {yellow:?}"
        );
    }

    #[test]
    fn a_pager_drag_folds_the_running_blend_into_the_base() {
        let env = TestEnv::new("ambilight-blend-fold");
        let mut shell = env.shell_with_posts(3);
        let id = post_id(&shell, 0);
        shell.open_detail(0);
        shell.ui.now = 10.0;
        assert!(shell.update_live_ambient(10.0, id, (7, 1), sampled([0, 180, 0, 255]), true));
        assert!(shell.refresh_detail_ambient());
        assert!(shell.update_live_ambient(10.2, id, (7, 2), sampled([30, 30, 220, 255]), true));
        shell.ui.now = 10.27;
        assert!(shell.refresh_detail_ambient(), "mid-blend rebuilds");

        shell.detail.pager.set_width(1280.0);
        shell.detail.pager.begin_drag(Point::new(640.0, 400.0));
        assert!(shell.detail.pager.drag(Point::new(540.0, 400.0)));
        shell.ui.now = 10.30;
        assert!(
            shell.refresh_detail_ambient(),
            "the fold rebuilds for the drag"
        );
        assert!(
            shell.detail.ambient.live_blend.is_none(),
            "the pager owns the blend now"
        );
        let folded = centre(&shell);
        assert!(
            folded[2] > folded[1] && folded[1] > folded[0] && folded[1] > 10,
            "the base is the mix at fold time (mostly blue, green still in it): {folded:?}"
        );

        assert!(shell.detail.pager.cancel(false));
        for _ in 0..300 {
            if !shell.detail.pager.tick(Duration::from_millis(16), false) {
                break;
            }
        }
        assert!(ambilight_settled(
            &shell.detail.pager,
            &shell.detail.dismiss
        ));
        shell.ui.now = 10.40;
        // No rebuild is owed here: the next post has no ambient source, so
        // the pager fraction was held at 0 in the key throughout the drag
        // and the fold already painted the base. The texture is the fold.
        shell.refresh_detail_ambient();
        assert_eq!(
            centre(&shell),
            folded,
            "the folded mix survives the round trip"
        );

        // The next sample blends from the folded mix, not from blue.
        assert!(shell.update_live_ambient(
            11.0,
            id,
            (7, 3),
            sampled([220, 200, 30, 255]),
            ambilight_settled(&shell.detail.pager, &shell.detail.dismiss),
        ));
        shell.ui.now = 11.0;
        assert!(shell.refresh_detail_ambient());
        assert_eq!(
            centre(&shell),
            folded,
            "the new blend starts at the folded mix"
        );
        shell.ui.now = 11.0 + AMBIENT_BLEND_SECS;
        assert!(shell.refresh_detail_ambient());
        let yellow = centre(&shell);
        assert!(
            yellow[0] > yellow[2] && yellow[1] > yellow[2],
            "the blend from the fold lands on yellow: {yellow:?}"
        );
    }

    #[test]
    fn wake_due_ticks_at_frame_cadence_while_blending_and_stops_at_rest() {
        let env = TestEnv::new("ambilight-blend-wake");
        let mut shell = env.shell_with_posts(3);
        let id = post_id(&shell, 0);
        shell.open_detail(0);
        shell.ui.now = 10.0;
        assert!(shell.update_live_ambient(10.0, id, (7, 1), sampled([0, 180, 0, 255]), true));
        assert_eq!(
            shell.detail_ambient_wake_due(10.0),
            None,
            "no blend, no wake"
        );
        assert!(shell.update_live_ambient(10.2, id, (7, 2), sampled([30, 30, 220, 255]), true));
        let due = shell
            .detail_ambient_wake_due(10.2)
            .expect("a running blend arms frame-cadence wakes");
        assert!(
            due > Duration::ZERO && due <= Duration::from_secs_f64(AMBIENT_BLEND_FRAME_SECS + 1e-9),
            "one frame tick: {due:?}"
        );
        shell.ui.now = 10.2 + AMBIENT_BLEND_SECS;
        assert!(shell.refresh_detail_ambient(), "promotion");
        assert_eq!(
            shell.detail_ambient_wake_due(10.2 + AMBIENT_BLEND_SECS),
            None,
            "promoted: no wake left"
        );
    }
}
