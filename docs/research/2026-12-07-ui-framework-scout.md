# UI framework scout — 2026-12-07

**Status:** research snapshot; decision pending. No code written.

Criteria: one codebase for Android + Linux/Windows desktop; composable custom layout/scroll/paint (Flutter-style, not fixed widgets); patchable source; media (AVIF/GIF/WebP, atlas/cache, video or external GPU textures); fast agent loop (headless render, hot reload). Rust is not required.

## Shortlist

| Candidate | Verdict | Evidence |
|---|---|---|
| **Rune** (`anomalyco/rune`) | Spike candidate | MIT; created 2026-10-22; own renderer/layout/text; Android (Kotlin host over `SurfaceView` + `Choreographer`, Vulkan/GLES, IME, selection, TalkBack, haptics, insets) and iOS (Metal, `CADisplayLink` 120 Hz); `rune-image` (AVIF via rav1d, JXL, GIF/WebP, atlas, cache); headless PNG/element-tree; `rune-cli` watch loop. No Android video: `rune-media` covers macOS/Windows/web and reports `Failed` elsewhere. |
| **Shirei** (`hasenj/go-shirei`) | Spike candidate | Zlib; v0.10.0 2026-11-24; Go immediate mode; `Float(x,y)` gives arbitrary placement (justified/masonry by your own math), per-container process/paint; Android NativeActivity (no Gradle, minSdk 21); video decoders per platform; `ExternalFrame`/`UseExternalImage` accepts IOSurface/D3D11/NV12/DMA-BUF/Android SurfaceTexture; headless `RenderToImage`/`Snapshot`. Gaps: no AVIF/animated GIF-WebP, no 2-D virtualizer, no vsync pacing, no mpv integration. |
| **nanoui** (`justrach/nanoui`) | Out | Zig; Android/Linux/Windows; portable decoders are PNG/JPEG/GIF/SVG only (`src/ui/images.zig` returns false before WebP/AVIF on non-Apple); GIF first frame only; no GL/EGL external texture on Android/Linux; no video; no hot reload. |
| **whisker** (`whiskerrs/whisker`) | Out | Android maps elements to Android views (native), so custom paint is bounded to a surface escape hatch; media is Coil/Kingfisher/ExoPlayer; no headless runner; one human + agents; 68 releases in 7 months. |
| **Valdi** (`Snapchat/Valdi`) | Out | Native views, iOS/Android/macOS only — no Linux/Windows. |
| **gooey** | Out | No Android. |
| **AntiWebUI, QuickGUI, MewUI, EUI-NEO** | Out | Desktop-only (or no mobile), or explicitly experimental. |

## What a spike would have to settle

- **Rune:** does the Android build run on the phone at 120 Hz, and does `rune-image` handle Sankaku AVIF at the sizes used? Android video remains missing, so the video seam is desktop-only.
- **Shirei:** can a 300-tile AVIF waterfall scroll without GC jank and without vsync pacing? You bring AVIF/animation decode and 2-D virtualization.
- **GPUI (incumbent):** already has the app; the open question is measured scroll perf on the phone and the cost of maintaining `vendor/gpui-mobile`.

## Sources

- https://github.com/anomalyco/rune (README, `ANDROID.md`, `IOS.md`, `crates/rune-media`, `crates/rune-image`)
- https://github.com/hasenj/go-shirei (README, `docs/android.md`, `docs/video.md`, `attrs.go`, `images.go`)
- https://github.com/justrach/nanoui (`src/ui/images.zig`, `src/ui/gif_decode.zig`, `docs/cli.md`)
- https://github.com/whiskerrs/whisker (`whisker.rs/docs/how-it-works.md`)
- https://github.com/Snapchat/Valdi (README)
- Deep-dive reports: Shirei (2026-12-07), nanoui (2026-12-07), whisker (2026-12-07), docs audit (2026-12-07)
