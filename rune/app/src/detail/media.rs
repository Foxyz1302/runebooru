//! Detail media policy: decode tiers, bounded active-set retention and video sources.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};

use leafbooru_core::models::{MediaLocation, Post, PostId};
use rune::{Image, ImageCache};

use super::video::VideoSource;

/// Longest side of a decoded detail image, in points.
pub const DETAIL_IMAGE_PX: f32 = 1600.0;
/// Decoded detail images kept around the current post.
pub const DETAIL_IMAGE_LIMIT: usize = 3;
/// Decoded RGBA allowed across the detail image map (mip 0 only).
pub const DETAIL_IMAGE_BYTES: usize = 256 * 1024 * 1024;
/// Known paths retained for revisits; the current ±2 are never evicted.
pub const DETAIL_PATH_LIMIT: usize = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DetailTier {
    /// Downscaled to [`DETAIL_IMAGE_PX`]; frame 0 only for animations.
    Display,
    /// Native pixels, animation kept.
    Native,
}

/// Animated media needs native pixels for motion on every platform:
/// `file_scaled` decodes only the first frame, so Android GIFs froze. A
/// static post upgrades to native only while zoomed, and never on
/// Android (the downscaled decode is the perf/memory choice for stills).
pub fn detail_tier(animated: bool, zoomed: bool) -> DetailTier {
    if animated || (zoomed && !cfg!(target_os = "android")) {
        DetailTier::Native
    } else {
        DetailTier::Display
    }
}

pub fn detail_image(
    cache: &ImageCache,
    path: &Path,
    scale: f32,
    animated: bool,
    tier: DetailTier,
) -> Image {
    debug_assert!(
        !animated || tier == DetailTier::Native,
        "animated media must use the native tier to keep motion"
    );
    match tier {
        DetailTier::Display => cache.file_scaled(path, DETAIL_IMAGE_PX, scale),
        DetailTier::Native => cache.file(path, DETAIL_IMAGE_PX, scale),
    }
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
        assert_eq!(detail_tier(false, false), DetailTier::Display);
        assert_eq!(
            detail_tier(true, false),
            DetailTier::Native,
            "animated media keeps motion on every platform"
        );
        if cfg!(target_os = "android") {
            assert_eq!(detail_tier(false, true), DetailTier::Display);
            assert_eq!(detail_tier(true, true), DetailTier::Native);
        } else {
            assert_eq!(detail_tier(false, true), DetailTier::Native);
            assert_eq!(detail_tier(true, false), DetailTier::Native);
        }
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
}
