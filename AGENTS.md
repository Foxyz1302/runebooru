# Runebooru — project facts

Experimental Rust booru client (Sankaku/Gelbooru + synthetic fixtures) built on
[Rune](https://github.com/anomalyco/rune): one codebase for Linux desktop and
Android, pursuing measured performance over the previous Flutter build.
Source-only repo for now; no releases yet.

## Stack

- Rune pinned at `53432e17f1d8f8187cfb8d4f9cc91f516a66c175` (dev: #5300
  direct-sampled Android AHB import + allocation cache, on top of `1ecebea`
  #5022 AHB import and #5006 layer reuse). `rune/Cargo.toml` is the pin;
  `build.sh` fails on a `RUNE_SRC` mismatch. Fallback `1ecebea` uses the
  copy/blit importer.
- `core/` — models, sources, cache, fixtures, waterfall layout. UI-agnostic,
  reused with `default-features = false`.
- `rune/` — separate workspace: `app/` (state/view/grid/detail/video),
  `video-android/` (JNI ImageReader/AHB bridge), `android/` (Kotlin host,
  Gradle-free `build.sh`).
- `vendor/mpv-engine` — mpv wrapper (desktop `render_sw`, Android `wid`).

## Commands

- Tests: `cargo test --manifest-path rune/Cargo.toml -p rune-leafbooru` (182).
- Desktop: `cargo run --manifest-path rune/Cargo.toml --release -p rune-leafbooru`
  (needs system libmpv).
- Android APK: fetch a Rune worktree at the pin, then
  `RUNE_SRC=<checkout> MPV_LIBRARY_DIR=<arm64 libmpv dir> bash rune/android/build.sh --build-only --release --abi arm64-v8a`.
  APK lands in `rune/android/build/arm64-v8a/`.
- Headless: `cargo run --manifest-path rune/Cargo.toml -p rune-leafbooru -- --snap <png> --tree <json> --realtime`
  (debug build, or release with `--features tooling`).

## Gotchas

- Android video is in Rune's scene (`push_hardware_buffer`): the `ImageReader`
  must stay RGBX_8888 (mpv EGL output format 0x2; RGBA mismatches), 6 buffers
  (raised from 4: the freeze-on-large-videos report fits BufferQueue starvation
  — mailbox + importer cache + completion closure hold ~3 slots before mpv
  writes the next frame). The Java image closes in Rune's `on_release`;
  generation numbers guard stale readers. Stream cache is tuned for starting
  sooner: `cache-secs=30`, `demuxer-max-bytes=300MiB`, `cache-pause-wait=0.5`.
- Detail chrome is unified for images and videos: tap toggles it (bottom band
  excluded so seek/tags taps don't), it auto-hides after 3 s for images and
  playing video (paused/ended/failed/opening keep it), and it fades via
  `transition_opacity_motion` on every chrome element. System bars are hidden
  (immersive) only while in detail; the video fullscreen chip locks activity
  orientation to the video aspect (desktop: window fullscreen via Tx). The tap
  toggle is debounced 260 ms (`chrome_toggle_at`, fired in `poll_video`): a
  second press cancels it on `Down`, `double_press` cancels it too, and a slow
  double-tap inside Rune's 500 ms window restores the pre-toggle visibility
  (`chrome_toggle_fired`) — double-taps must not flicker chrome. Pan, paging
  and pinch never resurrect hidden chrome. On video, double-tap thirds are
  left −10 s / centre play-pause / right +10 s; on images double-tap zooms.
- Loading UI in detail is unobtrusive: poster preview at the contained rect, a
  small bottom-left status chip (spinner `LoopSpec::rotation(1.0).fps(24.0)`,
  `bytes · %` for downloads) and a hairline progress bar on the image's bottom
  edge — no centred dialog.
- Debug HUD (`settings.perf_hud`, `view::hud_overlay` on grid and detail):
  frame graph + p50/p95 line plus thumb stats, or the video stats line while
  playing (`VideoSession::stats_line`: codec · hwdec · sizes · fps · vo/dec
  drops · pushes). Desktop samples come from `App::on_frame_encoded`; the
  Android host never fires it, so poll intervals are sampled instead
  (`state::hud::note_poll_frame` from `poll`, accepting 1-100 ms).
- Icons are Lucide glyphs from the bundled subset font
  (`rune/app/assets/lucide.ttf`, registered via `AppSpec::fonts`, family
  `"lucide"`); glyph constants and `icon_chip`/`icon_text_chip` helpers live in
  `rune/app/src/view/controls.rs`. Keep visible text alongside ambiguous icons.
- Direct-sampled AHB import landed in #5300 (pin `53432e1`): 4K60 landscape at
  1220×686 measures p50 17.6 / p95 34.0 ms (was 25.2 / 75-92 on `1ecebea`), and
  capped vertical 4K60 p50 16.7 / p95 25.3 ms. Keep the 1920×1080 render cap
  anyway: full-height portrait rendering is still GPU-bound in mpv's render +
  final composite (1080×1920 p50 ~41 ms; 1220×2170 p50 ~42 ms), while
  landscape and capped sizes fit. `vo=mediacodec_embed` was tested and rejected
  (native-size AHBs; see `docs/21-MPV-ANDROID-EXPERIMENT.md`).
- `ensure_detail_media` waits for a real detail size on Android; `on_layout`
  retries. Opening a video before layout creates a 2×2 reader.
- Detail: swipe page changes reset zoom; chevron/keyboard steps keep it.
  Neighbour previews use the retained zoom transform; unzoomed vertical
  release dismisses (media only; ambient fades with the dismiss offset).
  Pinch commits are `Tx::instant()` so zoom tracks fingers 1:1.
  Ambient is one 64 px box-blurred `Pixels` texture — no `El::blur`/dissolve.
  Detail root cross-fades/blurs in and out (`Transition::blur(1.5)`).
- Credentials live in the local config in plain text; never log them.
- Fixtures are synthetic by design; never commit real-post media as fixtures.
  README screenshots are owner-provided device captures and may show real
  posts (added at the owner's explicit direction, 2026-12-10). Real Sankaku
  only with `rating:s` when explicitly needed for a smoke test.
- Real-display testing is user-owned: don't launch GUI apps or send input to a
  phone the user is testing.
