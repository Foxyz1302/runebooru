//! Detail media slot: the current image/video, its loading card, preview and neighbours.

use leafbooru_core::Post;
use leafbooru_core::models::PostId;
use rune::tok::{self, type_};
use rune::{El, Icon, Image, SurfaceFit, Tx, col, el, icon, row, text};

use crate::detail::media::image_decoded_ok;
use crate::detail::zoom::{Rect, Size};
use crate::model::DownloadProgress;
use crate::state::{Page, Shell, VideoState};
use crate::view::controls::{icon_text, icons, loading_spinner};

static FAILED_ICON: Icon = Icon {
    name: "detail-media-failed",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="6" stroke="currentColor" stroke-width="1.8" fill="none"/><path d="M8 5v3.6" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" fill="none"/><circle cx="8" cy="11.3" r="1" fill="currentColor"/>"#,
};

static DOWNLOAD_ICON: Icon = Icon {
    name: "detail-media-download",
    view: 16.0,
    body: r#"<path d="M8 2v7M5 6.2 8 9.2l3-3" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" fill="none"/><path d="M2.8 11.4v2.4h10.4v-2.4" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" fill="none"/>"#,
};

pub(crate) fn detail_spinner_visible(shell: &Shell) -> bool {
    if shell.page != Page::Detail {
        return false;
    }
    let Some(post) = shell
        .model()
        .and_then(|model| model.post_at(shell.detail.index))
    else {
        return false;
    };
    if matches!(shell.detail.paths.get(&post.id), Some(Err(_))) {
        return false;
    }
    if post.is_video() {
        if matches!(
            shell.detail.video_state,
            VideoState::Failed { .. } | VideoState::Ended | VideoState::Paused
        ) {
            return false;
        }
        if let Some((id, session)) = &shell.detail.video
            && *id == post.id
        {
            if session.has_frame() {
                return false;
            }
            if session.surface().is_none() && session.size().0 > 0 {
                return false;
            }
        }
        return true;
    }
    if shell.large_image_gated(&post) {
        return false;
    }
    // A settled decode error (`is_ready` is true, `error()` is set) is a
    // terminal state the affordance explains; spinning on it would pump
    // frames forever over a blank quad.
    if shell
        .detail
        .images
        .get(&post.id)
        .is_some_and(|image| image.error().is_some())
    {
        return false;
    }
    if let Some((id, image)) = &shell.detail.full_image
        && *id == post.id
        && image_decoded_ok(image)
    {
        return false;
    }
    !shell
        .detail
        .images
        .get(&post.id)
        .is_some_and(image_decoded_ok)
}

pub(crate) fn animated_image_visible(shell: &Shell) -> bool {
    if shell.page == Page::Detail {
        let Some(post) = shell
            .model()
            .and_then(|model| model.post_at(shell.detail.index))
        else {
            return false;
        };
        if post.is_video() {
            return false;
        }
        if let Some((id, image)) = &shell.detail.full_image
            && *id == post.id
            && image.is_ready()
            && image.is_animated()
        {
            return true;
        }
        return shell
            .detail
            .images
            .get(&post.id)
            .is_some_and(|image| image.is_ready() && image.is_animated());
    }
    // With animated thumbnails off, band tiles decode first-frame stills:
    // nothing advances, so the pump stays off regardless of the gate.
    if !shell.grid.animate_thumbs.get() {
        return false;
    }
    // The velocity gate froze the band transport: frames do not advance,
    // so the vsync pump would spin for nothing. Poll's settle path owns
    // the resume (and re-arms this pump by clearing the flag).
    if shell.grid.band_anim_paused.get() {
        return false;
    }
    let band = shell.grid.band.get();
    let tiles = shell.grid.tiles.borrow();
    let last = band.last.min(tiles.len());
    let first = band.first.min(last);
    let images = shell.grid.images.borrow();
    // The decoded image is the truth: an animated-classified tile decodes
    // motion-capable in the band, and a still preview under it does not
    // pump. (Classification alone would wake the pump for still previews.)
    tiles[first..last].iter().any(|tile| {
        images
                .get(&tile.id)
                .is_some_and(|image| image.is_ready() && image.is_animated())
    })
}

/// The first media element mounted after an open fades in (one quad over
/// the ambient/poster); later mounts (pager swipes) land instantly.
fn media_enter_transition(shell: &Shell) -> rune::Transition {
    if shell.detail.media_fade_pending.replace(false) {
        rune::Transition::opacity()
    } else {
        rune::Transition::none()
    }
}

/// Clone-blur ambience tuning (prototype-measured, see AGENTS.md): the
/// clone is the video rect scaled about its centre by this factor, blurred
/// at this device-pixel sigma, at this opacity.
const GLOW_CLONE_SCALE: f32 = 1.45;
/// Blur sigma in device pixels (`El::blur` takes points, so the view
/// divides by the UI scale; Rune caps the device sigma at 64).
const GLOW_CLONE_BLUR_DEVICE_PX: f32 = 56.0;
const GLOW_CLONE_OPACITY: f32 = 0.85;

/// `bounds` scaled about its own centre: the clone rect whose blurred
/// edges bleed outward past the sharp video rect.
fn glow_clone_bounds(bounds: Rect, scale: f32) -> Rect {
    let cx = bounds.x + bounds.width * 0.5;
    let cy = bounds.y + bounds.height * 0.5;
    Rect::new(
        cx - bounds.width * scale * 0.5,
        cy - bounds.height * scale * 0.5,
        bounds.width * scale,
        bounds.height * scale,
    )
}

fn detail_image_el(shell: &Shell, post_id: PostId, bounds: Rect, image: &Image) -> El {
    // Origin-relative: the caller positions the stack (see
    // `detail_image_stack`).
    el().key(format!("detail-image-{post_id}"))
        .absolute(0.0, 0.0)
        .size(bounds.width, bounds.height)
        .enter_in_instant()
        .transition(media_enter_transition(shell))
        .pixels_fit(image.pixels(), SurfaceFit::Fill)
}

/// Gapless preview -> full swap: the grid-thumbnail preview stays mounted
/// under the full image so the full image's enter fade crossfades from
/// the preview instead of from the backdrop (the old swap unmounted the
/// preview in the same frame the fade started, flashing the backdrop).
/// The preview is the same contained rect, so at rest it is fully
/// covered by the opaque full image.
fn detail_image_stack(shell: &Shell, post: &Post, bounds: Rect, image: &Image) -> El {
    let mut stack = el()
        .key(format!("detail-image-stack-{}", post.id))
        .absolute(bounds.x, bounds.y)
        .size(bounds.width, bounds.height)
        .transition(rune::Transition::none());
    if let Some(preview) = detail_preview(shell, post) {
        stack = stack.child(
            el().key(format!("detail-preview-under-{}", post.id))
                .absolute(0.0, 0.0)
                .size(bounds.width, bounds.height)
                .transition(rune::Transition::none())
                .pixels_fit(preview.pixels(), SurfaceFit::Fill),
        );
    }
    stack.child(detail_image_el(shell, post.id, bounds, image))
}

/// The current detail post's media card/image. The page-level ambient behind
/// the slots owns the background, so a slot never paints one of its own. Only
/// this content follows the swipe-dismiss offset; the background and chrome
/// stay fixed.
pub(crate) fn detail_media(shell: &Shell, theme: &tok::Theme, post: &Post) -> El {
    col()
        .key(format!("detail-media-{}", post.id))
        .w_full()
        .h_full()
        .center()
        .offset_motion(rune::Anim::INSTANT)
        .offset(0.0, shell.detail.dismiss.offset())
        .child(detail_media_content(shell, theme, post))
}

fn detail_media_content(shell: &Shell, theme: &tok::Theme, post: &Post) -> El {
    if let Some(Err(_)) = shell.detail.paths.get(&post.id) {
        // The failure explanation + retry live in the above-sheet
        // affordance (`detail_media_overlay`); the media slot itself only
        // keeps the poster preview behind it.
        return poster_slot(shell, post);
    }
    if post.is_video() {
        if let Some((id, session)) = &shell.detail.video
            && *id == post.id
        {
            // The front element is built first: it owns the one-shot media
            // enter fade (`media_enter_transition` consumes its flag).
            let bounds = shell.detail.zoom.image_bounds();
            let front = if let Some(surface) = session.surface() {
                // Until the first frame lands, fall through to the loading
                // slot (poster preview + status) instead of a blank quad.
                session.has_frame().then(|| {
                    el()
                        .key(format!("detail-video-{}", post.id))
                        .absolute(bounds.x, bounds.y)
                        .size(bounds.width, bounds.height)
                        .enter_in_instant()
                        .transition(media_enter_transition(shell))
                        .native_surface(surface, SurfaceFit::Fill)
                })
            } else if session.size().0 > 0 {
                Some(
                    el()
                        .key(format!("detail-video-{}", post.id))
                        .absolute(bounds.x, bounds.y)
                        .size(bounds.width, bounds.height)
                        .enter_in_instant()
                        .transition(media_enter_transition(shell))
                        .pixels_fit(session.pixels(), SurfaceFit::Fill),
                )
            } else {
                None
            };
            if let Some(front) = front {
                // GPU clone-blur ambience: the same video texture drawn a
                // second time, enlarged about the video centre and blurred
                // hard, behind the sharp front element. Desktop shares the
                // worker `Pixels` handle; Android shares the `NativeSurface`
                // (Rune draws one surface from multiple elements without
                // duplicating the GPU frame). The blur edge melting into
                // the poster ambient behind it is the beam falloff. Gated
                // on a settled page + ambience on (see
                // `Shell::ambilight_clone_visible`); during pager/dismiss
                // drags the clone hides and the poster ambient shows.
                if shell.ambilight_clone_visible(post.id) {
                    let grown = glow_clone_bounds(bounds, GLOW_CLONE_SCALE);
                    let clone = if let Some(surface) = session.surface() {
                        el()
                            .key(format!("detail-video-glow-{}", post.id))
                            .absolute(grown.x, grown.y)
                            .size(grown.width, grown.height)
                            .enter_in_instant()
                            .transition(rune::Transition::none())
                            .a11y_hidden()
                            .native_surface(surface, SurfaceFit::Fill)
                    } else {
                        el()
                            .key(format!("detail-video-glow-{}", post.id))
                            .absolute(grown.x, grown.y)
                            .size(grown.width, grown.height)
                            .enter_in_instant()
                            .transition(rune::Transition::none())
                            .a11y_hidden()
                            .pixels_fit(session.pixels(), SurfaceFit::Fill)
                    };
                    let sigma =
                        GLOW_CLONE_BLUR_DEVICE_PX / shell.ui.scale.get().max(0.1);
                    return el()
                        .key(format!("detail-video-stack-{}", post.id))
                        .absolute(0.0, 0.0)
                        .w_full()
                        .h_full()
                        .enter_in_instant()
                        .transition(rune::Transition::none())
                        .a11y_hidden()
                        .child(clone.blur(sigma).layer_opacity(GLOW_CLONE_OPACITY))
                        .child(front);
                }
                return front;
            }
        }
        let label = match &shell.detail.video_state {
            VideoState::Failed { message } => message.clone(),
            VideoState::Ended => "video ended".to_owned(),
            VideoState::Paused => "video paused".to_owned(),
            _ if shell.detail.video.is_some() => "buffering…".to_owned(),
            _ => "loading video…".to_owned(),
        };
        let progress = shell
            .model()
            .and_then(|model| model.detail_progress(post.id));
        return loading_slot(shell, theme, post, &label, progress);
    }
    let bounds = shell.detail.zoom.image_bounds();
    if let Some((id, image)) = &shell.detail.full_image
        && *id == post.id
        && image_decoded_ok(image)
    {
        return detail_image_stack(shell, post, bounds, image);
    }
    if let Some(image) = shell.detail.images.get(&post.id)
        && image_decoded_ok(image)
    {
        return detail_image_stack(shell, post, bounds, image);
    }
    if shell
        .detail
        .images
        .get(&post.id)
        .is_some_and(|image| image.error().is_some())
    {
        // Primary decode settled with an error: painting the failed handle
        // would be an empty quad (the old silent-blank bug). Poster only;
        // the affordance carries the message and retry.
        return poster_slot(shell, post);
    }
    let progress = shell
        .model()
        .and_then(|model| model.detail_progress(post.id));
    if shell
        .detail
        .paths
        .get(&post.id)
        .is_some_and(|path| path.is_ok())
    {
        return loading_slot(shell, theme, post, "decoding…", None);
    }
    let label = match progress {
        Some(progress) => match progress.total {
            Some(total) if total > 0 => {
                format!("loading · {}%", progress.done.saturating_mul(100) / total)
            }
            _ => format!("loading · {} KiB", progress.done / 1024),
        },
        None => "loading…".to_owned(),
    };
    loading_slot(shell, theme, post, &label, progress)
}

/// The page-level backdrop: one full-window quad over the single `Pixels`
/// texture prepared by [`Shell::refresh_detail_ambient`]. The texture already
/// contains the crossfade and the dark wash, so there is no second fill and no
/// per-post layer. Fixed: swipe-dismiss moves the media content only.
pub(crate) fn detail_ambient(shell: &Shell, safe: [f32; 4]) -> Option<El> {
    if !shell.detail_background() {
        return None;
    }
    let pixels = shell.detail.ambient.pixels()?;
    // No per-frame opacity fade during dismiss drags: changing opacity on a
    // full-window quad re-encodes its isolated layer every move event
    // (measured 12-13 ms sustained drag frames vs ~8 ms baseline). The
    // media slides over the static ambient; the page exit transition
    // handles the rest.
    //
    // Visible-region only: draw the ambient exactly where no opaque media
    // (or the open sheet panel) covers it, recomputed from the live slot
    // geometry every frame. A static full-window quad under the media
    // measurably taxed every pager/sheet frame on device (+~1.5 ms pager,
    // +~7 ms sheet scroll) despite being mostly covered and still; the
    // same look at rest, and the correct blur in the areas a moving slot
    // exposes during swipes/dismiss.
    let win_w = shell.detail.width.max(1.0);
    let win_h = shell.detail.height.max(1.0);
    let dismissing = shell.detail.dismiss.phase()
        != crate::detail::dismiss::DismissPhase::Idle
        && shell.detail.dismiss.offset().abs() > 0.5;
    let mut cuts: Vec<Rect> = Vec::new();
    if let Some(model) = shell.model() {
        for slot in shell.detail.pager.slots() {
            if dismissing && slot.index != shell.detail.index {
                continue;
            }
            let Some(post) = model.post_at(slot.index) else {
                continue;
            };
            let mut r = if slot.index == shell.detail.index {
                shell.detail.zoom.image_bounds()
            } else {
                preview_bounds(shell, &post)
            };
            r.x += slot.left * win_w;
            if slot.index == shell.detail.index {
                r.y += shell.detail.dismiss.offset();
            }
            // Media outside its own slot is clipped away by the slot, so
            // it must not cut ambient holes in neighbouring pages (a
            // zoomed neighbour's bounds otherwise black out corners of
            // the current page).
            let slot_x0 = slot.left * win_w;
            let ix0 = r.x.max(slot_x0);
            let iy0 = r.y.max(0.0);
            let ix1 = (r.x + r.width).min(slot_x0 + win_w);
            let iy1 = (r.y + r.height).min(win_h);
            if ix1 > ix0 && iy1 > iy0 {
                cuts.push(Rect::new(ix0, iy0, ix1 - ix0, iy1 - iy0));
            }
        }
    }
    if shell.detail.sheet {
        let [safe_top, safe_right, safe_bottom, safe_left] = safe;
        let content_w = (win_w - safe_left - safe_right).max(1.0);
        let content_h = (win_h - safe_top - safe_bottom).max(1.0);
        let sheet_w = (content_w - 24.0).max(120.0);
        let sheet_h = super::sheet::sheet_height(content_h);
        cuts.push(Rect::new(
            safe_left + 12.0,
            safe_top + content_h - sheet_h - 12.0,
            sheet_w,
            sheet_h,
        ));
    }
    let mut visible = vec![Rect::new(0.0, 0.0, win_w, win_h)];
    for cut in cuts {
        visible = subtract_rects(visible, cut);
        if visible.is_empty() {
            break;
        }
    }
    let mut root = el()
        .key("detail-ambient")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .a11y_hidden()
        .transition(rune::Transition::none());
    for r in visible {
        if r.width <= 0.5 || r.height <= 0.5 {
            continue;
        }
        // Full-window quad clipped to this rect (the pager slots' own
        // clip_soft idiom): UVs stay identical to the old full-window
        // ambient — no per-rect stretch morphing during dismiss drags
        // and no seams between neighbouring rects during swipes — while
        // fragments are only shaded inside the visible rect.
        root = root.child(
            el().absolute(r.x, r.y)
                .size(r.width, r.height)
                .transition(rune::Transition::none())
                .clip_soft(0.0)
                .child(
                    el().absolute(-r.x, -r.y)
                        .size(win_w, win_h)
                        .transition(rune::Transition::none())
                        .image_filter(rune::ImageFilter::Linear)
                        .pixels_fit(pixels, SurfaceFit::Fill),
                ),
        );
    }
    Some(root)
}

/// `rects` minus `cut`, as up to four strips per overlapped rect.
fn subtract_rects(rects: Vec<Rect>, cut: Rect) -> Vec<Rect> {
    let mut out = Vec::new();
    for r in rects {
        let ix0 = r.x.max(cut.x);
        let iy0 = r.y.max(cut.y);
        let ix1 = (r.x + r.width).min(cut.x + cut.width);
        let iy1 = (r.y + r.height).min(cut.y + cut.height);
        if ix0 >= ix1 || iy0 >= iy1 {
            out.push(r);
            continue;
        }
        if iy0 > r.y {
            out.push(Rect::new(r.x, r.y, r.width, iy0 - r.y));
        }
        let rb = r.y + r.height;
        if iy1 < rb {
            out.push(Rect::new(r.x, iy1, r.width, rb - iy1));
        }
        if ix0 > r.x {
            out.push(Rect::new(r.x, iy0, ix0 - r.x, iy1 - iy0));
        }
        let rr = r.x + r.width;
        if ix1 < rr {
            out.push(Rect::new(ix1, iy0, rr - ix1, iy1 - iy0));
        }
    }
    out
}

/// Grid thumbnail reused as the loading/neighbour preview. Keep the (possibly
/// pending) handle in the element: dropping it cancels the cache request, and
/// using the grid's size/scale key reuses the already-decoded thumbnail.
pub(crate) fn detail_preview(shell: &Shell, post: &Post) -> Option<Image> {
    let index = shell.tile_index_of(post.id)?;
    let path = shell.grid.tiles.borrow().get(index)?.thumb_path.clone()?;
    let cache = shell.grid.cache.clone()?;
    Some(cache.file_scaled_with_limits(
        path,
        shell.grid.spec.tile_width,
        shell.ui.scale.get(),
        crate::detail::media::detail_source_limits(),
    ))
}

fn preview_el(shell: &Shell, post: &Post, bounds: Rect) -> Option<El> {
    let preview = detail_preview(shell, post)?;
    Some(
        el().absolute(bounds.x, bounds.y)
            .size(bounds.width, bounds.height)
            .transition(rune::Transition::none())
            .pixels_fit(preview.pixels(), SurfaceFit::Fill),
    )
}

/// Poster-only slot for failed states: whatever preview exists behind the
/// affordance card, nothing else (no chip duplicating its message).
fn poster_slot(shell: &Shell, post: &Post) -> El {
    let bounds = shell.detail.zoom.image_bounds();
    let mut slot = col()
        .key(format!("detail-poster-{}", post.id))
        .w_full()
        .h_full()
        .center();
    if let Some(preview) = preview_el(shell, post, bounds) {
        slot = slot.child(preview);
    }
    slot
}

pub(crate) fn loading_slot(
    shell: &Shell,
    theme: &tok::Theme,
    post: &Post,
    label: &str,
    progress: Option<DownloadProgress>,
) -> El {
    let bounds = shell.detail.zoom.image_bounds();
    let mut view = col()
        .key(format!("detail-loading-{}", post.id))
        .w_full()
        .h_full()
        .justify_center()
        .items_center();
    if let Some(preview) = preview_el(shell, post, bounds) {
        view = view.child(preview);
    }
    let fraction = progress
        .and_then(|progress| progress.total)
        .filter(|total| *total > 0)
        .map(|total| {
            progress
                .map(|p| (p.done as f32 / total as f32).clamp(0.0, 1.0))
                .unwrap_or(0.0)
        });
    let gated = shell.large_image_gated(post);
    let show_loader = !gated
        && (label.contains("loading") || label.contains("buffering") || label.contains("decoding"));
    // Unobtrusive loading UI: a small status chip at the image's bottom-left
    // and (for downloads) a hairline progress bar along the image's bottom
    // edge, instead of a centered dialog over the poster. A size-gated
    // large image is not "loading": it gets the centred affordance card
    // (`detail_media_overlay`), so this slot paints the poster only.
    if !gated {
        let chip_text = match (fraction, progress) {
            (Some(fraction), Some(progress)) => format!(
                "{} · {:.0}%",
                crate::util::format::format_bytes(progress.done),
                fraction * 100.0
            ),
            _ => label.to_owned(),
        };
        let mut chip = row()
            .gap(8.0)
            .items_center()
            .px(10.0)
            .py(6.0)
            .radius(8.0)
            .fill(theme.card.alpha(0.88));
        if show_loader {
            chip = chip.child(loading_spinner(theme.text_secondary));
        }
        chip = chip.child(
            text(chip_text)
                .font(type_::LABEL)
                .color(theme.text_secondary),
        );
        view = view.child(chip.absolute(bounds.x + 12.0, bounds.y + bounds.height - 44.0));
    }
    if let Some(fraction) = fraction {
        view = view.child(
            el().absolute(bounds.x, bounds.y + bounds.height - 4.0)
                .w(bounds.width)
                .h(4.0)
                .radius(2.0)
                .clip_rounded(2.0)
                .fill(theme.control_track.alpha(0.6))
                .a11y_hidden()
                .child(
                    el().w(bounds.width * fraction)
                        .h_full()
                        .fill(tok::accent(0, true)),
                ),
        );
    }
    view
}

/// What the centred media affordance (if any) must offer for `post`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MediaAffordanceKind {
    /// Over the size gate: tap to approve the download.
    Gated,
    /// Download or decode failed: tap to retry through the registry path
    /// (video retries reopen the session instead).
    Failed,
    /// Still loading, but the sheet covers the bottom-left chip: duplicate
    /// a small pill above the sheet so progress stays discoverable.
    Loading,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct MediaAffordance {
    pub(crate) kind: MediaAffordanceKind,
    pub(crate) title: String,
    pub(crate) body: String,
    /// Button caption, `None` for the passive loading pill.
    pub(crate) action: Option<String>,
}

fn loading_label(shell: &Shell, post: &Post) -> String {
    if let Some(progress) = shell.model().and_then(|model| model.detail_progress(post.id)) {
        return match progress.total {
            Some(total) if total > 0 => {
                format!("loading · {}%", progress.done.saturating_mul(100) / total)
            }
            _ => format!("loading · {} KiB", progress.done / 1024),
        };
    }
    if shell
        .detail
        .paths
        .get(&post.id)
        .is_some_and(|path| path.is_ok())
    {
        "decoding…".to_owned()
    } else {
        "loading…".to_owned()
    }
}

/// Classify the current post's media state into the affordance it needs.
/// `None` means the media slot itself is sufficient (ready, or the normal
/// loading poster + chip with no sheet covering it). This is content
/// state, not chrome: it renders regardless of chrome visibility and
/// above the sheet, so a state that needs a tap is never stranded under
/// the scrim or hidden with auto-hidden chrome.
pub(crate) fn media_affordance(shell: &Shell, post: &Post) -> Option<MediaAffordance> {
    if shell.page != Page::Detail {
        return None;
    }
    if post.is_video() {
        // The chrome retry chip owns this state while it is visible; the
        // centred card only steps in when the sheet covers it or the
        // user hid the chrome.
        if let VideoState::Failed { message } = &shell.detail.video_state
            && shell
                .detail
                .video_request
                .is_none_or(|(id, _)| id == post.id)
            && (shell.detail.sheet || !shell.detail.chrome_visible)
        {
            return Some(MediaAffordance {
                kind: MediaAffordanceKind::Failed,
                title: "video failed to load".to_owned(),
                body: shell
                    .detail
                    .video_error
                    .clone()
                    .unwrap_or_else(|| message.clone()),
                action: Some("retry".to_owned()),
            });
        }
        if shell.detail.sheet && detail_spinner_visible(shell) {
            let body = match &shell.detail.video_state {
                VideoState::Playing if shell.detail.buffering => "buffering…".to_owned(),
                _ if shell.detail.video.is_some() => "buffering…".to_owned(),
                _ => "loading video…".to_owned(),
            };
            return Some(MediaAffordance {
                kind: MediaAffordanceKind::Loading,
                title: body.clone(),
                body,
                action: None,
            });
        }
        return None;
    }
    let primary = shell.detail.images.get(&post.id);
    let decoded = primary.is_some_and(image_decoded_ok)
        || matches!(&shell.detail.full_image, Some((id, image)) if *id == post.id && image_decoded_ok(image));
    if decoded {
        return None;
    }
    if let Some(Err(error)) = shell.detail.paths.get(&post.id) {
        return Some(MediaAffordance {
            kind: MediaAffordanceKind::Failed,
            title: "failed to load".to_owned(),
            body: error.clone(),
            action: Some("retry".to_owned()),
        });
    }
    if let Some(error) = primary.and_then(|image| image.error()) {
        return Some(MediaAffordance {
            kind: MediaAffordanceKind::Failed,
            title: "couldn't decode this image".to_owned(),
            body: error.to_string(),
            action: Some("retry".to_owned()),
        });
    }
    if shell.large_image_gated(post) {
        let size = post
            .file_size
            .map(|size| crate::util::format::format_bytes(size));
        return Some(MediaAffordance {
            kind: MediaAffordanceKind::Gated,
            title: "large image".to_owned(),
            body: match size {
                Some(size) => format!("{size} · {} × {}", post.width, post.height),
                None => format!("{} × {}", post.width, post.height),
            },
            action: Some("load image".to_owned()),
        });
    }
    if shell.detail.sheet {
        let body = loading_label(shell, post);
        return Some(MediaAffordance {
            kind: MediaAffordanceKind::Loading,
            title: body.clone(),
            body,
            action: None,
        });
    }
    None
}

/// Centred affordance card for gated/failed media (and a loading pill
/// while the sheet covers the chip), rendered in `detail_view` *after*
/// the sheet so it paints and takes presses above the sheet and its
/// scrim. Centred on the media bounds intersected with the area the
/// sheet does not cover.
pub(crate) fn detail_media_overlay(
    shell: &Shell,
    theme: &tok::Theme,
    safe: [f32; 4],
) -> Option<El> {
    // While a swipe-dismiss is displacing the media, the static card
    // would float over the sliding-out page; hide it like the
    // neighbours (it returns if the dismiss springs back).
    if shell.detail.dismiss.phase() != crate::detail::dismiss::DismissPhase::Idle
        && shell.detail.dismiss.offset().abs() > 0.5
    {
        return None;
    }
    let post = shell.model()?.post_at(shell.detail.index)?;
    let affordance = media_affordance(shell, &post)?;
    let [safe_top, safe_right, safe_bottom, safe_left] = safe;
    let content_width = (shell.detail.width - safe_left - safe_right).max(1.0);
    let content_height = (shell.detail.height - safe_top - safe_bottom).max(1.0);
    let visible_bottom = if shell.detail.sheet {
        safe_top + content_height - crate::view::detail::sheet::sheet_height(content_height) - 12.0
    } else {
        safe_top + content_height
    };
    let (vx, vy, vw, vh) = (
        safe_left,
        safe_top,
        content_width,
        (visible_bottom - safe_top).max(1.0),
    );
    let bounds = shell.detail.zoom.image_bounds();
    let (ox, oy) = (bounds.x.max(vx), bounds.y.max(vy));
    let (ox2, oy2) = (
        (bounds.x + bounds.width).min(vx + vw),
        (bounds.y + bounds.height).min(vy + vh),
    );
    let (cx, cy) = if ox2 - ox >= 120.0 && oy2 - oy >= 48.0 {
        ((ox + ox2) / 2.0, (oy + oy2) / 2.0)
    } else {
        (vx + vw / 2.0, vy + vh / 2.0)
    };
    let post_id = post.id;
    let is_video = post.is_video();
    let (card_w, card_h) = match affordance.kind {
        MediaAffordanceKind::Loading => (240.0f32.min(vw - 16.0).max(160.0), 44.0),
        MediaAffordanceKind::Gated => ((vw - 32.0).clamp(180.0, 340.0), 128.0),
        MediaAffordanceKind::Failed => ((vw - 32.0).clamp(180.0, 340.0), 152.0),
    };
    let x = (cx - card_w / 2.0).clamp(vx + 8.0, (vx + vw - card_w - 8.0).max(vx + 8.0));
    let y = (cy - card_h / 2.0).clamp(vy + 8.0, (vy + vh - card_h - 8.0).max(vy + 8.0));
    if affordance.kind == MediaAffordanceKind::Loading {
        return Some(
            el().key("detail-media-affordance")
                .role("group")
                .label(affordance.body.clone())
                .absolute(x, y)
                .size(card_w, card_h)
                .center()
                .radius(10.0)
                .fill(theme.card.alpha(0.92))
                .shadow(0.0, 8.0, rune::Color::BLACK.alpha(0.3))
                .child(
                    row()
                        .gap(8.0)
                        .items_center()
                        .child(loading_spinner(theme.text_secondary))
                        .child(
                            text(affordance.body.clone())
                                .font(type_::LABEL)
                                .color(theme.text_secondary),
                        ),
                ),
        );
    }
    let (icon_el, button_key, button_label) = match affordance.kind {
        MediaAffordanceKind::Gated => (
            icon(&DOWNLOAD_ICON, 18.0).color(theme.text_secondary),
            "detail-large-load",
            "Load large image",
        ),
        _ => (
            icon(&FAILED_ICON, 18.0).color(theme.text_secondary),
            "detail-media-retry",
            "Retry loading media",
        ),
    };
    let action = affordance.action.clone().unwrap_or_default();
    let gated = affordance.kind == MediaAffordanceKind::Gated;
    let button_icon = if gated {
        icon(&DOWNLOAD_ICON, 15.0).color(theme.bg)
    } else {
        icon_text(icons::REFRESH_CCW, 15.0, theme.bg)
    };
    let button = el().key(button_key)
        .role("button")
        .label(button_label)
        .focusable(true)
        .h(34.0)
        .px(14.0)
        .center()
        .radius(9.0)
        .fill(tok::accent(0, true))
        .cursor(rune::Cursor::Pointer)
        .on_press(move |s: &mut Shell, tx: &mut Tx| {
            if is_video {
                s.retry_video();
            } else if gated {
                s.approve_large_image(post_id);
                s.ensure_detail_media();
            } else {
                s.retry_detail_media();
            }
            tx.request_poll();
        })
        .child(
            row()
                .gap(6.0)
                .items_center()
                .child(button_icon)
                .child(
                    text(action)
                        .font(type_::LABEL)
                        .color(theme.bg)
                        .a11y_hidden(),
                ),
        );
    Some(
        col().key("detail-media-affordance")
            .role("group")
            .label(format!("{} {}", affordance.title, affordance.body))
            .absolute(x, y)
            .size(card_w, card_h)
            .padding(14.0)
            .gap(8.0)
            .items_center()
            .justify_center()
            .radius(14.0)
            .fill(theme.card.alpha(0.95))
            .border(1.0, theme.card_border)
            .shadow(0.0, 10.0, rune::Color::BLACK.alpha(0.35))
            .child(
                row()
                    .gap(8.0)
                    .items_center()
                    .child(icon_el)
                    .child(
                        text(affordance.title.clone())
                            .font(type_::TITLE)
                            .color(theme.text),
                    ),
            )
            .child(
                text(affordance.body.clone())
                    .font(type_::LABEL)
                    .color(theme.text_secondary)
                    .truncate(),
            )
            .child(button),
    )
}

pub(crate) fn detail_neighbor(shell: &Shell, theme: &tok::Theme, post: &Post) -> El {
    if let Some(image) = detail_preview(shell, post) {
        // Same contained rect the full image will use after the settle, so the
        // preview does not jump when the pager lands.
        let bounds = preview_bounds(shell, post);
        return el()
            .absolute(bounds.x, bounds.y)
            .size(bounds.width, bounds.height)
            .transition(rune::Transition::none())
            .pixels_fit(image.pixels(), SurfaceFit::Fill);
    }
    text("…").font(type_::LABEL).color(theme.text_secondary)
}

/// Contained media rect for a neighbour preview, using the current zoom
/// transform so a zoomed handoff does not snap the incoming/outgoing page back
/// to rest scale mid-swipe.
fn preview_bounds(shell: &Shell, post: &Post) -> Rect {
    let width = shell.detail.width.max(1.0);
    let height = shell.detail.height.max(1.0);
    let aspect = if post.height == 0 {
        1.0
    } else {
        post.width as f32 / post.height as f32
    };
    let (w, h) = leafbooru_core::contain_size(width, height, aspect);
    shell.detail.zoom.bounds_for(Size::new(w, h))
}

#[cfg(test)]
mod tests {
    use leafbooru_core::models::MediaVariant;

    use crate::detail::ambient::{AMBIENT_SCRIM, AMBIENT_SIZE};
    use crate::tests::TestEnv;
    use crate::view::view;

    use super::*;

    fn run(shell: Shell, width: f32, height: f32) -> rune::Runtime<Shell> {
        let mut rt = rune::Runtime::new(shell, view, (width, height), rune::Env::new(true, 1.0));
        rt.frame(0.0);
        // The slot width follows `on_layout` one frame behind the first build and
        // lands on Rune's layout frame spring; settle it before measuring.
        rt.frame(1.0 / 60.0);
        rt.settle_all();
        rt.frame(1.0 / 60.0);
        rt
    }

    fn thumb(shell: &mut Shell, index: usize) -> (Image, Image) {
        let post = shell
            .model()
            .and_then(|model| model.post_at(index))
            .expect("post");
        let path = shell
            .model()
            .expect("model")
            .media_path(post.id, MediaVariant::Thumbnail, post.is_video())
            .expect("fixture thumbnail");
        let tile = shell.tile_index_of(post.id).expect("tile");
        shell.grid.tiles.borrow_mut()[tile].thumb_path = Some(path.clone());
        let cache = shell.grid.cache.clone().expect("image cache");
        let scale = shell.ui.scale.get().max(0.1);
        // Warm the 64 px ambient decode (and the grid's own preview) and keep
        // both handles alive so the view reuses these decodes. Production
        // requests carry the shared still-source limits, so warm those keys.
        let limits = crate::detail::media::detail_source_limits();
        let ambient = cache.file_scaled_with_limits(
            &path,
            AMBIENT_SIZE as f32 / scale,
            scale,
            limits,
        );
        ambient.wait().expect("ambient source decodes");
        let preview =
            cache.file_scaled_with_limits(&path, shell.grid.spec.tile_width, scale, limits);
        preview.wait().expect("preview decodes");
        (ambient, preview)
    }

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

    fn ambient_pixels(shell: &Shell) -> (u32, u32, Vec<u8>) {
        shell
            .detail
            .ambient
            .pixels()
            .expect("the ambient texture exists")
            .to_rgba()
            .expect("the ambient texture reads back")
    }

    fn centre(pixels: &(u32, u32, Vec<u8>)) -> [u8; 4] {
        let (width, height, rgba) = pixels;
        assert_eq!((*width, *height), (AMBIENT_SIZE, AMBIENT_SIZE));
        let at = (((height / 2) * width + width / 2) * 4) as usize;
        [rgba[at], rgba[at + 1], rgba[at + 2], rgba[at + 3]]
    }

    fn washed(channel: u8) -> i32 {
        let keep = (255.0 * (1.0 - AMBIENT_SCRIM)).round() as i32;
        (i32::from(channel) * keep + 127) / 255
    }

    #[test]
    fn ambient_uses_a_64px_box_blur_without_media_work() {
        let env = TestEnv::new("detail-ambient-preview");
        let mut shell = env.shell_with_posts(3);
        let (ambient, preview) = thumb(&mut shell, 0);
        assert!(
            ambient
                .size()
                .is_some_and(|[w, h]| { w <= AMBIENT_SIZE + 1 && h <= AMBIENT_SIZE + 1 }),
            "the ambient source is a 64 px decode: {:?}",
            ambient.size()
        );
        shell.open_detail(0);
        let requests = shell.detail.requests.len();

        let rt = run(shell, 1280.0, 800.0);
        let (layer, _) = rt.presented("detail-ambient").expect("ambient is mounted");
        assert!(
            (layer[2] - 1280.0).abs() < 1.0,
            "ambient covers the window: {layer:?}"
        );
        assert!(
            (layer[3] - 800.0).abs() < 1.0,
            "ambient covers the window: {layer:?}"
        );
        assert!(
            rt.find("detail-ambient-crossfade").is_none(),
            "no per-post crossfade layer remains"
        );
        assert!(
            rt.find(&format!("detail-ambient-{}", 1)).is_none(),
            "the ambient is one page-level texture, not one layer per post"
        );
        assert_eq!(
            rt.state.detail.requests.len(),
            requests,
            "the ambient must not request media"
        );
        drop((ambient, preview));
    }

    #[test]
    fn ambient_falls_back_to_the_decoded_detail_image() {
        let env = TestEnv::new("detail-ambient-image");
        let mut shell = env.shell_with_posts(2);
        solid_detail_image(&mut shell, 0, [90, 120, 60, 255]);
        shell.open_detail(0);
        let requests = shell.detail.requests.len();

        let rt = run(shell, 1280.0, 800.0);
        assert!(
            rt.find("detail-ambient").is_some(),
            "the detail image feeds the ambient"
        );
        let pixels = ambient_pixels(&rt.state);
        assert_eq!((pixels.0, pixels.1), (AMBIENT_SIZE, AMBIENT_SIZE));
        assert_eq!(
            rt.state.detail.requests.len(),
            requests,
            "the ambient must not request media"
        );
    }

    #[test]
    fn ambient_blends_at_the_continuous_page() {
        let env = TestEnv::new("detail-ambient-crossfade");
        let mut shell = env.shell_with_posts(3);
        solid_detail_image(&mut shell, 0, [255, 0, 0, 255]);
        solid_detail_image(&mut shell, 1, [0, 0, 255, 255]);
        shell.open_detail(0);
        shell.detail.pager.jump_to(0.5);
        assert!(
            shell.refresh_detail_ambient(),
            "the page move rebuilds the blend"
        );
        assert!(
            !shell.refresh_detail_ambient(),
            "an unchanged page key does no per-frame work"
        );

        let rt = run(shell, 1280.0, 800.0);
        let mixed = centre(&ambient_pixels(&rt.state));
        assert_eq!(mixed[1], 0);
        assert_eq!(mixed[3], 255);
        assert!(
            mixed[0] > 0 && mixed[2] > 0,
            "the midpoint holds both posts: {mixed:?}"
        );
        assert!(
            (i32::from(mixed[0]) - i32::from(mixed[2])).abs() <= 2,
            "a red/blue midpoint is balanced: {mixed:?}"
        );
    }

    #[test]
    fn ambient_at_rest_is_the_current_post() {
        let env = TestEnv::new("detail-ambient-rest");
        let mut shell = env.shell_with_posts(3);
        solid_detail_image(&mut shell, 0, [255, 0, 0, 255]);
        solid_detail_image(&mut shell, 1, [0, 0, 255, 255]);
        shell.open_detail(0);
        let base = centre(&ambient_pixels(&shell));
        assert!(base[0] > 0 && base[2] == 0, "page 0 is red: {base:?}");
        assert_eq!(base[0] as i32, washed(255));

        shell.jump_detail(1);
        let next = centre(&ambient_pixels(&shell));
        assert!(next[2] > 0 && next[0] == 0, "page 1 is blue: {next:?}");
        assert_eq!(next[2] as i32, washed(255));
    }

    #[test]
    fn neighbor_preview_uses_the_retained_zoom_transform() {
        use crate::detail::pager::Point;

        let env = TestEnv::new("detail-neighbor-zoom");
        let mut shell = env.shell_with_posts(3);
        shell.detail.width = 1280.0;
        shell.detail.height = 800.0;
        shell.open_detail(0);
        let center = Point::new(640.0, 400.0);
        shell.detail.zoom.begin_pinch(center);
        shell.detail.zoom.pinch(center, 2.5);
        shell.detail.zoom.end_pinch();
        assert!(shell.detail.zoom.pan(Point::new(40.0, -30.0)));

        let post = shell
            .model()
            .and_then(|model| model.post_at(1))
            .expect("neighbour post");
        let aspect = if post.height == 0 {
            1.0
        } else {
            post.width as f32 / post.height as f32
        };
        let (w, h) = leafbooru_core::contain_size(1280.0, 800.0, aspect);
        let expected = shell.detail.zoom.bounds_for(Size::new(w, h));
        let bounds = preview_bounds(&shell, &post);
        assert_eq!(bounds, expected);
        assert!(
            (bounds.width - w * 2.5).abs() < 1.0 && (bounds.height - h * 2.5).abs() < 1.0,
            "the neighbour keeps the 2.5x scale: {bounds:?} from {w}x{h}"
        );
    }

    #[test]
    fn ambient_is_absent_without_a_ready_image() {
        let env = TestEnv::new("detail-ambient-none");
        let mut shell = env.shell_with_posts(2);
        shell.open_detail(0);
        let requests = shell.detail.requests.len();

        let rt = run(shell, 1280.0, 800.0);
        assert!(rt.find("detail-ambient").is_none());
        assert!(
            rt.find("detail-loading-1").is_some(),
            "the loading card still builds"
        );
        assert_eq!(
            rt.state.detail.requests.len(),
            requests,
            "no ambient means no media work"
        );
    }

    #[test]
    fn zoomed_media_is_clipped_to_its_page_slot() {
        use crate::detail::pager::Point;

        let env = TestEnv::new("detail-slot-clip");
        let mut shell = env.shell_with_posts(3);
        shell.detail.width = 1280.0;
        shell.detail.height = 800.0;
        shell.open_detail(0);
        let post = shell
            .model()
            .and_then(|model| model.post_at(0))
            .expect("post");
        let cache = shell.grid.cache.clone().expect("image cache");
        let image = cache.rgba(48, 32, vec![90; 48 * 32 * 4]);
        image.wait().expect("rgba decodes");
        shell.store_detail_image(post.id, image);
        // Pan right with the image zoomed. At page 0.5 the current slot occupies
        // x = -640..640, so an unclipped zoom would paint into the neighbour's
        // half of the window.
        let center = Point::new(640.0, 400.0);
        shell.detail.zoom.begin_pinch(center);
        shell.detail.zoom.pinch(center, 2.5);
        shell.detail.zoom.end_pinch();
        assert!(shell.detail.zoom.pan(Point::new(10_000.0, 0.0)));
        shell.detail.pager.jump_to(0.5);

        let rt = run(shell, 1280.0, 800.0);
        let key = format!("detail-image-{}", post.id);
        let image = rt
            .elements()
            .into_iter()
            .find(|element| element.key.as_deref() == Some(key.as_str()))
            .expect("the zoomed image is mounted");
        assert!(
            image.visible[2] <= 640.5,
            "the zoomed image stops at its page's right edge: {:?}",
            image.visible
        );
        assert!(
            image.visible[0] >= -0.5,
            "the zoomed image starts at its page's left edge: {:?}",
            image.visible
        );
        assert!(
            image.visible[2] > image.visible[0],
            "the image is still visible inside its page: {:?}",
            image.visible
        );
    }

    const THREE_FRAME_GIF: &[u8] = &[
        0x47, 0x49, 0x46, 0x38, 0x39, 0x61, 0x01, 0x00, 0x01, 0x00, 0x91, 0x00, 0x00, 0xFF, 0x00,
        0x00, 0x00, 0xFF, 0x00, 0x00, 0x00, 0xFF, 0x00, 0x00, 0x00, 0x21, 0xFF, 0x0B, b'N', b'E',
        b'T', b'S', b'C', b'A', b'P', b'E', b'2', b'.', b'0', 0x03, 0x01, 0x00, 0x00, 0x00, 0x21,
        0xF9, 0x04, 0x00, 0x0A, 0x00, 0x00, 0x00, 0x2C, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x01,
        0x00, 0x00, 0x02, 0x02, 0x44, 0x01, 0x00, 0x21, 0xF9, 0x04, 0x00, 0x0A, 0x00, 0x00, 0x00,
        0x2C, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0x02, 0x02, 0x4C, 0x01, 0x00,
        0x21, 0xF9, 0x04, 0x00, 0x0A, 0x00, 0x00, 0x00, 0x2C, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00,
        0x01, 0x00, 0x00, 0x02, 0x02, 0x54, 0x01, 0x00, 0x3B,
    ];

    fn animated_gif(shell: &Shell) -> Image {
        let cache = shell.grid.cache.clone().expect("image cache");
        let image = cache.load(THREE_FRAME_GIF.to_vec());
        image.wait().expect("gif decodes");
        assert!(image.is_animated(), "the fixture gif keeps its motion");
        image
    }

    #[test]
    fn spinner_visible_only_while_detail_media_loads() {
        let env = TestEnv::new("detail-spinner-visible");
        let mut shell = env.shell_with_posts(2);
        assert!(!detail_spinner_visible(&shell), "no spinner on the grid");
        shell.open_detail(0);
        assert!(detail_spinner_visible(&shell), "loading detail shows the spinner");
        solid_detail_image(&mut shell, 0, [90, 120, 60, 255]);
        assert!(!detail_spinner_visible(&shell), "a ready image stops the spinner");
    }

    #[test]
    fn spinner_arms_paced_wake_and_advances() {
        let env = TestEnv::new("detail-spinner-wake");
        let mut shell = env.shell_with_posts(2);
        shell.open_detail(0);
        let mut rt = rune::Runtime::new(shell, view, (1280.0, 800.0), rune::Env::new(true, 1.0));
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        assert!(
            rt.elements()
                .iter()
                .any(|element| element.key.as_deref() == Some("spinner-arc")),
            "the rotating arc leaf is mounted"
        );
        let first = rt.wake_deadline().expect("the paced rotation arms a timer wake");
        rt.frame(1.0 / 24.0);
        let second = rt.wake_deadline().expect("the rotation re-arms its wake");
        assert!(second > first, "the wake advances: {first} -> {second}");
        assert!(
            (second - first - 1.0 / 24.0).abs() < 1e-3,
            "the wake cadence is the paced step: {first} -> {second}"
        );
    }

    #[test]
    fn animated_image_visible_tracks_ready_images() {
        let env = TestEnv::new("detail-animated-visible");
        let mut shell = env.shell_with_posts(2);
        assert!(!animated_image_visible(&shell));
        shell.open_detail(0);
        let post = shell
            .model()
            .and_then(|model| model.post_at(0))
            .expect("post");
        assert!(!animated_image_visible(&shell), "nothing decoded yet");
        let gif = animated_gif(&shell);
        shell.store_detail_image(post.id, gif);
        assert!(animated_image_visible(&shell), "the detail gif is playing");
        solid_detail_image(&mut shell, 0, [90, 120, 60, 255]);
        assert!(!animated_image_visible(&shell), "a static image needs no pump");
    }

    fn press_centre(rt: &mut rune::Runtime<Shell>, key: &str) {
        let (rect, _) = rt.presented(key).unwrap_or_else(|| panic!("{key} is mounted"));
        let (x, y) = (rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0);
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        for _ in 0..3 {
            rt.frame(1.0 / 60.0);
        }
    }

    fn affordance_above_sheet(rt: &rune::Runtime<Shell>, key: &str) -> [f32; 4] {
        let (rect, _) = rt.presented(key).unwrap_or_else(|| panic!("{key} is mounted"));
        let (sheet, _) = rt
            .presented("detail-sheet")
            .expect("the sheet is mounted");
        let cy = rect[1] + rect[3] / 2.0;
        assert!(
            cy < sheet[1],
            "{key} centre {cy} is above the sheet top {}: {rect:?} vs {sheet:?}",
            sheet[1]
        );
        let hit = rt
            .element_at_with(
                rect[0] + rect[2] / 2.0,
                rect[1] + rect[3] / 2.0,
                rune::Pick::new().interactive(true),
            )
            .expect("something interactive is hit at the affordance centre");
        assert_eq!(
            hit.key(),
            Some(key),
            "the affordance, not the sheet scrim, takes the press at its centre"
        );
        rect
    }

    /// First fixture post restated as the owner's 10000×2813, >20 MiB PNG.
    fn large_shell(name: &str) -> (TestEnv, Shell) {
        use leafbooru_core::BooruSource as _;
        use leafbooru_core::fixtures::FixtureSource;
        use leafbooru_core::models::SearchQuery;

        let env = TestEnv::new(name);
        let mut shell = env.shell();
        let mut page = FixtureSource::new(3)
            .search(&SearchQuery::new("").with_limit(3))
            .expect("fixture page");
        page.posts[0].file_size = Some(30 * 1024 * 1024);
        page.posts[0].width = 10_000;
        page.posts[0].height = 2813;
        let model = shell.model().expect("fixture model").clone();
        let generation = model.begin_search("");
        model.apply_page(generation, String::new(), page);
        shell.adopt_posts();
        (env, shell)
    }

    #[test]
    fn gated_large_image_gets_a_centred_button_above_the_open_sheet() {
        let (_env, mut shell) = large_shell("affordance-gated");
        shell.open_detail(0);
        shell.detail.sheet = true;
        shell.detail.width = 1280.0;
        shell.detail.height = 800.0;
        let post = shell
            .model()
            .and_then(|model| model.post_at(0))
            .expect("post");
        let affordance = media_affordance(&shell, &post).expect("gated affordance");
        assert_eq!(affordance.kind, MediaAffordanceKind::Gated);
        assert_eq!(affordance.action.as_deref(), Some("load image"));
        assert!(
            affordance.body.contains("10000 × 2813"),
            "the gated card names the dimensions: {}",
            affordance.body
        );

        let mut rt = run(shell, 1280.0, 800.0);
        assert!(rt.find("detail-media-affordance").is_some());
        affordance_above_sheet(&rt, "detail-large-load");

        press_centre(&mut rt, "detail-large-load");
        let id = rt
            .state
            .model()
            .and_then(|model| model.post_at(0))
            .expect("post")
            .id;
        assert!(
            rt.state.detail.large_approved.contains(&id),
            "the centred button approves the gate"
        );
        assert!(
            rt.state.detail.requests.contains_key(&id),
            "approval starts the download request"
        );
    }

    #[test]
    fn failed_download_gets_a_retry_above_the_open_sheet() {
        let env = TestEnv::new("affordance-failed-download");
        let mut shell = env.shell_with_posts(2);
        shell.open_detail(0);
        shell.detail.sheet = true;
        shell.detail.width = 1280.0;
        shell.detail.height = 800.0;
        let post = shell
            .model()
            .and_then(|model| model.post_at(0))
            .expect("post");
        shell.store_detail_path(post.id, Err("network down".to_owned()));
        let affordance = media_affordance(&shell, &post).expect("failed affordance");
        assert_eq!(affordance.kind, MediaAffordanceKind::Failed);
        assert_eq!(affordance.body, "network down");

        let model = shell.model().expect("model").clone();
        let starts_before = model.detail_download_starts(post.id);
        let mut rt = run(shell, 1280.0, 800.0);
        affordance_above_sheet(&rt, "detail-media-retry");

        press_centre(&mut rt, "detail-media-retry");
        assert!(
            !matches!(rt.state.detail.paths.get(&post.id), Some(Err(_))),
            "retry drops the failed path: {:?}",
            rt.state.detail.paths.get(&post.id)
        );
        assert!(
            rt.state.detail.requests.contains_key(&post.id),
            "retry re-requests the media"
        );
        assert!(
            model.detail_download_starts(post.id) > starts_before,
            "retry starts a fresh registry download ({} -> {})",
            starts_before,
            model.detail_download_starts(post.id)
        );
    }

    #[test]
    fn failed_decode_is_not_painted_as_a_blank_ready_image() {
        let env = TestEnv::new("affordance-failed-decode");
        let mut shell = env.shell_with_posts(2);
        shell.open_detail(0);
        shell.detail.sheet = true;
        shell.detail.width = 1280.0;
        shell.detail.height = 800.0;
        let post = shell
            .model()
            .and_then(|model| model.post_at(0))
            .expect("post");
        let cache = shell.grid.cache.clone().expect("image cache");
        let broken = cache.load(b"definitely not an image".to_vec());
        assert!(broken.wait().is_err(), "the fixture bytes cannot decode");
        assert!(broken.is_ready(), "a decode error still settles the handle");
        shell.store_detail_image(post.id, broken);

        assert!(
            !detail_spinner_visible(&shell),
            "a terminal decode error does not spin"
        );
        let affordance = media_affordance(&shell, &post).expect("decode affordance");
        assert_eq!(affordance.kind, MediaAffordanceKind::Failed);
        assert_eq!(affordance.title, "couldn't decode this image");
        assert!(!affordance.body.is_empty(), "the decode error explains itself");

        let rt = run(shell, 1280.0, 800.0);
        assert!(
            rt.find(&format!("detail-image-{}", post.id)).is_none(),
            "the failed handle is not painted as a ready image"
        );
        assert!(
            rt.find(&format!("detail-poster-{}", post.id)).is_some(),
            "the poster slot stands behind the affordance"
        );
        affordance_above_sheet(&rt, "detail-media-retry");
    }

    #[test]
    fn loading_only_duplicates_the_pill_when_the_sheet_covers_the_chip() {
        let env = TestEnv::new("affordance-loading");
        let mut shell = env.shell_with_posts(2);
        shell.open_detail(0);
        let post = shell
            .model()
            .and_then(|model| model.post_at(0))
            .expect("post");
        assert!(
            media_affordance(&shell, &post).is_none(),
            "sheet closed: the normal bottom-left chip suffices"
        );
        shell.detail.sheet = true;
        let affordance = media_affordance(&shell, &post).expect("loading pill over the sheet");
        assert_eq!(affordance.kind, MediaAffordanceKind::Loading);
        assert!(affordance.action.is_none());

        solid_detail_image(&mut shell, 0, [90, 120, 60, 255]);
        assert!(
            media_affordance(&shell, &post).is_none(),
            "a ready image needs no affordance even with the sheet open"
        );
    }

    #[test]
    fn video_failure_affordance_only_when_the_chrome_chip_is_covered() {
        let env = TestEnv::new("affordance-video-failed");
        let mut shell = env.shell_with_posts(20);
        let (index, id) = {
            let tiles = shell.grid.tiles.borrow();
            tiles
                .iter()
                .enumerate()
                .find(|(_, tile)| tile.video)
                .map(|(index, tile)| (index, tile.id))
                .expect("fixture video")
        };
        shell.page = Page::Detail;
        shell.detail.index = index;
        shell.detail.pager.set_count(shell.post_count());
        shell.detail.video_state = VideoState::Failed {
            message: "video playback failed".to_owned(),
        };
        shell.detail.video_request = Some((id, 8));
        let post = shell
            .model()
            .and_then(|model| model.post_at(index))
            .expect("video post");

        shell.detail.chrome_visible = true;
        assert!(
            media_affordance(&shell, &post).is_none(),
            "the visible chrome retry chip owns the failure"
        );
        shell.detail.sheet = true;
        let affordance = media_affordance(&shell, &post).expect("sheet-covered retry");
        assert_eq!(affordance.kind, MediaAffordanceKind::Failed);
        shell.detail.sheet = false;
        shell.detail.chrome_visible = false;
        assert_eq!(
            media_affordance(&shell, &post).expect("chrome-hidden retry").kind,
            MediaAffordanceKind::Failed
        );
    }

    #[test]
    fn animated_image_visible_tracks_grid_band() {
        let env = TestEnv::new("grid-animated-visible");
        let shell = env.shell_with_posts(2);
        let post = shell
            .model()
            .and_then(|model| model.post_at(0))
            .expect("post");
        let tile = shell.tile_index_of(post.id).expect("tile");
        shell.grid.tiles.borrow_mut()[tile].animated = true;
        shell
            .grid
            .band
            .set(crate::grid::layout::Band { first: 0, last: 1 });
        let gif = animated_gif(&shell);
        shell.grid.images.borrow_mut().insert(post.id, gif);
        assert!(
            animated_image_visible(&shell),
            "an animated thumb in the band pumps"
        );
        shell
            .grid
            .band
            .set(crate::grid::layout::Band { first: 1, last: 2 });
        assert!(!animated_image_visible(&shell), "scrolled out of the band");
    }

    /// 16x12, 3-frame animated WebP generated with PIL (100 ms frames).
    const ANIMATED_WEBP_HEX: &str = "524946461801000057454250565038580a000000020000000f00000b0000414e494d06000000000000000000414e4d464a0000000000000000000f00000b00006400000256503820320000003001009d012a10000c0001402625a000037000fef2eb7ffff9b03ff6f3ff047a01ffffd2e0fffe9707fff4b83ff4a4000000414e4d464c0000000000000000000f00000b00006400000056503820340000003401009d012a10000c0000002625a000037000fee9221ffff79f3fffb9f3fffb9f3fe8cfffff29fbfff238ffff238ffe50200000414e4d46460000000000000000000f00000b000064000000565038202e0000003401009d012a10000c0000002625a000037000fefb55e3ffff4b83fffa5c1fffd2e0ffd2e0fffad5e557acaba000";

    #[test]
    fn animated_webp_thumb_decodes_animated_in_the_grid_band() {
        let env = TestEnv::new("grid-animated-webp-band");
        let shell = env.shell_with_posts(2);
        let post = shell
            .model()
            .and_then(|model| model.post_at(0))
            .expect("post")
            .clone();
        let bytes: Vec<u8> = (0..ANIMATED_WEBP_HEX.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&ANIMATED_WEBP_HEX[i..i + 2], 16).expect("hex"))
            .collect();
        let path = std::env::temp_dir().join(format!(
            "leafbooru-grid-animated-webp-{}",
            std::process::id()
        ));
        std::fs::write(&path, &bytes).expect("webp thumb fixture writes");
        let cleanup = path.clone();
        {
            let tile = shell.tile_index_of(post.id).expect("tile");
            let mut tiles = shell.grid.tiles.borrow_mut();
            tiles[tile].animated = true;
            tiles[tile].thumb_path = Some(path);
            tiles[tile].state = crate::grid::tile::TileState::Ready;
}
        shell.bump_grid();
        let mut rt = rune::Runtime::new(shell, view, (1280.0, 800.0), rune::Env::new(true, 1.0));
        rt.poll = Some(crate::app::poll);
        for _ in 0..6 {
            rt.frame(1.0 / 60.0);
        }
        let image = rt
            .state
            .grid
            .images
            .borrow()
            .get(&post.id)
            .cloned()
            .expect("the band tile decoded its thumbnail");
        image.wait().expect("webp thumb decodes");
        assert!(
            image.is_animated(),
            "an animated WebP thumb keeps its motion in the grid band"
        );
        assert!(
            animated_image_visible(&rt.state),
            "and the poll frame pump wakes for it"
        );
        let _ = std::fs::remove_file(&cleanup);
    }

    /// A shell settled on the fixture video with a manually opened session
    /// that has landed a frame (the chrome tests' pattern). `None` where
    /// libmpv/the clip is unavailable on this host.
    fn video_shell_with_frame(name: &str) -> Option<(TestEnv, Shell, usize, PostId)> {
        let env = TestEnv::new(name);
        let mut shell = env.shell_with_posts(20);
        let (index, id) = {
            let tiles = shell.grid.tiles.borrow();
            tiles
                .iter()
                .enumerate()
                .find(|(_, tile)| tile.video)
                .map(|(index, tile)| (index, tile.id))?
        };
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/clip.mp4");
        if !path.exists() {
            return None;
        }
        let mut session = crate::detail::video::VideoSession::open(
            crate::detail::video::VideoSource::Path(path),
            (640, 360),
            100,
            false,
            false,
            std::sync::Arc::new(|| {}),
            0,
        )
        .ok()?;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !session.has_frame() && std::time::Instant::now() < deadline {
            session.poll();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        if !session.has_frame() {
            return None;
        }
        shell.page = Page::Detail;
        shell.detail.index = index;
        shell.detail.width = 1280.0;
        shell.detail.height = 800.0;
        shell.detail.pager.set_count(shell.post_count());
        shell.detail.pager.jump_to(index as f32);
        shell.detail.video = Some((id, session));
        shell.detail.video_request = Some((id, 1));
        shell.detail.video_state = VideoState::Paused;
        shell.update_zoom_bounds();
        Some((env, shell, index, id))
    }

    fn glow_blur_opacity(rt: &rune::Runtime<Shell>, id: PostId) -> Option<(f32, f32)> {
        let key = format!("detail-video-glow-{id}");
        rt.elements()
            .iter()
            .find(|e| e.key.as_deref() == Some(key.as_str()))
            .map(|e| (e.blur, e.layer_opacity))
    }

    #[test]
    fn clone_glow_mounts_enlarged_blurred_behind_the_video() {
        let Some((_env, shell, _index, id)) = video_shell_with_frame("glow-clone-mounts") else {
            return;
        };
        let mut rt = run(shell, 1280.0, 800.0);
        let glow_key = format!("detail-video-glow-{id}");
        let front_key = format!("detail-video-{id}");
        let (glow, _) = rt
            .presented(&glow_key)
            .expect("the clone mounts behind a settled video");
        let (front, _) = rt.presented(&front_key).expect("the front video mounts");
        assert!(front[2] > 10.0 && front[3] > 10.0, "front rect: {front:?}");
        // Enlarged about the same centre at the clone scale.
        assert!(
            (glow[2] - front[2] * GLOW_CLONE_SCALE).abs() < 2.0
                && (glow[3] - front[3] * GLOW_CLONE_SCALE).abs() < 2.0,
            "clone is {GLOW_CLONE_SCALE}x the front: glow {glow:?} front {front:?}"
        );
        assert!(
            (glow[0] + glow[2] / 2.0 - (front[0] + front[2] / 2.0)).abs() < 2.0
                && (glow[1] + glow[3] / 2.0 - (front[1] + front[3] / 2.0)).abs() < 2.0,
            "clone shares the front centre: glow {glow:?} front {front:?}"
        );
        let (blur, opacity) = glow_blur_opacity(&rt, id).expect("glow element info");
        assert!(
            (blur - GLOW_CLONE_BLUR_DEVICE_PX).abs() < 1.0,
            "blur sigma at scale 1 is the device-px budget in points: {blur}"
        );
        assert!(
            (opacity - GLOW_CLONE_OPACITY).abs() < 0.02,
            "clone opacity: {opacity}"
        );
        let _ = &mut rt;
    }

    #[test]
    fn clone_glow_hides_while_the_pager_drags() {
        let Some((_env, shell, _index, id)) = video_shell_with_frame("glow-clone-drag") else {
            return;
        };
        let mut rt = run(shell, 1280.0, 800.0);
        let glow_key = format!("detail-video-glow-{id}");
        assert!(rt.find(&glow_key).is_some(), "clone shows at rest");
        rt.update(|s, _tx| {
            s.detail.pager.begin_drag(crate::detail::pager::Point::new(640.0, 400.0));
        });
        rt.frame(1.0 / 60.0);
        rt.frame(1.0 / 60.0);
        assert!(
            rt.find(&glow_key).is_none(),
            "the settled gate hides the clone mid-drag (poster ambient shows)"
        );
        assert!(
            rt.find(&format!("detail-video-{id}")).is_some(),
            "the front video stays mounted"
        );
    }

    #[test]
    fn clone_glow_hides_when_ambience_is_toggled_off() {
        let Some((_env, shell, _index, id)) =
            video_shell_with_frame("glow-clone-toggle")
        else {
            return;
        };
        shell
            .model()
            .expect("model")
            .settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .video_ambience = false;
        let mut rt = run(shell, 1280.0, 800.0);
        assert!(
            rt.find(&format!("detail-video-glow-{id}")).is_none(),
            "toggle off removes the clone"
        );
        assert!(
            rt.find(&format!("detail-video-{id}")).is_some(),
            "the front video is unaffected"
        );
        let _ = &mut rt;
    }
}
