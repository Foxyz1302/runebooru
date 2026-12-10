//! Compact formatting helpers shared by the grid, detail and settings views.
//! The UI-agnostic ones live in `leafbooru_core::format` and are re-exported
//! here so call sites keep their single import path.

pub(crate) use leafbooru_core::format::{format_bytes, friendly_more_error};

pub(crate) fn human_resolution(width: u32, height: u32) -> String {
    if width == 0 || height == 0 {
        return "Unknown".to_owned();
    }
    match width.min(height) {
        4320.. => "8K".to_owned(),
        2160.. => "4K".to_owned(),
        1440.. => "2K".to_owned(),
        short => format!("{short}p"),
    }
}

pub(crate) fn compact_duration(ms: u64) -> String {
    let total = ms / 1000;
    let (hours, minutes, seconds) = (total / 3600, (total % 3600) / 60, total % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}
