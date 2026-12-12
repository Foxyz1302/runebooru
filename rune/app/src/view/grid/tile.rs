//! Grid tile element and its overlay chips.

use std::rc::Rc;

use rune::tok::{self, type_};
use rune::{
    Anim, Curve, Drag, Easing, El, Pixels, SurfaceFit, TextStyle, Transition, Tx, el, row, text,
};

use crate::grid::drag::DragScroll;
use crate::grid::tile::{Tile, TileState};
use crate::state::{Page, RETURN_HIGHLIGHT_ENTER_SECS, RETURN_HIGHLIGHT_EXIT_SECS, Shell};
use crate::util::env;
use crate::util::format::{compact_duration, format_bytes, human_resolution};
use crate::view::controls::{badge_color, chip, rgba};

/// Tile corner radius. Rounded again (reverting the square experiment):
/// the card fill behind the image means corners now read as card surface.
const TILE_RADIUS: f32 = 10.0;

#[allow(clippy::too_many_arguments)]
pub(crate) fn tile_el(
    tile: &Tile,
    position: usize,
    total: usize,
    selected: bool,
    highlighted: bool,
    highlight_reduced: bool,
    // The tile's decoded pixels: plain for stills, the shared band
    // transport (`Image::controlled`) for animated thumbnails, so the
    // scroll velocity gate can freeze/resume the whole band at once.
    pixels: Option<&Pixels>,
    // `None` = fade setting off (image paints on the card, as before);
    // `Some(true)` = this mount is the post's first ready appearance and
    // the wrapper fades in; `Some(false)` = settled wrapper.
    image_fade: Option<bool>,
    theme: &tok::Theme,
    gutter: f32,
    drag_scroll: Rc<DragScroll>,
    no_overlays: bool,
    rounded_tiles: bool,
) -> El {
    let rect = tile.rect;
    let tile_radius = if rounded_tiles { TILE_RADIUS } else { 0.0 };
    let pixels = if env::no_images() { None } else { pixels };
    let mut card = el()
        .key(format!("tile-{}", tile.id))
        .absolute(rect.x + gutter, rect.y)
        .size(rect.width, rect.height)
        .radius(tile_radius)
        .fill(theme.card)
        .border(2.0, rune::Color::TRANSPARENT)
        .enter_in_instant()
        .role("button")
        .cursor(rune::Cursor::Pointer)
        .label(format!("post {}", tile.post.source_id))
        .focus_selected(selected)
        .position_in_set(position + 1, total)
        .on_press(move |shell: &mut Shell, _tx: &mut Tx| {
            // Pointer opens are not keyboard navigation: no focus ring on
            // return from detail.
            shell.grid.keyboard_focus.set(false);
            // The second press of a double click still targets this stale tree
            // until the next commit; the page guard in `open_grid_index` no-ops.
            // No tx.instant(): the open commit must animate (matched hero
            // flight from this tile + detail enter transition).
            if shell.page == Page::Grid {
                shell.open_grid_index(position);
            }
        });
    if rounded_tiles {
        card = card.clip_rounded(tile_radius);
    }
    if env::empty_tiles() {
        return card;
    }
    if drag_scroll.enabled.get() {
        card = card.on_drag(move |_: &mut Shell, drag: &mut Drag, tx: &mut Tx| {
            drag_scroll.step_tile(drag, tx);
        });
    }
    if let Some(pixels) = pixels {
        match image_fade {
            // The fade rides a container wrapper, never the image leaf:
            // the card stays mounted from Loading, the wrapper mounts
            // when the image lands, and animated thumbnails keep playing
            // untouched under the opacity track. Settled tiles keep the
            // same wrapper with no transition, so the node never swaps
            // representation mid-fade.
            Some(animate) => {
                let mut wrap = el()
                    .key(format!("thumb-fade-{}", tile.id))
                    .absolute(0.0, 0.0)
                    .size(rect.width, rect.height)
                    .enter_in_instant()
                    .transition(if animate {
                        Transition::opacity()
                    } else {
                        Transition::none()
                    });
                if animate {
                    wrap = wrap.transition_opacity_motion(
                        Curve::tween(0.18, Easing::EASE_OUT),
                        Anim::INSTANT,
                    );
                }
                card = card.child(wrap.pixels_fit(pixels, SurfaceFit::Fill));
            }
            None => {
                card = card.pixels_fit(pixels, SurfaceFit::Fill);
            }
        }
    } else {
        let label = match tile.state {
            TileState::Failed => "unavailable",
            TileState::NoPreview => "no preview",
            TileState::Loading | TileState::Ready => "…",
        };
        card = card
            .radius(tile_radius)
            .fill(theme.card)
            .center()
            .child(
                text(label)
                    .font(type_::LABEL)
                    .color(theme.text_secondary)
                    .a11y_hidden(),
            );
    }
    if selected {
        // A ring above the thumbnail (the tile's own border and the image
        // wrapper both paint under it) and inside the rounded clip.
        card = card.a11y_selected(true).child(
            el().key("active-ring")
                .absolute(0.0, 0.0)
                .size(rect.width, rect.height)
                .radius(tile_radius)
                .outline(2.0, -2.0, tok::accent(0, true))
                .a11y_hidden(),
        );
    }
    if highlighted {
        // The post just left in detail: a 3 pt accent ring with a dark
        // outer edge (so it reads on busy thumbnails) over a brief accent
        // fill flash. Both fade in fast and decay across the exit fade on
        // poll expiry (fill alpha rides the element opacity track);
        // reduced motion gets the static ring with no flash and no
        // transition (like thumb-fade-off), same poll duration.
        let accent = tok::accent(0, true);
        let mut ring = el()
            .key("return-highlight-ring")
            .absolute(0.0, 0.0)
            .size(rect.width, rect.height)
            .radius(tile_radius)
            .outline(3.0, -4.5, accent)
            .a11y_hidden();
        let mut halo = el()
            .key("return-highlight-halo")
            .absolute(0.0, 0.0)
            .size(rect.width, rect.height)
            .radius(tile_radius)
            .outline(1.5, -1.5, rgba(0x000000, 0.55))
            .a11y_hidden();
        if highlight_reduced {
            ring = ring.transition(Transition::none());
            halo = halo.transition(Transition::none());
        } else {
            let motion = |e: El| {
                e.transition(Transition::opacity()).transition_opacity_motion(
                        Curve::tween(RETURN_HIGHLIGHT_ENTER_SECS as f32, Easing::EASE_OUT),
                        Curve::tween(RETURN_HIGHLIGHT_EXIT_SECS as f32, Easing::EASE_OUT),
                    )
            };
            ring = motion(ring.fill(accent.alpha(0.22)));
            halo = motion(halo);
        }
        card = card.child(halo).child(ring);
    }
    if !no_overlays && let Some(overlay) = overlay(tile, rect.width, rect.height) {
        card = card.child(overlay);
    }
    if rounded_tiles && env::tile_clip() {
        card = card.radius(tile_radius).clip_rounded(tile_radius);
    }
    // Touch screens have no hover; on desktop the ring must paint above the
    // thumbnail, which the card's own border cannot do.
    if !cfg!(target_os = "android") {
        card = card.child(
            el().key("hover-ring")
                .absolute(0.0, 0.0)
                .size(rect.width, rect.height)
                .radius(tile_radius)
                .border(2.0, rune::Color::TRANSPARENT)
                .hover_border(theme.text.alpha(0.7))
                .a11y_hidden(),
        );
    }
    card
}

/// Top-left file/resolution/extension chips, top-right duration, bottom-left tag badges.
/// Solid fills: frosted tags are out of scope for the Rune shell. Decorative, so
/// the whole overlay is hidden from assistive technology; the tile's label names it.
fn overlay(tile: &Tile, width: f32, height: f32) -> Option<El> {
    let content = (width - 12.0).max(0.0);
    if content <= 0.0 || height <= 0.0 {
        return None;
    }
    let info_fill = rgba(0x1e1e1e, 0.48);
    let info_text = rgba(0xffffff, 0.93);
    let mut info_label = String::new();
    if let Some(size) = tile.file_size {
        info_label.push_str(&format_bytes(size));
    }
    if let Some((w, h)) = tile.pixel_size {
        if !info_label.is_empty() {
            info_label.push_str(" · ");
        }
        info_label.push_str(&human_resolution(w, h));
    }
    if let Some(extension) = &tile.extension {
        if !info_label.is_empty() {
            info_label.push_str(" · ");
        }
        info_label.push_str(extension);
    }
    let info = (!info_label.is_empty()).then(|| chip(&info_label, info_fill, info_text, 200.0));
    let duration = tile.duration_ms.map(|ms| {
        let marker = if tile.video {
            "▶ "
        } else if tile.animated {
            "GIF "
        } else {
            ""
        };
        chip(
            &format!("{marker}{}", compact_duration(ms)),
            info_fill,
            info_text,
            90.0,
        )
    });
    let any = info.is_some() || duration.is_some();
    let mut areas = el()
        .absolute(6.0, 6.0)
        .w(content)
        .h(18.0)
        .a11y_hidden()
        .child(
            row()
                .w_full()
                .justify_between()
                .child(if any {
                    row().child(info.unwrap_or_else(|| row()))
                } else {
                    row()
                })
                .child(duration.unwrap_or_else(|| row())),
        );
    if let Some(first) = tile.badges.first() {
        let mut label = String::new();
        for badge in tile.badges.iter().take(3) {
            if !label.is_empty() {
                label.push_str(" · ");
            }
            label.push_str(&badge.label);
        }
        let hex = badge_color(first.kind);
        let text_color = rgba(hex, 1.0);
        let fill = rgba(0x000000, 0.45).mix(text_color, 0.25);
        areas = areas.child(
            row()
                .absolute(0.0, (height - 32.0).max(0.0))
                .w(content)
                .child(
                    el().px(5.0)
                        .py(2.0)
                        .radius(6.0)
                        .fill(fill)
                        .border(1.0, rgba(hex, 0.35))
                        .max_w(content)
                        .clip_rounded(6.0)
                        .child(
                            text(label)
                                .font(TextStyle::new(10.0, 500.0))
                                .color(text_color)
                                .truncate(),
                        ),
                ),
        );
    }
    Some(areas)
}
