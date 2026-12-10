# Rune vs GPUI vs Flutter — comparison (headless + phone; 120 fps pending)

Status: 2026-12-09. Rework stages 0–7 are implemented and the final verification sweep passed on
`rune-rework`: 176 tests, 240-post gate, settings/detail/paused-video scripts, Windows, GPUI and the
Android release build (now with the direct-sampled AHB in-scene video path). Phone numbers are now measured on the `53432e1` pin (dev after #5300 direct-sampled AHB, on top of `1ecebea` #5022/#5006 and `2b3fcfdaa`); the
desktop real-display cells are still pending. Plan: [`../RUNE-PORT-PLAN.md`](../RUNE-PORT-PLAN.md).
Port notes: [`2026-12-07-rune-port.md`](2026-12-07-rune-port.md); Android detail:
[`2026-12-08-android-120.md`](2026-12-08-android-120.md).

## Method

- Same machine (31 GB RAM, no swap, `/home` SSD), same display, same fixtures.
- Rune runs with isolated state:
  `XDG_CONFIG_HOME=/tmp/opencode/rune-config XDG_CACHE_HOME=/tmp/opencode/rune-cache`.
- GPUI baseline runs with its own isolated XDG dirs.
- Headless numbers use Rune's `--snap`/`--script`/`--tree` at the stated window size (1280×800
  unless noted; the short detail trace and HUD snapshot say their sizes). They exclude GPU
  presentation; use them for relative CPU cost only.
- Desktop real-display numbers: launch each release build, same window size, fixture source,
  20-post pages, wheel-scroll ~90 notches; read CPU/RSS with `pidstat`/`smem`; frame pacing
  from the app's HUD/trace (the HUD has no Android samples).
- Phone: release APK, 120 Hz, `LEAFBOORU_FRAME_LOG=1` poll-to-poll `frame dt` plus
  `dumpsys SurfaceFlinger --latency/--displays`. The 2026-12-09 runs used the user's restored
  real feed, not the fixture set; only frame times were recorded, no content. `gfxinfo` does
  not see the native Vulkan surface.

## Environment

| | |
|---|---|
| Rune | headless rows pinned `e20578a28d752f3be798407dde910335f85d5177`; phone rows on `1ecebea` (dev after #5022 AHB and #5006, on top of #5028/#5027/#5024 and `2b3fcfdaa`) |
| Rune build | debug for headless captures; release for display/phone |
| GPUI | `gpui-kit 0.11.0` + `gpui-fast 0.1.19`, wgpu 30.0.1 |
| Flutter reference | media_kit fork; numbers already in the project docs |

## Headless (Linux, fixture source; window size noted per row)

| Metric | Rune | GPUI | Flutter |
|---|---|---|---|
| First frame (warm GPU init) | 35–44 ms first frame; GPU init 220–320 ms (earlier milestone) | n/a (no headless mode) | n/a |
| Grid, 20 posts, idle | 1.4 ms p50 (no overlays); 14.8 ms p50 (chips), earlier milestone | n/a | n/a |
| Grid, 20 posts, HUD + overlays, current HEAD | 17.21 ms p50 / 24.30 ms p95; 917 instances, 222 nodes (headless, debug) | n/a | n/a |
| Grid, 240 posts, scroll gate, current HEAD | 240 posts / 12 pages, 240 unique tiles, no blank; 15.07 ms p50 / 21.28 ms p95 over 523 frames (headless, debug, software fill) | n/a | n/a |
| Grid, 240 posts, scroll gate | 240 posts / 12 pages, no blank; 1.7 ms p50 / 5.2 ms p95 at rest (earlier milestone) | n/a | n/a |
| Detail, 640×480 image + chrome | 1.1–1.8 ms p50, 22 instances (earlier milestone) | n/a | n/a |
| Detail + facts sheet, 1280×400 short trace | 3.9–5.7 ms p50 / 11.3–14.2 ms p95; 68 nodes (earlier stage 7) | n/a | n/a |
| Detail video (576×360) | 1.5–1.9 ms p50; controls + Pixels upload (earlier milestone) | n/a | n/a |
| AVIF still decode | passes (`ImageCache` rav1d) | n/a | n/a |
| App lib tests | 176 | see repo | n/a |
| Windows cross-check | `cargo check --target x86_64-pc-windows-gnu` pass, 1 m 01 s | n/a | n/a |
| GPUI regression | `cargo check -p leafbooru-app` pass, 1 m 17 s, 2.8 GiB peak | n/a | n/a |
| Release binary | 66 MB (Linux x86_64) | 77 MB (`leafbooru`, Linux x86_64) | TBD |
| Release APK (arm64) | 20,603,411 B at the rework pin; 23,306,771 B on the merged #4971 build; 30,200,502 B on `53432e1` with `libmpv.so`, the direct-sampled AHB video path and the fixture asset | TBD | TBD |

The current-head headless run was 1280×800 @1x, fixture, HUD and overlays on, debug, 85 frames at
60 fps: GPU init 333 ms, first frame 112 ms, p50 17.21 / p95 24.30 ms, 53 of 84 frames over
16.67 ms. Headless is software fill; it is not a presentation measurement and is not a verdict.

## Real display (pending)

| Metric | Rune | GPUI | Flutter |
|---|---|---|---|
| Startup to first grid | | | |
| Scroll frame CPU p50/p95/p99 | | | |
| Scroll presented FPS / dropped | | | |
| RSS after 240 posts | | | |
| Video start / seek / dropped | | | |

## Phone (2026-12-10, pin `53432e1`; previous `1ecebea`/`2b3fcfdaa`/`cd10678fe`)

Xiaomi 2312DRA50G, Android 16, Adreno 710, 1220x2712, 120 Hz, 384 dpi (2.4x). Continuous
swipes; `frame dt` is app poll-to-poll, not SurfaceFlinger display FPS. These runs used the
user's restored real feed, not the fixture set.

| Metric | Rune | GPUI | Flutter |
|---|---|---|---|
| Startup to first grid | not measured | TBD | TBD |
| Grid scroll p50 / fps | 8.38 / ~119 (fixtures, `1ecebea`, 1/300 2-vsync); 8.37 / ~112.3 (`2b3fcfdaa`); 8.86 / ~113 on `cd10678fe`; 8.35 / ~118.4 (user's layout, `cd10678fe`); 12.58 / ~77.7 (#4971); 12.16 / ~80.6 (Nearest); 11.54 / ~84.4 (#4971, no overlays) | TBD | TBD |
| Blank grid | 8.37 / ~109.3 (`no_images`, `2b3fcfdaa`, diagnostic only); 8.55 / ~117.0 on `cd10678fe` | TBD | TBD |
| Detail swipe FPS | not measured | TBD | TBD |
| Video (AHB) | 4K60 landscape p50 17.6 / p95 34.0 ms at 1220×686; 4K60 capped vertical p50 16.7 / p95 25.3 ms on `53432e1` (was 25.2 / 75-92 on `1ecebea`); full-height portrait still GPU-bound | TBD | TBD |
| APK size | 30,200,502 B (`53432e1`, libmpv + direct-sampled AHB path + fixture asset); 29,749,942 B (`1ecebea`); 23,392,787 B (`2b3fcfdaa`) | TBD | TBD |
| Build time | ~2.5 min arm64 release (Rune cold, 6 jobs) | TBD | TBD |

The #4979 pinned pipelines + `image_fast` cut image cost from ~3.2 ms to ~0.15 ms and
overlays from ~1.1 ms to ~0.04 ms over the blank. 120 fps is not reached: the remaining
~0.26 ms is the blank frame's present/pacing floor. See
[`2026-12-08-android-120.md`](2026-12-08-android-120.md).

## How to run the comparison

Desktop (release binaries; isolate state):

```sh
# GPUI baseline
CARGO_TARGET_DIR=/home/foxyz/opencode-probe-target \
  cargo run --release -p leafbooru-app
# Rune
cargo run --manifest-path rune/Cargo.toml --release -p rune-leafbooru
```

Sample CPU/RSS while scrolling:

```sh
PID=$(pgrep -n -f 'leafbooru|rune-leafbooru')
while sleep 1; do awk '{print systime(), $14+$15, $24*4096}' /proc/$PID/stat; done
```

Phone:

```sh
adb install -r target/android/leafbooru-app/arm64-v8a/leafbooru-app-arm64-v8a.apk   # GPUI
adb install -r rune/android/build/arm64-v8a/rune-leafbooru-arm64-v8a.apk           # Rune
adb shell dumpsys gfxinfo dev.foxyz.leafbooru.rune reset
# scroll, then:
adb shell dumpsys gfxinfo dev.foxyz.leafbooru.rune
```

## Verified/unverified

| Claim | Status | Evidence |
|---|---|---|
| The app builds and 176 tests pass | verified at the current pin | `cargo test --manifest-path rune/Cargo.toml -p rune-leafbooru` |
| Rune renders 20/240 fixture tiles with no blank viewport | verified | `fixture_grid_has_no_blank_band`; earlier 240-tile `--tree` run |
| Rune decodes AVIF stills | verified | `rune_decodes_avif_stills` |
| Rune pager/zoom match the GPUI math | verified by unit tests | 30 tests ported from the oracle |
| Startup work starts after `on_ready` | verified in `Runtime` | `startup_work_runs_after_on_ready`; headless runs need `--realtime` |
| Rune plays the fixture video | verified in the session test; app frame capture | `the_fixture_clip_renders_a_frame` |
| Rune Android builds and packages with libmpv | verified at build time | release APK |
| Rune Android runs on the phone | verified | phone smoke; current release APK |
| Rune reaches 120 fps on the phone | **near** | fixture grid 8.38 mean / p50 8.35 / p95 8.56 (~119 fps); `53432e1` |
| Windows compiles at current HEAD | unverified | passed at M0; not rerun after stages 0–7 |
| Rune wins/loses on performance | unverified | no same-fixture GPUI/Flutter phone A/B |
