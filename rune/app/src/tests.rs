//! Crate-level regression harness. Tests build a fixture-only shell with an
//! isolated config file and cache directory; process environment is never
//! mutated (`set_var` is unsafe in edition 2024).

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use leafbooru_core::BooruSource;
use leafbooru_core::config::{SOURCE_FIXTURE, SOURCE_GELBOORU, StoredSettings, load_settings_from};
use leafbooru_core::fixtures::FixtureSource;
use leafbooru_core::models::SearchQuery;
use rune::ImageCache;
use rune::TouchPhase;

use crate::grid::layout;
use crate::grid::tile::{TileState, tiles_from_posts};
use crate::model::{AppModel, PAGE_SIZE, SourceChoice};
use crate::state::hud::{FrameStats, Hud, HudAccumulator};
use crate::state::tasks::AuthAnswer;
use crate::state::{AuthPhase, ContentAnim, Page, Shell, TagMenuAction};
use crate::util::cli::PendingIntent;
use crate::view::view;

pub(crate) struct TestEnv {
    root: PathBuf,
}

impl TestEnv {
    pub(crate) fn new(name: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("leafbooru-rune-{name}-{nanos}"));
        std::fs::create_dir_all(root.join("cache")).unwrap();
        Self { root }
    }

    pub(crate) fn config_path(&self) -> PathBuf {
        self.root.join("config.json")
    }

    pub(crate) fn cache_root(&self) -> PathBuf {
        self.root.join("cache")
    }

    pub(crate) fn model(&self) -> Arc<AppModel> {
        let mut settings = StoredSettings::default();
        settings.source = SOURCE_FIXTURE.to_owned();
        Arc::new(
            AppModel::with_paths(settings, self.config_path(), self.cache_root())
                .expect("fixture model"),
        )
    }

    pub(crate) fn shell(&self) -> Shell {
        Shell::with_model(Ok(self.model()))
    }

    pub(crate) fn shell_with_posts(&self, count: usize) -> Shell {
        let mut shell = self.shell();
        let page = FixtureSource::new(count as u32)
            .search(&SearchQuery::new("").with_limit(count as u32))
            .expect("fixture page");
        let model = shell.model().expect("fixture model").clone();
        let generation = model.begin_search("");
        model.apply_page(generation, String::new(), page);
        shell.adopt_posts();
        shell
    }
}

impl Drop for TestEnv {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn model_with_account(env: &TestEnv, source: &str, user: &str, key: &str) -> Arc<AppModel> {
    let mut settings = StoredSettings::default();
    settings.source = source.to_owned();
    if source == leafbooru_core::config::SOURCE_SANKAKU {
        settings.sankaku.user = user.to_owned();
        settings.sankaku.key = key.to_owned();
    } else {
        settings.gelbooru.user = user.to_owned();
        settings.gelbooru.key = key.to_owned();
    }
    Arc::new(
        AppModel::with_paths(settings, env.config_path(), env.cache_root()).expect("test model"),
    )
}

/// Keep searches waiting on a long debounce so auth-flow tests never touch the
/// network. The request still bumps the generation and sets `searching`.
fn hold_searches(shell: &mut Shell) {
    let search = std::mem::take(&mut shell.tasks.search);
    shell.tasks.search = search.debounce(Duration::from_secs(60));
}

fn wait_for_auth(rt: &mut rune::Runtime<Shell>) {
    let deadline = Instant::now() + Duration::from_secs(2);
    while rt.state.settings.auth_phase.is_in_flight() && Instant::now() < deadline {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        !rt.state.settings.auth_phase.is_in_flight(),
        "the auth answer did not land"
    );
}

fn frame(rt: &mut rune::Runtime<Shell>, count: usize) {
    for _ in 0..count {
        rt.frame(1.0 / 60.0);
    }
}

#[test]
fn fixture_grid_has_no_blank_band() {
    for count in [20usize, 240] {
        let env = TestEnv::new("band");
        let mut rt = rune::Runtime::new(
            env.shell_with_posts(count),
            view,
            (1280.0, 800.0),
            rune::Env::new(true, 1.0),
        );
        frame(&mut rt, 5);
        let (content, _, _viewport, _tiles) = rt.state.test_grid_state();
        assert!(
            content > 800.0,
            "{count} posts produced a {content} pt grid"
        );
        let keys = rt.state.test_item_keys();
        assert!(!keys.is_empty(), "{count}-post grid mounted no tiles");
        assert!(
            keys.iter().any(|key| rt.presented(key).is_some()),
            "{count}-post grid mounted no visible tile: {keys:?}"
        );
        rt.wheel(640.0, 400.0, -1200.0);
        frame(&mut rt, 30);
        let (_, offset, viewport, tiles) = rt.state.test_grid_state();
        let band = layout::band(&tiles, offset, viewport);
        assert!(offset > 0.0, "{count}-post grid scrolled");
        assert!(band.last > band.first, "{count}-post band is non-empty");
        let keys = rt.state.test_item_keys();
        assert!(
            keys.iter().any(|key| rt.presented(key).is_some()),
            "{count}-post scrolled band has no mounted tile at offset {offset}"
        );
    }
}

#[test]
fn window_corners_fold_per_corner() {
    fn root_radii(rt: &mut rune::Runtime<Shell>) -> [f32; 4] {
        let snap = rt.frame_snapshot(1.0 / 60.0);
        for cmd in &snap.snapshot.commands {
            if let rune::PaintCommand::Fill { key, shape, .. } = cmd
                && key.as_deref() == Some("root")
            {
                return shape.radii;
            }
        }
        panic!("grid root fill not painted");
    }
    let mut rt = rune::Runtime::new(
        Shell::new(),
        view,
        (1280.0, 800.0),
        rune::Env::new(true, 1.0),
    );
    // Radii morph over frames after a state change; settle before reading.
    frame(&mut rt, 3);
    assert_eq!(root_radii(&mut rt), [12.0; 4], "windowed, tiled unknown");
    rt.set_maximized(true);
    frame(&mut rt, 90);
    assert_eq!(root_radii(&mut rt), [0.0; 4], "maximized");
    rt.set_maximized(false);
    frame(&mut rt, 90);
    assert_eq!(root_radii(&mut rt), [12.0; 4], "restored");
    // Left edge only: the two left corners square, right corners keep 12.
    rt.set_window_manager_state(
        rune::WindowManagerState::default()
            .with_tiled_edges(Some(rune::TiledEdges::new(false, false, false, true))),
    );
    frame(&mut rt, 90);
    assert_eq!(root_radii(&mut rt), [0.0, 12.0, 12.0, 0.0], "left tiled");
    // Full-height left half: top and bottom are tiled too, so all square.
    rt.set_window_manager_state(
        rune::WindowManagerState::default()
            .with_tiled_edges(Some(rune::TiledEdges::new(true, false, true, true))),
    );
    frame(&mut rt, 90);
    assert_eq!(root_radii(&mut rt), [0.0; 4], "left half tiled");
    rt.set_window_manager_state(rune::WindowManagerState::default());
    frame(&mut rt, 90);
    assert_eq!(root_radii(&mut rt), [12.0; 4], "tiled state cleared");
    rt.set_full_screen(true);
    frame(&mut rt, 90);
    assert_eq!(root_radii(&mut rt), [0.0; 4], "fullscreen");
}

#[test]
fn config_schema_is_unchanged() {
    let env = TestEnv::new("schema");
    let model = env.model();
    model.remember_query("rating:s");
    model.flush_settings();
    let saved = leafbooru_core::config::load_settings_from(&env.config_path());
    let mut expected = StoredSettings::default();
    expected.source = SOURCE_FIXTURE.to_owned();
    expected.query = "rating:s".to_owned();
    assert_eq!(saved, expected);
}

#[test]
fn page_size_setting_drives_the_initial_and_next_page_requests() {
    let env = TestEnv::new("page-size-requests");
    let mut settings = StoredSettings::default();
    settings.source = SOURCE_FIXTURE.to_owned();
    settings.page_size = 40;
    let model = Arc::new(
        AppModel::with_paths(settings, env.config_path(), env.cache_root())
            .expect("fixture model"),
    );
    assert_eq!(model.page_size(), 40);

    let mut shell = Shell::with_model(Ok(model.clone()));
    crate::app::setup(&mut shell, noop_waker());
    let mut rt = rune::Runtime::new(shell, view, (1280.0, 800.0), rune::Env::new(true, 1.0));
    rt.poll = Some(crate::app::poll);
    rt.update(|shell, tx| shell.on_ready(tx));
    assert!(rt.state.grid.searching, "on_ready starts the restored search");

    let deadline = Instant::now() + Duration::from_secs(2);
    while (rt.state.grid.searching || model.post_count() == 0) && Instant::now() < deadline {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(model.post_count(), 40, "the first page uses the setting");
    assert_eq!(rt.state.grid.tiles.borrow().len(), 40);

    // The near-end latch may already have queued the next page while the
    // first layout settled, so measure the page by its size, not by an
    // absolute count: one more page adds exactly the setting's worth.
    let before = model.post_count();
    rt.update(|shell, _| shell.request_more());
    let deadline = Instant::now() + Duration::from_secs(2);
    while model.post_count() < before + 40 && Instant::now() < deadline {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(
        model.post_count(),
        before + 40,
        "the next page uses the setting too"
    );
    assert_eq!(rt.state.grid.tiles.borrow().len(), model.post_count());
}

#[test]
fn page_size_slider_index_and_model_setter_normalize() {
    let env = TestEnv::new("page-size-setter");
    let mut shell = env.shell();
    let model = shell.model().expect("fixture model").clone();
    assert_eq!(model.page_size(), PAGE_SIZE);

    shell.set_page_size_index(5.0);
    assert_eq!(model.page_size(), 40, "index 5 is the 40 option");
    let stored = model
        .settings
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .page_size;
    assert_eq!(stored, 40);

    shell.set_page_size_index(99.0);
    assert_eq!(model.page_size(), 100, "the index clamps to the last option");
    shell.set_page_size_index(-3.0);
    assert_eq!(model.page_size(), 5, "the index clamps to the first option");

    model.set_page_size(25);
    assert_eq!(model.page_size(), 20, "a tie snaps to the smaller option");

    // A stored setting applies on its own (the grid reads it fresh).
    model
        .settings
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .page_size = 75;
    assert_eq!(model.page_size(), 75);
}

#[test]
fn the_shell_lays_out_a_grid_and_reports_the_fixture_source() {
    // Isolated fixture shell: `Shell::new()` would read the developer's
    // live config (whose page size need not be the default).
    let env = TestEnv::new("shell-layout");
    let mut rt = rune::Runtime::new(
        env.shell(),
        view,
        (1280.0, 800.0),
        rune::Env::new(true, 1.0),
    );
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    assert!(rt.find("grid-scroll").is_some());
    assert!(rt.find("root").is_some());
    assert!(rt.state.model.is_ok(), "fixture model builds");
    assert_eq!(rt.state.model.as_ref().unwrap().page_size(), PAGE_SIZE);
    assert!(rt.find("query").is_some());
}

#[test]
fn rune_decodes_avif_stills() {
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
        .expect("encode avif");
    assert_eq!(&encoded[4..8], b"ftyp");
    let cache = ImageCache::new(std::sync::Arc::new(|| {}));
    let decoded = cache.load(encoded);
    assert_eq!(decoded.wait(), Ok([8, 6]), "Sankaku previews are AVIF");
}

#[test]
fn detail_page_opens_over_the_grid() {
    let mut shell = Shell::new();
    let source = FixtureSource::new(24);
    let page = source
        .search(&SearchQuery::new("").with_limit(24))
        .expect("fixture page");
    {
        let model = shell.model().expect("fixture model").clone();
        let generation = model.begin_search("");
        model.apply_page(generation, String::new(), page);
    }
    shell.adopt_posts();
    shell.open_detail(0);
    let mut rt = rune::Runtime::new(shell, view, (1280.0, 800.0), rune::Env::new(true, 1.0));
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.page, Page::Detail);
    assert!(rt.find("detail-root").is_some());
    assert!(rt.find("detail-back").is_some());
    assert!(rt.find("detail-tags").is_some());
    rt.update(|s: &mut Shell, _| s.close_detail());
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.page, Page::Grid);
    assert!(rt.find("grid-scroll").is_some());
}

#[test]
fn pager_page_keys_move_pages() {
    let env = TestEnv::new("pager-keys");
    let mut shell = env.shell_with_posts(20);
    shell.open_detail(0);
    let mut rt = rune::Runtime::new(shell, view, (1280.0, 800.0), rune::Env::new(true, 1.0));
    rt.poll = Some(crate::app::poll);
    rt.on_key = Some(crate::app::on_key);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.detail.index, 0);

    let key = |key| rune::KeyEvent {
        key,
        mods: rune::Mods::default(),
    };
    rt.key(key(rune::Key::PageDown));
    frame(&mut rt, 40);
    assert_eq!(rt.state.detail.index, 1, "PageDown moves one page");
    assert_eq!(rt.state.detail.pager.current(), 1);
    rt.key(key(rune::Key::PageDown));
    frame(&mut rt, 40);
    assert_eq!(rt.state.detail.index, 2);
    rt.key(key(rune::Key::PageUp));
    frame(&mut rt, 40);
    assert_eq!(rt.state.detail.index, 1, "PageUp moves back one page");
    rt.key(key(rune::Key::End));
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.detail.index, 19, "End goes to the last post");
    rt.key(key(rune::Key::Home));
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.detail.index, 0, "Home goes to the first post");
    rt.key(key(rune::Key::PageUp));
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.detail.index, 0, "PageUp clamps at the first post");
    rt.key(key(rune::Key::End));
    rt.frame(1.0 / 60.0);
    rt.key(key(rune::Key::PageDown));
    rt.frame(1.0 / 60.0);
    assert_eq!(
        rt.state.detail.index, 19,
        "PageDown clamps at the last post"
    );
}

#[test]
fn pager_scale_factor_follows_the_window_scale() {
    let env = TestEnv::new("pager-scale");
    let mut shell = env.shell_with_posts(20);
    shell.open_detail(0);
    let mut rt = rune::Runtime::new(shell, view, (1280.0, 800.0), rune::Env::new(true, 2.0));
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    assert_eq!(
        rt.state.detail.pager.scale_factor(),
        2.0,
        "detail layout forwards cx.env().scale to the release tolerance"
    );
}

#[test]
fn wheel_over_sheet_scrolls_sheet() {
    let env = TestEnv::new("sheet-wheel");
    let mut shell = env.shell_with_posts(20);
    shell.open_detail(0);
    shell.detail.sheet = true;
    // Preset the detail size so the first frame already builds the wide
    // sheet layout; a zero-size first frame would build the narrow
    // single-column list and leave the scroll offset clamped to its
    // taller content when the width lands a frame later.
    shell.detail.width = 1280.0;
    shell.detail.height = 400.0;
    let mut rt = rune::Runtime::new(shell, view, (1280.0, 400.0), rune::Env::new(true, 1.0));
    rt.poll = Some(crate::app::poll);
    frame(&mut rt, 3);

    let (sheet, _) = rt.presented("detail-sheet").expect("the sheet is mounted");
    let (facts_before, _) = rt.presented("fact-score").expect("the facts are mounted");
    let page_before = rt.state.detail.pager.page();
    let index_before = rt.state.detail.index;
    rt.wheel(sheet[0] + sheet[2] * 0.5, sheet[1] + sheet[3] * 0.5, -300.0);
    frame(&mut rt, 60);
    let (facts_after, _) = rt
        .presented("fact-score")
        .expect("the facts are still mounted");
    assert!(
        facts_after[1] < facts_before[1] - 10.0,
        "the wheel scrolls the sheet: y {} -> {}",
        facts_before[1],
        facts_after[1]
    );
    assert_eq!(
        rt.state.detail.pager.page(),
        page_before,
        "the wheel over the sheet must not page"
    );
    assert_eq!(
        rt.state.detail.index, index_before,
        "the wheel over the sheet must not change the post"
    );
}

#[test]
fn reduced_motion_from_cx() {
    use crate::detail::pager::Point;

    let env = TestEnv::new("reduced-motion");
    let mut shell = env.shell_with_posts(20);
    shell.open_detail(0);
    let mut rt = rune::Runtime::new(shell, view, (1280.0, 800.0), rune::Env::new(true, 1.0));
    rt.poll = Some(crate::app::poll);
    rt.frame(0.0);
    assert!(!rt.state.ui.reduced_motion.get());
    rt.set_system_reduced_motion(true);
    rt.frame(1.0 / 60.0);
    assert!(
        rt.state.ui.reduced_motion.get(),
        "the host preference reaches UiState"
    );

    crate::util::env::force_reduce_motion(Some(false));
    rt.update(|_, _| {});
    rt.frame(1.0 / 60.0);
    assert!(
        !rt.state.ui.reduced_motion.get(),
        "an explicit env override wins over the host preference"
    );
    crate::util::env::force_reduce_motion(None);
    rt.update(|_, _| {});
    rt.frame(1.0 / 60.0);
    assert!(rt.state.ui.reduced_motion.get());

    rt.update(|shell, _| {
        shell.detail.pager.jump_to(0.0);
        shell.detail.pager.begin_drag(Point::new(0.0, 0.0));
        shell.detail.pager.drag(Point::new(-100.0, 0.0));
        assert!(shell.detail.pager.end_drag(-500.0, false));
        assert!(shell.detail.pager.is_animating());
    });
    rt.frame(1.0 / 60.0);
    assert_eq!(
        rt.state.detail.pager.page(),
        1.0,
        "reduced motion commits the target on the first tick"
    );
    assert!(!rt.state.detail.pager.is_animating());

    rt.update(|shell, _| {
        shell.detail.zoom.reset();
        assert!(
            shell
                .detail
                .zoom
                .double_tap(Point::new(640.0, 400.0), false)
        );
        assert!(shell.detail.zoom.is_animating());
    });
    rt.frame(1.0 / 60.0);
    assert!(
        (rt.state.detail.zoom.scale() - 2.5).abs() < 1e-3,
        "reduced motion commits the zoom target on the first tick"
    );
    assert!(!rt.state.detail.zoom.is_animating());
}

#[test]
fn wheel_input_scrolls_the_grid() {
    let shell = Shell::new();
    let source = FixtureSource::new(240);
    let page = source
        .search(&SearchQuery::new("").with_limit(240))
        .expect("fixture page");
    shell
        .grid
        .tiles
        .borrow_mut()
        .extend(tiles_from_posts(page.posts));
    let mut rt = rune::Runtime::new(shell, view, (1280.0, 800.0), rune::Env::new(true, 1.0));
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    assert!(
        rt.state.grid.content_height.get() > 800.0,
        "fixture grid is taller than the viewport: {}",
        rt.state.grid.content_height.get()
    );
    let before = rt.state.grid.offset.get();
    rt.wheel(640.0, 400.0, -300.0);
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        rt.state.grid.offset.get() > before,
        "wheel moved the scroll offset: {} -> {}",
        before,
        rt.state.grid.offset.get()
    );
}

#[test]
fn dynamic_zoom_max_follows_post_native_size() {
    use crate::detail::pager::Point;

    let env = TestEnv::new("dynamic-zoom-max");
    let mut shell = env.shell();
    let source = FixtureSource::new(20);
    let mut page = source
        .search(&SearchQuery::new("").with_limit(20))
        .expect("fixture page");
    // 0: huge panorama image. 1: huge video. 2: no reported dimensions.
    page.posts[0].width = 10000;
    page.posts[0].height = 1250;
    page.posts[1].width = 10000;
    page.posts[1].height = 5625;
    page.posts[1].kind = leafbooru_core::MediaKind::Video;
    page.posts[2].width = 0;
    page.posts[2].height = 0;
    let model = shell.model().expect("fixture model").clone();
    let generation = model.begin_search("");
    model.apply_page(generation, String::new(), page);
    shell.adopt_posts();
    shell.detail.width = 1280.0;
    shell.detail.height = 800.0;

    // 10000 px file contained at 1280 pt wide. The ceiling derives from
    // the delivered resolution (desktop Large tier: 8192 px; Android
    // stills: the 1600 pt Display target at the window scale), with 2x
    // headroom past delivered 1:1, floored at 3x, capped at 24x.
    shell.detail.index = 0;
    shell.update_zoom_bounds();
    let delivered = crate::detail::media::delivered_max_px(
        10_000.0,
        false,
        shell.ui.scale.get(),
    );
    let expected = (delivered / 1280.0 * 2.0).clamp(3.0, 24.0);
    let max = shell.detail.zoom.max_scale();
    assert!(
        (max - expected).abs() < 1e-3,
        "panorama max should be {expected} (delivered {delivered}), got {max}"
    );
    if cfg!(not(target_os = "android")) {
        assert!(
            (max - 12.8).abs() < 1e-3,
            "desktop panorama max is the 8192-delivered ceiling 12.8, got {max}"
        );
    }
    let center = Point::new(640.0, 400.0);
    shell.detail.zoom.begin_pinch(center);
    shell.detail.zoom.pinch(center, 100.0);
    shell.detail.zoom.end_pinch();
    assert!(
        (shell.detail.zoom.scale() - expected).abs() < 1e-3,
        "pinch should reach the dynamic max, got {}",
        shell.detail.zoom.scale()
    );

    // Videos keep the fixed cap even with huge reported dimensions, and a
    // page change keeping zoom clamps the carried-over scale into it.
    shell.detail.index = 1;
    shell.update_zoom_bounds();
    assert!(
        (shell.detail.zoom.max_scale() - 5.0).abs() < 1e-3,
        "video max should stay at the fixed 5x, got {}",
        shell.detail.zoom.max_scale()
    );
    assert!(
        (shell.detail.zoom.scale() - 5.0).abs() < 1e-3,
        "the kept zoom should clamp to the video cap, got {}",
        shell.detail.zoom.scale()
    );

    // Missing dimensions on an image: the dynamic floor (the old fixed
    // 5x invited over-zooming blur on small/unknown images), and the
    // kept zoom clamps into it.
    shell.detail.index = 2;
    shell.update_zoom_bounds();
    assert!(
        (shell.detail.zoom.max_scale() - 3.0).abs() < 1e-3,
        "missing dims should fall back to the 3x floor, got {}",
        shell.detail.zoom.max_scale()
    );
    assert!(
        (shell.detail.zoom.scale() - 3.0).abs() < 1e-3,
        "the kept zoom should clamp to the floor, got {}",
        shell.detail.zoom.scale()
    );
}

#[test]
fn cache_clear_resets_video_tiles() {
    let env = TestEnv::new("cache-video");
    let mut shell = env.shell_with_posts(20);
    let video_id = {
        let mut tiles = shell.grid.tiles.borrow_mut();
        let tile = tiles
            .iter_mut()
            .find(|tile| tile.video)
            .expect("the fixture grid has a video post");
        tile.thumb_path = Some(PathBuf::from("/cache/gone-video.jpg"));
        tile.state = TileState::Ready;
        tile.id
    };
    let epoch = shell.grid.cache_epoch.get();

    shell.clear_cache_click();
    assert!(shell.settings.cache_clear_armed, "the first click arms");
    assert_eq!(shell.settings.auth_status, "click clear again to confirm");
    assert_eq!(
        shell.grid.cache_epoch.get(),
        epoch,
        "arming must not clear the cache"
    );

    shell.clear_cache_click();
    assert!(!shell.settings.cache_clear_armed);
    assert_eq!(shell.settings.auth_status, "cache cleared");
    assert_eq!(
        shell.grid.cache_epoch.get(),
        epoch + 1,
        "a clear bumps the epoch"
    );

    let tiles = shell.grid.tiles.borrow();
    let tile = tiles
        .iter()
        .find(|tile| tile.id == video_id)
        .expect("the video tile survives");
    assert_eq!(tile.thumb_path, None, "the deleted video thumb is dropped");
    assert_eq!(tile.state, TileState::Loading);
}

#[test]
fn cache_clear_reloads_detail() {
    let env = TestEnv::new("cache-detail");
    let mut shell = env.shell_with_posts(20);
    let id = shell
        .model()
        .expect("fixture model")
        .post_at(0)
        .expect("fixture post")
        .id;
    let cache = shell.grid.cache.clone().expect("image cache");
    shell
        .detail
        .images
        .insert(id, cache.load(fixture_avif(8, 6)));
    shell
        .detail
        .paths
        .insert(id, Ok(PathBuf::from("/cache/gone.jpg")));
    shell.detail.path_order.push_back(id);
    shell
        .detail
        .video_paths
        .insert(id, PathBuf::from("/cache/gone.mp4"));
    shell.detail.full_image = Some((id, cache.load(fixture_avif(8, 6))));
    shell.detail.image_order.push_back(id);
    shell.detail.requests.insert(id, 7);
    shell.detail.video_ui_text = "1.0 / 2.0".to_owned();
    shell.detail.video_wait_started = 4.0;
    shell.detail.image_ready_seen = true;
    shell.grid.band_dirty.set(false);

    shell.clear_cache_click();
    shell.clear_cache_click();

    assert!(shell.detail.images.is_empty(), "decoded images are dropped");
    assert!(shell.detail.paths.is_empty(), "deleted paths are dropped");
    assert!(shell.detail.path_order.is_empty());
    assert!(
        shell.detail.video_paths.is_empty(),
        "downloaded video paths are dropped"
    );
    assert!(
        shell.detail.full_image.is_none(),
        "the native full-res handle is dropped"
    );
    assert!(shell.detail.image_order.is_empty());
    assert!(
        shell.detail.requests.is_empty(),
        "in-flight ids are dropped"
    );
    assert!(shell.detail.video.is_none(), "the video session is closed");
    assert_eq!(shell.detail.video_wait_started, 0.0);
    assert!(shell.detail.video_ui_text.is_empty());
    assert!(!shell.detail.image_ready_seen);
    assert!(
        shell.grid.band_dirty.get(),
        "the active band is marked for a re-request"
    );
}

#[test]
fn zoom_requests_native_once_and_drops_at_rest() {
    use crate::detail::pager::Point;

    let env = TestEnv::new("detail-native");
    let mut shell = env.shell_with_posts(20);
    shell.detail.width = 1280.0;
    shell.detail.height = 800.0;
    let (index, id) = {
        let tiles = shell.grid.tiles.borrow();
        tiles
            .iter()
            .enumerate()
            .find(|(_, tile)| !tile.video && !tile.animated)
            .map(|(index, tile)| (index, tile.id))
            .expect("a static fixture post")
    };
    shell.open_detail(index);
    shell.detail.requests.clear();
    shell.store_detail_path(id, Ok(PathBuf::from("/cache/fixture-detail.jpg")));
    shell.ensure_detail_media();
    assert!(shell.detail.full_image.is_none(), "display tier at rest");

    let center = Point::new(640.0, 400.0);
    shell.detail.zoom.begin_pinch(center);
    shell.detail.zoom.pinch(center, 2.0);
    shell.detail.zoom.end_pinch();
    assert!(shell.detail.zoom.wants_full_res());
    assert!(shell.sync_detail_tier(), "zoom requests the native image");
    assert_eq!(
        shell.detail.full_image.as_ref().map(|(id, _)| *id),
        Some(id)
    );
    assert!(
        !shell.sync_detail_tier(),
        "the native file is requested once"
    );

    shell.detail.zoom.reset();
    assert!(shell.sync_detail_tier(), "rest drops the native image");
    assert!(shell.detail.full_image.is_none());
}

fn noop_waker() -> rune::Waker {
    Arc::new(|| {})
}

#[test]
fn detail_stale_progress_is_dropped() {
    let env = TestEnv::new("detail-progress");
    let shell = env.shell();
    let model = shell.model().expect("fixture model");
    for id in 1..=5 {
        model.note_detail_progress(id, 4096, Some(16 * 1024));
    }
    model.retain_detail_progress(|id| id <= 3);
    for id in 1..=3 {
        assert!(
            model.detail_progress(id).is_some(),
            "active progress for {id} stays"
        );
    }
    for id in 4..=5 {
        assert!(
            model.detail_progress(id).is_none(),
            "abandoned progress for {id} is dropped"
        );
    }
}

fn fixture_avif(width: u32, height: u32) -> Vec<u8> {
    use image::ImageEncoder as _;
    let pixels = image::RgbaImage::from_pixel(width, height, image::Rgba([200, 30, 60, 255]));
    let mut encoded = Vec::new();
    image::codecs::avif::AvifEncoder::new_with_speed_quality(&mut encoded, 10, 60)
        .write_image(
            pixels.as_raw(),
            pixels.width(),
            pixels.height(),
            image::ExtendedColorType::Rgba8,
        )
        .expect("encode avif");
    encoded
}

#[test]
fn startup_work_runs_after_on_ready() {
    let env = TestEnv::new("on-ready");
    // A file the cache scan can see: the answer must be nonzero to prove the
    // scan started after `on_ready`, not in `setup`.
    std::fs::write(env.cache_root().join("probe.bin"), vec![0u8; 4096]).unwrap();
    let mut shell = env.shell();
    crate::app::setup(&mut shell, noop_waker());
    assert!(!shell.grid.searching, "setup must not start a search");
    assert_eq!(shell.post_count(), 0, "setup must not have posts yet");
    assert!(shell.grid.tiles.borrow().is_empty());

    let mut rt = rune::Runtime::new(shell, view, (1280.0, 800.0), rune::Env::new(true, 1.0));
    rt.poll = Some(crate::app::poll);
    rt.update(|shell, tx| shell.on_ready(tx));
    assert!(
        rt.state.grid.searching,
        "on_ready starts the restored search"
    );

    let deadline = Instant::now() + Duration::from_secs(2);
    while rt.state.settings.cache_bytes < 4096 && Instant::now() < deadline {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        rt.state.settings.cache_bytes >= 4096,
        "on_ready starts the cache scan: saw {} bytes",
        rt.state.settings.cache_bytes
    );
}

#[test]
fn on_ready_starts_one_search() {
    let env = TestEnv::new("on-ready-once");
    let mut shell = env.shell();
    crate::app::setup(&mut shell, noop_waker());
    let model = shell.model().expect("fixture model").clone();
    let mut rt = rune::Runtime::new(shell, view, (1280.0, 800.0), rune::Env::new(true, 1.0));
    rt.poll = Some(crate::app::poll);

    rt.update(|shell, tx| shell.on_ready(tx));
    let generation = model.search_gen();
    assert!(rt.state.grid.searching);
    let query = rt.state.grid.last_query.clone();

    rt.update(|shell, tx| shell.on_ready(tx));
    assert_eq!(
        model.search_gen(),
        generation,
        "a second on_ready must not start another search"
    );
    assert!(
        rt.state.grid.searching,
        "the first search is still in flight"
    );
    assert_eq!(rt.state.grid.last_query, query);

    // A search started before readiness (a source switch or submit) is kept.
    let env = TestEnv::new("on-ready-prior");
    let mut shell = env.shell();
    crate::app::setup(&mut shell, noop_waker());
    let model = shell.model().expect("fixture model").clone();
    let mut rt = rune::Runtime::new(shell, view, (1280.0, 800.0), rune::Env::new(true, 1.0));
    rt.poll = Some(crate::app::poll);
    rt.update(|shell, _| shell.start_search("prior".to_owned()));
    let generation = model.search_gen();
    rt.update(|shell, tx| shell.on_ready(tx));
    assert_eq!(
        model.search_gen(),
        generation,
        "on_ready must not overwrite a search already in flight"
    );
    assert_eq!(rt.state.grid.last_query, "prior");
}

#[test]
fn startup_search_intent_replaces_the_restored_query_on_ready() {
    let env = TestEnv::new("intent-search");
    let mut shell = Shell::with_model_and_startup(
        Ok(env.model()),
        PendingIntent {
            search: Some("video".to_owned()),
            open: None,
            settings: false,
            sheet: false,
        },
    );
    crate::app::setup(&mut shell, noop_waker());
    let mut rt = rune::Runtime::new(shell, view, (1280.0, 800.0), rune::Env::new(true, 1.0));
    rt.poll = Some(crate::app::poll);

    rt.update(|shell, tx| shell.on_ready(tx));
    assert!(rt.state.grid.searching, "the intent search starts on ready");
    assert_eq!(rt.state.grid.last_query, "video");
    assert_eq!(rt.state.query.text, "video", "the search field shows it");
    assert_eq!(rt.state.startup.search, None, "the intent is consumed once");

    rt.update(|shell, tx| shell.on_ready(tx));
    assert_eq!(rt.state.grid.last_query, "video", "a second on_ready is a no-op");
}

#[test]
fn startup_search_and_open_intents_survive_the_auth_hold() {
    let env = TestEnv::new("intent-auth");
    let model = model_with_account(&env, SOURCE_GELBOORU, "42", "sekrit");
    model.remember_query("cats");
    let mut shell = Shell::with_model_and_startup(
        Ok(model.clone()),
        PendingIntent {
            search: Some("dogs".to_owned()),
            open: Some(2),
            settings: false,
            sheet: false,
        },
    );
    hold_searches(&mut shell);
    crate::app::setup(&mut shell, noop_waker());
    let mut rt = rune::Runtime::new(shell, view, (1280.0, 800.0), rune::Env::new(true, 1.0));
    rt.poll = Some(crate::app::poll);

    rt.update(|shell, tx| shell.on_ready(tx));
    assert_eq!(
        rt.state.grid.last_query, "dogs",
        "the intent query replaces the restored one before auth answers"
    );
    assert!(!rt.state.grid.searching, "the search still waits for sign-in");
    assert_eq!(rt.state.startup.open, Some(2), "open waits for a loaded grid");

    wait_for_auth(&mut rt);
    assert!(rt.state.grid.searching, "auth success starts the search");
    assert_eq!(rt.state.grid.last_query, "dogs", "with the intent query");
    assert_eq!(
        rt.state.startup.open,
        Some(2),
        "open stays pending until the first page lands"
    );
    assert_eq!(rt.state.page, Page::Grid, "nothing opens before posts load");
}

#[test]
fn startup_open_intent_opens_detail_after_the_first_page() {
    let env = TestEnv::new("intent-open");
    let mut shell = Shell::with_model_and_startup(
        Ok(env.model()),
        PendingIntent {
            search: None,
            open: Some(5),
            settings: false,
            sheet: false,
        },
    );
    crate::app::setup(&mut shell, noop_waker());
    let mut rt = rune::Runtime::new(shell, view, (1280.0, 800.0), rune::Env::new(true, 1.0));
    rt.poll = Some(crate::app::poll);

    rt.update(|shell, tx| shell.on_ready(tx));
    let deadline = Instant::now() + Duration::from_secs(5);
    while rt.state.page != Page::Detail && Instant::now() < deadline {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.state.page, Page::Detail, "--open 5 lands on detail");
    assert_eq!(rt.state.detail.index, 5);
    assert_eq!(
        rt.state
            .model()
            .expect("fixture model")
            .post_at(5)
            .expect("post at index 5")
            .id,
        6,
        "index 5 is the sixth fixture post"
    );
    assert_eq!(rt.state.startup.open, None, "the intent is consumed once");
    assert!(rt.find("detail-root").is_some());
}

#[test]
fn startup_settings_intent_opens_the_panel_on_ready() {
    let env = TestEnv::new("intent-settings");
    let mut shell = Shell::with_model_and_startup(
        Ok(env.model()),
        PendingIntent {
            search: None,
            open: None,
            settings: true,
            sheet: false,
        },
    );
    crate::app::setup(&mut shell, noop_waker());
    let mut rt = rune::Runtime::new(shell, view, (1280.0, 800.0), rune::Env::new(true, 1.0));
    rt.poll = Some(crate::app::poll);

    rt.update(|shell, tx| shell.on_ready(tx));
    assert!(rt.state.settings.open, "--settings opens the panel on ready");
    assert!(!rt.state.startup.settings, "the intent is consumed once");
    rt.frame(1.0 / 60.0);
    assert!(rt.find("settings-panel").is_some());
}

#[test]
fn startup_with_stored_account_waits_for_auth_then_searches_once() {
    let env = TestEnv::new("auth-startup");
    let model = model_with_account(&env, SOURCE_GELBOORU, "42", "sekrit");
    model.remember_query("cats");
    let generation = model.search_gen();
    let mut shell = Shell::with_model(Ok(model.clone()));
    hold_searches(&mut shell);
    crate::app::setup(&mut shell, noop_waker());
    let mut rt = rune::Runtime::new(shell, view, (1280.0, 800.0), rune::Env::new(true, 1.0));
    rt.poll = Some(crate::app::poll);

    rt.update(|shell, tx| shell.on_ready(tx));
    assert!(
        !rt.state.grid.searching,
        "startup must wait for the stored sign-in"
    );
    assert_eq!(model.search_gen(), generation, "no search before auth");
    assert!(
        rt.state.settings.auth_phase.is_in_flight(),
        "the stored login is restoring"
    );

    wait_for_auth(&mut rt);
    assert_eq!(
        rt.state.settings.auth_phase,
        AuthPhase::SignedIn {
            user: "42".to_owned()
        }
    );
    assert!(rt.state.grid.searching, "success starts the restored search");
    assert_eq!(
        model.search_gen(),
        generation + 1,
        "exactly one search after auth"
    );
    assert_eq!(rt.state.grid.last_query, "cats", "the stored query is back");
    assert_eq!(model.query(), "cats");

    for _ in 0..3 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(
        model.search_gen(),
        generation + 1,
        "a landed auth answer must not start a second search"
    );
}

#[test]
fn startup_auth_failure_holds_search_and_shows_a_prompt() {
    let env = TestEnv::new("auth-startup-fail");
    let model = model_with_account(&env, SOURCE_GELBOORU, "42", "");
    let generation = model.search_gen();
    let mut shell = Shell::with_model(Ok(model.clone()));
    hold_searches(&mut shell);
    crate::app::setup(&mut shell, noop_waker());
    let mut rt = rune::Runtime::new(shell, view, (1280.0, 800.0), rune::Env::new(true, 1.0));
    rt.poll = Some(crate::app::poll);

    rt.update(|shell, tx| shell.on_ready(tx));
    assert!(!rt.state.grid.searching, "no guest search before auth");
    wait_for_auth(&mut rt);
    rt.frame(1.0 / 60.0);

    let AuthPhase::Failed { reason } = &rt.state.settings.auth_phase else {
        panic!(
            "a failed restore must expose the failure: {:?}",
            rt.state.settings.auth_phase
        );
    };
    assert!(reason.contains("required"), "clear reason: {reason}");
    assert!(
        !rt.state.grid.searching,
        "a failed sign-in must not silently search as a guest"
    );
    assert_eq!(model.search_gen(), generation);
    assert!(rt.find("auth-banner").is_some(), "the failure is visible");
    assert!(rt.find("auth-retry").is_some(), "retry is offered");
    assert!(
        rt.find("auth-browse").is_some(),
        "browse signed out is offered"
    );
}

#[test]
fn sign_in_success_refreshes_the_current_search_once() {
    let env = TestEnv::new("auth-signin");
    let model = model_with_account(&env, SOURCE_GELBOORU, "", "");
    let generation = model.search_gen();
    let mut shell = Shell::with_model(Ok(model.clone()));
    hold_searches(&mut shell);
    shell.grid.last_query = "cats".to_owned();
    shell.open_settings();
    shell.settings.user_field.text = "42".to_owned();
    shell.settings.key_field.text = "sekrit".to_owned();

    shell.sign_in();
    let request = shell.settings.auth_request;
    assert!(request > 0, "sign in queues one auth request");
    assert!(shell.settings.auth_phase.is_in_flight());
    shell.sign_in();
    assert_eq!(
        shell.settings.auth_request, request,
        "a second press while in flight must not queue another task"
    );

    let mut rt = rune::Runtime::new(shell, view, (1280.0, 800.0), rune::Env::new(true, 1.0));
    rt.poll = Some(crate::app::poll);
    wait_for_auth(&mut rt);
    assert_eq!(
        rt.state.settings.auth_phase,
        AuthPhase::SignedIn {
            user: "42".to_owned()
        }
    );
    assert!(rt.state.grid.searching, "success refreshes the grid");
    assert_eq!(
        model.search_gen(),
        generation + 1,
        "the refresh starts exactly one search"
    );
    assert_eq!(rt.state.grid.last_query, "cats", "same query");
    assert_eq!(model.query(), "cats");

    for _ in 0..3 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(
        model.search_gen(),
        generation + 1,
        "the refresh runs once"
    );
}

#[test]
fn sign_in_failure_leaves_the_grid_untouched_and_shows_the_error() {
    let env = TestEnv::new("auth-signin-fail");
    let model = model_with_account(&env, SOURCE_GELBOORU, "42", "sekrit");
    let mut shell = Shell::with_model(Ok(model.clone()));
    hold_searches(&mut shell);
    let page = FixtureSource::new(6)
        .search(&SearchQuery::new("").with_limit(6))
        .expect("fixture page");
    let generation = model.begin_search("kept");
    model.apply_page(generation, "kept".to_owned(), page);
    shell.adopt_posts();
    shell.grid.last_query = "kept".to_owned();
    let posts = model.post_count();
    shell.open_settings();
    shell.settings.user_field.text = "42".to_owned();
    shell.settings.key_field.text = "wrong".to_owned();
    shell.sign_in();
    let request = shell.settings.auth_request;
    // Drop the real (local) Gelbooru answer and inject a rejection instead.
    shell.tasks.auth.cancel();

    assert!(shell.handle_auth_answer(AuthAnswer {
        request,
        choice: SourceChoice::Gelbooru,
        result: Err("login rejected".to_owned()),
    }));
    let AuthPhase::Failed { reason } = &shell.settings.auth_phase else {
        panic!("the failure state is visible");
    };
    assert_eq!(reason, "login rejected");
    assert_eq!(model.post_count(), posts, "the grid keeps its posts");
    assert_eq!(model.search_gen(), generation, "no refresh on failure");
    assert!(!shell.grid.searching);

    let mut rt = rune::Runtime::new(shell, view, (1280.0, 800.0), rune::Env::new(true, 1.0));
    rt.frame(0.0);
    let status = rt
        .accessibility_json()
        .to_string()
        .contains("login rejected");
    assert!(status, "the account section shows the masked reason");
}

#[test]
fn late_auth_answers_do_not_apply_to_another_source_or_request() {
    let env = TestEnv::new("auth-late");
    let model = model_with_account(&env, SOURCE_GELBOORU, "", "");
    let mut shell = Shell::with_model(Ok(model.clone()));
    hold_searches(&mut shell);
    shell.open_settings();
    shell.settings.user_field.text = "42".to_owned();
    shell.settings.key_field.text = "sekrit".to_owned();
    shell.sign_in();
    let request = shell.settings.auth_request;
    shell.tasks.auth.cancel();
    let generation = model.search_gen();

    assert!(
        !shell.handle_auth_answer(AuthAnswer {
            request,
            choice: SourceChoice::Sankaku,
            result: Ok(()),
        }),
        "an answer for another source is ignored"
    );
    assert!(
        !shell.handle_auth_answer(AuthAnswer {
            request: request.wrapping_sub(1),
            choice: SourceChoice::Gelbooru,
            result: Ok(()),
        }),
        "an answer for an older request is ignored"
    );
    assert!(!shell.grid.searching, "a stale answer starts no search");
    assert_eq!(model.search_gen(), generation);
    assert!(
        shell.settings.auth_phase.is_in_flight(),
        "a stale answer does not change the current auth state"
    );
}

#[test]
fn source_switch_with_a_stored_account_authenticates_before_searching() {
    let env = TestEnv::new("auth-switch");
    let model = model_with_account(&env, SOURCE_FIXTURE, "42", "sekrit");
    let mut shell = Shell::with_model(Ok(model.clone()));
    hold_searches(&mut shell);
    shell.grid.last_query = "old".to_owned();
    let generation = model.search_gen();

    shell.switch_source(SourceChoice::Gelbooru);
    assert_eq!(model.choice(), SourceChoice::Gelbooru);
    assert!(!shell.grid.searching, "switch waits for the stored sign-in");
    assert!(shell.settings.auth_phase.is_in_flight());
    assert_eq!(shell.grid.last_query, "", "the old source's query is dropped");
    assert!(
        shell.grid.tiles.borrow().is_empty(),
        "the old source's grid is cleared"
    );
    assert_eq!(
        model.search_gen(),
        generation + 2,
        "the switch and the pre-auth clear reset the search generation"
    );

    let mut rt = rune::Runtime::new(shell, view, (1280.0, 800.0), rune::Env::new(true, 1.0));
    rt.poll = Some(crate::app::poll);
    wait_for_auth(&mut rt);
    assert_eq!(
        rt.state.settings.auth_phase,
        AuthPhase::SignedIn {
            user: "42".to_owned()
        }
    );
    assert!(rt.state.grid.searching, "success searches the new source");
    assert_eq!(
        model.search_gen(),
        generation + 3,
        "one search after the switch's generation bumps"
    );
}

#[test]
fn source_switch_without_a_stored_account_searches_as_guest() {
    let env = TestEnv::new("auth-switch-guest");
    let model = model_with_account(&env, SOURCE_FIXTURE, "", "");
    let mut shell = Shell::with_model(Ok(model.clone()));
    hold_searches(&mut shell);
    let generation = model.search_gen();

    shell.switch_source(SourceChoice::Gelbooru);
    assert_eq!(model.choice(), SourceChoice::Gelbooru);
    assert!(shell.grid.searching, "no account: the guest search starts at once");
    assert_eq!(shell.settings.auth_phase, AuthPhase::SignedOut);
    assert_eq!(
        model.search_gen(),
        generation + 2,
        "switch and guest search bump the generation"
    );
}

#[test]
fn sign_out_clears_the_authenticated_grid_and_searches_as_guest() {
    let env = TestEnv::new("auth-signout-refresh");
    let model = model_with_account(&env, SOURCE_GELBOORU, "42", "sekrit");
    model.authenticate().expect("Gelbooru login is local");
    let mut shell = Shell::with_model(Ok(model.clone()));
    hold_searches(&mut shell);
    let page = FixtureSource::new(6)
        .search(&SearchQuery::new("").with_limit(6))
        .expect("fixture page");
    let generation = model.begin_search("kept");
    model.apply_page(generation, "kept".to_owned(), page);
    shell.adopt_posts();
    shell.grid.last_query = "kept".to_owned();
    let generation = model.search_gen();

    shell.sign_out();
    assert!(!model.is_authenticated());
    assert_eq!(shell.settings.auth_phase, AuthPhase::SignedOut);
    assert!(shell.grid.searching, "sign out refreshes the grid");
    assert!(
        shell.grid.tiles.borrow().is_empty(),
        "authenticated results do not survive sign out"
    );
    assert_eq!(
        model.search_gen(),
        generation + 1,
        "one guest search replaces the session results"
    );
    assert_eq!(shell.grid.last_query, "kept", "the query is kept");
}

#[test]
fn pending_image_does_not_poll() {
    let env = TestEnv::new("pending-image");
    let mut shell = env.shell_with_posts(20);
    let model = shell.model().expect("fixture model").clone();
    let index = model
        .posts_snapshot()
        .iter()
        .position(|post| !post.is_video())
        .expect("a static fixture post");
    let id = model.post_at(index).expect("post").id;
    shell.open_detail(index);
    // Drop the in-flight detail request so its answer cannot race the assertion.
    shell.detail.requests.clear();
    model.retain_detail_progress(|_| false);

    let bytes = fixture_avif(64, 64);
    let mut rt = rune::Runtime::new(shell, view, (1280.0, 800.0), rune::Env::new(true, 1.0));
    rt.update(move |shell, tx| {
        let cache = shell.grid.cache.clone().expect("image cache");
        let image = cache.load(bytes);
        assert!(!image.is_ready(), "the image is still decoding");
        shell.detail.images.insert(id, image);
        shell.detail.image_ready_seen = false;
        assert!(
            !crate::app::poll(shell, 0.1, tx),
            "a pending image must not report a visible change"
        );
    });
}

fn counted_waker() -> (rune::Waker, Arc<std::sync::atomic::AtomicUsize>) {
    let wakes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counter = Arc::clone(&wakes);
    let waker: rune::Waker = Arc::new(move || {
        counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    });
    (waker, wakes)
}

#[test]
fn scroll_with_unchanged_band_does_not_wake() {
    use std::sync::atomic::Ordering;

    let env = TestEnv::new("scroll-band-wake");
    let mut shell = env.shell_with_posts(60);
    shell.grid.viewport_width = 1280.0;
    shell.relayout();
    let (waker, wakes) = counted_waker();
    shell.ui.waker = Some(waker);
    let mut rt = rune::Runtime::new(shell, view, (1280.0, 800.0), rune::Env::new(true, 1.0));
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    // The first scroll report may mount the initial band; only later samples matter.
    wakes.store(0, Ordering::SeqCst);

    let (_, offset, viewport, tiles) = rt.state.test_grid_state();
    let band = layout::band(&tiles, offset, viewport);
    assert!(band.last > band.first, "the fixture grid mounts tiles");
    let bottom = offset + viewport + layout::BAND_PREFETCH_PX;
    let next_y = tiles[band.last..]
        .iter()
        .map(|tile| tile.rect.y)
        .fold(f32::INFINITY, f32::min);
    let room = next_y - bottom;
    assert!(
        room > 2.0,
        "the fixture band has room before the next tile enters: {room}"
    );
    let target = offset + (room * 0.5).min(32.0);
    assert_eq!(
        wakes.load(Ordering::SeqCst),
        0,
        "the first frames are quiet"
    );

    rt.update(|_, tx| tx.scroll_to_instant("grid-scroll", 0.0, target));
    rt.frame(1.0 / 60.0);
    assert!(
        (rt.state.grid.offset.get() - target).abs() < 0.5,
        "the offset moved: {offset} -> {} (target {target})",
        rt.state.grid.offset.get()
    );
    assert_eq!(
        wakes.load(Ordering::SeqCst),
        0,
        "a sample that keeps the band must not call the waker"
    );
    let keys = rt.state.test_item_keys();
    assert!(
        keys.iter().any(|key| rt.presented(key).is_some()),
        "the scrolled band still mounts a tile: {keys:?}"
    );
}

#[test]
fn window_resize_preserves_the_anchor_post() {
    let env = TestEnv::new("resize-anchor");
    let mut shell = env.shell_with_posts(120);
    shell.grid.viewport_width = 1280.0;
    shell.relayout();
    let mut rt = rune::Runtime::new(shell, view, (1280.0, 800.0), rune::Env::new(true, 1.0));
    rt.poll = Some(crate::app::poll);
    frame(&mut rt, 3);

    let (_, _, _, tiles) = rt.state.test_grid_state();
    let target = tiles[30].rect.y + tiles[30].rect.height * 0.4;
    rt.update(|_, tx| tx.scroll_to_instant("grid-scroll", 0.0, target));
    frame(&mut rt, 3);
    let (_, offset, _, tiles) = rt.state.test_grid_state();
    assert!(
        (offset - target).abs() < 0.5,
        "the scroll landed: {offset} vs {target}"
    );
    let anchor = layout::scroll_anchor(&tiles, offset).expect("laid-out anchor");

    // Desktop resize, then a phone rotation swap, through the real
    // on_layout -> relayout -> poll-restore path.
    for (width, height) in [(800.0, 800.0), (390.0, 844.0), (844.0, 390.0)] {
        rt.set_viewport((width, height), 1.0);
        frame(&mut rt, 6);
        let (_, offset, _, tiles) = rt.state.test_grid_state();
        let tile = tiles
            .iter()
            .find(|tile| tile.id == anchor.id)
            .expect("anchor tile still mounted in state");
        assert!(
            tile.rect.y <= offset && offset < tile.rect.bottom(),
            "{width}x{height}: top cuts post {} (offset {offset} in {:?})",
            anchor.id,
            tile.rect
        );
    }

    // Height-only: same width, no re-pack, offset untouched.
    let (_, before, _, _) = rt.state.test_grid_state();
    rt.set_viewport((844.0, 600.0), 1.0);
    frame(&mut rt, 4);
    let (_, offset, _, _) = rt.state.test_grid_state();
    assert!(
        (offset - before).abs() < 0.5,
        "height-only resize kept the offset: {before} -> {offset}"
    );
}

#[test]
fn near_end_wakes_only_on_an_allowed_trip() {
    use std::sync::atomic::Ordering;

    let env = TestEnv::new("near-end-wake");
    let mut shell = env.shell_with_posts(240);
    shell.grid.viewport_width = 1280.0;
    shell.relayout();
    let (waker, wakes) = counted_waker();
    shell.ui.waker = Some(waker);
    let mut rt = rune::Runtime::new(shell, view, (1280.0, 800.0), rune::Env::new(true, 1.0));
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    wakes.store(0, Ordering::SeqCst);
    assert!(
        !rt.state.grid.latch.get().fired(),
        "at the top the latch is armed"
    );

    let max = (rt.state.grid.content_height.get() - rt.state.grid.viewport_height.get()).max(0.0);
    rt.update(|_, tx| tx.scroll_to_instant("grid-scroll", 0.0, max));
    rt.frame(1.0 / 60.0);
    assert!(rt.state.grid.near_end_due.get(), "the grid end is due");
    assert_eq!(
        wakes.load(Ordering::SeqCst),
        1,
        "the allowed near-end trip wakes once"
    );

    rt.state.grid.near_end_due.set(false);
    wakes.store(0, Ordering::SeqCst);
    rt.update(|_, tx| tx.scroll_to_instant("grid-scroll", 0.0, max - 1.0));
    rt.frame(1.0 / 60.0);
    assert_eq!(
        wakes.load(Ordering::SeqCst),
        0,
        "a fired latch does not wake again until it re-arms"
    );
}

#[test]
fn wheel_near_end_requests_the_next_page() {
    let env = TestEnv::new("near-end-page");
    let mut shell = env.shell();
    let source = FixtureSource::new(240);
    let mut page = source
        .search(&SearchQuery::new("").with_limit(20))
        .expect("fixture page");
    page.has_more = true;
    let model = shell.model().expect("fixture model").clone();
    let generation = model.begin_search("");
    model.apply_page(generation, String::new(), page);
    shell.adopt_posts();
    shell.grid.viewport_width = 1280.0;
    shell.relayout();
    let mut rt = rune::Runtime::new(shell, view, (1280.0, 800.0), rune::Env::new(true, 1.0));
    rt.poll = Some(crate::app::poll);
    frame(&mut rt, 3);
    assert_eq!(rt.state.post_count(), 20, "the first page is loaded");

    rt.wheel(640.0, 400.0, -4000.0);
    let mut frames = 0;
    while rt.state.post_count() == 20 && frames < 300 {
        rt.frame(1.0 / 60.0);
        frames += 1;
    }
    assert!(
        rt.state.post_count() > 20,
        "a wheel scroll to the near end loads the next page (offset {}, frames {frames})",
        rt.state.grid.offset.get()
    );
    assert!(
        !rt.state.grid.tiles.borrow().is_empty(),
        "the appended page mounts tiles"
    );
}

#[test]
fn drag_from_gutter_scrolls() {
    let env = TestEnv::new("drag-gutter");
    let mut shell = env.shell_with_posts(20);
    shell.grid.viewport_width = 1280.0;
    shell.relayout();
    shell.grid.drag.enabled.set(true);
    let mut rt = rune::Runtime::new(shell, view, (1280.0, 800.0), rune::Env::new(true, 1.0));
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    let before = rt.state.grid.offset.get();
    rt.pointer_down(4.0, 400.0);
    rt.pointer_move(4.0, 280.0);
    rt.frame(1.0 / 60.0);
    rt.pointer_up(4.0, 280.0);
    let after = rt.state.grid.offset.get();
    assert!(
        after >= before + 110.0,
        "a gutter drag scrolls by the drag distance: {before} -> {after}"
    );
}

#[test]
fn drag_from_footer_scrolls() {
    let env = TestEnv::new("drag-footer");
    let mut shell = env.shell_with_posts(20);
    shell.grid.viewport_width = 1280.0;
    shell.relayout();
    shell.grid.drag.enabled.set(true);
    let mut rt = rune::Runtime::new(shell, view, (1280.0, 800.0), rune::Env::new(true, 1.0));
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    let (content, _, viewport, _) = rt.state.test_grid_state();
    let target = (content - viewport + 60.0).max(0.0);
    rt.update(|_, tx| tx.scroll_to_instant("grid-scroll", 0.0, target));
    rt.frame(1.0 / 60.0);
    let (x, y) = rt
        .find("end-footer")
        .expect("the footer is visible near the end");
    let before = rt.state.grid.offset.get();
    rt.pointer_down(x, y);
    rt.pointer_move(x, y + 120.0);
    rt.frame(1.0 / 60.0);
    rt.pointer_up(x, y + 120.0);
    let after = rt.state.grid.offset.get();
    assert!(
        after <= before - 110.0,
        "a footer drag scrolls up by the drag distance: {before} -> {after}"
    );
}

#[test]
fn drag_on_tile_does_not_double_step() {
    let env = TestEnv::new("drag-tile");
    let mut shell = env.shell_with_posts(20);
    shell.grid.viewport_width = 1280.0;
    shell.relayout();
    shell.grid.drag.enabled.set(true);
    let mut rt = rune::Runtime::new(shell, view, (1280.0, 800.0), rune::Env::new(true, 1.0));
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    let key = rt
        .state
        .test_item_keys()
        .into_iter()
        .next()
        .expect("a mounted tile key");
    let (x, y) = rt.find(&key).expect("mounted tile centre");
    let before = rt.state.grid.offset.get();
    rt.pointer_down(x, y);
    rt.pointer_move(x, y - 120.0);
    rt.frame(1.0 / 60.0);
    let after = rt.state.grid.offset.get();
    rt.pointer_up(x, y - 120.0);
    let single = (before + 120.0).min(rt.state.grid.content_height.get());
    assert!(
        (after - single).abs() <= 2.0,
        "a tile drag steps once: expected ~{single}, got {after}"
    );
    assert!(
        (after - (before + 240.0)).abs() > 2.0,
        "the viewport handler must not step the tile gesture again"
    );
}

#[test]
fn drag_fling_coasts_after_release() {
    let env = TestEnv::new("drag-fling");
    let mut shell = env.shell_with_posts(60);
    shell.grid.viewport_width = 1280.0;
    shell.relayout();
    shell.grid.drag.enabled.set(true);
    let mut rt = rune::Runtime::new(shell, view, (1280.0, 800.0), rune::Env::new(true, 1.0));
    rt.poll = Some(crate::app::poll);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    let key = rt
        .state
        .test_item_keys()
        .into_iter()
        .next()
        .expect("a mounted tile key");
    let (x, y) = rt.find(&key).expect("mounted tile centre");

    rt.pointer_down(x, y);
    for i in 1..=6 {
        rt.pointer_move(x, y - i as f32 * 40.0);
        rt.frame(1.0 / 60.0);
    }
    let at_release = rt.state.grid.offset.get();
    rt.pointer_up(x, y - 240.0);
    rt.frame(1.0 / 60.0);
    frame(&mut rt, 40);
    assert!(
        rt.state.grid.offset.get() > at_release + 30.0,
        "the grid coasts after a flick release: {at_release} -> {}",
        rt.state.grid.offset.get()
    );
}

#[test]
fn wheel_cancels_drag_momentum() {
    let env = TestEnv::new("wheel-vs-fling");
    let mut shell = env.shell_with_posts(60);
    shell.grid.viewport_width = 1280.0;
    shell.relayout();
    shell.grid.drag.enabled.set(true);
    let mut rt = rune::Runtime::new(shell, view, (1280.0, 800.0), rune::Env::new(true, 1.0));
    rt.poll = Some(crate::app::poll);
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    let key = rt
        .state
        .test_item_keys()
        .into_iter()
        .next()
        .expect("a mounted tile key");
    let (x, y) = rt.find(&key).expect("mounted tile centre");

    rt.pointer_down(x, y);
    for i in 1..=6 {
        rt.pointer_move(x, y - i as f32 * 40.0);
        rt.frame(1.0 / 60.0);
    }
    rt.pointer_up(x, y - 240.0);
    frame(&mut rt, 2);
    let at_wheel = rt.state.grid.offset.get();
    assert!(at_wheel > 200.0, "the fling travelled: {at_wheel}");

    // A real mouse notch against the coast: it must take over at once.
    rt.wheel_event(rune::WheelEvent::new(0.0, 240.0).at(640.0, 400.0).notch(true));
    frame(&mut rt, 30);
    let after_wheel = rt.state.grid.offset.get();
    frame(&mut rt, 40);
    let settled = rt.state.grid.offset.get();
    assert!(
        settled <= at_wheel - 80.0,
        "the wheel scrolls back against the momentum: {at_wheel} -> {settled}"
    );
    assert!(
        (settled - after_wheel).abs() < 2.0,
        "the momentum is gone once the wheel lands: {after_wheel} -> {settled}"
    );

    // With no momentum left, a notch takes the viewport's own ease again.
    rt.wheel_event(rune::WheelEvent::new(0.0, -240.0).at(640.0, 400.0).notch(true));
    frame(&mut rt, 40);
    let eased = rt.state.grid.offset.get();
    assert!(
        eased > settled + 150.0,
        "a plain notch still scrolls by its delta: {settled} -> {eased}"
    );
}

#[test]
fn hud_is_idle_when_disabled() {
    let env = TestEnv::new("hud-disabled");
    let mut shell = env.shell();
    let perf_hud = shell
        .model()
        .expect("fixture model")
        .settings
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .perf_hud;
    assert!(!perf_hud, "the default settings keep the HUD off");

    let stats = FrameStats {
        enabled: true,
        p50_ms: 1.0,
        p95_ms: 2.0,
        refresh_hz: 60.0,
        drops: 3,
        frames: 10,
        ..Default::default()
    };
    assert!(
        !crate::state::hud::commit(&mut shell, stats),
        "update_if is false with the HUD off"
    );
    assert_eq!(
        shell.ui.frame_stats,
        FrameStats::default(),
        "a disabled HUD never commits a sample"
    );

    let hud = Hud::new();
    assert!(!hud.enabled(), "a new HUD starts disabled");
    assert_eq!(
        hud.observe_sample(Some(2.0), Some(60.0), false, 500.0),
        None,
        "a disabled gate drops every sample"
    );
}

#[test]
fn hud_accumulator_reports_percentiles() {
    let mut acc = HudAccumulator::default();
    for i in 1..=20u64 {
        let now_ms = (i - 1) as f64 * 10.0;
        assert_eq!(
            acc.observe(Some(i as f64), Some(60.0), false, now_ms),
            None,
            "no publish before the 250 ms boundary"
        );
    }
    let stats = acc
        .observe(None, None, true, 250.0)
        .expect("the 250 ms boundary publishes");
    assert_eq!(stats.frames, 20);
    assert_eq!(stats.drops, 1);
    assert_eq!(stats.refresh_hz, 60.0);
    assert_eq!(stats.p50_ms, 11.0);
    assert_eq!(stats.p95_ms, 19.0);
    assert!(stats.enabled);
    assert_eq!(
        acc.observe(Some(5.0), Some(60.0), false, 300.0),
        None,
        "the next publish waits for another cadence"
    );
}

#[test]
fn build_stamp_is_baked() {
    let stamp = crate::build_stamp();
    assert!(stamp.contains(env!("CARGO_PKG_VERSION")), "{stamp}");
    assert!(!stamp.contains("unknown"), "{stamp}");
}

#[test]
fn hud_commits_only_on_change() {
    let env = TestEnv::new("hud-commit");
    let mut shell = env.shell();
    shell.toggle_hud();
    let stats = FrameStats {
        enabled: true,
        p50_ms: 1.25,
        p95_ms: 4.5,
        refresh_hz: 60.0,
        drops: 2,
        frames: 42,
        ..Default::default()
    };
    assert!(
        crate::state::hud::commit(&mut shell, stats.clone()),
        "a changed sample commits"
    );
    assert_eq!(shell.ui.frame_stats, stats);
    assert!(
        !crate::state::hud::commit(&mut shell, stats.clone()),
        "the same sample does not commit twice"
    );
    let next = FrameStats { drops: 3, ..stats };
    assert!(
        crate::state::hud::commit(&mut shell, next),
        "a new drop count commits"
    );
}

#[test]
fn top_bar_fits_the_window_before_layout_and_without_a_model() {
    let shell = Shell::with_model(Err(
        "io error: Read-only file system (os error 30)".to_owned()
    ));
    let mut rt = rune::Runtime::new(shell, view, (390.0, 844.0), rune::Env::new(true, 3.0));
    rt.frame(0.0);

    let (bar, _) = rt.presented("topbar").expect("top bar");
    assert_eq!(bar, [0.0, 0.0, 390.0, 68.0]);
    let (query, _) = rt.presented("query").expect("search field");
    assert!(
        query[0] >= 0.0 && query[0] + query[2] <= 390.0 + 0.5,
        "the search field overflows a phone-width window: {query:?}"
    );
}

fn capsule_trailing_stage(shell: &Shell, cx: &mut rune::Cx<Shell>) -> rune::El {
    let theme = rune::tok::theme(true);
    let (w, h) = cx.window_size();
    rune::col()
        .key("capsule-stage")
        .size(w, h)
        .child(crate::view::top_bar::top_bar(
            shell, &theme, w, [0.0; 4], 138.0,
        ))
}

#[test]
fn spec_title_is_the_runebooru_display_name() {
    assert_eq!(
        crate::app::spec().title,
        "runebooru",
        "the window title uses the current display name (the app id and package stay internal `leafbooru` identifiers)"
    );
}

#[test]
fn search_capsule_centres_and_caps_on_wide_desktop() {
    let env = TestEnv::new("capsule-wide");
    let mut rt = rune::Runtime::new(
        env.shell_with_posts(20),
        view,
        (1600.0, 900.0),
        rune::Env::new(true, 1.0),
    );
    rt.frame(0.0);
    frame(&mut rt, 3);

    let (capsule, _) = rt.presented("topbar-capsule").expect("the capsule");
    assert!(
        (capsule[2] - 720.0).abs() <= 0.5,
        "a wide capsule caps at 720 pt instead of stretching: {capsule:?}"
    );
    assert!(
        (capsule[0] - (1600.0 - 720.0) / 2.0).abs() <= 0.5,
        "a wide capsule is centred: {capsule:?}"
    );
    let (search, _) = rt.presented("search").expect("the search chip");
    let (query, _) = rt.presented("query").expect("the search field");
    let (settings, _) = rt.presented("settings").expect("the settings gear");
    assert!(
        search[0] < query[0] && query[0] + query[2] <= settings[0] + 0.5,
        "order is search chip, field, gear: {search:?} {query:?} {settings:?}"
    );
    assert!(
        settings[0] + settings[2] <= capsule[0] + capsule[2] + 0.5,
        "the gear stays inside the capsule: {settings:?} in {capsule:?}"
    );
    assert!(
        rt.presented("query-clear").is_none(),
        "an empty query shows no clear chip"
    );
    assert!(
        rt.find("topbar-status").is_none(),
        "the capsule carries no status segment"
    );

    fn walk(v: &serde_json::Value, names: &mut Vec<String>, placeholder: &mut Option<String>) {
        if let Some(name) = v["name"].as_str() {
            names.push(name.to_owned());
        }
        if v["key"] == "query" {
            *placeholder = v["placeholder"].as_str().map(str::to_owned);
        }
        if let Some(children) = v["children"].as_array() {
            for child in children {
                walk(child, names, placeholder);
            }
        }
    }
    let (mut names, mut placeholder) = (Vec::new(), None);
    walk(&rt.accessibility_json(), &mut names, &mut placeholder);
    assert!(
        !names
            .iter()
            .any(|name| name == "leafbooru" || name == "runebooru"),
        "no wordmark text remains in the capsule: {names:?}"
    );
    assert_eq!(
        placeholder.as_deref(),
        Some("Search posts or tags…"),
        "the empty-query placeholder is the booru wording at every width"
    );
}

#[test]
fn search_capsule_phone_width_minus_margins() {
    let env = TestEnv::new("capsule-phone");
    for (width, capsule_w) in [(390.0, 350.0), (320.0, 280.0)] {
        let mut rt = rune::Runtime::new(
            env.shell_with_posts(20),
            view,
            (width, 844.0),
            rune::Env::new(true, 1.0),
        );
        rt.frame(0.0);
        frame(&mut rt, 3);
        let (capsule, _) = rt.presented("topbar-capsule").expect("the capsule");
        assert!(
            (capsule[0] - 20.0).abs() <= 0.5 && (capsule[2] - capsule_w).abs() <= 0.5,
            "at {width} pt the capsule is full width minus 20 pt margins: {capsule:?}"
        );
        let (query, _) = rt.presented("query").expect("the search field");
        let (settings, _) = rt.presented("settings").expect("the settings gear");
        assert!(
            query[0] >= capsule[0] && query[0] + query[2] <= capsule[0] + capsule[2] + 0.5,
            "the field fits inside the capsule at {width} pt: {query:?} in {capsule:?}"
        );
        assert!(
            query[2] > 100.0,
            "the field stays wide at {width} pt: {query:?}"
        );
        assert!(
            settings[0] + settings[2] <= capsule[0] + capsule[2] + 0.5,
            "the gear fits inside the capsule at {width} pt: {settings:?}"
        );
    }
}

#[test]
fn search_capsule_clear_button_clears_without_submitting() {
    let env = TestEnv::new("capsule-clear");
    let mut rt = rune::Runtime::new(
        env.shell_with_posts(20),
        view,
        (1280.0, 800.0),
        rune::Env::new(true, 1.0),
    );
    rt.frame(0.0);
    frame(&mut rt, 3);
    assert!(
        rt.presented("query-clear").is_none(),
        "no clear chip while empty"
    );

    rt.update(|shell, _| shell.query.text = "cats".to_owned());
    frame(&mut rt, 5);
    assert!(
        rt.presented("query-clear").is_some(),
        "the clear chip shows with a non-empty query"
    );
    let last_before = rt.state.grid.last_query.clone();

    let (x, y) = rt.find("query").expect("the search field");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    frame(&mut rt, 2);
    assert_eq!(
        rt.presented_focus_key(),
        Some("query"),
        "the field owns focus"
    );

    let (clear, _) = rt.presented("query-clear").expect("the clear chip");
    let cx = clear[0] + clear[2] / 2.0;
    let cy = clear[1] + clear[3] / 2.0;
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    frame(&mut rt, 5);

    assert!(rt.state.query.text.is_empty(), "clear empties the draft");
    assert_eq!(
        rt.presented_focus_key(),
        Some("query"),
        "clear keeps focus in the field"
    );
    assert_eq!(
        rt.state.grid.last_query, last_before,
        "clear does not submit a search"
    );
    assert!(!rt.state.grid.searching, "clear starts no search");
    // The exiting chip's presented rect lingers through its exit morph;
    // settle before reading the unmounted state.
    rt.settle_all();
    frame(&mut rt, 3);
    assert!(
        rt.presented("query-clear").is_none(),
        "the clear chip goes away once the query is empty"
    );
}

#[test]
fn search_capsule_submit_chip_enter_and_focus_shortcut() {
    let env = TestEnv::new("capsule-submit");
    let mut shell = env.shell_with_posts(60);
    crate::app::setup(&mut shell, noop_waker());
    let mut rt = rune::Runtime::new(shell, view, (1280.0, 800.0), rune::Env::new(true, 1.0));
    rt.poll = Some(crate::app::poll);
    rt.on_key = Some(crate::app::on_key);
    rt.frame(0.0);
    frame(&mut rt, 3);

    rt.update(|shell, _| shell.query.text = "synthetic".to_owned());
    frame(&mut rt, 3);
    let (x, y) = rt.find("query").expect("the search field");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    frame(&mut rt, 2);
    assert_eq!(rt.presented_focus_key(), Some("query"));
    rt.key(rune::KeyEvent {
        key: rune::Key::Enter,
        mods: rune::Mods::default(),
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    while rt.state.grid.searching && Instant::now() < deadline {
        rt.frame(1.0 / 60.0);
    }
    frame(&mut rt, 3);
    assert_eq!(rt.state.grid.last_query, "synthetic", "Enter submits");
    assert_ne!(
        rt.presented_focus_key(),
        Some("query"),
        "Enter submit blurs the field"
    );

    rt.update(|shell, _| shell.query.text = "fixture".to_owned());
    frame(&mut rt, 3);
    let (chip, _) = rt.presented("search").expect("the search chip");
    let cx = chip[0] + chip[2] / 2.0;
    let cy = chip[1] + chip[3] / 2.0;
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    let deadline = Instant::now() + Duration::from_secs(5);
    while rt.state.grid.searching && Instant::now() < deadline {
        rt.frame(1.0 / 60.0);
    }
    frame(&mut rt, 3);
    assert_eq!(
        rt.state.grid.last_query, "fixture",
        "the search chip submits"
    );

    rt.key(rune::KeyEvent {
        key: rune::Key::Command('f'),
        mods: rune::Mods {
            cmd: true,
            ctrl: true,
            ..Default::default()
        },
    });
    frame(&mut rt, 3);
    assert_eq!(
        rt.presented_focus_key(),
        Some("query"),
        "Ctrl+F focuses the capsule field"
    );
    rt.key(rune::KeyEvent {
        key: rune::Key::Escape,
        mods: rune::Mods::default(),
    });
    frame(&mut rt, 3);
    assert_ne!(
        rt.presented_focus_key(),
        Some("query"),
        "Esc in the field blurs it"
    );
}

#[test]
fn search_capsule_narrow_back_chip_is_icon_only_and_fits() {
    let env = TestEnv::new("capsule-narrow-back");
    let mut shell = env.shell_with_posts(60);
    crate::app::setup(&mut shell, noop_waker());
    let mut rt = rune::Runtime::new(shell, view, (320.0, 844.0), rune::Env::new(true, 1.0));
    rt.poll = Some(crate::app::poll);
    rt.on_key = Some(crate::app::on_key);
    rt.frame(0.0);
    frame(&mut rt, 3);
    assert!(
        rt.find("search-back").is_none(),
        "no back chip without a stack"
    );

    rt.update(|shell, _| {
        shell.open_detail(0);
        shell.push_search("synthetic".to_owned());
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    while (rt.state.grid.searching || rt.state.post_count() == 0) && Instant::now() < deadline {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.state.search_stack.len(), 1);
    frame(&mut rt, 30);

    let (back, _) = rt
        .presented("search-back")
        .expect("the back chip shows when narrow");
    assert!(
        back[2] < 50.0,
        "the narrow back chip is icon-only: {back:?}"
    );
    let (capsule, _) = rt.presented("topbar-capsule").expect("the capsule");
    let (query, _) = rt.presented("query").expect("the search field");
    let (settings, _) = rt.presented("settings").expect("the settings gear");
    assert!(
        query[0] >= capsule[0] && query[0] + query[2] <= capsule[0] + capsule[2] + 0.5,
        "the field fits beside the back chip: {query:?} in {capsule:?}"
    );
    assert!(query[2] >= 40.0, "the field stays usable: {query:?}");
    assert!(
        settings[0] + settings[2] <= capsule[0] + capsule[2] + 0.5,
        "the gear fits inside the capsule: {settings:?}"
    );

    let cx = back[0] + back[2] / 2.0;
    let cy = back[1] + back[3] / 2.0;
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    frame(&mut rt, 5);
    assert_eq!(rt.state.search_stack.len(), 0, "the narrow back chip pops");
}

#[test]
fn search_capsule_avoids_the_titlebar_trailing_reserve() {
    let env = TestEnv::new("capsule-trailing");
    let mut rt = rune::Runtime::new(
        env.shell_with_posts(20),
        capsule_trailing_stage,
        (1600.0, 900.0),
        rune::Env::new(true, 1.0),
    );
    rt.frame(0.0);
    frame(&mut rt, 3);

    let (capsule, _) = rt.presented("topbar-capsule").expect("the capsule");
    assert!(
        capsule[0] + capsule[2] <= 1600.0 - 138.0 + 0.5,
        "the top-docked capsule clears the caption reserve: {capsule:?}"
    );
    assert!(
        (capsule[2] - 720.0).abs() <= 0.5,
        "the capsule still caps at 720 pt: {capsule:?}"
    );
    let (settings, _) = rt.presented("settings").expect("the settings gear");
    assert!(
        settings[0] + settings[2] <= capsule[0] + capsule[2] + 0.5,
        "the gear stays inside the capsule: {settings:?}"
    );

    rt.update(|shell, _| shell.toggle_bottom_ui());
    // The pin change morphs over frames; settle before measuring.
    rt.settle_all();
    frame(&mut rt, 3);
    let (capsule, _) = rt.presented("topbar-capsule").expect("the docked capsule");
    assert!(
        capsule[0] + capsule[2] <= 1600.0 - 138.0 + 0.5,
        "the bottom-docked capsule clears the caption reserve: {capsule:?}"
    );
    assert!(
        capsule[1] >= 900.0 - 68.0 - 0.5 && capsule[1] + capsule[3] <= 900.5,
        "the capsule docks to the bottom: {capsule:?}"
    );
}

#[test]
fn top_bar_and_detail_chrome_respect_the_safe_area() {
    let env = TestEnv::new("safe-area");
    let mut rt = rune::Runtime::new(
        env.shell_with_posts(20),
        view,
        (390.0, 844.0),
        rune::Env::new(true, 3.0),
    );
    rt.set_safe_area([24.0, 16.0, 34.0, 8.0]);
    rt.frame(0.0);

    let (bar, _) = rt.presented("topbar").expect("top bar");
    assert_eq!(bar, [8.0, 24.0, 390.0 - 8.0 - 16.0, 68.0]);

    rt.update(|s: &mut Shell, _| s.open_detail(0));
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
    // The enter scale transition shrinks the presented rect mid-flight;
    // settle it before measuring layout.
    rt.settle_all();
    rt.frame(1.0 / 60.0);
    let (area, _) = rt.presented("detail-area").expect("detail area");
    assert!(
        area[0].abs() < 0.5
            && area[1].abs() < 0.5
            && (area[2] - 390.0).abs() < 0.5
            && (area[3] - 844.0).abs() < 0.5,
        "the media area must span the full window: {area:?}"
    );
    let (tags, _) = rt.presented("detail-tags").expect("tags button");
    assert!(
        tags[1] + tags[3] <= 844.0 - 34.0 + 0.5,
        "the tags button runs under the navigation bar: {tags:?}"
    );
    let (back, _) = rt.presented("detail-back").expect("back button");
    assert!(
        back[0] >= 8.0 + 12.0 - 0.5 && back[1] >= 24.0 + 12.0 - 0.5,
        "the back button sits under the status bar or cutout: {back:?}"
    );
    let (next, _) = rt.presented("detail-next").expect("next button");
    assert!(
        next[0] + next[2] <= 390.0 - 16.0 - 12.0 + 0.5,
        "the next button runs into the right cutout: {next:?}"
    );

    rt.update(|s: &mut Shell, _| s.detail.sheet = true);
    rt.frame(1.0 / 60.0);
    // The sheet's enter slide offsets the presented rect mid-flight;
    // settle it before measuring layout (same as the detail area above).
    rt.settle_all();
    rt.frame(1.0 / 60.0);
    let (sheet, _) = rt.presented("detail-sheet").expect("detail sheet");
    assert!(
        sheet[0] >= 8.0 - 0.5 && sheet[0] + sheet[2] <= 390.0 - 16.0 + 0.5,
        "the sheet runs into a side cutout: {sheet:?}"
    );
    assert!(
        sheet[1] + sheet[3] <= 844.0 - 34.0 + 0.5,
        "the sheet runs under the navigation bar: {sheet:?}"
    );
}

#[test]
fn settings_panel_respects_the_safe_area() {
    let env = TestEnv::new("settings-safe");
    let mut rt = rune::Runtime::new(
        env.shell_with_posts(20),
        view,
        (390.0, 844.0),
        rune::Env::new(true, 3.0),
    );
    rt.set_safe_area([24.0, 0.0, 34.0, 0.0]);
    rt.update(|s: &mut Shell, _| s.open_settings());
    rt.frame(0.0);
    let (panel, _) = rt.presented("settings-panel").expect("settings panel");
    assert!(
        panel[1] >= 24.0 + 12.0 - 0.5,
        "the settings panel starts under the status bar: {panel:?}"
    );
}

#[test]
fn touch_swipe_scrolls_without_drag_to_scroll() {
    let env = TestEnv::new("touch-scroll");
    let mut rt = rune::Runtime::new(
        env.shell_with_posts(240),
        view,
        (390.0, 844.0),
        rune::Env::new(true, 3.0),
    );
    rt.frame(0.0);
    frame(&mut rt, 3);
    assert!(
        !rt.state.grid.drag.enabled.get(),
        "drag-to-scroll is a desktop opt-in, off by default"
    );

    rt.touch(1, TouchPhase::Started, 195.0, 600.0, 0.0);
    for i in 1..=6u32 {
        rt.touch(
            1,
            TouchPhase::Moved,
            195.0,
            600.0 - 40.0 * i as f32,
            f64::from(i) * 0.01,
        );
    }
    rt.touch(1, TouchPhase::Ended, 195.0, 360.0, 0.07);
    frame(&mut rt, 12);

    let (_, offset, _, _) = rt.state.test_grid_state();
    assert!(offset > 100.0, "swipe did not scroll the grid: offset {offset}");
}

#[test]
fn touch_swipe_still_scrolls_with_drag_to_scroll_on() {
    let env = TestEnv::new("touch-drag-scroll");
    let shell = env.shell_with_posts(240);
    shell.grid.drag.enabled.set(true);
    let mut rt = rune::Runtime::new(shell, view, (390.0, 844.0), rune::Env::new(true, 3.0));
    rt.frame(0.0);
    frame(&mut rt, 3);

    rt.touch(1, TouchPhase::Started, 195.0, 600.0, 0.0);
    for i in 1..=6u32 {
        rt.touch(
            1,
            TouchPhase::Moved,
            195.0,
            600.0 - 40.0 * i as f32,
            f64::from(i) * 0.01,
        );
    }
    rt.touch(1, TouchPhase::Ended, 195.0, 360.0, 0.07);
    frame(&mut rt, 12);

    let (_, offset, _, _) = rt.state.test_grid_state();
    assert!(offset > 100.0, "opt-in drag did not scroll: offset {offset}");
}

fn stack_page(
    ids: std::ops::RangeInclusive<u64>,
    page: u32,
    has_more: bool,
    cursor: Option<&str>,
) -> leafbooru_core::models::Page {
    let source = FixtureSource::new(240);
    let posts = ids
        .map(|id| {
            let mut post = source.post(id).expect("fixture post").clone();
            post.source_id = id.to_string();
            post
        })
        .collect();
    leafbooru_core::models::Page {
        posts,
        page,
        has_more,
        next_cursor: cursor.map(str::to_owned),
    }
}

/// Search A loaded by hand: query "cats", posts 1..=60 as page 2 with a
/// saved keyset cursor, scrolled part-way with an active tile.
fn shell_with_cats(env: &TestEnv) -> Shell {
    let mut shell = env.shell();
    let model = shell.model().expect("fixture model").clone();
    let generation = model.begin_search("cats");
    assert!(model.apply_page(
        generation,
        "cats".to_owned(),
        stack_page(1..=60, 2, true, Some("cursor-a")),
    ));
    shell.adopt_posts();
    shell.grid.viewport_width = 1280.0;
    shell.relayout();
    shell.grid.last_query = "cats".to_owned();
    shell.query.text = "cats".to_owned();
    shell.grid.offset.set(480.0);
    shell.grid.active.set(Some(3));
    shell
}

/// Land the page a `push_search`/`start_search` just requested, the way
/// poll would when its answer arrives.
fn land_top_page(
    shell: &mut Shell,
    query: &str,
    ids: std::ops::RangeInclusive<u64>,
    page: u32,
    has_more: bool,
    cursor: Option<&str>,
) {
    let model = shell.model().expect("fixture model").clone();
    let generation = model.search_gen();
    assert!(model.apply_page(
        generation,
        query.to_owned(),
        stack_page(ids, page, has_more, cursor),
    ));
    shell.adopt_posts();
    shell.relayout();
    shell.grid.searching = false;
}

#[test]
fn search_stack_tag_push_and_back_restores_frame() {
    let env = TestEnv::new("stack-restore");
    let mut shell = shell_with_cats(&env);
    let model = shell.model().expect("fixture model").clone();
    let a_posts = model.posts_snapshot();
    assert_eq!(a_posts.len(), 60);
    assert!(
        shell.grid.content_height.get() > 480.0,
        "the fixture grid is taller than the saved offset"
    );

    // Push A from the grid (no origin detail), search the tag as B.
    shell.push_search("synthetic".to_owned());
    assert_eq!(shell.search_stack.len(), 1, "the push stores a frame");
    assert!(
        shell.search_stack[0].return_to.is_none(),
        "a grid push carries no origin detail"
    );
    assert_eq!(shell.page, Page::Grid, "the push closes detail");
    assert_eq!(shell.grid.last_query, "synthetic");
    assert_eq!(model.query(), "synthetic");
    assert_eq!(shell.search_stack[0].core.query, "cats");
    assert_eq!(shell.search_stack[0].scroll_offset, 480.0);

    land_top_page(&mut shell, "synthetic", 101..=120, 0, false, None);
    assert_eq!(model.post_count(), 20);
    let gen_before_pop = model.search_gen();

    assert!(shell.pop_search_frame(), "back pops to A");
    assert_eq!(shell.search_stack.len(), 0);
    assert_eq!(shell.page, Page::Grid);
    assert_eq!(model.query(), "cats");
    assert_eq!(
        shell.query.text, "cats",
        "the capsule shows the restored query"
    );
    assert_eq!(shell.grid.last_query, "cats");
    assert_eq!(
        model.posts_snapshot(),
        a_posts,
        "A's posts come back exactly, with no refetch"
    );
    let tile_ids: Vec<u64> = shell
        .grid
        .tiles
        .borrow()
        .iter()
        .map(|tile| tile.id)
        .collect();
    assert_eq!(tile_ids, (1..=60).collect::<Vec<_>>());
    assert_eq!(
        shell.grid.offset.get(),
        480.0,
        "the scroll offset is restored"
    );
    assert_eq!(shell.grid.saved_grid_offset, 480.0);
    assert_eq!(
        shell.grid.active.get(),
        Some(3),
        "the active tile is restored"
    );
    assert_eq!(model.page(), 2);
    let next = model.next_page_query().expect("A resumes paging");
    assert_eq!(next.tags, "cats");
    assert_eq!(next.page, 3);
    assert_eq!(
        next.cursor.as_deref(),
        Some("cursor-a"),
        "paging resumes from A's saved cursor"
    );
    assert_eq!(
        model.search_gen(),
        gen_before_pop + 1,
        "restore bumps the generation once to stale B's in-flight work \
         and issues no new search"
    );
    assert!(
        !shell.grid.searching,
        "no search is running after a restore"
    );

    assert!(!shell.pop_search_frame(), "an empty stack does not pop");
    assert_eq!(model.query(), "cats");

    // Pushing the identical query is allowed.
    shell.push_search("cats".to_owned());
    assert_eq!(shell.search_stack.len(), 1);
    assert_eq!(shell.search_stack[0].core.query, "cats");
}

#[test]
fn search_stack_pop_after_resize_restores_the_anchor_post() {
    let env = TestEnv::new("stack-resize-pop");
    let mut shell = shell_with_cats(&env);
    shell.grid.viewport_height.set(800.0);
    let captured = layout::scroll_anchor(&shell.grid.tiles.borrow(), 480.0)
        .expect("the cats grid is laid out at 1280");

    shell.push_search("synthetic".to_owned());
    assert_eq!(shell.search_stack.len(), 1);
    assert_eq!(
        shell.search_stack[0].scroll_anchor.map(|anchor| anchor.id),
        Some(captured.id),
        "the frame captures the anchor post, not just pixels"
    );
    assert_eq!(shell.search_stack[0].scroll_offset, 480.0);
    land_top_page(&mut shell, "synthetic", 101..=120, 0, false, None);

    // Rotate the top frame's grid to a phone portrait width; the
    // pushed frame below still describes the old 1280 layout.
    shell.grid.viewport_width = 390.0;
    shell.grid.viewport_height.set(844.0);
    shell.relayout();
    shell.grid.restore_scroll_frames = 0;

    assert!(shell.pop_search_frame(), "back pops to cats");
    assert_eq!(shell.page, Page::Grid);
    assert_eq!(shell.query.text, "cats");
    let tiles = shell.grid.tiles.borrow();
    let tile = tiles
        .iter()
        .find(|tile| tile.id == captured.id)
        .expect("the anchor post is back");
    let offset = shell.grid.offset.get();
    assert!(
        tile.rect.y <= offset && offset < tile.rect.bottom(),
        "pop after rotation lands on post {} (offset {offset} in {:?}), not pixel 480",
        captured.id,
        tile.rect
    );
    let fraction = (offset - tile.rect.y) / tile.rect.height;
    assert!(
        (fraction - captured.fraction).abs() < 0.02,
        "the in-tile fraction survives push -> resize -> pop: {fraction} vs {}",
        captured.fraction
    );
    assert_eq!(
        shell.grid.saved_grid_anchor.map(|anchor| anchor.id),
        Some(captured.id),
        "the pending poll restore re-resolves the same anchor"
    );
}

#[test]
fn detail_close_after_resize_restores_the_anchor_post() {
    let env = TestEnv::new("detail-resize-close");
    let mut shell = shell_with_cats(&env);
    shell.grid.viewport_height.set(800.0);
    let captured = layout::scroll_anchor(&shell.grid.tiles.borrow(), 480.0).expect("the cats grid");
    shell.open_detail(5);
    assert_eq!(
        shell.grid.saved_grid_anchor.map(|anchor| anchor.id),
        Some(captured.id),
        "opening detail saves the anchor post"
    );

    // Rotation while detail is open: the grid remounts at the new
    // width on close and relayouts there (simulated by the width
    // setter + relayout the remount's on_layout would run).
    shell.grid.viewport_width = 390.0;
    shell.grid.viewport_height.set(844.0);
    shell.relayout();
    shell.close_detail();

    let target = shell.saved_scroll_target();
    let tiles = shell.grid.tiles.borrow();
    let tile = tiles
        .iter()
        .find(|tile| tile.id == captured.id)
        .expect("anchor back");
    assert!(
        tile.rect.y <= target && target < tile.rect.bottom(),
        "close-detail restore lands on post {} (target {target} in {:?})",
        captured.id,
        tile.rect
    );
}

#[test]
fn search_stack_push_from_detail_back_reopens_origin() {
    let env = TestEnv::new("stack-origin");
    let mut shell = shell_with_cats(&env);
    let model = shell.model().expect("fixture model").clone();
    let a_posts = model.posts_snapshot();

    // Tag tap with the sheet open on post 5 (id 6): the pushed frame
    // captures that origin; back reopens it instead of landing on A.
    shell.open_detail(5);
    shell.detail.sheet = true;
    let expected_anchor = layout::scroll_anchor(&shell.grid.tiles.borrow(), 480.0)
        .expect("the cats grid is laid out");
    shell.push_search("synthetic".to_owned());
    assert_eq!(shell.page, Page::Grid, "the push closes detail");
    let origin = shell.search_stack[0]
        .return_to
        .map(|origin| (origin.index, origin.id, origin.sheet));
    assert_eq!(origin, Some((5, 6, true)), "the origin is captured at push");
    assert_eq!(
        shell.search_stack[0].scroll_anchor,
        Some(expected_anchor),
        "a detail push captures the anchor from the saved grid offset"
    );
    land_top_page(&mut shell, "synthetic", 101..=120, 0, false, None);

    assert!(shell.pop_search_frame(), "back pops to A");
    assert_eq!(shell.search_stack.len(), 0, "the origin is consumed");
    assert_eq!(shell.page, Page::Detail, "back reopens the origin post");
    assert_eq!(shell.detail.index, 5);
    assert!(shell.detail.sheet, "the sheet flag is restored as captured");
    assert_eq!(
        model.post_at(shell.detail.index).expect("origin post").id,
        6,
        "the same post reopens"
    );
    assert_eq!(model.query(), "cats", "A's grid is restored underneath");
    assert_eq!(model.posts_snapshot(), a_posts);
    assert_eq!(shell.grid.saved_grid_offset, 480.0);

    shell.close_detail();
    assert_eq!(shell.page, Page::Grid);
    assert!(
        !shell.pop_search_frame(),
        "no second pop into the same origin"
    );

    // Sheet closed at push: the capture records the actual flag.
    shell.open_detail(2);
    assert!(
        !shell.detail.sheet,
        "a fresh open starts with the sheet closed"
    );
    shell.push_search("dogs".to_owned());
    let origin = shell.search_stack[0]
        .return_to
        .map(|origin| (origin.index, origin.id, origin.sheet));
    assert_eq!(origin, Some((2, 3, false)));
    land_top_page(&mut shell, "dogs", 101..=120, 0, false, None);
    assert!(shell.pop_search_frame());
    assert_eq!(shell.page, Page::Detail);
    assert_eq!(shell.detail.index, 2);
    assert!(!shell.detail.sheet, "the closed sheet stays closed");
}

#[test]
fn search_stack_typed_submit_replaces_current_frame() {
    let env = TestEnv::new("stack-replace");
    let mut shell = shell_with_cats(&env);
    assert_eq!(shell.search_stack.len(), 0);

    // Push from detail so the frame below carries an origin return.
    shell.open_detail(1);
    shell.detail.sheet = true;
    shell.push_search("dogs".to_owned());
    land_top_page(&mut shell, "dogs", 101..=120, 0, false, None);
    assert_eq!(shell.search_stack.len(), 1);
    assert!(
        shell.search_stack[0].return_to.is_some(),
        "the push from detail captured an origin"
    );

    shell.query.text = "birds".to_owned();
    shell.submit();
    assert_eq!(
        shell.search_stack.len(),
        1,
        "a typed submit replaces the top frame instead of pushing"
    );
    assert_eq!(shell.grid.last_query, "birds");
    let model = shell.model().expect("fixture model").clone();
    assert_eq!(model.query(), "birds");
    assert_eq!(
        shell.search_stack[0].core.query, "cats",
        "the frame below is untouched, so back still returns to it"
    );
    assert!(
        shell.search_stack[0].return_to.is_none(),
        "a typed submit clears the frame below's origin return: the \
         user took over, so back lands on that grid alone"
    );

    land_top_page(&mut shell, "birds", 201..=220, 0, false, None);
    assert!(shell.pop_search_frame(), "back pops to cats");
    assert_eq!(
        shell.page,
        Page::Grid,
        "with the return cleared, back lands on the grid, not the post"
    );
    assert_eq!(model.query(), "cats");
}

#[test]
fn tag_menu_add_and_exclude_replace_the_top_frame() {
    let env = TestEnv::new("tag-menu-stack");
    let mut shell = shell_with_cats(&env);
    let model = shell.model().expect("fixture model").clone();

    // Push from detail so the frame below carries an origin return.
    shell.open_detail(1);
    shell.detail.sheet = true;
    shell.push_search("dogs".to_owned());
    land_top_page(&mut shell, "dogs", 101..=120, 0, false, None);
    assert_eq!(shell.search_stack.len(), 1);
    assert!(
        shell.search_stack[0].return_to.is_some(),
        "the push from detail captured an origin"
    );

    // Add from a detail opened on the pushed frame: the live query is
    // mutated in place, no new frame, and the frame below loses its
    // origin return (the user took over, like a typed submit).
    shell.open_detail(0);
    shell.detail.sheet = true;
    assert_eq!(shell.grid.last_query, "dogs");
    assert!(shell.open_tag_menu("birds".to_owned()));
    let mut tx = rune::Tx::default();
    assert!(shell.apply_tag_menu_action(TagMenuAction::Add, &mut tx));
    assert_eq!(
        shell.search_stack.len(),
        1,
        "add replaces the top frame instead of pushing"
    );
    assert_eq!(shell.grid.last_query, "dogs birds");
    assert_eq!(model.query(), "dogs birds");
    assert_eq!(
        shell.search_stack[0].core.query, "cats",
        "the frame below is untouched, so back still returns to it"
    );
    assert!(
        shell.search_stack[0].return_to.is_none(),
        "add clears the frame below's origin return"
    );

    // Exclude does the same with the `-tag` shape.
    land_top_page(&mut shell, "dogs birds", 201..=220, 0, false, None);
    shell.open_detail(0);
    shell.detail.sheet = true;
    assert!(shell.open_tag_menu("fish".to_owned()));
    assert!(shell.apply_tag_menu_action(TagMenuAction::Exclude, &mut tx));
    assert_eq!(
        shell.search_stack.len(),
        1,
        "exclude also replaces in place"
    );
    assert_eq!(shell.grid.last_query, "dogs birds -fish");
    assert_eq!(model.query(), "dogs birds -fish");
    assert_eq!(shell.search_stack[0].core.query, "cats");
}

#[test]
fn search_stack_caps_at_16_and_evicts_oldest() {
    let env = TestEnv::new("stack-cap");
    let mut shell = shell_with_cats(&env);
    for i in 1..=17 {
        shell.push_search(format!("q{i}"));
    }
    assert_eq!(shell.search_stack.len(), 16, "the stack is capped at 16");
    assert_eq!(
        shell.search_stack[0].core.query, "q1",
        "the oldest frame (cats) was evicted from the bottom"
    );
    assert_eq!(shell.search_stack.last().unwrap().core.query, "q16");
    assert_eq!(
        shell.grid.last_query, "q17",
        "the live search is the last push"
    );
}

#[test]
fn search_stack_cleared_on_source_switch() {
    let env = TestEnv::new("stack-switch");
    let mut shell = shell_with_cats(&env);
    shell.push_search("dogs".to_owned());
    land_top_page(&mut shell, "dogs", 101..=120, 0, false, None);
    assert_eq!(shell.search_stack.len(), 1);

    hold_searches(&mut shell);
    shell.switch_source(SourceChoice::Gelbooru);
    let model = shell.model().expect("fixture model");
    assert_eq!(model.choice(), SourceChoice::Gelbooru);
    assert_eq!(
        shell.search_stack.len(),
        0,
        "a source switch clears the whole stack"
    );
    assert!(
        shell.grid.searching,
        "the guest search for the new source runs"
    );
    assert!(!shell.pop_search_frame(), "nothing is left to pop");
}

#[test]
fn search_stack_detail_round_trip_keeps_top_frame() {
    let env = TestEnv::new("stack-detail");
    let mut shell = shell_with_cats(&env);
    let model = shell.model().expect("fixture model").clone();

    shell.open_detail(0);
    shell.query.text = "synthetic".to_owned();
    shell.push_search("synthetic".to_owned());
    land_top_page(&mut shell, "synthetic", 101..=120, 0, false, None);
    assert_eq!(shell.search_stack.len(), 1);

    shell.open_detail(0);
    assert_eq!(shell.page, Page::Detail);
    assert_eq!(
        shell.search_stack.len(),
        1,
        "opening detail belongs to the top frame"
    );
    shell.close_detail();
    assert_eq!(shell.page, Page::Grid);
    assert_eq!(
        shell.search_stack.len(),
        1,
        "closing detail does not pop the stack"
    );
    assert_eq!(model.query(), "synthetic", "still on B after detail closes");
    assert_eq!(model.post_count(), 20);

    assert!(shell.pop_search_frame(), "back from B's grid pops to A");
    assert_eq!(model.query(), "cats");
    assert_eq!(model.post_count(), 60);
}

fn follow_runtime(name: &str, count: usize) -> (TestEnv, rune::Runtime<Shell>) {
    let env = TestEnv::new(name);
    let mut shell = env.shell_with_posts(count);
    shell.grid.viewport_width = 1280.0;
    shell.relayout();
    let mut rt = rune::Runtime::new(
        shell,
        view,
        (1280.0, 800.0),
        rune::Env::new(true, 1.0),
    );
    rt.poll = Some(crate::app::poll);
    rt.on_key = Some(crate::app::on_key);
    frame(&mut rt, 3);
    (env, rt)
}

/// The offset `close_detail` restores for `index`: tile top just below the
/// floating chrome (`tile_top - top_inset`).
fn expected_follow_offset(shell: &Shell, index: usize) -> f32 {
    let tiles = shell.grid.tiles.borrow();
    (tiles[index].rect.y - shell.grid.spec.top_inset).max(0.0)
}

fn assert_tile_visible_after_restore(shell: &Shell, index: usize) {
    let offset = shell.grid.offset.get();
    let tiles = shell.grid.tiles.borrow();
    let screen_top = tiles[index].rect.y - offset;
    assert!(
        screen_top >= shell.grid.spec.top_inset - 0.5
            && screen_top < shell.grid.viewport_height.get(),
        "post {index} lands in view: screen top {screen_top} at offset {offset} \
         (inset {}, viewport {})",
        shell.grid.spec.top_inset,
        shell.grid.viewport_height.get()
    );
}

#[test]
fn detail_chevron_paging_then_close_follows_grid_and_highlights() {
    let (_env, mut rt) = follow_runtime("follow-chevron", 60);
    rt.update(|shell, _| shell.open_detail(0));
    frame(&mut rt, 2);

    // Chevron path: step one post at a time, letting each settle land.
    for _ in 0..5 {
        rt.update(|shell, _| shell.step_detail(1));
        frame(&mut rt, 40);
    }
    assert_eq!(rt.state.detail.index, 5, "paging stopped at post 5");
    let expected = expected_follow_offset(&rt.state, 5);
    assert!(
        (rt.state.grid.saved_grid_offset - expected).abs() < 0.5,
        "live follow moved the saved offset to post 5: {} vs {expected}",
        rt.state.grid.saved_grid_offset
    );
    let post5 = rt
        .state
        .model()
        .and_then(|model| model.post_at(5))
        .expect("post 5")
        .id;

    // Back (Esc) closes: poll restores the followed offset and the tile
    // the user left carries the brief ring.
    rt.key(rune::KeyEvent {
        key: rune::Key::Escape,
        mods: rune::Mods::default(),
    });
    frame(&mut rt, 6);
    assert_eq!(rt.state.page, Page::Grid, "Esc closed detail");
    assert!(
        (rt.state.grid.offset.get() - expected).abs() < 0.5,
        "restored offset follows post 5: {} vs {expected}",
        rt.state.grid.offset.get()
    );
    assert_tile_visible_after_restore(&rt.state, 5);
    assert_eq!(rt.state.grid.highlight_id.get(), Some(post5));
    assert!(
        rt.find("return-highlight-ring").is_some(),
        "the left post's tile shows the return ring"
    );
    assert!(
        rt.find("return-highlight-halo").is_some(),
        "the dark outer edge mounts with the ring"
    );

    // The ring expires on the poll clock (0.9 s hold + 0.6 s fade).
    frame(&mut rt, 150);
    assert_eq!(rt.state.grid.highlight_id.get(), None, "highlight expired");
    assert!(
        rt.find("return-highlight-ring").is_none(),
        "the ring unmounts after its fade"
    );
}

#[test]
fn detail_swipe_then_dismiss_fling_close_follows_grid() {
    let (_env, mut rt) = follow_runtime("follow-dismiss", 60);
    rt.update(|shell, _| shell.open_detail(0));
    frame(&mut rt, 2);

    // Swipe path: two horizontal swipes page forward.
    for expected_index in [1usize, 2] {
        rt.pointer_down(640.0, 400.0);
        rt.frame(1.0 / 60.0);
        rt.pointer_move(500.0, 400.0);
        rt.frame(1.0 / 60.0);
        rt.pointer_move(300.0, 400.0);
        rt.frame(1.0 / 60.0);
        rt.pointer_up(300.0, 400.0);
        frame(&mut rt, 60);
        assert_eq!(
            rt.state.detail.index, expected_index,
            "the swipe paged to {expected_index}"
        );
    }
    let expected = expected_follow_offset(&rt.state, 2);
    let post2 = rt
        .state
        .model()
        .and_then(|model| model.post_at(2))
        .expect("post 2")
        .id;

    // A fast vertical flick dismisses: that close follows too.
    rt.pointer_down(640.0, 400.0);
    rt.frame(1.0 / 60.0);
    rt.pointer_move(640.0, 470.0);
    rt.frame(1.0 / 60.0);
    rt.pointer_up(640.0, 470.0);
    frame(&mut rt, 40);
    assert_eq!(rt.state.page, Page::Grid, "the flick dismissed detail");
    assert!(
        (rt.state.grid.offset.get() - expected).abs() < 0.5,
        "dismiss close follows post 2: {} vs {expected}",
        rt.state.grid.offset.get()
    );
    assert_tile_visible_after_restore(&rt.state, 2);
    assert_eq!(rt.state.grid.highlight_id.get(), Some(post2));
}

#[test]
fn detail_close_without_paging_keeps_offset_and_expires_highlight() {
    let env = TestEnv::new("follow-no-paging");
    let mut shell = shell_with_cats(&env);
    assert_eq!(shell.grid.offset.get(), 480.0);

    shell.open_detail(0);
    shell.close_detail_at(5.0);
    assert_eq!(shell.page, Page::Grid);
    assert_eq!(
        shell.grid.saved_grid_offset, 480.0,
        "an unmoved close leaves the grid where it was"
    );
    let post0 = shell
        .model()
        .and_then(|model| model.post_at(0))
        .expect("post 0")
        .id;
    assert_eq!(shell.grid.highlight_id.get(), Some(post0));

    let mut tx = rune::Tx::default();
    assert!(
        !shell.poll_return_highlight(5.3, &mut tx),
        "still inside the hold at +0.3 s"
    );
    assert!(
        !shell.poll_return_highlight(5.85, &mut tx),
        "still held at +0.85 s (0.9 s hold)"
    );
    assert!(
        shell.poll_return_highlight(5.95, &mut tx),
        "expired at +0.95 s"
    );
    assert_eq!(shell.grid.highlight_id.get(), None);
}

#[test]
fn tag_push_from_paged_detail_keeps_pre_open_frame_scroll() {
    let env = TestEnv::new("follow-tag-push");
    let mut shell = shell_with_cats(&env);

    // Page in detail: live follow moves the saved offset...
    shell.open_detail(0);
    shell.jump_detail(5);
    assert_eq!(shell.detail.index, 5);
    let followed = expected_follow_offset(&shell, 5);
    assert!(
        (shell.grid.saved_grid_offset - followed).abs() < 0.5 && followed != 480.0,
        "live follow moved the saved offset off the open position"
    );

    // ...but a tag push snapshots the pre-open grid (480), captures the
    // current post as the origin, and sets no highlight.
    shell.push_search("synthetic".to_owned());
    assert_eq!(shell.page, Page::Grid, "the push closes detail");
    assert_eq!(
        shell.search_stack[0].scroll_offset, 480.0,
        "the frame keeps the pre-open scroll, not the followed one"
    );
    let origin = shell.search_stack[0]
        .return_to
        .map(|origin| (origin.index, origin.id, origin.sheet));
    assert_eq!(origin, Some((5, 6, false)), "the origin is the paged-to post");
    assert_eq!(
        shell.grid.highlight_id.get(),
        None,
        "the tag-push close sets no return ring"
    );

    // Back reopens the origin detail over the frame's restored scroll;
    // closing it without further paging leaves that scroll alone.
    land_top_page(&mut shell, "synthetic", 101..=120, 0, false, None);
    assert!(shell.pop_search_frame(), "back pops to A and its origin");
    assert_eq!(shell.page, Page::Detail);
    assert_eq!(shell.detail.index, 5);
    assert_eq!(shell.grid.saved_grid_offset, 480.0);
    shell.close_detail_at(9.0);
    assert_eq!(
        shell.grid.saved_grid_offset, 480.0,
        "closing the reopened origin unmoved does not fight the frame restore"
    );
    assert_eq!(shell.grid.highlight_id.get(), Some(6));
}

#[test]
fn detail_close_under_reduced_motion_rings_statically_and_expires() {
    let (_env, mut rt) = follow_runtime("follow-reduced", 60);
    rt.set_system_reduced_motion(true);
    frame(&mut rt, 2);
    rt.update(|shell, _| shell.open_detail(0));
    frame(&mut rt, 2);
    for _ in 0..2 {
        rt.update(|shell, _| shell.step_detail(1));
        frame(&mut rt, 40);
    }
    assert_eq!(rt.state.detail.index, 2);
    rt.update(|shell, tx| {
        let now = tx.clock();
        shell.close_detail_at(now);
    });
    frame(&mut rt, 6);
    assert_eq!(rt.state.page, Page::Grid);
    assert!(
        rt.find("return-highlight-ring").is_some(),
        "reduced motion still identifies the left tile (static ring)"
    );
    // Past the page crossfade (ancestors included in the sampled
    // opacity) the static ring sits at full strength inside the hold.
    frame(&mut rt, 24);
    let ring = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("return-highlight-ring"))
        .expect("the static ring");
    assert!(
        ring.opacity > 0.99,
        "reduced-motion ring is settled and static, opacity {}",
        ring.opacity
    );
    frame(&mut rt, 120);
    assert_eq!(rt.state.grid.highlight_id.get(), None, "the ring expires");
    assert!(rt.find("return-highlight-ring").is_none());
}

#[test]
fn return_highlight_ring_fades_in_holds_and_decays() {
    let (_env, mut rt) = follow_runtime("highlight-curve", 60);
    rt.update(|shell, _| shell.open_detail(0));
    frame(&mut rt, 2);
    rt.update(|shell, tx| {
        let now = tx.clock();
        shell.close_detail_at(now);
    });
    let ring_opacity = |rt: &rune::Runtime<Shell>| {
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("return-highlight-ring"))
            .map(|e| e.opacity)
    };

    // Full strength inside the 0.9 s hold, halo alongside.
    frame(&mut rt, 18);
    let held = ring_opacity(&rt).expect("the ring is up during the hold");
    assert!(held > 0.99, "ring at full strength mid-hold: {held}");
    assert!(
        rt.find("return-highlight-halo").is_some(),
        "the dark outer edge is up with the ring"
    );

    // Past expiry (0.9 s) the exit fade is decaying: presented but fading.
    frame(&mut rt, 45);
    let decaying = ring_opacity(&rt).expect("the ring still presents while fading out");
    assert!(
        (0.05..0.95).contains(&decaying),
        "ring decaying after expiry: {decaying}"
    );

    // Gone once the 0.6 s exit completes; poll state cleared.
    frame(&mut rt, 60);
    assert!(
        ring_opacity(&rt).is_none(),
        "the ring unmounts after its fade"
    );
    assert!(rt.find("return-highlight-halo").is_none());
    assert_eq!(rt.state.grid.highlight_id.get(), None, "highlight expired");
}

#[test]
fn search_stack_esc_pops_one_frame_and_back_chip_restores() {
    let env = TestEnv::new("stack-esc");
    let mut shell = env.shell_with_posts(60);
    let model = shell.model().expect("fixture model").clone();
    crate::app::setup(&mut shell, noop_waker());
    let mut rt = rune::Runtime::new(shell, view, (1280.0, 800.0), rune::Env::new(true, 1.0));
    rt.poll = Some(crate::app::poll);
    rt.on_key = Some(crate::app::on_key);
    rt.frame(0.0);
    frame(&mut rt, 3);
    assert!(
        rt.find("search-back").is_none(),
        "no chip at the bottom frame"
    );

    // Scroll A part-way, then tag-push B and C from detail, letting each
    // real search land through poll.
    rt.update(|_shell, tx| tx.scroll_to_instant("grid-scroll", 0.0, 480.0));
    frame(&mut rt, 3);
    let land = |rt: &mut rune::Runtime<Shell>| {
        let deadline = Instant::now() + Duration::from_secs(5);
        while (rt.state.grid.searching || rt.state.post_count() == 0) && Instant::now() < deadline {
            rt.frame(1.0 / 60.0);
        }
        assert!(!rt.state.grid.searching, "the pushed search landed");
    };
    rt.update(|shell, _| {
        shell.open_detail(0);
        shell.detail.sheet = true;
        shell.push_search("synthetic".to_owned());
    });
    land(&mut rt);
    assert_eq!(rt.state.search_stack.len(), 1);
    assert_eq!(rt.state.post_count(), 20, "the page-size first page of B");
    assert!(
        rt.find("search-back").is_some(),
        "the chip shows above the bottom"
    );

    rt.update(|shell, _| {
        shell.open_detail(0);
        shell.detail.sheet = true;
        shell.push_search("fixture".to_owned());
    });
    land(&mut rt);
    assert_eq!(rt.state.search_stack.len(), 2);

    let escape = || rune::KeyEvent {
        key: rune::Key::Escape,
        mods: rune::Mods::default(),
    };
    // Grid-focused Escape pops exactly one frame (to B, not through to
    // A) and, because C was pushed from B's detail with the sheet open,
    // reopens that detail instead of landing on B's grid.
    rt.update(|_shell, tx| tx.focus("grid-scroll", false));
    frame(&mut rt, 2);
    rt.key(escape());
    frame(&mut rt, 3);
    assert_eq!(rt.state.search_stack.len(), 1, "one Escape pops one frame");
    assert_eq!(rt.state.grid.last_query, "synthetic", "back on B");
    assert_eq!(rt.state.post_count(), 20);
    assert_eq!(rt.state.page, Page::Detail, "B's origin detail reopens");
    assert_eq!(rt.state.detail.index, 0);
    assert!(rt.state.detail.sheet, "with the sheet as captured");

    // Unfocused Escape reaches app on_key (the Android system-back
    // path). In detail it keeps its one-press precedence — sheet first,
    // then close — and only the next press pops to A, reopening A's
    // origin detail (also sheet-open). No press loops into an origin:
    // each return fires once, consumed with its frame.
    rt.update(|_shell, tx| tx.blur());
    frame(&mut rt, 2);
    rt.key(escape());
    frame(&mut rt, 3);
    assert_eq!(
        rt.state.page,
        Page::Detail,
        "the first press closes the sheet only"
    );
    assert!(!rt.state.detail.sheet);
    assert_eq!(rt.state.search_stack.len(), 1, "no pop yet");
    rt.key(escape());
    frame(&mut rt, 3);
    assert_eq!(rt.state.page, Page::Grid, "the second press closes detail");
    assert_eq!(rt.state.grid.last_query, "synthetic", "still on B's grid");
    assert_eq!(rt.state.search_stack.len(), 1);
    rt.key(escape());
    frame(&mut rt, 10);
    assert_eq!(rt.state.search_stack.len(), 0);
    assert_eq!(rt.state.grid.last_query, "", "back on A");
    assert_eq!(rt.state.post_count(), 60, "A's posts are back, no refetch");
    assert_eq!(rt.state.page, Page::Detail, "A's origin detail reopens");
    assert!(rt.state.detail.sheet, "with the sheet as captured");
    let generation = model.search_gen();
    frame(&mut rt, 10);
    assert_eq!(
        model.search_gen(),
        generation,
        "the restore issued no search of its own"
    );

    // Closing that detail (sheet press, then close) lands on A's grid
    // with its scroll restored and no back chip left.
    rt.key(escape());
    frame(&mut rt, 3);
    assert_eq!(rt.state.page, Page::Detail, "the sheet closes first");
    rt.key(escape());
    frame(&mut rt, 10);
    assert_eq!(rt.state.page, Page::Grid);
    assert!(rt.find("search-back").is_none());
    let offset = rt.state.grid.offset.get();
    assert!(
        (offset - 480.0).abs() < 1.0,
        "A's scroll offset is restored: {offset}"
    );

    // The visible chip pops too.
    rt.update(|shell, _| shell.push_search("fixture".to_owned()));
    land(&mut rt);
    assert_eq!(rt.state.search_stack.len(), 1);
    // Settle first: inserting the chip re-layouts the capsule and drawn
    // rects lag layout while the retained layer morphs (the search chip's
    // presented rect can still overlap the back chip's for a few frames).
    frame(&mut rt, 30);
    let (rect, _) = rt.presented("search-back").expect("the back chip shows");
    if let Some((search_rect, _)) = rt.presented("search") {
        assert!(
            search_rect[0] >= rect[0] + rect[2] - 0.5,
            "settled capsule chips must not overlap: back {rect:?} search {search_rect:?}"
        );
    }
    rt.pointer_down(rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0);
    rt.pointer_up(rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0);
    frame(&mut rt, 5);
    assert_eq!(rt.state.search_stack.len(), 0, "the chip pops the frame");
    assert_eq!(rt.state.post_count(), 60, "the chip restored A");
    assert_eq!(rt.state.grid.last_query, "");
}

#[test]
fn search_stack_back_chip_fits_compact_width() {
    let env = TestEnv::new("stack-compact");
    let mut shell = env.shell_with_posts(60);
    crate::app::setup(&mut shell, noop_waker());
    let mut rt = rune::Runtime::new(shell, view, (390.0, 844.0), rune::Env::new(true, 3.0));
    rt.poll = Some(crate::app::poll);
    rt.on_key = Some(crate::app::on_key);
    rt.frame(0.0);
    frame(&mut rt, 3);
    assert!(rt.find("search-back").is_none());

    rt.update(|shell, _| {
        shell.open_detail(0);
        shell.push_search("synthetic".to_owned());
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    while (rt.state.grid.searching || rt.state.post_count() == 0) && Instant::now() < deadline {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.state.search_stack.len(), 1);
    // The chip mounted with the push; let the row layout settle before
    // reading rects (retained layout morphs over a few frames).
    frame(&mut rt, 30);
    let (back, _) = rt
        .presented("search-back")
        .expect("the chip shows when compact");
    assert!(
        back[0] >= 0.0 && back[0] + back[2] <= 390.0 && back[1] + back[3] <= 844.0,
        "the chip fits a phone-width window: {back:?}"
    );
    let (query, _) = rt.presented("query").expect("the search field still shows");
    assert!(
        query[0] >= back[0] + back[2] && query[0] + query[2] <= 390.0 + 0.5,
        "the search field fits beside the chip: {query:?} after {back:?}"
    );

    rt.pointer_down(back[0] + back[2] / 2.0, back[1] + back[3] / 2.0);
    rt.pointer_up(back[0] + back[2] / 2.0, back[1] + back[3] / 2.0);
    frame(&mut rt, 5);
    assert_eq!(rt.state.search_stack.len(), 0, "the compact chip pops");
    assert_eq!(rt.state.post_count(), 60, "the compact chip restored A");
}

#[test]
fn search_stack_content_anim_transition_directions() {
    let fwd = ContentAnim::Forward.transition();
    assert!(
        fwd.insertion.offset.x > 0.0 && fwd.removal.offset.x < 0.0,
        "forward enters from the trailing side and exits leading: {fwd:?}"
    );
    assert_eq!(fwd.insertion.opacity, 0.0, "the incoming content fades in");
    let back = ContentAnim::Backward.transition();
    assert!(
        back.insertion.offset.x < 0.0 && back.removal.offset.x > 0.0,
        "backward is the mirror image: {back:?}"
    );
    assert_eq!(back.insertion.opacity, 0.0);
}

#[test]
fn search_stack_content_animates_on_push_landing_and_pop() {
    let env = TestEnv::new("stack-anim");
    let mut shell = env.shell_with_posts(60);
    crate::app::setup(&mut shell, noop_waker());
    let mut rt = rune::Runtime::new(shell, view, (1280.0, 800.0), rune::Env::new(true, 1.0));
    rt.poll = Some(crate::app::poll);
    rt.on_key = Some(crate::app::on_key);
    rt.frame(0.0);
    frame(&mut rt, 90);

    let content_key = |rt: &rune::Runtime<Shell>| {
        format!(
            "grid-content-{}-{}",
            rt.state.grid.content_epoch,
            rt.state.grid.content_dir.tag()
        )
    };
    let content_opacity = |rt: &rune::Runtime<Shell>| {
        let key = content_key(rt);
        rt.elements()
            .iter()
            .find(|element| element.key.as_deref() == Some(key.as_str()))
            .map(|element| element.opacity)
    };
    assert_eq!(rt.state.grid.content_epoch, 0);
    assert_eq!(
        content_opacity(&rt),
        Some(1.0),
        "the first content is settled"
    );

    // Push from the grid: armed at request, bumped only when the pushed
    // page lands, and the rekeyed content actually enters below opacity 1.
    rt.update(|shell, _| shell.push_search("synthetic".to_owned()));
    assert_eq!(
        rt.state.grid.pending_content_anim,
        Some(ContentAnim::Forward),
        "the push arms the animation"
    );
    assert_eq!(rt.state.grid.content_epoch, 0, "no bump before landing");
    let mut min_opacity: f32 = 1.0;
    for _ in 0..240 {
        rt.frame(1.0 / 120.0);
        if rt.state.grid.content_epoch == 1 {
            if let Some(opacity) = content_opacity(&rt) {
                min_opacity = min_opacity.min(opacity);
            }
        }
        if !rt.state.grid.searching && rt.state.grid.content_epoch == 1 {
            break;
        }
    }
    assert_eq!(
        rt.state.grid.content_epoch, 1,
        "the landing bumps the epoch"
    );
    assert_eq!(rt.state.grid.content_dir, ContentAnim::Forward);
    assert_eq!(rt.state.grid.pending_content_anim, None);
    frame(&mut rt, 90);
    assert_eq!(content_opacity(&rt), Some(1.0), "the entrance settles");
    assert!(
        min_opacity < 0.99,
        "the pushed content fades/slides in (min opacity {min_opacity})"
    );

    // Pop back to the grid frame (a grid push has no origin): the
    // mirrored transition plays on the restored content.
    rt.update(|_shell, tx| tx.blur());
    frame(&mut rt, 2);
    rt.key(rune::KeyEvent {
        key: rune::Key::Escape,
        mods: rune::Mods::default(),
    });
    min_opacity = 1.0;
    for _ in 0..240 {
        rt.frame(1.0 / 120.0);
        if rt.state.grid.content_epoch == 2 {
            if let Some(opacity) = content_opacity(&rt) {
                min_opacity = min_opacity.min(opacity);
            }
            if opacity_is_settled(&rt, &content_key) {
                break;
            }
        }
    }
    assert_eq!(rt.state.search_stack.len(), 0, "the pop consumed the frame");
    assert_eq!(rt.state.post_count(), 60, "A's posts are back");
    assert_eq!(rt.state.grid.content_epoch, 2, "the pop bumps the epoch");
    assert_eq!(rt.state.grid.content_dir, ContentAnim::Backward);
    assert!(
        min_opacity < 0.99,
        "the popped content fades/slides in (min opacity {min_opacity})"
    );
    frame(&mut rt, 90);
    assert_eq!(content_opacity(&rt), Some(1.0), "the entrance settles");

    // A plain (non-stack) search landing does not bump: only push, typed
    // replace and pop are content-change events.
    rt.update(|shell, _| shell.start_search("fixture".to_owned()));
    let deadline = Instant::now() + Duration::from_secs(5);
    while rt.state.grid.searching && Instant::now() < deadline {
        rt.frame(1.0 / 60.0);
    }
    frame(&mut rt, 10);
    assert_eq!(
        rt.state.grid.content_epoch, 2,
        "a non-stack search landing leaves the epoch alone"
    );
}

#[test]
fn search_stack_content_does_not_animate_on_detail_close() {
    let env = TestEnv::new("stack-anim-detail-close");
    let mut shell = env.shell_with_posts(60);
    crate::app::setup(&mut shell, noop_waker());
    let mut rt = rune::Runtime::new(shell, view, (1280.0, 800.0), rune::Env::new(true, 1.0));
    rt.poll = Some(crate::app::poll);
    rt.on_key = Some(crate::app::on_key);
    rt.frame(0.0);
    frame(&mut rt, 90);

    let content = |rt: &rune::Runtime<Shell>| {
        let key = format!(
            "grid-content-{}-{}",
            rt.state.grid.content_epoch,
            rt.state.grid.content_dir.tag()
        );
        rt.elements()
            .into_iter()
            .find(|element| element.key.as_deref() == Some(key.as_str()) && !element.exiting)
    };
    let settled = content(&rt).expect("grid content is settled");
    assert_eq!(settled.opacity, 1.0, "the grid starts settled");
    let epoch = rt.state.grid.content_epoch;

    // Open a post and let the grid fully unmount under detail (its page
    // exit completes long before 90 frames), so closing remounts it.
    rt.update(|shell: &mut Shell, _| shell.open_detail(0));
    frame(&mut rt, 90);
    assert_eq!(rt.state.page, Page::Detail, "detail opened");
    assert!(
        content(&rt).is_none(),
        "the grid subtree is unmounted while detail is open"
    );
    assert_eq!(
        rt.state.grid.content_epoch, epoch,
        "opening detail is not a search-content change"
    );

    // Back out (Escape, the desktop path). The page crossfade (the `root`
    // opacity enter) is the only animation closing detail may play: the
    // remounted grid content must neither slide (+/-20 pt) nor fade in on
    // its own, so its presented x-offset from target and its opacity gap
    // behind the root's enter stay at zero across the crossfade.
    rt.key(rune::KeyEvent {
        key: rune::Key::Escape,
        mods: rune::Mods::default(),
    });
    let mut first: Option<(f32, f32, f32)> = None;
    let mut max_x_offset: f32 = 0.0;
    let mut max_opacity_gap: f32 = 0.0;
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
        let elements = rt.elements();
        let Some(el) = elements.iter().find(|element| {
            element.key.as_deref()
                == Some(
                    format!(
                        "grid-content-{}-{}",
                        rt.state.grid.content_epoch,
                        rt.state.grid.content_dir.tag()
                    )
                    .as_str(),
                ) && !element.exiting
        }) else {
            continue;
        };
        let root_opacity = elements
            .iter()
            .find(|element| element.key.as_deref() == Some("root"))
            .map(|element| element.opacity)
            .unwrap_or(1.0);
        let x_offset = el.rect[0] - el.target[0];
        if first.is_none() {
            first = Some((x_offset, el.opacity, root_opacity));
        }
        max_x_offset = max_x_offset.max(x_offset.abs());
        max_opacity_gap = max_opacity_gap.max(root_opacity - el.opacity);
    }
    assert_eq!(rt.state.page, Page::Grid, "Escape closed detail");
    assert_eq!(
        rt.state.grid.content_epoch, epoch,
        "closing detail does not bump the content epoch"
    );
    assert!(
        max_x_offset < 0.5,
        "detail close must not slide the grid content in \
         (first frame offset/opacity/root = {first:?}, max |x offset| {max_x_offset})"
    );
    assert!(
        max_opacity_gap < 0.02,
        "grid content must not fade in on detail close beyond the page \
         crossfade (first frame offset/opacity/root = {first:?}, \
         max root-opacity gap {max_opacity_gap})"
    );
    frame(&mut rt, 90);
    assert_eq!(
        content(&rt).expect("grid content remounted").opacity,
        1.0,
        "the grid settles whole after detail closes"
    );
}

fn tile_card_radii(rt: &rune::Runtime<Shell>) -> Vec<f32> {
    rt.elements()
        .iter()
        .filter(|element| !element.exiting)
        .filter(|element| {
            element.key.as_deref().is_some_and(|key| {
                let parts: Vec<&str> = key.strip_prefix("tile-").unwrap_or("").split('-').collect();
                parts.len() >= 2
                    && parts[..2]
                        .iter()
                        .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
            })
        })
        .map(|element| element.radius)
        .collect()
}

fn overlay_texts(rt: &rune::Runtime<Shell>) -> Vec<String> {
    rt.elements()
        .iter()
        .filter(|element| !element.exiting)
        .filter_map(|element| element.text.as_deref())
        .filter(|text| text.contains("KB") || text.contains("series_") || text.contains("artist_"))
        .map(str::to_owned)
        .collect()
}

#[test]
fn tile_overlays_and_rounded_tiles_toggle_rendering_and_persist() {
    let env = TestEnv::new("overlay-rounding-toggles");
    let mut rt = rune::Runtime::new(
        env.shell_with_posts(20),
        view,
        (1280.0, 800.0),
        rune::Env::new(true, 1.0),
    );
    frame(&mut rt, 5);

    assert!(rt.state.tile_overlays(), "overlays default on");
    assert!(rt.state.rounded_tiles(), "rounded tiles default on");
    assert!(
        !overlay_texts(&rt).is_empty(),
        "fixture tiles paint overlay texts by default: {:?}",
        overlay_texts(&rt)
    );
    let radii = tile_card_radii(&rt);
    assert!(!radii.is_empty(), "tile cards are mounted");
    assert!(
        radii.iter().all(|radius| (radius - 10.0).abs() < 0.01),
        "tile cards default to radius 10: {radii:?}"
    );

    rt.update(|shell, _| {
        shell.toggle_tile_overlays();
        shell.toggle_rounded_tiles();
    });
    frame(&mut rt, 90);

    assert!(!rt.state.tile_overlays());
    assert!(!rt.state.rounded_tiles());
    assert!(
        rt.state.grid.no_overlays.get(),
        "overlay suppression cell set"
    );
    assert!(!rt.state.grid.rounded_tiles.get());
    assert!(
        overlay_texts(&rt).is_empty(),
        "overlays off paints no overlay chip/badge texts: {:?}",
        overlay_texts(&rt)
    );
    let radii = tile_card_radii(&rt);
    assert!(
        !radii.is_empty(),
        "tile cards stay mounted with overlays off"
    );
    assert!(
        radii.iter().all(|radius| radius.abs() < 0.01),
        "square tiles report radius 0: {radii:?}"
    );
    {
        let model = rt.state.model().expect("model").clone();
        model.flush_settings();
        let loaded = load_settings_from(&env.config_path());
        assert!(!loaded.tile_overlays, "overlay toggle persists");
        assert!(!loaded.rounded_tiles, "rounding toggle persists");
    }

    rt.update(|shell, _| {
        shell.toggle_tile_overlays();
        shell.toggle_rounded_tiles();
    });
    frame(&mut rt, 90);
    assert!(rt.state.tile_overlays());
    assert!(rt.state.rounded_tiles());
    assert!(
        !overlay_texts(&rt).is_empty(),
        "toggling back on repaints overlay texts"
    );
    let radii = tile_card_radii(&rt);
    assert!(
        radii.iter().all(|radius| (radius - 10.0).abs() < 0.01),
        "toggling back on restores radius 10: {radii:?}"
    );
}

#[test]
fn tile_opens_with_overlays_off_and_square_corners() {
    let env = TestEnv::new("overlay-rounding-open");
    let mut shell = env.shell_with_posts(20);
    shell.toggle_tile_overlays();
    shell.toggle_rounded_tiles();
    let mut rt = rune::Runtime::new(shell, view, (1280.0, 800.0), rune::Env::new(true, 1.0));
    frame(&mut rt, 5);
    assert!(overlay_texts(&rt).is_empty(), "no overlay texts staged");

    let tile_key = rt
        .state
        .test_item_keys()
        .into_iter()
        .next()
        .expect("a tile is mounted");
    let (rect, _) = rt.presented(&tile_key).expect("tile is presented");
    let (cx, cy) = (rect[0] + rect[2] / 2.0, rect[1] + rect[3] / 2.0);
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    frame(&mut rt, 10);
    assert_eq!(
        rt.state.page,
        Page::Detail,
        "a square, overlay-free tile still opens its post"
    );
}

fn opacity_is_settled(
    rt: &rune::Runtime<Shell>,
    content_key: &dyn Fn(&rune::Runtime<Shell>) -> String,
) -> bool {
    let key = content_key(rt);
    rt.elements()
        .iter()
        .find(|element| element.key.as_deref() == Some(key.as_str()))
        .is_some_and(|element| (element.opacity - 1.0).abs() < 1e-3)
}
