use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use crate::cache::DiskCache;
use crate::models::{
    CoreError, MediaData, MediaLocation, MediaVariant, PAGE_SIZE, Page, Post, PostId, Result,
    SearchQuery, normalize_page_size,
};
use crate::source::BooruSource;

/// A restorable copy of one search's paging state (see
/// [`AppState::snapshot`]). Posts are cloned; media stays in the shared
/// disk cache, so restoring one never re-decodes or re-fetches anything.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchSnapshot {
    pub query: String,
    pub page: u32,
    pub posts: Vec<Post>,
    pub has_more: bool,
    pub next_cursor: Option<String>,
    pub selected: Option<usize>,
}

/// UI-agnostic application state: query, paging, selection and cached
/// media access. All calls are synchronous and local.
pub struct AppState {
    source: Arc<dyn BooruSource>,
    cache: DiskCache,
    query: String,
    page: u32,
    posts: Vec<Post>,
    has_more: bool,
    selected: Option<usize>,
    last_error: Option<String>,
    limit: u32,
    next_cursor: Option<String>,
}

impl AppState {
    pub fn new(source: Arc<dyn BooruSource>, cache: DiskCache) -> Self {
        Self {
            source,
            cache,
            query: String::new(),
            page: 0,
            posts: Vec::new(),
            has_more: false,
            selected: None,
            last_error: None,
            limit: PAGE_SIZE,
            next_cursor: None,
        }
    }

    pub fn source_id(&self) -> &str {
        self.source.id()
    }

    pub fn source(&self) -> Arc<dyn BooruSource> {
        Arc::clone(&self.source)
    }

    pub fn apply_page(&mut self, query: String, page: Page) {
        self.query = query;
        self.posts = page.posts;
        self.page = page.page;
        self.has_more = page.has_more;
        self.next_cursor = page.next_cursor;
        self.selected = None;
        self.last_error = None;
    }

    /// Append a page fetched by a UI worker. Duplicate IDs are dropped so a
    /// source that ignores paging cannot grow the list with the same posts.
    pub fn apply_more(&mut self, page: Page) {
        let mut known: HashSet<PostId> = self.posts.iter().map(|post| post.id).collect();
        let before = self.posts.len();
        for post in page.posts {
            if known.insert(post.id) {
                self.posts.push(post);
            }
        }
        self.page = page.page;
        self.next_cursor = page.next_cursor;
        self.has_more = page.has_more && self.posts.len() > before;
        self.last_error = None;
    }

    /// Everything needed to bring this search back exactly as it was,
    /// paging cursor included. The page-size limit is not part of it:
    /// later pages always request the currently configured size.
    pub fn snapshot(&self) -> SearchSnapshot {
        SearchSnapshot {
            query: self.query.clone(),
            page: self.page,
            posts: self.posts.clone(),
            has_more: self.has_more,
            next_cursor: self.next_cursor.clone(),
            selected: self.selected,
        }
    }

    pub fn restore(&mut self, snapshot: SearchSnapshot) {
        self.query = snapshot.query;
        self.page = snapshot.page;
        self.posts = snapshot.posts;
        self.has_more = snapshot.has_more;
        self.next_cursor = snapshot.next_cursor;
        self.selected = snapshot.selected;
        self.last_error = None;
    }

    /// Query for the next page, or `None` when the source is exhausted.
    pub fn next_page_query(&self) -> Option<SearchQuery> {
        if !self.has_more {
            return None;
        }
        Some(
            SearchQuery::new(self.query.clone())
                .with_page(self.page + 1)
                .with_limit(self.limit)
                .with_cursor(self.next_cursor.clone()),
        )
    }

    pub fn cache(&self) -> &DiskCache {
        &self.cache
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    /// Set the query without performing a request. Search shells render the
    /// query and page immediately, then fetch the first page on a worker; the
    /// worker's `next_page_query` must already carry this query.
    pub fn set_query(&mut self, query: impl Into<String>) {
        self.query = query.into();
    }

    pub fn page(&self) -> u32 {
        self.page
    }

    pub fn has_more(&self) -> bool {
        self.has_more
    }

    /// Page size the app requests. UI workers that call the source directly
    /// (instead of `search`/`load_more`) must use this for the first page too.
    pub fn page_size(&self) -> u32 {
        self.limit
    }

    /// Set the requested page size for subsequent searches and pages. The
    /// value snaps to a `PAGE_SIZE_OPTIONS` entry so a raw stored setting
    /// can be passed straight in. Applies to the next request; posts
    /// already loaded keep the size they were fetched with.
    pub fn set_page_size(&mut self, limit: u32) {
        self.limit = normalize_page_size(limit);
    }

    pub fn posts(&self) -> &[Post] {
        &self.posts
    }

    pub fn post_count(&self) -> usize {
        self.posts.len()
    }

    pub fn selected_index(&self) -> Option<usize> {
        self.selected
    }

    pub fn selected_post(&self) -> Option<&Post> {
        self.selected.and_then(|i| self.posts.get(i))
    }

    pub fn select(&mut self, index: Option<usize>) {
        self.selected = index.filter(|i| *i < self.posts.len());
    }

    pub fn take_error(&mut self) -> Option<String> {
        self.last_error.take()
    }

    pub fn set_error(&mut self, message: impl Into<String>) {
        self.last_error = Some(message.into());
    }

    fn is_video(&self, id: PostId) -> bool {
        self.posts.iter().find(|p| p.id == id).is_some_and(Post::is_video)
    }

    fn key(&self, id: PostId, variant: MediaVariant, extension: &str) -> String {
        // Thumbnails v8: 640 px previews; the grid draws them at the placed
        // tile size (565-574 px), so the renderer may scale them.
        let version = if variant == MediaVariant::Thumbnail { "v8" } else { "v7" };
        format!(
            // v7: Full is the original file again (v6 used the downscaled
            // sample), decoded natively on desktop; Android keeps a screen
            // cap so a 4K original cannot blow up the atlas.
            // v6: full media is decoded to a screen-size tier (like Flutter's
            // ResizeImage for the pager); the native file will be fetched again
            // for zoom.
            // v5: previews are downscaled before caching (see downscale_media).
            // v4: animated posts now fetch the original file, and a cached
            // v3 static sample would shadow it for the same key.
            "{version}/{}/{}/{}.{}",
            self.source.id(),
            variant.key_segment(),
            id,
            extension
        )
    }

    fn extensions_or(variant: MediaVariant, is_video: bool) -> &'static [&'static str] {
        if variant == MediaVariant::Full && is_video {
            &["mp4", "webm", "bin"]
        } else {
            &["png", "jpg", "jpeg", "webp", "gif", "avif", "bin"]
        }
    }

    fn normalized_extension(extension: &str) -> &'static str {
        match extension.to_ascii_lowercase().as_str() {
            "png" => "png",
            "jpg" => "jpg",
            "jpeg" => "jpeg",
            "webp" => "webp",
            "gif" => "gif",
            "avif" => "avif",
            "mp4" => "mp4",
            "webm" => "webm",
            _ => "bin",
        }
    }

    fn cached_with(
        &self,
        id: PostId,
        variant: MediaVariant,
        is_video: bool,
    ) -> Option<(MediaData, PathBuf)> {
        for extension in Self::extensions_or(variant, is_video) {
            let key = self.key(id, variant, extension);
            let path = self.cache.path_for(&key);
            if let Some(bytes) = self.cache.get(&key) {
                return Some((
                    MediaData {
                        bytes,
                        extension: (*extension).to_owned(),
                    },
                    path,
                ));
            }
        }
        None
    }

    fn fetch_with_progress(
        &self,
        id: PostId,
        variant: MediaVariant,
        is_video: bool,
        progress: &mut dyn FnMut(u64, Option<u64>),
    ) -> Result<(MediaData, PathBuf)> {
        if let Some(cached) = self.cached_with(id, variant, is_video) {
            // A cache hit is already complete: report it as a finished
            // download so the UI never flashes an empty progress bar.
            let total = cached.0.bytes.len() as u64;
            progress(total, Some(total));
            return Ok(cached);
        }
        let data = self.source.media_with_progress(id, variant, progress)?;
        let extension = Self::normalized_extension(&data.extension);
        // Decode-size policy: sampling a 2-4k preview down to a ~250 px tile
        // without mipmaps is pure texture bandwidth, especially on mobile
        // GPUs. Re-encode oversized static images once, at cache time.
        // The pager samples at most one image per page at screen size. Like
        // Flutter's ResizeImage in the reference app (the native file is only
        // decoded by the zoom view), cap the display tier instead of uploading
        // and sampling 4K textures every frame. A zoom mode will fetch the
        // native file through a separate request.
        let max_dim = match variant {
            MediaVariant::Thumbnail => 640,
            // Detail media: desktop shows the native file (zoom needs it);
            // Android caps the texture so a 4K original cannot exhaust the
            // atlas on a phone.
            MediaVariant::Full if cfg!(target_os = "android") => 1600,
            MediaVariant::Full => u32::MAX,
        };
        let bytes = downscale_media(data.bytes, extension, max_dim);
        let key = self.key(id, variant, extension);
        let path = self.cache.put(&key, &bytes)?;
        Ok((
            MediaData {
                bytes,
                extension: extension.to_owned(),
            },
            path,
        ))
    }

    fn fetch_with(
        &self,
        id: PostId,
        variant: MediaVariant,
        is_video: bool,
    ) -> Result<(MediaData, PathBuf)> {
        self.fetch_with_progress(id, variant, is_video, &mut |_, _| {})
    }

    fn fetch(&self, id: PostId, variant: MediaVariant) -> Result<(MediaData, PathBuf)> {
        self.fetch_with(id, variant, self.is_video(id))
    }

    /// Fetch and cache a variant when the caller already knows whether the
    /// post is a video. Used by shell-side workers that do not own the post
    /// list (an empty worker `AppState` would otherwise miss video MP4s).
    pub fn media_path(
        &self,
        id: PostId,
        variant: MediaVariant,
        is_video: bool,
    ) -> Result<PathBuf> {
        Ok(self.fetch_with(id, variant, is_video)?.1)
    }

    /// Like [`AppState::media_path`], but reports download progress as
    /// `(downloaded_bytes, total_bytes)`. A disk-cache hit reports the
    /// complete size immediately; otherwise the source streams the body.
    pub fn media_path_with_progress(
        &self,
        id: PostId,
        variant: MediaVariant,
        is_video: bool,
        progress: &mut dyn FnMut(u64, Option<u64>),
    ) -> Result<PathBuf> {
        Ok(self
            .fetch_with_progress(id, variant, is_video, progress)?
            .1)
    }

    pub fn thumbnail_bytes(&self, id: PostId) -> Result<Vec<u8>> {
        Ok(self.fetch(id, MediaVariant::Thumbnail)?.0.bytes)
    }

    pub fn full_bytes(&self, id: PostId) -> Result<Vec<u8>> {
        Ok(self.fetch(id, MediaVariant::Full)?.0.bytes)
    }

    pub fn thumbnail_path(&self, id: PostId) -> Result<PathBuf> {
        Ok(self.fetch(id, MediaVariant::Thumbnail)?.1)
    }

    pub fn full_path(&self, id: PostId) -> Result<PathBuf> {
        Ok(self.fetch(id, MediaVariant::Full)?.1)
    }

    /// Direct stream location for a variant, when the source remembers one.
    /// The player can then stream the URL instead of downloading it whole.
    pub fn media_location(&self, id: PostId, variant: MediaVariant) -> Option<MediaLocation> {
        self.source.media_location(id, variant)
    }

    /// Materialise media on disk and return its path. Used for video:
    /// libmpv needs a filesystem path rather than an in-memory buffer.
    pub fn media_file(&self, id: PostId, variant: MediaVariant) -> Result<PathBuf> {
        Ok(self.fetch(id, variant)?.1)
    }

    pub fn clear(&mut self) {
        self.posts.clear();
        self.selected = None;
        self.has_more = false;
        self.page = 0;
        self.next_cursor = None;
    }

    fn load_page(&mut self, page: u32) -> Result<()> {
        let q = SearchQuery::new(self.query.clone())
            .with_page(page)
            .with_limit(self.limit)
            .with_cursor(if page == 0 {
                None
            } else {
                self.next_cursor.clone()
            });
        let result = self.source.search(&q)?;
        if page == 0 {
            let query = self.query.clone();
            self.apply_page(query, result);
        } else {
            self.apply_more(result);
        }
        Ok(())
    }

    pub fn search(&mut self, query: impl Into<String>) -> Result<()> {
        self.query = query.into();
        self.clear();
        self.load_page(0)
    }

    pub fn load_more(&mut self) -> Result<()> {
        if !self.has_more {
            return Ok(());
        }
        self.load_page(self.page + 1)
    }

    pub fn video_path(&self, id: PostId) -> Result<PathBuf> {
        let post = self
            .posts
            .iter()
            .find(|p| p.id == id)
            .ok_or(CoreError::NoSuchPost { id })?;
        if !post.is_video() {
            return Err(CoreError::Source(format!("post {id} is not a video")));
        }
        self.media_file(id, MediaVariant::Full)
    }
}


/// Shrink oversized static images before they are cached.
///
/// Only JPEG and PNG are re-encoded; animated formats (GIF/WebP/AVIF) and
/// videos are left byte-for-byte intact. An APNG wears a `png` extension,
/// so the sniff — not the extension — keeps it intact too: decoding it
/// here would re-encode frame 0 and silently freeze the animation.
/// Failures return the original bytes, so this can never lose media.
fn downscale_media(bytes: Vec<u8>, extension: &str, max_dim: u32) -> Vec<u8> {
    if crate::models::sniff_animated_image(&bytes) {
        return bytes;
    }
    let is_png = matches!(extension, "png");
    if !is_png && !matches!(extension, "jpg" | "jpeg") {
        return bytes;
    }
    let Ok(image) = image::load_from_memory(&bytes) else {
        return bytes;
    };
    let (width, height) = (image.width(), image.height());
    if width <= max_dim && height <= max_dim {
        return bytes;
    }
    let scale = max_dim as f32 / width.max(height) as f32;
    let new_width = ((width as f32 * scale).round() as u32).max(1);
    let new_height = ((height as f32 * scale).round() as u32).max(1);
    let resized = image.resize_exact(new_width, new_height, image::imageops::FilterType::Triangle);
    let mut out = std::io::Cursor::new(Vec::new());
    let encoded = if is_png {
        resized.write_to(&mut out, image::ImageFormat::Png).is_ok()
    } else {
        let rgb = resized.to_rgb8();
        rgb.write_to(&mut out, image::ImageFormat::Jpeg).is_ok()
    };
    if encoded { out.into_inner() } else { bytes }
}

#[cfg(test)]
mod downscale_tests {
    use super::downscale_media;

    #[test]
    fn oversized_png_is_shrunk_and_keeps_aspect() {
        let image = image::RgbImage::from_fn(1000, 500, |x, y| {
            image::Rgb([(x % 255) as u8, (y % 255) as u8, 10])
        });
        let mut bytes = Vec::new();
        image
            .write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png)
            .expect("encode");
        let shrunk = downscale_media(bytes, "png", 512);
        let decoded = image::load_from_memory(&shrunk).expect("decode");
        assert_eq!(decoded.width(), 512);
        assert_eq!(decoded.height(), 256);
    }

    #[test]
    fn animated_formats_are_never_reencoded() {
        let bytes = b"GIF89a-not-really".to_vec();
        assert_eq!(downscale_media(bytes.clone(), "gif", 64), bytes);
    }

    /// A 16x12, 3-frame APNG generated with PIL (`save_all`, 100 ms frames).
    /// It wears a `png` extension, so only the byte sniff can keep the
    /// oversized re-encode from freezing it to frame 0.
    const ANIMATED_APNG_HEX: &str = "89504e470d0a1a0a0000000d49484452000000100000000c08060000006be73d81000000086163544c0000000300000000ceedbac00000001a6663544c00000000000000100000000c00000000000000000001000a000062d1f98e0000002249444154789c63fccfc0f09f8102c04489e651032080898142c0346a0003c561000034e3021654ade42b0000001a6663544c00000001000000100000000c00000000000000000001000a0000f9a2135a000000266664415400000002789c6364f8cff09f8102c04489e651032080898142c0346a0003c561000033e40216ed146b5a0000001a6663544c00000003000000100000000c00000000000000000001000a00001434c0b3000000266664415400000004789c636460f8ff9f8102c04489e651032080898142c0346a0003c561000032e502164a4c51a20000000049454e44ae426082";

    fn hex_bytes(hex: &str) -> Vec<u8> {
        (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).expect("hex fixture"))
            .collect()
}

    #[test]
    fn apng_bytes_are_never_reencoded_even_over_the_cap() {
        let bytes = hex_bytes(ANIMATED_APNG_HEX);
        assert!(crate::models::sniff_animated_image(&bytes), "fixture is an APNG");
        // 16x12 exceeds an 8 px cap: a still PNG would shrink; the APNG
        // must come back byte-for-byte so its frames survive the cache.
        assert_eq!(downscale_media(bytes.clone(), "png", 8), bytes);
    }
}
