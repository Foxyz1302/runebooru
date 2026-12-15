//! Debug and environment flags. Each flag is read once per process; per-tile
//! and per-tick code must not call `std::env`.

use std::sync::OnceLock;

fn flag(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|v| v != "0" && v != "false")
}

static DETAIL_LOG: OnceLock<bool> = OnceLock::new();
static THUMB_LOG: OnceLock<bool> = OnceLock::new();
static GRID_LOG: OnceLock<bool> = OnceLock::new();
static NO_OVERLAYS: OnceLock<bool> = OnceLock::new();
static NO_IMAGES: OnceLock<bool> = OnceLock::new();
static EMPTY_TILES: OnceLock<bool> = OnceLock::new();
static TILE_CLIP: OnceLock<bool> = OnceLock::new();
static CHIP_CLIP: OnceLock<bool> = OnceLock::new();
static CHIP_TRUNCATE: OnceLock<bool> = OnceLock::new();
static NO_SCRIM: OnceLock<bool> = OnceLock::new();
static EMPTY_SETTINGS: OnceLock<bool> = OnceLock::new();
static FRAME_LOG: OnceLock<bool> = OnceLock::new();
static STATE_LOG: OnceLock<bool> = OnceLock::new();
static SHEET_OPAQUE: OnceLock<bool> = OnceLock::new();
static REDUCE_MOTION_ENV: OnceLock<Option<bool>> = OnceLock::new();

pub(crate) fn detail_log() -> bool {
    *DETAIL_LOG.get_or_init(|| flag("LEAFBOORU_DETAIL_LOG"))
}

pub(crate) fn thumb_log() -> bool {
    *THUMB_LOG.get_or_init(|| flag("LEAFBOORU_THUMB_LOG"))
}

pub(crate) fn grid_log() -> bool {
    *GRID_LOG.get_or_init(|| flag("LEAFBOORU_GRID_LOG"))
}

pub(crate) fn no_overlays() -> bool {
    *NO_OVERLAYS.get_or_init(|| flag("LEAFBOORU_NO_OVERLAYS"))
}

pub(crate) fn no_images() -> bool {
    *NO_IMAGES.get_or_init(|| flag("LEAFBOORU_NO_IMAGES"))
}

pub(crate) fn empty_tiles() -> bool {
    *EMPTY_TILES.get_or_init(|| flag("LEAFBOORU_EMPTY_TILES"))
}

pub(crate) fn tile_clip() -> bool {
    *TILE_CLIP.get_or_init(|| flag("LEAFBOORU_TILE_CLIP"))
}

pub(crate) fn chip_clip() -> bool {
    *CHIP_CLIP.get_or_init(|| !flag("LEAFBOORU_NO_CHIP_CLIP"))
}

pub(crate) fn chip_truncate() -> bool {
    *CHIP_TRUNCATE.get_or_init(|| !flag("LEAFBOORU_NO_CHIP_TRUNCATE"))
}

pub(crate) fn no_scrim() -> bool {
    *NO_SCRIM.get_or_init(|| flag("LEAFBOORU_NO_SCRIM"))
}

pub(crate) fn empty_settings() -> bool {
    *EMPTY_SETTINGS.get_or_init(|| flag("LEAFBOORU_EMPTY_SETTINGS"))
}

pub(crate) fn frame_log() -> bool {
    *FRAME_LOG.get_or_init(|| flag("LEAFBOORU_FRAME_LOG"))
}

/// Tri-state bool env override for test launches (`0`/`false` -> off,
/// `1`/`true` -> on, anything else/unset -> None = persisted setting).
fn bool_override(name: &str) -> Option<bool> {
    match std::env::var(name).as_deref() {
        Ok("1") | Ok("true") => Some(true),
        Ok("0") | Ok("false") => Some(false),
        _ => None,
    }
}

pub(crate) fn frosted_glass_override() -> Option<bool> {
    bool_override("LEAFBOORU_FROSTED_GLASS")
}

pub(crate) fn detail_background_override() -> Option<bool> {
    bool_override("LEAFBOORU_DETAIL_BACKGROUND")
}

pub(crate) fn state_log() -> bool {
    *STATE_LOG.get_or_init(|| flag("LEAFBOORU_STATE_LOG"))
}

/// Diagnostic only: opaque sheet panel + chip fills/borders (tests
/// whether ScrollBlit engages for the nested sheet viewport).
pub(crate) fn sheet_opaque() -> bool {
    *SHEET_OPAQUE.get_or_init(|| flag("LEAFBOORU_SHEET_OPAQUE"))
}

/// The explicit environment override. `Some(true)`/`Some(false)` win over the
/// host preference; `None` leaves the decision to `Cx::is_reduced_motion`.
pub(crate) fn reduce_motion_override() -> Option<bool> {
    #[cfg(test)]
    if let Some(forced) = FORCE_REDUCE_MOTION.with(|cell| cell.get()) {
        return Some(forced);
    }
    *REDUCE_MOTION_ENV.get_or_init(|| {
        std::env::var("LEAFBOORU_REDUCE_MOTION")
            .ok()
            .as_deref()
            .and_then(parse_reduce_motion)
    })
}

fn parse_reduce_motion(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "on" | "yes" => Some(true),
        "0" | "false" | "off" | "no" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
std::thread_local! {
    static FORCE_REDUCE_MOTION: std::cell::Cell<Option<bool>> =
        const { std::cell::Cell::new(None) };
}

#[cfg(test)]
pub(crate) fn force_reduce_motion(value: Option<bool>) {
    FORCE_REDUCE_MOTION.with(|cell| cell.set(value));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reduce_motion_override_parses_explicit_values() {
        assert_eq!(parse_reduce_motion("1"), Some(true));
        assert_eq!(parse_reduce_motion("TRUE"), Some(true));
        assert_eq!(parse_reduce_motion(" on "), Some(true));
        assert_eq!(parse_reduce_motion("yes"), Some(true));
        assert_eq!(parse_reduce_motion("0"), Some(false));
        assert_eq!(parse_reduce_motion("false"), Some(false));
        assert_eq!(parse_reduce_motion("off"), Some(false));
        assert_eq!(parse_reduce_motion(""), None);
        assert_eq!(parse_reduce_motion("maybe"), None);
    }
}
