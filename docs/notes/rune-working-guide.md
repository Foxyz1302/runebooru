# Working with Rune — field notes

Everything below was learned building `rune-leafbooru` against Rune `dev`
`e20578a28d752f3be798407dde910335f85d5177`, then re-checked against the current pin
`53432e17f1d8f8187cfb8d4f9cc91f516a66c175` (dev after #5022 AHB and #5006, on top of
#5028/#5027/#5024 and the `2b3fcfdaa` set; fallback `2b3fcfdaa` lacks AHB, older
`985e6868e`/`c12eb7d0e`).
It is about Rune's real behaviour, not its README. The Android 120 Hz findings are in
[`2026-12-08-android-120.md`](2026-12-08-android-120.md).

**Repo/worktrees (2026-12-09):** the main checkout
`/mnt/torrents/G_drive_backup/.Projects/SoyDev/leafbooru-rs` is on `android-renderer-perf`;
the Rune app worktree is on `rune-rework` (local only, no upstream); the third worktree is
`gpui-kit-rebuild`. `origin/main` is the earlier GPUI app and has no `rune/` directory.
Worktrees are independent checkouts, not branches; don't check the same branch out twice.
For the pinned Rune checkout, use a separate Rune worktree (`/tmp/opencode/rune-5300`) as
`RUNE_SRC`; the app's `Cargo.toml`/`build.sh` pin is `53432e1`.

## Layout (Taffy under the hood)

- Every `El` is `display: flex`, `position: relative`, `flex-shrink: 0`, `box-sizing: border-box`.
  A plain `el()` is a **row**; `col()` is a column; `text()` is a row.
- `El::align_y(Align)` aligns **text lines inside a text element**, not flex children. It is the
  single easiest way to make a UI look broken: rows using it put every child at `y = 0`.
  Flex cross-axis is `.items_center()` / `.items_start()` / `.items_end()`.
  Main axis is `.justify_center()` / `.justify_between()` / `.justify_end()`.
- `.center()` centers both axes on a column or row (it sets both).
- Grow: `.grow(f)` = `flex: f 1 0`; inside an auto-height column a grown scroll collapses to 0.
  Bound the ancestor (`.h_full()`/`.h(..)`) and put `.min_h(0.0)` on intermediate columns.
- Absolute children position against the nearest positioned ancestor (the default relative).
  `.absolute(x, y)` children do not contribute to the parent's size; give a virtualized
  container an explicit height.
- `padding` is all four sides; `px`/`py` are axis-only. A 32 pt text field with `py(7)` centers a
  15 pt line; without vertical padding the line sits at the top.
- `.clip_rounded(r)` clips children to the radius; `.radius(r)` only rounds the fill.
- `enter_in_instant()` suppresses the default entrance transition (otherwise new keyed elements
  fade in and read as a flash).
- `El::pixels*` on a container paints the image behind its children. That is how a preview
  background + centered loading card is built.

## Scrolling, virtual lists, and 2-D grids

- `El::scroll(ScrollSpec { stick_bottom })` makes a vertical viewport. The child must be taller
  than the viewport for it to scroll.
- `on_scroll_offset(Fn(ScrollPos))` cannot touch app state (no `&mut S`, no `Tx`). Put the offset
  in `Rc<Cell<f32>>`; call a `Waker`/`tx.request_poll` from the callback if work must run.
- `ScrollPos { offset, max, viewport, drawn, direction, source }`; `offset[1]` is the vertical
  scroll in points. Sign: wheel `dy > 0` scrolls content **up**; `Runtime::wheel(x, y, -300)`
  scrolls down.
- `El::virtual_rows(count, height, key, build, row)` is for 1-D lists with per-row heights.
- For a 2-D masonry/waterfall use **an explicit-height container + `.virtual_items(Rc<dyn
  VirtualItems>)`**:
  - `version() -> u64` is polled once per frame; change it to remount entering/leaving keys.
  - `keys() -> Vec<String>` is the mounted set (band + prefetch), in paint order.
  - `build(key) -> El` is called only for entering items. Give the element absolute coordinates.
  - `mount_budget() -> Option<usize>` caps mounts per frame; `mount_priority` orders them.
  - Staying items keep their subtree: do not change their key if you only want new content.
    Include tile state in the key when the element must be rebuilt (e.g. thumbnail ready).
  - **Do not put a global layout revision in keys** if appending rows does not move existing
    items. It remounts every visible tile on every page/thumbnail change and flashes. Bump a
    layout revision only on resize/mode/tile-size changes.
  - Staying items do **not** pick up new rects. If rects can move, either change their keys or
    drive positions with `Live` values.
  - `VirtualItems::build` has no `&mut S`; reach the app through `Rc<Cell<...>>` handles (open
    request index, offset, drag state, image map, cache).
- `on_scroll_offset` fires after layout/paint. The band used for `keys()` must come from stored
  cells, not from measuring in `view`.
- The scroll callback has no `&mut S` and no `Tx`: update shared `Rc<Cell<...>>` offset/viewport/
  content/latch values, and wake only when the mounted band changes or an allowed near-end trip
  fires. Programmatic `scroll_to_instant` (drag restore/momentum) also reports through it.
- Native wheel/drag scrolling is free; adding your own `on_drag` on an ancestor **and** a child
  runs both handlers (child first). Give the shared `DragScroll` gesture ownership: the first
  `Down` claims the gesture, the other path ignores `Down`/`Move`/`Up` until release. The
  viewport handler then covers gutters, the footer and other gaps without double-stepping tiles.
- Momentum has to be yours: store velocity on drag end, decay in `poll` (e.g.
  `v *= exp(-4*dt)`), `tx.scroll_to_instant("scroll-key", 0, offset)` each frame, stop at the clamps.
- **Smooth wheel (decision, 2026-12):** Rune's native wheel glide is always used. The app keeps
  `StoredSettings.smooth_scroll` only for config compatibility, does not show it in settings and
  does not layer a custom smoother on `on_wheel`/`scroll_to_instant`. Do not add one unless the
  native feel is measured to be wrong.

### 2-D grid keyboard focus (chosen pattern, 2026-12)

`focus_group` on `role("grid")` roves in tree order, not 2-D, and `directional_focus` keeps every
focusable descendant as a Tab stop — neither works for 240 virtual tiles. The app uses the
NSTableView-style container Rune documents on `El::on_key`:

- **One focusable grid container** (`grid-scroll`, the scroll viewport): `role("grid")`,
  `label("Posts")`, `focusable(true)`, `active_descendant(key)`, `column_count`/`row_count`, and
  `on_key` for arrows/Home/End/PageUp/PageDown/Enter/Space. `on_key` runs before focus navigation,
  bubbles from focused descendants, and the container keeps focus while virtual items remount
  (Rune's own `on_key` doc calls this out). A click anywhere inside focuses it, gaps included.
  The whole grid is one Tab stop.
- **Tiles stay non-focusable `role("button")`** with `label`, `focus_selected`, `position_in_set`.
  `focus_selected` is inert on `role("button")`; `a11y_selected(true)` is what exposes `selected`
  in the a11y tree. Paint the active ring yourself.
- **`El::virtual_items` overrides the built element's key with the item key** (`build` returns an
  El; the runtime re-keys it). Staying items keep their old subtree, so an active/selected change
  must be part of the item key to remount the old and new active tiles. Keep `selected` out of
  the key when nothing is active so the default tree/snapshot is unchanged.
- **`active_descendant` resolves by key when the a11y tree is built**, not when the view commits,
  so it is safe to name a tile that the scroll is about to mount. An empty string names none.
- **A ring on a tile that has `.pixels_fit` must be a child overlay.** `El::border`/`El::outline`
  on the element itself paint under the image (visible only in the rounded corners); a child with
  `.outline(2.0, -2.0, accent)` paints above it and stays inside the parent's rounded clip.
- Give the grid container `focus_within_ring(2.0, -2.0, accent)` so keyboard focus is visible; the
  default ring is drawn outside the window edge here and clips away.
- Reveal the active tile with an instant scroll computed from tile rects
  (`scroll_to_instant`), not `scroll_into_view`: unmounted `VirtualItems` have rects in app state
  but no element node to reveal. Two presses queued before a commit both hit the old grid tree;
  guard the open on `page == Grid` so only the first opens (a double click is not two opens).

## Input

- `text_input(&TextEdit, TextStyle)`; `.on_edit(|s| &mut s.field)` and `.on_submit(|s, text|)`.
  `TextEdit::new("...")`; `.secure()`/`El::secure()` masks with bullets and marks a11y secure.
  A secure `TextEdit` keeps the real text in `.text`.
- `on_press` handlers get `&mut S`, or `&mut S, &mut Tx` through `IntoPressHandler`; the old
  `on_press_tx` alias is gone on current dev/PR #4971. Same for `on_double_press` (the old
  `on_double_press_tx` is gone). `on_drag` gives
  `Drag { phase: Down/Move/Up, x, y, start_x, start_y, dx, dy, clicks, .. }` in element-local
  points. `Drag::time()` is a per-event timestamp and `Drag::velocity()` a windowed 2-D
  px/s estimate; use those, not `poll`'s `now`, which every event in one frame shares.
- `on_wheel(|s, WheelEvent, tx| -> bool)` and `on_magnify(|s, MagnifyEvent, tx| -> bool)` run
  before scroll views if they return true. `ev.mods` has shift/cmd/ctrl/alt; `MagnifyEvent`
  `delta` is a relative factor (`1 + delta`), `wheel` says it came from Ctrl+wheel.
- Focus: a focused button consumes Space to activate it, so a global Space shortcut silently
  stops working after clicking a control. Make frequently clicked chips `.focusable(false)` and
  keep keyboard shortcuts in `AppSpec::on_key` (`Key::Text(" ")`, `Key::Escape`, arrows).
  Text fields, sliders and role=textbox should stay focusable.
- `AppSpec::on_key` only receives keys the focused control did not consume.
- Gesture/API sign conventions matter: test zoom by script, not by reasoning.

## Async, workers, and state ownership

- `Latest<T>` is **latest-wins**: one answer slot per handle; a newer request supersedes an older
  one even if it is still running. Set its waker in `AppSpec::setup`, call `request(input, blocking
  closure)` from handlers, and `take()` in `AppSpec::poll`. If you keep per-id request maps, clear
  entries for superseded requests, or a post you navigate back to will stay “loading 100%”
  forever because its answer was dropped.
- `AppSpec::setup(setup: fn(&mut S, Waker))` runs once; store the waker. `poll(&mut S, now, &mut
  Tx) -> bool` runs on wakes; return true only for visible change, call `tx.request_poll()` for
  the next frame, `tx.instant()` to skip transitions.
- `AppSpec::on_ready` is skipped by the virtual-time headless runner. Use `--realtime` in headless
  when the app must run it; `Runtime` tests can call `Shell::on_ready` directly. This is why
  `setup` must stay free of restored searches, auth and cache scans.
- Blocking IO (`reqwest::blocking`, mpv setup) belongs on a worker/Latest, never in `view`.
- Rune has no built-in HTTP timeout on your client; set `connect_timeout` and per-request
  `timeout`, or a dead source hangs the UI state forever.
- `ImageCache::new(waker)` once. `file(path, size_pt, scale)` keeps GIF/WebP/APNG motion;
  `file_scaled` keeps only frame 0 and downscales; `load(bytes)` for memory. `Image` is a cheap
  clone; `img.pixels()` goes into `.pixels_fit(&pixels, SurfaceFit::Fit|Fill)`. Decode is
  off-thread; a pending image draws nothing, so draw a preview/placeholder.
- `Pixels::replace(w, h, rgba_vec)` swaps a CPU frame into an existing handle with no view
  commit and returns the old buffer for reuse. It is the cheapest video path; drawing windows wake
  themselves. `Pixels::set` allocates a new buffer each frame.
- Video (`mpv-engine` software): one dedicated render thread only; `Engine::render_update()` before
  `render_sw_with(..., Rgba, &mut buf)`, then `report_swap()` (local patch) after a successful
  render. Set `video-timing-offset=0`; local files should use `cache=no` (stream cache settings
  delay the first frame); stream URLs get headers via `http-header-fields`. Keep a local paused
  flag: reading mpv's `pause`/`time-pos` properties is not a reliable UI state source, and
  `set_paused` followed by a property read can disagree. Cap render size (1920×1080) and never
  upscale the source.
- Rune's `rune-media` has no Linux/Android video decoder; mpv is the Linux path.

## Detail media tiers (2026-12)

- **Display tier** is `ImageCache::file_scaled(path, 1600, scale)`: static detail
  posts, pager neighbours and the loading preview (`min(detail_width, 900)`).
  `file_scaled` keeps only frame 0.
- **Native tier** is `file(path, 1600, scale)`: animated GIF/WebP/APNG for motion,
  and a static post only while `Zoom::wants_full_res()`. One full handle
  (`DetailState.full_image`), requested once, dropped on zoom reset or a post
  change; animated native pixels live in the bounded detail image map instead.
- **Android never uses the native tier** (`detail_tier` returns Display even when
  zoomed): animated media shows frame 0 at 1600 px. This is a deliberate
  deviation from desktop, not an oversight.
- Decoded detail images are bounded to 3 entries or 256 MiB of mip-0 RGBA,
  whichever comes first, never evicting the current post; the map keeps only the
  current ±1, and animated entries are current-only. Paths keep the current ±2
  and a 32-entry cap; progress only exists for ids with a live request or the
  current video.
- Downloaded videos go to `DetailState.video_paths`, never `paths`, and are
  opened through `video_source_for` before any image branch. A video path is
  never decoded as an image; clearing the cache drops it and the next open
  falls back to the stream.

## Detail pager input, chrome and motion (2026-12)

- Chrome insets are `Cell<f32>`s in `UiState` (`chrome_leading`,
  `chrome_trailing`), set in `view` from `cx.chrome_insets()`. The detail
  counter is right-aligned inside the trailing reserve, back/prev/tags start
  after the leading reserve, and the video bar narrows by both. The counter
  keeps a fixed 92 pt box so it survives narrow widths instead of sliding
  under the buttons.
- Pager keys: Left/Right and PageUp/PageDown step one page (one post here);
  Home/End jump to the first/last. Esc first resets zoom, then closes the
  sheet, then the detail page.
- Double-tap zoom reads `Tx::press_point()` in `on_double_press`; the
  handler is pointer-only and the first tap’s `on_drag` still runs, so a single
  tap is never consumed. A failed lookup falls back to the view centre.
- Zoom→pager handoff: while zoomed, a horizontal sample whose axis is
  exhausted (`!Zoom::can_pan_x()` or `Zoom::at_x_edge(dx)`) begins a pager
  gesture at the previous sample and feeds the current one to `Pager::pan`.
  `DetailState.pager_handoff` then owns the gesture until Up: zoom stops
  panning, and a cancelled Up restores the page at the handoff
  (`Pager::cancel` targets `start_page`) instead of rounding forward.
- `edge_paging` (default true, “page at zoom edge”) gates that handoff; with it
  off the same sample only clamps `Zoom::pan`. Test:
  `edge_paging_toggle_gates_the_handoff`.
- A page change keeps the current zoom: `on_detail_index_changed` does not reset
  it, and `sync_detail` → `update_zoom_bounds` re-clamps the translation for the
  new post. Only `open_detail`/`close_detail` reset. Neighbour previews use
  `Zoom::bounds_for` with their own contained size, so the incoming/outgoing page
  keeps the same transform mid-swipe. Tests:
  `page_change_keeps_the_zoom_and_reclamps_it`,
  `neighbor_preview_uses_the_retained_zoom_transform`.
- Release-to-dismiss: with the sheet closed and zoom at rest, a vertical release
  with a ≥1.5 ratio and either ≥140 pt or ≥60 pt at ≥1200 px/s slides the current
  media out (rubber-banded drag, spring-back, or spring-out then close). Only the
  media moves; the ambient and chrome stay fixed. A vertical drag while zoomed
  pans instead. Tests: `detail/dismiss.rs`, `swipe_{up,down}_closes_the_detail`,
  `fast_vertical_flick_closes_the_detail`, `small_vertical_swipe_keeps_the_detail`,
  `vertical_swipe_keeps_the_sheet_open`.
- The detail media area is full-window under the system bars; chrome, tags and the
  sheet compute a safe content rect. The ambient is one page-level `Pixels`
  texture from a 64 px cover-cropped decode, three box-blur passes radius 6, and
  a 0.64 wash baked in; the CPU blends base/next only while the pager moves. Do
  not add `El::blur`/`.cache`, a dissolve, or per-slot ambient. `El::shader` is
  available, but a simple uniform scale isolates at the presented rect (two
  passes); only a non-uniform/affine transform on the shader element keeps the
  target small. Tests: `detail::ambient::tests::*`,
  `view::detail::media::tests::{ambient_*,neighbor_preview_*}`.
- Reduced motion is computed once per commit (`LEAFBOORU_REDUCE_MOTION`
  explicit true/false wins over `cx.is_reduced_motion()`), stored in
  `UiState.reduced_motion`, and passed into pager/zoom `tick`, `end_drag`,
  `cancel`, `double_tap` and `fling`. Pager/zoom never read the environment
  themselves; a reduced tick commits the target on its first frame.
- The sheet is a sibling above `detail-area`; a wheel over it scrolls its own
  viewport and never reaches the zoom/page handlers, so no guard is needed.
  Verified by `wheel_over_sheet_scrolls_sheet`.

## Video backend boundary (2026-12)

- `detail/video` is the app-local backend boundary. `VideoSession` is the facade;
  only `worker.rs` names `mpv_engine`. The shared `mpv-session` crate is deferred
  (Stage 8 of the plan); keep the boundary clean rather than extracting early.
- Opening is async. `DetailState` stores `Opening { request, id }`, queues
  `VideoSession::open` on `Tasks::video_open` (`Latest`) and attaches the session
  only in `poll` when `(request, id)` still matches. The UI thread never calls
  `Engine::video`, `attach_sw_render` or `load`.
- State is explicit: Idle/Opening/Playing/Paused/Ended/Failed. Wake only while
  Opening (100 ms poll, 10 s timeout) or Playing (500 ms sample). Paused, ended
  and failed schedule nothing. Position/duration/`paused-for-cache` are sampled
  at 2 Hz, never per frame; a label or buffering flag commits only when it changes.
- Shutdown detaches. `VideoSession::drop` sets the stop flag, notifies and drops
  the join handle; the worker owns the last `Arc<Engine>`. `ThumbPool::drop`
  uses the same contract (stop flag, clear queue, notify, detach) so a blocked
  HTTP request cannot stall the UI thread at close.
- Chrome: the scrub bar is a real `role("slider")` with `range_value`,
  `range_step`, `a11y_value`, `on_step`, `on_set_value` and `on_drag` (cancel
  restores the pre-drag position). Retry/replay chips and labels come from
  `VideoState`; all engine/render errors are masked before display, never a URL,
  header or local path.
- While playing the scrub/control bar hides after 3 s of no pointer/key/seek
  input; any detail pointer move, key or seek shows it again. Back, counter and
  tags never hide.
- Android video is in Rune's scene: `detail/video/surface.rs` + `rune/video-android` create a
  Kotlin `ImageReader` (RGBX_8888, 4 buffers, GPU sampled/color-output) at the contained media
  size, pass `reader.surface` to mpv as `wid` (`hwdec=mediacodec`, `vo=gpu`,
  `gpu-context=android`, bilinear scaling), forward each `Image`/sync fence through
  `nativeVideoFrame`, and push `HardwareBuffer::from_raw` into
  `NativeSurface::push_hardware_buffer`. The Java image closes in Rune's `on_release`. The
  detail element draws `el().native_surface(surface, Fill)` at the zoom bounds, so pager,
  pinch/double-tap zoom, dismiss and clipping work. The window is opaque; the SurfaceView,
  backdrop, z-order and gesture gates are gone. Generation numbers guard stale readers.
  `ensure_detail_media` waits for layout on Android; `on_layout` retries. Fixture 640×360
  plays; 1080p60 vertical is smooth (p50 17.1/p95 25.8 ms, 0 drops); 4K60 is interactive but
  UI-bound (p50 25.2/p95 75-92 ms at 1220×686, 4-6 VO drops) because #5022 copies and 4K
  decode contends; the 1920×1080 render cap is deliberate. Audio, HEVC/AV1 and
  background/rotation lifecycle remain unverified. The UI keeps the standard set plus a
  buffered-extent track and a speed chip; local `cache=no` files show only the played
  extent.

## Facts sheet and account actions (2026-12)

- The sheet is an absolute **sibling** of `detail-area`, drawn after it. A wheel or touch drag
  over it reaches the sheet's own scroll viewport, so the zoom/page handlers on `detail-area`
  never see that gesture; no extra wheel/drag handler is needed. Keep it that way: a handler on
  the sheet's *parent* would run for both. Rune viewports do not scroll on a desktop **mouse**
  drag; adding `on_drag` would claim touch drags and turn off the viewport's native touch
  scrolling, so leave the mouse drag inert rather than break touch.
- Facts are `role("group")` rows labelled `"{label} {value}"`, with the visible label/value
  `a11y_hidden()`. `accessibility_json()` then exposes one node per fact (`fact-score`, …),
  which is what the tests assert.
- Order tags with `TagKind::group_order()` and only then take the display cap; taking first and
  sorting afterwards cuts artist/copyright tags on API-ordered sources.
- Gelbooru credentials paste: `SourceCredentials::from_gelbooru_paste` accepts the account
  page URL or a bare `&user_id=…&api_key=…` fragment. Use a **secure** scratch `TextEdit` and
  clear it as soon as it parses, then fill the user/key fields. The account section has one
  primary `sign in` action that saves the fields and authenticates; the old separate `save`
  chip is gone. Secure fields are redacted in `accessibility_json`, so the key never reaches
  the tree.
- Account state is `AuthPhase` (`signed out` / `restoring` / `signing in` / `signed in as
  <user>` / `failed`), not the free-form status line. The status is shown under the account
  heading; `notice` keeps paste/cache/volume feedback separate. A failed restore shows a grid
  banner with `retry` and `browse signed out` instead of silently searching anonymously.
- Startup, retry and source switches with a stored account authenticate **before** the search;
  the restored search runs once on success and never on failure. Previously the restored search
  started while `logged_in` was still false, so a restart showed an anonymous grid. Every auth
  request carries a request id and source; a late answer for another source/request is dropped.
  Duplicate presses while an auth is in flight are ignored. Sign-in success refreshes the same
  query; sign-out re-runs the current query as a guest when there is grid content to replace.
- `AppModel::deauthenticate` only clears `logged_in` and the Sankaku token. The shared
  `SourceCredentials` and the stored account survive, and Gelbooru still sends `user_id` /
  `api_key` on every query (that source's anonymous API needs them). “Sign out” is a session
  flag, not key removal; `forget saved login` is the separate clear action and do not claim a
  plain sign-out forgot the key.

## Performance HUD (2026-12)

- The HUD is `FrameStats` in `UiState`, fed by `App::on_frame_encoded` attached once in
  `app()`. Per frame it reads `update_ms + encode_ms` (Drawn only), `refresh_hz` and
  `skipped()`; `p50`/`p95` use the nearest-rank formula over the last 240 samples.
- `HudAccumulator` publishes at most every 250 ms. The hook calls
  `AppHandle::update_if` with the snapshot; `hud::commit` returns false when `perf_hud`
  is off or the snapshot equals `ui.frame_stats`, so there is no per-frame commit.
- `view` owns the enable gate (`hud::set_enabled`): with the HUD off the hook costs one
  atomic load; switching it on resets the accumulator. `app()` and `view` share the
  handle through a `OnceLock<Hud>` because `AppSpec::init` is a fn pointer, so the
  accumulator cannot be passed into `Shell` at construction.
- Text is `frame p50/p95 ms · N Hz · D drops` (`hud-frame`) with the thumbnail stats as
  the second line (`hud-thumbs`), in the medium and wide capsules only. Compact stays
  unchanged; no extra top-bar row, and the off element tree (219 nodes) and PNG match
  the HEAD baseline.
- `drops` counts `FrameOutcome::Skipped` reports (including covered-window skips), not
  missed vsyncs. `refresh_hz` is `FrameEncoded::refresh_hz()`. Real presentation
  (`on_frame_presented`, `presented_at`) is absent on X11, Wayland without
  `wp_presentation`, web and headless, so the HUD is CPU cost, not scanout latency.
- **Android still has no HUD samples**: the Android host does not wire `App::on_frame_encoded`
  (through PR #4971). Use `LEAFBOORU_FRAME_LOG=1` for poll-to-poll `frame dt` and
  `RUNE_COMMIT_BUDGET_MS=8` for commit phases. `frame dt` is not display FPS.
- Headless check: `--script` taps `settings`, `hud-toggle`, `settings-close`, then
  `--tree` at >= 1.5 s. Use `--realtime`; virtual time is compressed and `on_ready`
  needs wall time. The off run keeps the 219-node baseline exactly.

## Windows, title bar, chrome

- `App::titlebar(Titlebar::new(h).own_frame(true))` asks Rune to draw its own Linux frame
  (caption buttons + client-side corners on Wayland); `.window_drag()` regions move the window,
  `Cx::chrome_insets().trailing/leading` reserve space for the buttons. The root should clip to
  the same content radius (GPUI uses 12).
- `App::chrome(Chrome{..})` is mostly macOS; Linux window shape comes from the own frame.
- A floating bar is an absolute overlay child added after the scroll body; give the scroll content
  a top inset (`BAR_SPACE + margin`) so the first row is not hidden. The overlay row must not have
  a fill/on_press outside the capsule, or it blocks the grid.
- The settings modal uses `modal_layer` in `view/controls.rs`: a dimming scrim plus the panel with
  `.modal(true, dismiss)`, `.modal_wheel_outside(false)` and `.focus_return(trigger)`. Rune traps
  focus and prunes the background; the scrim is not the hit target and needs no `on_press`.
  Keep `enter_in_instant()`. The older hand-built layer with a press-swallowing panel is gone.
  The tree reports the layer’s effective opacity/fill, which is the quickest way to verify.

## Debugging and agent loop

- `--snap out.png --size WxH --scale N --at T`, `--tree out.json`, `--script events.json`,
  `--trace`, `--frames`, `--realtime`. Debug builds include tooling; release needs the `tooling`
  feature.
- `--tree` is the layout oracle: `elements[]` has `path`, `key`, `rect`, `fill`, `opacity`,
  `role`, `text`, plus `accessibility`. Use it to prove centering/overflow instead of eyeballing.
- Scripts: `{"type":"tap","key":"settings"}`, `{"type":"tap","x":..,"y":..}`,
  `{"type":"drag","key":"detail-area","dx":-420,"dur":0.25}`, `{"type":"wheel","x":..,"dy":-150}`,
  `{"type":"magnify","delta":0.5,"phase":"began"}`. A `key` must exist at event time.
- **Headless virtual time is compressed**: 900 frames may finish in 1.7 s wall. Network and mpv
  clocks run on wall time, so a 16 s virtual snapshot may show only 0.2 s of playback/loading.
  Use `--realtime` or a session test for real-time behaviour.
- Headless is software fill: text chips cost far more than images. 20 tiles with 3 small text
  chips each can be 10–15 ms p50 even when the grid without chips is ~1.4 ms. Real-GPU numbers
  are the only performance verdict; use a real display for frame pacing.
- `Runtime` (tests) runs `view` but not `AppSpec::setup`/`poll`/`on_key`; mutate state with
  `rt.update(|s, tx| ...)` to trigger a commit. `rt.find(key)`, `rt.pointer_down/up`, `rt.wheel`,
  `rt.key(KeyEvent{..})`.
- `Cell::get()` on a `Copy` state struct copies it; mutate a local and `set` it back (a
  `NearEndLatch` bug hid every page after the second because `cell.get().update(..)` updated a
  copy).
- Build with `CARGO_TARGET_DIR` outside the repo. Rune's graph takes ~5 min cold, peak ~2.6 GB
  RSS, and ~4 GB disk for a debug target; the app itself checks in <1 s.
- Common API names: `El::items_center`, `justify_center`, `padding/px/py`, `clip_rounded`,
  `enter_in_instant`, `hover_fill/hover_border/hover_brightness`, `pixels_fit`,
  `virtual_items`, `scroll`, `on_scroll_offset`, `on_layout`, `on_wheel`, `on_magnify`, `Tx::scroll_to`,
  `Tx::request_poll`, `Tx::instant`, `Latest`, `ImageCache`, `Pixels`, `Waker`, `Titlebar`,
  `Cx::safe_area/keyboard_inset/chrome_insets/env().scale`.

## Corrections from later profiling/reading

- **Text is not re-shaped per frame.** Parley shapes on commits with a two-tier shape + line-break
  cache; glyphs draw from an R8 atlas (Classic) or an outline shader (Windfoil) as uber-quad
  instances. The 10–15 ms headless number was **debug + software paint**, not the release GPU path.
  Do not use headless frame CPU to judge real scrolling; use a display and `--trace`/frame
  profiling.
- **`Tx::scroll_to` animates** (spring). Drag tracking and momentum need
  `Tx::scroll_to_instant`, or the drag target and the animated position fight each other.
- **`hover_fill` replaces the fill**; on an accent/blue button a translucent white hover fill
  turns the button gray. Use `.hover(Color)` (an overlay over the existing fill) to keep the hue.
- **Image handles are pending.** `Image::is_ready()` gates the switch from preview to full image;
  replacing the loading card with a pending image draws nothing. Add `.enter_in_instant()` to the
  full media element to avoid the default entrance fade.
- **Swapping roots loses scroll state.** A scroll view remounted after detail→grid starts at 0.
  Save the offset on the way out and re-apply it with `scroll_to_instant` for a few frames after
  the grid remounts.
- **`request_poll()` inside `poll` re-enters the same frozen frame.** For a pager/zoom animation
  that advances on the poll clock, `tx.request_poll()` loops within one turn and hits the
  four-round cap (`turn hit MAX_POLL_ROUNDS`). Use `tx.wake_after(Duration::ZERO)` to ask for the
  next frame instead. Input-handler `request_poll` is fine; this only bites poll-driven animation.
- Rune's frame is single-threaded (input, poll, view, layout, animation, paint on the UI thread);
  text and paint cost compete with input. There is no render thread to hide commits.

## Rework findings (2026-12-08)

- The reusable slider is `slider_control`/`slider_row` in `view/controls.rs`: `role("slider")`,
  `label`, `range_value`, `range_step`, `a11y_value`, `on_step`, `on_set_value`, and `on_drag`
  with the pre-drag value stored in `Drag.data` (a cancelled drag restores it).
  `keyboard_focus_only()` keeps a pointer click from stealing Space. Use it for volume, tile
  width, row height and the video seek bar; Rune core still has no slider widget.

## Rune Android 120 Hz (2026-12-09)

The app is a 2-column image grid at 1220×2712, current 384 dpi (2.4×). Pin `53432e1` is dev
after #5300 (direct-sampled AHB import), on top of `1ecebea` (#5022) and #4995 (pinned-shader preservation + damage behind static overlays), #4997 (live
`image_fast.wgsl`), #4991 (idle font eviction + shared atlas), #4993 (outline-free Vulkan
glyphs, overlay span splitting, ADPF hints), #4990/#4992, on top of #4986/#4979/#4971;
`985e6868e`/`c12eb7d0e` are the merged fallbacks.

Current pin, fixtures, continuous swipes:

| Variant | p50 | mean | fps | 1 / 2 vsync |
|---|---:|---:|---:|---:|
| full grid, `1ecebea` | 8.35 ms | 8.38 ms | ~119 | 299 / 1 |
| full grid, `2b3fcfdaa` | 8.37 ms | 8.91 ms | ~112.3 | 772 / 55 |
| blank grid (`no_images`) | 8.37 ms | 9.15 ms | ~109.3 | 726 / 71 |

Previous pin `cd10678fe`: grid 8.86 mean / ~113, blank 8.55 / ~117.0, user layout 8.44 /
~118.4. `no_images` is no longer a clean blank on this pin (it still ramps and is slower than
the full grid), so treat it as diagnostic only.

- #4979's pinned Vulkan pipelines + span splitting cut image cost from ~3.2 ms to ~0.15 ms
  and overlays from ~1.1 ms to ~0.04 ms over the blank. Its specialized `image_fast.wgsl`
  only compiled from #4997 on; earlier image numbers were the fallback shader.
- First gesture from idle is effectively fixed on #4993: first frame 7-8 ms, one ~16.9 ms
  wake frame, then 8-11 ms. `no_overlays` is clean 8.3; `no_images` still ramps (16-17 ms).
- A static settings sheet over a fling now holds 8.0-10.6 ms (was 19-22; #4989 closed), but
  opening the sheet from idle still bursts 20-40 ms for ~300-400 ms on every open. `commit`
  is 4.1 ms then, so the open path is GPU/present. Ablation: empty panel 8.3-10.4 after two
  frames; full controls without scrim still bursts; a panel `Transition::none()` override did
  not help. Filed as #4999; closed by #5006 on dev (`69fda78`, after this pin).
- `RUNE_COMMIT_BUDGET_MS` is logging-only; `.cache()` does not fix the sheet cost.
- Top inset: the Android root has no top padding; `safe_top` joins `BAR_SPACE + TOP_MARGIN`
  in `spec.top_inset`, synced in `on_layout`, so tiles scroll under the status bar.
- The first 12 s after launch is ~101 fps (p95 16.9 ms) and settles by the second run.
- 120 is not reached: the ~2% 2-vsync tail is present/pacing. The pin is a fixed dev commit,
  not a branch.
- History: #4971 hardware sampler took `Linear` 58.7 -> 77.1; `Nearest` was 80.6 there.
  `ImageFilter::Nearest` is no longer needed; re-add it only if reverting to `c12eb`.
- Diagnostic extras on `LeafbooruActivity` (force-stop, then `am start --ez/--es`):
  `no_images`, `no_overlays`, `empty_tiles`, `tile_clip`, `no_chip_clip`,
  `no_chip_truncate`, `detail_log`, `no_scrim`, `empty_settings`, `frame_log` (default
  true), `commit_budget`, `probe`. The old
  `present`/`latency`/`render_scale`/`no_damage` extras were removed; they only worked in
  the deleted patched Rune checkout.

## App work (2026-12-09)

Two app-side tasks followed the 120 Hz pass; they are not framework workarounds.

**1. Zoomed pan fling (fixed 2026-12-09).** `view/detail/input.rs` computed
`detail.drag_velocity` from the last `Move` delta over its own `dt` and fed that to
`Zoom::fling`; the pager used `detail.drag_tracker` (the 100 ms `detail/velocity.rs` window,
x only). Three symptoms followed from the last-delta estimator: a decelerating finger's final
frame read as near-zero or reversed; lifting after a >200 ms pause kept the stale pre-pause
speed; and every sample batched between frames shared `UiState.now`, so a 6 px delta over
the 1 ms floor became 6000 px/s and slammed the clamp. Fix: the tracker is 2-D
(`push(x, y, time)`, `velocity()`, `velocity_x()` for the pager; 100 ms / 16 samples; a
repeated timestamp replaces the newest sample instead of adding a zero-dt one), every
Down/Move/Up sample is pushed, and the zoom release velocity comes from the tracker. The
tracker is fed `Drag::time()` (per-event timestamp), not `ui.now` (one poll value per frame),
which is what made batched events share a timestamp. Regression tests:
`detail::velocity::tests::{a_decelerating_drag_keeps_its_dominant_velocity,
a_final_backwards_jitter_does_not_reverse_the_coast,
repeated_timestamps_do_not_explode_the_velocity}` and the three
`view::detail::input::tests::zoomed_release_*` cases.

**2. Android video via mpv — AHB in Rune's scene.** `detail/video/surface.rs` +
`rune/video-android` create an `ImageReader`, pass its Surface to mpv as `wid`, and push each
AHB into `NativeSurface`; `libmpv.so` is packaged by `rune/android/build.sh` and
`hwdec=mediacodec` keeps frames on the GPU. Pager, zoom, dismiss and clip work on video; the
window is opaque and the old SurfaceView/z-order/gates are gone. Fixture 640×360 plays;
On the pinned rev (#5300 direct-sampled import) 4K60 landscape at 1220×686 measures
p50 17.6 / p95 34.0 ms and capped vertical 4K60 p50 16.7 / p95 25.3 ms (was 25.2 / 75-92 ms
on `1ecebea`); 1080p60 capped vertical stays smooth. Full-height portrait rendering
(1080×1920 / 1220×2170, p50 ~41-42 ms) is still GPU-bound in mpv's render + final composite,
so the 1920×1080 render cap and bilinear scaling stay deliberate. Audio,
HEVC/AV1 and background/rotation lifecycle still need tests. See
`docs/21-MPV-ANDROID-EXPERIMENT.md` and the video plan in `RUNE-PORT-PLAN.md`.

## What is missing in Rune today (personal view)

- No render thread; a heavy paint/commit blocks input and scroll physics on the UI thread.
  PR #4971 adds an Android Vulkan present worker, not a render thread.
- No desktop video backend: `rune-media` covers macOS/Windows/web, so Linux/Android need mpv (and
  Android needs a native-surface route).
- Widgets are thin: Rune core has no standard slider/list/grid/password field components;
  focusable buttons swallow Space; no IME-safe password mask outside `TextEdit::secure`.
- Virtualization is manual: `VirtualItems` gives remount control but you own band math, key
  invalidation, caching, and momentum. Layout revisions in keys are a sharp edge.
- Performance docs explain philosophy (idle, prewarm, virtual rows) but not a frame profiler or
  “where did this frame go” trace for app code; tooling is headless-first. Android still has
  no `on_frame_encoded`/`on_frame_stage`, so the app HUD cannot see its frames.
- Pre-release API churn: geometry, scroll, and input APIs change; every app pins a rev and patches
  the engine (we patch mpv-engine for `report_swap`).
- Mobile hosts are now native in Rune (`RuneView`/`RuneActivity`), but the Android frame hooks,
  refresh guidance and app-level widget ecosystem are still thin; no first-class file dialogs or
  background services beyond the host bridge.
- Text shaping is solid (Parley) but the surrounding editing/accessibility/selection surface is
  young and platform-specific; docs are broad but uneven on edge cases.

## Parities that were worth knowing

- Virtualized tiles: mount the visible band + 200 px, 80-image LRU, never evict visible ids.
- Grid scroll offset 0 + content taller than the viewport means “not near the end”; don’t auto-page
  on launch or you burn an anonymous source’s quota.
- Page append should not remount existing tiles. Only the new keys enter.
- Pager physics: Flutter PageView spring mass .5 / stiffness 100 / damping 15.55635, one-page
  release nudge, 4 px axis slop. Zoom 1–5×, double-tap 2.5×, ease-out-quint 200 ms.
- Detail pager slots are full-page elements at `(index - page) * width`; zoom fits inside the
  current slot with `contain_size`, then pans within overflow.
