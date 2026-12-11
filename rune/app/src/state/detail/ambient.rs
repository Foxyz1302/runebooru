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
use crate::state::Shell;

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
