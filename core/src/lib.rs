//! UI-agnostic shared core for the minimal leafbooru port.
//! No egui/eframe/wgpu types may appear in this crate.

pub mod cache;
pub mod config;
pub mod fixtures;
pub mod format;
pub mod layout;
pub mod models;
pub mod net_source;
pub mod source;
pub mod state;

pub use cache::DiskCache;
pub use config::{
    PROFILE_DIR_ENV, SOURCE_FIXTURE, SOURCE_GELBOORU, SOURCE_SANKAKU, StoredAccount,
    StoredSettings, config_path, load_settings, media_cache_dir, profile_config_path,
    profile_dir, profile_media_cache_dir, resolve_profile_dir, save_settings, set_profile_dir,
};
pub use fixtures::FixtureSource;
pub use format::{format_bytes, friendly_more_error};
pub use layout::{
    JustifiedLayout, JustifiedTile, MIN_ROW_HEIGHT, WaterfallLayout, WaterfallTile, contain_size,
    justified_layout, waterfall_layout,
};
pub use models::{
    AnimatedImageFormat, CoreError, GUEST_POST_CAP, MediaData, MediaKind, MediaLocation,
    MediaVariant, PAGE_SIZE, PAGE_SIZE_OPTIONS, Page, Post, PostId, Result, SearchQuery, Tag,
    TagBadge, TagKind, extension_from_url_path, is_animated_image_extension, normalize_page_size,
    page_size_at_index, page_size_index, sniff_animated_image, sniff_animated_image_file,
    sniff_animated_image_format, tile_tag_badges,
};
pub use net_source::{BooruKind, HttpBooru, SourceCredentials};
pub use source::BooruSource;
pub use state::{AppState, SearchSnapshot};

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::{SystemTime, UNIX_EPOCH};


    use super::*;

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!("leafbooru-{name}-{nanos}"));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    fn state() -> AppState {
        let root = temp_dir("state");
        AppState::new(
            Arc::new(FixtureSource::new(60)),
            DiskCache::new(root).unwrap(),
        )
    }

    #[test]
    fn fixtures_are_deterministic_and_tagged() {
        let a = FixtureSource::new(30);
        let b = FixtureSource::new(30);
        assert_eq!(a.post(1), b.post(1));
        let post = a.post(1).unwrap();
        assert_eq!(post.id, 1);
        assert!(post.tags.iter().any(|t| t.name == "synthetic"));
        assert_eq!(a.post(0), None);
        assert_eq!(a.post(11).unwrap().kind, MediaKind::Video);
    }

    #[test]
    fn search_filters_and_paginates() {
        let src = FixtureSource::new(60);
        let all = src.search(&SearchQuery::new("").with_limit(10)).unwrap();
        assert_eq!(all.posts.len(), 10);
        assert!(all.has_more);
        let next = src
            .search(&SearchQuery::new("").with_page(1).with_limit(10))
            .unwrap();
        assert_ne!(all.posts[0].id, next.posts[0].id);
        let videos = src.search(&SearchQuery::new("video")).unwrap();
        assert!(videos.posts.iter().all(Post::is_video));
        assert!(videos.posts.len() < 60);
        let none = src
            .search(&SearchQuery::new("no-such-synthetic-tag"))
            .unwrap();
        assert!(none.posts.is_empty());
        assert!(!none.has_more);
    }

    #[test]
    fn fixtures_advertise_media_so_shells_request_it() {
        // Fixture bytes are generated, not fetched, but shells gate thumbnail/detail work on
        // `Post::has_media_urls`. Without these fields a fixture grid is all "no preview".
        let src = FixtureSource::new(24);
        for post in src.search(&SearchQuery::new("").with_limit(24)).unwrap().posts {
            assert!(post.has_media_urls(), "fixture post {} advertises media", post.id);
        }
    }

    #[test]
    fn generated_png_is_a_real_image() {
        let src = FixtureSource::new(3);
        let png = src
            .media(1, MediaVariant::Thumbnail)
            .unwrap();
        assert_eq!(png.extension, "png");
        assert_eq!(&png.bytes[1..4], b"PNG");
        let image = image::load_from_memory(&png.bytes).unwrap();
        assert_eq!(image.width(), 160);
        let post = src.post(1).unwrap();
        let expected = (160.0 * post.height as f32 / post.width as f32).round() as u32;
        assert_eq!(image.height(), expected);
        assert!((image.width() as f32 / image.height() as f32 - post.width as f32 / post.height as f32).abs() < 0.02);
    }

    #[test]
    fn avif_media_decodes_for_ui_shells() {
        // Sankaku previews are AVIF. The shells decode through the shared
        // `image` crate, so the decoder feature must stay enabled.
        use image::ImageEncoder as _;

        let pixels = image::RgbaImage::from_pixel(8, 6, image::Rgba([200, 30, 60, 255]));
        let mut encoded = Vec::new();
        image::codecs::avif::AvifEncoder::new_with_speed_quality(&mut encoded, 10, 60)
            .write_image(
                pixels.as_raw(),
                pixels.width(),
                pixels.height(),
                image::ExtendedColorType::Rgba8,
            )
            .unwrap();
        assert_eq!(&encoded[4..8], b"ftyp");
        let decoded = image::load_from_memory(&encoded).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (8, 6));
    }

    #[test]
    fn disk_cache_round_trip_and_safe_keys() {
        let cache = DiskCache::new(temp_dir("cache")).unwrap();
        let key = "fixture/thumb/../weird id?/1.png";
        assert!(cache.get(key).is_none());
        cache.put(key, b"payload").unwrap();
        assert_eq!(cache.get(key).as_deref(), Some(b"payload".as_slice()));
        assert!(cache.path_for(key).file_name().unwrap().to_string_lossy().ends_with(".png"));
        assert!(cache.path_for(key).starts_with(cache.root()));
    }

    #[test]
    fn app_state_search_more_and_selection() {
        let mut s = state();
        s.search("synthetic").unwrap();
        assert_eq!(s.post_count(), 20);
        assert!(s.has_more());
        s.load_more().unwrap();
        assert_eq!(s.post_count(), 40);
        assert_eq!(s.page(), 1);
        s.select(Some(3));
        assert_eq!(s.selected_post().unwrap().id, s.posts()[3].id);
        s.select(Some(usize::MAX));
        assert_eq!(s.selected_index(), None);
        s.search("").unwrap();
        assert_eq!(s.post_count(), 20);
    }

    #[test]
    fn app_state_snapshot_round_trips_paging_state() {
        let mut s = state();
        s.search("synthetic").unwrap();
        s.load_more().unwrap();
        s.select(Some(3));
        let snapshot = s.snapshot();
        assert_eq!(snapshot.query, "synthetic");
        assert_eq!(snapshot.page, 1);
        assert_eq!(snapshot.posts.len(), 40);
        assert_eq!(snapshot.selected, Some(3));

        s.search("video").unwrap();
        assert_ne!(s.snapshot(), snapshot);

        s.restore(snapshot.clone());
        assert_eq!(s.snapshot(), snapshot, "restore brings the search back");
        assert_eq!(s.query(), "synthetic");
        assert_eq!(s.page(), 1);
        assert_eq!(s.posts(), snapshot.posts.as_slice());
        assert_eq!(s.selected_index(), Some(3));
        let next = s.next_page_query().expect("paging resumes");
        assert_eq!(next.tags, "synthetic");
        assert_eq!(next.page, 2);
    }

    #[test]
    fn app_state_page_size_drives_search_and_more() {
        let mut s = state();
        assert_eq!(s.page_size(), PAGE_SIZE);
        s.set_page_size(0);
        assert_eq!(s.page_size(), 5, "an out-of-range size snaps to an option");
        s.set_page_size(25);
        assert_eq!(s.page_size(), 20, "a tie snaps to the smaller option");

        s.set_page_size(40);
        assert_eq!(s.page_size(), 40);
        s.search("synthetic").unwrap();
        assert_eq!(s.post_count(), 40);
        assert!(s.has_more());
        let next = s.next_page_query().expect("a second page is available");
        assert_eq!(next.limit, 40);
        assert_eq!(next.page, 1);
        s.load_more().unwrap();
        assert_eq!(s.post_count(), 60, "the fixture holds 60 posts in all");
        assert!(!s.has_more());
    }

    #[test]
    fn waterfall_packs_mixed_aspects_with_only_spacing() {
        let aspects = [2.0, 1.0, 0.5, 1.777, 3.0, 0.4, 1.2, 0.8, 2.4, 1.6];
        let layout = waterfall_layout(&aspects, 1000.0, 280.0, 4.0);
        assert_eq!(layout.columns, 4);
        let expected_width = (1000.0 - 4.0 * 3.0) / 4.0;
        assert!((layout.tile_width - expected_width).abs() < 0.001);
        for (i, tile) in layout.tiles.iter().enumerate().take(4) {
            assert_eq!(tile.column, i);
            assert_eq!(tile.y, 0.0);
            assert!((tile.height - layout.tile_width / aspects[i]).abs() < 0.001);
        }
        for tile in layout.tiles.iter().skip(4) {
            assert!(tile.y >= 0.0);
            assert!(tile.height.is_finite() && tile.height > 0.0);
        }
        let mut bottoms = vec![0.0f32; layout.columns];
        for tile in &layout.tiles {
            let spacing = if tile.index < layout.columns {
                0.0
            } else {
                4.0
            };
            assert!((tile.y - bottoms[tile.column] - spacing).abs() < 0.001);
            bottoms[tile.column] = tile.y + tile.height;
        }
        assert!((layout.content_height - bottoms.iter().copied().fold(0.0f32, f32::max)).abs() < 0.001);
        let last_right = (layout.columns - 1) as f32 * (layout.tile_width + 4.0) + layout.tile_width;
        assert!((last_right - 1000.0).abs() < 0.001);
    }

    #[test]
    fn waterfall_ties_use_lowest_column_index() {
        let layout = waterfall_layout(&[1.0; 6], 280.0, 140.0, 4.0);
        assert_eq!(layout.columns, 2);
        assert_eq!(layout.tiles[2].column, 0);
        assert_eq!(layout.tiles[3].column, 1);
        assert_eq!(layout.tiles[4].column, 0);
    }

    #[test]
    fn waterfall_handles_extreme_ratios() {
        let layout = waterfall_layout(&[0.02, 100.0, 0.001, 500.0], 600.0, 280.0, 4.0);
        assert_eq!(layout.tiles.len(), 4);
        assert!(layout.content_height.is_finite() && layout.content_height > 0.0);
        for tile in &layout.tiles {
            assert!(tile.height.is_finite() && tile.height > 0.0);
            assert!(tile.y.is_finite() && tile.y >= 0.0);
        }
        let invalid = waterfall_layout(&[-1.0, 0.0, f32::NAN], 600.0, 280.0, 4.0);
        assert!(invalid.tiles.iter().all(|t| t.height.is_finite() && t.height > 0.0));
    }

    #[test]
    fn contain_size_never_stretches() {
        let (w, h) = contain_size(900.0, 400.0, 4.0 / 3.0);
        assert!((w / h - 4.0 / 3.0).abs() < 0.001);
        assert!((h - 400.0).abs() < 0.001);
        let (w, h) = contain_size(900.0, 400.0, 0.5);
        assert!((w / h - 0.5).abs() < 0.001);
        assert!(w <= 900.0 && h <= 400.0);
        assert_eq!(contain_size(0.0, 100.0, 1.0), (0.0, 0.0));
    }

    #[test]
    fn cache_uses_the_media_extension() {
        struct JpegSource;

        impl BooruSource for JpegSource {
            fn id(&self) -> &str {
                "jpeg-fixture"
            }

            fn search(&self, query: &SearchQuery) -> Result<Page> {
                Ok(Page {
                    posts: vec![Post {
                        id: 7,
                        source_id: "7".to_owned(),
                        width: 640,
                        height: 360,
                        tags: vec![Tag {
                            name: "synthetic".to_owned(),
                            kind: TagKind::Meta,
                            count: 1,
                        }],
                        kind: MediaKind::Image,
                        score: 0,
                        preview_url: None,
                        sample_url: None,
                        file_url: None,
                        post_url: None,
                        rating: Some("s".to_owned()),
                        file_size: Some(12_345),
                        duration_ms: None,
                        created_at: Some("2026-01-01T00:00:00Z".to_owned()),
                        uploader: Some("fixture".to_owned()),
                        source_url: None,
                        extension: Some("png".to_owned()),
                        parent_id: None,
                        has_children: None,
                    }],
                    page: query.page,
                    has_more: false,
                    next_cursor: None,
                })
            }

            fn media(&self, _id: PostId, _variant: MediaVariant) -> Result<MediaData> {
                Ok(MediaData {
                    bytes: b"not-really-a-jpeg".to_vec(),
                    extension: "jpg".to_owned(),
                })
            }
        }

        let mut state = AppState::new(
            Arc::new(JpegSource),
            DiskCache::new(temp_dir("jpeg-cache")).unwrap(),
        );
        state.search("").unwrap();
        let path = state.thumbnail_path(7).unwrap();
        assert_eq!(path.extension().and_then(|ext| ext.to_str()), Some("jpg"));
        assert_eq!(state.thumbnail_bytes(7).unwrap(), b"not-really-a-jpeg");
    }

    #[test]
    fn paging_forwards_cursor_and_dedupes() {
        struct CursorSource {
            queries: Arc<std::sync::Mutex<Vec<SearchQuery>>>,
        }

        fn post(id: u64) -> Post {
            Post {
                id,
                source_id: id.to_string(),
                width: 640,
                height: 360,
                tags: Vec::new(),
                kind: MediaKind::Image,
                score: 0,
                preview_url: None,
                sample_url: None,
                file_url: None,
                post_url: None,
                rating: Some("s".to_owned()),
                file_size: Some(12_345),
                duration_ms: None,
                created_at: Some("2026-01-01T00:00:00Z".to_owned()),
                uploader: Some("fixture".to_owned()),
                source_url: None,
                extension: Some("png".to_owned()),
                parent_id: None,
                has_children: None,
            }
        }

        impl BooruSource for CursorSource {
            fn id(&self) -> &str {
                "cursor-fixture"
            }

            fn search(&self, query: &SearchQuery) -> Result<Page> {
                self.queries.lock().unwrap().push(query.clone());
                // Page two repeats the last post of page one: the app must
                // drop it and stop once a page adds nothing new.
                let posts = if query.cursor.is_none() {
                    vec![post(1), post(2)]
                } else {
                    vec![post(2), post(3)]
                };
                let next = if query.cursor.is_none() { "c1" } else { "c2" };
                Ok(Page {
                    posts,
                    page: query.page,
                    has_more: true,
                    next_cursor: Some(next.to_owned()),
                })
            }

            fn media(&self, id: PostId, _variant: MediaVariant) -> Result<MediaData> {
                Err(CoreError::NoSuchPost { id })
            }
        }

        let queries = Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut s = AppState::new(
            Arc::new(CursorSource {
                queries: Arc::clone(&queries),
            }),
            DiskCache::new(temp_dir("cursor")).unwrap(),
        );
        s.search("q").unwrap();
        assert_eq!(s.post_count(), 2);
        let next = s.next_page_query().unwrap();
        assert_eq!(next.page, 1);
        assert_eq!(next.cursor.as_deref(), Some("c1"));

        s.load_more().unwrap();
        assert_eq!(s.post_count(), 3);
        let recorded = queries.lock().unwrap();
        assert_eq!(recorded.len(), 2);
        assert_eq!(recorded[1].cursor.as_deref(), Some("c1"));
        drop(recorded);

        s.load_more().unwrap();
        assert_eq!(s.post_count(), 3);
        assert!(!s.has_more());
    }

    #[test]
    fn media_path_with_progress_reports_completion() {
        let mut s = state();
        s.search("").unwrap();
        let id = s.posts()[0].id;
        let mut reports = Vec::new();
        let path = s
            .media_path_with_progress(
                id,
                MediaVariant::Thumbnail,
                false,
                &mut |downloaded, total| reports.push((downloaded, total)),
            )
            .unwrap();
        let expected = std::fs::read(path).unwrap().len() as u64;
        let (downloaded, total) = *reports.last().unwrap();
        assert_eq!(downloaded, expected);
        assert_eq!(total, Some(expected));

        // A cache hit still reports a finished download.
        let mut cached = Vec::new();
        s.media_path_with_progress(
            id,
            MediaVariant::Thumbnail,
            false,
            &mut |downloaded, total| cached.push((downloaded, total)),
        )
        .unwrap();
        assert_eq!(cached, vec![(expected, Some(expected))]);
    }

    #[test]
    fn app_state_caches_media() {
        let mut s = state();
        s.search("").unwrap();
        let id = s.posts()[0].id;
        let a = s.thumbnail_bytes(id).unwrap();
        let b = s.thumbnail_bytes(id).unwrap();
        assert_eq!(a, b);
        let path = s.thumbnail_path(id).unwrap();
        assert_eq!(std::fs::read(path).unwrap(), a);
        let video_id = s.posts().iter().find(|p| p.is_video()).unwrap().id;
        assert!(s.thumbnail_bytes(video_id).is_ok());
    }
}
