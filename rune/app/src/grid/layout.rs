//! UI-independent grid geometry for the Rune shell: placement, the visible
//! band, the near-end latch and thumbnail request bookkeeping.
//! Ported from `app/src/grid_view*`, `leaf-widgets::waterfall` and
//! `core::layout`; the GPUI tree is the behaviour oracle, not a dependency.

use std::collections::{HashMap, HashSet, VecDeque};

use leafbooru_core::layout::{justified_layout, waterfall_layout};
use leafbooru_core::models::PostId;

use super::tile::{Tile, TileState};

/// Bar space kept above the first row; the grid scrolls under it.
pub const BAR_SPACE: f32 = 64.0;
/// Gap between the floating search capsule and the first row.
pub const TOP_MARGIN: f32 = 8.0;
pub const SPACING: f32 = 6.0;
pub const GUTTER: f32 = 12.0;
pub const DEFAULT_TILE_WIDTH: f32 = 280.0;
/// Stored-settings clamps.
pub const TILE_WIDTH_RANGE: (f32, f32) = (160.0, 420.0);
pub const DEFAULT_ROW_HEIGHT: f32 = 220.0;
pub const ROW_HEIGHT_RANGE: (f32, f32) = (140.0, 360.0);
pub const JUSTIFIED_MAX_RATIO: f32 = 1.45;
pub const JUSTIFIED_MAX_PX: f32 = 420.0;
/// Mounted above/below the viewport; auto-page at 800 px remaining, re-arm
/// above 1600.
pub const BAND_PREFETCH_PX: f32 = 200.0;
pub const NEAR_END_PX: f32 = 800.0;
pub const NEAR_END_REARM_PX: f32 = 1600.0;
/// Thumbnail decode margin beyond the visible viewport, in viewport
/// heights on each side: one viewport of lookahead starts fetching and
/// decoding thumbnails before their tiles mount, so ordinary scrolling
/// rarely waits on a pop-in. A viewport (not a fixed px or tile count)
/// scales with window height and tile size on both desktop and phone;
/// the wider band is thumbnails only, and the image LRU still evicts
/// everything outside the mounted band.
pub const THUMB_PREFETCH_VIEWPORTS: f32 = 1.0;
/// Thumbnail scheduling: initial batch and LRU cap.
pub const INITIAL_BAND: usize = 40;
pub const IMAGE_LIMIT: usize = 80;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub fn bottom(self) -> f32 {
        self.y + self.height
    }
}

/// Which packing algorithm the grid uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GridMode {
    Waterfall,
    Justified,
}

/// Grid geometry; `content_width` excludes both gutters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GridSpec {
    /// Waterfall maximum tile width (settings clamp 160–420).
    pub tile_width: f32,
    /// Justified target row height (settings clamp 140–360).
    pub row_height: f32,
    pub spacing: f32,
    pub gutter: f32,
    /// `BAR_SPACE` + safe-area top.
    pub top_inset: f32,
}

impl Default for GridSpec {
    fn default() -> Self {
        Self {
            tile_width: DEFAULT_TILE_WIDTH,
            row_height: DEFAULT_ROW_HEIGHT,
            spacing: SPACING,
            gutter: GUTTER,
            top_inset: BAR_SPACE,
        }
    }
}

impl GridSpec {
    /// Apply the stored-settings clamps; `safe_top` is the system-bar inset.
    pub fn from_settings(tile_width: f32, row_height: f32, safe_top: f32) -> Self {
        Self {
            tile_width: clamp_or(tile_width, TILE_WIDTH_RANGE, DEFAULT_TILE_WIDTH),
            row_height: clamp_or(row_height, ROW_HEIGHT_RANGE, DEFAULT_ROW_HEIGHT),
            top_inset: BAR_SPACE + safe_top.max(0.0),
            ..Self::default()
        }
    }

    pub fn content_width(&self, viewport_width: f32) -> f32 {
        (viewport_width - 2.0 * self.gutter).max(0.0)
    }

    pub fn justified_max(&self) -> f32 {
        let target = sanitized_positive(self.row_height, DEFAULT_ROW_HEIGHT);
        (target * JUSTIFIED_MAX_RATIO).min(JUSTIFIED_MAX_PX)
    }
}

/// Place `tiles` in index order and return the content height. `content_width`
/// is the inner width, not the viewport width.
pub fn layout_tiles(
    tiles: &mut [Tile],
    mode: GridMode,
    content_width: f32,
    spec: &GridSpec,
) -> f32 {
    let aspects: Vec<f32> = tiles.iter().map(|tile| tile.aspect).collect();
    let (rects, content_height) = layout(mode, &aspects, content_width, spec);
    for (index, tile) in tiles.iter_mut().enumerate() {
        tile.index = index;
        let rect = rects.get(index).copied().unwrap_or_default();
        if tile.rect != rect {
            tile.rect = rect;
            tile.revision = tile.revision.wrapping_add(1);
        }
    }
    content_height
}

/// Compute one rect per aspect ratio plus the content height. Both packers
/// delegate to `core::layout`; this only adapts the result to [`Rect`].
pub fn layout(
    mode: GridMode,
    aspects: &[f32],
    content_width: f32,
    spec: &GridSpec,
) -> (Vec<Rect>, f32) {
    let (mut rects, content_height) = match mode {
        GridMode::Waterfall => waterfall_rects(aspects, content_width, spec),
        GridMode::Justified => justified_rects(aspects, content_width, spec),
    };
    let top_inset = spec.top_inset.max(0.0);
    for rect in &mut rects {
        rect.y += top_inset;
    }
    (rects, content_height + top_inset)
}

fn waterfall_rects(aspects: &[f32], content_width: f32, spec: &GridSpec) -> (Vec<Rect>, f32) {
    let tile_width = sanitized_positive(spec.tile_width, DEFAULT_TILE_WIDTH);
    let spacing = spec.spacing.max(0.0);
    let placed = waterfall_layout(aspects, content_width, tile_width, spacing);
    let step = placed.tile_width + spacing;
    let rects = placed
        .tiles
        .iter()
        .map(|tile| Rect {
            x: tile.column as f32 * step,
            y: tile.y,
            width: placed.tile_width,
            height: tile.height,
        })
        .collect();
    (rects, placed.content_height)
}

fn justified_rects(aspects: &[f32], container_width: f32, spec: &GridSpec) -> (Vec<Rect>, f32) {
    let target = sanitized_positive(spec.row_height, DEFAULT_ROW_HEIGHT);
    let max_height = sanitized_positive(
        spec.justified_max(),
        (DEFAULT_ROW_HEIGHT * JUSTIFIED_MAX_RATIO).min(JUSTIFIED_MAX_PX),
    );
    let placed = justified_layout(
        aspects,
        container_width,
        spec.spacing.max(0.0),
        target,
        max_height,
    );
    let rects = placed
        .tiles
        .iter()
        .map(|tile| Rect {
            x: tile.x,
            y: tile.y,
            width: tile.width,
            height: tile.height,
        })
        .collect();
    (rects, placed.content_height)
}

/// Inclusive-exclusive tile index range kept mounted. `last` is exclusive.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Band {
    pub first: usize,
    pub last: usize,
}

/// The visible band plus [`BAND_PREFETCH_PX`] on both sides. Tiles must be in
/// index order with non-decreasing `y` (both layouts guarantee that).
pub fn band(tiles: &[Tile], offset: f32, viewport_height: f32) -> Band {
    band_with_margin(tiles, offset, viewport_height, BAND_PREFETCH_PX)
}

/// The visible band plus [`THUMB_PREFETCH_VIEWPORTS`] of prefetch on both
/// sides: thumbnail requests should already be in flight (or landed) for
/// every tile the next viewport of scrolling can bring on screen.
pub fn thumb_band(tiles: &[Tile], offset: f32, viewport_height: f32) -> Band {
    let margin = viewport_height.max(0.0) * THUMB_PREFETCH_VIEWPORTS;
    band_with_margin(tiles, offset, viewport_height, margin)
}

/// Thumbnail-request extent for the `prefetch_thumbs` setting: on is the
/// wider [`thumb_band`] (±1 viewport); off is the mounted band only
/// ([`band`], ±[`BAND_PREFETCH_PX`]).
pub fn thumb_band_with_prefetch(
    tiles: &[Tile],
    offset: f32,
    viewport_height: f32,
    prefetch: bool,
) -> Band {
    if prefetch {
        thumb_band(tiles, offset, viewport_height)
    } else {
        band(tiles, offset, viewport_height)
    }
}

fn band_with_margin(tiles: &[Tile], offset: f32, viewport_height: f32, margin: f32) -> Band {
    if tiles.is_empty() || !(viewport_height > 0.0) {
        return Band::default();
    }
    let offset = offset.max(0.0);
    let top = (offset - margin).max(0.0);
    let bottom = offset + viewport_height + margin;
    let mut first = 0;
    while first < tiles.len() && tiles[first].rect.bottom() < top {
        first += 1;
    }
    let mut last = first;
    while last < tiles.len() && tiles[last].rect.y <= bottom {
        last += 1;
    }
    Band { first, last }
}

/// Post-based scroll anchor: the first tile not entirely above the
/// viewport top, plus where inside that tile the offset sits. Pixel
/// offsets do not survive a width change (column count and tile sizes
/// re-pack every tile), so scroll preservation stores this instead.
/// `fraction` is the in-tile position scaled by tile height, which
/// rescales with the tile when the width changes; `delta_px` keeps the
/// exact same-size restore and the above-tile case (offset in
/// `top_inset` or in the spacing gap, where it is not inside any tile).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollAnchor {
    pub id: PostId,
    /// `(offset - tile_top) / tile_height`, clamped to `0..=1`; 0 when
    /// the offset is above the tile (see `delta_px`).
    pub fraction: f32,
    /// `offset - tile_top` at capture, signed.
    pub delta_px: f32,
    /// Tile height at capture; an unchanged height restores by
    /// `delta_px` exactly, a changed one by `fraction`.
    pub tile_height: f32,
}

/// Anchor for `offset` over the current rects, or `None` when there is
/// no laid-out tile to anchor to (empty list, or every rect still at
/// its pre-layout zero size).
pub fn scroll_anchor(tiles: &[Tile], offset: f32) -> Option<ScrollAnchor> {
    if tiles.is_empty() || !offset.is_finite() {
        return None;
    }
    let offset = offset.max(0.0);
    let tile = tiles
        .iter()
        .find(|tile| tile.rect.bottom() > offset)
        .or_else(|| tiles.iter().rev().find(|tile| tile.rect.height > 0.0))?;
    if !(tile.rect.height > 0.0) {
        return None;
    }
    let delta_px = offset - tile.rect.y;
    let fraction = if delta_px >= 0.0 {
        (delta_px / tile.rect.height).clamp(0.0, 1.0)
    } else {
        0.0
    };
    Some(ScrollAnchor {
        id: tile.id,
        fraction,
        delta_px,
        tile_height: tile.rect.height,
    })
}

/// Pixel offset inside `anchor`'s tile under the current rects, or
/// `None` when the anchored post is no longer in the list. For an
/// in-tile anchor the result cuts the tile at the captured fraction,
/// so the anchored post is still at the viewport top after a
/// re-pack (another column's tile may cross the top edge too; no
/// single post owns the edge in both layouts).
pub fn offset_for_anchor(tiles: &[Tile], anchor: &ScrollAnchor) -> Option<f32> {
    let tile = tiles.iter().find(|tile| tile.id == anchor.id)?;
    if anchor.delta_px < 0.0 || tile.rect.height == anchor.tile_height {
        Some(tile.rect.y + anchor.delta_px)
    } else {
        Some(tile.rect.y + anchor.fraction * tile.rect.height)
    }
}

/// Ids inside `band`, for thumbnail LRU protection.
pub fn band_ids(tiles: &[Tile], band: Band) -> Vec<PostId> {
    let first = band.first.min(tiles.len());
    let last = band.last.min(tiles.len()).max(first);
    tiles[first..last].iter().map(|tile| tile.id).collect()
}

/// Number of distinct x positions in a placed grid. For the waterfall layout
/// these are the exact column steps.
pub fn column_count(tiles: &[Tile]) -> usize {
    let mut columns: HashSet<i32> = HashSet::new();
    for tile in tiles {
        columns.insert((tile.rect.x * 2.0).round() as i32);
    }
    columns.len().max(1)
}

/// Number of distinct laid-out rows; meaningful for the justified layout.
pub fn row_count(tiles: &[Tile]) -> usize {
    let mut rows: HashSet<i32> = HashSet::new();
    for tile in tiles {
        rows.insert((tile.rect.y * 2.0).round() as i32);
    }
    rows.len()
}

/// `(columns, rows)` for the a11y grid container. Waterfall columns are the
/// exact column steps; justified rows may have different counts, so the widest
/// row is the column count.
pub fn counts(mode: GridMode, tiles: &[Tile]) -> (usize, usize) {
    let columns = match mode {
        GridMode::Waterfall => column_count(tiles),
        GridMode::Justified => {
            let mut rows: HashMap<i32, usize> = HashMap::new();
            for tile in tiles {
                *rows.entry((tile.rect.y * 2.0).round() as i32).or_insert(0) += 1;
            }
            rows.values().copied().max().unwrap_or(1)
        }
    };
    (columns.max(1), row_count(tiles))
}

/// The tile one row above (`down == false`) or below `index`, in the same
/// column as far as the geometry allows. Rows are `y` bands; within the nearest
/// band the horizontally closest tile wins.
pub fn vertical_neighbor(tiles: &[Tile], index: usize, down: bool) -> Option<usize> {
    let current = tiles.get(index)?;
    let cx = current.rect.x + current.rect.width * 0.5;
    let mut best: Option<(usize, f32, f32)> = None;
    for (candidate, tile) in tiles.iter().enumerate() {
        if candidate == index {
            continue;
        }
        let dy = if down {
            tile.rect.y - current.rect.y
        } else {
            current.rect.y - tile.rect.y
        };
        if dy <= 0.5 {
            continue;
        }
        let dx = (tile.rect.x + tile.rect.width * 0.5 - cx).abs();
        let better = match best {
            None => true,
            Some((_, best_dy, best_dx)) => {
                dy < best_dy - 0.5 || ((dy - best_dy).abs() <= 0.5 && dx < best_dx)
            }
        };
        if better {
            best = Some((candidate, dy, dx));
        }
    }
    best.map(|(candidate, _, _)| candidate)
}

/// The tile about one viewport away in the key direction, preferring the
/// active column. Does not move past the first/last row.
pub fn page_neighbor(tiles: &[Tile], index: usize, viewport: f32, down: bool) -> Option<usize> {
    let current = tiles.get(index)?;
    let cx = current.rect.x + current.rect.width * 0.5;
    let target = if down {
        current.rect.y + viewport.max(1.0) * 0.9
    } else {
        current.rect.y - viewport.max(1.0) * 0.9
    };
    let mut best: Option<(usize, f32, f32)> = None;
    for (candidate, tile) in tiles.iter().enumerate() {
        if candidate == index {
            continue;
        }
        let beyond = if down {
            tile.rect.y > current.rect.y + 0.5
        } else {
            tile.rect.y < current.rect.y - 0.5
        };
        if !beyond {
            continue;
        }
        let dy = (tile.rect.y - target).abs();
        let dx = (tile.rect.x + tile.rect.width * 0.5 - cx).abs();
        let better = match best {
            None => true,
            Some((_, best_dy, best_dx)) => {
                dy < best_dy - 0.5 || ((dy - best_dy).abs() <= 0.5 && dx < best_dx)
            }
        };
        if better {
            best = Some((candidate, dy, dx));
        }
    }
    best.map(|(candidate, _, _)| candidate)
}
/// Auto-paging latch: trips at [`NEAR_END_PX`], re-arms only above
/// [`NEAR_END_REARM_PX`]. `reset` on every new search.
#[derive(Clone, Copy, Debug, Default)]
pub struct NearEndLatch {
    fired: bool,
}

impl NearEndLatch {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn fired(self) -> bool {
        self.fired
    }

    pub fn reset(&mut self) {
        self.fired = false;
    }

    /// Feed the current scroll geometry; returns `true` only on the update
    /// that trips the latch.
    pub fn update(&mut self, content_height: f32, offset: f32, viewport_height: f32) -> bool {
        let remaining = content_height - (offset.max(0.0) + viewport_height.max(0.0));
        if remaining > NEAR_END_REARM_PX {
            self.fired = false;
        } else if remaining <= NEAR_END_PX && !self.fired {
            self.fired = true;
            return true;
        }
        false
    }
}

/// One scroll sample for the viewport callback: feeds the latch and applies the
/// launch guard. Returns `true` only for a trip that should page. A trip the
/// guard rejects (offset still at the top, page taller than the viewport) leaves
/// the latch armed, so the first real scroll can still trip it.
pub fn near_end_trip(
    latch: &mut NearEndLatch,
    content_height: f32,
    offset: f32,
    viewport_height: f32,
) -> bool {
    if !latch.update(content_height, offset, viewport_height) {
        return false;
    }
    let allow = offset > 0.5 || (viewport_height > 0.0 && content_height <= viewport_height + 1.0);
    if !allow {
        latch.reset();
    }
    allow
}

/// One thumbnail the worker pool should fetch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThumbRequest {
    pub id: PostId,
    pub video: bool,
}

/// Requests for exactly `band` (callers pass [`thumb_band`] for the
/// prefetch extent), skipping ids that are pending, failed, already have a
/// cached path, or have no media URL.
pub fn thumb_requests(
    tiles: &[Tile],
    band: Band,
    pending: &HashSet<PostId>,
    failed: &HashSet<PostId>,
) -> Vec<ThumbRequest> {
    if tiles.is_empty() || band.last <= band.first {
        return Vec::new();
    }
    let first = band.first.min(tiles.len());
    let last = band.last.min(tiles.len()).max(first);
    let mut requests = Vec::new();
    for tile in &tiles[first..last] {
        if pending.contains(&tile.id) || failed.contains(&tile.id) {
            continue;
        }
        // A known path means the image was evicted, not lost; the view
        // re-attaches it locally instead of asking the pool again.
        if tile.thumb_path.is_some() {
            continue;
        }
        if tile.state == TileState::NoPreview || !tile.post.has_media_urls() {
            continue;
        }
        requests.push(ThumbRequest {
            id: tile.id,
            video: tile.video,
        });
    }
    requests
}

/// Drop least-recently-used ids until at most `limit` remain, never touching
/// ids in `visible`. The cap is soft while the visible set alone exceeds it.
pub fn lru_evictions(lru: &mut VecDeque<PostId>, limit: usize, visible: &[PostId]) -> Vec<PostId> {
    if lru.len() <= limit {
        return Vec::new();
    }
    let mut evicted = Vec::new();
    let mut attempts = lru.len();
    while lru.len() > limit && attempts > 0 {
        attempts -= 1;
        let Some(id) = lru.pop_front() else { break };
        if visible.contains(&id) {
            lru.push_back(id);
        } else {
            evicted.push(id);
        }
    }
    evicted
}

fn sanitized_positive(value: f32, fallback: f32) -> f32 {
    if value.is_finite() && value > 0.0 {
        value
    } else {
        fallback
    }
}

fn clamp_or(value: f32, range: (f32, f32), fallback: f32) -> f32 {
    if value.is_finite() {
        value.clamp(range.0, range.1)
    } else {
        fallback
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::grid::tile::tiles_from_posts;
    use leafbooru_core::models::{MediaKind, Post};
    use std::path::PathBuf;

    fn post(id: PostId) -> Post {
        Post {
            id,
            source_id: id.to_string(),
            width: 800,
            height: 600,
            tags: Vec::new(),
            kind: MediaKind::Image,
            score: 0,
            preview_url: Some(format!("https://cdn.example/{id}/preview.jpg")),
            sample_url: None,
            file_url: Some(format!("https://cdn.example/{id}/file.jpg")),
            post_url: None,
            rating: None,
            file_size: None,
            duration_ms: None,
            created_at: None,
            uploader: None,
            source_url: None,
            extension: Some("jpg".to_owned()),
            parent_id: None,
            has_children: None,
        }
    }

    fn deterministic_aspects(seed: u64, count: usize) -> Vec<f32> {
        let mut state = seed;
        (0..count)
            .map(|index| {
                state = state
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                let unit = ((state >> 33) as f32) / (u32::MAX >> 1) as f32;
                match index % 41 {
                    0 => 0.0,
                    1 => -1.5,
                    2 => f32::NAN,
                    3 => f32::INFINITY,
                    _ => 0.35 + unit * 2.85,
                }
            })
            .collect()
    }

    fn grid_tiles(count: u64, spec: &GridSpec) -> Vec<Tile> {
        let posts = (1..=count).map(|id| {
            let mut post = post(id);
            post.width = 500 + (id as u32 * 37) % 700;
            post.height = 400 + (id as u32 * 53) % 900;
            post
        });
        let mut tiles = tiles_from_posts(posts);
        layout_tiles(
            &mut tiles,
            GridMode::Waterfall,
            spec.content_width(1000.0),
            spec,
        );
        tiles
    }

    fn assert_band(tiles: &[Tile], band: Band, offset: f32, viewport_height: f32) {
        let top = (offset - BAND_PREFETCH_PX).max(0.0);
        let bottom = offset + viewport_height + BAND_PREFETCH_PX;
        for tile in &tiles[..band.first] {
            assert!(
                tile.rect.bottom() < top,
                "tile {} is above the prefetched band",
                tile.index
            );
        }
        if band.first < tiles.len() {
            assert!(tiles[band.first].rect.bottom() >= top);
        }
        for tile in &tiles[band.first..band.last] {
            assert!(
                tile.rect.y <= bottom,
                "tile {} is below the prefetched band",
                tile.index
            );
        }
        if band.last < tiles.len() {
            assert!(tiles[band.last].rect.y > bottom);
        }
    }

    #[test]
    fn spec_defaults_and_clamps_follow_the_port_map() {
        let spec = GridSpec::default();
        assert_eq!(spec.tile_width, 280.0);
        assert_eq!(spec.row_height, 220.0);
        assert_eq!(spec.spacing, 6.0);
        assert_eq!(spec.gutter, 12.0);
        assert_eq!(spec.top_inset, BAR_SPACE);
        assert_eq!(spec.content_width(1280.0), 1256.0);
        assert!((spec.justified_max() - 319.0).abs() < 0.001);

        let clamped = GridSpec::from_settings(1000.0, 100.0, 24.0);
        assert_eq!(clamped.tile_width, 420.0);
        assert_eq!(clamped.row_height, 140.0);
        assert_eq!(clamped.top_inset, BAR_SPACE + 24.0);

        let clamped = GridSpec::from_settings(10.0, 1000.0, 0.0);
        assert_eq!(clamped.tile_width, 160.0);
        assert_eq!(clamped.row_height, 360.0);

        let garbage = GridSpec::from_settings(f32::NAN, f32::NAN, f32::NAN);
        assert_eq!(garbage.tile_width, DEFAULT_TILE_WIDTH);
        assert_eq!(garbage.row_height, DEFAULT_ROW_HEIGHT);
        assert_eq!(garbage.top_inset, BAR_SPACE);
    }

    #[test]
    fn waterfall_matches_core_layout_for_200_aspects() {
        let aspects = deterministic_aspects(0x5eed, 200);
        let spec = GridSpec::default();
        let content_width = spec.content_width(1280.0);
        let (rects, content_height) = layout(GridMode::Waterfall, &aspects, content_width, &spec);
        let placed = waterfall_layout(&aspects, content_width, spec.tile_width, spec.spacing);

        assert_eq!(rects.len(), placed.tiles.len());
        let step = placed.tile_width + spec.spacing;
        for (rect, tile) in rects.iter().zip(&placed.tiles) {
            assert_eq!(rect.x, tile.column as f32 * step);
            assert_eq!(rect.y, tile.y + spec.top_inset);
            assert_eq!(rect.width, placed.tile_width);
            assert_eq!(rect.height, tile.height);
        }
        assert_eq!(content_height, placed.content_height + spec.top_inset);
    }

    #[test]
    fn justified_matches_core_layout_for_200_aspects() {
        let aspects = deterministic_aspects(0xbeef, 200);
        let spec = GridSpec::default();
        let content_width = spec.content_width(1280.0);
        let (rects, content_height) = layout(GridMode::Justified, &aspects, content_width, &spec);
        let placed = justified_layout(
            &aspects,
            content_width,
            spec.spacing,
            spec.row_height,
            spec.justified_max(),
        );

        assert_eq!(rects.len(), placed.tiles.len());
        for (rect, tile) in rects.iter().zip(&placed.tiles) {
            assert_eq!(rect.x, tile.x);
            assert_eq!(rect.y, tile.y + spec.top_inset);
            assert_eq!(rect.width, tile.width);
            assert_eq!(rect.height, tile.height);
        }
        assert_eq!(content_height, placed.content_height + spec.top_inset);
    }

    #[test]
    fn grid_counts_follow_the_layout_mode() {
        let spec = GridSpec::default();
        let content = spec.content_width(1000.0);
        let mut tiles = grid_tiles(20, &spec);
        let aspects: Vec<f32> = tiles.iter().map(|tile| tile.aspect).collect();
        let placed = waterfall_layout(&aspects, content, spec.tile_width, spec.spacing);
        let (columns, rows) = counts(GridMode::Waterfall, &tiles);
        assert_eq!(columns, placed.columns);
        assert_eq!(rows, row_count(&tiles));

        layout_tiles(&mut tiles, GridMode::Justified, content, &spec);
        let (columns, rows) = counts(GridMode::Justified, &tiles);
        assert_eq!(rows, row_count(&tiles));
        assert!(rows >= 2, "20 tiles form justified rows");
        assert!(
            columns * rows >= tiles.len(),
            "every tile fits the reported rows: {columns} x {rows} < {}",
            tiles.len()
        );
    }

    #[test]
    fn band_covers_the_viewport_at_start_middle_and_end() {
        let spec = GridSpec::default();
        let tiles = grid_tiles(120, &spec);
        let content_height = tiles
            .iter()
            .map(|tile| tile.rect.bottom())
            .fold(0.0, f32::max);
        let viewport = 800.0;

        let start = band(&tiles, 0.0, viewport);
        assert_eq!(start.first, 0);
        assert!(start.last > 0 && start.last < tiles.len());
        assert_band(&tiles, start, 0.0, viewport);

        let mid_offset = content_height / 2.0;
        let mid = band(&tiles, mid_offset, viewport);
        assert!(mid.first > 0 && mid.last < tiles.len());
        assert_band(&tiles, mid, mid_offset, viewport);

        let end_offset = (content_height - viewport).max(0.0);
        let end = band(&tiles, end_offset, viewport);
        assert!(end.first > 0 && end.last == tiles.len());
        assert_band(&tiles, end, end_offset, viewport);

        assert_eq!(band(&tiles, 0.0, 0.0), Band::default());
        assert_eq!(band(&[], 0.0, viewport), Band::default());
    }

    #[test]
    fn band_survives_a_remount_at_the_same_offset() {
        let spec = GridSpec::default();
        let tiles = grid_tiles(120, &spec);
        let content_height = tiles
            .iter()
            .map(|tile| tile.rect.bottom())
            .fold(0.0, f32::max);
        let offsets = [
            0.0,
            1234.5,
            content_height / 2.0,
            (content_height - 800.0).max(0.0),
        ];

        for offset in offsets {
            let before = band(&tiles, offset, 800.0);
            assert!(before.last > before.first);
            let remounted = grid_tiles(120, &spec);
            assert_eq!(band(&remounted, offset, 800.0), before);
            assert_eq!(band_ids(&remounted, before), band_ids(&tiles, before));
        }
    }

    #[test]
    fn scroll_anchor_round_trips_at_the_same_size() {
        let spec = GridSpec::default();
        let tiles = grid_tiles(120, &spec);
        let offset = tiles[30].rect.y + tiles[30].rect.height * 0.4;
        let anchor = scroll_anchor(&tiles, offset).expect("laid-out anchor");
        assert_eq!(anchor.id, tiles[30].id);
        assert!(
            (anchor.fraction - 0.4).abs() < 0.01,
            "fraction {}",
            anchor.fraction
        );
        let restored = offset_for_anchor(&tiles, &anchor).expect("anchor tile present");
        assert!(
            (restored - offset).abs() < 0.01,
            "same-size restore is exact: {restored} vs {offset}"
        );
        assert_eq!(
            scroll_anchor(&tiles, restored).expect("re-anchor").id,
            anchor.id
        );
    }

    #[test]
    fn scroll_anchor_fraction_rescales_to_a_new_width() {
        let spec = GridSpec::default();
        let mut tiles = grid_tiles(120, &spec);
        let offset = tiles[30].rect.y + tiles[30].rect.height * 0.4;
        let anchor = scroll_anchor(&tiles, offset).expect("laid-out anchor");

        // 1280 -> 800 viewport: tile width, heights and tops all move.
        layout_tiles(
            &mut tiles,
            GridMode::Waterfall,
            spec.content_width(800.0),
            &spec,
        );
        let restored = offset_for_anchor(&tiles, &anchor).expect("anchor tile present");
        let tile = tiles
            .iter()
            .find(|tile| tile.id == anchor.id)
            .expect("tile");
        assert!(
            tile.rect.y <= restored && restored < tile.rect.bottom(),
            "restore lands inside the anchor tile: {restored} in {:?}",
            tile.rect
        );
        // The invariant a single-post anchor can promise in a
        // staggered packing: the viewport top still cuts the anchor
        // tile at the same in-tile fraction. (Another column's tile
        // may also cross the top edge after a re-pack; no single post
        // owns the edge in both layouts.)
        let fraction = (restored - tile.rect.y) / tile.rect.height;
        assert!(
            (fraction - anchor.fraction).abs() < 0.01,
            "in-tile fraction preserved: {fraction} vs {}",
            anchor.fraction
        );
    }

    #[test]
    fn scroll_anchor_above_the_first_tile_keeps_its_pixel_delta() {
        let spec = GridSpec::default();
        let mut tiles = grid_tiles(20, &spec);
        let anchor = scroll_anchor(&tiles, 0.0).expect("top anchor");
        assert_eq!(anchor.id, tiles[0].id);
        assert!(
            anchor.delta_px < 0.0,
            "at the top the offset sits in the inset above tile 0: {anchor:?}"
        );
        assert_eq!(offset_for_anchor(&tiles, &anchor), Some(0.0));

        layout_tiles(
            &mut tiles,
            GridMode::Waterfall,
            spec.content_width(390.0),
            &spec,
        );
        let restored = offset_for_anchor(&tiles, &anchor).expect("anchor tile present");
        assert!(
            (restored - 0.0).abs() < 0.01,
            "the inset distance survives a width change: {restored}"
        );
    }

    #[test]
    fn scroll_anchor_missing_empty_and_unlaid_tiles_have_no_anchor() {
        let spec = GridSpec::default();
        let mut tiles = grid_tiles(20, &spec);
        let anchor = scroll_anchor(&tiles, tiles[15].rect.y + 1.0).expect("anchor");
        let rest = tiles.split_off(10);
        assert_eq!(
            offset_for_anchor(&tiles, &anchor),
            None,
            "post left the list"
        );
        drop(rest);
        assert_eq!(scroll_anchor(&[], 0.0), None);
        let unlaid = tiles_from_posts((1..=5u64).map(post));
        assert_eq!(scroll_anchor(&unlaid, 0.0), None, "zero-size rects");
        assert_eq!(scroll_anchor(&tiles, f32::NAN), None);
    }

    #[test]
    fn near_end_latches_at_800_and_rearms_only_above_1600() {
        let mut latch = NearEndLatch::new();
        // 2200 px remain: idle.
        assert!(!latch.update(3000.0, 0.0, 800.0));
        assert!(!latch.fired());
        // Exactly 800 px remain: trips once.
        assert!(latch.update(1600.0, 0.0, 800.0));
        assert!(latch.fired());
        // Still near the end: no second trip.
        assert!(!latch.update(1600.0, 0.0, 800.0));
        assert!(!latch.update(1500.0, 100.0, 800.0));
        // Exactly 1600 px remaining is not enough to re-arm.
        assert!(!latch.update(2400.0, 0.0, 800.0));
        assert!(latch.fired());
        // Above 1600 px re-arms.
        assert!(!latch.update(2400.1, 0.0, 800.0));
        assert!(!latch.fired());
        // And it trips again at the end.
        assert!(latch.update(1600.0, 0.0, 800.0));
        latch.reset();
        assert!(!latch.fired());
        assert!(latch.update(1600.0, 0.0, 800.0));
    }

    #[test]
    fn thumb_requests_skip_pending_failed_known_and_no_media() {
        let mut posts: Vec<Post> = (1..=20).map(post).collect();
        posts[2].preview_url = None;
        posts[2].sample_url = None;
        posts[2].file_url = None;
        posts[8].kind = MediaKind::Video;
        let mut tiles = tiles_from_posts(posts);
        for (index, tile) in tiles.iter_mut().enumerate() {
            tile.index = index;
        }
        tiles[6].thumb_path = Some(PathBuf::from("/cache/thumb.jpg"));
        tiles[6].state = TileState::Ready;

        let pending: HashSet<PostId> = [4].into_iter().collect();
        let failed: HashSet<PostId> = [6].into_iter().collect();
        let requests = thumb_requests(&tiles, Band { first: 0, last: 10 }, &pending, &failed);
        let ids: Vec<PostId> = requests.iter().map(|request| request.id).collect();
        // Exactly the band: id 3 has no media, 4 is pending, 6 is failed
        // and already known, 7 already has a cached path.
        let expected: Vec<PostId> = (1..=10).filter(|id| ![3, 4, 6, 7].contains(id)).collect();
        assert_eq!(ids, expected);
        assert!(
            requests
                .iter()
                .any(|request| request.id == 9 && request.video)
        );

        // A smaller band requests only its own tiles.
        let requests = thumb_requests(&tiles, Band { first: 0, last: 2 }, &pending, &failed);
        assert_eq!(requests.first().map(|request| request.id), Some(1));
        assert_eq!(requests.last().map(|request| request.id), Some(2));

        let requests = thumb_requests(
            &tiles,
            Band {
                first: 15,
                last: 20,
            },
            &pending,
            &failed,
        );
        assert_eq!(requests.first().map(|request| request.id), Some(16));
        assert_eq!(requests.last().map(|request| request.id), Some(20));
    }

    #[test]
    fn thumb_band_extends_one_viewport_beyond_visible_not_two() {
        let spec = GridSpec::default();
        let tiles = grid_tiles(120, &spec);
        let content_height = tiles
            .iter()
            .map(|tile| tile.rect.bottom())
            .fold(0.0, f32::max);
        let viewport = 800.0;
        let offset = content_height / 2.0;
        let visible_top = offset;
        let visible_bottom = offset + viewport;
        let band = thumb_band(&tiles, offset, viewport);
        assert!(band.last > band.first && band.first > 0 && band.last < tiles.len());

        // Below the fold: tiles within one viewport past the visible
        // bottom are in the band; tiles past two viewports are not.
        let below = tiles
            .iter()
            .enumerate()
            .filter(|(_, tile)| {
                tile.rect.y > visible_bottom && tile.rect.y <= visible_bottom + viewport
            })
            .collect::<Vec<_>>();
        assert!(!below.is_empty(), "a below-fold row sits within the margin");
        for (index, _) in below {
            assert!(
                (band.first..band.last).contains(&index),
                "below-fold tile {index} is inside the thumb band"
            );
        }
        let far_below = tiles
            .iter()
            .enumerate()
            .filter(|(_, tile)| tile.rect.y > visible_bottom + 2.0 * viewport)
            .collect::<Vec<_>>();
        assert!(!far_below.is_empty(), "tiles exist past twice the margin");
        for (index, _) in far_below {
            assert!(
                !(band.first..band.last).contains(&index),
                "tile {index} beyond twice the margin stays out"
            );
        }

        // Above the fold mirrors it.
        let above = tiles
            .iter()
            .enumerate()
            .filter(|(_, tile)| {
                tile.rect.bottom() < visible_top && tile.rect.bottom() >= visible_top - viewport
            })
            .collect::<Vec<_>>();
        assert!(
            !above.is_empty(),
            "an above-fold row sits within the margin"
        );
        for (index, _) in above {
            assert!(
                (band.first..band.last).contains(&index),
                "above-fold tile {index} is inside the thumb band"
            );
        }
        for (index, tile) in tiles.iter().enumerate() {
            if tile.rect.bottom() < visible_top - viewport {
                assert!(
                    !(band.first..band.last).contains(&index),
                    "tile {index} above twice the margin stays out"
                );
            }
        }

        assert_eq!(thumb_band(&tiles, 0.0, 0.0), Band::default());
        assert_eq!(thumb_band(&[], 0.0, viewport), Band::default());
    }

    #[test]
    fn thumb_band_with_prefetch_off_is_the_mounted_band_only() {
        let spec = GridSpec::default();
        let tiles = grid_tiles(120, &spec);
        let content_height = tiles
            .iter()
            .map(|tile| tile.rect.bottom())
            .fold(0.0, f32::max);
        let offset = content_height / 2.0;
        let viewport = 800.0;

        let mounted = band(&tiles, offset, viewport);
        assert_eq!(
            thumb_band_with_prefetch(&tiles, offset, viewport, false),
            mounted,
            "prefetch off requests exactly the mounted band"
        );
        let wide = thumb_band(&tiles, offset, viewport);
        assert_eq!(
            thumb_band_with_prefetch(&tiles, offset, viewport, true),
            wide,
            "prefetch on keeps the ±1 viewport extent"
        );
        assert!(
            wide.first < mounted.first && wide.last > mounted.last,
            "the wide band strictly contains the mounted band at mid-grid: {wide:?} vs {mounted:?}"
        );
        assert_eq!(
            thumb_band_with_prefetch(&tiles, 0.0, 0.0, false),
            Band::default()
        );
        assert_eq!(
            thumb_band_with_prefetch(&[], 0.0, viewport, true),
            Band::default()
        );
    }

    #[test]
    fn lru_eviction_protects_visible_ids() {
        assert_eq!(IMAGE_LIMIT, 80);

        let visible: Vec<PostId> = (100..140).collect();
        let mut lru: VecDeque<PostId> = (100..200).collect();
        let evicted = lru_evictions(&mut lru, IMAGE_LIMIT, &visible);
        assert_eq!(evicted, (140..160).collect::<Vec<_>>());
        assert_eq!(lru.len(), IMAGE_LIMIT);
        assert!(evicted.iter().all(|id| !visible.contains(id)));

        // Everything visible: the cap stays soft and nothing is dropped.
        let mut all_visible: VecDeque<PostId> = (0..100).collect();
        let protected: Vec<PostId> = (0..100).collect();
        assert!(lru_evictions(&mut all_visible, IMAGE_LIMIT, &protected).is_empty());
        assert_eq!(all_visible.len(), 100);
    }
}
