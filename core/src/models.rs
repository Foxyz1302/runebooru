use std::io::{self, Read};

#[derive(Debug, thiserror::Error)]
pub enum CoreError {
    #[error("source error: {0}")]
    Source(String),
    #[error("no such post: {id}")]
    NoSuchPost { id: PostId },
    #[error("io error: {0}")]
    Io(#[from] io::Error),
    #[error("image error: {0}")]
    Image(#[from] image::ImageError),
    #[error("config error: {0}")]
    Config(String),
}

pub type Result<T> = std::result::Result<T, CoreError>;
pub type PostId = u64;

/// Default requested page size; matches the Flutter reference and the
/// Sankaku cap. Kept as the fallback for queries built without a setting.
pub const PAGE_SIZE: u32 = 20;
/// The page sizes the settings slider offers, mirroring the Flutter
/// reference (`postsPerPage` in its settings sheet). Both sources take the
/// same value; neither client clamps it per source.
pub const PAGE_SIZE_OPTIONS: [u32; 9] = [5, 10, 15, 20, 30, 40, 50, 75, 100];
/// Anonymous Sankaku browsing stops at 200 posts.
pub const GUEST_POST_CAP: usize = 200;

/// Snap an arbitrary page size to the nearest offered option (ties go to
/// the smaller option, so a hand-edited value never requests more than the
/// closest step below it). Values below/above the ends clamp to them.
pub fn normalize_page_size(value: u32) -> u32 {
    let mut best = PAGE_SIZE_OPTIONS[0];
    let mut best_distance = value.abs_diff(best);
    for option in PAGE_SIZE_OPTIONS.iter().skip(1) {
        let distance = value.abs_diff(*option);
        if distance < best_distance {
            best = *option;
            best_distance = distance;
        }
    }
    best
}

/// Index of `value` (normalized first) in [`PAGE_SIZE_OPTIONS`], for
/// sliders that step over indices rather than sizes.
pub fn page_size_index(value: u32) -> usize {
    let normalized = normalize_page_size(value);
    PAGE_SIZE_OPTIONS
        .iter()
        .position(|option| *option == normalized)
        .unwrap_or(0)
}

/// The option at `index`, clamped to the offered range like the Flutter
/// slider's clamped index.
pub fn page_size_at_index(index: usize) -> u32 {
    PAGE_SIZE_OPTIONS[index.min(PAGE_SIZE_OPTIONS.len() - 1)]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKind {
    Image,
    Video,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TagKind {
    Artist,
    Copyright,
    Character,
    General,
    Meta,
}

impl TagKind {
    pub fn group_order() -> [Self; 5] {
        [
            Self::Artist,
            Self::Copyright,
            Self::Character,
            Self::General,
            Self::Meta,
        ]
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tag {
    pub name: String,
    pub kind: TagKind,
    pub count: u32,
}

/// One tag badge painted on a tile: the label plus the tag group it came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TagBadge {
    pub label: String,
    pub kind: TagKind,
}

/// The three tile badges Flutter paints: AI, first copyright and first artist
/// (with the remaining artist count and the tag's post count).
pub fn tile_tag_badges(tags: &[Tag]) -> Vec<TagBadge> {
    let mut badges = Vec::new();
    let ai = tags.iter().any(|tag| {
        matches!(
            tag.name.to_ascii_lowercase().as_str(),
            "ai-created" | "ai_created"
        )
    });
    if ai {
        badges.push(TagBadge {
            label: "AI".to_owned(),
            kind: TagKind::Meta,
        });
    }
    if let Some(tag) = tags
        .iter()
        .find(|tag| tag.kind == TagKind::Copyright && tag.name.len() <= 100)
    {
        badges.push(TagBadge {
            label: tag.name.clone(),
            kind: TagKind::Copyright,
        });
    }
    let artists: Vec<&Tag> = tags
        .iter()
        .filter(|tag| tag.kind == TagKind::Artist && tag.name.len() <= 130)
        .collect();
    if let Some(first) = artists.first() {
        let label = if artists.len() > 1 {
            format!("{} +{} {}", first.name, artists.len() - 1, first.count)
        } else {
            format!("{} {}", first.name, first.count)
        };
        badges.push(TagBadge {
            label,
            kind: TagKind::Artist,
        });
    }
    badges
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Post {
    pub id: PostId,
    /// The source's opaque post identifier. Some sources (Sankaku) use
    /// alphanumeric IDs; `id` is a stable internal key and must not be
    /// displayed as the source ID.
    pub source_id: String,
    /// File dimensions as reported by the source (`file_url` image),
    /// not sample/preview dims: Sankaku `width`/`height`, Gelbooru
    /// `width`/`height` (sample/preview have separate fields). 0 when
    /// the source reports none. Feeds aspect layout, the detail zoom
    /// ceiling and the gated/failed dimension readouts.
    pub width: u32,
    pub height: u32,
    pub tags: Vec<Tag>,
    pub kind: MediaKind,
    pub score: i32,
    pub preview_url: Option<String>,
    pub sample_url: Option<String>,
    pub file_url: Option<String>,
    pub post_url: Option<String>,
    /// Source rating marker (`"s"`, `"q"`, `"e"`), verbatim from the API.
    pub rating: Option<String>,
    /// File size in bytes.
    pub file_size: Option<u64>,
    /// Video duration in **milliseconds**. Stored as an integer rather than
    /// `f64` seconds so `Post` keeps `Eq` (and every dependent derive/assert);
    /// divide by 1000 for seconds. `None` for images and unknown values.
    pub duration_ms: Option<u64>,
    /// ISO-8601 / RFC3339 UTC timestamp. Sources that return unix seconds
    /// (Sankaku `{"s": ...}`, Gelbooru `change`) are normalized here.
    pub created_at: Option<String>,
    /// Uploader/author account name.
    pub uploader: Option<String>,
    /// Upstream `source` URL (Pixiv, Twitter, ...), never a computed post URL.
    pub source_url: Option<String>,
    /// Lowercased file extension without a leading dot (e.g. `"png"`).
    pub extension: Option<String>,
    /// Sankaku parent post ID; `None` on sources that do not report one.
    pub parent_id: Option<String>,
    /// Sankaku child-post flag; `None` when unknown.
    pub has_children: Option<bool>,
}

/// An image format that can carry animation. Classification by extension
/// alone cannot tell an animated WebP from a still one (or an APNG from a
/// still PNG); it only says the post *may* animate, which is enough to pick
/// a motion-capable decode tier. Byte-level truth is
/// [`sniff_animated_image_format`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnimatedImageFormat {
    Gif,
    WebP,
    Apng,
    Avif,
}

impl AnimatedImageFormat {
    /// Short delivered-format label for copy toasts (`GIF`, `WebP`, …).
    pub fn label(self) -> &'static str {
        match self {
            Self::Gif => "GIF",
            Self::WebP => "WebP",
            Self::Apng => "APNG",
            Self::Avif => "AVIF",
        }
    }

    /// Lowercase extension naming the format.
    pub fn extension(self) -> &'static str {
        match self {
            Self::Gif => "gif",
            Self::WebP => "webp",
            Self::Apng => "png",
            Self::Avif => "avif",
        }
    }

    /// The format an extension names, when it can carry animation. `png`
    /// names none here: a still PNG and an APNG share it, so APNG is only
    /// decidable from the bytes.
    pub fn from_extension(extension: &str) -> Option<Self> {
        match extension.trim().trim_start_matches('.').to_ascii_lowercase().as_str() {
            "gif" => Some(Self::Gif),
            "webp" => Some(Self::WebP),
            "apng" => Some(Self::Apng),
            "avif" => Some(Self::Avif),
            _ => None,
        }
    }
}

/// Whether `extension` names a format that may carry animation.
pub fn is_animated_image_extension(extension: &str) -> bool {
    AnimatedImageFormat::from_extension(extension).is_some()
}

/// Extension from a URL's last path segment; query strings and fragments
/// must not hide it (`clip.webp?token=…`, `still.png#frag`).
pub fn extension_from_url_path(url: &str) -> Option<String> {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let last = path.rsplit('/').next()?;
    let (_, extension) = last.rsplit_once('.')?;
    let extension = extension.trim().trim_start_matches('.').to_ascii_lowercase();
    (!extension.is_empty()).then_some(extension)
}

/// How far into a downloaded file the animation sniff reads. Every marker
/// it looks for lives near the front: a GIF's looping extension follows
/// the header/global palette, a WebP's `VP8X`/`ANIM`/`ANMF` chunks lead the
/// RIFF, an APNG's `acTL` precedes the first `IDAT`, and an animated AVIF
/// declares itself in the `ftyp` brand.
pub const ANIMATED_SNIFF_PREFIX_BYTES: u64 = 256 * 1024;

/// Sniff animation from encoded bytes (a whole file or its prefix): a GIF
/// with a `NETSCAPE2.0` looping extension, an extended WebP whose `VP8X`
/// flags byte carries the animation bit or that holds an `ANMF` chunk, a
/// PNG whose `acTL` chunk (before the first `IDAT`) declares more than one
/// frame, or an `avis` AVIF sequence. Still images match nothing.
pub fn sniff_animated_image_format(bytes: &[u8]) -> Option<AnimatedImageFormat> {
    if (bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"))
        && bytes.windows(11).any(|window| window == b"NETSCAPE2.0")
    {
        return Some(AnimatedImageFormat::Gif);
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        // Walk the RIFF chunks present in the slice.
        let mut offset = 12usize;
        while offset + 8 <= bytes.len() {
            let kind = &bytes[offset..offset + 4];
            let size = u32::from_le_bytes([
                bytes[offset + 4],
                bytes[offset + 5],
                bytes[offset + 6],
                bytes[offset + 7],
            ]) as usize;
            let payload = offset + 8;
            if kind == b"ANMF" {
                return Some(AnimatedImageFormat::WebP);
            }
            if kind == b"VP8X"
                && payload < bytes.len()
                && bytes[payload] & 0x02 != 0
            {
                return Some(AnimatedImageFormat::WebP);
            }
            // A still WebP's only chunk is VP8 /VP8L; nothing can animate after it.
            if kind == b"VP8 " || kind == b"VP8L" {
                return None;
            }
            offset = payload.saturating_add(size).saturating_add(size & 1);
        }
        return None;
    }
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        let mut offset = 8usize;
        while offset + 8 <= bytes.len() {
            let size = u32::from_be_bytes([
                bytes[offset],
                bytes[offset + 1],
                bytes[offset + 2],
                bytes[offset + 3],
            ]) as usize;
            let kind = &bytes[offset + 4..offset + 8];
            if kind == b"IDAT" || kind == b"IEND" {
                return None;
            }
            if kind == b"acTL" {
                let payload = offset + 8;
                if payload + 4 <= bytes.len() {
                    let frames = u32::from_be_bytes([
                        bytes[payload],
                        bytes[payload + 1],
                        bytes[payload + 2],
                        bytes[payload + 3],
                    ]);
                    if frames > 1 {
                        return Some(AnimatedImageFormat::Apng);
                    }
                }
                return None;
            }
            offset = offset.saturating_add(12).saturating_add(size);
        }
        return None;
    }
    if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" && &bytes[8..12] == b"avis" {
        return Some(AnimatedImageFormat::Avif);
    }
    None
}

/// Whether `bytes` sniff as an animation (see [`sniff_animated_image_format`]).
pub fn sniff_animated_image(bytes: &[u8]) -> bool {
    sniff_animated_image_format(bytes).is_some()
}

/// Sniff a downloaded file's animation format from its prefix. `None` when
/// the file cannot be read or sniffs as a still.
pub fn sniff_animated_image_file(
    path: &std::path::Path,
) -> Option<AnimatedImageFormat> {
    let file = std::fs::File::open(path).ok()?;
    let mut prefix = Vec::new();
    file.take(ANIMATED_SNIFF_PREFIX_BYTES)
        .read_to_end(&mut prefix)
        .ok()?;
    sniff_animated_image_format(&prefix)
}

impl Post {
    pub fn is_video(&self) -> bool {
        self.kind == MediaKind::Video
    }

    /// The animated-capable format this post's reported extension or media
    /// URLs name, when any does. Extension-only evidence: a still WebP
    /// matches just like an animated one, and an APNG (extension `png`)
    /// matches nothing — both need the bytes (see
    /// [`sniff_animated_image_format`]) to settle.
    pub fn animated_image_format(&self) -> Option<AnimatedImageFormat> {
        self.extension
            .as_deref()
            .and_then(AnimatedImageFormat::from_extension)
            .or_else(|| {
                [
                    self.file_url.as_deref(),
                    self.sample_url.as_deref(),
                    self.preview_url.as_deref(),
                ]
                .into_iter()
                .flatten()
                .filter_map(extension_from_url_path)
                .find_map(|extension| AnimatedImageFormat::from_extension(&extension))
            })
    }

    /// Whether this post may be an animated image by its reported
    /// extension or media URLs (see [`Post::animated_image_format`]).
    /// Videos never match: their extensions name video formats.
    pub fn is_animated_image(&self) -> bool {
        !self.is_video() && self.animated_image_format().is_some()
    }

    /// Some sources return posts with no preview, sample or file URL (for
    /// example restricted or pending Sankaku posts). Such posts cannot be
    /// fetched and must render a placeholder, not a network error.
    pub fn has_media_urls(&self) -> bool {
        self.preview_url.is_some() || self.sample_url.is_some() || self.file_url.is_some()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchQuery {
    pub tags: String,
    pub page: u32,
    pub limit: u32,
    /// Opaque source cursor for keyset pagination (Sankaku). Ignored by
    /// page-numbered sources (Gelbooru). Sankaku's API ignores `page` and
    /// repeats the first page unless this cursor is sent back.
    pub cursor: Option<String>,
}

impl SearchQuery {
    pub fn new(tags: impl Into<String>) -> Self {
        Self {
            tags: tags.into(),
            page: 0,
            limit: PAGE_SIZE,
            cursor: None,
        }
    }

    pub fn with_page(mut self, page: u32) -> Self {
        self.page = page;
        self
    }

    pub fn with_limit(mut self, limit: u32) -> Self {
        self.limit = limit.max(1);
        self
    }

    pub fn with_cursor(mut self, cursor: Option<String>) -> Self {
        self.cursor = cursor.filter(|c| !c.is_empty());
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page {
    pub posts: Vec<Post>,
    pub page: u32,
    pub has_more: bool,
    /// Cursor for the next page, when the source uses keyset pagination.
    pub next_cursor: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MediaVariant {
    Thumbnail,
    Full,
}

impl MediaVariant {
    pub fn key_segment(self) -> &'static str {
        match self {
            Self::Thumbnail => "thumb",
            Self::Full => "full",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaData {
    pub bytes: Vec<u8>,
    pub extension: String,
}

/// A directly playable media URL plus the headers its host requires.
///
/// Video shells hand this to the player so it can stream instead of
/// downloading the whole file first. Headers may contain credentials; never
/// log them or include them in error strings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaLocation {
    pub url: String,
    /// Header name/value pairs the player must send (no secrets logged).
    pub headers: Vec<(String, String)>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tag(name: &str, kind: TagKind, count: u32) -> Tag {
        Tag {
            name: name.to_owned(),
            kind,
            count,
        }
    }

    #[test]
    fn page_size_matches_the_source_convention() {
        assert_eq!(PAGE_SIZE, 20);
        assert_eq!(SearchQuery::new("").limit, PAGE_SIZE);
        assert_eq!(GUEST_POST_CAP, 200);
    }

    #[test]
    fn page_size_options_match_the_flutter_slider() {
        assert_eq!(PAGE_SIZE_OPTIONS, [5, 10, 15, 20, 30, 40, 50, 75, 100]);
        assert!(PAGE_SIZE_OPTIONS.contains(&PAGE_SIZE));
        for (index, option) in PAGE_SIZE_OPTIONS.iter().enumerate() {
            assert_eq!(page_size_at_index(index), *option);
            assert_eq!(page_size_index(*option), index);
        }
        assert_eq!(page_size_at_index(usize::MAX), 100);
    }

    #[test]
    fn normalize_page_size_snaps_to_the_nearest_option() {
        assert_eq!(normalize_page_size(0), 5);
        assert_eq!(normalize_page_size(4), 5);
        assert_eq!(normalize_page_size(7), 5);
        assert_eq!(normalize_page_size(8), 10);
        assert_eq!(normalize_page_size(17), 15);
        assert_eq!(normalize_page_size(20), 20);
        assert_eq!(normalize_page_size(25), 20, "a tie takes the smaller option");
        assert_eq!(normalize_page_size(26), 30);
        assert_eq!(normalize_page_size(62), 50);
        assert_eq!(normalize_page_size(63), 75);
        assert_eq!(normalize_page_size(1000), 100);
        assert_eq!(page_size_index(25), page_size_index(20));
        assert_eq!(page_size_index(0), 0);
    }

    #[test]
    fn tile_badges_are_ai_then_first_copyright_then_first_artist() {
        let badges = tile_tag_badges(&[
            tag("ai-created", TagKind::Meta, 3),
            tag(
                "A very long copyright that still fits",
                TagKind::Copyright,
                9,
            ),
            tag("alice", TagKind::Artist, 4),
            tag("bob", TagKind::Artist, 7),
        ]);
        let labels: Vec<&str> = badges.iter().map(|badge| badge.label.as_str()).collect();
        assert_eq!(
            labels,
            ["AI", "A very long copyright that still fits", "alice +1 4"]
        );
        let kinds: Vec<TagKind> = badges.iter().map(|badge| badge.kind).collect();
        assert_eq!(kinds, [TagKind::Meta, TagKind::Copyright, TagKind::Artist]);
    }

    fn post_with(ext: Option<&str>, file_url: Option<&str>) -> Post {
        Post {
            id: 1,
            source_id: "1".to_owned(),
            width: 16,
            height: 12,
            tags: Vec::new(),
            kind: MediaKind::Image,
            score: 0,
            preview_url: None,
            sample_url: None,
            file_url: file_url.map(str::to_owned),
            post_url: None,
            rating: None,
            file_size: None,
            duration_ms: None,
            created_at: None,
            uploader: None,
            source_url: None,
            extension: ext.map(str::to_owned),
            parent_id: None,
            has_children: None,
        }
    }

    #[test]
    fn animated_extension_classification_covers_gif_webp_apng_avif_not_stills() {
        for ext in ["gif", "GIF", ".webp", " WebP ", "apng", "avif"] {
            assert!(is_animated_image_extension(ext), "{ext:?}");
        }
        for ext in ["png", "jpg", "jpeg", "mp4", "webm", "", "bin"] {
            assert!(!is_animated_image_extension(ext), "{ext:?}");
        }
        assert_eq!(
            AnimatedImageFormat::from_extension("webp"),
            Some(AnimatedImageFormat::WebP)
        );
        assert_eq!(AnimatedImageFormat::WebP.label(), "WebP");
        assert_eq!(AnimatedImageFormat::Apng.extension(), "png");
        // png names no format by extension alone: still PNGs and APNGs share it.
        assert_eq!(AnimatedImageFormat::from_extension("png"), None);
    }

    #[test]
    fn post_animated_classification_uses_extension_then_any_media_url() {
        // Reported extension wins, case-insensitively.
        assert!(post_with(Some("WEBP"), None).is_animated_image());
        assert!(post_with(Some("gif"), None).is_animated_image());
        assert!(post_with(Some("apng"), None).is_animated_image());
        // A `.webp` file URL under a query string counts even with no
        // reported extension, as does a fragment-suffixed `.gif`.
        assert!(
            post_with(None, Some("https://cdn.example/a.webp?token=1")).is_animated_image()
        );
        assert!(post_with(None, Some("https://cdn.example/a.gif#t=1")).is_animated_image());
        // A still-suffixed file URL with an animated preview still classifies
        // animated (the first URL does not veto the rest).
        let mut post = post_with(Some("jpg"), Some("https://cdn.example/a.jpg"));
        post.preview_url = Some("https://cdn.example/a.webp".to_owned());
        assert!(post.is_animated_image());
        // PNG by extension is undecidable here, and stills never match.
        assert!(!post_with(Some("png"), Some("https://cdn.example/a.png")).is_animated_image());
        assert!(!post_with(Some("jpg"), Some("https://cdn.example/a.jpg")).is_animated_image());
        // Videos never classify as animated images.
        let mut video = post_with(Some("webp"), Some("https://cdn.example/a.webp"));
        video.kind = MediaKind::Video;
        assert!(!video.is_animated_image());
    }

    #[test]
    fn animated_sniff_reads_the_container_markers() {
        // GIF: looping extension present vs absent.
        let animated_gif = b"GIF89a\x10\x00\x0c\x00\x81\x00\x00\xff\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x21\xff\x0bNETSCAPE2.0\x03\x01\x00\x00\x00";
        assert_eq!(
            sniff_animated_image_format(animated_gif),
            Some(AnimatedImageFormat::Gif)
        );
        let still_gif = b"GIF89a\x10\x00\x0c\x00\x81\x00\x00\xff\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x21\xf9\x04\x00\x0a\x00\x00\x00";
        assert_eq!(sniff_animated_image_format(still_gif), None);

        // WebP: VP8X animation flag (0x02) and ANMF chunks.
        let mut webp = b"RIFF\0\0\0\0WEBPVP8X".to_vec();
        webp.extend([10, 0, 0, 0, 0x02, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(
            sniff_animated_image_format(&webp),
            Some(AnimatedImageFormat::WebP)
        );
        // An ANMF chunk animates even without the flag byte.
        let mut webp = b"RIFF\0\0\0\0WEBPANIM".to_vec();
        webp.extend([6, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        webp.extend(b"ANMF");
        webp.extend([0, 0, 0, 0]);
        assert_eq!(
            sniff_animated_image_format(&webp),
            Some(AnimatedImageFormat::WebP)
        );
        // Still WebP: VP8 chunk and no animation markers.
        let mut still = b"RIFF\0\0\0\0WEBPVP8 ".to_vec();
        still.extend([4, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(sniff_animated_image_format(&still), None);
        assert!(!sniff_animated_image(&still));

        // APNG: acTL before IDAT with more than one frame.
        let apng = |frames: u32| {
            let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
            png.extend([0, 0, 0, 13]);
            png.extend(b"IHDR");
            png.extend([0; 13]);
            png.extend([0, 0, 0, 0]);
            png.extend([0, 0, 0, 8]);
            png.extend(b"acTL");
            png.extend(frames.to_be_bytes());
            png.extend([0, 0, 0, 0]);
            png.extend([0, 0, 0, 0]);
            png.extend([0, 0, 0, 0]);
            png.extend(b"IDAT");
            png
        };
        assert_eq!(
            sniff_animated_image_format(&apng(3)),
            Some(AnimatedImageFormat::Apng)
        );
        assert_eq!(sniff_animated_image_format(&apng(1)), None, "acTL of 1 is a still");
        // acTL after IDAT is not an APNG animation starter.
        let mut late = b"\x89PNG\r\n\x1a\n".to_vec();
        late.extend([0, 0, 0, 0]);
        late.extend(b"IDAT");
        late.extend([0, 0, 0, 8]);
        late.extend(b"acTL");
        late.extend(3u32.to_be_bytes());
        assert_eq!(sniff_animated_image_format(&late), None);

        // Animated AVIF brand; still AVIF and garbage match nothing.
        let mut avis = vec![0u8; 4];
        avis.extend(b"ftyp");
        avis.extend(b"avis");
        assert_eq!(
            sniff_animated_image_format(&avis),
            Some(AnimatedImageFormat::Avif)
        );
        let mut avif = vec![0u8; 4];
        avif.extend(b"ftyp");
        avif.extend(b"avif");
        assert_eq!(sniff_animated_image_format(&avif), None);
        assert_eq!(sniff_animated_image_format(b"definitely not an image"), None);
        assert_eq!(sniff_animated_image_format(&[]), None);
        assert_eq!(sniff_animated_image_format(b"GIF89a"), None);
    }

    #[test]
    fn tile_badges_use_the_first_eligible_tags_and_count_only_the_first() {
        let long_copyright = "x".repeat(101);
        let badges = tile_tag_badges(&[
            tag(&long_copyright, TagKind::Copyright, 1),
            tag("short-copyright", TagKind::Copyright, 2),
            tag("solo", TagKind::Artist, 12),
        ]);
        assert_eq!(badges.len(), 2);
        assert_eq!(badges[0].label, "short-copyright");
        assert_eq!(badges[1].label, "solo 12");
        assert_eq!(badges[1].kind, TagKind::Artist);

        assert!(tile_tag_badges(&[]).is_empty());
        assert!(tile_tag_badges(&[tag("general", TagKind::General, 1)]).is_empty());
    }
}
