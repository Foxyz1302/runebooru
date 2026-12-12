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

use leafbooru_core::models::PostId;
use rune::{Image, Pixels};

use crate::detail::ambient::{self, AMBIENT_SIZE, AmbientImage};
use crate::detail::dismiss::{Dismiss, DismissPhase};
use crate::detail::pager::{Pager, PagerPhase};
use crate::state::Shell;

use super::VideoState;

/// How far the pager page may sit from the settled integer page and still
/// count as settled for the clone-blur ambience gate.
const SETTLED_PAGE_EPS: f32 = 1e-3;

/// The clone-blur glow is only allowed on a settled current page: the
/// pager is idle at an integer page (not dragging, not settling, not
/// parked mid-page by a jump) and no dismiss gesture owns the page.
/// While either moves, the poster ambient blend (driven by the pager
/// fraction) owns the background and the clone hides.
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
}

pub(crate) struct DetailAmbient {
    sources: HashMap<PostId, AmbientImage>,
    /// Handles whose 64 px decode is still in flight. Keeping them alive keeps
    /// the cache request alive; `to_rgba` is retried when the cache wakes.
    pending: HashMap<PostId, Image>,
    failed: HashSet<PostId>,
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
        self.key = None;
    }
}

impl Shell {
    /// Whether the GPU clone-blur glow may show behind `post`'s video: the
    /// ambience setting is on, `post` is the settled current detail post,
    /// playback state is Playing/Paused/Ended, and its session has a
    /// frame. The view duplicates the front video element (same `Pixels`
    /// handle on desktop, same `NativeSurface` on Android) enlarged about
    /// the video centre with `El::blur` behind it; no CPU sampling.
    pub(crate) fn ambilight_clone_visible(&self, post: PostId) -> bool {
        if !self.video_ambience() {
            return false;
        }
        if self.current_detail_id() != Some(post) {
            return false;
        }
        if !ambilight_settled(&self.detail.pager, &self.detail.dismiss) {
            return false;
        }
        if !matches!(
            self.detail.video_state,
            VideoState::Playing | VideoState::Paused | VideoState::Ended
        ) {
            return false;
        }
        matches!(&self.detail.video, Some((id, session)) if *id == post && session.has_frame())
    }

    /// Rebuild the ambient texture when the (base, next, quantized t) key
    /// changes. Called from `poll` while the detail page is open, so a drag or
    /// settle updates per frame and a resting page costs a key comparison.
    pub(crate) fn refresh_detail_ambient(&mut self) -> bool {
        if self.page != crate::state::Page::Detail {
            return false;
        }
        if !self.detail_background() {
            return self.clear_detail_ambient();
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

        let mut t_q = (t * 255.0).round() as u8;
        self.ensure_detail_ambient_source(base);
        if next != base {
            self.ensure_detail_ambient_source(next);
        }
        let base_ready = self.detail.ambient.sources.contains_key(&base);
        let next_ready = next != base && self.detail.ambient.sources.contains_key(&next);
        // A held base makes t irrelevant; a next-only page fades from black.
        if base_ready && !next_ready {
            t_q = 0;
        }
        let key = AmbientKey {
            base,
            next,
            t: t_q,
            base_ready,
            next_ready,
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
        let painted = match (
            self.detail.ambient.sources.get(&base),
            self.detail.ambient.sources.get(&next),
        ) {
            (Some(base), Some(next)) => ambient::render(Some(base), Some(next), t_q, &mut scratch),
            (Some(base), None) => ambient::render(Some(base), None, t_q, &mut scratch),
            (None, Some(next)) => ambient::render(None, Some(next), t_q, &mut scratch),
            (None, None) => false,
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
    use crate::detail::pager::Point;
    use crate::tests::TestEnv;

    use super::*;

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
    fn clone_gate_needs_toggle_settled_current_post_and_a_session_frame() {
        let env = TestEnv::new("ambilight-clone-gate");
        let mut shell = env.shell_with_posts(3);
        let id = post_id(&shell, 0);
        shell.open_detail(0);
        // No session at all: hidden regardless of the other gates.
        assert!(
            !shell.ambilight_clone_visible(id),
            "no session, no clone"
        );
        assert!(
            !shell.ambilight_clone_visible(id + 1),
            "a non-current post never clones"
        );

        // Toggle off hides it even with everything else in place (the
        // session below is absent, so this pins the toggle short-circuit
        // order only as far as the observable result goes).
        shell
            .model()
            .expect("model")
            .settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .video_ambience = false;
        assert!(!shell.ambilight_clone_visible(id), "toggle off, no clone");
    }

    #[test]
    fn poster_ambient_survives_without_any_live_sampling() {
        let env = TestEnv::new("ambilight-poster-only");
        let mut shell = env.shell_with_posts(3);
        solid_detail_image(&mut shell, 0, [220, 30, 30, 255]);
        solid_detail_image(&mut shell, 1, [30, 30, 220, 255]);
        shell.open_detail(0);
        let poster = centre(&shell);
        assert!(
            poster[0] > poster[1] && poster[0] > poster[2],
            "poster red (washed): {poster:?}"
        );
        assert!(!shell.refresh_detail_ambient(), "at rest, no rebuild");

        shell.jump_detail(1);
        let image = centre(&shell);
        assert!(
            image[2] > image[0] && image[2] > image[1],
            "the image post shows its own poster: {image:?}"
        );
        assert!(
            !shell.refresh_detail_ambient(),
            "page 1 ambient is unchanged"
        );
        assert_eq!(centre(&shell), image);
    }
}
