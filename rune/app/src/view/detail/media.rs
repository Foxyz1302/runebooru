//! Detail media slot: the current image/video, its loading card, preview and neighbours.

use leafbooru_core::Post;
use leafbooru_core::models::PostId;
use rune::tok::{self, type_};
use rune::{El, Icon, Image, SurfaceFit, Tx, col, el, icon, row, text};

use crate::detail::zoom::{Rect, Size};
use crate::model::DownloadProgress;
use crate::state::{Page, Shell, VideoState};

static LOADER_RING: Icon = Icon {
    name: "detail-loader-ring",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="6" stroke="currentColor" stroke-width="2" fill="none"/>"#,
};

static LOADER_ARC: Icon = Icon {
    name: "detail-loader-arc",
    view: 16.0,
    body: r#"<path d="M8 2A6 6 0 0 1 13.258 10.89" stroke="currentColor" stroke-width="2" stroke-linecap="round" fill="none"/>"#,
};

fn loading_spinner(color: rune::Color) -> El {
    el().key("detail-loading-spinner")
        .size(16.0, 16.0)
        .child(
            icon(&LOADER_RING, 16.0)
                .key("spinner-ring")
                .absolute(0.0, 0.0)
                .color(color)
                .opacity(0.2),
        )
        .child(
            icon(&LOADER_ARC, 16.0)
                .key("spinner-arc")
                .absolute(0.0, 0.0)
                .color(color)
                .looping(rune::LoopSpec::rotation(1.0).fps(24.0)),
        )
}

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
    if let Some((id, image)) = &shell.detail.full_image
        && *id == post.id
        && image.is_ready()
    {
        return false;
    }
    !shell
        .detail
        .images
        .get(&post.id)
        .is_some_and(|image| image.is_ready())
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
    let band = shell.grid.band.get();
    let tiles = shell.grid.tiles.borrow();
    let last = band.last.min(tiles.len());
    let first = band.first.min(last);
    let images = shell.grid.images.borrow();
    tiles[first..last].iter().any(|tile| {
        tile.animated
            && images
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

fn detail_image_el(shell: &Shell, post_id: PostId, bounds: Rect, image: &Image) -> El {
    el().key(format!("detail-image-{post_id}"))
        .absolute(bounds.x, bounds.y)
        .size(bounds.width, bounds.height)
        .enter_in_instant()
        .transition(media_enter_transition(shell))
        .pixels_fit(image.pixels(), SurfaceFit::Fill)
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
    if let Some(Err(error)) = shell.detail.paths.get(&post.id) {
        return col()
            .size(420.0, 160.0)
            .center()
            .gap(8.0)
            .child(text("media failed").font(type_::TITLE).color(theme.text))
            .child(
                text(error.clone())
                    .font(type_::BODY)
                    .color(theme.text_secondary),
            );
    }
    if post.is_video() {
        if let Some((id, session)) = &shell.detail.video
            && *id == post.id
        {
            if let Some(surface) = session.surface() {
                // Until the first frame lands, fall through to the loading
                // slot (poster preview + status) instead of a blank quad.
                if session.has_frame() {
                    let bounds = shell.detail.zoom.image_bounds();
                    return el()
                        .key(format!("detail-video-{}", post.id))
                        .absolute(bounds.x, bounds.y)
                        .size(bounds.width, bounds.height)
                        .enter_in_instant()
                        .transition(media_enter_transition(shell))
                        .native_surface(surface, SurfaceFit::Fill);
                }
            } else if session.size().0 > 0 {
                let bounds = shell.detail.zoom.image_bounds();
                return el()
                    .key(format!("detail-video-{}", post.id))
                    .absolute(bounds.x, bounds.y)
                    .size(bounds.width, bounds.height)
                    .enter_in_instant()
                    .transition(media_enter_transition(shell))
                    .pixels_fit(session.pixels(), SurfaceFit::Fill);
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
        && image.is_ready()
    {
        return detail_image_el(shell, post.id, bounds, image);
    }
    if let Some(image) = shell.detail.images.get(&post.id)
        && image.is_ready()
    {
        return detail_image_el(shell, post.id, bounds, image);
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
pub(crate) fn detail_ambient(shell: &Shell) -> Option<El> {
    let pixels = shell.detail.ambient.pixels()?;
    // The backdrop fades as the media slides out on a swipe-dismiss, so the
    // exit reads as the whole page leaving rather than media over a fixed bg.
    let dismiss_progress =
        (shell.detail.dismiss.offset().abs() / shell.detail.height.max(1.0)).clamp(0.0, 1.0);
    Some(
        el().key("detail-ambient")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .a11y_hidden()
            .opacity(1.0 - 0.75 * dismiss_progress)
            .transition(rune::Transition::none())
            .image_filter(rune::ImageFilter::Linear)
            .pixels_fit(pixels, SurfaceFit::Fill),
    )
}

/// Grid thumbnail reused as the loading/neighbour preview. Keep the (possibly
/// pending) handle in the element: dropping it cancels the cache request, and
/// using the grid's size/scale key reuses the already-decoded thumbnail.
pub(crate) fn detail_preview(shell: &Shell, post: &Post) -> Option<Image> {
    let index = shell.tile_index_of(post.id)?;
    let path = shell.grid.tiles.borrow().get(index)?.thumb_path.clone()?;
    let cache = shell.grid.cache.clone()?;
    Some(cache.file_scaled(path, shell.grid.spec.tile_width, shell.ui.scale.get()))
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
    if let Some(preview) = detail_preview(shell, post) {
        view = view.child(
            el().absolute(bounds.x, bounds.y)
                .size(bounds.width, bounds.height)
                .transition(rune::Transition::none())
                .pixels_fit(preview.pixels(), SurfaceFit::Fill),
        );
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
    // large image replaces the spinner with a tap-to-load chip.
    let chip_text = if gated {
        match post.file_size {
            Some(size) => format!(
                "large · {} — tap to load",
                crate::util::format::format_bytes(size)
            ),
            None => "large image — tap to load".to_owned(),
        }
    } else {
        match (fraction, progress) {
            (Some(fraction), Some(progress)) => format!(
                "{} · {:.0}%",
                crate::util::format::format_bytes(progress.done),
                fraction * 100.0
            ),
            _ => label.to_owned(),
        }
    };
    let mut chip = row()
        .gap(8.0)
        .items_center()
        .px(10.0)
        .py(6.0)
        .radius(8.0)
        .fill(theme.card.alpha(0.88));
    if gated {
        let post_id = post.id;
        chip = chip
            .key("detail-large-load")
            .role("button")
            .label("Load large image")
            .on_press(move |s: &mut Shell, tx: &mut Tx| {
                s.approve_large_image(post_id);
                s.ensure_detail_media();
                tx.request_poll();
            });
    }
    if show_loader {
        chip = chip.child(loading_spinner(theme.text_secondary));
    }
    chip = chip.child(
        text(chip_text)
            .font(type_::LABEL)
            .color(theme.text_secondary),
    );
    view = view.child(
        chip.absolute(bounds.x + 12.0, bounds.y + bounds.height - 44.0),
    );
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
        // both handles alive so the view reuses these decodes.
        let ambient = cache.file_scaled(&path, AMBIENT_SIZE as f32 / scale, scale);
        ambient.wait().expect("ambient source decodes");
        let preview = cache.file_scaled(&path, shell.grid.spec.tile_width, scale);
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
        shell.grid.band.set(crate::grid::layout::Band { first: 0, last: 1 });
        let gif = animated_gif(&shell);
        shell
            .grid
            .images
            .borrow_mut()
            .insert(post.id, gif);
        assert!(animated_image_visible(&shell), "an animated thumb in the band pumps");
        shell.grid.band.set(crate::grid::layout::Band { first: 1, last: 2 });
        assert!(!animated_image_visible(&shell), "scrolled out of the band");
    }
}
