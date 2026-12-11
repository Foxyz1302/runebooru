use std::io;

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

impl Post {
    pub fn is_video(&self) -> bool {
        self.kind == MediaKind::Video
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
