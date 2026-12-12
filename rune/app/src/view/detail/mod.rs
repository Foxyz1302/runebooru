//! Detail page: pager slots, chrome, sheet and the input wiring.

pub(crate) mod chrome;
pub(crate) mod copy_menu;
pub(crate) mod input;
pub(crate) mod media;
pub(crate) mod sheet;
pub(crate) mod tag_menu;

use rune::tok::{self, type_};
use rune::{Cx, El, col, el, text};

use crate::state::Shell;

use chrome::{detail_chrome, detail_feedback};
use media::{detail_ambient, detail_media, detail_neighbor};
use sheet::detail_sheet;

pub(crate) fn detail_view(shell: &Shell, cx: &mut Cx<Shell>, theme: &tok::Theme) -> El {
    let [top, right, bottom, left] = cx.safe_area();
    let mut area = el()
        .key("detail-area")
        .w_full()
        .h_full()
        .clip_soft(0.0)
        .on_layout(input::on_layout)
        .on_drag(input::drag)
        .on_magnify(input::magnify)
        .on_wheel(input::wheel)
        .on_double_press(input::double_press);
    // Desktop-only hover reveal for playing videos (see input::pointer_move).
    if !cfg!(target_os = "android") {
        area = area.on_pointer_move_local(input::pointer_move);
    }
    // The page-level background is fixed; only the current post's media moves
    // for swipe-dismiss. Chrome is outside this subtree as well.
    // While a swipe-dismiss is actually displacing the media, neighbours
    // are offstage: skip their slot paints (and the slot clip) for the
    // duration. The ambient stays mounted — unmounting it on drag start
    // reads as the background vanishing/darkening. Keyed on travelled
    // offset, not phase alone: a mere press (mouse held) or a horizontal
    // pager drag must keep neighbours mounted.
    let dismissing = shell.detail.dismiss.phase()
        != crate::detail::dismiss::DismissPhase::Idle
        && shell.detail.dismiss.offset().abs() > 0.5;
    let mut media = col().key("detail-media-layer").w_full().h_full();
    if let Some(ambient) = detail_ambient(shell, [top, right, bottom, left]) {
        media = media.child(ambient);
    }
    if let Some(model) = shell.model() {
        for slot in shell.detail.pager.slots() {
            if dismissing && slot.index != shell.detail.index {
                continue;
            }
            let left_offset = slot.left * shell.detail.width;
            let Some(post) = model.post_at(slot.index) else {
                continue;
            };
            // A page is its own world: a zoomed image must be cropped at the
            // page boundary, never paint over the neighbouring slot.
            let mut slot_el = col()
                .key(format!("detail-slot-{}", slot.index))
                .frame_motion(rune::Anim::INSTANT)
                .absolute(left_offset, 0.0)
                .w(shell.detail.width.max(1.0))
                .h_full()
                .center();
            if shell.detail.zoom.scale() > 1.001 {
                // Zoomed: hard-crop at the page boundary. The soft clip
                // let zoomed neighbour bounds bleed a sliver into the
                // current page.
                slot_el = slot_el.clip_rounded(0.0);
            } else if !dismissing {
                slot_el = slot_el.clip_soft(0.0);
            }
            if slot.index == shell.detail.index {
                slot_el = slot_el.child(detail_media(shell, theme, &post));
            } else {
                slot_el = slot_el.child(detail_neighbor(shell, theme, &post));
            }
            media = media.child(slot_el);
        }
    } else {
        media = media.child(
            col()
                .grow(1.0)
                .center()
                .child(text("no posts").font(type_::TITLE).color(theme.text)),
        );
    }
    area = area.child(media);
    // The media area is deliberately full-window: zoomed images may cover the
    // status and navigation bars. Only the chrome and the sheet inset by the
    // safe area.
    let mut root = col()
        .key("detail-root")
        .role("dialog")
        .label("Post")
        // Overlay child of app-root: siblings stack in flow, so pin to the
        // origin to cover the grid beneath instead of laying out below it.
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        // Scale+fade enter/exit. Affordable again since anomalyco/rune#5594
        // (merged at our pin fdfcc0b): presence scale composites on the GPU
        // layer instead of re-encoding subtrees per frame (was 35-48 ms
        // frames on Adreno, upstream #5572).
        .transition(rune::Transition::scale(0.97))
        // Opaque fill (not the transparent clear color): the enter fade must
        // blend over page background, not black.
        .fill(theme.bg)
        // Tab toggles the tags sheet here (before focus navigation);
        // see `input::key_preview`.
        .on_key_preview(input::key_preview);
    root = super::window_corners(root, cx);
    root = root.child(area);
    for chrome in detail_chrome(shell, theme, [top, right, bottom, left]) {
        root = root.child(chrome);
    }
    if let Some(feedback) = detail_feedback(shell, theme, [top, right, bottom, left]) {
        root = root.child(feedback);
    }
    if let Some(hud) = super::hud_overlay(
        shell,
        theme,
        [top, right, bottom, left],
        54.0,
        cx.window_size().0,
    ) {
        root = root.child(hud);
    }
    if shell.detail.sheet
        && let Some((scrim, sheet)) = detail_sheet(shell, theme, [top, right, bottom, left])
    {
        root = root.child(scrim).child(sheet);
    }
    // Media affordances (gated/failed/loading-over-sheet) mount above the
    // sheet and its scrim so they paint and take presses there.
    if let Some(overlay) = media::detail_media_overlay(shell, theme, [top, right, bottom, left]) {
        root = root.child(overlay);
    }
    // The tag-chip menu mounts above the sheet it opened from (its own
    // scrim dims the sheet beneath it), below the copy menu.
    if let Some(menu) = tag_menu::tag_menu_layer(shell, theme, [top, right, bottom, left]) {
        root = root.child(menu);
    }
    // The copy menu is topmost interactive chrome: above the sheet and
    // the media affordances, below only the toast that reports its copy.
    if let Some(menu) = copy_menu::copy_menu_layer(shell, theme, [top, right, bottom, left]) {
        root = root.child(menu);
    }
    // Text toasts paint last, above the sheet, so copy feedback stays
    // visible while the tags sheet is open.
    let content_width = (shell.detail.width - left - right).max(1.0);
    let content_height = (shell.detail.height - top - bottom).max(1.0);
    if let Some(toast) =
        super::controls::toast_pill(shell, theme, left, top + (content_height - 100.0).max(0.0), content_width)
    {
        root = root.child(toast);
    }
    root
}
