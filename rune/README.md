# rune-leafbooru

Runebooru app workspace. `core/` is reused with `default-features = false`; Rune
decodes AVIF itself. This workspace needs its own `[patch.crates-io]` block
(same URL/rev as the `rune` dependency) because Cargo does not inherit patches
from a git dependency.

Pinned Rune rev: `1ecebea04b36840966795535db76f77587939445` (**dev**, 2026-12-10: #5022 Android `AHardwareBuffer` external-texture import, #5006 isolated-layer reuse + pinned Vulkan composites; on top of #5028/#5027/#5024 and the `2b3fcfdaa` set #4995/#4997/#4991/#4993/#4986/#4979/#4971). Fallback `2b3fcfdaa` lacks AHB; `985e6868e` (#4979) and `c12eb7d0e` (#4879) are older. Bump to a newer `dev` only after re-testing the phone numbers.
Parity gate: [`../docs/RUNE-PORT-PLAN.md`](../docs/RUNE-PORT-PLAN.md). Rework status and deviations:
[`../docs/RUNE-REWORK-PLAN.md`](../docs/RUNE-REWORK-PLAN.md) and
[`../docs/notes/2026-12-07-rune-port.md`](../docs/notes/2026-12-07-rune-port.md).

## Layout

```
rune/
  Cargo.toml                 # [workspace], pinned rune, [patch.crates-io]
  app/src/
    lib.rs, main.rs
    app.rs                   # setup, on_ready, poll, on_key, spec/app
    model/{mod,source,settings_saver}.rs
    tests.rs                 # crate-level regression tests
    state/{mod,grid,grid_keys,settings,tasks,hud}.rs
    state/detail/{mod,media,video}.rs
    grid/{layout,tile,drag,thumbs}.rs
    detail/{media,pager,zoom}.rs, detail/video/{mod,worker,size,surface}.rs
    view/{mod,top_bar,controls,settings}.rs,
      view/grid/{mod,items,tile,footer}.rs,
      view/detail/{mod,media,chrome,sheet,input}.rs
    util/{format,env}.rs
  video-android/             # JNI ImageReader/AHB bridge (prepare, attach, nativeVideoFrame)
  android/                   # Gradle-free kotlinc + aapt2 host
  scripts/                   # headless smoke scripts; see scripts/README.md
  README.md
```

`shell.rs` no longer exists. The dependency direction is documented in the rework plan: `grid/*` and
`detail/*` are UI-free; `state/*` owns `Shell`; `view/*` builds `El` trees; `app.rs` wires Rune.

## Commands

Target dir outside the repo (the repo volume is tight), and a PATH that finds Cargo in
non-interactive shells:

```sh
export CARGO_TARGET_DIR=/home/foxyz/opencode-probe-target/rune
export PATH="$HOME/.cargo/bin:$PATH"
```

```sh
cargo check --manifest-path rune/Cargo.toml -p rune-leafbooru
cargo test  --manifest-path rune/Cargo.toml -p rune-leafbooru   # 176 tests
cargo run   --manifest-path rune/Cargo.toml --release -p rune-leafbooru
cargo run   --manifest-path rune/Cargo.toml -p rune-leafbooru -- --version
```

`--version` prints `0.1.0 <short-git-commit> <build-epoch>`, and the settings panel shows the same
`build ...` line, so a running desktop build or APK can be matched to its source commit.

Headless PNG and element tree. `--realtime` is required when the run must execute `on_ready`
(restored search, silent auth, cache scan); the virtual-time runner skips it:

```sh
XDG_CONFIG_HOME=/tmp/opencode/rune-cfg XDG_CACHE_HOME=/tmp/opencode/rune-cache \
  cargo run --manifest-path rune/Cargo.toml -p rune-leafbooru -- \
  --snap /tmp/opencode/rune.png --tree /tmp/opencode/rune.json --realtime
```

Big builds are capped (this machine has no swap). Lower `-j`/workers if a build is OOM-killed
inside the cap:

```sh
systemd-run --user --pipe --wait -p MemoryHigh=8G -p MemoryMax=12G -p MemorySwapMax=0 -- \
  env CARGO_TARGET_DIR=/home/foxyz/opencode-probe-target/rune \
  cargo build --manifest-path rune/Cargo.toml -p rune-leafbooru -j 6
```

Android (Kotlin host sources from the pinned Rune checkout at `$RUNE_SRC`, default
`~/sources/rune`; no Gradle project in Rune's examples):

```sh
bash rune/android/build.sh --build-only --release --abi arm64-v8a
bash rune/android/build.sh --release --abi arm64-v8a        # build, install, launch
```

The APK lands in `rune/android/build/<abi>/rune-leafbooru-<abi>.apk` in the checkout that ran the
script, not the main repository and not `CARGO_TARGET_DIR`.

`RUNE_SRC` must be a checkout at the Rune pin. To make a worktree at the current pin:

```sh
git -C ~/sources/rune fetch origin dev
git -C ~/sources/rune worktree add --detach /tmp/opencode/rune-5022 1ecebea04b36840966795535db76f77587939445
RUNE_SRC=/tmp/opencode/rune-5022 bash rune/android/build.sh --release --abi arm64-v8a
```

The manifest uses `applicationId dev.foxyz.leafbooru.rune`, minSdk 26. The release APK contains
`lib/arm64-v8a/librune_leafbooru.so`, `lib/arm64-v8a/libmpv.so` (12.4 MB) and
`assets/fixtures/clip.mp4` (283 KB); 29.75 MB APK total.
`build.sh` exports `MPV_LIBRARY_DIR` only for the Android cargo build and packages the .so; the
verified arm64 libmpv lives at `$HOME/tools/mpv-android/arm64-v8a/libmpv.so` with the job artifact
as fallback. `LeafbooruActivity.kt` extends Rune's `RuneActivity`, points core at app-private
storage (`LEAFBOORU_CONFIG_DIR` = `filesDir`, `LEAFBOORU_CACHE_DIR` = `cacheDir/media`) before the
runtime starts, votes 120 Hz with `Surface.setFrameRate`/`SurfaceControl`, and owns the video
`ImageReader`/JNI bridge. It creates the reader only when a video opens (after detail layout),
passes `reader.surface` to mpv as `wid`, and forwards each `Image`/fence to `nativeVideoFrame`.
Rune's `RuneView` also votes the highest display mode from `c12eb7d0e` on; Android 15+ still
defaults apps to 60 Hz if neither vote lands. Debug intent extras: `fixtures`, `cache`,
`ahb_fence` (default true), `detail_log`.

## Status

- Rework stages 0–7 implemented; 176 tests pass on `1ecebea`. Every app source file is under
  the ~600 non-test-line target.
- Desktop: model/search/paging, virtualized waterfall + justified grid, AVIF thumbnails, animated
  media in detail, pager/zoom/media tiers, facts sheet, settings/credentials/cache, mpv software
  video, frame-time HUD.
- Android: shared shell + Kotlin host; release APK 29.75 MB on the `1ecebea` build
  (the fixture clip is an asset). Phone smoke: grid loads from app-private storage, swipes pan
  the grid, the search capsule and detail chrome sit inside the system insets, and detail
  opens/closes from the grid. Video opens from `ImageReader` → AHB → `NativeSurface`, so the
  pager, pinch/double-tap zoom, vertical dismiss and page clipping work on video. Fixture
  640×360 plays; 1080p60 vertical is smooth (p50 17.1 ms, p95 25.8 ms, no decoder/VO drops).
  4K60 H.264 is interactive but UI-bound by decode/copy contention (p50 25.2 ms, p95 75-92 ms
  at 1220×686; 4-6 VO drops). Audio, HEVC/AV1 and background lifecycle remain unverified.
  Emulator smoke: a Sankaku search returns posts through the webpki TLS client; with Vulkan
  disabled the app falls back to GLES.
- Final verification (2026-12-08): 240-post wheel gate (12 pages, 240 unique tiles, no blank
  viewport), settings modal/sliders/HUD, detail paging/zoom/sheet, paused video, Windows check,
  GPUI regression check, Android release build — all pass. Only the first video run showed a 9 ms
  main-thread poll warning; it did not recur. See
  [`../docs/notes/2026-12-07-rune-port.md`](../docs/notes/2026-12-07-rune-port.md).
- Android phone (2026-12-10, Xiaomi 2312DRA50G, 1220x2712, 120 Hz, dev `1ecebea`):
  fixture grid 8.38 ms mean, p50 8.35, p95 8.63 (~119 fps, 1/300 2-vsync). The first-gesture
  ramp is gone; #5006 removed the old sheet-open burst. `no_images` remains diagnostic only.
  Video: 1080p60 vertical p50 17.1 / p95 25.8 ms with no drops; 4K60 H.264 p50 25.2 /
  p95 75-92 ms at 1220×686 (4-6 VO drops); 4K60 at 640×360 p50 16.9 / p95 44; 4K60 at
  608×1080 p50 25; full-screen vertical 1220×2170 p50 50.3; 4K30 p50 33.2. A 1080p60
  vertical source at 1080×1920 is p50 34.3, while the same source at 608×1080 is p50 17.1.
  The AHB import is a GPU copy, so 4K decode and Rune's copy contend on the Adreno 710; the
  1920×1080 render cap and bilinear scaling are deliberate. Measurements and history are in
  [`../docs/notes/2026-12-08-android-120.md`](../docs/notes/2026-12-08-android-120.md).

## Deviations

- Android uses the display media tier only; animated media shows frame 0. Video is drawn in
  Rune’s scene through mpv → `ImageReader` → AHB → `NativeSurface`; pager, zoom, dismiss and
  clipping work on it. The import is a GPU copy, so 1080p60 is smooth but 4K60 is UI-bound
  (~30-40 fps on this phone); the render cap is 1920×1080. Audio, HEVC/AV1 and background
  lifecycle remain unverified.
- Android TLS pins Mozilla roots (`webpki-root-certs`) instead of Android's platform verifier: Rune's host never initializes `rustls-platform-verifier`, and the Gradle-free APK has no Kotlin component for it.
- Smooth wheel is Rune's native glide; `StoredSettings.smooth_scroll` is retained but hidden.
- The shared `crates/mpv-session` extraction is deferred; `detail/video` is the app-local boundary. Desktop uses `render_sw` into `Pixels`; Android uses `detail/video/surface.rs` + `rune/video-android` with Kotlin's `ImageReader` Surface as mpv `wid`, `hwdec=mediacodec`, and `NativeSurface::push_hardware_buffer`. A direct/zero-copy AHB sample remains upstream work; #5022’s Android contract copies into Rune’s pooled texture.
- Video chrome has the standard set plus a buffered-extent track and a speed chip (0.5/1/1.5/2×); frame-step, media-key handling, uosc-style band/hover tips and double-tap-thirds seek are not implemented.
- HUD reports `update_ms + encode_ms`, refresh and skipped frames, not scanout latency. It has no
  Android samples: Rune's Android host still does not wire `App::on_frame_encoded`. Use
  `LEAFBOORU_FRAME_LOG=1` (or `RUNE_COMMIT_BUDGET_MS=8`) on Android.
- Android uses `1ecebea` with default `Linear` (~119 fps). Reverting to `c12eb7d0e` needs
  `ImageFilter::Nearest` on grid tiles (~80.6 fps vs 58.7 with Linear). The grid draws under both
  system bars (`safe_top` joins `spec.top_inset`, `safe_bottom` joins `content_height`); tile
  hover is desktop-only; detail paging/zoom use the 2-D 100 ms tracker and prefetch neighbour
  previews. A page change keeps zoom; `edge_paging` gates the edge handoff; an unzoomed vertical
  release dismisses the post; the ambient is one 64 px box-blurred `Pixels` crossfade with a
  bake-in wash (no `El::blur`/dissolve).
- Sign-out clears the session but keeps stored credentials; `forget saved login` clears them.
  Gelbooru still sends the stored credentials.
- The Android host is `rune/android/build.sh` (`kotlinc` + `aapt2` + `d8` + `apksigner`), not the
  Gradle project named in the original plan.

## Scripts

`rune/scripts/` holds the fixture-only headless smoke scripts: `grid-240.json` (12-page scroll
gate), `settings.json` (modal, a11y, HUD toggle), `detail.json` (pager, zoom, facts sheet) and
`video-paused.json` (libmpv idle). `rune/scripts/README.md` has the exact commands, all with
`--realtime`. Artifacts go under `/tmp/opencode`, never in git.
