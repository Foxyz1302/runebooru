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
