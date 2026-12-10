# Stack

As of 2026-12-07 (HEAD `c4a7aca`). `Cargo.toml` and `Cargo.lock` are authoritative; this page explains the choices and the deliberate non-goals.

## Layers

| Layer | Choice | Why |
|---|---|---|
| UI facade | `gpui-kit 0.11.0` + `gpui-component` | `component::Root` hosts sheets/dialogs/notifications; settings, inputs and mobile affordances exist |
| Engine | `gpui-fast 0.1.19` via the `gpui-fast` feature | Retained layout and `DynamicTexture`; `gpui-pre` has no public dynamic-texture path |
| GPU | `wgpu 30.0.1` | One wgpu in `Cargo.lock`; matches `mpv-engine`'s `wgpu` feature |
| Mobile | `vendor/gpui-mobile` over gpui-fast | The only mobile `Platform` implementation for this engine; patched locally |
| Desktop video | software RGBA → BGRA `DynamicTexture` | Desktop DMA-BUF is not wired; one texture upload per frame |
| Android video | mpv `hwdec=mediacodec` → Kotlin `ImageReader` → `AHardwareBuffer` + fence → `NativeSurface` via `rune/video-android` | In Rune’s scene: pager/zoom/dismiss/clip work. 1080p60 smooth; 4K60 interactive but UI-bound because #5022 copies and 4K decode contends. Render cap 1920×1080; zero-copy is the next lever |

## Why `gpui-fast`, not `gpui-pre`

`gpui-pre` (Zed's snapshot) is the default `gpui-kit` backend and has retained layout, but it has no public dynamic-texture/GPU-context path, so video would need a native overlay or a renderer patch. `gpui-fast` exposes `DynamicTexture`, `gpu_wgpu_context()` and retained scroll layers. Both pin wgpu 30.0.1.

## Mobile

- Base: `longbridge/gpui-mobile` (the `gpui-pre-mobile` packaging fork), same codebase as `itsbalamurali/gpui-mobile`.
- Local patches: engine repointed to gpui-fast, `WgpuContext::new` surface config, Android two-finger pinch, real insets. See `vendor/gpui-mobile/PATCHES.md`.
- Upstream stance: gpui-fast does not target mobile (its Android perf PRs were closed). Treat the port as ours; rebase on gpui-fast upgrades deliberately.
- Vegetation to harvest: itsbalamurali PRs (refresh-rate pacing, touch timestamps, TalkBack, Java natives, system chrome), `mhr-gpui`'s screenshot/scroll harness, Ghostex's build/smoke scripts.

## Feature flags

| Crate | Feature | Effect |
|---|---|---|
| `app` | `avif-native` | Desktop AVIF decode via dav1d |
| `app` | `desktop` | Desktop-only wiring |
| `app` | `video` | `leaf-media` + video chrome |
| `leaf-widgets` | `waterfall` | Retained grid + GPU atlas eviction |
| `leaf-widgets` | `pager` | Flutter PageView physics |
| `leaf-widgets` | `zoomable` | Zoom state |
| `leaf-widgets` | `video` | Video chrome |
| `core` | default `avif-native` | Decode AVIF previews |
| `android` | `default-features = false` | No dav1d; Android decodes AVIF via the platform |

Note: `android/Cargo.toml` still carries a stale comment about dav1d; the app drops `avif-native` on Android.

## Deliberate non-goals (for now)

- Desktop zero-copy video (DMA-BUF export) — software upload is shipped.
- Android zero-copy video — plan only; see `docs/25-VIDEO-ZERO-COPY.md`.
- Native full-resolution zoom tier — `Full` is capped at 1600 px.
- A second UI shell for Windows — same codebase, D3D11 backend.

## Video status

- Desktop: `mpv-engine` software render → BGRA `DynamicTexture`; headers via `MediaLocation.headers`; 33 ms tick, 1920×1080 cap.
- Android: not implemented; the vendored `libmpv.so` is GLES/EGL only (`-Dvulkan=disabled`). Request `hwdec=mediacodec` with `vo=gpu` + `gpu-context=android`; mpv selects the `aimagereader` interop.

## Under evaluation

Rune (`anomalyco/rune`) is the active port under `rune/` (rework stages 0–7 implemented); Shirei (`hasenj/go-shirei`) remains the fallback. The keep/switch decision is still open; see `docs/research/2026-12-07-ui-framework-scout.md`, `docs/RUNE-REWORK-PLAN.md` and `docs/RUNE-PORT-PLAN.md`.
