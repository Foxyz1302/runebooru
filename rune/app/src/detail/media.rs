//! Detail media policy: decode tiers, bounded active-set retention and video sources.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};

use leafbooru_core::models::{MediaLocation, Post, PostId};
use rune::{Image, ImageCache, ImageLimits};

use super::video::VideoSource;

/// Longest side of a decoded detail image, in points.
pub const DETAIL_IMAGE_PX: f32 = 1600.0;
/// Longest side, in device pixels, of the Large tier's scaled decode: the
/// most Rune's *output* limits allow (`MAX_SIDE`, below). Used for zoomed
/// stills (and oversized animations) whose native size exceeds those
/// output caps, where a Native decode is guaranteed to fail.
pub const DETAIL_LARGE_PX: u32 = 8192;
/// Source budget for every *scaled* still decode (Display, Large, grid
/// preview, ambient detail file), in pixels / total pixels / intermediate
/// allocation bytes. Raising the side alone (the previous fix) still
/// rejected real posts three ways through Rune's `image` crate path,
/// whose error is the screenshot's "Image size exceeds limit":
/// `with_max_side`/`max_pixels`/`max_alloc` are hard-clamped to Rune's
/// global output ceiling in `rune-image` (`MAX_SIDE` 8192,
/// `MAX_PIXELS` 8192² = 67,108,864, `MAX_ALLOC` 256 MiB in
/// `crates/rune-image/src/lib.rs` + `limits.rs`), and a scaled load
/// inherits those output caps as its source caps unless each source
/// bound is raised separately. So side, pixels *and* alloc all move:
/// 65536 px a side (any plausible panorama/scan; a streamed PNG row at
/// that width is 256 KiB), 268,435,456 total source pixels (256 MP),
/// 1 GiB intermediate allocation. The output stays capped by the scaled
/// target (1600 pt Display, 8192 px Large), and the streaming PNG /
/// DCT-scaled JPEG paths never allocate the full source — the alloc cap
/// only binds non-streaming formats (interlaced/indexed PNG, WebP,
/// AVIF, BMP), whose full decode is therefore bounded at 256 MP /
/// 1 GiB RGBA. That is the documented total-pixel cap for stills.
pub const DETAIL_SOURCE_SIDE_PX: u32 = 65_536;
pub const DETAIL_SOURCE_PIXELS: u64 = 268_435_456;
pub const DETAIL_SOURCE_ALLOC: u64 = 1_073_741_824;
/// Rune's global *output* ceilings (`MAX_SIDE` / `MAX_PIXELS` in
/// `rune-image`), restated because they are `pub(crate)` upstream. A
/// Native decode can never exceed them, whatever limits are passed.
pub const RUNE_OUTPUT_MAX_SIDE: u32 = 8192;
pub const RUNE_OUTPUT_MAX_PIXELS: u64 = 67_108_864;

/// The shared scaled-source budget for still loads. See
/// [`DETAIL_SOURCE_SIDE_PX`].
pub fn detail_source_limits() -> ImageLimits {
    ImageLimits::new()
        .with_max_source_side(DETAIL_SOURCE_SIDE_PX)
        .with_max_source_pixels(DETAIL_SOURCE_PIXELS)
        .with_max_source_alloc(DETAIL_SOURCE_ALLOC)
}

/// Whether a native decode of a `width`×`height` raster can fit Rune's
/// output ceilings. False means `ImageCache::file` settles with
/// "Image size exceeds limit" (the `image` crate's dimension error,
/// surfaced before Rune's own budget check) — deterministically, on
/// every retry.
pub fn native_output_fits(width: u32, height: u32) -> bool {
    width > 0
        && height > 0
        && width <= RUNE_OUTPUT_MAX_SIDE
        && height <= RUNE_OUTPUT_MAX_SIDE
        && (width as u64) * (height as u64) <= RUNE_OUTPUT_MAX_PIXELS
}
/// Decoded detail images kept around the current post.
pub const DETAIL_IMAGE_LIMIT: usize = 3;
/// Decoded RGBA allowed across the detail image map (mip 0 only).
pub const DETAIL_IMAGE_BYTES: usize = 256 * 1024 * 1024;
/// Known paths retained for revisits; the current ±2 are never evicted.
pub const DETAIL_PATH_LIMIT: usize = 32;
/// Decoded-animation budget for the detail Native tier, in bytes: animations
/// whose eager frames fit stay fully decoded (zero playback CPU); larger
/// ones stream through Rune's `rune-anim` worker instead of freezing on
/// frame 0 past Rune's eager cap.
pub const DETAIL_ANIMATED_STREAM_BYTES: u64 = 64 * 1024 * 1024;
/// Same budget for grid-band thumbnails, at thumbnail scale: a handful of
/// animated tiles may animate in the mounted band without each pinning a
/// full eager frame set in the atlas.
pub const GRID_ANIMATED_STREAM_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DetailTier {
    /// Downscaled to [`DETAIL_IMAGE_PX`]; frame 0 only for animations.
    Display,
    /// Scaled to [`DETAIL_LARGE_PX`] device pixels under the raised
    /// source budget; frame 0 only. For sources too large for a Native
    /// decode's output caps: the largest decode Rune will actually
    /// deliver for them (up to 8192 px a side), instead of a guaranteed
    /// "Image size exceeds limit" failure. Zoom past the delivered
    /// resolution upscales honestly.
    Large,
    /// Native pixels, animation kept.
    Native,
}

/// Animated media needs native pixels for motion on every platform:
/// `file_scaled` decodes only the first frame, so Android GIFs froze. A
/// static post upgrades to native only while zoomed, and never on
/// Android (the downscaled decode is the perf/memory choice for stills).
/// `native` is the post's reported file size when known: a source whose
/// native decode cannot fit Rune's output caps ([`native_output_fits`])
/// takes the Large tier instead of a Native decode that deterministically
/// fails — for animations that trades motion for a first frame, which is
/// what the old error→fallback swap ended up showing anyway, without the
/// failure flash. Unknown dims keep the previous behaviour (Native, with
/// the scaled fallback in `ensure_detail_media` as the safety net).
pub fn detail_tier(animated: bool, zoomed: bool, native: Option<(u32, u32)>) -> DetailTier {
    if animated || (zoomed && !cfg!(target_os = "android")) {
        match native {
            Some((width, height)) if !native_output_fits(width, height) => DetailTier::Large,
            _ => DetailTier::Native,
        }
    } else {
        DetailTier::Display
    }
}

/// The longest edge, in pixels, the tier stack will actually deliver for
/// a still whose file long edge is `native_max` — the resolution the
/// zoom ceiling is derived from (see `detail::zoom`). Desktop stills
/// upgrade on zoom (Native up to Rune's output cap, Large beyond it),
/// so they deliver up to 8192 px; Android stills never upgrade, so they
/// deliver the Display target (`DETAIL_IMAGE_PX` at the window scale);
/// animated media delivers Native/Large on every platform. Never more
/// than the file itself.
pub fn delivered_max_px(native_max: f32, animated: bool, scale: f32) -> f32 {
    if !native_max.is_finite() || native_max <= 0.0 {
        return 0.0;
    }
    let scale = if scale.is_finite() && scale > 0.0 {
        scale.max(0.1)
    } else {
        1.0
    };
    let cap = if animated || !cfg!(target_os = "android") {
        DETAIL_LARGE_PX as f32
    } else {
        DETAIL_IMAGE_PX * scale
    };
    native_max.min(cap)
}

pub fn detail_image(
    cache: &ImageCache,
    path: &Path,
    scale: f32,
    animated: bool,
    tier: DetailTier,
) -> Image {
    debug_assert!(
        !animated || tier != DetailTier::Display,
        "animated media must not use the first-frame Display tier to keep motion"
    );
    match tier {
        DetailTier::Display => {
            cache.file_scaled_with_limits(path, DETAIL_IMAGE_PX, scale, detail_source_limits())
        }
        DetailTier::Large => {
            let scale = if scale.is_finite() && scale > 0.0 {
                scale
            } else {
                1.0
            };
            cache.file_scaled_with_limits(
                path,
                DETAIL_LARGE_PX as f32 / scale,
                scale,
                detail_source_limits(),
            )
        }
        // Stills keep the plain native load. An animated post asks Rune to
        // stream past the eager budget so a large GIF/WebP/APNG keeps
        // moving instead of settling as a frame-0 still (on top of the
        // raised source budget, so oversized animated sources decode too).
        DetailTier::Native if animated => cache.file_with_limits(
            path,
            DETAIL_IMAGE_PX,
            scale,
            detail_source_limits().with_stream_animations_over(DETAIL_ANIMATED_STREAM_BYTES),
        ),
        DetailTier::Native => cache.file(path, DETAIL_IMAGE_PX, scale),
    }
}

/// A scaled first-frame decode of `path` under the Display tier's source
/// budget: the fallback when a native decode fails (a >8192 px animated or
/// zoomed source cannot decode at native size within Rune's output limits,
/// but still downscales fine).
pub fn detail_scaled_fallback(cache: &ImageCache, path: &Path, scale: f32) -> Image {
    cache.file_scaled_with_limits(path, DETAIL_IMAGE_PX, scale, detail_source_limits())
}

/// True once `image` decoded successfully. Rune reports `is_ready` for a
/// decode *error* too (the slot settled), so error must be ruled out —
/// and a failed image has no pixels to paint.
pub fn image_decoded_ok(image: &Image) -> bool {
    image.is_ready() && image.error().is_none()
}

/// Decoded RGBA bytes of an image's mip 0; 0 while pending or failed.
pub fn decoded_image_bytes(image: &Image) -> usize {
    image
        .size()
        .map(|[width, height]| {
            (width as usize)
                .saturating_mul(height as usize)
                .saturating_mul(4)
        })
        .unwrap_or(0)
}

fn normalize_order(order: &mut VecDeque<PostId>, ids: impl IntoIterator<Item = PostId>) {
    let mut ids: Vec<PostId> = ids.into_iter().collect();
    ids.sort_unstable();
    order.retain(|id| ids.contains(id));
    for id in ids {
        if !order.contains(&id) {
            order.push_back(id);
        }
    }
}

/// Drop decoded images outside `active`, then evict from the oldest end of
/// `order` until the count and decoded-byte caps hold. `current` is never
/// evicted; a pending image counts as 0 bytes but still occupies a slot.
/// Animated decodes are current-only: they keep playing frames and must not
/// linger on a neighbour after the pager moves.
pub fn retain_detail_images(
    images: &mut HashMap<PostId, Image>,
    order: &mut VecDeque<PostId>,
    active: &[PostId],
    current: PostId,
    limit: usize,
    byte_limit: usize,
) {
    images.retain(|id, image| {
        let near = *id == current || active.contains(id);
        near && (*id == current || !image.is_animated())
    });
    normalize_order(order, images.keys().copied());
    let mut bytes: usize = images.values().map(decoded_image_bytes).sum();
    while images.len() > limit || bytes > byte_limit {
        let Some(position) = order
            .iter()
            .position(|id| *id != current && images.contains_key(id))
        else {
            break;
        };
        let Some(victim) = order.remove(position) else {
            break;
        };
        if let Some(image) = images.remove(&victim) {
            bytes = bytes.saturating_sub(decoded_image_bytes(&image));
        }
    }
}

/// Cap the path map at `limit`, evicting the oldest entries first. Ids in
/// `keep` (the current pager neighbourhood) are never evicted.
pub fn retain_detail_paths(
    paths: &mut HashMap<PostId, Result<PathBuf, String>>,
    order: &mut VecDeque<PostId>,
    keep: &[PostId],
    limit: usize,
) {
    normalize_order(order, paths.keys().copied());
    while paths.len() > limit {
        let Some(position) = order
            .iter()
            .position(|id| !keep.contains(id) && paths.contains_key(id))
        else {
            break;
        };
        let Some(victim) = order.remove(position) else {
            break;
        };
        paths.remove(&victim);
    }
}

/// A downloaded video always plays from disk; a source location falls back to
/// streaming. `None` means the post is not a video or has no playable source
/// yet, so it must go through the download request instead.
pub fn video_source_for(
    post: &Post,
    video_paths: &HashMap<PostId, PathBuf>,
    location: Option<MediaLocation>,
) -> Option<VideoSource> {
    if !post.is_video() {
        return None;
    }
    if let Some(path) = video_paths.get(&post.id) {
        return Some(VideoSource::Path(path.clone()));
    }
    location.map(|location| VideoSource::Stream {
        url: location.url,
        headers: location.headers,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use leafbooru_core::BooruSource;
    use leafbooru_core::fixtures::FixtureSource;
    use leafbooru_core::models::SearchQuery;

    use super::*;

    fn fixture_posts(count: u32) -> Vec<Post> {
        FixtureSource::new(count)
            .search(&SearchQuery::new("").with_limit(count))
            .expect("fixture page")
            .posts
    }

    fn decoded(cache: &ImageCache, width: u32, height: u32) -> Image {
        let image = cache.rgba(width, height, vec![128; (width * height * 4) as usize]);
        image.wait().expect("rgba decode");
        image
    }

    #[test]
    fn detail_images_are_bounded() {
        let cache = ImageCache::new(Arc::new(|| {}));
        let mut images = HashMap::new();
        let mut order = VecDeque::new();
        for id in 0..30u64 {
            images.insert(id, decoded(&cache, 8, 6));
            order.push_back(id);
        }

        let active = [4, 5, 6];
        retain_detail_images(
            &mut images,
            &mut order,
            &active,
            5,
            DETAIL_IMAGE_LIMIT,
            DETAIL_IMAGE_BYTES,
        );

        assert!(images.len() <= DETAIL_IMAGE_LIMIT, "{:?}", images.keys());
        assert!(images.contains_key(&5), "the current post is never evicted");
        assert!(images.keys().all(|id| active.contains(id)));
        assert_eq!(order.len(), images.len());

        // The byte cap can evict below the count cap but never the current post.
        let mut images: HashMap<PostId, Image> = active
            .iter()
            .map(|id| (*id, decoded(&cache, 8, 6)))
            .collect();
        let mut order: VecDeque<PostId> = active.iter().copied().collect();
        retain_detail_images(&mut images, &mut order, &active, 5, 3, 8 * 6 * 4);
        assert_eq!(images.len(), 1);
        assert!(images.contains_key(&5));
    }

    #[test]
    fn detail_paths_are_capped() {
        let mut paths = HashMap::new();
        let mut order = VecDeque::new();
        for id in 0..40u64 {
            paths.insert(id, Ok(PathBuf::from(format!("/cache/{id}.jpg"))));
            order.push_back(id);
        }
        let keep = [18, 19, 20, 21, 22];
        retain_detail_paths(&mut paths, &mut order, &keep, DETAIL_PATH_LIMIT);

        assert_eq!(paths.len(), DETAIL_PATH_LIMIT);
        assert!(keep.iter().all(|id| paths.contains_key(id)));
        assert_eq!(order.len(), paths.len());
        assert!(!paths.contains_key(&0), "the oldest path is evicted");
    }

    #[test]
    fn native_tier_only_when_zoomed() {
        assert_eq!(detail_tier(false, false, None), DetailTier::Display);
        assert_eq!(
            detail_tier(true, false, None),
            DetailTier::Native,
            "animated media keeps motion on every platform"
        );
        if cfg!(target_os = "android") {
            assert_eq!(detail_tier(false, true, None), DetailTier::Display);
            assert_eq!(detail_tier(true, true, None), DetailTier::Native);
        } else {
            assert_eq!(detail_tier(false, true, None), DetailTier::Native);
            assert_eq!(detail_tier(true, false, None), DetailTier::Native);
        }
    }

    #[test]
    fn oversized_native_takes_the_large_tier_not_a_guaranteed_failure() {
        // 10000x2813 (the owner's panorama): side over Rune's 8192 output
        // cap, so Native can only settle "Image size exceeds limit".
        assert!(!native_output_fits(10_000, 2813));
        assert_eq!(
            detail_tier(false, true, Some((10_000, 2813))),
            if cfg!(target_os = "android") {
                DetailTier::Display
            } else {
                DetailTier::Large
            }
        );
        assert_eq!(
            detail_tier(true, false, Some((10_000, 2813))),
            DetailTier::Large,
            "an oversized animation gets a first frame instead of an error loop"
        );
        // Within the output caps the tier choice is unchanged.
        assert!(native_output_fits(8192, 8192));
        assert!(native_output_fits(3840, 2160));
        assert_eq!(
            detail_tier(true, false, Some((3840, 2160))),
            DetailTier::Native
        );
        // Over the pixel cap on a legal side, and zero dims, never fit.
        assert!(!native_output_fits(8000, 9000));
        assert!(!native_output_fits(0, 100));
        assert!(!native_output_fits(100, 0));
    }

    #[test]
    fn scaled_source_limits_raise_all_three_bounds() {
        // The previous fix raised only the source side; pixels and alloc
        // still inherited the output caps (67,108,864 px / 256 MiB), so
        // sources over either kept failing. All three must be raised.
        let limits = detail_source_limits();
        assert_eq!(limits.max_source_side(), DETAIL_SOURCE_SIDE_PX);
        assert_eq!(limits.max_source_pixels(), DETAIL_SOURCE_PIXELS);
        assert_eq!(limits.max_source_alloc(), DETAIL_SOURCE_ALLOC);
        assert!(DETAIL_SOURCE_SIDE_PX > RUNE_OUTPUT_MAX_SIDE);
        assert!(DETAIL_SOURCE_PIXELS > RUNE_OUTPUT_MAX_PIXELS);
        assert_eq!(
            DETAIL_SOURCE_PIXELS * 4,
            DETAIL_SOURCE_ALLOC,
            "the pixel cap and the alloc cap describe the same RGBA bound"
        );
        // Output limits stay at Rune's defaults: the scaled target caps
        // the delivered size, never the source budget.
        assert_eq!(limits.max_side(), RUNE_OUTPUT_MAX_SIDE);
        assert_eq!(limits.max_pixels(), RUNE_OUTPUT_MAX_PIXELS);
    }

    #[test]
    fn delivered_max_px_matches_the_tier_caps() {
        // Small file: delivers itself on every platform/tier.
        assert_eq!(delivered_max_px(640.0, false, 1.0), 640.0);
        assert_eq!(delivered_max_px(640.0, true, 1.0), 640.0);
        if cfg!(target_os = "android") {
            assert_eq!(delivered_max_px(10_000.0, false, 2.0), 3200.0);
            assert_eq!(delivered_max_px(10_000.0, true, 2.0), 8192.0);
        } else {
            assert_eq!(delivered_max_px(10_000.0, false, 1.0), 8192.0);
            assert_eq!(delivered_max_px(10_000.0, false, 2.0), 8192.0);
        }
        assert_eq!(delivered_max_px(0.0, false, 1.0), 0.0);
        assert_eq!(delivered_max_px(f32::NAN, false, 1.0), 0.0);
    }

    #[test]
    fn video_path_wins_and_never_decodes_as_image() {
        let posts = fixture_posts(30);
        let video = posts
            .iter()
            .find(|post| post.is_video())
            .expect("fixture video");
        let still = posts
            .iter()
            .find(|post| !post.is_video())
            .expect("fixture still");
        let location = MediaLocation {
            url: "https://example.invalid/clip.mp4".to_owned(),
            headers: vec![("Referer".to_owned(), "https://example.invalid/".to_owned())],
        };
        let mut video_paths = HashMap::new();
        video_paths.insert(video.id, PathBuf::from("/cache/clip.mp4"));

        match video_source_for(video, &video_paths, Some(location.clone())) {
            Some(VideoSource::Path(path)) => assert_eq!(path, PathBuf::from("/cache/clip.mp4")),
            other => panic!("a downloaded path must win: {other:?}"),
        }
        match video_source_for(video, &HashMap::new(), Some(location.clone())) {
            Some(VideoSource::Stream { url, headers }) => {
                assert_eq!(url, location.url);
                assert_eq!(headers, location.headers);
            }
            other => panic!("a location streams: {other:?}"),
        }
        assert!(video_source_for(video, &HashMap::new(), None).is_none());

        // A still never opens a video, even with a stray downloaded path.
        video_paths.insert(still.id, PathBuf::from("/cache/stray.jpg"));
        assert!(video_source_for(still, &video_paths, Some(location)).is_none());
    }

    /// Stream-encode a solid RGB PNG row by row: huge dimensions, tiny
    /// file, no full-frame buffer in the test itself.
    fn write_solid_png(path: &Path, width: u32, height: u32) {
        use std::io::Write as _;
        let file = std::fs::File::create(path).expect("fixture PNG writes");
        let mut encoder = png::Encoder::new(file, width, height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        encoder.set_filter(png::Filter::NoFilter);
        let mut writer = encoder.write_header().expect("PNG header writes");
        let mut stream = writer.stream_writer().expect("PNG stream");
        let row = [90u8, 120, 60].repeat(width as usize);
        for _ in 0..height {
            stream.write_all(&row).expect("PNG row writes");
        }
        stream.finish().expect("PNG finish");
    }

    fn fixture_path(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!("leafbooru-detail-{tag}-{}.png", std::process::id()))
    }

    /// 16x12 fixtures generated with PIL: 3 frames (red/green/blue, 100 ms
    /// each). WebP/APNG support is Rune-side (`rune-image`'s animated
    /// decode over the `image` crate's `webp`/APNG frame iterators); these
    /// tests pin which app tiers actually reach it.
    const ANIMATED_WEBP_HEX: &str = "524946461801000057454250565038580a000000020000000f00000b0000414e494d06000000000000000000414e4d464a0000000000000000000f00000b00006400000256503820320000003001009d012a10000c0001402625a000037000fef2eb7ffff9b03ff6f3ff047a01ffffd2e0fffe9707fff4b83ff4a4000000414e4d464c0000000000000000000f00000b00006400000056503820340000003401009d012a10000c0000002625a000037000fee9221ffff79f3fffb9f3fffb9f3fe8cfffff29fbfff238ffff238ffe50200000414e4d46460000000000000000000f00000b000064000000565038202e0000003401009d012a10000c0000002625a000037000fefb55e3ffff4b83fffa5c1fffd2e0ffd2e0fffad5e557acaba000";
    const ANIMATED_APNG_HEX: &str = "89504e470d0a1a0a0000000d49484452000000100000000c08060000006be73d81000000086163544c0000000300000000ceedbac00000001a6663544c00000000000000100000000c00000000000000000001000a000062d1f98e0000002249444154789c63fccfc0f09f8102c04489e651032080898142c0346a0003c561000034e3021654ade42b0000001a6663544c00000001000000100000000c00000000000000000001000a0000f9a2135a000000266664415400000002789c6364f8cff09f8102c04489e651032080898142c0346a0003c561000033e40216ed146b5a0000001a6663544c00000003000000100000000c00000000000000000001000a00001434c0b3000000266664415400000004789c636460f8ff9f8102c04489e651032080898142c0346a0003c561000032e502164a4c51a20000000049454e44ae426082";
    const STILL_WEBP_HEX: &str = "524946463c000000574542505650382030000000d001009d012a10000c0001402625a00274ba01f80003b000fef2eb7ffcd815cd73eff7ffd2e0fd2e0fd2e0ffd2900000";

    fn hex_bytes(hex: &str) -> Vec<u8> {
        (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).expect("hex fixture"))
            .collect()
    }

    fn temp_anim_file(name: &str, bytes: &[u8]) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "leafbooru-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::write(&path, bytes).expect("animated fixture writes");
        path
    }

    #[test]
    fn animated_webp_and_apng_decode_animated_only_on_motion_capable_tiers() {
        let cache = ImageCache::new(Arc::new(|| {}));
        for (name, hex) in [
            ("animated-webp", ANIMATED_WEBP_HEX),
            ("animated-apng", ANIMATED_APNG_HEX),
        ] {
            let path = temp_anim_file(&format!("leafbooru-{name}"), &hex_bytes(hex));

            // The detail Native tier (the animated branch of `detail_tier`)
            // keeps the motion for both formats at the pin.
            let native = detail_image(&cache, &path, 1.0, true, DetailTier::Native);
            native.wait().expect("native decode");
            assert!(image_decoded_ok(&native), "{name} native decodes");
            assert!(native.is_animated(), "{name} native tier animates");

            // Plain scaled loads are frame-0 by Rune's design — this is the
            // tier the grid must not use for animated tiles.
            let scaled = cache.file_scaled(&path, DETAIL_IMAGE_PX, 1.0);
            scaled.wait().expect("scaled decode");
            assert!(!scaled.is_animated(), "{name} plain scaled is frame 0");

            // The grid band's streamed scaled load animates instead.
            let streamed = cache.file_scaled_with_limits(
                &path,
                160.0,
                1.0,
                ImageLimits::new().with_stream_animations_over(GRID_ANIMATED_STREAM_BYTES),
            );
            streamed.wait().expect("streamed scaled decode");
            assert!(streamed.is_animated(), "{name} grid streamed tier animates");

            let _ = std::fs::remove_file(&path);
        }
    }

    #[test]
    fn still_webp_is_never_animated_on_any_tier() {
        let cache = ImageCache::new(Arc::new(|| {}));
        let path = temp_anim_file("leafbooru-still-webp", &hex_bytes(STILL_WEBP_HEX));
        for animated in [true, false] {
            let image = detail_image(&cache, &path, 1.0, animated, DetailTier::Native);
            image.wait().expect("still webp decodes");
            assert!(image_decoded_ok(&image));
            assert!(!image.is_animated(), "a still WebP has no motion to keep");
        }
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn display_tier_decodes_sources_wider_than_the_default_scaled_side_cap() {
        // A 9000 px-wide strip: over Rune's 8192 px default source side for
        // scaled loads, far under the Display tier's raised source budget.
        let path = fixture_path("wide-strip");
        write_solid_png(&path, 9000, 16);
        let cache = ImageCache::new(Arc::new(|| {}));

        let plain = cache.file_scaled(&path, DETAIL_IMAGE_PX, 1.0);
        assert!(
            plain.wait().is_err(),
            "the default scaled limits reject a >8192 px source side"
        );
        assert!(plain.is_ready(), "a decode error still settles the handle");
        assert!(!image_decoded_ok(&plain), "settled-error is not decoded-ok");

        let display = detail_image(&cache, &path, 1.0, false, DetailTier::Display);
        let size = display
            .wait()
            .expect("the Display tier downscales the strip");
        assert!(image_decoded_ok(&display));
        assert!(
            size[0] <= DETAIL_IMAGE_PX as u32 && size[1] <= 16,
            "the output stays capped by the scaled target: {size:?}"
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn huge_strips_decode_through_display_fallback_and_large() {
        // The owner's failure class, both orientations: 12000x64 was the
        // requested synthetic case; 20000 a side is past even the old
        // raised 16384 side budget, and past the 8192 Native cap.
        let cache = ImageCache::new(Arc::new(|| {}));
        for (tag, width, height) in [
            ("strip-12000x64", 12_000, 64),
            ("strip-20000x64", 20_000, 64),
            ("strip-64x20000", 64, 20_000),
        ] {
            let path = fixture_path(tag);
            write_solid_png(&path, width, height);

            for (label, image, cap) in [
                (
                    "display",
                    detail_image(&cache, &path, 1.0, false, DetailTier::Display),
                    DETAIL_IMAGE_PX as u32,
                ),
                (
                    "fallback",
                    detail_scaled_fallback(&cache, &path, 1.0),
                    DETAIL_IMAGE_PX as u32,
                ),
                (
                    "large",
                    detail_image(&cache, &path, 1.0, false, DetailTier::Large),
                    DETAIL_LARGE_PX,
                ),
            ] {
                let size = image
                    .wait()
                    .unwrap_or_else(|e| panic!("{label} decodes {width}x{height}: {e}"));
                assert!(image_decoded_ok(&image), "{label} ok for {width}x{height}");
                assert!(
                    size[0].max(size[1]) <= cap,
                    "{label} output long edge {} stays within {cap} for {width}x{height}",
                    size[0].max(size[1])
                );
                assert!(
                    size[0] >= 1 && size[1] >= 1,
                    "{label} keeps both dimensions for {width}x{height}: {size:?}"
                );
            }
            let _ = std::fs::remove_file(&path);
        }
    }

    #[test]
    fn display_decodes_over_the_default_source_pixel_cap() {
        // 9000x8000 = 72 MP: over Rune's default scaled source budget
        // (8192^2 px), under the raised one. Raising only the source
        // side (the previous state) rejected exactly this.
        let path = fixture_path("huge-pixels");
        write_solid_png(&path, 9000, 8000);
        let cache = ImageCache::new(Arc::new(|| {}));

        let plain = cache.file_scaled(&path, DETAIL_IMAGE_PX, 1.0);
        assert!(
            plain.wait().is_err(),
            "the default scaled limits reject a >67 MP source"
        );

        let display = detail_image(&cache, &path, 1.0, false, DetailTier::Display);
        let size = display
            .wait()
            .expect("the Display tier downscales the 72 MP source");
        assert!(image_decoded_ok(&display));
        assert_eq!(
            size[0], DETAIL_IMAGE_PX as u32,
            "long edge at the target: {size:?}"
        );
        assert!(
            size[1] <= 1423,
            "short edge scaled proportionally: {size:?}"
        );

        let fallback = detail_scaled_fallback(&cache, &path, 1.0);
        assert!(
            fallback.wait().is_ok(),
            "the failure-branch fallback decodes the 72 MP source too"
        );
        let _ = std::fs::remove_file(&path);
    }
}
