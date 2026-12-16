# Docs index

Start with `AGENTS.md` and `docs/STACK.md`. Everything else is either a dated research snapshot, a note, or a historical document carrying a `Status:` banner.

## Current

| Doc | What it is |
|---|---|
| `AGENTS.md` | Stack, commands, structure, gotchas |
| `docs/STACK.md` | Current stack, flags, non-goals, video status |
| `docs/RUNE-PORT-PLAN.md` | Feature-parity gate for the Rune port; checked rows are test/headless evidence |
| `docs/RUNE-REWORK-PLAN.md` | Implemented and verified plan: parity fixes, UX/a11y cleanup and `rune/app` module split (stages 0–7) |
| `docs/GOAL.md` | The anchor: what "better" means, metrics, non-goals |
| `docs/00-CONTEXT.md` | Product/portfolio context (dated 2026-11-25) |
| `docs/23-REBUILD-NOTES.md` | As-built notes for the gpui-kit rebuild (as of `c4a7aca`) |
| `docs/24-FROSTED-GLASS.md` | Frosted/Liquid Glass feasibility and the shipped chips |
| `docs/25-VIDEO-ZERO-COPY.md` | Video strategy and the Android zero-copy plan |

## Rune port notes

Working notes for the parity port; status, commands and measurements are current as of 2026-12-10.
Rune pin is `146d838c4` on main (dev incl. #6840 backdrop-pyramid reuse, #6637/#6638, #6615 Android ScrollBlit; fallback `a17957657`). Unmerged `pin-latest` branch bumps to `43bdb657d` + opaque-sheet toggle, pending owner verdict. Grid scroll holds ~119 Hz overlays-on; detail swipe ~110 Hz; settings sheet 8.2/12 ms. Details sheet: translucent form cannot ScrollBlit by compositing semantics (closed wontfix, #7056) — opaque panel+chips is the supported fast path (toggle on the pin-latest branch); frost-off submits ~12–13 ms, frost-on ~18 ms scripted. Idle ramp = cold-clock multiplier on steady cost (#4988 closed). See the phone backlog in AGENTS.md (2026-12-16 handover). The grid is edge-to-edge under both system bars; detail media is full-window with a safe-area HUD, a 64 px box-blurred ambient `Pixels` texture, zoom kept across pages, `edge_paging`, and media-only swipe dismiss. Android video is now in Rune's scene: Kotlin `ImageReader` → `Image`/`AHardwareBuffer` + sync fence → `NativeSurface::push_hardware_buffer`; pager, pinch/double-tap zoom, dismiss and clipping work on video. The window is opaque and the SurfaceView/z-order/gesture gates are gone. Fixture 640×360 plays; on the direct-sampled importer (#5300) 4K60 landscape at 1220×686 is smooth (p50 17.6/p95 34.0 ms; was 25.2/75-92 on `1ecebea`) and capped vertical 4K60 measures p50 16.7/p95 25.3 ms. Full-height portrait rendering (1080×1920, 1220×2170) is still GPU-bound (~p50 41-42 ms), so the 1080p render cap and bilinear scaling stay deliberate. Audio/HEVC/AV1/lifecycle unverified. Login authenticates a stored account before the restored search and uses one `sign in` action. Source-only repo for now (no releases); Android builds via `rune/android/build.sh` with a pinned `RUNE_SRC` checkout and an arm64 `libmpv.so`.

| Doc | What it is |
|---|---|
| `docs/notes/rune-working-guide.md` | **Read this first**: Rune layout/input/virtualization/media/titlebar field notes, current Android 120 state, worktrees |
| `docs/notes/2026-12-07-rune-port.md` | Current status, module map, commands, measurements, deviations |
| `docs/notes/2026-12-07-port-map.md` | GPUI→Rune mapping, worker/generation flow, implementation status |
| `docs/notes/2026-12-07-rune-api.md` | Rune API field guide (images, virtual items, tasks, input, headless); 2026-12-09 API/pin note at top |
| `docs/notes/2026-12-07-rune-comparison.md` | Comparison method, headless numbers, phone numbers; 120 and desktop display pending |
| `docs/notes/2026-12-08-android-120.md` | Android 120 Hz canonical note: current `53432e1` numbers, #5300 direct-sampled AHB, #5006/#5022 AHB, #4879/#4971/#4979/#4986/#4993/#4995/#4997 history, video pacing limits, open app work |

## Research snapshots

Dated; conclusions may be superseded, the evidence is kept.

| Doc | Topic |
|---|---|
| `docs/02-STACK-LANDSCAPE.md` | Flutter/Compose/C#/Rust/Qt/web comparison |
| `docs/06-RUST-UI-SURVEY.md` | Rust UI candidate survey |
| `docs/09-ANDROID-VIABILITY.md` | Android stack comparison (pre-spike) |
| `docs/10-GPUI-ECOSYSTEM.md` | What real GPUI projects do |
| `docs/11-EGUI-YTM.md` | egui Android evidence |
| `docs/19-PAGEVIEW-AND-INPUT-RESEARCH.md` | PageView physics and input mapping |
| `docs/20-ZOOM-RESEARCH.md` | Zoom behaviour spec |
| `docs/21-MPV-ANDROID-EXPERIMENT.md` | libmpv arm64 build/licence |
| `docs/22-MEMORY-AND-CACHE.md` | The zram/media-cache lesson |
| `docs/research/frosted-*.md` | Frosted-glass prior art |
| `docs/research/2026-12-07-ui-framework-scout.md` | Rune/Shirei/nanoui/whisker/Valdi evaluation |

## Historical

Kept for the reasoning, not for current facts. Git history has the originals.

| Doc | Why it is historical |
|---|---|
| `docs/MASTER PLAN.md` | The rebuild plan; implemented by `23` |
| `docs/01-DECISIONS.md` | Pre-rebuild decisions; several re-decided |
| `docs/03-RUST-PLAN.md` | Pre-rebuild plan |
| `docs/04-AGENT-HANDOFF.md` | Handoff for a finished job |
| `docs/05-AUDIT-AND-MEDIA-KIT.md` | Digest of `AGENT-WORK-REVIEW.md` |
| `docs/06-SHELL-EVALUATION.md` | Its gpui-kit "no external texture" verdict is disproven |
| `docs/07-UX-AUDIT.md` | Audit of the retired `gpui/` shell |
| `docs/08-ANIMATION-AUDIT.md` | Policy is current; the API table is gpui-ce-era |
| `docs/12-HANDOFF-2026-11-27.md` | gpui-ce desktop state |
| `docs/13-ANDROID-SPIKE-START.md` | gpui_ce_mobile spike setup |
| `docs/14`–`18` | Android perf rounds on the retired renderer |
| `docs/AGENT-WORK-REVIEW.md` | Audit of a tree that no longer exists |

## Status legend

- `current` — updated with the code.
- `research snapshot` — dated evidence; do not edit conclusions after the fact.
- `historical` — describes a retired stack/branch; the banner names it.
