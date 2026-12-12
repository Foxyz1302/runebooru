//! `VirtualItems` adapter for the windowed grid. It owns no state; it reads the same `Rc` cells
//! the shell mutates and mounts only the tiles inside the scroll band.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;

use leafbooru_core::models::PostId;
use rune::tok;
use rune::{AnimationControl, El, Image, ImageCache, VirtualItems, Waker, el};

use crate::detail::media::GRID_ANIMATED_STREAM_BYTES;
use crate::grid::drag::DragScroll;
use crate::grid::layout::{self, Band};
use crate::grid::tile::{Tile, TileState};

use super::tile::tile_el;

pub(crate) struct GridItems {
    tiles: Rc<RefCell<Vec<Tile>>>,
    images: Rc<RefCell<HashMap<PostId, Image>>>,
    lru: Rc<RefCell<VecDeque<PostId>>>,
    cache: Rc<ImageCache>,
    offset: Rc<Cell<f32>>,
    viewport: Rc<Cell<f32>>,
    scale: Rc<Cell<f32>>,
    version: Rc<Cell<u64>>,
    active: Rc<Cell<Option<usize>>>,
    keyboard_focus: Rc<Cell<bool>>,
    highlight_id: Rc<Cell<Option<PostId>>>,
    highlight_reduced: Rc<Cell<bool>>,
    drag: Rc<DragScroll>,
    thumb_fade_pending: Rc<RefCell<std::collections::HashSet<PostId>>>,
    thumb_fade: Rc<Cell<bool>>,
    /// Animated band tiles decode motion-capable only while this is on
    /// (Settings: `animate_thumbs`); off is the first-frame still tier.
    animate_thumbs: Rc<Cell<bool>>,
    thumb_built: Rc<RefCell<std::collections::HashSet<PostId>>>,
    thumb_withheld: Rc<RefCell<std::collections::HashSet<PostId>>>,
    thumb_wake: Rc<RefCell<Option<Waker>>>,
    /// Shared band animation transport (see `GridState::band_anim_control`).
    band_anim_control: AnimationControl,
    band_anim_paused: Rc<Cell<bool>>,
    /// Decaying peak of per-event scroll deltas, the gate's velocity signal.
    scroll_peak: Cell<f32>,
    no_overlays: Rc<Cell<bool>>,
    rounded_tiles: Rc<Cell<bool>>,
    band: Cell<Band>,
    theme: tok::Theme,
    gutter: Cell<f32>,
    tile_width: Cell<f32>,
}

impl GridItems {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        tiles: Rc<RefCell<Vec<Tile>>>,
        images: Rc<RefCell<HashMap<PostId, Image>>>,
        lru: Rc<RefCell<VecDeque<PostId>>>,
        cache: Rc<ImageCache>,
        offset: Rc<Cell<f32>>,
        viewport: Rc<Cell<f32>>,
        scale: Rc<Cell<f32>>,
        version: Rc<Cell<u64>>,
        active: Rc<Cell<Option<usize>>>,
        keyboard_focus: Rc<Cell<bool>>,
        highlight_id: Rc<Cell<Option<PostId>>>,
        highlight_reduced: Rc<Cell<bool>>,
        drag: Rc<DragScroll>,
        thumb_fade_pending: Rc<RefCell<std::collections::HashSet<PostId>>>,
        thumb_fade: Rc<Cell<bool>>,
        animate_thumbs: Rc<Cell<bool>>,
        thumb_built: Rc<RefCell<std::collections::HashSet<PostId>>>,
        thumb_withheld: Rc<RefCell<std::collections::HashSet<PostId>>>,
        thumb_wake: Rc<RefCell<Option<Waker>>>,
        band_anim_control: AnimationControl,
        band_anim_paused: Rc<Cell<bool>>,
        no_overlays: Rc<Cell<bool>>,
        rounded_tiles: Rc<Cell<bool>>,
        gutter: f32,
        tile_width: f32,
    ) -> Self {
        Self {
            tiles,
            images,
            lru,
            cache,
            offset,
            viewport,
            scale,
            version,
            active,
            keyboard_focus,
            highlight_id,
            highlight_reduced,
            drag,
            thumb_fade_pending,
            thumb_fade,
            animate_thumbs,
            thumb_built,
            thumb_withheld,
            thumb_wake,
            band_anim_control,
            band_anim_paused,
            scroll_peak: Cell::new(0.0),
            no_overlays,
            rounded_tiles,
            band: Cell::new(Band::default()),
            theme: tok::theme(true),
            gutter: Cell::new(gutter),
            tile_width: Cell::new(tile_width),
        }
    }

    pub(crate) fn set_metrics(&self, gutter: f32, tile_width: f32) {
        self.gutter.set(gutter);
        self.tile_width.set(tile_width);
    }

    /// Scroll input. Called from `on_scroll_offset`; updates the offset and
    /// viewport cells and bumps the version only when the mounted band moves.
    /// Also drives the animated-band velocity gate: a per-event delta peak
    /// above `BAND_ANIM_PAUSE_PT` pauses the shared band transport (tiles
    /// freeze on their current frame instead of uploading new frames
    /// mid-fling); the peak decays per event, so slowing down resumes
    /// playback here, and poll's settle timer covers a dead stop (no more
    /// events). Transport calls need no rebuild: mounted controlled tiles
    /// pick the new state up on the next presented frame.
    pub(crate) fn scrolled(&self, offset: f32, viewport: f32) -> bool {
        let delta = (offset - self.offset.get()).abs();
        self.offset.set(offset);
        self.viewport.set(viewport);
        let peak = (self.scroll_peak.get() * 0.75).max(delta);
        self.scroll_peak.set(peak);
        if self.band_anim_paused.get() {
            if peak <= crate::state::BAND_ANIM_PAUSE_PT {
                self.band_anim_paused.set(false);
                self.band_anim_control.play();
            }
        } else if peak > crate::state::BAND_ANIM_PAUSE_PT {
            self.band_anim_paused.set(true);
            self.band_anim_control.pause();
        }
        self.refresh_band()
    }

    /// Recompute the mounted band; returns whether it changed. Called after
    /// layout and on the first frame.
    pub(crate) fn refresh_band(&self) -> bool {
        let band = {
            let tiles = self.tiles.borrow();
            layout::band(&tiles, self.offset.get(), self.viewport.get())
        };
        if band != self.band.get() {
            self.band.set(band);
            self.bump();
            true
        } else {
            false
        }
    }

    fn bump(&self) {
        self.version.set(self.version.get().wrapping_add(1));
    }

    fn image_for(&self, tile: &Tile) -> Option<Image> {
        if tile.state != TileState::Ready {
            return None;
        }
        let path = tile.thumb_path.as_ref()?;
        if let Some(image) = self.images.borrow().get(&tile.id).cloned() {
            // A cached motion-capable handle must not keep advancing
            // after the setting goes off (the toggle clears the map,
            // but a cell flipped without it re-decodes here too).
            if self.animate_thumbs.get() || !image.is_animated() {
                return Some(image);
            }
        }
        // Animated-classified tiles decode through Rune's scaled-animation
        // path while `animate_thumbs` is on: plain `file_scaled` keeps
        // frame 0 only, while opting into streaming over the grid budget
        // keeps the motion (eager for small thumb animations, streamed
        // for large ones) in the mounted band. With the setting off every
        // tile takes the still tier — the pre-animated-band decode. A
        // still preview under an animated classification decodes as a
        // still either way. The poll frame pump wakes on the decoded
        // image's own `is_animated()`. Both paths carry the raised source
        // budget so an oversized thumb-fallback source downscales instead
        // of failing.
        let image = if tile.animated && self.animate_thumbs.get() {
            self.cache.file_scaled_with_limits(
                path,
                self.tile_width.get(),
                self.scale.get(),
                crate::detail::media::detail_source_limits()
                    .with_stream_animations_over(GRID_ANIMATED_STREAM_BYTES),
            )
        } else {
            self.cache.file_scaled_with_limits(
                path,
                self.tile_width.get(),
                self.scale.get(),
                crate::detail::media::detail_source_limits(),
            )
        };
        self.images.borrow_mut().insert(tile.id, image.clone());
        let mut lru = self.lru.borrow_mut();
        if let Some(position) = lru.iter().position(|id| *id == tile.id) {
            lru.remove(position);
        }
        lru.push_back(tile.id);
        Some(image)
    }
}

/// Virtual item key for a tile. `selected` is part of the key so the previous
/// and the new active tile remount when the active descendant moves (staying
/// virtual items keep their old subtree). Thumbnail state is deliberately
/// not part of the key: a loading tile that becomes ready keeps its card
/// mounted, so the image wrapper mounts under it and can fade in instead
/// of the whole tile remounting (virtual remounts land instantly). The
/// version bump on every state change still rebuilds the mounted items.
pub(crate) fn key_for(tile: &Tile, selected: bool) -> String {
    let mark = if selected { "-s" } else { "" };
    format!("tile-{}-{}{mark}", tile.id, tile.revision)
}

fn id_from_key(key: &str) -> Option<PostId> {
    key.strip_prefix("tile-")?.split('-').next()?.parse().ok()
}

impl VirtualItems for GridItems {
    fn version(&self) -> u64 {
        self.version.get()
    }

    fn keys(&self) -> Vec<String> {
        let tiles = self.tiles.borrow();
        if tiles.is_empty() {
            return Vec::new();
        }
        let mut band = self.band.get();
        if band.first >= band.last {
            band = layout::band(&tiles, self.offset.get(), self.viewport.get());
        }
        let first = band.first.min(tiles.len());
        let last = band.last.min(tiles.len()).max(first);
        let active = self.active.get();
        tiles[first..last]
            .iter()
            .enumerate()
            .map(|(offset, tile)| key_for(tile, active == Some(first + offset)))
            .collect()
    }

    fn build(&self, key: &str) -> El {
        let Some(id) = id_from_key(key) else {
            return el().key(key);
        };
        let (position, total, tile, image) = {
            let tiles = self.tiles.borrow();
            let Some(position) = tiles.iter().position(|tile| tile.id == id) else {
                return el().key(key);
            };
            let tile = tiles[position].clone();
            let image = self.image_for(&tile);
            (position, tiles.len(), tile, image)
        };
        let selected = self.keyboard_focus.get() && self.active.get() == Some(position);
        let highlighted = self.highlight_id.get() == Some(tile.id);
        // Consume a claimed first-appearance fade when its image mounts.
        // A tile ready before its first build (a stack-pop restore whose
        // cached thumbnails drain before the card mounts, or a prefetched
        // tile) would mount the whole virtual subtree `Initial` and land
        // whole — no entrance can play. Withhold the image on that first
        // build instead: the card mounts Loading, poll releases next tick
        // (`poll_thumb_release`), and the wrapper mounts under the present
        // card like the normal first-ready path. Tiles built Loading
        // first keep that path untouched; consumed claims never replay,
        // so scroll-back never re-fades. Failed tiles have no image and
        // never withhold.
        let built_before = self.thumb_built.borrow().contains(&tile.id);
        self.thumb_built.borrow_mut().insert(tile.id);
        let mut shown_image = image.as_ref();
        let image_fade = if self.thumb_fade.get() {
            if image.is_some()
                && !built_before
                && self.thumb_fade_pending.borrow().contains(&tile.id)
            {
                self.thumb_withheld.borrow_mut().insert(tile.id);
                if let Some(wake) = self.thumb_wake.borrow().clone() {
                    wake();
                }
                shown_image = None;
                Some(false)
            } else if image.is_some() {
                Some(self.thumb_fade_pending.borrow_mut().remove(&tile.id))
            } else {
                Some(false)
            }
        } else {
            None
        };
        // Animated band tiles paint through the shared band transport so
        // the velocity gate can freeze/resume every tile at once; still
        // previews under an animated classification keep the plain
        // zero-overhead handle (a control on a still buys nothing).
        let pixels = shown_image.map(|image| {
            if tile.animated && self.animate_thumbs.get() && image.is_animated() {
                image.controlled(&self.band_anim_control)
            } else {
                image.pixels().clone()
            }
        });
        tile_el(
            &tile,
            position,
            total,
            selected,
            highlighted,
            self.highlight_reduced.get(),
            pixels.as_ref(),
            image_fade,
            &self.theme,
            self.gutter.get(),
            Rc::clone(&self.drag),
            self.no_overlays.get(),
            self.rounded_tiles.get(),
        )
    }

    fn mount_budget(&self) -> Option<usize> {
        Some(24)
    }

    fn mount_priority(&self, key: &str) -> f32 {
        let Some(id) = id_from_key(key) else {
            return f32::MAX;
        };
        let tiles = self.tiles.borrow();
        let Some(tile) = tiles.iter().find(|tile| tile.id == id) else {
            return f32::MAX;
        };
        let center = self.offset.get() + self.viewport.get() * 0.5;
        (tile.rect.y + tile.rect.height * 0.5 - center).abs()
    }
}
