# Rune headless scripts

Deterministic, fixture-only scripts for the Rune shell. They never touch a network source and
expect the default 240-post fixture at `1280x800` with scale `1`. Run from the repository root:

```sh
export PATH="$HOME/.cargo/bin:$PATH"
export CARGO_TARGET_DIR=/home/foxyz/opencode-probe-target/rune
rm -rf /tmp/opencode/rune-cfg /tmp/opencode/rune-cache
export XDG_CONFIG_HOME=/tmp/opencode/rune-cfg XDG_CACHE_HOME=/tmp/opencode/rune-cache
```

The settings script toggles the HUD on and persists it in that config dir; delete the dirs before a
baseline run if you need the default HUD-off tree.

`--realtime` is required for `App::on_ready` in headless runs (the restored search starts there).

## 1. 240-post scroll gate

```sh
cargo run --manifest-path rune/Cargo.toml -p rune-leafbooru -- \
  --script rune/scripts/grid-240.json \
  --tree /tmp/opencode/final-grid-240.json \
  --size 1280x800 --scale 1 --realtime --at mark:grid-240-end
```

Proves the fixture auto-pages through all 12 pages while the wheel scrolls: the end tree has
`setSize` 240, footer `End of results · 240 posts`, unique mounted tile keys and no empty
viewport. Sampling `--tree-at` after each wheel and unioning the tile ids covers all 240 keys.

## 2. Settings modal

```sh
cargo run --manifest-path rune/Cargo.toml -p rune-leafbooru -- \
  --script rune/scripts/settings.json --snap /tmp/opencode/settings-open.png \
  --tree /tmp/opencode/settings-open.json --size 1280x800 --scale 1 --realtime --at 0.7

cargo run --manifest-path rune/Cargo.toml -p rune-leafbooru -- \
  --script rune/scripts/settings.json --snap /tmp/opencode/settings-closed.png \
  --tree /tmp/opencode/settings-closed.json --size 1280x800 --scale 1 --realtime \
  --at mark:settings-done
```

Proves the modal dialog traps focus and prunes the grid, sliders expose their ranges and steps,
the HUD toggle turns the HUD on, and closing returns focus to the settings trigger.

## 3. Detail pager, zoom and facts sheet

```sh
cargo run --manifest-path rune/Cargo.toml -p rune-leafbooru -- \
  --script rune/scripts/detail.json --snap /tmp/opencode/final-detail.png \
  --tree /tmp/opencode/final-detail.json --tree-at 1.6,2.7 \
  --size 1280x800 --scale 1 --realtime --at mark:detail-done
```

Proves opening a tile, a left drag paging to the next post (counter `2 / 20`), a pinch magnifying
the media bounds (800 -> 1440 points at 1.8x), and the facts/tags sheet showing score, dimensions,
file facts, rating, uploader, created date and tags.

## 4. Paused video

```sh
cargo run --manifest-path rune/Cargo.toml -p rune-leafbooru -- \
  --script rune/scripts/video-paused.json --snap /tmp/opencode/final-video-paused.png \
  --tree /tmp/opencode/final-video-paused.json \
  --size 1280x800 --scale 1 --realtime --at mark:video-paused
```

Requires libmpv and the fixture clip. Proves the video tile opens post 11, renders a frame, pauses,
and stays at the same position for ~5 s (the sampled trees show an unchanged seek value and the
run spends most frames at rest).

## 5. Frame-profile measurement (opt-in `profile` feature)

Off by default (never in `android/build.sh` or release defaults). The
`profile` feature enables Rune's `frame-profile`: `RUNE_FRAME_LOG=<file>`
writes one JSONL row per headless frame (view/commit/layout/text/paint/apply
wall+CPU phase columns are in the closing summary; rows carry per-phase CPU,
`update_ms`, `encode_ms`, commits and the script-event count — the summary
drops frame 0, read raw rows for first-frame questions) and
`RUNE_COMMIT_BUDGET_MS=1` prints commit splits over budget. The app's own
collector (same feature, `LEAFBOORU_PROFILE_JSONL=<file>`) adds the parts
Rune's headless rows lack: per-stage wall spans (runtime/view/commit/layout/
text/glyph_atlas/paint/apply/upload/encode/submit/present — 17 stages) and
memo/paint cache counts per frame, aligned 1:1 with Rune rows by frame index
(`seq` here == `k` there).

```sh
export LEAFBOORU_PROFILE_DIR=/tmp/opencode/profile-sandbox
export RUNE_FRAME_LOG=/tmp/opencode/profile-out/grid-rune.jsonl
export LEAFBOORU_PROFILE_JSONL=/tmp/opencode/profile-out/profile-app.jsonl
export RUNE_COMMIT_BUDGET_MS=1
cargo run --release --manifest-path rune/Cargo.toml -p rune-leafbooru \
  --features profile -- \
  --script rune/scripts/profile-grid.json \
  --size 1280x800 --scale 1 --realtime --at mark:profile-grid-end
```

Scenarios: `profile-grid.json` (dense wheel steps = continuous grid scroll),
`profile-detail.json` (three pager drags), `profile-sheet.json` (open detail
+ tags sheet, dense small wheels inside the sheet — run at `--size 1280x400`
so the sheet content genuinely overflows; plain vs frosted via
`"frosted_glass": false` in `<profile-dir>/config/leafbooru/config.json`).
CPU-stage harnesses for what headless scripts cannot stage (fixture posts
are stills; the sheet mounts at most 60 chips): `cargo test --release
--features profile profile_ -- --ignored --nocapture` runs the sheet
many-tag phase harness, the animated-band gate harness, and the
`HeadlessStepper` GPU-timestamp sheet harness. All numbers are desktop
GPU/CPU — never Adreno evidence. On Android the embed host delivers none of
these hooks at the current pin, so the phone still needs the HUD poll
sampler + Perfetto (see `AGENTS.md` phone backlog).

## 6. Phone-geometry profile (508x1130 @2.4, desktop GPU)

Same collectors at the owner's phone geometry (508x1130 pt, scale 2.4).
Tile width comes from the sandbox config's `waterfall_tile_width`
(420 = 2 cols, 160 = 3 cols at 508 pt); the drag script additionally
needs `"drag_scroll": true` there. Scenarios: `profile-phone-grid.json`
(wheel fling, dy -300 x30), `profile-phone-grid-slowwheel.json` (dy -20
x30), `profile-phone-grid-drag.json` (slow mouse drag, needs drag_scroll),
`profile-phone-settings.json` (settings panel wheel; launch with
`--settings`), `profile-phone-sheet.json` (fixture-tags sheet — at phone
geometry the fixture sheet content fits, so this is a no-scroll control;
the 60-chip staging is `phone_sheet_harness` below).

```sh
export LEAFBOORU_PROFILE_DIR=/tmp/opencode/phoneprof-sandbox
mkdir -p $LEAFBOORU_PROFILE_DIR/config/leafbooru
# write config.json with waterfall_tile_width 420 (or 160) [+ drag_scroll:true
# for the drag script]; source "fixture", defaults otherwise.
export RUNE_FRAME_LOG=/tmp/opencode/phoneprof-out/tw420-wheel-rune.jsonl
export LEAFBOORU_PROFILE_JSONL=/tmp/opencode/phoneprof-out/tw420-wheel-app.jsonl
cargo run --release --manifest-path rune/Cargo.toml -p rune-leafbooru \
  --features profile -- \
  --script rune/scripts/profile-phone-grid.json \
  --tree /tmp/opencode/phoneprof-out/tw420-wheel-tree.json \
  --size 508x1130 --scale 2.4 --realtime --at mark:profile-phone-grid-end
python3 rune/scripts/profile-phone-analyze.py tw420-wheel \
  $LEAFBOORU_PROFILE_JSONL $RUNE_FRAME_LOG wheel
# 60-chip sheet at phone geometry (HeadlessStepper GPU timestamps):
cargo test --manifest-path rune/Cargo.toml --release -p rune-leafbooru \
  --features profile phone_sheet_harness -- --ignored --nocapture
```

The analyzer slices by the 60 fps virtual timeline (seq == k): wheel-event
frames (Rune rows with script events, first cluster only), the fling
window, and stationary pre+tail; frames 0-9 (first-frame compiles) are
excluded. Stage spans can overlap (commit is inclusive of view/layout/
text; never sum them). `present` reads 0.000 on the offscreen sink.
Desktop-GPU numbers at phone geometry: stage proportions transfer,
absolutes are not Adreno evidence (see the `AGENTS.md` phone backlog
entry for the measured table and the transform-translate verdict).
