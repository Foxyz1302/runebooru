# Rune app rework plan — parity fixes, UX/a11y cleanup, module split

**Status:** implemented and verified, 2026-12-08; phone-checked 2026-12-10. Stages 0–7 are in the
code on `rune-rework`; 176 tests pass, all functional headless gates pass, Windows/GPUI/Android
builds pass, and every app file is under the ~600 non-test-line target. Real-display checks remain
user-owned. Current Rune pin is `1ecebea` (dev after #5022 AHB and #5006, on top of
#5028/#5027/#5024 and `2b3fcfdaa`; fallback `2b3fcfdaa` lacks AHB). Android full-grid is ~119 fps;
video uses ImageReader → AHB → NativeSurface, smooth at 1080p60 and UI-bound at 4K60. See
`docs/notes/2026-12-08-android-120.md`.
**Scope:** `rune/app` and additive `core/` changes named below. No Rune pin bump at plan start
(the pin has since moved for Android 120; see status), no GPUI shell edits, no new Android video.
**Authority:** this repo’s docs and audit, plus the Rune examples at the pinned rev. The feature gate remains the matrix in `docs/RUNE-PORT-PLAN.md`; this plan replaced that document’s implementation order for the app.
**Baseline:** at plan start `cargo check` was green and 52 tests passed; `rune/app/src/shell.rs` was 2,830 lines and held most of the app. The split is complete: `shell.rs` is gone, the crate has 112 tests, and `cargo test --manifest-path rune/Cargo.toml -p rune-leafbooru` passes.

## Why this plan exists

At plan start the app worked, but its shape made every fix expensive and a few defects were user-visible or memory-unsafe:

- Settings are written and `fsync`ed on every slider sample.
- mpv is opened synchronously on the UI thread.
- `detail.images` is unbounded across paging.
- Cache clear leaves video tiles and detail paths broken.
- Revisiting a downloaded video tries to decode `.mp4` as an image.
- Android requests video media before failing.
- Idle video and pending images keep polling frames.
- Startup network work starts before the first frame.
- Sliders, switches, tiles, buttons and the settings modal lack the semantics the Rune examples implement.
- `shell.rs` mixes state, workers, views, input and formatting.

The split was done first, move-only, so the fixes landed in the right files instead of growing `shell.rs` further.

## Goals and non-goals

**Goals**

1. Remove `shell.rs` as a god file; one concern per module, with a documented dependency direction.
2. Fix every P0/P1 item in the audit, including the example-backed divergences.
3. Keep the app behaviorally the same during the split; no sneaky behavior changes in move commits.
4. Keep `core/` additive and the GPUI build green.
5. Add regression tests for the flows that currently have none.
6. Update the repo docs so status, matrix and field notes match the code.

**Non-goals**

- No Rune upgrade or patch-block change.
- No rewrite of the pager/zoom math; it already matches the GPUI oracle.
- No frosted glass, iOS, web, or Android video.
- No new product features outside the parity matrix.
- No GUI launch, input injection or phone operations by the agent; real-display and phone verification remain user-owned.

## Guardrails

- One branch; move-only commits first. The split landed in three combined move commits (see deviations), then one stage per fix.
- `cargo check --manifest-path rune/Cargo.toml -p rune-leafbooru` and the app tests after every commit.
- Headless `--snap`/`--tree` smoke after every split step; the tree should be stable.
- `cargo fmt` before each commit; no new warnings.
- If a Rune API is missing, patch locally and record it; do not silently work around it in three places.
- Keep `#![forbid(unsafe_code)]` and the existing lints.
- Fixtures only; real Sankaku only with `rating:s`; never log credentials or stream URLs.
- Target dir outside the repo; cap large builds if needed.

## Stage status

- [x] Stage 0 — regression harness and baseline numbers.
- [x] Stage 1 — mechanical split; `shell.rs` deleted.
- [x] Stage 2 — lifecycle, debounced settings and idle-safe polling.
- [x] Stage 3 — grid scroll/drag/cache-clear/env/smooth-wheel decision.
- [x] Stage 4 — bounded detail media, display tier and video paths.
- [x] Stage 5 — async video open, state machine, retry and Android placeholder.
- [x] Stage 6 — accessible controls, modal, grid focus, detail input/chrome/motion.
- [x] Stage 7 — HUD, facts, credentials, pager details, core moves, settings cleanup.
- [ ] Verification — headless scripts and recorded numbers; real display and phone are user-owned.

Deviations from the plan are in [Deviations recorded](#deviations-recorded) below.

## Current state snapshot (at plan start)

| File | Lines | Fate |
|---|---:|---|
| `rune/app/src/shell.rs` | 2,830 | split across `app.rs`, `state/*`, `view/*`; deleted |
| `rune/app/src/grid_model.rs` | 1,055 | `grid/layout.rs` + tests |
| `rune/app/src/virtual_grid.rs` | 477 | `grid/drag.rs` + `view/grid/{items,tile}.rs` |
| `rune/app/src/thumbs.rs` | 185 | `grid/thumbs.rs` |
| `rune/app/src/pager.rs` | 712 | `detail/pager.rs` |
| `rune/app/src/zoom.rs` | 785 | `detail/zoom.rs` |
| `rune/app/src/video.rs` | 639 | `detail/video/{mod,worker,size,android}.rs` |
| `rune/app/src/model.rs` | 653 | stays one file initially |
| `rune/app/src/lib.rs` | 25 | module wiring only |
| `rune/app/src/main.rs` | 5 | unchanged |

## Target layout

```
rune/app/src/
  lib.rs                     # module list + public re-exports only
  main.rs
  app.rs                     # AppSpec/App, setup, on_ready, poll, on_key
  model.rs                   # AppModel: sources, settings, generations, progress, stats
  state/
    mod.rs                   # Shell root, Page, UiState, constructors
    grid.rs                  # GridState + Shell grid/search/paging/thumb methods
    detail.rs                # DetailState + Shell detail/media/video methods
    settings.rs              # SettingsState + Shell auth/cache/settings methods
    tasks.rs                 # Latest answer types + request helpers
  grid/
    mod.rs
    layout.rs                # Tile, GridSpec, waterfall/justified, band, latch,
                             # thumb request policy, LRU, badges
    drag.rs                  # DragScroll
    thumbs.rs                # ThumbPool worker threads
  detail/
    mod.rs
    pager.rs
    zoom.rs
    media.rs                 # active-id ensure/evict, decode, progress, path policy
    video/
      mod.rs                 # VideoSource, VideoSession facade/state
      worker.rs              # mpv engine, frame mailbox, render thread
      size.rs                # fit_render_size / even dimensions
      android.rs             # cfg-gated stub + placeholder
  view/
    mod.rs                   # root view, safe area, page router
    top_bar.rs
    controls.rs              # action chip, slider, toggle, progress, modal helper
    settings.rs              # settings panel + modal wiring
    grid/
      mod.rs                 # grid page + scroll viewport + footer wiring
      items.rs               # GridItems: VirtualItems adapter
      tile.rs                # tile element, overlay/chips, badge colors
      footer.rs
    detail/
      mod.rs                 # detail page
      media.rs               # media slot, loading card, preview, neighbors
      chrome.rs              # back/counter/pager/video controls
      sheet.rs               # tags/facts sheet
      input.rs               # drag/magnify/wheel/double-press handlers
  util/
    mod.rs
    format.rs                # format_bytes, human_resolution, compact_duration,
                             # friendly_more_error
    env.rs                   # cached debug/env flags
  tests.rs                   # crate-level regression tests (#[cfg(test)])
```

### Dependency direction

- `grid/*` and `detail/*` are UI-free state/math/workers. They may use `core`, `model`, `util` and Rune primitives such as `Image`, `Pixels`, `Tx`, but not `view` or `Shell`.
- `state/*` owns `Shell` fields and orchestration. It may use `model`, `grid`, `detail`, `util`, and error answer types. It does not build `El` trees.
- `view/*` builds `El` trees from `&Shell`; it may call into state helpers but does not own long-lived state.
- `app.rs` wires Rune callbacks and calls `state`/`view`.
- `model.rs` stays UI-free and thread-safe.
- `lib.rs` keeps the existing public surface (`Shell`, `app`, `spec`, `view`, `run_desktop`, `start`) during the split.

### Shell state grouping

```rust
pub struct Shell {
    model: Result<Arc<AppModel>, String>,
    page: Page,
    query: TextEdit,
    grid: GridState,
    detail: DetailState,
    settings: SettingsState,
    tasks: Tasks,
    ui: UiState,
}
```

- `GridState`: tiles, content height, viewport width/height, spec/mode, images/LRU, pending/failed, version/layout revision, band, offset, latch, thumb pool, open request, drag, saved offset/restore frames, searching/more/error/guest cap/last query.
- `DetailState`: pager, zoom, index, width/height, paths, video paths, images, requests, next request id, video session, sheet, ready flags, drag samples, last video UI tick.
- `SettingsState`: open flag, user/key fields, auth status, cache bytes/scan/clear-armed.
- `Tasks`: `Latest` handles for search, more, detail, auth, cache scan.
- `UiState`: waker, scale, status, error, clock values, chrome insets.

Methods stay on `Shell` but live in the module that owns the fields (`impl Shell` in `state/grid.rs`, etc.). This avoids threading `&mut Shell` through free functions and keeps the view code thin.

## Stage 0 — Baseline and safety net

Duration: small.
**Status:** implemented. `rune/app/src/tests.rs` is wired from `lib.rs`; the baseline tree/PNGs and the 20/240-tile checks are in the port notes.

1. Add `rune/app/src/tests.rs` and `#[cfg(test)] mod tests;` in `lib.rs`.
   - Helper to build `Shell` with an isolated `XDG_CONFIG_HOME`/`XDG_CACHE_HOME`, fixture source only.
   - Use `Runtime` and set `rt.poll = Some(poll)`; call `setup`/`on_ready` directly when needed.
2. Record current headless numbers:
   - 20-post grid, 240-tile scroll gate, detail open/swipe/zoom, settings open.
   - `--tree` snapshots and PNGs under `/tmp/opencode`.
3. Add the first regression tests that should pass before the split:
   - `detail_page_opens_over_the_grid` (existing).
   - `wheel_input_scrolls_the_grid` (existing).
   - `fixture_grid_has_no_blank_band` (new, 20 and 240).
   - `pager_and_zoom_math` (existing tests).
4. Do not change behavior.

Acceptance: `cargo test` green; snapshots stored; no repo artifacts.

## Stage 1 — Mechanical split (move-only)

**Status:** implemented; `shell.rs` is gone and every app file is under the ~600 non-test-line
target. The move steps landed in three commits instead of seven (see deviations). The final split
is `state/detail/{mod,media,video}`, `state/grid_keys`, `model/{mod,source,settings_saver}` and
`grid/{layout,tile}`; the target list below is the original shape, not the exact file set.

The order below was followed; the items landed in three combined move commits (see deviations).

1. **Utilities.** Move `format_bytes`, `human_resolution`, `compact_duration`, `friendly_more_error` to `util/format.rs`; move environment reads to `util/env.rs` (initially wrappers with the same behavior; caching comes later). Update imports.
2. **Grid internals.** `grid_model.rs` → `grid/layout.rs`; `DragScroll` from `virtual_grid.rs` → `grid/drag.rs`; `thumbs.rs` → `grid/thumbs.rs`. Keep `grid/mod.rs` re-exports so call sites compile.
3. **Detail internals.** `pager.rs` and `zoom.rs` → `detail/`; split `video.rs` into `detail/video/{mod,worker,size,android}.rs` with the same structs and methods.
4. **Views.** Extract from `shell.rs`, in this order:
   - `view/controls.rs`: `action_chip`, `slider_control`, `slider_row`, `progress_bar`, color helpers, modal helper.
   - `view/top_bar.rs`: `top_bar`.
   - `view/settings.rs`: `settings_panel`.
   - `view/grid/{mod,items,tile,footer}.rs`: `grid_view`, `GridItems`, `tile_el`, overlay/chips, footer.
   - `view/detail/{mod,media,chrome,sheet,input}.rs`: `detail_view`, `detail_media`, `detail_preview`, `loading_slot`, `detail_neighbor`, `detail_chrome`, `detail_sheet`, input handlers.
   - `view/mod.rs`: root `view`, safe area, page router.
5. **State and app wiring.** Move `Shell`/`Page` to `state/mod.rs`; move grid methods to `state/grid.rs`, detail methods to `state/detail.rs`, settings/auth/cache to `state/settings.rs`, answer types to `state/tasks.rs`; leave `setup`/`poll`/`on_key`/`spec`/`app` in `app.rs`.
6. **Group fields.** Replace the flat `Shell` with the substructs above. Update `self.field` → `self.group.field`. Do this after the files exist so the diff is mechanical.
7. **Delete `shell.rs`**, update `lib.rs` exports and tests, and confirm the tree snapshot is stable.

Rules for every move commit:

- No logic changes. If a function needs to be `pub(crate)` or moved to break a cycle, do only that.
- Keep behavior identical, including log strings and env flags.
- Run check/tests and one headless snap/tree.
- Do not rename keys or roles in move commits; a11y work is later.

Acceptance: `shell.rs` gone; every file has one concern; no file over ~600 non-test lines; check/tests green; tree stable.

## Stage 2 — Lifecycle, persistence and poll discipline

**Status:** implemented. `SettingsSaver` debounces in `model/settings_saver.rs`; startup work is
in `Shell::on_ready`; `poll` is idle-safe; page appends extend only the new tail. Poll-driven
pager/zoom animation asks for the next frame with `wake_after(ZERO)`, not `request_poll()` inside
`poll`.

### 2.1 Settings persistence

Current: `update_settings`/`remember_query` call `persist_settings` → `save_settings` → atomic write + `sync_all` on the UI thread, once per slider sample.

Change:

- Add a small `SettingsSaver` in `model.rs`:
  - `Arc<Mutex<Option<StoredSettings>>>`, a dirty generation, a condvar/worker thread.
  - `queue(settings)` replaces the pending value; one worker writes after a 300–500 ms quiet period.
  - `flush()` writes the last value and joins on shutdown.
  - Use `core::save_settings_to` for tests with a temp path.
- `AppModel::persist_settings` becomes `queue_settings_save`; `AppModel::flush_settings` is called from the app close/quit hook.
- `switch_source` writes the source change through the same queue; a source switch should remain responsive.
- Keep `core::StoredSettings` unchanged. Do not add fields.

Acceptance: a 3 s slider drag produces no config write until the debounce expires; no UI-thread `fsync`; config survives a restart; tests pass with a temp config dir.

### 2.2 `on_ready`

Current: `setup` starts the restored search, silent auth and cache scan before frame 1; `Shell::new` reads settings/tag types and creates the cache dir.

Change:

- `setup` only sets wakers, creates the `ImageCache`, creates the thumb pool and stores the waker.
- Add `Shell::on_ready` (or a free `on_ready` in `app.rs`) that starts the restored search, silent auth and cache scan.
- Build the app in `app.rs` as `App::new(spec).handle()`, then `.on_ready(move |_| handle.update(|s, tx| on_ready(s, tx)))`, following `examples/fetch/src/lib.rs`.
- Land the first answers with `tx.instant()` for the initial second; do not call it on every data arrival.
- If a source switch happens before `on_ready`, keep the latest state; do not start two searches.

Acceptance: first frame is visible before the search starts; no blocking settings/tag-cache read in `Shell::new` beyond what is unavoidable (document if a small read remains); silent auth still works.

### 2.3 Poll rules

Current: `poll` wakes on a 0.5 s video timer even paused, polls every frame while an image is pending or video has no frame, relayouts on every `changed`, and calls `tx.instant()` on every change.

Change:

- `poll` returns `true` only for visible state change.
- Video: request a wake only while playing/seeking (33 ms), not when paused; update the time label only when the displayed value changes.
- Pending image: rely on the `ImageCache` waker; remove the per-frame `request_poll`.
- Video with no frame: rely on the session waker; request a poll only while opening/buffering and stop after a bounded timeout.
- Detail progress: only active ids; no repaint for abandoned downloads.
- `relayout` only on resize/mode/tile-size/page append; never on thumbnail/progress/auth/cache-scan changes.
- `tx.instant()` only for startup/first page/route transitions; not for every thumbnail batch.
- Cache env reads in `util/env.rs`; no `std::env` in per-tile/per-tick code.

Acceptance: paused video produces no frames for 5 s; scrolling with an unchanged band produces no app wake; `MAX_POLL_ROUNDS` warning gone; headless `at-rest frames` reflects idle.

### 2.4 Grid data updates

Current: `adopt_posts` clones all posts, tiles and tags on every page append.

Change:

- On append, take the new posts range (`old_len..`) and extend tiles; preserve old tiles and states.
- On a new search or source switch, rebuild from scratch.
- Keep thumb/LRU/failed/pending pruning only for ids that actually left.
- `relayout` only once after an append, before the next view.
- Fix the scroll-restore frame count so it cannot apply an old offset to a new search.

Acceptance: 240-tile scroll appends without remounting old tiles; no O(n²) metadata clone; no visible blank band.

## Stage 3 — Grid, scroll and input

**Status:** implemented. The grid scroll callback updates shared cells and wakes only on band/near-end changes; viewport and tile drags share one gesture; cache clear resets video tiles and detail; env flags are cached. Smooth wheel is resolved by the decision below and recorded in deviations.

### 3.1 Scroll callbacks

- In `on_scroll_offset`, update the offset/viewport cells and bump the `VirtualItems` version only when the band changes.
- Check the near-end threshold from stored content/viewport values; call the waker only when the latch trips.
- Keep `tx.scroll_to_instant` for drag tracking/momentum; do not wake for every offset sample.
- Keep the wheel/drag toggles stored, but decide on smooth wheel (below).

Acceptance: a 240-tile wheel scroll still pages and mounts correctly, with no app wake while the band and near-end state are unchanged.

### 3.2 Drag anywhere

Current: every tile has a drag handler; the scroll viewport and footer do not, so drags from gutters/footer do nothing.

Change:

- Add a viewport-level `on_drag` and keep the tile handlers.
- Use an “active gesture” flag in `DragScroll` so a drag that starts on a tile is not stepped twice by the viewport handler. Child handlers run first; the viewport handler ignores `Down` when the child already claimed the gesture.
- Ensure the footer and gaps use the same momentum path.
- Stop momentum at clamps and on pointer down.

Acceptance: drag from a gutter, a tile, and the footer all move the grid with the same physics; no double speed.

### 3.3 Cache clear

Current: only non-video tiles reset; video tiles keep deleted paths; detail paths stay `Ok` and `detail.images` is dropped.

Change:

- Reset every tile with a `thumb_path`, including video.
- Clear `detail.images`, `detail.paths`, `detail.video_paths` and in-flight request ids; recreate the video session if the current post is a video.
- Clear failed/pending state that refers to deleted files; leave in-flight workers alone, but drop their results by generation/request id.
- Re-request the active band after the clear.

Acceptance: after clear, grid thumbnails reload, detail current media reloads, no “decoding…” stuck state.

### 3.4 Overlay/env

- `LEAFBOORU_NO_OVERLAYS` becomes a cached `UiState`/env flag, not a per-tile lookup.
- Keep the overlay chips as-is visually for now; A11y/text changes are Stage 5.

### 3.5 Smooth wheel

Current: `smooth_scroll` is stored but has no UI or behavior.

Decision required:

- Recommended: remove the toggle from the app UI and document that Rune’s native scroll is always glided; keep the stored field for config compatibility.
- Alternative: implement a custom wheel smoother in `view/grid/mod.rs` using `on_wheel` + `scroll_to_instant`, and expose the toggle. Only do this if the native feel is measurably wrong.

Do not leave a dead setting either way.

## Stage 4 — Detail media, eviction and cache policy

**Status:** implemented. Desktop uses the display tier for static posts, native only while zoomed and for animations; Android stays on the display tier (deviation). Decoded images are bounded and video downloads never go through the image path.

### 4.1 Active media set

- `DetailState` keeps `images`, `paths`, `video_paths`, `requests`.
- Define the active set: current post plus the pager’s immediate neighbours (the slots are current‑1..current+2). Full images are needed on demand; neighbours use thumbnails.
- On index change:
  - Drop full images for ids outside current ±1.
  - Keep paths (cheap) but evict decoded images; cap entries and decoded bytes.
  - Drop requests for ids outside the active set and let `Latest` discard the answer.
- Proposed cap: 3 full images or 256 MiB decoded, whichever comes first; never evict the current post. Measure and tune on the phone and desktop.

Acceptance: swiping through 50 posts keeps the image map bounded and RSS flat after warm-up.

### 4.2 Tier policy

Current: desktop `cache.file` keeps the native file (animation) and Android caps to 1600.

Plan matrix asks for a 1600 px tier. Recommended:

- Static images: display tier via `file_scaled(path, 1600, scale)`. When `Zoom::wants_full_res()` is true, request the native `file` for the current post, show it when ready, and drop it when zoom returns to rest or the post leaves.
- Animated GIF/WebP/APNG: `file` (native) for motion; only the current post; evict immediately when it leaves; keep a byte cap.
- Keep `detail_preview` at `file_scaled(path, min(detail_width, 900), scale)`.
- Document the policy in the port notes; if native always is chosen, record it as a deviation and cap it.

### 4.3 Video path revisit

Current: after a video download, `detail.paths` stores `Ok(path)`; `ensure_detail_media` checks `paths` before `is_video` and decodes the `.mp4` as an image.

Change:

- Store downloaded video paths in `video_paths`, not `paths`.
- In `ensure_detail_media`, branch on `post.is_video()` before any image-decode path.
- Reopening a video post reuses `video_paths` / `media_location` and opens a session; it never calls `detail_image`.
- Cache clear drops `video_paths` too.

Acceptance: open fixture video, leave, return, playback works; no bogus image handle.

### 4.4 Progress and previews

- On index change, retain detail progress only for ids with current requests; remove stale ids.
- `take_detail_progress_update` should cause at most one repaint per meaningful delta and none for abandoned ids.
- `detail_preview`/`detail_neighbor` use an id→tile index instead of a linear scan.
- The loading card uses the cached preview only when it is ready; otherwise a neutral skeleton.

### 4.5 Full-media test

Add a fixture with a large image (or use a generated one) and assert:
- desktop never holds more than the cap;
- Android uses the 1600 tier;
- zoom requests the native file once and drops it on reset.

## Stage 5 — Video backend and chrome

**Status:** implemented, with the chrome scope deviation below. Opening runs on `Tasks::video_open`; `VideoState` is explicit; paused/ended/failed schedule no wake; retry, buffering, scrub a11y and Android rejection are in place. Speed, frame-step and media keys are not.

### 5.1 Open off the UI thread

- Add a `VideoOpen` request path (`Latest` or a dedicated worker):
  - UI stores `VideoState::Opening { request }`.
  - Worker builds the engine, attaches the render callback, loads the source, and sends the session back.
  - `poll` takes the session and switches to `Playing`/`Paused`/`Failed`.
- The UI thread never calls `Engine::video()`, `attach_sw_render` or `load`.
- Keep the one-render-thread rule and `Pixels::replace` frame path.

### 5.2 State machine

Replace `paused`/`ended`/`error` fields with:

```rust
enum VideoState {
    Idle,
    Opening { request: u64 },
    Playing,
    Paused,
    Ended,
    Failed { message: String },
}
```

- Commands are methods on `VideoSession`; UI state is explicit.
- Poll/wake only while `Opening`/`Playing`/`Seeking`; paused/ended fall idle.
- `VideoSession::ended/render_micros/buffering` are either used by the HUD/chrome or removed.

### 5.3 Errors and retry

- Map engine/render errors to a generic user message; never display the URL or headers.
- Add a retry action that drops the failed session and reopens.
- Keep a session id/post id so a late callback cannot attach to the wrong post.

### 5.4 Chrome

- Use `VideoState` for loading/buffering/playing/paused/ended/failed labels.
- Add buffering/cache state (`paused-for-cache`, `demuxer-cache-time`) to the UI without a per-frame commit; update at a low rate.
- Add auto-hide (3 s while playing) or make it a deliberate no-HUD decision.
- Add frame step, media keys and keyboard focus to the scrub bar. The scrub bar uses `range_value`, `range_step`, `a11y_value`, `on_step`, `on_set_value` and `d.cancelled()`.
- Keep `±10 s` and loop/mute; speed is optional but small (set property, show xN).

### 5.5 Shutdown and Android

- `Drop` signals stop and does not join on the UI thread if a render is in flight; the worker owns the engine until it exits.
- Review `ThumbPool::Drop`: a worker blocked in a 120 s HTTP request currently makes shutdown wait. Use a cancellation flag checked before the request and/or detach workers on shutdown.
- Android: `#[cfg(target_os = "android")]` rejects video before `media_path`; the detail page shows the placeholder. No `libmpv`, no full-video download.

Acceptance: first video open/seek does not stall input; paused video is idle; error/retry works; stream headers still work; Android makes no video media request; fixture test passes.

## Stage 6 — Controls, modal and accessibility

**Status:** implemented. Controls are in `view/controls.rs`; the settings modal uses `modal_layer` + `.modal(true, dismiss)`; the grid is one focusable container with a mounted active tile; detail chrome reserves insets, the zoom→pager handoff is tested, and reduce motion comes from `cx` with the env override.

### 6.1 Controls

Create `view/controls.rs` with three reusable controls:

- **Slider**
  - `role("slider")`, `label`, `range_value(value, min, max)`, `range_step(step)`, `a11y_value(text)`.
  - `on_step` for keyboard/AT, `on_set_value` for direct set.
  - `on_drag` with `pre_drag` stored in `Drag.data`; on cancel restore the old value.
  - Focusable; use `keyboard_focus_only` where a pointer click should not steal Space.
  - Use for tile width, row height, volume, and the video seek bar.
- **Toggle**
  - `role("switch").checked(on)`, label on the row, visual knob `a11y_hidden()`.
  - Use for drag, smooth wheel (if kept), HUD, mute, loop, layout where appropriate.
- **Button/chip**
  - `role("button")`, label, `.focusable(true).keyboard_focus_only()`.
  - Child text `a11y_hidden()` to avoid duplicate announcements.
  - Use for search/settings/retry/load-more/source cards/account actions/video actions.

### 6.2 Grid tiles

- Give tiles `role("button")`, label, and keyboard access.
- Prefer a roving focus or `focus_group`/grid pattern over 240 Tab stops; at minimum, make the tile focusable and let Enter/Space open it.
- Keep `on_press`; ensure a double click does not open twice.
- Add `a11y_hidden()` to the overlay chips/text that are decorative.

### 6.3 Settings modal

Replace the hand-built layer with `.modal(true, dismiss)` (or `modal_trap` plus explicit close):

- Focus is trapped; background tiles are inert and pruned from the a11y tree.
- Escape works wherever focus is, including the search field.
- Wheel/outside click do not reach the grid while the modal is open.
- Keep the panel scrollable and the enter-instant behavior.
- Add a focus return to the settings trigger if not automatic.

### 6.4 Detail chrome and input

- Reserve `cx.chrome_insets()` leading/trailing in the detail root, as the grid top bar does. Keep the counter clear of own-frame buttons.
- Add PageUp/PageDown/Home/End to the pager; keep Esc/arrows.
- Use the tap point for double-tap zoom, not the screen centre.
- Implement the zoom→pager handoff using `Pager::pan()`/`Zoom::pan()`; do not silently drop the gesture at an edge.
- Call `pager.set_scale_factor(cx.env().scale)`.
- Wheel/drag over the tag/facts sheet must scroll the sheet, not zoom/page. Either let the sheet consume those events or disable the detail handlers while the pointer is inside it.
- Add `.single_line()` to the search and credential fields.

### 6.5 Reduce motion

- In `view`, set a `reduced_motion` flag from `cx.is_reduced_motion()`; pass it into pager/zoom tick and release logic.
- Keep `LEAFBOORU_REDUCE_MOTION` as an explicit override; do not read the env var per tick.
- Test with `Runtime::set_system_reduced_motion(true)`.

Acceptance: a11y tree shows labels/ranges/values for every slider; all settings controls are Tab-reachable; the tile grid is keyboard-usable; the settings background is pruned; Escape closes with search focused; sheet wheel scrolls; detail chrome clears the window controls.

## Stage 7 — Parity features and core moves

**Status:** implemented, with the HUD/smooth-wheel/Stage 8 deviations below. `justified_layout`, `tile_tag_badges`, `format_bytes`, `friendly_more_error`, `PAGE_SIZE` and `GUEST_POST_CAP` are in `core`; the facts sheet and Gelbooru paste/sign-out are wired; the HUD samples CPU only.

### 7.1 HUD

- Use `App::on_frame_encoded`/`on_frame_drawn` to collect frame CPU (update/encode) and refresh rate.
  Android still does not wire `on_frame_encoded` (through PR #4971), so the HUD has no Android
  samples; `LEAFBOORU_FRAME_LOG` is the Android measurement path.
- Sample at ~4 Hz, update a `LiveText` or state field only when the numbers change; no per-frame commits.
- Show frame p50/p95 and drops; keep thumbnail stats as a secondary line.
- Add a headless check that no HUD work runs when disabled.

### 7.2 Facts sheet

`view/detail/sheet.rs` currently shows tags + source. Add:

- score, dimensions, file size, extension, rating, duration (when present), uploader, created time;
- source link (already there);
- tag click = search (already there);
- group order per `TagKind::group_order()` where practical.

### 7.3 Credentials

- Wire `SourceCredentials::from_gelbooru_paste` into a paste button/field; fill user/key on success and show a status.
- Add sign-out using `deauthenticate`; clear the session but keep stored fields per the current policy.
- Do not log or display secrets.

### 7.4 Pager/zoom details

- `set_scale_factor`, handoff, tap-point double-tap, PageUp/Down/Home/End (Stage 6).
- Ensure pager/cancel restores the pre-drag value; add a test like the settings example’s slider-cancel test.
- Keep the pager math untouched otherwise.

### 7.5 Core moves

Additive only; GPUI stays runnable:

- Move `justified_layout` into `core/src/layout.rs` with tests; `rune/app` calls it. Keep the GPUI copy for now if avoiding a wider diff.
- Lift `tile_tag_badges`, `format_bytes`, `friendly_more_error`, `PAGE_SIZE`, `GUEST_POST_CAP` into `core` as the port map schedules; app uses the core versions.
- Decide on `DiskCache::prune`’s full-directory scan per insert. Measure thumbnail latency first; if it is material, add a cached total/incremental prune to `core` with tests. Keep the API.

### 7.6 Smooth wheel, tile size and HUD settings

- Make every settings control match a real behavior or remove it from the UI.
- Clean up `frosted_tags` if it remains unused; do not show it.
- Keep `StoredSettings` schema compatible.

## Stage 8 — Shared video session decision

**Status:** deferred by decision. `rune/app/src/detail/video` is the app-local boundary; `VideoSession` is the facade, only `worker.rs` names `mpv_engine`, and no `crates/mpv-session` exists yet. Revisit after the app is stable; extracting it touches the GPUI workspace.

The port map wants `crates/mpv-session`; the app’s `detail/video/worker.rs` will still duplicate engine/worker logic.

Recommended path:

1. Put the app’s mpv logic behind a `VideoBackend` trait/struct boundary now.
2. After the app is stable, extract `crates/mpv-session` and make both `leaf-media` and `rune/app` adapters. This touches the GPUI workspace, so it needs a dedicated check/gate.
3. If deferred, record the deviation in `docs/notes/2026-12-07-rune-port.md` and keep the boundary clean.

Do not start the shared-crate extraction while the app split is still moving files.

## Test plan

The 52 baseline tests stay; the crate now has 112. Additions:

### Lifecycle and persistence

- `startup_work_runs_after_on_ready` — setup does not start a search; on_ready does.
- `settings_writes_are_debounced` — temp config, many updates, one write after the quiet period.
- `settings_flush_on_close` — pending value is written.
- `config_schema_is_unchanged` — round-trip `StoredSettings`.

### Poll and scroll

- `paused_video_is_idle` — 5 s, no poll/commit.
- `pending_image_does_not_poll` — image waker drives readiness.
- `scroll_with_unchanged_band_does_not_wake`.
- `near_end_wakes_only_on_threshold`.
- `drag_from_gutter_scrolls`.
- `drag_on_tile_does_not_double_step`.
- `scroll_restore_after_detail`.

### Detail/media

- `detail_images_are_bounded` — 30 posts; active ids only.
- `detail_stale_progress_is_dropped`.
- `cache_clear_resets_video_tiles`.
- `cache_clear_reloads_detail`.
- `revisiting_a_video_reopens_session`.
- `native_tier_only_when_zoomed` (static fixture) or the chosen policy.

### Video

- `fixture_clip_renders_a_frame` (existing).
- `video_open_is_async` — no engine construction in the pointer handler (structural test or fake backend).
- `video_error_is_masked` — fake error containing a URL; UI text has no URL.
- `video_retry_reopens`.
- `android_video_makes_no_request` (cfg/compile check and state test).

### Controls/a11y

- `sliders_expose_range_value_and_steps` — via `Runtime` a11y tree.
- `slider_drag_cancel_restores_value`.
- `buttons_and_tiles_are_keyboard_reachable`.
- `settings_modal_prunes_background`.
- `settings_escape_works_with_search_focus`.
- `wheel_over_sheet_scrolls_sheet`.
- `reduced_motion_from_cx`.
- `detail_counter_clears_chrome_insets` (tree rect check at a synthetic inset if possible).

### Doc/quality

- Keep the existing AVIF/video/session tests.
- Add a headless 240-tile script and record the counts in the port notes.

Test harness notes:

- `Runtime` does not run `setup`/`poll` by default; set `rt.poll = Some(poll)` and call `setup`/`on_ready` explicitly.
- Use fixture media only; no network.
- Use `Runtime::accessibility_json` for semantic assertions where available.
- Skip mpv tests when the library is absent, as the current test does.

## Verification and measurement

### After every commit

```sh
cargo check --manifest-path rune/Cargo.toml -p rune-leafbooru
cargo test  --manifest-path rune/Cargo.toml -p rune-leafbooru
```

### Headless smoke

```sh
export CARGO_TARGET_DIR=/home/foxyz/opencode-probe-target/rune
XDG_CONFIG_HOME=/tmp/opencode/rune-cfg XDG_CACHE_HOME=/tmp/opencode/rune-cache \
  cargo run -p rune-leafbooru -- --snap /tmp/opencode/rune.png --tree /tmp/opencode/rune.json
```

Add scripts for:

- 240-tile wheel scroll and page count;
- detail open, swipe, pinch/zoom, sheet, cache clear;
- settings open and a11y tree;
- paused video idle.

### Real display and phone

User-owned. Record:

- startup to first grid;
- scroll p50/p95/p99 and dropped frames;
- detail swipe and video start/seek;
- RSS after 240 posts and a 50-post detail session;
- APK size and phone frame stats.

Use the protocol in `docs/notes/2026-12-07-rune-comparison.md`; do not use headless frame CPU as the final verdict.

### Cross-target

- GPUI root check after core changes: `cargo check -p leafbooru-app`.
- Windows: existing `cargo check --target x86_64-pc-windows-gnu` recipe from the port notes.
- Android: `bash rune/android/build.sh --build-only --release --abi arm64-v8a`; install/smoke when a device is attached.

## Docs updates

Update in the same branch as the change:

- `docs/README.md` — index this plan as current.
- `docs/RUNE-PORT-PLAN.md` — status, checkbox matrix, deviations.
- `docs/notes/2026-12-07-rune-port.md` — current status, measurements, open items.
- `docs/notes/rune-working-guide.md` — correct the `scroll_to`/`scroll_to_instant` contradiction; add the on_ready, modal, slider, scroll-wake and example findings.
- `docs/notes/2026-12-07-port-map.md` — mark justified/helpers/mpv-session/pager-scale/handoff items.
- `docs/notes/2026-12-07-rune-comparison.md` — fill the pending numbers, no adjectives.
- `rune/README.md` — new layout, status, commands, deviations.
- `rune/app/src/lib.rs` — current status and module map, not “M1”.
- `AGENTS.md` (project) — only if a new command or gotcha changes the working rules.

## Commit sequence

1. `rune: add regression harness and baseline`
2. `rune: move shared helpers into util`
3. `rune: move grid internals into grid`
4. `rune: move detail math and video into detail`
5. `rune: extract view modules`
6. `rune: split Shell state and app wiring`
7. `rune: group Shell state`
8. `rune: move startup to on_ready and debounce settings`
9. `rune: make polling idle-safe`
10. `rune: bound detail media and fix cache clear`
11. `rune: open video off the UI thread`
12. `rune: add accessible controls and modal`
13. `rune: fix detail input, chrome and motion`
14. `rune: add HUD, facts and credential actions`
15. `rune: move layout helpers into core`
16. `rune: docs and measurements`

Each commit must build and test alone. If a commit grows too large, split it by module, not by line count.

## Deviations recorded

1. **Combined move commits.** Stage 1 landed in three commits, not seven: `ca1911e` (utilities + grid/detail internals), `ddf875b` (all view modules), `2f975b8` (Shell state + app wiring + field grouping + `shell.rs` deletion). Behavior was kept move-only.
2. **Headless `--realtime` for `on_ready`.** Rune's virtual-time headless runner does not run `on_ready`; the restored search, silent auth and cache scan therefore need `--realtime` (or a real display). Test harnesses call `Shell::on_ready` directly.
3. **Android display tier only.** `detail_tier` returns `Display` on Android even when zoomed; animated GIF/WebP/APNG show frame 0 at 1600 px. Desktop keeps native for animation and zoom.
4. **Smooth wheel.** The toggle is gone from the UI and `StoredSettings.smooth_scroll` is retained for schema compatibility only. Rune's native wheel glide is always used; no custom smoother was added.
5. **Stage 8 deferred.** The shared `mpv-session` crate is not extracted. `rune/app/src/detail/video` is the documented boundary so the extraction stays possible.
6. **Video chrome scope.** Play/pause, ±10 s, scrub, volume, mute, loop, buffering, retry/replay and auto-hide are in. Speed, frame-step and media-key handling are not implemented.
7. **HUD is CPU-only.** It reports `update_ms + encode_ms`, refresh rate and `Skipped` frames for drawn frames. Presentation timestamps are absent on X11, Wayland without `wp_presentation`, web and headless, so it is not scanout latency.
8. **Credential sign-out is a session flag.** `AppModel::deauthenticate` clears `logged_in` and the Sankaku token; stored user/key survive and Gelbooru keeps sending them. Do not describe it as forgetting the key.
9. **File-size target.** Met after the final split: `state/detail/{mod,media,video}`,
   `state/grid_keys`, `model/{mod,source,settings_saver}` and `grid/{layout,tile}` are all under
   ~600 non-test lines.
10. **Poll animation wake.** Poll-driven pager/zoom animation uses `wake_after(ZERO)`, not
    `request_poll()` from inside `poll`; the latter re-entered the same frozen frame and hit Rune's
    four-round cap. The `MAX_POLL_ROUNDS` warning is gone from the detail script. One 9 ms
    main-thread `poll` warning appeared on the first video run and did not reproduce.

## Open decisions

Kept as the decision record; implementation outcomes are in “Deviations recorded” above.

1. **Full-media tier.** Recommended: 1600 px static display tier, native only when zoomed; animated native current-only. Alternative: native always with a hard byte cap and a documented deviation.
2. **Smooth wheel.** Recommended: remove the dead toggle and document Rune’s native glide. Alternative: implement a custom wheel smoother and keep the toggle.
3. **HUD scope.** Frame p50/p95 + refresh + drops; CPU if the `FrameEncoded` data is enough. Do not add a dependency just for CPU.
4. **`mpv-session`.** Recommended: app-local backend boundary now, shared crate after the app is stable. Alternative: extract immediately, accepting a GPUI-workspace diff.
5. **Video chrome scope.** Buffering, retry, auto-hide and scrub a11y are in; speed/frame-step/media keys are nice-to-have. Confirm.
6. **Fact sheet fields.** Proposed: score, dimensions, size, extension, rating, duration, uploader, created; source link and tags. Confirm.
7. **Tile focus pattern.** Roving focus/`focus_group` preferred over 200+ Tab stops. If Rune’s grid/list a11y is too much for this pass, implement focusable tiles + arrow keys and record the gap.
8. **Detail image cap.** Proposed 3 images / 256 MiB decoded. Tune against the phone.
9. **`DiskCache::prune`.** Measure first; fix in `core` only if thumbnail latency justifies it.

## Risks and rollback

- **Split regression:** move-only commits, tree snapshots, tests after every move. Revert a single move commit if needed.
- **State grouping borrow churn:** do it after file moves; keep `GridItems` holding `Rc` clones, not `&Shell`.
- **Rune API gaps (modal/slider/scroll):** local patch or a narrow adapter; record in the port notes. Do not fork the app around a missing API in three files.
- **Core changes affect GPUI:** additive functions/tests only; run the root check. Revert the core commit if GPUI breaks.
- **Video worker lifecycle:** fake backend for tests; fixture clip for real; no UI-thread join.
- **Android:** build only; real phone smoke is user-owned.
- **Docs drift:** update the status in the same commit as the behavior, not at the end.

## Definition of done

- `rune/app/src/shell.rs` is gone; files follow the target layout; no file over ~600 non-test lines.
- All P0/P1 audit items are fixed or explicitly recorded as deviations with a decision.
- `cargo check` and the app tests pass; GPUI root check passes after core changes.
- Headless 240-tile scroll, detail, settings and idle-video scripts pass.
- A11y tree shows labels/ranges/values; controls are reachable; modal prunes the background.
- Android release APK builds with no `libmpv`; video shows the placeholder without a media request.
- Real-display and phone measurements are recorded by the user; no unverified performance claims.
- `docs/README.md`, `RUNE-PORT-PLAN.md`, port notes, working guide, port map, comparison and `rune/README.md` match the code.
- The next person can start a fix in one module without opening a 2,800-line file.

Final verification evidence is in `docs/notes/2026-12-07-rune-port.md` ("Final verification"):
176/176 tests, 240-post gate, settings/detail/paused-video scripts, Windows check, GPUI check,
Android release APK with `libmpv` + AHB video, and the line-count gate.
