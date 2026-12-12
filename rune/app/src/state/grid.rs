//! Grid state and the search, paging and thumbnail methods that drive it.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::time::Duration;

use leafbooru_core::models::{PostId, SearchQuery};
use rune::{AnimationControl, Image, ImageCache, Tx, Waker};

use crate::grid::drag::DragScroll;
use crate::grid::layout::{self, Band, GridMode, GridSpec, NearEndLatch};
use crate::grid::thumbs::ThumbPool;
use crate::grid::tile::{self, Tile, TileState};
use crate::model::SourceChoice;
use crate::util::env::{no_overlays, thumb_log};
use crate::view::grid::items::GridItems;

use super::ContentAnim;
use super::Page;
use super::Shell;
use super::tasks::{MoreAnswer, SearchAnswer};

/// How long the return ring stays at full strength after leaving detail
/// (its fade-out plays on expiry). Poll-ticked like the toast deadline:
/// ~0.9 s clearly visible, ~1.5 s total presence with the exit fade.
pub(crate) const RETURN_HIGHLIGHT_SECS: f64 = 0.9;
/// Return-ring entrance curve (see `view::grid::tile`).
pub(crate) const RETURN_HIGHLIGHT_ENTER_SECS: f64 = 0.08;
/// Return-ring exit curve; the accent fill flash decays across it.
pub(crate) const RETURN_HIGHLIGHT_EXIT_SECS: f64 = 0.6;

/// Per-scroll-event offset delta (pt) above which animated band thumbnails
/// pause: at 120 Hz that is ~360 pt/s, well under any fling and above a
/// slow deliberate drag. The peak decays per event, so playback resumes on
/// its own once the scroll slows; a full stop resumes via poll's settle
/// timer ([`BAND_ANIM_SETTLE_SECS`]).
pub(crate) const BAND_ANIM_PAUSE_PT: f32 = 3.0;
/// How long the grid offset must sit still (poll clock) before paused band
/// animation resumes after a stop with no further scroll events.
pub(crate) const BAND_ANIM_SETTLE_SECS: f64 = 0.15;

pub(crate) struct GridState {
    pub(crate) tiles: Rc<RefCell<Vec<Tile>>>,
    /// `PostId -> tiles` position, maintained on rebuild and append for O(1)
    /// detail lookups (preview/neighbour/animated flag).
    pub(crate) tile_index: HashMap<PostId, usize>,
    pub(crate) content_height: Rc<Cell<f32>>,
    /// Measured scroll viewport width; 0 until the first layout report.
    pub(crate) viewport_width: f32,
    pub(crate) spec: GridSpec,
    pub(crate) mode: GridMode,
    pub(crate) viewport_height: Rc<Cell<f32>>,
    pub(crate) images: Rc<RefCell<HashMap<PostId, Image>>>,
    pub(crate) lru: Rc<RefCell<VecDeque<PostId>>>,
    pub(crate) pending: RefCell<HashSet<PostId>>,
    pub(crate) failed: RefCell<HashSet<PostId>>,
    /// Fade thumbnails in when they first become ready (Settings:
    /// `thumb_fade`). Shared with the virtual item builder.
    pub(crate) thumb_fade: Rc<Cell<bool>>,
    /// Decode animated-classified band tiles motion-capable and advance
    /// them (Settings: `animate_thumbs`). Off decodes the first frame
    /// only through the still tier; the scroll-velocity gate below stays
    /// in force either way. Shared with the virtual item builder and the
    /// poll frame-pump gate.
    pub(crate) animate_thumbs: Rc<Cell<bool>>,
    /// Request thumbnails one viewport past the visible area (Settings:
    /// `prefetch_thumbs`). Off requests the mounted band only.
    pub(crate) prefetch_thumbs: Rc<Cell<bool>>,
    /// Posts whose thumbnail begins its one-time fade this search
    /// session, claimed when the thumbnail lands ready. Cleared with the
    /// visible grid on a new search, source switch or stack restore; an
    /// endless scroll grows it by one entry per post shown, the same
    /// bound as the tile list itself.
    pub(crate) seen_thumbs: RefCell<HashSet<PostId>>,
    /// Claimed fades not yet consumed by a tile build. The builder
    /// removes an id when it mounts the fading wrapper, so scroll
    /// remounts and relayouts never replay the fade.
    pub(crate) thumb_fade_pending: Rc<RefCell<HashSet<PostId>>>,
    /// A claimed fade is waiting on this poll's commit; poll marks the
    /// commit animated so poll-driven mounts play their entrance.
    pub(crate) thumb_fade_due: Cell<bool>,
    /// Posts built at least once in this appearance context (cleared with
    /// `seen_thumbs` on every visible-grid reset). A claimed fade whose
    /// tile was never built lands whole when it mounts: Rune mounts a
    /// fresh virtual subtree `Initial`, wrapper included, so no entrance
    /// plays. The builder therefore withholds the image on that first
    /// build (the card mounts Loading) and poll releases it next tick.
    pub(crate) thumb_built: Rc<RefCell<HashSet<PostId>>>,
    /// Claimed fades withheld by a first build, awaiting poll's release
    /// rebuild. Drained by `poll_thumb_release`.
    pub(crate) thumb_withheld: Rc<RefCell<HashSet<PostId>>>,
    /// Host waker mirror for the virtual builder: withholding an image
    /// wakes poll so the release rebuild is prompt. Synced from
    /// `ui.waker` by `grid_view`, like `highlight_reduced`.
    pub(crate) thumb_wake: Rc<RefCell<Option<Waker>>>,
    pub(crate) grid_version: Rc<Cell<u64>>,
    /// Bumped when the disk cache is cleared; thumbnail results from an older
    /// epoch are dropped because their files no longer exist.
    pub(crate) cache_epoch: Rc<Cell<u64>>,
    pub(crate) band: Cell<Band>,
    /// Thumbnail work must re-run even though offset and viewport did not move
    /// (new page, cache clear, sign-in).
    pub(crate) band_dirty: Rc<Cell<bool>>,
    pub(crate) offset: Rc<Cell<f32>>,
    /// Near-end latch and its one-shot due flag, shared with the scroll callback.
    pub(crate) latch: Rc<Cell<NearEndLatch>>,
    pub(crate) near_end_due: Rc<Cell<bool>>,
    /// Effective overlay suppression shared with the virtual builder:
    /// the `LEAFBOORU_NO_OVERLAYS` env ablation OR the `tile_overlays`
    /// setting being off.
    pub(crate) no_overlays: Rc<Cell<bool>>,
    /// Tile corner rounding shared with the virtual builder (Settings:
    /// `rounded_tiles`); off builds tiles at radius 0 with no clip.
    pub(crate) rounded_tiles: Rc<Cell<bool>>,
    pub(crate) thumbs: Option<ThumbPool>,
    pub(crate) cache: Option<Rc<ImageCache>>,
    pub(crate) items: RefCell<Option<Rc<GridItems>>>,
    /// Index of the keyboard/AT active tile, shared with the virtual item
    /// builder. `None` before the first move or press.
    pub(crate) active: Rc<Cell<Option<usize>>>,
    /// Whether keyboard navigation drove `active` last: the focus ring
    /// only paints then, so touch/mouse users don't see a stale outline
    /// on the last-opened tile (or after tapping the background).
    pub(crate) keyboard_focus: Rc<Cell<bool>>,
    /// Shared playback transport for animated band thumbnails: while the
    /// grid scrolls fast every animated tile freezes on its current frame
    /// (no per-frame frame uploads for a dozen GIF/WebPs mid-fling), and
    /// playback resumes when the scroll slows or settles. Tiles attach via
    /// `Image::controlled`; pausing needs no rebuild or re-decode.
    pub(crate) band_anim_control: AnimationControl,
    /// Whether band animation is currently paused by the velocity gate.
    /// Shared with the virtual builder (`GridItems::scrolled` sets it) and
    /// read by poll (settle resume) and the frame pump gate.
    pub(crate) band_anim_paused: Rc<Cell<bool>>,
    /// Poll-side settle tracking for the velocity gate: the offset and the
    /// poll time it last changed at.
    pub(crate) band_anim_last_offset: f32,
    pub(crate) band_anim_last_move_at: f64,
    pub(crate) open_request: Rc<Cell<Option<usize>>>,
    pub(crate) drag: Rc<DragScroll>,
    pub(crate) searching: bool,
    pub(crate) more_loading: bool,
    pub(crate) error: Option<String>,
    pub(crate) guest_capped: bool,
    pub(crate) last_query: String,
    /// Grid offset to restore on return from detail. While detail pages,
    /// this follows the settled detail post (see `follow_offset_for`), so
    /// closing lands where paging stopped.
    pub(crate) saved_grid_offset: f32,
    /// Post anchor for the saved offset; takes precedence over the
    /// pixel value whenever its post is still in the list, so a
    /// restore after a width change lands on the same post.
    pub(crate) saved_grid_anchor: Option<layout::ScrollAnchor>,
    /// Offset captured when detail opened, before any follow. A tag push
    /// from detail snapshots this pre-open grid state, never the followed
    /// position.
    pub(crate) open_grid_offset: f32,
    /// Post whose tile carries the brief return ring after a detail close,
    /// and its poll-clock expiry. Cleared on open, on a new search, and at
    /// expiry in poll.
    pub(crate) highlight_id: Rc<Cell<Option<PostId>>>,
    pub(crate) highlight_reduced: Rc<Cell<bool>>,
    pub(crate) highlight_expires_at: Option<f64>,
    pub(crate) restore_scroll_frames: u8,
    /// Search-content animation epoch/direction: the grid content
    /// element keys on these, so a bump remounts it under its presence
    /// transition. See `search_stack`.
    pub(crate) content_epoch: u64,
    pub(crate) content_dir: ContentAnim,
    /// Animation armed by a push or typed replace, bumped by poll when
    /// that page lands; any other `start_search` disarms it.
    pub(crate) pending_content_anim: Option<ContentAnim>,
    /// One-shot, set by `close_detail`: the next grid-content build
    /// mounts transitionless. Closing detail remounts the grid subtree,
    /// and a fresh mount would otherwise replay the content enter
    /// transition even though no search content changed; the page
    /// crossfade is the animation there. A `Cell` because `grid_view`
    /// builds from `&Shell` and consumes it like the thumbnail fades.
    pub(crate) suppress_next_content_enter: Cell<bool>,
}

impl GridState {
    pub(crate) fn new(
        spec: GridSpec,
        mode: GridMode,
        last_query: String,
        drag_scroll: bool,
        thumb_fade: bool,
        animate_thumbs: bool,
        prefetch_thumbs: bool,
        tile_overlays: bool,
        rounded_tiles: bool,
    ) -> Self {
        let offset = Rc::new(Cell::new(0.0));
        let drag = Rc::new(DragScroll::new(drag_scroll, Rc::clone(&offset)));
        Self {
            tiles: Rc::new(RefCell::new(Vec::new())),
            tile_index: HashMap::new(),
            content_height: Rc::new(Cell::new(0.0)),
            viewport_width: 0.0,
            spec,
            mode,
            viewport_height: Rc::new(Cell::new(0.0)),
            images: Rc::new(RefCell::new(HashMap::new())),
            lru: Rc::new(RefCell::new(VecDeque::new())),
            pending: RefCell::new(HashSet::new()),
            failed: RefCell::new(HashSet::new()),
            thumb_fade: Rc::new(Cell::new(thumb_fade)),
            animate_thumbs: Rc::new(Cell::new(animate_thumbs)),
            prefetch_thumbs: Rc::new(Cell::new(prefetch_thumbs)),
            seen_thumbs: RefCell::new(HashSet::new()),
            thumb_fade_pending: Rc::new(RefCell::new(HashSet::new())),
            thumb_fade_due: Cell::new(false),
            thumb_built: Rc::new(RefCell::new(HashSet::new())),
            thumb_withheld: Rc::new(RefCell::new(HashSet::new())),
            thumb_wake: Rc::new(RefCell::new(None)),
            grid_version: Rc::new(Cell::new(1)),
            cache_epoch: Rc::new(Cell::new(1)),
            band: Cell::new(Band::default()),
            band_dirty: Rc::new(Cell::new(false)),
            offset,
            latch: Rc::new(Cell::new(NearEndLatch::new())),
            near_end_due: Rc::new(Cell::new(false)),
            no_overlays: Rc::new(Cell::new(no_overlays() || !tile_overlays)),
            rounded_tiles: Rc::new(Cell::new(rounded_tiles)),
            thumbs: None,
            cache: Some(Rc::new(ImageCache::new(std::sync::Arc::new(|| {})))),
            items: RefCell::new(None),
            active: Rc::new(Cell::new(None)),
            keyboard_focus: Rc::new(Cell::new(false)),
            band_anim_control: AnimationControl::new(),
            band_anim_paused: Rc::new(Cell::new(false)),
            band_anim_last_offset: 0.0,
            band_anim_last_move_at: 0.0,
            open_request: Rc::new(Cell::new(None)),
            drag,
            searching: false,
            more_loading: false,
            error: None,
            guest_capped: false,
            last_query,
            saved_grid_offset: 0.0,
            saved_grid_anchor: None,
            open_grid_offset: 0.0,
            highlight_id: Rc::new(Cell::new(None)),
            highlight_reduced: Rc::new(Cell::new(false)),
            highlight_expires_at: None,
            restore_scroll_frames: 0,
            content_epoch: 0,
            content_dir: ContentAnim::Forward,
            pending_content_anim: None,
            suppress_next_content_enter: Cell::new(false),
        }
    }
}

impl Shell {
    /// Drop visible results and their in-flight work for a new generation.
    /// `start_search` and the auth-before-search source switch share this.
    pub(crate) fn reset_visible_grid(&mut self, generation: u64) {
        self.grid.more_loading = false;
        self.grid.error = None;
        self.grid.guest_capped = false;
        self.grid.images.borrow_mut().clear();
        self.grid.lru.borrow_mut().clear();
        self.grid.pending.borrow_mut().clear();
        self.grid.failed.borrow_mut().clear();
        self.grid.seen_thumbs.borrow_mut().clear();
        self.grid.thumb_fade_pending.borrow_mut().clear();
        self.grid.thumb_fade_due.set(false);
        self.grid.thumb_built.borrow_mut().clear();
        self.grid.thumb_withheld.borrow_mut().clear();
        self.grid.latch.set(NearEndLatch::new());
        self.grid.near_end_due.set(false);
        self.grid.active.set(None);
        self.clear_return_highlight();
        self.grid.tiles.borrow_mut().clear();
        self.grid.tile_index.clear();
        self.grid.content_height.set(0.0);
        if let Some(thumbs) = &self.grid.thumbs {
            thumbs.cancel_before(generation);
        }
    }

    /// Clear the previous source's results before its stored account answers.
    /// The grid must not keep showing posts that belong to another source while
    /// the sign-in is in flight.
    pub(crate) fn clear_search_for_auth(&mut self) {
        let Some(model) = self.model().cloned() else {
            return;
        };
        let generation = model.begin_search("");
        model.remember_query("");
        self.grid.searching = false;
        self.grid.last_query.clear();
        self.tasks.search.cancel();
        self.tasks.more.cancel();
        self.reset_visible_grid(generation);
    }

    pub(crate) fn start_search(&mut self, query: String) {
        let Some(model) = self.model().cloned() else {
            return;
        };
        // A replace-from-under-detail refresh (tag search or a late auth answer)
        // must not leave the detail page pointing at a cleared post list. The
        // posts are replaced wholesale, so no follow/highlight: the reset
        // below clears the ring.
        if self.page != Page::Grid {
            self.close_detail_no_follow();
        }
        // A fresh search supersedes any armed content animation; the
        // push/typed-submit paths re-arm it after this call.
        self.grid.pending_content_anim = None;
        let generation = model.begin_search(&query);
        model.remember_query(&query);
        self.grid.last_query = query.clone();
        self.grid.searching = true;
        self.reset_visible_grid(generation);
        let source = model.source();
        let initial = match model.choice() {
            SourceChoice::Sankaku => 1,
            _ => 0,
        };
        let limit = model.page_size();
        self.tasks.search.request(
            (generation, query, initial, limit),
            move |(generation, query, initial, limit)| {
                let request = SearchQuery::new(query.clone())
                    .with_page(initial)
                    .with_limit(limit);
                SearchAnswer {
                    generation,
                    query,
                    result: source.search(&request).map_err(|e| e.to_string()),
                }
            },
        );
    }

    pub(crate) fn submit(&mut self) {
        // The user took over with a typed search: the frame below loses
        // its origin-detail return, so back from this search lands on
        // that grid alone (deeper frames keep theirs).
        if let Some(frame) = self.search_stack.last_mut() {
            frame.return_to = None;
        }
        let query = self.query.text.trim().to_owned();
        self.start_search(query);
        self.grid.pending_content_anim = Some(ContentAnim::Forward);
    }

    pub(crate) fn retry_after_error(&mut self) {
        if self.model().is_some_and(|model| model.post_count() > 0) {
            self.grid.error = None;
            self.request_more();
        } else {
            let query = self.grid.last_query.clone();
            self.start_search(query);
        }
    }

    pub(crate) fn toggle_layout(&mut self) {
        let justified = self.grid.mode == GridMode::Justified;
        let mode = if justified {
            GridMode::Waterfall
        } else {
            GridMode::Justified
        };
        self.update_settings(|settings| {
            settings.grid_layout = if mode == GridMode::Justified {
                "justified".to_owned()
            } else {
                "waterfall".to_owned()
            };
        });
        self.grid.mode = mode;
        self.relayout();
        self.bump_grid();
    }

    pub(crate) fn set_tile_width(&mut self, width: f32) {
        let next = width.round().clamp(160.0, 420.0) as u32;
        if self.grid.spec.tile_width as u32 == next {
            return;
        }
        self.grid.spec.tile_width = next as f32;
        self.update_settings(|settings| settings.waterfall_tile_width = next);
        self.relayout();
        self.bump_grid();
    }

    pub(crate) fn set_row_height(&mut self, height: f32) {
        let next = height.round().clamp(140.0, 360.0) as u32;
        if self.grid.spec.row_height as u32 == next {
            return;
        }
        self.grid.spec.row_height = next as f32;
        self.update_settings(|settings| settings.justified_row_height = next);
        self.relayout();
        self.bump_grid();
    }

    pub(crate) fn request_more(&mut self) {
        if self.grid.searching
            || self.grid.more_loading
            || self.grid.error.is_some()
            || self.grid.guest_capped
        {
            return;
        }
        let Some(model) = self.model().cloned() else {
            return;
        };
        if model.at_guest_limit() {
            self.grid.guest_capped = true;
            return;
        }
        let Some(request) = model.next_page_query() else {
            return;
        };
        let generation = model.search_gen();
        let source = model.source();
        self.grid.more_loading = true;
        self.tasks
            .more
            .request((generation, request), move |(generation, request)| {
                MoreAnswer {
                    generation,
                    result: source.search(&request).map_err(|e| e.to_string()),
                }
            });
    }

    /// Feed one scroll sample to the near-end latch. Returns `true` only for a
    /// trip that should page; the caller decides whether to schedule work.
    pub(crate) fn observe_near_end(&self, offset: f32, viewport: f32) -> bool {
        let mut latch = self.grid.latch.get();
        let trip =
            layout::near_end_trip(&mut latch, self.grid.content_height.get(), offset, viewport);
        self.grid.latch.set(latch);
        trip
    }

    /// Reset the latch after new content and evaluate once, so a short page or
    /// an append that still ends near the viewport can page again.
    pub(crate) fn rearm_near_end(&self) {
        self.grid.latch.set(NearEndLatch::new());
        self.grid.near_end_due.set(false);
        if self.observe_near_end(self.grid.offset.get(), self.grid.viewport_height.get()) {
            self.grid.near_end_due.set(true);
        }
    }

    pub(crate) fn adopt_posts(&mut self) {
        let Some(model) = self.model().cloned() else {
            return;
        };
        let old_len = self.grid.tiles.borrow().len();
        if old_len == 0 {
            // A new search or source switch cleared the tiles; rebuild from scratch.
            let posts = model.posts_snapshot();
            let tiles = tile::tiles_from_posts(posts);
            let mut index = HashMap::with_capacity(tiles.len());
            for (position, tile) in tiles.iter().enumerate() {
                index.insert(tile.id, position);
            }
            let live: HashSet<PostId> = tiles.iter().map(|tile| tile.id).collect();
            self.grid
                .images
                .borrow_mut()
                .retain(|id, _| live.contains(id));
            self.grid.lru.borrow_mut().retain(|id| live.contains(id));
            self.grid.failed.borrow_mut().retain(|id| live.contains(id));
            self.grid
                .pending
                .borrow_mut()
                .retain(|id| live.contains(id));
            self.grid
                .seen_thumbs
                .borrow_mut()
                .retain(|id| live.contains(id));
            self.grid
                .thumb_fade_pending
                .borrow_mut()
                .retain(|id| live.contains(id));
            self.grid
                .thumb_built
                .borrow_mut()
                .retain(|id| live.contains(id));
            self.grid
                .thumb_withheld
                .borrow_mut()
                .retain(|id| live.contains(id));
            self.grid.saved_grid_offset = 0.0;
            self.grid.saved_grid_anchor = None;
            self.grid.restore_scroll_frames = 0;
            *self.grid.tiles.borrow_mut() = tiles;
            self.grid.tile_index = index;
            self.bump_grid();
        } else if model.post_count() > old_len {
            // Page append: only the new tail is built; old tiles keep their
            // thumbnail state, paths and placement revisions.
            let appended = tile::tiles_from_posts(model.posts_since(old_len));
            {
                let mut tiles = self.grid.tiles.borrow_mut();
                for (offset, tile) in appended.iter().enumerate() {
                    self.grid.tile_index.insert(tile.id, old_len + offset);
                }
                tiles.extend(appended);
            }
            self.bump_grid();
        }
        self.grid.band_dirty.set(true);
    }

    pub(crate) fn bump_grid(&self) {
        self.grid
            .grid_version
            .set(self.grid.grid_version.get().wrapping_add(1));
    }

    /// Tiles position for `id`, checked against the tile vector so a stale map
    /// entry can never point at another post.
    pub(crate) fn tile_index_of(&self, id: PostId) -> Option<usize> {
        let position = *self.grid.tile_index.get(&id)?;
        let tiles = self.grid.tiles.borrow();
        (tiles.get(position).is_some_and(|tile| tile.id == id)).then_some(position)
    }

    /// Pixel offset for `anchor` under the current rects.
    pub(crate) fn anchor_offset(&self, anchor: &layout::ScrollAnchor) -> Option<f32> {
        let tiles = self.grid.tiles.borrow();
        layout::offset_for_anchor(&tiles, anchor)
    }

    /// The offset a pending restore should land on: the saved anchor
    /// resolved against the current layout, falling back to the raw
    /// pixel offset when there is no anchor or its post left the list
    /// (a search change between capture and restore).
    pub(crate) fn saved_scroll_target(&self) -> f32 {
        self.grid
            .saved_grid_anchor
            .and_then(|anchor| self.anchor_offset(&anchor))
            .unwrap_or(self.grid.saved_grid_offset)
    }

    /// Grid offset that lands tile `index` just below the floating chrome:
    /// `tile_top - top_inset` (the predecessor's `scroll_to_index`), so the
    /// tile's screen top sits at the top inset with its row visible below.
    /// `None` until tiles have real rects; the poll restore clamps the
    /// result to the scroll range, so the last posts still land in view.
    pub(crate) fn follow_offset_for(&self, index: usize) -> Option<f32> {
        let tiles = self.grid.tiles.borrow();
        let tile = tiles.get(index)?;
        if tile.rect.width <= 0.0 || tile.rect.height <= 0.0 {
            return None;
        }
        Some((tile.rect.y - self.grid.spec.top_inset.max(0.0)).max(0.0))
    }

    /// Mark `id` for the brief return ring (see `poll_return_highlight`).
    pub(crate) fn set_return_highlight(&mut self, id: PostId, now: f64) {
        self.grid.highlight_id.set(Some(id));
        self.grid.highlight_expires_at = Some(now + RETURN_HIGHLIGHT_SECS);
        self.bump_grid();
    }

    pub(crate) fn clear_return_highlight(&mut self) {
        self.grid.highlight_id.set(None);
        self.grid.highlight_expires_at = None;
    }

    /// Expire the return ring on the poll clock. Returns true when it
    /// expired (poll must then report a change; the commit is marked
    /// animated so the ring's exit fade plays). While a ring is up it
    /// schedules the expiry wake, like the toast deadline.
    pub(crate) fn poll_return_highlight(&mut self, now: f64, tx: &mut Tx) -> bool {
        let Some(expiry) = self.grid.highlight_expires_at else {
            return false;
        };
        if now >= expiry {
            self.clear_return_highlight();
            self.bump_grid();
            tx.animated();
            true
        } else {
            tx.wake_after(Duration::from_secs_f64(
                (expiry - now).clamp(0.01, RETURN_HIGHLIGHT_SECS),
            ));
            false
        }
    }

    /// Re-run placement after a width change or a page append.
    ///
    /// The scroll anchor (post + in-tile fraction, see
    /// `layout::ScrollAnchor`) is captured from the settled offset
    /// cell and the pre-relayout rects — or reused from
    /// `saved_grid_anchor` while a restore is still pending, so a
    /// resize drag's successive widths re-resolve the original post
    /// instead of re-capturing each intermediate one — and the offset
    /// cell is moved to the anchor's new pixel position afterwards.
    /// A move of more than the layout epsilon also arms the poll
    /// restore (`restore_scroll_frames`), which is what commands
    /// Rune's viewport; `on_layout` has no `Tx`. Same-geometry
    /// relayouts (an append) resolve to the current offset and arm
    /// nothing.
    pub(crate) fn relayout(&mut self) {
        if self.grid.viewport_width <= 0.0 {
            return;
        }
        let pending = if self.grid.restore_scroll_frames > 0 {
            self.grid.saved_grid_anchor
        } else {
            None
        };
        let anchor = pending.or_else(|| {
            let tiles = self.grid.tiles.borrow();
            layout::scroll_anchor(&tiles, self.grid.offset.get())
        });
        let spec = self.grid.spec;
        let mode = self.grid.mode;
        let width = spec.content_width(self.grid.viewport_width);
        let mut tiles = self.grid.tiles.borrow_mut();
        if tiles.is_empty() {
            drop(tiles);
            self.grid.content_height.set(0.0);
            return;
        }
        let content_height = layout::layout_tiles(&mut tiles, mode, width, &spec);
        drop(tiles);
        // The grid draws under the nav bar; the inset becomes scrollable
        // space so the last row can still clear it. With the search capsule
        // at the bottom, reserve its bar space here instead of at the top.
        let bottom_bar = if self.bottom_ui() {
            layout::BAR_SPACE + layout::TOP_MARGIN
        } else {
            0.0
        };
        self.grid
            .content_height
            .set(content_height + self.ui.safe_bottom.get() + bottom_bar);
        if let Some(anchor) = anchor
            && let Some(resolved) = self.anchor_offset(&anchor)
        {
            let max_offset =
                (self.grid.content_height.get() - self.grid.viewport_height.get()).max(0.0);
            let target = resolved.clamp(0.0, max_offset);
            if (target - self.grid.offset.get()).abs() > 0.5 {
                self.grid.offset.set(target);
                self.grid.saved_grid_anchor = Some(anchor);
                self.grid.saved_grid_offset = target;
                self.grid.restore_scroll_frames = 3;
            }
        }
    }

    pub(crate) fn request_band(&self) {
        let generation = self.model().map(|model| model.search_gen()).unwrap_or(0);
        let requests = {
            let tiles = self.grid.tiles.borrow();
            let band = layout::band(
                &tiles,
                self.grid.offset.get(),
                self.grid.viewport_height.get(),
            );
            self.grid.band.set(band);
            // Requests follow the thumb band (a viewport past the visible
            // area on each side while `prefetch_thumbs` is on; the mounted
            // band only while it is off); the mounted band stored above
            // still governs LRU protection in `evict`.
            let thumb_band = layout::thumb_band_with_prefetch(
                &tiles,
                self.grid.offset.get(),
                self.grid.viewport_height.get(),
                self.grid.prefetch_thumbs.get(),
            );
            layout::thumb_requests(
                &tiles,
                thumb_band,
                &self.grid.pending.borrow(),
                &self.grid.failed.borrow(),
            )
        };
        let (Some(thumbs), Some(model)) = (&self.grid.thumbs, self.model()) else {
            return;
        };
        for request in requests {
            if self.grid.pending.borrow_mut().insert(request.id) {
                model.note_thumb_requested(generation, request.id);
                thumbs.request(
                    self.grid.cache_epoch.get(),
                    generation,
                    request.id,
                    request.video,
                );
            }
        }
    }

    /// Thumbnail work for the current band. Poll calls this instead of
    /// `request_band`/`evict` on every pass: only a moved band or an explicit
    /// dirty mark (new page, cache clear, sign-in) runs the requests.
    pub(crate) fn refresh_band(&self) {
        let band = {
            let tiles = self.grid.tiles.borrow();
            layout::band(
                &tiles,
                self.grid.offset.get(),
                self.grid.viewport_height.get(),
            )
        };
        if !self.grid.band_dirty.get() && band == self.grid.band.get() {
            return;
        }
        self.grid.band_dirty.set(false);
        self.request_band();
        self.evict();
    }

    /// Claim the one-time fade for a thumbnail that just landed ready.
    /// Returns `true` only for the first claim this search session while
    /// the setting is on; the tile builder consumes the pending entry so
    /// remounts never fade twice. With the setting off nothing is
    /// claimed and tiles keep the plain pop-in.
    pub(crate) fn claim_thumb_fade(&self, id: PostId) -> bool {
        if !self.grid.thumb_fade.get() {
            return false;
        }
        if !self.grid.seen_thumbs.borrow_mut().insert(id) {
            return false;
        }
        self.grid.thumb_fade_pending.borrow_mut().insert(id);
        self.grid.thumb_fade_due.set(true);
        true
    }

    pub(crate) fn take_thumb_fade_due(&self) -> bool {
        self.grid.thumb_fade_due.take()
    }

    /// Release first-build-withheld thumbnails (see `thumb_built`): the
    /// card mounted Loading in an earlier commit, so this rebuild mounts
    /// the fading wrapper under a present card and its entrance plays.
    /// Returns true when a release rebuild is due this poll; the commit
    /// is marked animated like the claim path. The builder wakes poll
    /// when it withholds, so the release lands one poll later.
    pub(crate) fn poll_thumb_release(&self, tx: &mut Tx) -> bool {
        if self.grid.thumb_withheld.borrow().is_empty() {
            return false;
        }
        self.grid.thumb_withheld.borrow_mut().clear();
        self.bump_grid();
        tx.animated();
        true
    }

    pub(crate) fn drain_thumbs(&mut self) -> bool {
        let Some(thumbs) = &self.grid.thumbs else {
            return false;
        };
        let epoch = self.grid.cache_epoch.get();
        let results = thumbs.drain(epoch);
        if results.is_empty() {
            return false;
        }
        let generation = self.model().map(|model| model.search_gen()).unwrap_or(0);
        let Some(model) = self.model().cloned() else {
            return false;
        };
        let mut changed = false;
        let tiles_rc = Rc::clone(&self.grid.tiles);
        for result in results {
            if !result.is_current(epoch, generation) {
                // A newer request (cache clear + re-request, or a new search)
                // owns the pending marker; a stale answer must not clear it.
                continue;
            }
            self.grid.pending.borrow_mut().remove(&result.id);
            let mut tiles = tiles_rc.borrow_mut();
            let Some(tile) = tiles.iter_mut().find(|tile| tile.id == result.id) else {
                continue;
            };
            match result.path {
                Ok(path) => {
                    tile.thumb_path = Some(path);
                    tile.state = TileState::Ready;
                    self.claim_thumb_fade(result.id);
                    model.note_thumb_loaded(generation, result.id, result.bytes);
                    changed = true;
                }
                Err(error) => {
                    if tile.state != TileState::NoPreview {
                        tile.thumb_path = None;
                        tile.state = TileState::Failed;
                    }
                    model.note_thumb_failed(generation, result.id);
                    self.grid.failed.borrow_mut().insert(result.id);
                    changed = true;
                    if thumb_log() {
                        eprintln!("thumb {} failed: {error}", result.id);
                    }
                }
            }
        }
        if changed {
            self.bump_grid();
        }
        changed
    }

    pub(crate) fn evict(&self) {
        let visible = {
            let tiles = self.grid.tiles.borrow();
            layout::band_ids(&tiles, self.grid.band.get())
        };
        let evicted = layout::lru_evictions(
            &mut self.grid.lru.borrow_mut(),
            layout::IMAGE_LIMIT,
            &visible,
        );
        if evicted.is_empty() {
            return;
        }
        let mut images = self.grid.images.borrow_mut();
        for id in evicted {
            images.remove(&id);
        }
    }

    pub(crate) fn grid_items(&self) -> Option<Rc<GridItems>> {
        if let Some(items) = self.grid.items.borrow().clone() {
            return Some(items);
        }
        let cache = self.grid.cache.clone()?;
        let (gutter, tile_width) = (self.grid.spec.gutter, self.grid.spec.tile_width);
        let items = Rc::new(GridItems::new(
            Rc::clone(&self.grid.tiles),
            Rc::clone(&self.grid.images),
            Rc::clone(&self.grid.lru),
            cache,
            Rc::clone(&self.grid.offset),
            Rc::clone(&self.grid.viewport_height),
            Rc::clone(&self.ui.scale),
            Rc::clone(&self.grid.grid_version),
            Rc::clone(&self.grid.active),
            Rc::clone(&self.grid.keyboard_focus),
            Rc::clone(&self.grid.highlight_id),
            Rc::clone(&self.grid.highlight_reduced),
            Rc::clone(&self.grid.drag),
            Rc::clone(&self.grid.thumb_fade_pending),
            Rc::clone(&self.grid.thumb_fade),
            Rc::clone(&self.grid.animate_thumbs),
            Rc::clone(&self.grid.thumb_built),
            Rc::clone(&self.grid.thumb_withheld),
            Rc::clone(&self.grid.thumb_wake),
            self.grid.band_anim_control.clone(),
            Rc::clone(&self.grid.band_anim_paused),
            Rc::clone(&self.grid.no_overlays),
            Rc::clone(&self.grid.rounded_tiles),
            gutter,
            tile_width,
        ));
        *self.grid.items.borrow_mut() = Some(Rc::clone(&items));
        Some(items)
    }

    #[cfg(test)]
    pub(crate) fn test_item_keys(&self) -> Vec<String> {
        use rune::VirtualItems as _;
        self.grid
            .items
            .borrow()
            .as_ref()
            .map(|items| items.keys())
            .unwrap_or_default()
    }

    #[cfg(test)]
    pub(crate) fn test_grid_state(&self) -> (f32, f32, f32, Vec<Tile>) {
        let tiles = self.grid.tiles.borrow();
        (
            self.grid.content_height.get(),
            self.grid.offset.get(),
            self.grid.viewport_height.get(),
            tiles.clone(),
        )
    }

}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use leafbooru_core::fixtures::FixtureSource;
    use leafbooru_core::models::{Page, Post};

    use crate::tests::TestEnv;
    use crate::view::grid::items::key_for;

    use super::*;

    fn fixture_page(page: u32, ids: std::ops::RangeInclusive<u32>) -> Page {
        let source = FixtureSource::new(240);
        let posts: Vec<Post> = ids
            .map(|id| {
                let mut post = source.post(id as PostId).expect("fixture post").clone();
                post.source_id = id.to_string();
                post
            })
            .collect();
        Page {
            posts,
            page,
            has_more: false,
            next_cursor: None,
        }
    }

    fn append_page(shell: &mut Shell, page: u32, ids: std::ops::RangeInclusive<u32>) {
        let model = shell.model().expect("fixture model").clone();
        let generation = model.search_gen();
        let added = ids.clone().count();
        assert_eq!(
            model.apply_more(generation, fixture_page(page, ids)),
            Some(added)
        );
        shell.adopt_posts();
    }

    fn laid_out_shell(name: &str, count: usize) -> (TestEnv, Shell) {
        let env = TestEnv::new(name);
        let mut shell = env.shell_with_posts(count);
        shell.grid.viewport_width = 1280.0;
        shell.relayout();
        (env, shell)
    }

    #[test]
    fn append_preserves_existing_tiles() {
        let (_env, mut shell) = laid_out_shell("grid-append-preserves", 20);
        let before: Vec<Tile> = {
            let mut tiles = shell.grid.tiles.borrow_mut();
            for (index, tile) in tiles.iter_mut().enumerate() {
                tile.thumb_path = Some(PathBuf::from(format!("/cache/{index}.jpg")));
                tile.state = if index % 2 == 0 {
                    TileState::Ready
                } else {
                    TileState::Failed
                };
            }
            tiles.clone()
        };
        assert!(before.iter().all(|tile| tile.revision > 0));

        append_page(&mut shell, 1, 21..=40);
        shell.relayout();

        let tiles = shell.grid.tiles.borrow();
        assert_eq!(tiles.len(), 40);
        for (old, new) in before.iter().zip(tiles.iter()) {
            assert_eq!(old.id, new.id);
            assert_eq!(old.state, new.state);
            assert_eq!(old.thumb_path, new.thumb_path);
            assert_eq!(old.revision, new.revision);
            assert_eq!(old.rect, new.rect);
        }
        assert_eq!(tiles[20].id, 21);
        assert_eq!(tiles[39].id, 40);
        assert_eq!(shell.grid.tile_index.get(&21), Some(&20));
        assert_eq!(shell.grid.tile_index.get(&40), Some(&39));
        assert_eq!(shell.grid.tile_index.len(), 40);
    }

    #[test]
    fn new_search_rebuilds_tiles() {
        let (_env, mut shell) = laid_out_shell("grid-rebuild", 20);
        let old_ids: Vec<PostId> = shell
            .grid
            .tiles
            .borrow()
            .iter()
            .map(|tile| tile.id)
            .collect();
        assert_eq!(old_ids, (1..=20).collect::<Vec<_>>());

        shell.start_search("replacement".to_owned());
        assert!(shell.grid.tiles.borrow().is_empty());

        let generation = shell.model().expect("fixture model").search_gen();
        shell.model().expect("fixture model").apply_page(
            generation,
            "replacement".to_owned(),
            fixture_page(0, 101..=110),
        );
        shell.adopt_posts();
        shell.relayout();

        let tiles = shell.grid.tiles.borrow();
        let ids: Vec<PostId> = tiles.iter().map(|tile| tile.id).collect();
        assert_eq!(ids, (101..=110).collect::<Vec<_>>());
        assert!(ids.iter().all(|id| !old_ids.contains(id)));
    }

    #[test]
    fn thumb_fade_claims_once_per_search_session() {
        let (_env, mut shell) = laid_out_shell("grid-fade-claim", 20);
        let id = shell.grid.tiles.borrow()[0].id;

        assert!(shell.claim_thumb_fade(id), "first ready appearance claims");
        assert!(shell.grid.seen_thumbs.borrow().contains(&id));
        assert!(shell.grid.thumb_fade_pending.borrow().contains(&id));
        assert!(shell.take_thumb_fade_due(), "poll must animate this commit");
        assert!(
            !shell.take_thumb_fade_due(),
            "the due flag is consumed once"
        );
        assert!(!shell.claim_thumb_fade(id), "a remount never re-claims");

        // Toggling off claims nothing and records no state.
        shell.toggle_thumb_fade();
        assert!(!shell.grid.thumb_fade.get());
        let off_id = shell.grid.tiles.borrow()[1].id;
        assert!(!shell.claim_thumb_fade(off_id));
        assert!(!shell.grid.seen_thumbs.borrow().contains(&off_id));
        assert!(!shell.grid.thumb_fade_pending.borrow().contains(&off_id));

        // Toggling back on pre-claims already-ready tiles so the visible
        // grid does not fade at once; the next loading tile still fades.
        shell.grid.tiles.borrow_mut()[1].state = TileState::Ready;
        shell.toggle_thumb_fade();
        assert!(shell.grid.thumb_fade.get());
        assert!(
            shell.grid.seen_thumbs.borrow().contains(&off_id),
            "the ready tile is pre-claimed"
        );
        assert!(!shell.claim_thumb_fade(off_id));
        let next_id = shell.grid.tiles.borrow()[2].id;
        assert!(shell.claim_thumb_fade(next_id));

        shell.grid.thumb_built.borrow_mut().insert(id);
        shell.grid.thumb_withheld.borrow_mut().insert(id);

        // A new search clears the session set (built/withheld included,
        // so a restore rebuild starts a fresh appearance context).
        shell.start_search("fresh".to_owned());
        assert!(shell.grid.seen_thumbs.borrow().is_empty());
        assert!(shell.grid.thumb_fade_pending.borrow().is_empty());
        assert!(shell.grid.thumb_built.borrow().is_empty());
        assert!(shell.grid.thumb_withheld.borrow().is_empty());
        assert!(shell.thumb_fade(), "the setting survives a search reset");
    }

    #[test]
    fn request_band_prefetches_a_viewport_below_the_fold() {
        let (_env, mut shell) = laid_out_shell("grid-prefetch-band", 120);
        crate::app::setup(&mut shell, std::sync::Arc::new(|| {}));
        shell.grid.viewport_height.set(800.0);
        shell.request_band();

        let tiles = shell.grid.tiles.borrow().clone();
        let pending = shell.grid.pending.borrow().clone();
        assert!(!pending.is_empty(), "the band requested thumbnails");
        // Offset 0, viewport 800: the margin reaches 800 px below the
        // visible bottom, and nothing past twice the margin is queued.
        assert!(
            tiles.iter().any(|tile| pending.contains(&tile.id)
                && tile.rect.y > 800.0
                && tile.rect.y <= 1600.0),
            "below-fold tiles within one viewport are requested"
        );
        assert!(
            tiles
                .iter()
                .all(|tile| !pending.contains(&tile.id) || tile.rect.y <= 2400.0),
            "no tile beyond twice the margin is requested"
        );
        assert!(
            tiles.iter().any(|tile| tile.rect.y > 2400.0),
            "the fixture grid reaches past twice the margin"
        );
    }

    #[test]
    fn request_band_prefetch_off_requests_mounted_band_only() {
        let (_env, mut shell) = laid_out_shell("grid-prefetch-off", 120);
        crate::app::setup(&mut shell, std::sync::Arc::new(|| {}));
        shell.grid.viewport_height.set(800.0);
        assert!(shell.prefetch_thumbs(), "prefetch defaults on");
        shell.toggle_prefetch_thumbs();
        assert!(!shell.prefetch_thumbs());
        assert!(
            !shell.grid.prefetch_thumbs.get(),
            "the runtime cell follows"
        );

        shell.request_band();

        let tiles = shell.grid.tiles.borrow().clone();
        let pending = shell.grid.pending.borrow().clone();
        let mounted = layout::band(&tiles, 0.0, 800.0);
        let mounted_ids: HashSet<PostId> = layout::band_ids(&tiles, mounted).into_iter().collect();
        assert!(!pending.is_empty(), "the mounted band still requests");
        assert_eq!(
            pending, mounted_ids,
            "prefetch off: pending is exactly the mounted band ({mounted:?})"
        );
        // A tile one viewport below the fold (inside the wide thumb band
        // but outside the mounted band) is not requested.
        assert!(
            tiles.iter().any(|tile| tile.rect.y > 800.0
                && tile.rect.y <= 1600.0
                && !mounted_ids.contains(&tile.id)
                && !pending.contains(&tile.id)),
            "below-fold prefetch tiles stay unrequested with prefetch off"
        );

        // Back on: the wider extent requests again (the already-pending
        // mounted ids stay; below-fold ids join).
        shell.toggle_prefetch_thumbs();
        assert!(shell.prefetch_thumbs());
        shell.request_band();
        let pending_on = shell.grid.pending.borrow().clone();
        assert!(
            tiles.iter().any(|tile| pending_on.contains(&tile.id)
                && tile.rect.y > 800.0
                && tile.rect.y <= 1600.0
                && !mounted_ids.contains(&tile.id)),
            "prefetch back on restores below-fold requests"
        );
    }

    #[test]
    fn append_does_not_remount_stable_tiles() {
        let (_env, mut shell) = laid_out_shell("grid-append-keys", 20);
        let before: Vec<String> = {
            let tiles = shell.grid.tiles.borrow();
            tiles.iter().map(|tile| key_for(tile, false)).collect()
        };

        append_page(&mut shell, 1, 21..=40);
        shell.relayout();

        let tiles = shell.grid.tiles.borrow();
        let after: Vec<String> = tiles
            .iter()
            .take(20)
            .map(|tile| key_for(tile, false))
            .collect();
        assert_eq!(after, before);
        assert!(
            tiles[20..]
                .iter()
                .all(|tile| !before.contains(&key_for(tile, false)))
        );
    }

    /// Scroll so the viewport top cuts tile `index` at `fraction` of
    /// its height; returns that tile's post id.
    fn scroll_into_tile(shell: &mut Shell, index: usize, fraction: f32) -> PostId {
        let tile = shell.grid.tiles.borrow()[index].clone();
        shell
            .grid
            .offset
            .set(tile.rect.y + tile.rect.height * fraction);
        tile.id
    }

    /// The viewport top still cuts post `id`'s tile.
    fn offset_cuts_tile(shell: &Shell, id: PostId) -> bool {
        let tiles = shell.grid.tiles.borrow();
        let offset = shell.grid.offset.get();
        tiles
            .iter()
            .find(|tile| tile.id == id)
            .is_some_and(|tile| tile.rect.y <= offset && offset < tile.rect.bottom())
    }

    #[test]
    fn width_change_preserves_the_anchor_post() {
        let (_env, mut shell) = laid_out_shell("grid-resize-anchor", 120);
        shell.grid.viewport_height.set(800.0);
        let _ = scroll_into_tile(&mut shell, 30, 0.4);
        let before = shell.grid.offset.get();
        // The anchor is the first tile crossing the top edge, which
        // in a staggered packing may be an earlier tall tile than
        // the one the offset was aimed into.
        let captured =
            layout::scroll_anchor(&shell.grid.tiles.borrow(), before).expect("laid-out anchor");
        let id = captured.id;
        let fraction = captured.fraction;

        // Desktop resize 1280 -> 800: columns and tile heights change.
        shell.grid.viewport_width = 800.0;
        shell.relayout();
        assert!(
            offset_cuts_tile(&shell, id),
            "after 1280 -> 800 the top still cuts post {id} (offset {})",
            shell.grid.offset.get()
        );
        assert!(
            (shell.grid.offset.get() - before).abs() > 1.0,
            "the pixel offset moved with the geometry: {before} -> {}",
            shell.grid.offset.get()
        );
        assert_eq!(
            shell.grid.saved_grid_anchor.map(|anchor| anchor.id),
            Some(id),
            "the restore the viewport needs is armed on the anchor"
        );
        assert!(shell.grid.restore_scroll_frames > 0);

        // Consecutive resizes with the poll restore consumed between
        // them (frames back to 0, offset cell settled at each width):
        // the anchor must not drift to a neighbouring post.
        for (width, height) in [(390.0, 844.0), (844.0, 390.0), (1280.0, 800.0)] {
            shell.grid.restore_scroll_frames = 0;
            shell.grid.viewport_height.set(height);
            shell.grid.viewport_width = width;
            shell.relayout();
            assert!(
                offset_cuts_tile(&shell, id),
                "after resizing to {width}x{height} the top still cuts post {id}"
            );
        }
        let tiles = shell.grid.tiles.borrow();
        let tile = tiles
            .iter()
            .find(|tile| tile.id == id)
            .expect("anchor tile");
        let now = (shell.grid.offset.get() - tile.rect.y) / tile.rect.height;
        assert!(
            (now - fraction).abs() < 0.02,
            "the in-tile fraction survives consecutive resizes: {now} vs {fraction}"
        );
    }

    #[test]
    fn height_only_change_keeps_the_offset() {
        let (_env, mut shell) = laid_out_shell("grid-height-only", 120);
        shell.grid.viewport_height.set(800.0);
        let id = scroll_into_tile(&mut shell, 30, 0.4);
        let before = shell.grid.offset.get();

        // Same width: a height-only drag never re-packs tiles, so the
        // anchor resolves to the offset already there and arms nothing.
        shell.grid.viewport_height.set(400.0);
        shell.relayout();
        assert_eq!(shell.grid.offset.get(), before);
        assert_eq!(shell.grid.restore_scroll_frames, 0);
        assert!(offset_cuts_tile(&shell, id));
    }

    #[test]
    fn saved_scroll_target_falls_back_to_pixels_without_its_post() {
        let (_env, mut shell) = laid_out_shell("grid-anchor-fallback", 20);
        shell.grid.saved_grid_offset = 480.0;
        assert_eq!(shell.saved_scroll_target(), 480.0, "no anchor: pixels");

        shell.grid.saved_grid_anchor = Some(layout::ScrollAnchor {
            id: 9999,
            fraction: 0.5,
            delta_px: 10.0,
            tile_height: 100.0,
        });
        assert_eq!(
            shell.saved_scroll_target(),
            480.0,
            "anchor post gone (search changed): clamped pixels are the fallback"
        );
    }

    #[test]
    fn scroll_restore_is_reset_for_a_new_search() {
        let (_env, mut shell) = laid_out_shell("grid-scroll-reset", 20);
        shell.grid.saved_grid_offset = 480.0;
        let anchor = layout::scroll_anchor(&shell.grid.tiles.borrow(), 480.0);
        shell.grid.saved_grid_anchor = anchor;
        shell.grid.restore_scroll_frames = 3;

        append_page(&mut shell, 1, 21..=40);
        assert_eq!(shell.grid.saved_grid_offset, 480.0);
        assert_eq!(shell.grid.saved_grid_anchor, anchor);
        assert_eq!(shell.grid.restore_scroll_frames, 3);

        shell.start_search("new".to_owned());
        let generation = shell.model().expect("fixture model").search_gen();
        shell.model().expect("fixture model").apply_page(
            generation,
            "new".to_owned(),
            fixture_page(0, 101..=110),
        );
        shell.adopt_posts();

        assert_eq!(shell.grid.saved_grid_offset, 0.0);
        assert_eq!(shell.grid.saved_grid_anchor, None);
        assert_eq!(shell.grid.restore_scroll_frames, 0);
    }
}
