//! Tile metadata: post-derived display data, badges and the video/animated
//! classification the grid and the detail tier both use.

use std::path::PathBuf;

use leafbooru_core::models::{Post, PostId, Tag, TagKind, tile_tag_badges};

use super::layout::Rect;

/// New tiles start before their first placement; the first rect change makes
/// the revision 3, the suffix the pre-per-tile layout counter used. Headless
/// tree snapshots key on it, so this cannot start at 0 without a tree diff.
const TILE_REVISION_SEED: u64 = 2;

/// How a tile's thumbnail is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TileState {
    Loading,
    Ready,
    Failed,
    NoPreview,
}

/// Which tag group a tile badge belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BadgeKind {
    Artist,
    Copyright,
    Character,
    General,
    Meta,
}

/// One tag badge painted on a tile (Flutter shows up to three).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Badge {
    pub label: String,
    pub kind: BadgeKind,
}

/// One grid item: post-derived display data plus its placed rect and thumbnail
/// bookkeeping. Built by [`Tile::from_post`], placed by [`layout_tiles`].
#[derive(Clone, Debug, PartialEq)]
pub struct Tile {
    pub id: PostId,
    pub index: usize,
    pub rect: Rect,
    /// Bumped whenever [`layout_tiles`] changes `rect`; part of the remount key.
    pub revision: u64,
    /// width / height, with invalid values treated as 1.0.
    pub aspect: f32,
    pub post: Post,
    pub state: TileState,
    /// Known cache path; survives an eviction for a local re-attach.
    pub thumb_path: Option<PathBuf>,
    pub video: bool,
    pub animated: bool,
    pub duration_ms: Option<u64>,
    /// Upper-case extension for the file-type chip (e.g. `WEBP`).
    pub extension: Option<String>,
    pub score: i64,
    pub rating: Option<String>,
    pub pixel_size: Option<(u32, u32)>,
    pub file_size: Option<u64>,
    /// Tag badges painted bottom-left (AI / copyright / artist).
    pub badges: Vec<Badge>,
}

impl Tile {
    pub fn from_post(post: Post) -> Self {
        let state = if post.has_media_urls() {
            TileState::Loading
        } else {
            TileState::NoPreview
        };
        let pixel_size = (post.width > 0 && post.height > 0).then_some((post.width, post.height));
        let aspect = post_aspect(&post);
        let video = is_video_post(&post);
        let animated = is_animated_post(&post);
        let extension = upper_opt(post.extension.as_deref());
        let rating = upper_opt(post.rating.as_deref());
        let badges = badges_for_tags(&post.tags);
        Self {
            id: post.id,
            index: 0,
            rect: Rect::default(),
            revision: TILE_REVISION_SEED,
            aspect,
            state,
            thumb_path: None,
            video,
            animated,
            duration_ms: post.duration_ms,
            extension,
            score: post.score as i64,
            rating,
            pixel_size,
            file_size: post.file_size,
            badges,
            post,
        }
    }
}

/// Build tile items from a fresh post list, preserving nothing by itself.
pub fn tiles_from_posts(posts: impl IntoIterator<Item = Post>) -> Vec<Tile> {
    posts.into_iter().map(Tile::from_post).collect()
}

/// The core decides which badges exist; this only maps its tag groups to the
/// shell's paint kinds (colors stay in the app).
pub fn badges_for_tags(tags: &[Tag]) -> Vec<Badge> {
    tile_tag_badges(tags)
        .into_iter()
        .map(|badge| Badge {
            label: badge.label,
            kind: match badge.kind {
                TagKind::Artist => BadgeKind::Artist,
                TagKind::Copyright => BadgeKind::Copyright,
                TagKind::Character => BadgeKind::Character,
                TagKind::General => BadgeKind::General,
                TagKind::Meta => BadgeKind::Meta,
            },
        })
        .collect()
}

fn post_aspect(post: &Post) -> f32 {
    let aspect = if post.height == 0 {
        1.0
    } else {
        post.width as f32 / post.height as f32
    };
    sanitized_aspect(aspect)
}

fn is_video_post(post: &Post) -> bool {
    post.is_video()
        || post.extension.as_deref().is_some_and(is_video_extension)
        || any_url_extension(post, is_video_extension)
}

fn is_animated_post(post: &Post) -> bool {
    // Core classification: the reported extension or any media URL naming
    // gif/webp/apng/avif. It says "may animate" (a still WebP matches, an
    // APNG-as-`png` does not) — the detail tier additionally sniffs the
    // downloaded bytes, and the grid decode is motion-capable either way.
    post.is_animated_image()
}

fn any_url_extension(post: &Post, test: fn(&str) -> bool) -> bool {
    [
        post.file_url.as_deref(),
        post.sample_url.as_deref(),
        post.preview_url.as_deref(),
    ]
    .into_iter()
    .flatten()
    .filter_map(url_extension)
    .any(|extension| test(&extension))
}

fn is_video_extension(extension: &str) -> bool {
    matches!(
        extension.trim().to_ascii_lowercase().as_str(),
        "mp4" | "webm" | "m4v" | "mov"
    )
}

/// Extension from a URL path; query strings and fragments must not hide it.
fn url_extension(url: &str) -> Option<String> {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let last = path.rsplit('/').next()?;
    let (_, extension) = last.rsplit_once('.')?;
    let extension = extension.trim().to_ascii_lowercase();
    (!extension.is_empty()).then_some(extension)
}

fn upper_opt(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_ascii_uppercase)
}

fn sanitized_aspect(aspect: f32) -> f32 {
    if aspect.is_finite() && aspect > 0.0 {
        aspect
    } else {
        1.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use leafbooru_core::models::MediaKind;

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

    fn tag(name: &str, kind: TagKind, count: u32) -> Tag {
        Tag {
            name: name.to_owned(),
            kind,
            count,
        }
    }

    fn post_without_media(id: PostId) -> Post {
        let mut post = post(id);
        post.preview_url = None;
        post.sample_url = None;
        post.file_url = None;
        post
    }

    #[test]
    fn item_builder_detects_video_from_extension_and_url_paths() {
        let mut by_extension = post(1);
        by_extension.kind = MediaKind::Image;
        by_extension.extension = Some("MP4".to_owned());
        assert!(Tile::from_post(by_extension).video);

        let mut by_query = post(2);
        by_query.extension = None;
        by_query.file_url = Some("https://cdn.example/clip.mp4?token=abc&x=1".to_owned());
        assert!(Tile::from_post(by_query).video);

        let mut by_fragment = post(3);
        by_fragment.extension = None;
        by_fragment.file_url = Some("https://cdn.example/clip.webm#t=2".to_owned());
        assert!(Tile::from_post(by_fragment).video);

        let mut still = post(4);
        still.file_url = Some("https://cdn.example/still.jpg?size=large".to_owned());
        let tile = Tile::from_post(still);
        assert!(!tile.video);
        assert!(!tile.animated);

        let mut animated = post(5);
        animated.extension = Some("gif".to_owned());
        let tile = Tile::from_post(animated);
        assert!(tile.animated);
        assert!(!tile.video);

        // Animated WebP classifies from the file URL too (query included),
        // and an explicit `apng` extension counts. A still PNG does not:
        // APNG-as-`png` is only decidable from the downloaded bytes, which
        // the detail tier sniffs.
        let mut webp = post(8);
        webp.extension = None;
        webp.file_url = Some("https://cdn.example/anim.webp?token=abc".to_owned());
        assert!(Tile::from_post(webp).animated);

        let mut apng = post(9);
        apng.extension = Some("apng".to_owned());
        apng.file_url = Some("https://cdn.example/still.png".to_owned());
        assert!(Tile::from_post(apng).animated);

        let mut png = post(10);
        png.extension = Some("png".to_owned());
        png.file_url = Some("https://cdn.example/still.png".to_owned());
        assert!(!Tile::from_post(png).animated);

        // The reported kind wins even when the URLs look static.
        let mut kind = post(6);
        kind.kind = MediaKind::Video;
        kind.extension = Some("png".to_owned());
        kind.file_url = Some("https://cdn.example/poster.png".to_owned());
        assert!(Tile::from_post(kind).video);
    }

    #[test]
    fn item_builder_falls_back_to_square_aspect() {
        let mut zero_height = post(1);
        zero_height.width = 640;
        zero_height.height = 0;
        assert_eq!(Tile::from_post(zero_height).aspect, 1.0);

        let mut zero_width = post(2);
        zero_width.width = 0;
        zero_width.height = 480;
        assert_eq!(Tile::from_post(zero_width).aspect, 1.0);

        let mut wide = post(3);
        wide.width = 1600;
        wide.height = 900;
        assert!((Tile::from_post(wide).aspect - 16.0 / 9.0).abs() < 1e-6);
    }

    #[test]
    fn item_builder_carries_metadata_badges_and_no_preview() {
        let mut post = post(42);
        post.width = 1200;
        post.height = 800;
        post.score = 17;
        post.rating = Some("s".to_owned());
        post.file_size = Some(2_048);
        post.extension = Some("webp".to_owned());
        post.duration_ms = Some(5_000);
        post.tags = vec![
            tag("ai-created", TagKind::Meta, 3),
            tag(
                "A very long copyright that still fits",
                TagKind::Copyright,
                9,
            ),
            tag("alice", TagKind::Artist, 4),
            tag("bob", TagKind::Artist, 7),
        ];
        let tile = Tile::from_post(post);
        assert_eq!(tile.id, 42);
        assert_eq!(tile.index, 0);
        assert_eq!(tile.rect, Rect::default());
        assert_eq!(tile.extension.as_deref(), Some("WEBP"));
        assert_eq!(tile.rating.as_deref(), Some("S"));
        assert_eq!(tile.score, 17);
        assert_eq!(tile.file_size, Some(2_048));
        assert_eq!(tile.pixel_size, Some((1200, 800)));
        assert_eq!(tile.duration_ms, Some(5_000));
        assert!(tile.animated);
        assert_eq!(tile.state, TileState::Loading);
        let labels: Vec<&str> = tile
            .badges
            .iter()
            .map(|badge| badge.label.as_str())
            .collect();
        assert_eq!(
            labels,
            ["AI", "A very long copyright that still fits", "alice +1 4"]
        );
        let kinds: Vec<BadgeKind> = tile.badges.iter().map(|badge| badge.kind).collect();
        assert_eq!(
            kinds,
            [BadgeKind::Meta, BadgeKind::Copyright, BadgeKind::Artist]
        );

        let mut bare = post_without_media(7);
        bare.tags.clear();
        let tile = Tile::from_post(bare);
        assert_eq!(tile.state, TileState::NoPreview);
        assert_eq!(tile.badges, []);
    }
}
