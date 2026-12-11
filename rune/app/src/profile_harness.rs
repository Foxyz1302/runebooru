//! Manual bisect harness (ignored; opt-in `profile` feature) — NOT part of
//! the suite. Run:
//!
//! ```sh
//! cargo test --manifest-path rune/Cargo.toml --release -p rune-leafbooru \
//!   --features profile bisect_profile_harness -- --ignored --nocapture
//! ```
//!
//! Reports desktop `Runtime` headless phase rows (Rune `frame-profile`:
//! wall view/commit/layout/text/paint/apply — overlapping, never summed)
//! plus whole-frame wall time around `Runtime::frame`, for the five
//! grid/sheet scroll suspects in the 2026-12-11 perf-bisect audit. These
//! numbers are CPU ratios on this machine, labelled not-Adreno evidence:
//! the headless runtime has no GPU upload/encode, so work that only exists
//! on the GPU path (animated frame uploads, backdrop-blur passes) shows up
//! here only as its CPU/retained-walk residue.

use std::time::Instant;

use leafbooru_core::BooruSource as _;
use leafbooru_core::fixtures::FixtureSource;
use leafbooru_core::models::{MediaVariant, SearchQuery, Tag, TagKind};
use rune::{Env, Runtime};

use crate::state::Shell;
use crate::tests::TestEnv;
use crate::view::view;

const PHASE_NAMES: [&str; 6] = ["view", "commit", "layout", "text", "paint", "apply"];

/// 1x1, 3-frame animated GIF (same bytes as the band-gate test). The tiny
/// size understates real animated-thumb decode/upload cost on purpose —
/// the audit says so; this stages the frame-advance/pump behaviour.
const HARNESS_GIF: &[u8] = &[
    0x47, 0x49, 0x46, 0x38, 0x39, 0x61, 0x01, 0x00, 0x01, 0x00, 0x91, 0x00, 0x00, 0xFF, 0x00, 0x00,
    0x00, 0xFF, 0x00, 0x00, 0x00, 0xFF, 0x00, 0x00, 0x00, 0x21, 0xFF, 0x0B, b'N', b'E', b'T', b'S',
    b'C', b'A', b'P', b'E', b'2', b'.', b'0', 0x03, 0x01, 0x00, 0x00, 0x00, 0x21, 0xF9, 0x04, 0x00,
    0x0A, 0x00, 0x00, 0x00, 0x2C, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0x02, 0x02,
    0x44, 0x01, 0x00, 0x21, 0xF9, 0x04, 0x00, 0x0A, 0x00, 0x00, 0x00, 0x2C, 0x00, 0x00, 0x00, 0x00,
    0x01, 0x00, 0x01, 0x00, 0x00, 0x02, 0x02, 0x4C, 0x01, 0x00, 0x21, 0xF9, 0x04, 0x00, 0x0A, 0x00,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0x02, 0x02, 0x54, 0x01, 0x00, 0x3B,
];

fn pct(mut vals: Vec<f64>, p: f64) -> f64 {
    if vals.is_empty() {
        return 0.0;
    }
    vals.sort_by(f64::total_cmp);
    vals[((vals.len() - 1) as f64 * p).round() as usize]
}

fn mean(vals: &[f64]) -> f64 {
    if vals.is_empty() {
        0.0
    } else {
        vals.iter().sum::<f64>() / vals.len() as f64
    }
}

struct FrameSamples {
    totals: Vec<f64>,
    phases: Vec<[f64; 6]>,
}

impl FrameSamples {
    fn report(&self, label: &str) {
        eprintln!(
            "bisect {label}: total p50 {:.3} mean {:.3} ms (n={})",
            pct(self.totals.clone(), 0.5),
            mean(&self.totals),
            self.totals.len()
        );
        for (i, name) in PHASE_NAMES.iter().enumerate() {
            let vals: Vec<f64> = self.phases.iter().map(|p| p[i]).collect();
            eprintln!(
                "bisect {label} {name}: p50 {:.3} mean {:.3} ms",
                pct(vals.clone(), 0.5),
                mean(&vals)
            );
        }
    }
}

fn drain_phases() {
    let _ = rune::take_frame_phases();
}

/// Run `n` frames, timing each whole `Runtime::frame` and taking its phases.
fn sample_frames(
    rt: &mut Runtime<Shell>,
    n: usize,
    mut step: impl FnMut(&mut Runtime<Shell>, usize),
) -> FrameSamples {
    for _ in 0..8 {
        step(rt, usize::MAX);
        rt.frame(1.0 / 60.0);
        drain_phases();
    }
    let mut out = FrameSamples {
        totals: Vec::new(),
        phases: Vec::new(),
    };
    for i in 0..n {
        step(rt, i);
        let started = Instant::now();
        rt.frame(1.0 / 60.0);
        out.totals.push(started.elapsed().as_secs_f64() * 1000.0);
        let t = rune::take_frame_phases();
        out.phases.push([t[0], t[1], t[2], t[3], t[4], t[5]]);
    }
    out
}

fn grid_runtime(shell: Shell) -> Runtime<Shell> {
    let mut rt = Runtime::new(shell, view, (1280.0, 800.0), Env::new(true, 1.0));
    rt.poll = Some(crate::app::poll);
    rt
}

/// Fixture shell with `count` tiles made Ready on their fixture thumb paths.
fn ready_shell(env: &TestEnv, count: usize, ready: usize) -> Shell {
    let mut shell = env.shell_with_posts(count);
    shell.grid.viewport_width = 1280.0;
    shell.relayout();
    let model = shell.model().expect("model").clone();
    let ids: Vec<_> = shell.grid.tiles.borrow()[..ready.min(count)]
        .iter()
        .map(|t| t.id)
        .collect();
    for id in ids {
        let post = model
            .post_at(shell.tile_index_of(id).expect("tile"))
            .expect("post")
            .clone();
        let path = model
            .media_path(id, MediaVariant::Thumbnail, post.is_video())
            .expect("fixture thumb");
        let tile = shell.tile_index_of(id).expect("tile");
        let mut tiles = shell.grid.tiles.borrow_mut();
        tiles[tile].thumb_path = Some(path);
        tiles[tile].state = crate::grid::tile::TileState::Ready;
    }
    shell
}

/// Insert the 1x1 animated gif as the decoded image for the first `ready`
/// tiles and mark them animated-classified (the band-gate staging).
fn animate_band(shell: &mut Shell, ready: usize) {
    let gif = {
        let cache = shell.grid.cache.clone().expect("cache");
        let image = cache.load(HARNESS_GIF.to_vec());
        image.wait().expect("gif decodes");
        assert!(image.is_animated());
        image
    };
    let ids: Vec<_> = shell.grid.tiles.borrow()[..ready]
        .iter()
        .map(|t| t.id)
        .collect();
    for id in &ids {
        let tile = shell.tile_index_of(*id).expect("tile");
        shell.grid.tiles.borrow_mut()[tile].animated = true;
    }
    shell
        .grid
        .images
        .borrow_mut()
        .extend(ids.iter().map(|id| (*id, gif.clone())));
    shell.bump_grid();
}

fn scroll_step(offset0: f32, delta: f32) -> impl FnMut(&mut Runtime<Shell>, usize) {
    move |rt: &mut Runtime<Shell>, i: usize| {
        if i == usize::MAX {
            return;
        }
        if let Some(items) = rt.state.grid_items() {
            items.scrolled(offset0 + i as f32 * delta, 800.0);
        }
    }
}

#[test]
#[ignore = "manual bisect harness: cargo test --release --features profile bisect_profile_harness -- --ignored --nocapture"]
fn bisect_profile_harness() {
    // (a) Animated band at rest + scroll, gate playing vs paused vs off.
    {
        let env = TestEnv::new("bisect-rest-still");
        let shell = ready_shell(&env, 120, 40);
        let mut rt = grid_runtime(shell);
        sample_frames(&mut rt, 16, |_, _| {}).report("rest-still");
    }
    {
        let env = TestEnv::new("bisect-rest-anim");
        let mut shell = ready_shell(&env, 120, 40);
        animate_band(&mut shell, 12);
        let mut rt = grid_runtime(shell);
        eprintln!(
            "bisect rest-animated: pump={} paused={}",
            crate::view::detail::media::animated_image_visible(&rt.state),
            rt.state.grid.band_anim_paused.get()
        );
        sample_frames(&mut rt, 16, |_, _| {}).report("rest-animated-playing-12tiles");
    }
    {
        let env = TestEnv::new("bisect-rest-anim-off");
        let mut shell = ready_shell(&env, 120, 40);
        animate_band(&mut shell, 12);
        shell.toggle_animate_thumbs();
        assert!(!shell.animate_thumbs());
        let mut rt = grid_runtime(shell);
        eprintln!(
            "bisect rest-animated-off: pump={}",
            crate::view::detail::media::animated_image_visible(&rt.state)
        );
        sample_frames(&mut rt, 16, |_, _| {}).report("rest-animated-off-12tiles");
    }
    {
        let env = TestEnv::new("bisect-scroll-still");
        let shell = ready_shell(&env, 240, 120);
        let mut rt = grid_runtime(shell);
        sample_frames(&mut rt, 16, scroll_step(0.0, 160.0)).report("scroll-still-fast");
    }
    {
        let env = TestEnv::new("bisect-scroll-anim");
        let mut shell = ready_shell(&env, 240, 120);
        animate_band(&mut shell, 12);
        let mut rt = grid_runtime(shell);
        sample_frames(&mut rt, 16, scroll_step(0.0, 160.0)).report("scroll-animated-gated-fast");
        eprintln!(
            "bisect scroll-animated-gated: paused={} pump={}",
            rt.state.grid.band_anim_paused.get(),
            crate::view::detail::media::animated_image_visible(&rt.state)
        );
    }
    {
        let env = TestEnv::new("bisect-scroll-anim-slow");
        let mut shell = ready_shell(&env, 240, 120);
        animate_band(&mut shell, 12);
        let mut rt = grid_runtime(shell);
        sample_frames(&mut rt, 16, scroll_step(0.0, 1.0))
            .report("scroll-animated-playing-slow-1pt");
    }

    // (b) HUD on vs off, same fast scroll (graph of 72 bars populated).
    for hud_on in [false, true] {
        let env = TestEnv::new(&format!("bisect-hud-{hud_on}"));
        let mut shell = ready_shell(&env, 240, 120);
        if hud_on {
            shell
                .model()
                .expect("model")
                .settings
                .lock()
                .unwrap()
                .perf_hud = true;
            shell.ui.frame_stats.samples = (0..90).map(|i| 8.0 + (i % 7) as f64).collect();
            shell.ui.frame_stats.frames = 90;
            shell.ui.frame_stats.enabled = true;
        }
        let mut rt = grid_runtime(shell);
        rt.frame(1.0 / 60.0);
        drain_phases();
        let label = if hud_on {
            "scroll-still-hud-on"
        } else {
            "scroll-still-hud-off"
        };
        eprintln!(
            "bisect {label}: elements={} hud_present={}",
            rt.elements().len(),
            rt.find("hud-overlay").is_some()
        );
        sample_frames(&mut rt, 16, scroll_step(0.0, 160.0)).report(label);
    }

    // (c) Prefetch churn during a scripted fling (no Runtime; shell-level).
    for prefetch in [true, false] {
        let env = TestEnv::new(&format!("bisect-prefetch-{prefetch}"));
        let mut shell = env.shell_with_posts(240);
        crate::app::setup(&mut shell, std::sync::Arc::new(|| {}));
        shell.grid.viewport_width = 1280.0;
        shell.grid.viewport_height.set(800.0);
        shell.relayout();
        if !prefetch {
            shell.toggle_prefetch_thumbs();
        }
        let mut ever = std::collections::HashSet::new();
        let mut peak_pending = 0usize;
        let started = Instant::now();
        for step in 0..60 {
            shell.grid.offset.set(step as f32 * 48.0);
            shell.request_band();
            let pending = shell.grid.pending.borrow().clone();
            peak_pending = peak_pending.max(pending.len());
            ever.extend(pending);
        }
        let elapsed = started.elapsed().as_secs_f64() * 1000.0;
        eprintln!(
            "bisect fling-prefetch-{prefetch}: distinct_requested={} peak_pending={} steps=60 ms_per_request_band={:.3}",
            ever.len(),
            peak_pending,
            elapsed / 60.0
        );
    }

    // (d) Tags sheet: 0 tags vs 200 tags on the post (60-chip cap), wheel scroll.
    for (label, tag_count) in [("sheet-no-tags", 0usize), ("sheet-200-tags", 200usize)] {
        let env = TestEnv::new(&format!("bisect-{label}"));
        let model = env.model();
        let mut page = FixtureSource::new(20)
            .search(&SearchQuery::new("").with_limit(20))
            .expect("fixture page");
        page.posts[0].tags = (0..tag_count)
            .map(|i| Tag {
                name: format!("tag_{i}"),
                kind: match i % 5 {
                    0 => TagKind::Artist,
                    1 => TagKind::Copyright,
                    2 => TagKind::Character,
                    3 => TagKind::General,
                    _ => TagKind::Meta,
                },
                count: (200 - i) as u32,
            })
            .collect();
        let generation = model.begin_search("");
        model.apply_page(generation, String::new(), page);
        let mut shell = Shell::with_model(Ok(model));
        shell.adopt_posts();
        shell.open_detail(0);
        shell.detail.sheet = true;
        shell.detail.width = 1280.0;
        shell.detail.height = 400.0;
        let mut rt = Runtime::new(shell, view, (1280.0, 400.0), Env::new(true, 1.0));
        rt.poll = Some(crate::app::poll);
        for _ in 0..12 {
            rt.frame(1.0 / 60.0);
            drain_phases();
        }
        let chips = rt
            .elements()
            .iter()
            .filter(|e| e.key.as_deref().is_some_and(|k| k.starts_with("tag-chip-")))
            .count();
        let sheet = rt.presented("detail-sheet").expect("sheet").0;
        let (cx, cy) = (sheet[0] + sheet[2] * 0.5, sheet[1] + sheet[3] * 0.5);
        eprintln!(
            "bisect {label}: mounted_chips={chips} elements={}",
            rt.elements().len()
        );
        if tag_count > 0 {
            // Rest baseline in the same tree: isolates the wheel-scroll
            // commit/paint delta from the sheet's at-rest paint walk.
            sample_frames(&mut rt, 16, |_, _| {}).report("sheet-200-tags-rest");
        }
        let samples = sample_frames(&mut rt, 16, move |rt, i| {
            if i != usize::MAX {
                rt.wheel(cx, cy, -20.0);
            }
        });
        samples.report(label);
        eprintln!(
            "bisect {label}: sheet_offset_after_wheel={:.1}",
            rt.state.detail.sheet_offset.get()
        );
    }

    // (e) Settings panel wheel scroll (full panel tree per frame). The
    // window is 500 pt tall so the panel (max_h = viewport - 24) actually
    // overflows and wheel scrolls it; at 800 pt the content fits and the
    // wheel is a no-op.
    {
        let env = TestEnv::new("bisect-settings-scroll");
        let mut shell = ready_shell(&env, 120, 40);
        shell.open_settings();
        let mut rt = Runtime::new(shell, view, (1280.0, 500.0), Env::new(true, 1.0));
        rt.poll = Some(crate::app::poll);
        for _ in 0..12 {
            rt.frame(1.0 / 60.0);
            drain_phases();
        }
        let panel = rt.presented("settings-panel").expect("settings panel").0;
        let (cx, cy) = (panel[0] + panel[2] * 0.5, panel[1] + panel[3] * 0.5);
        eprintln!(
            "bisect settings-scroll: elements={} panel={panel:?}",
            rt.elements().len()
        );
        let samples = sample_frames(&mut rt, 16, move |rt, i| {
            if i != usize::MAX {
                rt.wheel(cx, cy, -20.0);
            }
        });
        samples.report("settings-panel-wheel");
    }
}

/// Phone-geometry columns + capsule-frost scenarios (regression hunt
/// 2026-12-11, golden 46fdc45 vs HEAD): the owner's phone is
/// 1220x2712 @ 384 dpi override -> 508x1130 pt at scale 2.4. At that
/// width the waterfall column count is `ceil(484 / (tile_width + 6))`:
/// the default stored tile_width 280 gives 2 columns; 3 columns needs
/// tile_width <= 236. Measures fast-scroll CPU phases for both column
/// counts (decode/upload sizes are NOT staged headless — fixture tiles
/// are pre-inserted Ready — so the decode-target arithmetic in the
/// regression report is code-derived, labelled as such there) and for
/// frost on (capsule sigma 16 record) vs off (sigma 0; Rune's paint
/// guard emits no backdrop record at sigma 0 — see the regression
/// report's code read — so off is the element-present/record-absent
/// cost; element-absent cannot be staged without patching the view).
#[test]
#[ignore = "manual regression harness: cargo test --release --features profile bisect_columns_frost_harness -- --ignored --nocapture"]
fn bisect_columns_frost_harness() {
    fn phone_shell(env: &TestEnv, tile_width: f32, frost: bool, count: usize, ready: usize) -> Shell {
        let mut shell = env.shell_with_posts(count);
        shell.grid.viewport_width = 508.0;
        shell.grid.spec.tile_width = tile_width;
        shell.relayout();
        let model = shell.model().expect("model").clone();
        let ids: Vec<_> = shell.grid.tiles.borrow()[..ready.min(count)]
            .iter()
            .map(|t| t.id)
            .collect();
        for id in ids {
            let post = model
                .post_at(shell.tile_index_of(id).expect("tile"))
                .expect("post")
                .clone();
            let path = model
                .media_path(id, MediaVariant::Thumbnail, post.is_video())
                .expect("fixture thumb");
            let tile = shell.tile_index_of(id).expect("tile");
            let mut tiles = shell.grid.tiles.borrow_mut();
            tiles[tile].thumb_path = Some(path);
            tiles[tile].state = crate::grid::tile::TileState::Ready;
        }
        if !frost {
            shell.toggle_frosted_glass();
            assert!(!shell.frosted_glass());
        }
        shell
    }

    for (label, tile_width, frost, count, ready) in [
        ("phone-2col-tw280-frost-on", 280.0, true, 240, 120),
        ("phone-3col-tw160-frost-on", 160.0, true, 240, 120),
        ("phone-2col-tw280-tw236", 236.0, true, 240, 120),
        ("phone-2col-tw280-frost-off", 280.0, false, 240, 120),
        // Owner's current config (2026-12-11): tile width 420 (the slider
        // max) at page_size 100 vs the golden-era page_size 20. Resident
        // posts change layout/append and thumb-band truncation, not the
        // mounted band; decode *target* width is tile_width x scale
        // (420 x 2.4 = 1008 px) regardless of the 239 pt presented tile.
        ("phone-tw420-res20", 420.0, false, 20, 20),
        ("phone-tw420-res100", 420.0, false, 100, 100),
        ("phone-tw420-res400", 420.0, false, 400, 120),
        ("phone-tw160-res100", 160.0, false, 100, 100),
    ] {
        let env = TestEnv::new(label);
        let shell = phone_shell(&env, tile_width, frost, count, ready);
        let (cols, band_len, presented_w) = {
            let tiles = shell.grid.tiles.borrow();
            let band = crate::grid::layout::band(&tiles, 0.0, 1130.0);
            (
                crate::grid::layout::column_count(&tiles),
                band.last - band.first,
                tiles.first().map(|t| t.rect.width).unwrap_or(0.0),
            )
        };
        let mut rt = Runtime::new(shell, view, (508.0, 1130.0), Env::new(true, 2.4));
        rt.poll = Some(crate::app::poll);
        rt.frame(1.0 / 60.0);
        drain_phases();
        let capsule_sigma = rt
            .elements()
            .iter()
            .find(|e| e.key.as_deref() == Some("topbar-capsule") && !e.exiting)
            .map(|e| e.backdrop_blur);
        eprintln!(
            "bisect {label}: tile_width={tile_width} columns={cols} band_at_top={band_len} presented_tile_w={presented_w:.1}pt decode_target_w={:.0}px resident={count} elements={} capsule_sigma={capsule_sigma:?}",
            tile_width * 2.4,
            rt.elements().len()
        );
        let samples = sample_frames(&mut rt, 16, move |rt, i| {
            if i != usize::MAX
                && let Some(items) = rt.state.grid_items()
            {
                items.scrolled(i as f32 * 160.0, 1130.0);
            }
        });
        samples.report(&format!("{label}-scroll-fast"));
    }
}

thread_local! {
    static PHONE_SHEET_SHELL: std::cell::RefCell<Option<Shell>> =
        const { std::cell::RefCell::new(None) };
}

fn phone_sheet_init() -> Shell {
    PHONE_SHEET_SHELL
        .with(|slot| slot.borrow_mut().take())
        .expect("phone sheet shell staged")
}

/// Phone-geometry sheet-scroll GPU harness (manual, ignored): the
/// 60-chip tags sheet at 508x1130 pt @2.4 (the owner's phone geometry)
/// through Rune's `HeadlessStepper` — the staging path the `--script`
/// CLI cannot do (fixture posts carry few tags; the sheet mounts at
/// most 60 chips). Reports per-pass CPU+GPU (`PassTimings`: upload/
/// frame/compositor/alpha/submit), update/layout/paint/encode CPU and
/// paint cache counts, rest vs wheel-scroll. Desktop GPU only — stage
/// proportions transfer, absolutes are not Adreno evidence.
///
/// ```sh
/// cargo test --manifest-path rune/Cargo.toml --release \
///   -p rune-leafbooru --features profile phone_sheet_harness \
///   -- --ignored --nocapture
/// ```
#[test]
#[ignore = "manual phone sheet harness: cargo test --release --features profile phone_sheet_harness -- --ignored --nocapture"]
fn phone_sheet_harness() {
    use leafbooru_core::BooruSource as _;
    use leafbooru_core::fixtures::FixtureSource;
    use leafbooru_core::models::{SearchQuery, Tag, TagKind};
    use rune::tooling::{HeadlessStepperConfig, PassTimings};

    fn pct(mut vals: Vec<f64>, p: f64) -> f64 {
        vals.retain(|v| v.is_finite());
        if vals.is_empty() {
            return f64::NAN;
        }
        vals.sort_by(|a, b| a.partial_cmp(b).unwrap());
        vals[((vals.len() - 1) as f64 * p) as usize]
    }
    fn report(label: &str, frames: &[PassTimings]) {
        let gpu: Vec<f64> = frames.iter().filter_map(|t| t.gpu_ms).collect();
        eprintln!(
            "phone-sheet {label}: gpu_ms p50 {:.3} p95 {:.3} (n_gpu={}/{}) update p50 {:.3} p95 {:.3} layout p50 {:.3} paint p50 {:.3} p95 {:.3} encode(cpu) p50 {:.3} p95 {:.3} total_cpu p50 {:.3} instances p50 {:.0} extra_passes p50 {:.1} layer_targets {} layer_alloc_sum {} paint_hits_med {:.0} paint_misses_med {:.0}",
            pct(gpu.clone(), 0.5),
            pct(gpu, 0.95),
            frames.iter().filter(|t| t.gpu_ms.is_some()).count(),
            frames.len(),
            pct(frames.iter().map(|t| t.update_ms).collect(), 0.5),
            pct(frames.iter().map(|t| t.update_ms).collect(), 0.95),
            pct(frames.iter().map(|t| t.layout_ms).collect(), 0.5),
            pct(frames.iter().map(|t| t.paint_ms).collect(), 0.5),
            pct(frames.iter().map(|t| t.paint_ms).collect(), 0.95),
            pct(frames.iter().map(|t| t.encode_ms).collect(), 0.5),
            pct(frames.iter().map(|t| t.encode_ms).collect(), 0.95),
            pct(frames.iter().map(|t| t.total_cpu_ms()).collect(), 0.5),
            pct(frames.iter().map(|t| t.instance_count as f64).collect(), 0.5),
            pct(frames.iter().map(|t| t.extra_passes as f64).collect(), 0.5),
            frames.last().map_or(0, |t| t.layer_targets),
            frames.iter().map(|t| t.layer_allocations).sum::<u64>(),
            pct(frames.iter().map(|t| t.cache_counts.paint_hits as f64).collect(), 0.5),
            pct(frames.iter().map(|t| t.cache_counts.paint_misses as f64).collect(), 0.5),
        );
        for pass in ["upload", "frame", "compositor", "alpha", "submit"] {
            let cpu: Vec<f64> = frames
                .iter()
                .flat_map(|t| t.passes.iter().filter(|p| p.name == pass).map(|p| p.cpu_ms))
                .collect();
            if cpu.is_empty() {
                continue;
            }
            let pgpu: Vec<f64> = frames
                .iter()
                .flat_map(|t| {
                    t.passes
                        .iter()
                        .filter(|p| p.name == pass)
                        .filter_map(|p| p.gpu_ms)
                })
                .collect();
            eprintln!(
                "phone-sheet {label} pass {pass}: cpu p50 {:.3} p95 {:.3} gpu p50 {:.3} (n_gpu_pass={})",
                pct(cpu.clone(), 0.5),
                pct(cpu, 0.95),
                pct(pgpu.clone(), 0.5),
                pgpu.len(),
            );
        }
    }

    let env = TestEnv::new("phone-sheet-gpu");
    let model = env.model();
    let mut page = FixtureSource::new(20)
        .search(&SearchQuery::new("").with_limit(20))
        .expect("fixture page");
    page.posts[0].tags = (0..200)
        .map(|i| Tag {
            name: format!("tag_{i}"),
            kind: match i % 5 {
                0 => TagKind::Artist,
                1 => TagKind::Copyright,
                2 => TagKind::Character,
                3 => TagKind::General,
                _ => TagKind::Meta,
            },
            count: (200 - i) as u32,
        })
        .collect();
    let generation = model.begin_search("");
    model.apply_page(generation, String::new(), page);
    let mut shell = Shell::with_model(Ok(model));
    shell.adopt_posts();
    shell.open_detail(0);
    shell.detail.sheet = true;
    shell.detail.width = 508.0;
    shell.detail.height = 1130.0;
    PHONE_SHEET_SHELL.with(|slot| *slot.borrow_mut() = Some(shell));
    let spec = rune::AppSpec {
        fonts: &[include_bytes!("../assets/lucide.ttf")],
        setup: Some(crate::app::setup),
        poll: Some(crate::app::poll),
        ..rune::AppSpec::new("runebooru", (508.0, 1130.0), phone_sheet_init, view)
    };
    let mut stepper = rune::App::new(spec)
        .headless_stepper(
            HeadlessStepperConfig::default()
                .size(508.0, 1130.0)
                .scale(2.4)
                .fps(60.0)
                .gpu_timestamps(true)
                .run_on_ready(false),
        )
        .expect("headless stepper");

    stepper.step_frames(16).expect("warmup frames");
    let rest = stepper.step_frames(8).expect("rest frames");
    report("rest", &rest);

    let chips = stepper
        .runtime()
        .elements()
        .iter()
        .filter(|e| e.key.as_deref().is_some_and(|k| k.starts_with("tag-chip-")))
        .count();
    let sheet = stepper
        .runtime()
        .presented("detail-sheet")
        .expect("sheet mounted")
        .0;
    let (cx, cy) = (sheet[0] + sheet[2] * 0.5, sheet[1] + sheet[3] * 0.5);
    eprintln!(
        "phone-sheet: mounted_chips={chips} elements={} sheet={sheet:?}",
        stepper.runtime().elements().len()
    );
    let mut frames = Vec::new();
    for _ in 0..16 {
        stepper.runtime_mut().wheel(cx, cy, -20.0);
        frames.push(stepper.step_frame().expect("scroll frame"));
    }
    report("wheel-scroll", &frames);
    eprintln!(
        "phone-sheet wheel-scroll: sheet_offset_after={:.1}",
        stepper.runtime().state.detail.sheet_offset.get()
    );
}

thread_local! {
    static OVERLAY_SHELL: std::cell::RefCell<Option<Shell>> =
        const { std::cell::RefCell::new(None) };
}

fn overlay_init() -> Shell {
    OVERLAY_SHELL
        .with(|slot| slot.borrow_mut().take())
        .expect("overlay harness shell staged")
}

/// Phone-geometry grid overlay/rounding GPU harness (manual, ignored):
/// fixture tiles (with info chips + tag badges) at 508x1130 pt @2.4,
/// tile_width 280 (2 columns), through Rune's `HeadlessStepper`, for
/// baseline / overlays-off / radius0 / both-off. Scripted wheel scroll
/// (-160 pt/frame). Reports per-pass CPU+GPU (`PassTimings`) plus stage
/// medians and paint-cache counts. Desktop GPU only: absolutes are
/// indicative, variant ratios are the deliverable.
///
/// ```sh
/// cargo test --manifest-path rune/Cargo.toml --release \
///   -p rune-leafbooru --features profile phone_overlay_rounding_harness \
///   -- --ignored --nocapture
/// ```
#[test]
#[ignore = "manual phone overlay/rounding harness: cargo test --release --features profile phone_overlay_rounding_harness -- --ignored --nocapture"]
fn phone_overlay_rounding_harness() {
    use rune::tooling::{HeadlessStepperConfig, PassTimings};

    fn pct(mut vals: Vec<f64>, p: f64) -> f64 {
        vals.retain(|v| v.is_finite());
        if vals.is_empty() {
            return f64::NAN;
        }
        vals.sort_by(|a, b| a.partial_cmp(b).unwrap());
        vals[((vals.len() - 1) as f64 * p) as usize]
    }
    fn report(label: &str, frames: &[PassTimings]) {
        let gpu: Vec<f64> = frames.iter().filter_map(|t| t.gpu_ms).collect();
        eprintln!(
            "overlay-rounding {label}: gpu_ms p50 {:.3} p95 {:.3} (n_gpu={}/{}) update p50 {:.3} p95 {:.3} layout p50 {:.3} paint p50 {:.3} p95 {:.3} encode(cpu) p50 {:.3} p95 {:.3} total_cpu p50 {:.3} instances p50 {:.0} extra_passes p50 {:.1} layer_targets {} layer_alloc_sum {} paint_hits_med {:.0} paint_misses_med {:.0}",
            pct(gpu.clone(), 0.5),
            pct(gpu, 0.95),
            frames.iter().filter(|t| t.gpu_ms.is_some()).count(),
            frames.len(),
            pct(frames.iter().map(|t| t.update_ms).collect(), 0.5),
            pct(frames.iter().map(|t| t.update_ms).collect(), 0.95),
            pct(frames.iter().map(|t| t.layout_ms).collect(), 0.5),
            pct(frames.iter().map(|t| t.paint_ms).collect(), 0.5),
            pct(frames.iter().map(|t| t.paint_ms).collect(), 0.95),
            pct(frames.iter().map(|t| t.encode_ms).collect(), 0.5),
            pct(frames.iter().map(|t| t.encode_ms).collect(), 0.95),
            pct(frames.iter().map(|t| t.total_cpu_ms()).collect(), 0.5),
            pct(frames.iter().map(|t| t.instance_count as f64).collect(), 0.5),
            pct(frames.iter().map(|t| t.extra_passes as f64).collect(), 0.5),
            frames.last().map_or(0, |t| t.layer_targets),
            frames.iter().map(|t| t.layer_allocations).sum::<u64>(),
            pct(frames.iter().map(|t| t.cache_counts.paint_hits as f64).collect(), 0.5),
            pct(frames.iter().map(|t| t.cache_counts.paint_misses as f64).collect(), 0.5),
        );
        for pass in ["upload", "frame", "compositor", "alpha", "submit"] {
            let cpu: Vec<f64> = frames
                .iter()
                .flat_map(|t| t.passes.iter().filter(|p| p.name == pass).map(|p| p.cpu_ms))
                .collect();
            if cpu.is_empty() {
                continue;
            }
            let pgpu: Vec<f64> = frames
                .iter()
                .flat_map(|t| {
                    t.passes
                        .iter()
                        .filter(|p| p.name == pass)
                        .filter_map(|p| p.gpu_ms)
                })
                .collect();
            eprintln!(
                "overlay-rounding {label} pass {pass}: cpu p50 {:.3} p95 {:.3} gpu p50 {:.3} (n_gpu_pass={})",
                pct(cpu.clone(), 0.5),
                pct(cpu, 0.95),
                pct(pgpu.clone(), 0.5),
                pgpu.len(),
            );
        }
    }

    fn phone_shell(env: &TestEnv, overlays: bool, rounded: bool) -> Shell {
        let mut shell = env.shell_with_posts(240);
        shell.grid.viewport_width = 508.0;
        shell.grid.spec.tile_width = 280.0;
        shell.relayout();
        let model = shell.model().expect("model").clone();
        let ids: Vec<_> = shell.grid.tiles.borrow()[..160]
            .iter()
            .map(|t| t.id)
            .collect();
        for id in ids {
            let post = model
                .post_at(shell.tile_index_of(id).expect("tile"))
                .expect("post")
                .clone();
            let path = model
                .media_path(id, MediaVariant::Thumbnail, post.is_video())
                .expect("fixture thumb");
            let tile = shell.tile_index_of(id).expect("tile");
            let mut tiles = shell.grid.tiles.borrow_mut();
            tiles[tile].thumb_path = Some(path);
            tiles[tile].state = crate::grid::tile::TileState::Ready;
        }
        if !overlays {
            shell.toggle_tile_overlays();
            assert!(!shell.tile_overlays());
        }
        if !rounded {
            shell.toggle_rounded_tiles();
            assert!(!shell.rounded_tiles());
        }
        shell
    }

    for (label, overlays, rounded) in [
        ("baseline", true, true),
        ("overlays-off", false, true),
        ("radius0", true, false),
        ("both-off", false, false),
    ] {
        let env = TestEnv::new(&format!("overlay-rounding-{label}"));
        let shell = phone_shell(&env, overlays, rounded);
        OVERLAY_SHELL.with(|slot| *slot.borrow_mut() = Some(shell));
        let spec = rune::AppSpec {
            fonts: &[include_bytes!("../assets/lucide.ttf")],
            setup: Some(crate::app::setup),
            poll: Some(crate::app::poll),
            ..rune::AppSpec::new("runebooru", (508.0, 1130.0), overlay_init, view)
        };
        let mut stepper = rune::App::new(spec)
            .headless_stepper(
                HeadlessStepperConfig::default()
                    .size(508.0, 1130.0)
                    .scale(2.4)
                    .fps(60.0)
                    .gpu_timestamps(true)
                    .run_on_ready(false),
            )
            .expect("headless stepper");

        stepper.step_frames(16).expect("warmup frames");
        let rest = stepper.step_frames(8).expect("rest frames");
        report(&format!("{label}-rest"), &rest);

        let tile_cards: Vec<f32> = stepper
            .runtime()
            .elements()
            .iter()
            .filter(|e| {
                e.key.as_deref().is_some_and(|key| {
                    let parts: Vec<&str> =
                        key.strip_prefix("tile-").unwrap_or("").split('-').collect();
                    parts.len() >= 2
                        && parts[..2].iter().all(|part| {
                            !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit())
                        })
                })
            })
            .map(|e| e.radius)
            .collect();
        let overlay_texts = stepper
            .runtime()
            .elements()
            .iter()
            .filter(|e| !e.exiting)
            .filter_map(|e| e.text.as_deref())
            .filter(|text| {
                text.contains("KB") || text.contains("series_") || text.contains("artist_")
            })
            .count();
        eprintln!(
            "overlay-rounding {label}: elements={} tile_cards={} tile_radius_first={:?} overlay_texts={} grid_offset={:.1} content_height={:.1} overlays_setting={} rounded_setting={}",
            stepper.runtime().elements().len(),
            tile_cards.len(),
            tile_cards.first(),
            overlay_texts,
            stepper.runtime().state.grid.offset.get(),
            stepper.runtime().state.grid.content_height.get(),
            stepper.runtime().state.tile_overlays(),
            stepper.runtime().state.rounded_tiles(),
        );
        let mut frames = Vec::new();
        for _ in 0..24 {
            stepper.runtime_mut().wheel(254.0, 565.0, -160.0);
            frames.push(stepper.step_frame().expect("scroll frame"));
        }
        report(&format!("{label}-wheel-scroll"), &frames);
        eprintln!(
            "overlay-rounding {label}-wheel-scroll: grid_offset_after={:.1} elements={}",
            stepper.runtime().state.grid.offset.get(),
            stepper.runtime().elements().len()
        );
    }
}
