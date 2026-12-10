# Runebooru — project facts

Experimental Rust booru client (Sankaku/Gelbooru + synthetic fixtures) built on
[Rune](https://github.com/anomalyco/rune): one codebase for Linux desktop and
Android, pursuing measured performance over the previous Flutter build.
Source-only repo for now; no releases yet.

## Stack

- Rune pinned at `1ecebea04b36840966795535db76f77587939445` (dev: #5022 Android
  AHB import, #5006 layer reuse). `rune/Cargo.toml` is the pin; `build.sh`
  fails on a `RUNE_SRC` mismatch. Fallback `2b3fcfdaa` lacks the AHB path.
- `core/` — models, sources, cache, fixtures, waterfall layout. UI-agnostic,
  reused with `default-features = false`.
- `rune/` — separate workspace: `app/` (state/view/grid/detail/video),
  `video-android/` (JNI ImageReader/AHB bridge), `android/` (Kotlin host,
  Gradle-free `build.sh`).
- `vendor/mpv-engine` — mpv wrapper (desktop `render_sw`, Android `wid`).

## Commands

- Tests: `cargo test --manifest-path rune/Cargo.toml -p rune-leafbooru` (176).
- Desktop: `cargo run --manifest-path rune/Cargo.toml --release -p rune-leafbooru`
  (needs system libmpv).
- Android APK: fetch a Rune worktree at the pin, then
  `RUNE_SRC=<checkout> MPV_LIBRARY_DIR=<arm64 libmpv dir> bash rune/android/build.sh --build-only --release --abi arm64-v8a`.
  APK lands in `rune/android/build/arm64-v8a/`.
- Headless: `cargo run --manifest-path rune/Cargo.toml -p rune-leafbooru -- --snap <png> --tree <json> --realtime`
  (debug build, or release with `--features tooling`).

## Gotchas

- Android video is in Rune's scene (`push_hardware_buffer`): the `ImageReader`
  must stay RGBX_8888 (mpv EGL output format 0x2; RGBA mismatches). The Java
  image closes in Rune's `on_release`; generation numbers guard stale readers.
- Keep the 1920×1080 render cap and bilinear mpv scaling until a direct-sampled
  AHB path lands upstream ([anomalyco/rune#5254](https://github.com/anomalyco/rune/issues/5254)):
  #5022 copies/blits every frame, so 4K60 is interactive but UI-bound while
  1080p60 is smooth. `vo=mediacodec_embed` was tested and rejected (native-size
  AHBs make the importer blit full 4K; see `docs/21-MPV-ANDROID-EXPERIMENT.md`).
- `ensure_detail_media` waits for a real detail size on Android; `on_layout`
  retries. Opening a video before layout creates a 2×2 reader.
- Detail: page changes keep zoom; neighbour previews use the retained zoom
  transform; unzoomed vertical release dismisses (media only, ambient fixed).
  Ambient is one 64 px box-blurred `Pixels` texture — no `El::blur`/dissolve.
- Credentials live in the local config in plain text; never log them.
- Fixtures are synthetic by design; never commit real-post media or screenshots.
  Real Sankaku only with `rating:s` when explicitly needed for a smoke test.
- Real-display testing is user-owned: don't launch GUI apps or send input to a
  phone the user is testing.
