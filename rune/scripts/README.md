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
