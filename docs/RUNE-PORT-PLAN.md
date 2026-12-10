# Rune port — implementation plan

**Status:** feature-parity gate, 2026-12-08. Rework stages 0–7 are implemented on `rune-rework`; the matrix below is still the parity gate. A checked row is backed by a named test or a headless snapshot; live-network, real-display, phone-smoke and measurement rows stay unchecked until the user runs them.
**Goal:** a feature-parity port of the current GPUI experiment on Rune, measured against it on the same machine and phone. This is not a throwaway spike: parity first, comparison second.

> **Where to start:** the app lives on `rune-rework`. Work happens in `rune/`, which is a separate Cargo workspace. The original plan was committed on `gpui-kit-rebuild`; that branch note only explains the port's origin.

## Decisions already made

- **Separate worktree and workspace.** Branch `rune-rework`, directory `rune/` with its own `[workspace]` and Rune's `[patch.crates-io]`. The patch block is workspace-global; it must not leak into the GPUI workspace.
- **Reuse `core/`; additive changes only.** It is UI-agnostic (sources, cache, config, fixtures, layout). The rework moved `justified_layout`, `tile_tag_badges`, `format_bytes`, `friendly_more_error`, `PAGE_SIZE` and `GUEST_POST_CAP` into it; the GPUI build stays green.
- **Do not touch** `app/`, `crates/leaf-widgets/`, `android/`, `vendor/gpui-mobile/`. The GPUI build stays runnable for side-by-side comparison.
- **Pin one Rune `dev` rev** and record it. No upgrades during the port.
- **Linux + Android are the parity gate.** Windows must compile and run; measurement there comes after.
- **Android video is now in Rune's scene (2026-12-10).** `detail/video/surface.rs` + `rune/video-android` use a Kotlin `ImageReader` → AHB → `NativeSurface`; pager/zoom/dismiss/clip work. 1080p60 is smooth; 4K60 is interactive but UI-bound by decode + #5022's copy. The GPUI app still has only a placeholder.
- **Frosted glass is out of scope.** `frosted_tags` is experimentation; drop it from the Rune UI.
- **One codebase, one language**: the Rune app is Rust, `core/` is shared, Android uses Rune's Kotlin host only as the OS bridge.

## Shirei (second candidate, not dropped)

[Shirei](https://github.com/hasenj/go-shirei) `v0.10.0` (2026-11-24, "Cross-Platform Video Playback") is the other candidate. It is not in this plan's milestones because it is a different language and a different port; running both full ports before either is measured doubles the work.

Why Rune first:
- **Same language as `core`.** Rune is Rust, so `core/` is reused as-is. Shirei is Go; `core` would need a rewrite or a cgo/FFI bridge, plus duplicated tests.
- **Image pipeline.** Rune has AVIF (rav1d), JXL, GIF/WebP, an atlas and a cache. Shirei's portable decoders are PNG/JPEG/GIF/SVG + WebP; no AVIF, no animation, no image atlas — you bring the decoder.
- **Android host.** Rune has a Kotlin host with IME, selection, insets, TalkBack and `Choreographer`. Shirei has a `NativeActivity` host (no Gradle) with IME/insets, but no vsync pacing and no 2-D virtualizer.
- **Composability.** Both can build a waterfall (Rune with elements, Shirei with `Float(x,y)` + process/paint), but Shirei makes you own 2-D virtualization and anchoring.

Why Shirei remains interesting:
- Video and **external GPU textures on every target** (IOSurface, D3D11, DMA-BUF, Android SurfaceTexture) — the one requirement Rune lacks on Android.
- Zlib, pure Go, headless snapshots, ~10 MB binaries.

Trigger: if the Rune port fails the parity gate (no usable Linux video, or the waterfall cannot hit the target frame time), run a **bounded Shirei evaluation** before planning a port:
1. A 300-tile variable-height waterfall with AVIF thumbnails on the phone; measure frame time and GC.
2. An mpv frame via `ExternalFrame` on Linux and Android.

Only if both pass does a full Shirei parity port (and a `core` strategy) get planned. Do not run two full ports in parallel.

## Layout

```
rune/
  Cargo.toml           # [workspace] + Rune pins + [patch.crates-io]
  app/                 # rune-leafbooru: bin + lib
  android/             # Gradle-free kotlinc+aapt2 host; applicationId dev.foxyz.leafbooru.rune
  README.md            # run, build, measure
```

`rune/app` depends on `core = { path = "../../core" }`. It does **not** depend on `gpui`, `gpui-kit`, `leaf-widgets`, or `leaf-media` unless Phase 5 creates a UI-agnostic mpv module.

## Rune pin and toolchain

1. Clone/read Rune at a chosen `dev` rev. Record the full SHA in `rune/Cargo.toml` and in `docs/notes/2026-12-07-rune-port.md`.
2. `cargo install --git https://github.com/anomalyco/rune --rev <SHA> rune-cli`.
3. Copy Rune's `[patch.crates-io]` block from its `Cargo.toml` at that rev into `rune/Cargo.toml` (winit, sctk-adwaita, parley_engine, wgpu-hal, naga, accesskit_*). Keep every entry at the same rev.
4. Read, in this order: Rune `README.md`, `crates/rune/README.md`, `examples/hello`, `examples/kit-gallery`, `examples/android-hello`, `examples/android-gallery`, `ANDROID.md`, `docs/dev/gpu-views.md`, `crates/rune-media/src/video/mod.rs`, `crates/rune-image`.
5. Use a target dir outside the repo; check `df` before large builds.

## Architecture mapping

| Concern | GPUI experiment | Rune port |
|---|---|---|
| Data/sources/cache/settings | `core/` | same `core/` |
| App state/generations | `app/src/model.rs` | `rune/app/src/model.rs` (reuse the same logic; no GPUI types) |
| Shell/root, settings modal | `app/src/root.rs`, `settings.rs` | `rune/app/src/app.rs`, `state/mod.rs`, `view/settings.rs` |
| Grid | `leaf-widgets::waterfall` | `grid/layout.rs` + `view/grid/*` over `core::waterfall_layout`/`core::justified_layout` + absolute positioning + virtualization |
| Pager physics | `leaf-widgets::pager` | `detail/pager.rs` (Flutter PageView constants, `set_scale_factor`, handoff) |
| Zoom | `leaf-widgets::zoomable` | `detail/zoom.rs`; input from Rune touch/mouse |
| Video chrome | `leaf-widgets::video_controls` | `view/detail/chrome.rs` |
| Video engine | `leaf-media` + `mpv-engine` | `detail/video/*` (app-local boundary; shared crate deferred) |
| Android host | `android/` + `vendor/gpui-mobile` | `rune/android/build.sh` (Gradle-free Kotlin host) |

## Feature parity matrix

Everything below must work before the comparison. "Same" means same behavior, not same code.
`[x]` = test/headless evidence (or a direct code path with no external dependency); `[ ]` = live-network, real-display, phone-smoke or otherwise not yet exercised.

### App shell and persistence
- [x] Dark theme, top bar, grid/detail pages, settings modal (inline, as now). Headless `rune-stage7a.json` / `rune-stage6a-settings.json`.
- [x] Restore source + last query on startup; silent re-authentication held before the restored search. Config round-trip; startup/auth tests cover stored-account success, failure/prompt, source switch and late answers; live Sankaku auth pending.
- [x] `$XDG_CONFIG_HOME/leafbooru/config.json` compatible with `core::StoredSettings`. `config_schema_is_unchanged`.
- [x] Run the port with isolated `XDG_CONFIG_HOME`/`XDG_CACHE_HOME` so it does not share state with the GPUI app during comparison. Used by the headless runs.

### Search and sources
- [x] Source picker: fixture, Gelbooru, Sankaku. Settings tree keys `source-*`.
- [ ] Query input with Enter-to-search; status line; error surface; retry. Input/status in the headless tree; error/retry not exercised.
- [x] Gelbooru credentials (user/API key) and Sankaku account fields; one `sign in` action that saves and authenticates, `AuthPhase` status, `sign out` refresh and `forget saved login`. Paste/sign-out/sign-in/late-answer tests; live Sankaku sign-in pending.
- [ ] Sankaku 200-post anonymous cap: stop auto-paging, show sign-in footer, clear errors on sign-in. Implemented; live cap not exercised.
- [x] Auto-paging only on the grid page. `wheel_near_end_requests_the_next_page`; near-end work is in the grid poll.

### Grid
- [x] Waterfall (default) and justified rows; live switch from settings. `justified_matches_core_layout_for_200_aspects`, `grid_counts_follow_the_layout_mode`.
- [x] Waterfall tile width 160–420; justified row height 140–360. `spec_defaults_and_clamps_follow_the_port_map`, slider tests.
- [x] Thumbnails via a worker (no blocking render), AVIF decode, LRU/GPU eviction. `rune_decodes_avif_stills`, `lru_eviction_protects_visible_ids`, thumb-pool tests.
- [x] Paging near the end; cursor forwarding; duplicate-ID drop; no blank viewport. `fixture_grid_has_no_blank_band` (20/240); core paging test.
- [x] Smooth wheel scrolling; drag-to-scroll with momentum (desktop). Drag tests; smooth wheel is Rune's native glide and the stored field is unused (deviation).
- [x] Static thumbnails in the grid (animation in detail only). Grid items call `file_scaled`; `tile.animated` is detail metadata.
- [ ] Sign-in footer at the cap. Implemented; live cap not exercised.

### Detail
- [x] Full media (1600 px tier); correct aspect/letterbox. `native_tier_only_when_zoomed`, `zoom_requests_native_once_and_drops_at_rest`; Android stays on the display tier.
- [ ] GIF/WebP animation. Implemented through `ImageCache::file` in the native tier; no fixture animation test.
- [x] Pager: keyboard, chevrons, horizontal swipe, Flutter-style physics; back/Esc. `pager_page_keys_move_pages`, pager unit tests, detail headless tree.
- [x] Zoom/pan (pinch on Android, wheel/drag on desktop). Zoom unit tests; Android pinch is code-only until the phone smoke.
- [x] Zoomed pan fling direction/consistency. 2-D 100 ms `detail/velocity.rs` tracker fed by `Drag::time()`; page changes keep zoom (`update_zoom_bounds` re-clamps); neighbour previews use `Zoom::bounds_for`; `edge_paging` (default on) gates the edge handoff; an unzoomed vertical release dismisses. Tests: `detail::velocity::tests::*`, `view::detail::input::tests::{zoomed_release_*, swipe_*, edge_paging_*}`, `detail::zoom::tests::bounds_for_*`.
- [x] Tags/facts sheet; source link; download progress for full media. Sheet tests and `rune-stage6d-detail.json`.
- [x] Fullscreen: hide the top bar on detail. Detail tree has no `topbar`; media is full-window under the system bars, chrome/sheet use the safe content rect.
- [x] Blurred ambient background: one page-level `Pixels` texture from a 64 px cover-cropped decode, three box-blur passes, 0.64 wash baked in; CPU blend of the base/next pair only while the pager moves. No `El::blur`/`.cache()`, no dissolve, no per-slot ambient. Tests: `detail::ambient::tests::*`, `view::detail::media::tests::{ambient_*,neighbor_preview_*}`.
- [x] Video post: desktop playback (Phase 5) and Android AHB playback. Android uses an `ImageReader` → `AHardwareBuffer` → `NativeSurface` (`hwdec=mediacodec`); pager/zoom/dismiss/clip work. Fixture 640×360 and 1080p60 are smooth; 4K60 is UI-bound. Standard controls + buffered/speed; audio/HEVC/AV1/lifecycle unverified.

### Video (desktop; Android AHB)
- [x] Play/pause, seek, volume/mute, loop, buffer/cache state. Chrome tests and `the_fixture_clip_renders_a_frame`.
- [ ] Authenticated/streamed URLs with headers. Implemented in `detail/video/worker.rs`; no live stream/header test.
- [x] No frozen first frame; no stretched video; resize works. Fixture frame test and `render_size_never_upscales_the_source_and_stays_even`; real-display pacing pending.

### Settings
- [x] Source cards + credentials. Settings tree and `gelbooru_paste_fills_fields`.
- [x] Video prefs (volume, muted, loop). Controls wired; settings tree.
- [x] Cache: size, path, clear. `cache_clear_resets_video_tiles`, `cache_clear_reloads_detail`.
- [x] Layout: waterfall/justified, tile width, row height, drag. Slider/layout tests; smooth-wheel field retained but hidden (deviation).
- [x] Performance HUD (frame time; CPU if cheap). HUD tests and the headless HUD snapshot; CPU-only.
- [x] Motion: one-shots only, reduce-motion honored. `reduced_motion_from_cx` and pager/zoom reduce-motion tests.
- [x] No `frosted_tags` UI. The settings tree has no frosted control; the stored field remains for schema compatibility.

### Android
- [x] Rune host launches; grid loads on the phone. Home/return/rotation code paths exist; not rechecked in the final smoke.
- [~] IME for search and credential fields. Code + emulator only; not in the final phone smoke.
- [x] Safe-area insets (status/nav/IME). Phone smoke.
- [~] Back navigation. Code + emulator only; not in the final phone smoke.
- [~] Pinch zoom in detail. Code-only; double-tap zoom was phone-tested on video. Pinch still needs a real two-finger run.
- [x] 120 Hz pacing; no idle redraw. Fixture grid 8.38 ms mean, p50 8.35, p95 8.56, ~119 fps on `53432e1` (same as `1ecebea`); the first-gesture ramp and #4999 sheet burst are fixed. The remaining tail is present/pacing. See `docs/notes/2026-12-08-android-120.md`.
- [x] APK with a distinct `applicationId` (`dev.foxyz.leafbooru.rune`) so both apps coexist. Release APK 20.6 MB at the rework pin, 23.3 MB on the #4979 build, 30.2 MB on `53432e1`.
- [x] `libmpv.so` for arm64 is packaged (12.4 MB). Android video is the `ImageReader` → AHB → `NativeSurface` path on the direct-sampled importer (#5300); 1080p60 and 4K60 landscape are smooth, full-height portrait rendering stays capped.

### Accessibility and quality
- [x] Labels/roles for tiles, buttons, inputs, pager. A11y tests in `view/controls.rs`, `view/grid`, `view/settings`, `view/detail`.
- [ ] No crashes over open/close/scroll/seek loops. Not exercised beyond the test suite.
- [x] Headless PNG + element-tree capture at each milestone. Artifacts under `/tmp/opencode`; not committed.

## Milestones and gates

**M0 — Skeleton (gate: it runs).**
- `rune/` workspace; hello window on Linux; Android hello on the phone; Windows compiles.
- Headless PNG capture works; record the command.
- Commit; note the Rune rev.

**M1 — Data + waterfall grid (gate: 200 tiles, no blank).**
- `core` wired; fixture source; search; thumbnails; waterfall; paging; cap.
- Measure first-grid time and scroll p50/p95 on Linux.
- AVIF thumbnails load; eviction does not leak.

**M2 — Grid parity (gate: matrix grid rows all checked).**
- Justified mode; sizing; smooth/drag; dedupe; sign-in footer; static previews.

**M3 — Detail parity (gate: matrix detail rows all checked).**
- Pager physics; zoom; full media; GIF/WebP; tags; progress; fullscreen.

**M4 — Settings + persistence (gate: restart restores everything).**
- All settings from the matrix; credentials; cache clear; HUD; reduce motion.
- Verify `core` writes the same config schema.

**M5 — Desktop video (gate: 30/60 fps, seek, headers).**
- Choose the engine path (below); implement; measure start/seek latency and dropped frames.
- Android stays placeholder.

**M6 — Android parity (gate: phone smoke).**
- IME, insets, back, pinch, 120 Hz; APK; measure frame stats.
- Status 2026-12-09: partial phone smoke (launch/grid/swipes/insets/detail) passes; IME/Back/pinch
  are still code + emulator only. 120 Hz is not reached (~113-114.4 full grid, ~117.0-117.5
  blank on merged #4986; the remaining ~2% tail is present/pacing). The gate stays open.

**M7 — Parity audit + comparison (gate: report).**
- Walk the matrix; any unchecked item blocks the comparison.
- Measure both stacks on the same machine/phone/fixtures; write `docs/notes/2026-12-XX-rune-port.md` and a comparison table.
- Recommend keep/switch, with numbers.

**Progress (2026-12-08):** M0–M5 code is in `rune/`; M6 built the APK but has no phone smoke; M7 has not started. The matrix above is the current audit.

## Video plan (Phase 5 + Android)

Current behavior: `leaf-media`/GPUI uses `mpv-engine` `render_sw` into BGRA frames, then GPUI
`DynamicTexture`. The Rune desktop path uses the same `mpv-engine` in `detail/video/worker.rs`,
rendering into a Rune `Pixels` handle. Android does **not** use software frames: Kotlin creates
an `ImageReader` at the contained media size and passes its Surface to mpv as `wid`
(`hwdec=mediacodec`, `vo=gpu`, `gpu-context=android`); each `Image`/AHB/fence goes through
`rune/video-android`, `NativeSurface::push_hardware_buffer`, and the detail element draws it.
The old `detail/video/android.rs` placeholder is gone.

Rune's own `rune-media` video supports macOS (AVPlayer), Windows (Media Foundation), and web;
**Linux has no decoder backend**, and Android is unsupported. So both Linux and Android use the
mpv path.

Order of attempts:

1. **Desktop software frames (done).** `mpv-engine` `render_sw` -> one reused buffer ->
   Rune `Pixels::replace`; 30-60 fps, capped at 1920x1080, no per-frame allocation.
2. **Android AHB video (done, current).** #5022 provides
   `GpuFrameHandle::HardwareBuffer` / `VK_ANDROID_external_memory_android_hardware_buffer` on
   `53432e1` (#5300 direct-sampled import, on top of `1ecebea`). Kotlin `ImageReader` → AHB + sync fence → `NativeSurface`; video is a normal Rune
   element, so pager/zoom/dismiss/clip work. `libmpv.so` is packaged by
   `rune/android/build.sh`, `hwdec=mediacodec`, bilinear scaling. Fixture 640×360, 1080p60 and
   4K60 landscape are smooth (4K60 at 1220×686: p50 17.6/p95 34.0 ms; was 25.2/75-92 on
   `1ecebea`); the 1920×1080 render cap stays deliberate because full-height portrait
   rendering (1080×1920 / 1220×2170, p50 ~41-42 ms) is still GPU-bound. Audio, HEVC/AV1 and
   background/rotation lifecycle remain unverified.
3. **Direct-sampled AHB (done).** #5300 landed `ImportMode::DirectSample` for standard RGB
   AHBs plus an allocation cache; the pooled copy/blit remains the fallback for other
   formats. Remaining cost is portrait full-height render pixels. See `docs/25-VIDEO-ZERO-COPY.md`.
4. **Linux native surface (optional).** `NativeSurface`/`gpu_view` with mpv's DMA-BUF export;
   not required for parity.
5. **Windows/macOS.** Use whichever is less work: the same mpv path, or Rune's native player.
   Headers/controls parity decides. Linux remains the reference.

Refactor rule: prefer a small `rune/app` adapter around `mpv-engine` over touching `leaf-media`.
Once Android uses the same session, a UI-agnostic `mpv-session` split is justified; keep the
GPUI build green.

## Android host plan

- Start from `examples/android-hello`/`android-gallery`; keep Rune's Kotlin `RuneActivity`/`RuneView`, `Choreographer`, `InputConnection`, selection, and insets.
- Rune's examples ship no Gradle project. The app uses `rune/android/build.sh` (`kotlinc` + `aapt2` + `d8` + `apksigner`, Kotlin sources from the pinned checkout); a Gradle host is only worth adding if the script blocks the phone loop.
- Set `applicationId dev.foxyz.leafbooru.rune`.
- The Rust lib is the app. `libmpv.so` for arm64 is packaged; the Android backend is the verified `ImageReader` → AHB → `NativeSurface` path. 1080p60 is smooth; 4K60 is UI-bound by #5022's copy + decode. Zero-copy AHB sampling is the next upstream lever.
- Verify IME with Gboard, insets with the keyboard open, back, rotation, and re-entering from Home.
- Pinch: use Rune's multi-touch if it exposes pinch; otherwise synthesize it from two pointers in the detail view.

## Verification and dev loop

- **Desktop:** `cargo run --manifest-path rune/Cargo.toml --release -p rune-leafbooru` (or run from `rune/`). Run with isolated `XDG_CONFIG_HOME`/`XDG_CACHE_HOME`.
- **Headless:** use Rune's headless mode (see `rune-cli` and the examples) to render PNGs and dump the element tree at each milestone. Add `--realtime` when the run must execute `on_ready` (restored search, silent auth, cache scan); virtual-time headless does not. Keep artifacts out of git.
- **Android:** `bash rune/android/build.sh --release --abi arm64-v8a` (Gradle-free host); install with `adb install -r`; smoke with `adb shell input`; frame stats with `dumpsys gfxinfo`/SurfaceFlinger.
- **Windows:** `cargo check`/`build` first; run on hardware when available.
- **Real-display testing is user-owned:** don't launch GUI apps or send input while the user is testing.

## Measurement protocol

1. Before Rune, measure the current GPUI build on the same machine and phone with the same fixtures/query. Record startup, first grid, scroll p50/p95/p99, CPU, RSS, APK size, build time.
2. Repeat with Rune after M7 parity. Same content, same window size, same display refresh.
3. Video: start latency, seek latency, dropped frames, CPU.
4. Write the raw numbers and the method; no adjectives. The comparison doc is the deliverable.

## Rules for the implementing agent

- Read `AGENTS.md`, `docs/STACK.md`, `docs/research/2026-12-07-ui-framework-scout.md`, and Rune's docs/examples first.
- Stay inside `rune/` plus additive `core/` changes; the GPUI workspace must keep compiling.
- Pin Rune; if an API is missing, patch locally (vendor or `[patch]`) and record it; open an upstream issue.
- Commit per milestone; keep `docs/notes/2026-12-07-rune-port.md` updated with rev, commands, deviations, and numbers.
- No glass, no iOS, no web, no new features beyond Android video (now in scope).
- Synthetic fixtures by default; real Sankaku only with `rating:s`; never log credentials.
- Check disk before builds; target dir outside the repo.

## Deliverables

- `rune/` app running on Linux and Android, Windows compiling/running.
- The parity matrix fully checked (or a documented deviation list).
- `docs/notes/2026-12-07-rune-port.md` with the Rune rev, commands, deviations, and measurements.
- A comparison report against GPUI and Flutter on the same hardware.
- A recommendation: keep Rune, keep GPUI, or run a second focused spike.

## Open decisions (defaults chosen)

- **Windows:** compile/run in M0, measure after the Linux+Android gate. Default: not a blocker.
- **Titlebar:** use Rune's window chrome; if client-side decorations are unavailable, ship the default frame and record the deviation. Not a comparison blocker.
- **Android video:** in scope; `ImageReader` → AHB → `NativeSurface` on `53432e1` is current (direct-sampled). 1080p60 and 4K60 landscape smooth; full-height portrait rendering capped.
- **Config isolation:** separate `XDG_CONFIG_HOME`/`XDG_CACHE_HOME`; no `core` change unless an env override is cleaner.
- **Shirei:** fallback, triggered only by a Rune parity/measurement failure; no parallel full port.
