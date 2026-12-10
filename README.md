# Runebooru

A fast booru client for Android and desktop, built with [Rune](https://github.com/anomalyco/rune) in Rust.

Runebooru is an experimental client for booru-style imageboards (Sankaku, Gelbooru,
and a built-in synthetic fixture source). One codebase targets Linux desktop and
Android. The goal is a client that feels native at 120 Hz and handles video
without the embedding compromises of the previous Flutter build: mpv decoding
with MediaCodec on Android frames delivered through an `ImageReader` /
`AHardwareBuffer` into Rune's own scene, so paging, pinch zoom, swipe-dismiss
and clipping all work on video posts.

Status: source-only for now; no releases yet. Android is the primary target
(device-verified on a Xiaomi 2312DRA50G, Adreno 710, 1220×2712 @ 120 Hz);
desktop runs the same app shell. 1080p60 video is smooth; 4K60 is interactive
but currently UI-bound by an upstream AHB copy
([anomalyco/rune#5254](https://github.com/anomalyco/rune/issues/5254)).

## Building

Desktop (Linux; needs a system libmpv for video):

```sh
cargo test --manifest-path rune/Cargo.toml -p rune-leafbooru
cargo run --manifest-path rune/Cargo.toml --release -p rune-leafbooru
```

Android (arm64 APK; needs the Android SDK/NDK, kotlinc, and an arm64
`libmpv.so` such as the media_kit libmpv build):

```sh
git -C ~/sources/rune fetch origin dev
git -C ~/sources/rune worktree add --detach /tmp/rune-1ecebea 1ecebea04b36840966795535db76f77587939445
RUNE_SRC=/tmp/rune-1ecebea MPV_LIBRARY_DIR=/path/to/dir-with-libmpv \
  bash rune/android/build.sh --build-only --release --abi arm64-v8a
# APK: rune/android/build/arm64-v8a/rune-leafbooru-arm64-v8a.apk
```

`build.sh` fails if `RUNE_SRC` is not at the pinned Rune rev in
`rune/Cargo.toml`. Headless smoke (debug build or `--features tooling`):
`cargo run --manifest-path rune/Cargo.toml -p rune-leafbooru -- --snap <png> --tree <json> --realtime`.

## Layout

```
core/                 models, sources, cache, fixtures, layout (UI-agnostic)
rune/app/             the Rune app: state, views, detail pager/zoom/video
rune/video-android/   JNI ImageReader/AHB bridge for Android video
rune/android/         Gradle-free Kotlin host + packaging (build.sh)
vendor/mpv-engine/    mpv wrapper used by both desktop and Android video
fixtures/             synthetic fixture media (generated, no real posts)
docs/                 stack notes, measurements, port plans
```

See [`docs/README.md`](docs/README.md) and [`rune/README.md`](rune/README.md)
for details. Credentials are stored in the local config file in plain text
(same policy as most booru clients) and are never logged.

## License

MIT OR Apache-2.0, at your option. See `LICENSE-MIT` and `LICENSE-APACHE`.
`vendor/mpv-engine` carries its own MIT/Apache-2.0 licenses.

Not affiliated with Rune/AnomalyCo or with any booru site.
