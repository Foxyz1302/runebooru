//! Grid placement shared by every shell: the waterfall from leafbooru's
//! `waterfall_layout.dart` and the justified-row packer from
//! `leaf-widgets::waterfall::justified`. Kept in core so tests and any
//! frontend share the same geometry.

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WaterfallTile {
    pub index: usize,
    pub column: usize,
    pub y: f32,
    pub height: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct WaterfallLayout {
    pub columns: usize,
    pub tile_width: f32,
    pub tiles: Vec<WaterfallTile>,
    pub content_height: f32,
}

/// First row left-to-right, then the shortest column, lowest index on ties.
/// Only `spacing` separates tiles; no other vertical or horizontal gaps.
pub fn waterfall_layout(
    aspect_ratios: &[f32],
    cross_axis_extent: f32,
    max_tile_extent: f32,
    spacing: f32,
) -> WaterfallLayout {
    let extent = cross_axis_extent.max(0.0);
    let columns = ((extent / (max_tile_extent + spacing)).ceil() as usize).max(1);
    let tile_width = (extent - spacing * (columns as f32 - 1.0)).max(0.0) / columns as f32;
    let mut trailing = vec![0.0f32; columns];
    let mut tiles = Vec::with_capacity(aspect_ratios.len());

    for (index, &aspect) in aspect_ratios.iter().enumerate() {
        let aspect = if aspect.is_finite() && aspect > 0.0 {
            aspect
        } else {
            1.0
        };
        let (column, y) = if index < columns {
            (index, 0.0)
        } else {
            let mut best = 0;
            for c in 1..columns {
                if trailing[c] < trailing[best] - 0.001 {
                    best = c;
                }
            }
            (best, trailing[best] + spacing)
        };
        let height = tile_width / aspect;
        trailing[column] = y + height;
        tiles.push(WaterfallTile {
            index,
            column,
            y,
            height,
        });
    }

    WaterfallLayout {
        columns,
        tile_width,
        tiles,
        content_height: trailing.iter().copied().fold(0.0f32, f32::max),
    }
}

/// One tile placed by [`justified_layout`], in container coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct JustifiedTile {
    pub index: usize,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// Justified rows plus the content height (which excludes trailing spacing).
#[derive(Clone, Debug, PartialEq)]
pub struct JustifiedLayout {
    pub tiles: Vec<JustifiedTile>,
    pub content_height: f32,
}

/// Rows never get shorter than this, even if the caller's cap says so.
pub const MIN_ROW_HEIGHT: f32 = 100.0;

const DEFAULT_JUSTIFIED_TARGET: f32 = 220.0;
const DEFAULT_JUSTIFIED_MAX: f32 = 320.0;

fn sanitized_aspect(aspect: f32) -> f32 {
    if aspect.is_finite() && aspect > 0.0 {
        aspect
    } else {
        1.0
    }
}

fn sanitized_positive(value: f32, fallback: f32) -> f32 {
    if value.is_finite() && value > 0.0 {
        value
    } else {
        fallback
    }
}

/// Row height that makes `sum_aspect` fill `available` width, clamped into
/// `[MIN_ROW_HEIGHT, max_row_height]`. The max is raised to the minimum when
/// the caller supplies a smaller cap, so `f32::clamp` never sees min > max.
fn row_height_for(sum_aspect: f32, available: f32, max_row_height: f32) -> f32 {
    let natural = if sum_aspect > 0.0 {
        available / sum_aspect
    } else {
        max_row_height
    };
    natural.clamp(MIN_ROW_HEIGHT, max_row_height.max(MIN_ROW_HEIGHT))
}

/// Place one row left-to-right at `y`; returns the next row's top.
fn place_row(
    aspects: &[f32],
    start: usize,
    end: usize,
    row_height: f32,
    spacing: f32,
    y: f32,
    tiles: &mut Vec<JustifiedTile>,
) -> f32 {
    let mut x = 0.0;
    for (index, &aspect) in aspects.iter().enumerate().take(end).skip(start) {
        let width = aspect * row_height;
        tiles.push(JustifiedTile {
            index,
            x,
            y,
            width,
            height: row_height,
        });
        x += width + spacing;
    }
    y + row_height + spacing
}

/// Pack `aspects` into full-width justified rows.
///
/// A row closes as soon as its tiles, rendered at `target_row_height`, would
/// cover the usable width (`container_width - spacing * (count - 1)`). Its
/// height is then `available / sum_aspect`, clamped to
/// `[MIN_ROW_HEIGHT, max_row_height]`, and every tile gets
/// `aspect * row_height` of width.
///
/// The last row is incomplete by definition. It stays at `target_row_height`
/// and left-aligned. Pre-stretching a nearly-full trailing row would make it
/// jump every time a page appends items (it stops being the last row), which
/// reads as reordering while scrolling; closed rows are prefix-stable.
pub fn justified_layout(
    aspects: &[f32],
    container_width: f32,
    spacing: f32,
    target_row_height: f32,
    max_row_height: f32,
) -> JustifiedLayout {
    let width = container_width.max(0.0);
    let spacing = spacing.max(0.0);
    let target = sanitized_positive(target_row_height, DEFAULT_JUSTIFIED_TARGET);
    let max_height = sanitized_positive(max_row_height, DEFAULT_JUSTIFIED_MAX);
    let aspects: Vec<f32> = aspects.iter().copied().map(sanitized_aspect).collect();
    let mut tiles = Vec::with_capacity(aspects.len());
    let mut y = 0.0f32;
    let mut row_start = 0usize;
    let mut sum_aspect = 0.0f32;

    for (index, &aspect) in aspects.iter().enumerate() {
        sum_aspect += aspect;
        let count = index + 1 - row_start;
        let available = (width - spacing * (count - 1) as f32).max(0.0);
        if sum_aspect * target >= available {
            let height = row_height_for(sum_aspect, available, max_height);
            y = place_row(
                &aspects,
                row_start,
                index + 1,
                height,
                spacing,
                y,
                &mut tiles,
            );
            row_start = index + 1;
            sum_aspect = 0.0;
        }
    }

    if row_start < aspects.len() {
        // The trailing row is incomplete. Keep it at the target height and
        // left-aligned: pre-stretching it would change its geometry on every
        // appended page and read as the grid reflowing while the user scrolls.
        let height = target.min(max_height.max(MIN_ROW_HEIGHT));
        y = place_row(
            &aspects,
            row_start,
            aspects.len(),
            height,
            spacing,
            y,
            &mut tiles,
        );
    }

    // `y` includes the spacing after the last row; content height must not.
    let content_height = if tiles.is_empty() {
        0.0
    } else {
        (y - spacing).max(0.0)
    };
    JustifiedLayout {
        tiles,
        content_height,
    }
}

/// Fit `aspect` (width / height) inside the available box without stretching.
/// Returns `(width, height)` of the fitted media box.
pub fn contain_size(available_width: f32, available_height: f32, aspect: f32) -> (f32, f32) {
    let w = available_width.max(0.0);
    let h = available_height.max(0.0);
    let aspect = if aspect.is_finite() && aspect > 0.0 {
        aspect
    } else {
        1.0
    };
    if w <= 0.0 || h <= 0.0 {
        return (0.0, 0.0);
    }
    if w / h > aspect {
        (h * aspect, h)
    } else {
        (w, w / aspect)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(layout: &JustifiedLayout) -> Vec<Vec<&JustifiedTile>> {
        let mut rows: Vec<Vec<&JustifiedTile>> = Vec::new();
        for tile in &layout.tiles {
            match rows.last_mut() {
                Some(row) if (row[0].y - tile.y).abs() < 0.01 => row.push(tile),
                _ => rows.push(vec![tile]),
            }
        }
        rows
    }

    fn extent(row: &[&JustifiedTile], spacing: f32) -> f32 {
        row.iter().map(|tile| tile.width).sum::<f32>() + spacing * (row.len() as f32 - 1.0)
    }

    #[test]
    fn justified_full_rows_fill_the_container() {
        let layout = justified_layout(&[1.0; 10], 1000.0, 4.0, 220.0, 320.0);
        let rows = rows(&layout);
        assert_eq!(rows.len(), 2);
        for row in &rows {
            assert!((extent(row, 4.0) - 1000.0).abs() <= 0.5);
            let height = row[0].height;
            for tile in row {
                assert!((tile.height - height).abs() < 0.01);
            }
        }
    }

    #[test]
    fn justified_row_heights_stay_within_bounds() {
        let aspects = [0.5, 2.0, 1.0, 3.0, 0.75, 1.5, 2.5, 1.0, 1.2, 0.8, 4.0];
        let layout = justified_layout(&aspects, 1000.0, 4.0, 220.0, 320.0);
        for (tile, aspect) in layout.tiles.iter().zip(aspects) {
            assert!(
                tile.height >= MIN_ROW_HEIGHT - 0.01,
                "height {} below min",
                tile.height
            );
            assert!(
                tile.height <= 320.0 + 0.01,
                "height {} above max",
                tile.height
            );
            assert!((tile.width - aspect * tile.height).abs() < 0.01);
        }
    }

    #[test]
    fn justified_trailing_row_is_left_aligned_and_not_stretched() {
        let aspects = [1.0, 1.0, 1.0, 1.0, 1.0, 3.0];
        let layout = justified_layout(&aspects, 1000.0, 6.0, 220.0, 319.0);
        let rows = rows(&layout);

        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].len(), 1);
        assert_eq!(rows[1][0].x, 0.0);
        assert!((rows[1][0].height - 220.0).abs() < 0.01);
        assert!((rows[1][0].width - 660.0).abs() < 0.01);
        assert!(extent(&rows[1], 6.0) < 1000.0 - 1.0);
        assert!(
            (rows[1][0].y - (rows[0][0].y + rows[0][0].height + 6.0)).abs() < 0.01,
            "the trailing row must sit directly under the closed row"
        );
        assert!((layout.content_height - (rows[1][0].y + rows[1][0].height)).abs() < 0.01);
    }

    #[test]
    fn justified_short_last_row_keeps_target_height_and_left_aligns() {
        // The trailing 2:1 tile covers only 440 px at target (< 60%).
        let layout = justified_layout(&[1.0, 1.0, 1.0, 1.0, 1.0, 2.0], 1000.0, 4.0, 220.0, 320.0);
        let rows = rows(&layout);
        assert_eq!(rows.len(), 2);
        assert!((rows[1][0].height - 220.0).abs() < 0.01);
        assert!((rows[1][0].width - 440.0).abs() < 0.01);
        assert_eq!(rows[1][0].x, 0.0);
        assert!((rows[1][0].y - (196.8 + 4.0)).abs() < 0.01);
    }

    #[test]
    fn justified_invalid_aspects_are_treated_as_one() {
        let layout = justified_layout(
            &[0.0, -1.0, f32::NAN, f32::INFINITY],
            600.0,
            4.0,
            220.0,
            320.0,
        );
        assert_eq!(layout.tiles.len(), 4);
        for tile in &layout.tiles {
            assert!(tile.width.is_finite() && tile.width > 0.0);
            assert!(tile.height.is_finite() && tile.height > 0.0);
            assert!(tile.x.is_finite() && tile.y.is_finite());
        }
        // First three fit one row at the same height; the fourth trails.
        assert!((layout.tiles[0].height - layout.tiles[2].height).abs() < 0.01);
        assert!(layout.tiles[3].y > layout.tiles[2].y);
    }

    #[test]
    fn justified_content_height_excludes_trailing_spacing() {
        let layout = justified_layout(&[1.0; 10], 1000.0, 4.0, 220.0, 320.0);
        let last = layout.tiles.last().unwrap();
        assert!((layout.content_height - (last.y + last.height)).abs() < 0.01);
    }

    #[test]
    fn justified_row_floor_raises_a_low_cap() {
        let layout = justified_layout(&[1.0], 1000.0, 4.0, 220.0, 50.0);
        assert_eq!(layout.tiles.len(), 1);
        assert!((layout.tiles[0].height - MIN_ROW_HEIGHT).abs() < 0.01);
        assert!((layout.tiles[0].width - MIN_ROW_HEIGHT).abs() < 0.01);
    }
}
