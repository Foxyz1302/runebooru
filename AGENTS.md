# Runebooru — project facts

Experimental Rust booru client (Sankaku/Gelbooru + synthetic fixtures) built on
[Rune](https://github.com/anomalyco/rune): one codebase for Linux desktop and
Android, pursuing measured performance over the previous Flutter build.
Source-only repo for now; no releases yet.

## Working principles

- **Foxyz's apps are real** — working Flutter prototypes (not yet public;
  "experiment" means unpublished, not toy):
  [projects](https://foxyz1302.github.io/projects/). The goal is Rune
  equivalents, used like Flutter: one codebase, desktop + Android. This app
  is the proof of viability: it started at ~30 fps and, working directly
  with the Rune maintainers, measured better than the Flutter build within
  days. Rune is rapidly growing (428 commits in 19 h observed 2026-12-11)
  against a plateaued Flutter and is already superior in several measured
  fields; it is still early and imperfect (the first-gesture/idle ramp is
  not fully gone) — treat imperfections as upstream-fixable, with data.
- **Upstream-first (default, not absolute):** Rune issues get bot-confirmed
  almost instantly and fixes merge within hours. Before hacking around a
  Rune limitation, check upstream issues/PRs and post-pin merges, and
  report/ask. Prefer a pin bump over a local workaround. Work around only
  when blocked and waiting costs more; record the upstream link and the
  removal condition, and keep the workaround small and removable.
- **Performance decides tradeoffs**, measured on device. Label claims
  verified vs unverified; a hypothesis is not a gotcha.
- **Testing split: desktop first, phone for proof.** UI look and design are
  iterated on desktop (more tooling: headless snap/tree, windowed builds,
  fast rebuilds). The phone is only for phone-specific behaviour and heavy
  performance verification (120 Hz grid, AHB video, touch gestures) —
  optimization work starts on desktop and is proven on the phone. The
  phone is intermittently available at best: it may be locked, on a
  charger, with a 10-minute screen timeout nobody sits keeping awake.
  Never block progress waiting for it; batch phone-only checks into rare
  sessions. Desktop tests + headless proof are the normal bar for UI work.
- **No experimental/placeholder UI by default.** User-visible work ships
  properly, fancily styled the first time. Experiments only when the owner
  asks for one: label it, timebox it, and set a keep-or-revert decision.
- **Reuse-ready for the other media apps** (Kemono, Pixiv, SwarmUI, ComfyUI,
  Meme collector, …): generic machinery (pager/zoom/dismiss/velocity,
  ambient, grid layout/drag, video sizing/session, HUD sampler) stays free
  of `Shell`/`Post`/booru types; booru specifics (sources, auth, tags) stay
  app-side. Protect that boundary now; extract a `media-ui` tier move-only
  when safe; design generic grid/detail APIs against a second real app,
  not hypothetically.
- **Profiler largely exists and now delivers on Android:** Rune ships
  `on_frame_encoded`/`on_frame_stage` (17 stages), opt-in `frame-profile`
  (`RUNE_FRAME_LOG` JSONL, wall + CPU per stage), `rune-perf-monitor`
  (`PerfPanel`, `rune.perf.v1` export) and OTLP slow-interaction traces.
  Android delivery landed upstream in #6786 (in pin since `208e42b8f`);
  #6176 closed on that basis. Our Android HUD consumes
  `on_frame_encoded` commit stamps (single-writer; poll sampler deleted —
  see backlog 2026-12-16). Remaining gaps: no Android scanout clock
  (`on_frame_presented` silently dropped at 208e; `presents_at` is a
  Choreographer target estimate), Present stage absent under
  PresentWorker offload, pipeline/layer build *events* (plain isolation
  builds were fixed upstream in #4480/#4672, #6123 closed; effect-format
  first-use builds remain the residual). The residual ramp is a
  cold-clock multiplier on steady cost (see backlog 2026-12-16), not a
  separate rebuild bug.

## Stack

- Rune pinned at `146d838c4723f4142387259acd62e7b4685de797` on main (dev incl. `38cc2ae7e` #6840 confirmed backdrop-pyramid reuse on unsplit whole-frame draws, `9f75a05fb` #6638 MobileTbdr, `b3a4cbd77` #6637 1-tap premultiplied filtering, `797b729a7` #6615 Android ScrollBlit). Unmerged branch `pin-latest` (`d1f0eba`, pushed) bumps to `43bdb657d22a0178ad648ecc3f6ded0abedfdf99` and adds the opaque-sheet Settings toggle — pending owner verdict (see backlog 2026-12-16). `rune/Cargo.toml` is the pin; `build.sh` fails on a `RUNE_SRC` mismatch. Fallback `a17957657`. Do not bump again until the branch verdict lands (keep A/Bs single-variable).
  Downstream patch table: accesskit vendor packages were renamed
  `rune-accesskit-*` upstream and are reached via path deps inside rune —
  no crates-io patches for them; the remaining vendor patches stay git-rev.
- `core/` — models, sources, cache, fixtures, waterfall layout. UI-agnostic,
  reused with `default-features = false`.
- `rune/` — separate workspace: `app/` (state/view/grid/detail/video),
  `video-android/` (JNI ImageReader/AHB bridge), `android/` (Kotlin host,
  Gradle-free `build.sh`), plus the reusable `leaf-pasteboard/` (clipboard
  copies with honest byte sizes) and `leaf-ui/` (toast state + pill) crates
  — the Rust `fox_utils` equivalents, app-agnostic on purpose.
- `vendor/mpv-engine` — mpv wrapper (desktop `render_sw`, Android `wid`).

## Commands

- Tests: `cargo test --manifest-path rune/Cargo.toml --release -p rune-leafbooru -- --test-threads=2` (443; use threads=2 — default-parallel full runs intermittently flake 2 timing-sensitive tests on this machine, all pass at threads=2/solo; +9 `leaf-pasteboard`, +4 `leaf-ui`; clone merge netted −9 vs 440 before this batch. Core via `core/Cargo.toml`, its `avif_media_decodes_for_ui_shells` fails pre-existing under the rune workspace's `default-features = false` core build, unrelated). Opt-in `--features profile` adds frame-profile logging (default off; +3 collector tests, +4 ignored manual harnesses).
- Compiler cache: `kache` via `rustc-wrapper` in `~/.cargo/config.toml`
  (machine-global, wrapper line only — do not run `kache init`: no fish
  shims, daemon, or auto-delete wanted). Content-addressed store with
  reflink restores on btrfs: a fresh target warm-restores in seconds
  (trial 2026-12-11: 285 s cold → 4 s warm, byte-identical binary). Measure
  disk with `df`, not `du` (shared extents count per target). If a build
  ever looks stale, `KACHE_DISABLED=1` bypasses it; diagnose with
  `kache stats` / `kache explain`.
- Desktop: `cargo run --manifest-path rune/Cargo.toml --release -p rune-leafbooru`
  (needs system libmpv).
- Android APK: fetch a Rune worktree at the pin, then
  `RUNE_SRC=<checkout> MPV_LIBRARY_DIR=<arm64 libmpv dir> bash rune/android/build.sh --build-only --release --abi arm64-v8a`.
  APK lands in `rune/android/build/arm64-v8a/`.
- Device perf harness: `~/.local/share/runebooru-perf-venv/bin/python scripts/device-perf.py [--only a,b] [--frost on|off] [--background on|off] [--opaque-sheet] [--real|--freeform --seconds N]`
  (Perfetto submit-vs-display cadence, ramp/steady/settle windows; venv is
  machine-local, recreate with `pip install perfetto pillow` if missing.
  `adb input` slow drags are injection-bound ~90 Hz — fling/settle windows
  are the truth. Segments must stay ≤30 s or the ~32 MiB ring overwrites
  the start.)
- **Perf/debugging tooling inventory:**
  - `scripts/device-perf.py` (on-device, Perfetto): submit
    (`QueuePresentKHR`, matched by pid captured at record start — trace
    process names are intermittently None) vs display (`present`
    slices) cadence; ramp/steady/settle windows; grouped launches;
    hook-based navigation; `--freeform` records ≤30 s trace segments +
    state telemetry while the user acts freely and groups presents by
    concurrent app state (wall/monotonic clock-calibrated). Flags:
    `--frost/--background on|off`, `--opaque-sheet` (pin-latest+),
    `--real` (Gelbooru `rating:g` / Sankaku `rating:s` defaults),
    `--fixtures` freeform. adb slow drags are injection-bound (~90 Hz).
  - State telemetry (app): `LEAFBOORU_STATE_LOG` (extra `state_log`)
    emits quantized detail-state transitions from `poll` (`STATE t=…
    page/phase/zoom/dismiss/sheet/settings`, `rune/app/src/app.rs`).
  - Desktop profile harness: opt-in `--features profile` (frame-profile
    JSONL via `RUNE_FRAME_LOG`/`RUNE_COMMIT_BUDGET_MS=1`, collector
    `LEAFBOORU_PROFILE_JSONL`); ignored manual harnesses in
    `rune/app/src/profile_harness.rs` (`phone_sheet_harness`,
    `phone_overlay_rounding_harness`, `bisect_*`); scenarios
    `rune/scripts/profile-*.json` (+ `rune/scripts/README.md` §5,
    `profile-phone-analyze.py`).
  - Startup hooks (permanent interface): desktop `--profile-dir`,
    `--fixtures`, `--search`, `--open`, `--settings` on main; `--sheet`,
    `--source` on pin-latest. Android extras map in `LeafbooruActivity`:
    intent hooks (`open` int, `sheet`/`settings` flags, `search`/
    `source`/`profile_dir` strings), session settings overrides
    (`frosted_glass`, `detail_background`; `sheet_opaque` pin-latest+),
    legacy diagnostics (`no_images`, `no_overlays`, `empty_tiles`,
    `tile_clip`, `no_chip_clip`, `no_chip_truncate`, `no_scrim`,
    `empty_settings`, `detail_log`, `state_log`, `commit_budget`,
    `ahb_fence` default true, `probe`).
  - Diagnostic branches (experiments, not shipped): `diag-dup-chips`
    (committed+pushed; `LEAFBOORU_DUP_CHIPS` mounts chips twice —
    verdict: offscreen instances are free, sheet cost unchanged);
    rects-only chips recipe (NOT committed — applied on tip146 then
    reverted: `tag_chip` early-returns a plain rect at estimated width
    under `LEAFBOORU_SHEET_RECTS`; verdict: text ≈15% of sheet cost);
    `diag-opaque-sheet` worktree superseded by the pin-latest toggle.
- Headless: `cargo run --manifest-path rune/Cargo.toml -p rune-leafbooru -- --snap <png> --tree <json> --realtime`
  (debug build, or release with `--features tooling`).
- Automation MUST launch with a profile sandbox and never against the live
  profile (`~/.config/leafbooru`): `--profile-dir <path>` (or env
  `LEAFBOORU_PROFILE_DIR`; CLI > env > live XDG) puts config at
  `<path>/config/leafbooru/config.json` and the media cache at
  `<path>/cache/leafbooru/media` — a sandbox with no config has no stored
  account and never reads the owner's credentials. Open-at-spot startup
  hooks (permanent interface, windowed and headless, no synthetic input):
  `--fixtures` (synthetic source for this launch; `LEAFBOORU_FIXTURES` is
  only the clip dir, not a mode), `--search "<query>"` (runs on ready
  instead of the restored query; after sign-in when a stored account holds
  the first search), `--open <n>` (0-based index into the first loaded
  page, clamped to the last loaded post, opened once that page lands),
  `--settings` (panel open on launch), `--sheet` (sheet open with
  `--open`), `--source <id>` (session source override). Android parity via
  intent extras mapped in `LeafbooruActivity` (`open` int, `sheet`/
  `settings`/`state_log`/`sheet_opaque`/`frosted_glass`/`detail_background`
  booleans, `search`/`source`/`profile_dir` strings → `LEAFBOORU_*` env;
  `profile_dir` resolves relative to filesDir). Session settings overrides:
  `LEAFBOORU_FROSTED_GLASS`, `LEAFBOORU_DETAIL_BACKGROUND`,
  `LEAFBOORU_SHEET_OPAQUE` (tri-state; persisted setting unchanged).
  Fixture posts with `id % 5 == 1` carry 60 tags (sheet scroll range).
  Canonical automation launch:
  `--profile-dir /tmp/<scratch> --fixtures --search "<query>" --open <n>`
  plus Rune's `--snap/--tree/... --realtime` flags. Malformed hooks abort
  the launch (exit 2) instead of falling back to the live profile.
- Upstream watch — run `gh-watch` as its OWN standalone shell call,
  never chained/filtered (piped tails hid detail lines on 2026-12-12):
  repo `scripts/gh-watch` (PATH symlinked), state
  `~/.cache/runebooru/gh-watch.json`. Per-session model: every agent
  session (main AND subagents — subagents run it first thing, before
  upstream-dependent work) is briefed once per new item (v4: comments,
  issue **state transitions**, **timeline events** incl. PR
  cross-references, and **merged-to-dev PRs**, plus unread
  notifications) on tracked threads **#6176** profiler, **#2360**
  corners, **#6395** frost, **#6409** PaintKeep/ScrollBlit, **#6633**
  regression, **#6831** blur resample, **#6786** frame hooks, **#6840**
  blur reuse, **#4988** ramp; `--ack` acks only the calling session, so
  no session can consume another's briefing. Fetch throttles to one API
  check per 60 s (`GH_WATCH_INTERVAL=0` disables, `--force` bypasses);
  output is never throttled. The upstream bot replies in minutes and
  marks decision asks `needs_decision` — surface those the same
  session.
  Manual fallback: `gh api notifications`, `gh issue view <n>`.
  Add new threads to the script's TRACKED list when filing.

## Gotchas

- Android video is in Rune's scene (`push_hardware_buffer`): the `ImageReader`
  must stay RGBX_8888 (mpv EGL output format 0x2; RGBA mismatches), 6 buffers
  (raised from 4: the freeze-on-large-videos report *fits* BufferQueue
  starvation — mailbox + importer cache + completion closure hold ~3 slots
  before mpv writes the next frame. Unverified hypothesis: needs a
  reproducing freeze clip before treating it as settled). The Java image
  closes in Rune's `on_release`;
  generation numbers guard stale readers. Stream cache is tuned for starting
  sooner: `cache-secs=30`, `demuxer-max-bytes=300MiB`, `cache-pause-wait=0.5`.
- Clipboard copies go through `leaf-pasteboard` (Ctrl+C in
  `state/shortcuts.rs`): decoded images are re-encoded to PNG by the crate
  (`Image::to_rgba` + `image` crate) and offered via `copy_formats_then`, so
  the toast size is the exact delivered PNG byte count — not the source
  file's size. Over the 32 MiB format cap or on encode failure it falls back
  to Rune `copy_image_then` and the toast omits size (`bytes: None`, never
  estimated). Large re-encodes (>1 MP) and file reads run on the crate's
  `Latest` worker, settled by `poll_pasteboard`. Exception — animated
  images (GIF / animated WebP / APNG, proven by byte-sniff or an animated
  decode, never by extension alone): direct Ctrl+C copies the downloaded
  file's original bytes (`copy_file_bytes`, the menu's original-file
  semantics) and the toast names the delivered format from the settled
  outcome (`GIF copied · {size}`, `WebP copied · …`, `APNG copied · …`);
  on Android the plan delivers a decoded PNG instead and the toast
  honestly says `PNG copied`. Still-image Ctrl+C is unchanged (measured
  PNG). Toasts are leaf-ui
  `ToastState` + pill (`state/toast.rs` is the thin adapter). Android image
  copy needs the `RuneClipboardProvider` manifest declaration (literal
  authority `<package>.rune.clipboard` — Gradle-free aapt2 packaging does
  not substitute `${applicationId}`); without it image copies fail while
  text copies still work.
- Detail copy menu (`state/shortcuts.rs` `copy_menu_items`, view
  `view/detail/copy_menu.rs`): plain Ctrl/Cmd+C on a video and
  Ctrl/Cmd+Shift+C on either kind open it — Rune distinguishes the
  shifted chord by `mods.shift` alone (`is_command('c')` matches both,
  and the shifted chord is no edit command, so it reaches `on_key`);
  plain Ctrl+C on an image/grid stays the direct copy. Rows hide what
  the platform/post cannot do (Android: no original-file row — its
  pasteboard plan delivers stills only as decoded PNG and video not at
  all — and no frame row; missing URLs/source hide) and disable what is
  merely not ready (`loading` / `no frame yet`), URL
  rows always live. Desktop frame copy reads the session's `Pixels`
  (`VideoSession::pixels` + `Pixels::to_rgba`) and PNG-encodes on the UI
  thread; Android frames have no CPU pixels. While open the menu owns
  the keyboard (arrows/Enter/Space/digits, Esc first — also the Android
  back route); the card anchors bottom-centre above the video controls.
  File rows (Copy video file / Copy original file) are enabled in every
  shown state and download-then-copy: selecting before the file lands arms
  one `PendingCopy` on the shell (post + action + the joined registry
  entry `Arc`, in `state/shortcuts.rs`), keeps the menu open showing
  `Downloading… N% · size` in the row's right-aligned mono hint (the
  metadata size shows in that hint even when nothing is downloading —
  previously hidden behind `not downloaded`), and `poll_pending_copy`
  dispatches `copy_file_bytes` when the entry settles — menu closed,
  paged away or back on the grid included (poll pumps while a copy
  download runs, `copy_download_visible`: the registry worker has no
  waker; toast `Video file copied · …`
  / `File copied · …` on the pasteboard settle; a streaming mpv session
  is a separate fetch and is never the joined download). There is no
  cancel-download: a finished cache download is harmless/useful and the
  registry dedups (re-selecting joins, never parallel-downloads; after a
  failure it starts one fresh attempt). Failure toasts `Download failed`
  and the row resets to its size hint. Platform hiding is unchanged
  (Android: no file rows at all). A future download manager reads the
  same registry (`detail_downloads` entries + `detail_progress` per post
  + `detail_download_starts`); it does not need the pending-copy job.
- Detail chrome is unified for images and videos: tap toggles it (bottom band
  excluded so seek/tags taps don't). It fades via explicit
  `Transition::opacity()` + `transition_opacity_motion`; poll-driven flips must
  call `Tx::animated()` or exiting elements unmount instantly (pop). Auto-hide
  arms ONLY while a video is playing (3 s); images and paused video never
  auto-hide. Visibility persists across page changes; a fresh open starts
  shown; ended/failed/open-timeout force it shown. The tap toggle is debounced
  300 ms (Android's single-tap confirmation delay; slower Rune pairs up to
  500 ms are covered by the restore below) and suppressed for paired taps by
  three signals: `Drag.clicks`
  >= 2 (Rune queues `Drag::Up` before `DoublePress` and decides pairing at
  Down), a press that cancelled a pending toggle at Down (within the window
  by construction), and our own last-tap pairing (550 ms / 100 pt backstop for
  Rune slop misses, which otherwise flip chrome with no zoom). A slow pair
  whose first tap already fired restores the pre-toggle visibility
  (`chrome_toggle_fired`). Decision points log under `detail_log` as
  `chrome-decision`. Stamp deadlines from `Tx::clock()` — Android touch
  `Drag::time()` is platform uptime while poll runs on the runtime clock, and
  mixing epochs made Android taps never fire. Only explicit actions (tap, tags
  button, wheel paging (shift/horizontal), keys) reveal chrome: wheel zoom is
  inspection like a pinch and must stay silent (no reveal, no auto-hide
  re-arm — clean view while inspecting); pan/pinch (Rune emits touch wheel
  throughout a pinch — consume `ev.touch` silently), swipe paging, seek/pause
  and hover moves must not; desktop mouse-move no longer reveals. Video double-tap
  thirds are left −10 s / centre play-pause / right +10 s with a transient
  feedback pill; on images double-tap zooms. System bars hidden (immersive)
  only in detail; the fullscreen chip locks orientation (desktop: Tx). With
  `bottom_ui` (Settings: controls at bottom) the search capsule docks to the
  bottom and detail back/tags mirror to bottom-left/bottom-right. The tags
  sheet is a bottom sheet over a dim scrim: tap scrim closes it and sheet
  drags never page/dismiss behind it. The panel scrolls from ANY start
  point inside it (gaps, text, chips): the panel itself carries
  `.on_drag(sheet_drag_scroll).claims_drag_axis(false).touch_drag_axis(true)`
  so it is the press target everywhere in the sheet — before that, a
  press on handlerless panel area fell through to the scrim sibling
  (whose empty drag claimed the swipe and whose tap closed the sheet;
  only chip starts scrolled). Vertical touch from a gap/text start
  keeps Rune's native viewport pan (the `touch_drag_axis(true)` other-
  axis rule; the handler only hears the cancelled `Up` and ignores it);
  mouse drags and claimed chip/link drags scroll through the handler
  (instant tracking + release glide). Tap inside the panel never
  closes; tap on the scrim outside it still does. Tests:
  `touch_drag_from_sheet_gap_and_text_scrolls_sheet`,
  `touch_drag_from_chip_scrolls_sheet_without_tapping`,
  `mouse_drag_from_sheet_gap_and_chip_scrolls_without_tapping`,
  `tap_inside_sheet_stays_open_tap_on_scrim_closes`. It slides up from 32 pt below with a
  fade on open and reverses on close (200/180 ms ease-out/in, presence-only —
  drag-to-close physics unchanged; reduced motion is fade-only). Scrim and
  panel mount as direct siblings under `detail-root` — never wrap them in an
  ancestor element: a wrapper mounting with the sheet plays the default
  presence fade, and an ancestor below full opacity is a Backdrop Root
  (`el/backdrop.rs`), so the panel's `backdrop_blur` samples only the
  wrapper's empty layer and frost pops in at rest instead of sliding in
  blurred (verified by bisect: the wrapper alone reproduces it, its removal
  fixes rest + mid-slide; the panel's own fade is fine — its blur record
  emits ahead of its own layer). Facts keep
  the responsive grid (`sheet_fact_columns`: 2/3/4 at <640 / 640+ / 980+ pt
  inner width). Tags are chips in a wrapping row per group at every width:
  kind-colour dot + tint/border, count inside the chip only when > 0, each
  group sorted by count descending (stable, so zero-count sources keep
  source order). Tap pushes a search frame as before; long-press (touch
  hold, Rune claims it at 0.5 s and suppresses the tap) or right-click opens
  the tag menu (Add tag — hidden against an empty live query / Exclude tag /
  Copy tag): add/exclude mutate the live query in place and replace the top
  frame via `submit` (no push, frame below loses its origin return), copying
  goes through leaf-pasteboard with a "Tag copied" toast. The tag menu owns
  the keyboard while open (arrows/Enter/Space/digits, Esc first — before
  sheet/detail, also the Android back route). Mid/bottom chrome hugs the screen
  edges; only the top counter respects the titlebar trailing reserve.
  Desktop mouse movement reveals chrome over a playing video
  (movement-gated so the synthetic post-release hover refresh cannot).
  While that chrome is hidden over playing (non-buffering) video with the
  pointer inside the detail area, poll hides the desktop OS cursor via
  `Tx::set_pointer_mode(PointerMode::hidden())` (grab `None`: hit-testing
  and the hover reveal keep working; Android cfg'd out). The hide also
  requires 750 ms of pointer stillness (`hover_moved_at`, stamped on any
  real move): continuous sub-gate drift keeps the cursor shown and
  re-arms the chrome deadline, and any move while hidden shows it at once. The seek
  fill/knob and time label render an extrapolated shown position
  (last sample + elapsed × speed, 50 ms poll ticks while playing with
  chrome visible; off while hidden/buffering/paused/scrubbing, samples
  re-anchor every 0.5 s). Time digits are per-place mono columns ticked
  manually in poll: every place rolls ±1 steps on natural progression
  (9→0 carry through a duplicate row; tenths on a shorter 100 ms roll
  so 1× playback flows), and every snap case (scrub, seeks/replay,
  load, format switch, hidden, reduced motion) lands instantly. The
  format follows the total: tenths under 60 s, whole-second `m:ss`
  (minutes past 59 as `mmm:ss`, unknown total included) at/above it,
  fixed per video once the total lands.
  A buffering stall is mpv `paused-for-cache` under playing intent
  (`buffering_stall` in `state/detail/video.rs`; user-paused cache fill
  is not a stall, and local `cache=no` files never report it): poll
  reads the flag every poll (50 ms ticks visible, 0.5 s otherwise,
  vsync-paced while stalled via the app-poll pump), onset folds the
  extrapolated shown position into the anchor so seek fill and digits
  freeze with no snap-back, stall samples refresh only duration/cache,
  and resume re-anchors then resyncs to mpv's playhead (hop ≤ onset
  lag). The "Buffering…" chip (spinner icon + text, centred above the
  seek track) is media state, not chrome: it mounts regardless of
  chrome visibility, while the time label stays visible frozen.
  The read must be `bool` (`MPV_FORMAT_FLAG`): mpv rejects the INT64
  read with `PropertyFormat`, which silently disabled buffering
  detection (and its freeze/cursor gates) until the video-round-2 fix.
  The video-controls row carries a compact 80 pt volume slider after
  the mute chip, through the same `set_video_volume` path as the
  Settings slider (one persisted `video_volume`, applied live to the
  session, unmutes when raised above 0).
- Loading UI in detail is unobtrusive: poster preview at the contained rect, a
  small bottom-left status chip (`bytes · %` for downloads) and a hairline
  progress bar on the image's bottom edge — no centred dialog for loading.
  States that need a tap get a centred affordance card instead, mounted
  after the sheet in `detail_view` (`detail_media_overlay`) so it paints
  and takes presses above the sheet/scrim, centred on the media bounds
  intersected with the uncovered area: size-gated images (size + dimensions,
  tap approves) and download/decode failures (error + retry through
  `retry_detail_media`, which forgets the registry entry). While the sheet
  covers the chip, loading duplicates as a small pill there. Decoded-ok
  means `is_ready() && error().is_none()` (`image_decoded_ok`): Rune
  settles decode errors as ready, and painting one is a blank quad. Every
  scaled still load (Display, Large, grid tile, detail preview, ambient)
  shares `detail_source_limits()`: source side 65536 px, source pixels
  268,435,456, source alloc 1 GiB — all three bounds must move together,
  because Rune clamps the *output* limits (`with_max_side` ≤ 8192,
  `max_pixels` ≤ 8192², `max_alloc` ≤ 256 MiB in `rune-image`) and a
  scaled load inherits them as source caps otherwise. Raising only the
  side (the earlier 16384 fix) still rejected >67 MP / >256 MiB sources,
  and the Native tier (`cache.file`, output-capped) rejected every
  >8192 px side with the `image` crate's "Image size exceeds limit" on
  every retry — the owner's deterministic failure card. So tier choice
  is dims-aware (`detail_tier(..., post_dims)` +
  `native_output_fits`): a source over the output caps takes the Large
  tier (scaled to 8192 px delivered) instead of a guaranteed-fail
  Native; the error→`detail_scaled_fallback` swap remains only as the
  unknown-dims safety net, deduped by handle id so it cannot loop.
  Streaming PNG / DCT JPEG paths stay bounded-working-set at these
  source caps; non-streaming formats are bounded by the 256 MP /
  1 GiB cap above. The spinner
  must be an *icon* leaf (ring + rotating arc, rune-kit pattern): Rune applies
  `LoopSpec` rotation only to icon leaves; text glyphs never turn. Detail
  downloads live in a model-side per-post registry (`DetailDownload`): Rune's
  `Latest` slot is single-slot latest-wins, so a download inside it orphans on
  swipe-away and restarts on return; the registry joins the running entry
  (cap 4 concurrent) and running progress survives page changes.
- Backgrounding pauses detail video (`pause_video_for_background` in
  `state/detail/video.rs`, wired in `app.rs`): Android fires
  `App::on_focus(false)` at `Activity.onPause` — the earliest Home/app-switch
  signal, ahead of `onStop` — and `App::on_visibility(false)` at `onStop`;
  desktop drives the same pause from visibility only (minimised/hidden/
  covered whole), never focus (a visible unfocused window keeps playing).
  Playback pauses at the extrapolated shown position (stall-frozen while
  buffering); an open still in flight attaches paused via
  `video_backgrounded`, and its timeout re-anchors on foreground so
  background time never fails it. Foregrounding never auto-resumes — the
  user taps play; a user pause/ended/failed state is untouched. Headless
  tests cover the state machine only; the Activity signal itself is
  device-verified.
- Debug HUD (`settings.perf_hud`, `view::hud_overlay` on grid and detail):
  frame graph + p50/p95 line plus thumb stats, or two video lines while
  playing (`VideoSession::stats_lines`: line 1 codec · hwdec · src→render,
  line 2 `{presented:.1}/{source:.0} fps` · vo drops · decoder drops ·
  pushes; the overlay widens to 366 pt in video mode, `hud_video_width` —
  widen the box for readability, never drop HUD fields instead; the
  worst-case pair line draws unelided at 390 pt, PaintTextRun-asserted in
  `hud_video_lines_fit_a_phone_width_window`). The presented side is the
  app-measured rate (desktop `frame_seq`, Android bridge pushes, over
  wall time — `PresentedRate`), which falls toward 0 through a stall;
  the source side is mpv `estimated-vf-fps` (DOUBLE, 24.0 on the fixture;
  the decoded stream's rate) with `container-fps` (also DOUBLE 24.0) as
  fallback and the last known rate held across starved samples
  (`SourceRate` — `?` only when never read), so a stall reads
  presented→0 against a steady source instead of flickering. There is
  no bare `fps` property in this libmpv build; `display-fps` is
  unavailable under the software renderer and
  `vo-drop-frame-count`/`frame-count` do not exist (all pinned against
  the fixture in `worker::tests::hud_stat_properties_exist_with_the_expected_types`;
  note mpv coerces INT64↔DOUBLE reads, so the FLAG read is the type
  discriminator for DOUBLE properties, unlike `paused-for-cache` where
  INT64 is rejected): the drop counters are INT64 `frame-drop-count` +
  `decoder-frame-drop-count`, per session. mpv's codec string is verbose (`H.264 / AVC / …`) and is
  shortened to its first segment. Samples come from
  `App::on_frame_encoded` on both platforms (the Android host delivers it
  per drawn frame at the 208e pin): CPU cost on desktop, intervals between
  successive `Drawn` commits (`FrameEncoded::at`, accepting 1-100 ms) on
  Android, publishing on the shared 250 ms cadence. The old Android poll
  sampler is gone — poll ticks fire for unchanged steps too and aliased
  into sub-vsync readings. Like GPUI's `on_frame_encoded`, the HUD samples only
  frames the app draws anyway and freezes when idle — it is not a reason to
  pump. The Android host only polls when the app asks: while a loading spinner
  is visible or an animated image is shown, poll ends with
  `tx.wake_after(Duration::ZERO)` (vsync-paced); otherwise the app sleeps.
- Grid tiles are rounded by default (`TILE_RADIUS` 10 pt, card radius + `clip_rounded` on
  the image; Settings `rounded tiles` off = radius 0 with no clip record) with the card
  fill behind the image, and tile overlays (info chip, tag pills, duration chip) are on by
  default too (`tile_overlays` setting; device-measured ≈ half the grid-scroll frame cost —
  overlays off took scroll from 46 Hz to 90 Hz @3col; see backlog). The tile focus ring
  paints only after keyboard navigation (`keyboard_focus` cell): pointer
  opens and background taps clear it, so touch users never see a stale
  outline on the last-opened tile. The search capsule insets wider than the
  grid gutter and casts a shadow (`El::shadow`) so it reads as floating.
  Drag-to-scroll is desktop-only in Settings (on Android it would claim the
  touch pan). The settings panel shrink-wraps to content (`max_h`, no
  full-height empty tail). Thumbnail requests decode a full viewport past
  the visible area (`THUMB_PREFETCH_VIEWPORTS` in `grid/layout.rs`); the
  mounted band stays ±200 px. Settings `prefetch thumbnails` (default on,
  both platforms) off requests the mounted band only
  (`layout::thumb_band_with_prefetch`); turning it back on widens the next
  `request_band`, in-flight requests are not cancelled. Leaving detail
  follows the settled detail post: paging live-updates `saved_grid_offset`
  (`sync_detail`, offset =
  tile_top − top_inset, GPUI `scroll_to_index`), any close-to-grid path
  (back/Esc, dismiss release/settle) restores there and rings that tile
  briefly (`highlight_id`, poll expiry, accent outline; reduced motion =
  static ring, no transition) — an unmoved close keeps the open offset
  exactly. Tag-push/search-replace closes never follow or ring
  (`close_detail_no_follow`): frames snapshot `open_grid_offset` (the
  pre-open scroll), and a pop's origin reopen closing unmoved must not
  fight the frame restore. First ready appearances fade via a wrapper
  child (the virtual key deliberately excludes tile state so the card
  survives Loading→Ready); the seen set is claimed in `drain_thumbs`,
  consumed by the builder, and cleared on every visible-grid reset —
  toggling fade off keeps the plain card image and claims no state.
  A tile ready before its first build (stack-pop restore: cached thumbs
  drain before the card mounts) now fades too: Rune mounts a fresh
  virtual subtree `Mount::Initial` (propagated from the virtual root, so
  a key/revision change cannot escape it), so the builder withholds the
  image on that first build (`thumb_built`/`thumb_withheld`), wakes
  poll, and `poll_thumb_release` rebuilds it animated next tick — the
  wrapper then mounts under the present card like the first-ready path.
  Consumed claims never replay: scroll-back in the same search lands
  whole, a pop to a previous frame is a new appearance context and
  fades. The return ring (`RETURN_HIGHLIGHT_SECS` 0.9 s hold, poll
  expiry): 3 pt accent ring inside a 1.5 pt dark halo edge plus a 22%
  accent fill flash, enter 0.08 s / exit 0.6 s (fill decays with the
  exit); reduced motion = static ring+halo, no flash, same duration.
- Grid scroll position is post-anchored, not pixel-based
  (`layout::ScrollAnchor`: first tile crossing the viewport top +
  in-tile fraction). `relayout()` captures the anchor from the
  settled offset/rects before re-packing and re-resolves it after,
  arming the poll restore that commands Rune's viewport, because a
  width change re-packs columns and tile heights under a stale pixel
  offset (the owner's lost-place-on-resize/rotation report). Detail
  close (`saved_grid_anchor` captured in `open_detail`) and
  search-stack frames (`scroll_anchor`, anchor-over-pixels
  precedence with the pixel offset as fallback when the post is
  gone) use the same anchor. It guarantees the top edge still cuts
  the anchored tile at the same fraction; another column's tile may
  also cross the edge after a re-pack.
- Search capsule (`view/top_bar.rs`): one layout at every width — [back chip when the stack is non-empty] leading search/submit chip, flexible field group, settings gear. The field is one grouped pill (`query-field` container carrying the rounded fill/clip): the text input flexes inside it and the clear chip sits inside that same rect at its right edge, 4 pt inset, only while the query is non-empty (clears the draft, keeps field focus, never submits). Capsule buttons follow the rounded-parent rule: radius is always half the chip height, so icon-only chips (search, clear, settings, narrow back) are full circles and the labelled back chip at ≥360 pt available keeps a pill body with a semicircular icon end. Field pill is 36 pt desktop / 44 pt Android (concentric inside the capsule pill); the in-field clear is 28/36 pt circular. Width is available − 40 pt (20 pt a side inside the safe + titlebar-trailing reserve) capped at 720 pt and centred, <360 pt available slims padding/gaps and makes back icon-only, Android chips are 44 pt. Display name is `runebooru` (window title, launcher label, `--version`); `leafbooru` stays only in internal identifiers (crate/package/config+cache dir/env names) that must not change.
- Animated images decode motion-capable on every platform: the detail
  Native tier (`ImageCache::file_with_limits` streaming past a 64 MiB eager
  budget) and, in the grid band, animated-classified tiles via
  `file_scaled_with_limits(stream_animations_over(4 MiB))` — plain
  `file_scaled` decodes frame 0 only, which was the animated-WebP freeze
  (GIF grid thumbs were frozen the same way). Classification is core
  (`Post::is_animated_image`: extension or any media URL naming
  gif/webp/apng/avif — a still WebP matches, an APNG-as-`png` does not);
  the detail tier additionally sniffs the downloaded bytes
  (`sniff_animated_image_file`: GIF loop ext, WebP VP8X-flag/`ANMF`, APNG
  `acTL`, `avis`) before the first decode, which is how APNGs reach Native.
  Rune's codec at the pin decodes animated WebP/APNG/GIF (verified);
  animated AVIF is rejected by Rune and falls back to a scaled still.
  Exception: an animated (or zoomed desktop still) source whose reported
  dims exceed Rune's output caps (side > 8192 or > 67,108,864 px) takes
  the Large tier — a scaled first frame at up to 8192 px delivered —
  because a Native decode there can only settle "Image size exceeds
  limit"; motion is lost only where Native was impossible anyway.
  Stills stay Display on Android even zoomed. Animated decodes are
  current-post-only in retention. The frame pump wakes on the decoded
  image's `is_animated()` (grid band included), never on classification.
  Settings `animate thumbnails` (default on, both platforms) off puts
  band tiles back on the still tier (first frame only, decoded handles
  dropped on toggle either way) and stops the grid pump; detail
  animation is untouched, and the band velocity gate above stays in
  force regardless of the toggle.
- Phone perf gates (2026-12-11; owner baselines in the phone backlog):
  animated band thumbnails paint through ONE shared `AnimationControl`
  (`Image::controlled`, `GridState.band_anim_control`); a decaying
  per-scroll-event delta peak > `BAND_ANIM_PAUSE_PT` (3 pt ≈ 360 pt/s at
  120 Hz) in `GridItems::scrolled` pauses it (tiles freeze on their
  current frame — no per-tile frame uploads mid-fling, no re-decode, no
  rebuild), slow-down resumes in `scrolled`, a dead stop resumes via
  poll's `BAND_ANIM_SETTLE_SECS` (0.15 s) timer, and the frame pump
  stays off while paused. Test:
  `band_animation_pauses_on_fast_scroll_and_resumes_at_rest`. The tags
  sheet keeps its σ20 backdrop blur at every scroll offset — there is
  NO scroll frost gate (removed 2026-12-11): a σ→0-while-moving gate
  saved the owner-measured +6-8 ms/frame frost delta on sheet scroll
  (~34 ms plain vs 40-42 ms frosted) at the cost of the frost visibly
  popping out and back on every scroll, and the owner prefers
  consistent frost over that saving. The frosted-glass toggle (σ→0
  everywhere) is the only off switch. Test:
  `sheet_frost_stays_on_while_sheet_scrolls` (toggle-off σ0 stays
  covered by `sheet_panel_is_frosted_sheet_scrim_stays_plain`).
  Harness evidence (debug build, CPU only — not Adreno): 200-tag sheet
  (60 chips mounted, the existing cap) scroll frame ≈13.3 ms vs 5.9 ms
  with no tags, i.e. the chip tree's retained paint walk dominates;
  `memo()` per group (≈0), `El::cache()` per chip row (worse: scroll
  invalidates the raster every frame, 13.3→18.8 ms) and `virtual_rows`
  (mounted window is viewport ±2 viewports, covering the whole 60-chip
  sheet) were all measured/rejected — do not re-add them for the sheet.
  The plain (unfrosted) ~34 ms sheet scroll remains unexplained
  harness-side; prime suspect left is GPU re-encode of the scrolled
  subtree inside the sheet's presence layer — Perfetto decides.
  `App::prewarm_effects(BACKDROP_BLUR | ISOLATION)` is set (background
  pipeline compile for the effects this shell draws; the Android embed
  host does not apply it at this pin — desktop window path only).
  Idle-ramp verdict: NO keep-awake/warmup hacks shipped. At the pin,
  upstream ADPF already reports work durations and fires a CPU+GPU
  workload-reset hint on the first touch/frame after ≥500 ms idle
  (`platform/android/perf_hint.rs`); pipelines stay compiled across
  idle, so a ≥10 s idle spike is DVFS governor lag and/or rest-trim
  cache re-uploads (upstream), not something app code can pre-warm
  without burning battery. Capture first (backlog), then decide.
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
- Detail page enters/exits with `Transition::scale(0.97)` under one stable
  `app-root` (grid XOR detail child; the media quad also fades in via
  `media_fade_pending`). Affordable again since #5594 (our pin): presence
  scale composites on the GPU layer instead of re-encoding subtrees per
  frame — measured enter frames drop to the ~8 ms idle baseline after the
  first few (was 35-48 ms sustained on `53432e17f`, upstream #5572).
  The grid root carries the matching exit fade and the detail root fill is
  opaque, so pages blend instead of flashing clear color. Dismiss keeps its
  travelled offset into the close so the slide continues off-screen; while
  dismissing, neighbour slots and the slot clip unmount (ambient stays
  mounted). Do not put `.modal()` on
  the detail root: it shrinks its
  presented rect.
- Detail preloads full media for neighbours within `preload_neighbors`
  (Settings slider, default 1, 0-5) through the download registry without
  Latest waiters. Non-video posts over `large_image_mb` (default 20 MB,
  0 = off) do not download until tapped; approval lasts the detail session
  and cached/running downloads bypass the gate.
- Detail: swipe page changes reset zoom; chevron/keyboard steps animate via
  the pager settle and keep zoom. A drag grabbing mid-settle catches the
  fractional page; a tap mid-settle snaps to the captured target at release.
  Neighbour previews use the retained zoom transform; unzoomed vertical
  release dismisses (media only; ambient fades with the dismiss offset).
  Pinch commits are `Tx::instant()` so zoom tracks fingers 1:1. Image zoom
  ceilings are per-post dynamic: `clamp(effective_max / contained_max_at_fit
  * 2, 3, 24)` where effective is `Post.width/height` (both parsers store
  the *file* dims there — Gelbooru/Sankaku `width`/`height`; sample and
  preview dims are separate fields, pinned by parser tests in
  `core/src/net_source.rs`) capped by `delivered_max_px` (what the tiers
  actually decode: desktop zoomed stills/animated up to the 8192 px
  Native/Large output cap, Android stills the 1600 pt Display target at
  window scale). Recomputed in `update_zoom_bounds` on open/page
  change/layout with the kept zoom clamped into the new ceiling.
  Rationale (owner feel report): the old `clamp(native/contained, 5, 16)`
  stopped *at* 1:1 with a 5x floor — small images over-zoomed into blur
  and panoramas in small viewports could not reach 1:1. Now 2x headroom
  past delivered 1:1 for inspection, a 3x floor, a 24x hard cap. Videos
  keep the fixed 5x; images with missing dims get the 3x floor. Pinch,
  wheel zoom, keyboard steps and double-tap all respect the same
  ceiling (double-tap step is `max(2.5, delivered-1:1 scale)` clamped
  to it — one double-tap lands on actual delivered pixels, pinch can
  continue to the headroom cap); `Zoom::reset` keeps the native
  size/ceiling so an Escape reset doesn't drop the cap.
  Ambient is one 64 px box-blurred `Pixels` texture (poster sources,
  pager crossfade) — keep the baked recipe (owned static source). Video
  ambience (`video_ambience` setting) is GPU clone-blur, not sampling:
  while a settled detail page shows a playing/paused/ended video, the
  view draws the same video texture a second time behind the sharp
  front element, scaled 1.45x about the video centre with `El::blur`
  (56 device px, expressed in points as 56/ui.scale) at 0.85 layer
  opacity (`view/detail/media.rs` `detail-video-glow-*`, gated by
  `Shell::ambilight_clone_visible` in `state/detail/ambient.rs`:
  ambience on + settled current post + session has a frame; the clone
  hides during pager drag/settle/dismiss and the poster ambient shows
  underneath). Desktop clones share the worker `Pixels` handle; Android
  clones share the `NativeSurface` (Rune draws one surface from multiple
  elements without duplicating the GPU frame — per-draw rect/filter/
  opacity; the AHB import and its fence are per pushed frame, shared).
  The blurred clone's edge melting into the poster ambient is the beam
  falloff (measured portrait snap: near-edge (145,205,8) vs far-field
  bg (18,19,20); the old uniform sampled wash was flat (76,80,11)
  everywhere). Defaults are platform-split (`default_video_ambience` in
  core config): **on desktop, off on Android** — a stored value always
  wins, missing-field files get the platform default. Android defaults
  off because the blur pyramid stacks on a 4K60 path that already
  measures GPU-bound on the target phone and the clone is unmeasured
  there (code compiles for aarch64; double-draw + blur + cost on device
  are owner checks — the Settings toggle now shows on Android too so
  the phone can flip it). Cost shape: one isolated layer target
  (bounds grown 3 sigma, pooled/bucketed) + Reduced-mode 4-pass blur
  (prefilter + 2 reduced passes at sigma/3 clamp 8x + reconstruct) per
  frame over the grown clone rect; first mount can spike on target
  allocation. The old sampled path (10 fps `prepare_sampled` +
  140 ms interpolation) is deleted; `frame_seq` stays (worker fps
  stats). Headless proof: `--open 10` fixture video at 2.5 s,
  portrait + landscape snaps, gradient vs sampled baseline.
  Live chrome frost is `El::backdrop_blur`, which
  exists at the pin (batched, compact union copy, CPU-parity); `El::shader`
  never receives backdrop pixels and `system_material` falls back to fill
  on Android. Every frosted surface runs the shared vibrancy chain
  (`controls::frost_blur`: `BackdropBlur::new(σ).saturate(0.75).brightness(0.9)`)
  — sigma alone did not read as frost on desktop. Diagnosis (headless
  scrolled snap at scale 1, capsule top/bottom bands over busy tiles):
  blur structure was correct (fill and blur on the same `topbar-capsule`
  element) and σ10 already cut mean pixel gradient 5.0–6.3 (σ0) to
  0.31–0.49 over the high-frequency fixture checkerboard, but at photo
  spatial frequencies σ10 device px leaves large shapes and full
  saturation readable through the 0.62 tint — the owner's "just
  transparency" screenshot. σ16 + vibrancy: gradient 0.18–0.26, chroma
  −37% vs σ10 plain, saturation 0.21 → 0.14. Pyramid pass counts from
  Rune's `SIGMAS`/`levels()` (passes = 2·level+1 per batch): σ16 pt is
  level 3 at scale 1 (7 passes, same as σ10/σ12) and level 4 at phone
  scale 2.4 (9 passes, same as σ10) — the stronger frost costs no extra
  pyramid passes; the vibrancy chain swaps the plain composite for the
  filtered one (one draw, extra ALU). Only the sheet at σ20 crosses a
  level (9 desktop / 11 phone passes), and those passes run at the
  deepest mip (region/16+ texels). Final sigmas (tree-verified +
  translucent fill): search capsule σ16 / card 0.62 (`view/top_bar.rs`),
  detail chips (back, counter, prev/next, tags) σ16 / card 0.62 as
  consecutive siblings in `detail_chrome` so their records batch
  (`view/detail/chrome.rs`), video scrim-bar only σ16 / existing `bg`
  0.45 tint (seek track and the chips on the bar stay plain — the scrim
  record sits between them), tags-sheet panel σ20 / card 0.72 (scrim
  drawn first stays plain dim, so the panel blurs dimmed media). Still
  deliberately plain: settings panel, modal and sheet scrims,
  toast/feedback/caption pills, tiles, ambient. Under reduced
  transparency or a non-copyable target Rune skips the blur and the
  translucent fills draw alone — keep them legible standalone. Phone
  measurement is deferred (desktop headless frame times are not Adreno
  evidence): grid fling under the capsule, sheet-open cost, video bar
  over 1080p60 portrait, legibility over white/black art. If the
  large-surface video bar demands it, gate there first
  (`VIDEO_BAR_BLUR_SIGMA` → 0 in `chrome.rs`).
  Settings toggle "frosted glass" (`StoredSettings.frosted_glass`, default
  on, both platforms): off drops every frosted surface to σ0 through the
  one `controls::frost_blur(enabled, σ)` helper — fills stay translucent
  (the degraded look, cheapest path; opaque fills when off were considered
  and rejected as a bigger diff for a look nobody asked for). It exists
  because the Adreno cost is unmeasured and may be tanking phone fps
  alongside the other heavy features; the backlog measurement below is
  unchanged. Desktop blur degradation RESOLVED upstream (#6395/#6407, pin `e2efa0e`, device-verified 2026-12-11): owner discriminators ruled out CpuPainter fallback (`RUNE_CPU_FIRST=off` opens on Vulkan) and the damage-armed borrowed pass (`RUNE_WHOLE_FRAMES=1` still fill-only); upstream `RUNE_GPU_LOG` logging printed nothing because the composite *succeeded* with a black erase mask. Root causes fixed in #6407: `resend_uploads` did not reset `BackdropBlur::white_uploaded` (a lost staged 1x1 white-mask upload stayed transparent-black permanently — erase pass no-ops on transparent targets only, exactly the steady-state sharp-through-capsule symptom), and pool reuse/`prepare_backdrop_blur` did not heal missing `first` binds (`encode_batch` silently skipped). Verified on the real window via inspect-socket capture: capsule interior gradient 1.25 vs 12.1 outside (~90% reduction). #6395 closed by #6407; confirmation comment posted with device numbers. Our app-side diagnostics remain (CPU-settled log line + `LEAFBOORU_FRAME_LOG` presented-damage transitions) and are now largely redundant with upstream `RUNE_GPU_LOG` branch logging.
- Desktop corners: transparent window on desktop only
  (`App::transparent(!cfg!(target_os = "android"))` in `app.rs`; Android
  stays opaque), outermost `app-root` fill alpha-0 (`app_root_fill`),
  inner roots paint `theme.bg` inside the rounded clip
  (`window_corners` in `view/mod.rs`), so corners show the desktop
  (headless-verified alpha 0; real-display pending user check). Radii
  fold per corner: square when maximized/fullscreen
  (`cx.is_maximized()` / `cx.is_full_screen()`) or when either adjacent
  edge is tiled (`cx.tiled_edges()` — Linux Wayland xdg_toplevel ≥v2 /
  X11 `_GTK_EDGE_CONSTRAINTS`; `None` on macOS/Windows/headless keeps
  the radius, so snapped corners there stay transparent). Radii morph
  over a few frames after a state change; settled values are exact.
  No shadow with transparent + `own_frame(true)`; X11 needs an ARGB
  visual + compositing WM else opaque fallback. Upstream draft PR
  #2360 (own-frame with shadow/rounded corners) is still open; if it
  lands, revisit/revert this workaround.
- Caption controls contrast: Rune draws the own-frame caption glyphs itself
  (transparent fill, OS-scheme polarity) over app content, so white glyphs
  vanished over bright posts. `view::controls::caption_backdrop` paints a
  dark pill behind them: always on the grid; in detail only while the
  unified chrome is shown (it rides the shared chrome opacity transition,
  fading out with the rest for a true clean view; the Rune-drawn glyphs
  themselves remain regardless and go faint over bright content).
  Handlerless, so presses pass through and the later-painted caption row
  wins; `view` pins `cx.caption_color(theme.text)` since the app theme is
  always dark. The pill is the glyph cluster — 10 pt glyphs in 46 pt
  Windows rects or Linux round cells, layout derived from the reported
  inset against Rune's caption constants — expanded by the vertical
  padding (12 pt in the 44 band) on every side and centred on the glyphs,
  not inset-wide shifted in by 6 (that read 24 pt inside / 12 pt outside
  on Windows). Gated on non-zero insets, so it is absent
  headless/native-frame/full-screen.
- A shared `CARGO_TARGET_DIR` across worktrees can silently relink stale
  artifacts (identical binary hash despite source changes; `touch` does not
  always fix it). After a suspicious rebuild, verify with sha256/`strings`
  or `cargo clean -p <pkg>` before trusting the binary.
- Desktop builds from a worktree keep data in the same config dir; Android
  reinstalls that must preserve app data need the existing debug keystore
  copied into `rune/android/build/` first, else `adb install -r` fails
  with `INSTALL_FAILED_UPDATE_INCOMPATIBLE`.
- Search page size (`page_size`, default 20) is Flutter's discrete
  `[5,10,15,20,30,40,50,75,100]` for both sources, stored verbatim and
  normalized (nearest option, ties smaller) at the point of use; it applies
  to the next search/page, with no live refetch. Sankaku's guest cap stays
  post-count-based (`at_guest_limit`, >= 200 posts), so sizes that do not
  divide 200 (75) can overshoot into one more page before the cap applies.
- Credentials live in the local config in plain text; never log them.
- Fixtures are synthetic by design; never commit real-post media as fixtures.
  README screenshots are owner-provided device captures and may show real
  posts (added at the owner's explicit direction, 2026-12-10). Real Sankaku
  only with `rating:s` when explicitly needed for a smoke test. For manual
  desktop testing prefer Gelbooru with `rating:g` (e.g. `scenery rating:g`)
  — much milder, more filtered content than Sankaku.
- Real-display testing is user-owned: don't launch GUI apps or send input to a
  phone the user is testing. Treat the phone as intermittently available
  (locked / charging / 10-minute screen timeout), not a rig on demand —
  see "Testing split" in Working principles.
- Desktop keyboard shortcuts live in `state/shortcuts.rs` (pure decisions)
  applied from `app::on_key`, `grid_keys`, and a detail-root
  `on_key_preview`: Tab/S toggles the tags sheet in detail only (the
  preview claims Tab before Rune's focus navigation, covering a focused
  chrome button; `on_key` covers nothing-focused; Shift+Tab and Tab on
  grid/settings/text fields stay native). Ctrl/Cmd+C (`KeyEvent::is_command`)
  copies the ready detail image through leaf-pasteboard (PNG re-encode with
  the exact delivered size in the toast — see the clipboard bullet above;
  animated images copy original bytes instead;
  preview-only/still-loading images toast "Still loading…" and never copy
  a lesser tier) and the selected post's link (file URL, then post URL) on
  the grid. Plain Ctrl+C on a video and Ctrl/Cmd+Shift+C on either kind
  open the copy menu instead (see the clipboard bullet); on the grid the
  shifted chord keeps the plain direct link copy.
  `+`/`−` (=/_ too) step zoom ×1.25, `0` fits, F/M/L take the
  fullscreen/mute/loop chip paths (video, sheet-closed), Ctrl+F or `/`
  focuses the search capsule. Detail arrows (`DetailArrow` in
  `state/shortcuts.rs`, same text/settings/copy-menu guards): Left/Right
  seek ∓10 s with the double-tap feedback pill on video posts (paused
  included; behind the tags sheet they fall back to paging) and page
  prev/next on images; Up/Down page prev/next on every detail post;
  PgUp/PgDn/Home/End page/jump on all posts, unchanged. Precedence: settings modal first (Esc
  close), then the copy menu when open (Esc closes it before the detail
  stack; Android back lands here), then the tag-chip menu when open (same
  Esc-first rule, before the sheet), then a focused text field keeps native
  edit/copy (Rune's editor consumes edit commands before the focused
  `on_key`; `Tx::text_focused` guards the rest); detail Esc stack
  (zoom > sheet > close) and grid Esc stack-pop are unchanged. Toasts
  (`state/toast.rs` on `UiState`, poll-expired): one at a time, 1.8 s text
  / 0.7 s video-feedback, the detail toast paints above the sheet. The
  settings panel lists the bindings (desktop only).

## Parked parity queue (Flutter audit 2026-12-11, parked by owner)

Flutter reference app: `/mnt/torrents/G_drive_backup/.Projects/SoyDev/Flutter/leafbooru`;
copy/save multiplatform reference: Flutter package `fox_utils`
(`Flutter/.shared/fox_utils/`). Parked in audit rank order: (1) save/download
to user-visible storage, (2) copy/open actions bundle (Ctrl+C copy landed
on the shortcuts-copy branch; save/open still parked), (3) related
parent/children row (incl. Gelbooru `parent_id` parse fix), (4) tag
autocomplete, (5) detail minimap strip, (6) facts polish (favorites/source
ID/upstream source; Gelbooru tag counts are 0 — show conditionally),
(7) prefer-sample grid setting (cache-key split needed), (8) tile retry +
context menu, (9) draggable details panel, (10) pixiv layout, (11) hero
flight (wait for framework), (12) video hold-for-2x. Deliberately NOT
porting: per-chip frosted glass, playback-lab knobs as user settings,
raw-JSON sheet as user UI, Flutter's page-size `hasMore` bug.

**Search navigation stack (implemented).** A tag tap in the detail sheet
pushes the live grid as a frame (`Shell.search_stack`, cap 16, oldest
evicted) and searches the exact tag as the new top frame; a typed submit
in the capsule replaces the top frame's query in place, so back still
pops to the frame below. A frame is a core `SearchSnapshot`
(query/posts/page/has_more/next_cursor/selection) with its source choice
checked at pop, plus scroll offset and its post anchor (anchor wins
at pop when its post is present, so a rotation between push and pop
restores the same post), active tile, the guest-cap flag and
— when the push came from detail — `return_to`: the origin post
(index+id) and sheet flag as captured at push. Back pops with
posts/scroll/paging cursor intact and no new search (one generation
bump stales in-flight search/more/thumb work, and the search/more tasks
are cancelled); when the popped frame has a `return_to`, it also
reopens that post through `open_detail` with the sheet flag as captured
(zoom resets as on any fresh open; media/ambient/preload behave
normally), so a misclicked tag tap returns straight to the post and
sheet. A typed submit clears the frame below's `return_to` — the user
took over, so back then lands on that grid alone; deeper frames keep
theirs. Tiles rebuild from the posts on restore and thumbnails come
from the shared caches. Back input: the capsule's `search-back` chip at
every width (it docks with the capsule under `bottom_ui`), Esc on the
desktop grid (grid key handler, then app `on_key`), and Android system
back — the #6145 host routes it as `Key::Escape` (`RuneActivity`
`onBackPressed` -> `dispatch_back_escape`), so settings close, detail
zoom-reset/sheet-close/detail-close and IME blur keep their existing
one-press-at-a-time precedence before a press pops the stack. The
return is consumed with its frame, and an origin reopen simply becomes
the detail those presses then act on — no loop. Search-content changes
animate symmetrically: a push or typed replace arms a direction that
poll bumps into `grid.content_epoch` when the page lands, a grid-landing
pop bumps it immediately, and the grid-content element keys on
(epoch, direction) under a 180 ms directional fade/slide (20 pt,
mirrored on pop; detail slot `frame_motion` stays INSTANT). A pop that
reopens an origin detail skips the bump — the grid↔detail page
transition is its animation. Non-stack searches (initial, source
switch, auth, retry, paging) never bump. Detail close remounts the
grid but is not a content change: `close_detail` arms a one-shot
suppress so that mount is transitionless (page crossfade only) —
content animation fires only on push/replace/pop landings. A source switch clears the
whole stack; frames keep their loaded posts regardless of later
page-size changes. Tag-chip long-press add/exclude (audit #3, landed):
they mutate the current query in place via the typed-submit replace
(`state::tag_menu`), no push — see the detail-chrome bullet. Tests:
`tests::search_stack_*`, `tests::tag_menu_*`, `state::tag_menu::tests::*`.

## Phone test backlog (batched; phone is intermittent — see Testing split)

Pending on-device checks, accumulated 2026-12-11:
- **Owner device baselines (Xiaomi, Adreno 710, 120 Hz, 2026-12-11)**:
  grid scroll on real content 15-19 ms/frame (fixture grid ~8 ms);
  detail swipe 10-12 ms; **sheet scroll ~34 ms plain, 40-42 ms frosted**;
  idle-ramp first-gesture spike 24-30 ms (first frame(s) after ≥~10 s
  idle). Desktop/harness frame times are NOT Adreno evidence — the
  harness numbers below are debug-build CPU ratios only.
- **Re-measure after the phone-perf gates (same scenarios)**: sheet
  scroll fps (the σ→0-while-scrolling frost gate was REMOVED
  2026-12-11 — owner accepts consistent σ20 frost at the measured
  40-42 ms over the plain ~34 ms rather than frost popping out during
  scroll; the plain ~34 ms itself is still unexplained — see the
  sheet bullet); grid fling with animated
  GIF/WebP tiles in the band (band transport pauses during fast scroll,
  resumes at rest); idle 10 s then first-swipe spike size (expect
  unchanged — no warmup shipped, see idle verdict below).
- **Desktop frame-profile pass (2026-12-11, `profile-pass` branch; release
  build, desktop GPU headless + Runtime harnesses — NOT Adreno evidence)**:
  opt-in `profile` feature (off by default, never in `build.sh`): Rune
  `frame-profile` rows (`RUNE_FRAME_LOG`, `RUNE_COMMIT_BUDGET_MS=1`) plus
  app collector (`LEAFBOORU_PROFILE_JSONL`, 17 stage spans + memo/paint
  cache counts per frame); scripts `rune/scripts/profile-{grid,detail,sheet}.json`
  (sheet at 1280×400 so its content overflows), commands in
  `rune/scripts/README.md` §5. Stage p50 (CPU wall; commit is inclusive of
  view/layout/text, paint/apply/upload/encode/submit separate):
  grid wheel-scroll (stills, 60f) total 2.94 ms — commit 1.36 (view 0.51,
  layout 0.13, overhead ~0.7), paint 0.87, apply 0.33, upload 0.02
  (mean 0.15, p95 0.32), encode 0.17, submit 0.32; paint misses ~291/
  frame (new band tiles) vs ~56 at rest. Detail drag+settle (72f) total
  0.79–0.99 — commit 0.21–0.26, paint ~0.10, upload p50 0.015–0.019
  (page-change spikes drive p95 2.67 on drag 2), encode ~0.08, submit
  ~0.30; memo counts are 0/0 in every scenario (no `memo()`/`cached()` on
  these paths). Sheet scroll frosted-gated (17f, fixture 7 tags) total
  1.18 — commit 0.38 (layout 0.003: retained), paint 0.23, upload 0.008,
  encode 0.09, submit 0.29; plain (frost off in sandbox config) redraw
  p50 0.80, encode 0.045, submit 0.12. Many-tag Runtime harness (release,
  200 tags → 60-chip cap): scroll frame p50 0.79 ms vs 0.07 no-tags —
  paint walk 0.45 (57%), commit 0.36, layout/text ~0. `HeadlessStepper`
  GPU timestamps (desktop, scale 1): sheet frame-pass `gpu_ms` p50
  0.382 ms at rest-frosted AND wheel-scroll, extra passes 0 both.
  Animated band (Runtime harness, CPU only): playing-slow vs paused-fast
  scroll totals both ~0.10 ms p50 — the shipped velocity gate's CPU
  effect is ≈0; its saving is GPU uploads, unmeasurable headless
  (fixture posts are stills; `Runtime` has no upload stage).
  **Verdicts — no app fix proven for any scenario, none shipped:**
  desktop CPU stages and desktop GPU time are 1–3 ms where the phone
  pays 15–42 ms, so the phone cost is GPU execution/upload at device
  scale with real media (presence-layer re-raster suspect for the sheet
  stands unproven/unrefuted; the previously rejected memo/cache/virtual
  sheet fixes target the ~0.8 ms CPU paint/content walk, which the
  profile confirms cannot be the phone bottleneck — do not re-add).
  Idle/first-frame: the only encode spike is frame 0 (redraw 14.8–109.7 ms
  across runs, encode stage 10–105 ms, text-warm ~19 ms — first-frame
  pipeline/text compiles, upstream #6123 hides builds in Encode);
  first-gesture-after-rest frames show no encode/text-warm spike
  (grid k48 encode 0.34 vs slice p50 0.17; sheet k96 0.10; detail k72
  0.05) — headless proves no app-side rebuild exists to fix and cannot
  reproduce phone DVFS/governor states; the Perfetto capture below is
  still the decider. **Android verdict:** none of the profile hooks fire
  in the embed host at this pin (frame-profile log is headless-only,
  live-window log is window-hosts-only, `on_frame_stage` docs list
  desktop/web/headless only, `platform/embed.rs` delivers no
  `FrameReports`; `build.sh` passes no features so `profile` is off in
  the APK regardless) — phone re-measure stays HUD poll sampler +
  Perfetto per the items below, not frame logs.
- **Idle-ramp Perfetto capture** (decides DVFS vs rest-trim/PaintKeep
  cold vs pipeline builds; upstream #6123 hides builds inside Encode):
  on the phone, `adb shell atrace --async_start -z -b 32768
  --categories gfx,sched,freq,idle,am,wm,power`, idle ≥10 s, then one
  hard first swipe and one sheet scroll, `adb shell atrace
  --async_stop -o /data/misc/perfetto-traces/phoneperf.atrace`, pull
  and open in perfetto.dev (adjust flags to the device's atrace build;
  the categories that matter are gfx/sched/freq/idle/power). What to
  read: GPU/CPU freq and cpuidle residency across the idle→swipe edge,
  whether the spike frames are GPU-busy (DVFS) or CPU encode stalls
  (pipeline/layer builds, cache re-uploads). Also useful:
  `adb shell dumpsys power | grep -i hint` / logcat `PerfHint` lines to
  confirm ADPF sessions opened at 120 Hz.
- Frosted glass: capsule fps during grid fling (σ16 + vibrancy moving
  backdrop); detail chips first-gesture/swipe cost; sheet scroll cost at
  σ20 (ungated during scroll by owner preference — see re-measure
  above); video bar over
  1080p60 portrait vs σ0; legibility over white/black art;
  reduced-transparency OS setting (fill-only look).
- Search stack: Android system back pops (incl. origin-detail reopen for
  image and video posts); text-field first-press blur behaviour.
- Copy/menu/pasteboard: Android image copy paste into another app
  (provider declared), toast size vs pasted size; menu row set on Android
  (no original-file/frame rows expected); animated copy formats (GIF
  original bytes on desktop, honest PNG toast on Android).
- Video/media regression after pin bump: fixture 4K60 landscape
  (baseline p50 17.6/p95 34.0) and capped vertical (16.7/25.3) re-measure;
  animated WebP/APNG playback in grid band + detail; huge-panorama
  (>8192px) decode after fix; retuned zoom ceilings feel on device
  (small image stops ~3x, panorama goes past the old 16x stop,
  double-tap lands on delivered 1:1). Video round 2: stall a streamed
  video (Buffering chip with chrome hidden, frozen seek/digits, no
  snap-back on resume); volume slider drag audibility + persistence;
  touch-dragging the 80 pt slider; **clone-blur ambience on Android**:
  toggle `video ambience` on (default off there), check the glow/beams
  render from the AHB surface and 4K60 frame times vs toggle-off —
  flip the platform default only if the cost fits.
- Grid: real rotation anchor; tile fade-in cost at 120 Hz (toggle off
  comparison), stack-pop restore fade and return-ring visibility (~1 s,
  ring+halo+flash) on busy thumbnails; dynamic zoom pinch feel on
  hi-res vs small images.
- Device measurements 2026-12-11 (build 46fdc45): grid scroll real
  content 15–19 ms, frosted 15–18 ms; detail swipe 10–12 ms; sheet
  scroll ~34 ms plain / 40–42 frosted; idle-ramp spikes 24–30 ms.
  Later build with all toggles off: grid 60–80 Hz HUD (~12.5–16.7 ms —
  in line with the above, not a regression vs it), detail swipe 93 Hz,
  dismiss 75 Hz, details sheet 35 Hz, settings sheet 45 Hz. Sheets at
  ~22–28 ms are the outlier class (also see profile-pass findings).
  Pin 6c7ae55 re-measure (2026-12-11): grid 60 Hz @3col / 73 Hz @2col —
  unchanged vs 58/71 on 2d495d6; upstream scroll/paint fixes (#6267,
  #6270, #6301) do not move steady-state scroll. Appearance/cold-vs-warm
  also measured no effect by owner (decode ruled out). Remaining
  suspect class: per-frame repaint/re-upload of visible tiles while
  scrolling (desktop PaintKeep misses >> hits mid-scroll) + GPU encode
  at device res — Perfetto decides.
- **Grid "regression" verdict (2026-12-11, branch `grid-regression`;
  golden = 46fdc45)**: there is **no post-golden code regression in the
  grid scroll path**. The contemporaneous device record above puts
  golden real-content grid scroll at 15–19 ms; the later-cited
  "118 Hz at 46fdc45" matches the Android HUD's poll-cadence reading
  (`note_poll_frame` samples poll intervals, and poll wakes vsync-paced
  under the animation pump), not a presented-frame rate — current
  owner HUD readings (58 Hz @3col / 71 Hz @2col, ~14–17 ms poll class)
  are in line with golden, consistent with the bullet above. Ancestry
  corrections to earlier suspect lists (all verified ancestors of
  46fdc45, i.e. already in the golden build): animated band
  (ee56643), frosted capsule (00a20df), tilefade + ±1-viewport prefetch
  (8769d84), stack content animation (f1dd298), zoom-decode limits
  decode (6e5a26a/10c0b5f). Post-golden production changes on the grid
  path are only: the band velocity gate (pauses animated uploads
  mid-fling; headless-neutral), the `animate_thumbs`/`prefetch_thumbs`
  toggles (default on = golden behavior), and the frost toggle's σ0
  (Rune's paint guard emits no backdrop record at σ≤0 — verified in
  the pin's `runtime/paint/build/layers.rs` and by identical harness
  paint phases on/off). Everything else post-golden is detail/sheet/
  HUD-video/profile tooling, off the grid scroll path.
  Priced in the ignored `bisect_columns_frost_harness` (desktop
  Runtime, release, phone geometry 508×1130 pt @2.4 — CPU only, NOT
  Adreno): fast scroll 2col/tw280 total p50 0.44–0.47 ms vs 3col/tw160
  0.63–0.68 ms (3col mounts 28 tiles vs 13, so CPU-side 3col is the
  expensive one); resident posts 100 vs 400 identical (0.435 vs
  0.443); frost on/off identical (0.441/0.455 vs 0.438/0.445);
  stripping the grid-content stack transition in scratch changed
  nothing (0.467→0.455, 0.669→0.654) and a settled presence transition
  does not isolate (opacity 1 at rest; flights isolate only while
  animating). Owner device rulings (2026-12-11): page_size 20 vs 100
  no difference; HUD off no subjective difference — both dropped.
  **Columns are pure config**: `core/src/layout.rs` is untouched
  since golden and the defaults are unchanged (tile_width 280,
  row_height 220, waterfall); columns = `ceil(content/(tw+6))`, so at
  508 pt the owner's current tw420 gives 2 cols and 3 cols needs
  tw ≤235 — no derivation/default change to revert. One real
  inefficiency found (pre-golden, not a regression): band tiles decode
  at the *setting* `tile_width × scale`, not the laid-out tile width
  (`GridItems::image_for` uses `spec.tile_width`), so tw420 decodes
  1008 px-wide thumbs for 239 pt (574 px) presented tiles (~3.1× the
  pixels). Unproven on device; owner A/B decides (below), do not
  change on speculation. Owner A/B to close this out, same search,
  fling the same stretch, HUD Hz + feel: (1) tile width 420 →
  200 px (≈3 cols, decode target 480 px), (2) tile width 160 px
  (3 cols, decode 384 px ≈ presented 377 px), (3) back to 420 px.
  If (1)/(2) restore high HUD Hz, the lever is decode-target size
  (then fix `image_for` to decode at `rect.width`); if all three read
  alike, the golden 118 Hz was the poll-cadence artifact above and
  the remaining work is the pre-existing sheet/settings-class GPU
  re-encode suspect (Perfetto capture decides), not a regression.
  Owner A/B closed it (2026-12-11): narrower widths read 58 Hz @3col /
  71 Hz @2col and overlays-off reads 90 Hz at both — decode-target size
  and appearance state are NOT the lever; overlay draw cost is (~half
  the frame), the remainder is the repaint class above.
- **PaintKeep steady-scroll audit (2026-12-11, branch `rect-decode`)**:
  the rect-width decode follow-up was measured and **abandoned** —
  phone-geometry frame stages with decode at presented width vs at
  the settings width are identical within noise (tw420/res100 total
  p50 0.435 → 0.470, paint 0.085 → 0.087; owner device evidence agrees:
  tile appearance/decode state does not move fps cold or warm), so no
  decode change shipped. Steady wheel scroll (headless
  `profile-grid.json` script, `--features profile` JSONL cache counts,
  desktop CPU only): stationary frames keep ~90% of paint
  (hits ~360–390, misses ~30–45), but **every frame where the scroll
  offset changed repaints essentially every node** (hits ~3–6,
  misses ~400–430 of 429 layout nodes, paint ~0.9–1.2 ms vs ~0.25 ms
  stationary — including frames with zero app commit, so this is not
  app invalidation). Sparse-step script (one wheel step per ~9
  presents) shows the same miss-all on the step frame only. Ruled
  out with variants: thumb-arrival churn (warm-cache rerun identical),
  smooth-scroll easing (setting off = identical series), tilefade
  wrapper (off saves only its own ~34 nodes/frame, misses −40–70,
  alternation persists), and key churn (tile revisions bump only on
  rect change; keys stable across scroll). Rune's scroll-shift
  PaintKeep reuse (#5972 at the pin) is built around `virtual_rows`
  scene-origin rebasing; our `VirtualItems` absolute tiles inside a
  generic scroll viewport do not engage it — offset change alters
  every tile pose, and pose is in the paint-keep key. **Upstream
  question**: is there a supported mode at the pin where a scrolling
  viewport keeps tile textures across offset changes for
  `VirtualItems` (or is shift reuse `virtual_rows`-only, making the
  waterfall grid a restructure)? Until upstream answers, per-frame
  full tile-scene repaint on offset change is inherent at this pin
  and scales with mounted tiles × device resolution — the likely
  deep cause of the phone's steady ~14–17 ms scroll class, shared
  with sheet/settings. New pin `6c7ae55` (not this branch's base —
  do not rebase for it): #6270 widens the remount boundary for
  untouched `virtual_items` containers and paces scroll overscan,
  #6356 restores `virtual_rows` pose certification, #6267 reworks
  upload prefix/suffix certification — re-run the profile-grid
  script's paint_hits series after the pin bump; if offset-change
  frames still miss-all, file the upstream question above with
  these counts attached.
- **Phone-geometry profile + transform-translate verdict (2026-12-11,
  branch `phone-geometry-profile`; desktop GPU headless at 508x1130 pt
  @2.4, `--features profile` app collector + Rune frame log — stage
  proportions transferable, absolutes NOT Adreno)**:
  scripts `rune/scripts/profile-phone-{grid,grid-slowwheel,grid-drag,
  settings,sheet}.json`, analyzer `rune/scripts/profile-phone-analyze.py`,
  60-chip sheet via the ignored `phone_sheet_harness` (`HeadlessStepper`,
  GPU timestamps); commands in `rune/scripts/README.md` §6. Grid wheel
  fling (dy -300 x30, slices by script-event frames; commit inclusive of
  view/layout/text, never sum stages): tw420 (2 col, 16 mounted tiles,
  ~222 paint nodes) redraw-span p50 1.92 / p95 2.98 ms — commit 0.63,
  view 0.21, layout 0.04, text 0.00, paint 0.47, apply 0.20, upload 0.21,
  encode 0.13, submit 0.30, present 0.000 (offscreen sink); paint hits/
  misses median **6/219 on every offset-change frame** (stationary
  175/30). tw160 (3 col, 34-38 tiles, ~453 nodes): redraw p50 2.90 —
  commit 1.05, paint 0.87, upload 0.40, encode 0.21, submit 0.34;
  hits/misses **3/454** (stationary 399/65). Slow wheel dy-20 (tw420):
  same miss-all 6/207 even on zero-commit frames (commit p50 0.000,
  paint 0.48 vs 0.14 stationary) — offset change alone repaints all,
  app commit or not. Slow drag (tw420, drag-active slice): redraw 1.63,
  paint 0.46, hits/misses 48/164 (tw160: 2.48, 0.78, 91/347) — partial
  retention on small native-scroll deltas, unlike wheel steps. Settings
  wheel (offset-change frames seq48-66, then bottom-clamped): paint
  p50 0.67 vs 0.19 stationary, hits/misses 170/177 of 347 nodes (the
  static chrome ~170 keeps). Sheet fixture script at phone geometry
  does not scroll (content fits; hits unchanged 92/9 — control only);
  60-chip `HeadlessStepper` sheet: rest total_cpu p50 0.60 ms, GPU
  frame pass 1.63 ms; wheel-scroll (offset 180 pt) total_cpu 0.91,
  GPU 1.80, paint CPU 0.32 (p95 0.92), encode CPU 0.44 of which submit
  pass 0.30, frame-pass CPU 0.12, upload ~0.003; hits/misses 105/69,
  extra passes 0. So at phone geometry on desktop the suspected
  paint/encode CPU split is **neither dominant**: the GPU frame pass
  (1.6-1.8 ms at full 1220x2712 device px) dwarfs every CPU stage;
  whether Adreno's frame pass is the phone's 34-42 ms sheet / 14-17 ms
  grid class stays a Perfetto question (existing capture item).
  **Transform-translate prototype measured and discarded** (scratch,
  uncommitted, patch not kept): `.scroll()` replaced by full-height
  content clipped by the container with offset as pose — variant B
  `El::offset(0,-offset)` (pager/dismiss path) and variant C
  `live_offset` on the wrapper tied to the offset cell (zero-commit
  phone frames, `Tx::live_only` when the band is unchanged). Neither
  engages retention: tw420 wheel frames B 3/222, C 3/222 (current
  6/219), tw160 B 3/454 (current 3/454); paint p50 unchanged (0.44-0.47
  tw420, 0.92 tw160); variant B totals worse (commit every wheel frame:
  tw420 redraw 2.31 vs 1.92, tw160 4.10 vs 2.90; drag B 6/207 vs
  current 48/164). Variant C slow-wheel zero-commit frames still
  miss-all (6/183-207, paint 0.50) — live/pose translation is inside
  the paint-keep key for descendants at this pin, same conclusion as
  the PaintKeep audit above, now for both pose paths. Prototype
  correctness checks that did pass: hit-testing (script tap on the
  presented centre of a scrolled tile opened exactly that post),
  overscan band mounting via the offset cell (mounted tiles and
  instances identical to current: 16 tw420 / 38 tw160, 450/1060
  instances), presented tile rects fractional in both mechanisms.
  **Verdict: no structural refactor recommended.** The remaining
  lever is upstream (scroll-shift PaintKeep for `VirtualItems` /
  `virtual_rows`-style rebasing) — the already-recorded upstream
  question, now with phone-geometry counts attached. Do not re-run
  the pose prototype unless upstream changes the paint-keep key.
- **Perf-bisect audit + owner A/B (2026-12-11, branch `perf-bisect`)**:
  toggles shipped — Settings `animate thumbnails` (`animate_thumbs`) and
  `prefetch thumbnails` (`prefetch_thumbs`), both default ON on desktop
  and Android, beside `fade in thumbnails`/`frosted glass`; the velocity
  gate (3 pt / 150 ms settle) is unchanged and applies either way. Harness
  numbers below are desktop `Runtime` headless, release, p50 ms/frame via
  the ignored `bisect_profile_harness` (`--features profile`, Rune phase
  rows: view/commit/layout/text/paint/apply wall, overlapping — never
  summed). They are CPU ratios on this machine, **NOT Adreno evidence**:
  headless has no GPU upload/encode, so GPU-only work (animated frame
  uploads, blur passes, layer re-encode) appears only as CPU residue.
  Owner device starting point: toggles frost/fade/ambience OFF gave grid
  60–80 Hz, detail swipe 93 Hz, dismiss 75 Hz, details sheet 35 Hz,
  settings sheet 45 Hz — vs pre-animated-band real-content grid 15–19 ms.
  Audit per suspect:
  - (a) Animated band at rest (12× 1×1 gif tiles — understates real
    decode/upload): rest stills total 0.059 (paint 0.051); rest animated
    playing 0.125 (paint 0.115, view/commit 0 — advancing paints the
    retained tree); rest animated-off 0.059 (paint 0.051 — identical to
    stills). Fast scroll: stills 0.649 (view 0.238, commit 0.475, layout
    0.096, paint 0.127) vs animated-gated 0.628 (view 0.237, commit 0.467,
    layout 0.070, paint 0.125) — the gate already accounts for the fling
    case headless-side. Slow playing scroll (1 pt steps, band static):
    paint 0.102. Device question is the GPU upload at rest/slow scroll,
    which headless cannot see — step 1 below.
  - (b) HUD on vs off, same fast scroll (72-bar graph populated): total
    0.640 vs 0.665 p50 (view 0.234/0.247, paint 0.133/0.124); +76 graph
    elements when on. CPU cost is noise headless; any Adreno cost is
    72 tiny fill quads — step 3 below still decides it.
  - (c) Prefetch churn, scripted fling (60 steps × 48 pt, 240 posts,
    viewport 800): on = 104 distinct requested / peak pending 104; off =
    89/89 (+17% requests on, at this tile size). `request_band` CPU
    0.003 ms/step either way — UI-thread cost is nil; the suspect is
    worker decode contention + working-set/LRU pressure during a fling,
    which only the device measures — step 2 below.
  - (d) Details sheet chips (200 tags on post, 60-chip cap mounted, 316
    elements): rest total 0.137 (paint 0.079); wheel scroll 0.731 (view
    0.116, commit 0.343, **layout 0.002**, paint 0.410, apply 0.104;
    sheet offset reached 226 pt). The no-tags control does not scroll
    (content fits the 248 pt sheet; offset stayed 0.0) — it is a rest
    baseline (0.082), not a scroll baseline. Layout per scroll frame is
    ~0: the wrap is solved at commit; per-frame cost is the view rebuild
    (poll wake from the frost gate) + commit + paint walk of the chip
    tree. Same ordering as the unmerged profile-pass findings (debug
    build there: ~13.3 vs ~5.9 ms) — that branch was not merged at audit
    time, so this was measured independently; do not re-litigate the
    rejected `memo()`/`cache()`/virtual-rows variants recorded above.
  - (e) Settings panel: wheel scroll at a 500 pt window (panel actually
    overflows): total 0.199 (paint 0.153; view/commit/layout 0.000) —
    retained scroll needs no rebuild headless. The phone's 45 Hz is
    therefore not CPU view/layout either; same suspect class as the
    plain sheet: GPU re-encode of the scrolled subtree inside a
    presence/isolated layer. Perfetto decides (existing item above).
  Verdict: no suspect explains 60–80 Hz on desktop-CPU evidence — every
  delta above is sub-ms headless except the sheet scroll commit/paint
  walk. The remaining candidates are GPU-side (animated uploads at
  rest/slow scroll, HUD fills, prefetch worker contention, sheet/settings
  re-encode), so the device A/B decides, in this order:
  1. **Baseline, all bisect toggles on** (frost/fade/ambience in your
     known-off state, HUD on for reading): same real-content search,
     note grid fling Hz, slow-scroll/rest Hz with gif/webp tiles in
     view, sheet Hz, settings Hz.
  2. **`animate thumbnails` OFF**: re-measure grid fling (expect ~no
     change — the velocity gate already freezes the band mid-fling) and
     slow-scroll/rest over animated tiles (expect any gain here if
     per-frame uploads were costing).
  3. **`prefetch thumbnails` OFF**: re-measure grid fling Hz; note any
     tile pop-in on fast stops (the known cost of off).
  4. **HUD OFF** (`hud` toggle): capture `adb shell dumpsys gfxinfo
     <pkg> framestats` percentiles for a fling with HUD on (step 3
     state), then toggle HUD off and capture the same percentiles —
     with the HUD off there is no on-screen Hz to read.
  Sheets/settings with frost on/off are already owner-measured (sheet
  plain ~34 ms / frosted 40–42 ms; toggles-off run sheet 35 Hz,
  settings 45 Hz) — if steps 2–4 show nothing, the sheet/settings
  re-encode suspect is next and needs the Perfetto capture above, not
  another toggle.
- **Overlay/rounding isolation experiment (2026-12-11, merged `0380f26`; owner device A/B done 2026-12-11: overlays OFF = 90 Hz at 3 and
  2 columns, ON = 46 Hz @3col / 62 Hz @2col — overlays ≈ half the frame cost, rounding
  minor. Cheap-overlay caching (`El::cache` per tile overlay) experiment running on
  `exp-cheap-overlays`, pending owner A/B)**: two suspected
  per-frame grid draw costs split into Settings toggles, both default ON
  (current behaviour): `tile overlays` (`tile_overlays`) and
  `rounded tiles` (`rounded_tiles`), persisted in core `StoredSettings`.
  Existing ablation found first: `LEAFBOORU_NO_OVERLAYS` (env, once per
  process via `util/env.rs`, any value but `0`/`false`; no intent extra)
  fed a plain `GridState.no_overlays: bool` set once at construction,
  passed by value into `GridItems` and `tile_el`, which skipped the
  whole `overlay()` subtree when set. It is now an `Rc<Cell<bool>>`
  shared with the virtual builder, effective value =
  env ablation OR `tile_overlays` off; toggling bumps the grid version
  so mounted tiles rebuild. Per tile the overlay is: top-left info chip
  (`controls::chip`, radius/clip 6, 10pt/500 text: file size ·
  `human_resolution` · extension, e.g. `12.1 KB · 360p · PNG`),
  top-right duration chip (video/animated only, `▶`/`GIF` + `m:ss`),
  bottom-left tag-badge pill (up to 3 badges joined ` · `, radius/
  border/clip 6). Fixture tiles stage 2 texts/tile (~41 glyphs) + 2
  rounded chip fills; with overlays on the phone harness mounts 488
  instances vs 53 off (13 tile cards). Tile rounding: `TILE_RADIUS = 10`
  in `view/grid/tile.rs` applied as card `radius` + `clip_rounded`
  (the clip is what rounds the image), repeated on the loading
  fallback, the selected/return rings and the hover ring; no radius
  setting existed before (only tile-width/row-height sliders). Off =
  radius 0 everywhere and the card `clip_rounded` omitted entirely
  (not a 0-radius clip record); the `LEAFBOORU_TILE_CLIP` env re-apply
  is gated the same way. Windfoil interplay: overlay text is part of
  what scroll-glides as outline glyphs — the outline-gliding toggle is
  the parallel `exp-outline-cache` experiment's scope, so a device win
  for overlays-off is confounded with outline-glide cost by design
  (both vanish together); this branch does not touch outline/cache.
  Desktop measurements (`phone_overlay_rounding_harness`, ignored,
  `--features profile`, `HeadlessStepper` at phone geometry
  508x1130 @2.4, tile_width 280 = 2 columns, 240 fixture posts with
  badges/pills, 160 ready, scripted wheel −160pt × 24; desktop GPU,
  absolutes indicative only): wheel-scroll GPU frame-pass p50 was flat
  across variants in both repeat runs (baseline 0.591/0.591 ms,
  overlays-off 0.567/0.566, radius0 0.614/0.611, both-off 0.589/0.591;
  a first-run baseline of 0.996 was a first-stepper-in-process outlier
  and is discarded) — the offscreen sink does not discriminate these
  two suspects on GPU time. CPU stages do: wheel total_cpu p50
  baseline 2.28/1.38 ms → overlays-off 1.33/0.87, radius0 1.85/1.32,
  both-off 1.30/0.71; paint p50 0.64/0.46 → 0.25/0.17, 0.55/0.44,
  0.24/0.13; paint misses median 185 → 53 (overlays-off) / 158
  (radius0) / 31 (both); extra passes 1 → 0 whenever overlays are off.
  Reading: on desktop CPU, overlays are the larger paint cost and
  rounding a minor one; whether either is *the* Adreno cost (grid
  58–73 Hz) is exactly what the device decides. Owner A/B (same
  search, same tile-width stretch, grid fling Hz each time; sheet/
  settings Hz as unaffected sanity): (1) both on, baseline fling;
  (2) `tile overlays` OFF, fling; (3) overlays back ON + `rounded
  tiles` OFF, fling; (4) both OFF, fling. Interpretation: step 2
  restoring ~118 Hz confirms per-tile overlay draw cost → permanent
  direction is cheaper overlay rendering (cached text raster, fewer
  glyphs, drop/merge chips); step 3 restoring it confirms the rounded
  clip/SDF cost → square tiles or a cheaper clip; neither moving
  means the cost is elsewhere (repaint/encode class) and the toggles
  stay as diagnostics. Tests: `tests::tile_overlays_and_rounded_tiles_toggle_rendering_and_persist`,
  `tests::tile_opens_with_overlays_off_and_square_corners`, core
  `config::tests::tile_overlays_and_rounded_tiles_round_trip_and_default_on`.
- Shell: immersive system bars in detail, IME/search focus, bottom_ui.

- **Handover state (2026-12-16, pre-compaction snapshot)**:
  - **Pins/branches:** main at `3d9c988` (pin `146d838c4`, gh-watch v4,
    `2852657` venv path). Unmerged pushed branch `pin-latest` at `d1f0eba`
    (pin `43bdb657d` + opaque-sheet **Settings toggle**, default off +
    env override; 443 app + 79 core tests pass). Gate: owner tries
    `~/runebooru-opaque-sheet.apk` (toggle build, SHA-256 `8fdda608…55efb0`,
    same signing cert as installed builds) — flip Settings → opaque sheet
    and compare sheet scroll (frost off cleanest); then merge `pin-latest`
    (expect a comment-only conflict in `rune/Cargo.toml` pin notes) or
    split pin-only. APKs in home dir are scratch, not releases.
    `~/runebooru-pin-latest.apk` is the env-gated variant — superseded.
  - **Phone state uncertain:** last adb-installed build was the `208e42b8f`
    stack (HUD fix + hooks); owner self-installs via SFTP since. Verify by
    Settings → opaque sheet presence (= toggle build) before trusting
    device A/Bs. Perf venv: `~/.local/share/runebooru-perf-venv`.
  - **HUD fixed (merged `fc9a589`):** Android was dual-writer (encoded
    CPU samples vs poll intervals in one deque → 3 ms/380 Hz hopping).
    Now single-writer commit intervals from `on_frame_encoded` `at()`
    stamps (Drawn only), host `refresh_hz` (label always 120 — judge by
    ms), poll sampler deleted. Known limits: commit ≠ presented
    intervals (no Android scanout clock at 208e; `on_frame_presented`
    dropped upstream), Present stage absent under PresentWorker offload.
  - **Sheet verdict (upstream-closed):** translucent sheet cannot
    ScrollBlit (compositing semantics) — https://github.com/anomalyco/rune/issues/7056
    closed NOT_PLANNED with that analysis; opaque panel+chips is the
    supported fast path (our toggle). Frost tax after #6840: sheet
    submits 18.3 ms frost-on vs ~13.3 ms frost-off (was 23.3 vs 12.1);
    https://github.com/anomalyco/rune/issues/6831 closed by
    https://github.com/anomalyco/rune/pull/6840, residual Part-draw
    blur cost commented there. Rects-only diagnostic: text = ~15% of
    sheet cost; dup-chips: offscreen instances free. Do not re-litigate
    windowing/baking/caching for the sheet.
  - **Ramp verdict:** cold-clock multiplier on steady cost + first-use
    uploads; at-budget surfaces show ~none. https://github.com/anomalyco/rune/issues/4988
    closed on that model. https://github.com/anomalyco/rune/issues/6633 and
    https://github.com/anomalyco/rune/issues/6409 closed (ScrollBlit/PaintKeep
    landed: #6615/#6637/#6638/#6681/#6701/#6702/#6772). https://github.com/anomalyco/rune/issues/6176
    closed (#6786 delivery). Desktop corners: https://github.com/anomalyco/rune/pull/2360
    closed superseded by merged https://github.com/anomalyco/rune/pull/7948
    (single-surface Wayland CSD) — retiring our transparent-corners
    workaround needs a pin bump past it + desktop verification; do it
    only as its own change.
  - **Next moves:** (1) owner opaque verdict → merge/split `pin-latest`;
    (2) harness subset on the merged pin (`--frost on/off`, sheet + grid);
    (3) later bump past `5a99e1977` dev tip (517 commits past `43bdb657d`
    at last fetch) only on a trigger (sheet/scroll fix, ~5-day drift) with
    the harness subset as gate; (4) kache cache was emptied 2026-12-15 —
    cold builds until rewarm, do not re-empty routinely.

## Autonomous verification gaps (harness cannot prove; desktop eyeball)

Real clipboard paste into other apps, OS cursor hide/show, visual feel of
animations (sheet slide, tile fade, stack slide, return ring, frosted
blur visibility/legibility), copy-menu anchoring/look, digit-column
alignment. Desktop-first by design (Testing split); phone only where the
backlog above says so.
