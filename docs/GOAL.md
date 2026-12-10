# Goal — a faster leafbooru

This file is the anchor. Read it before the stack docs.

## The goal

Port **leafbooru** off Flutter to a stack that delivers better performance. The port is the vehicle; performance is the success criterion. Do not pick a stack first and then look for a reason.

## What "better" means

Measured against the current Flutter leafbooru on the same machine/content where possible:

- startup and time to first usable grid;
- scroll frame pacing and jank at the display refresh rate;
- video start/seek latency, dropped frames, decode path;
- CPU/GPU usage, power draw, heat, battery;
- memory;
- no crashes over open/close/seek/scroll loops.

"119 fps" alone is not success. A smooth grid with low heat and no jank matters more than a peak number.

## Fixed

- **App:** leafbooru — the real product and its core flows, not a generic demo.
- **First proof:** a desktop vertical slice — search, virtualized waterfall thumbnail grid, detail view, one mpv video, settings/source.
- **Platform order:** desktop Linux first, then Windows; Android is phase two.
- **Content:** default to synthetic fixtures. The user explicitly permits real Sankaku testing with `rating:s` (safe) only. Never open, describe or screenshot adult media; do not log credentials.
- **The port is a test:** if no candidate clearly beats the Flutter baseline on the metrics that matter, stop and reassess.

## Decided

- **Stack:** `gpui-kit 0.11` + `gpui-fast 0.1.19` + `wgpu 30.0.1` is the current implementation (`docs/STACK.md`). Rune and Shirei are under evaluation; no switch without a measured spike.
- **One codebase:** `core/` + `app/` are shared by desktop and Android; the mobile platform is `vendor/gpui-mobile`.
- **Android is active**, not phase two: the host and APK exist; device measurement is pending.
- **Media:** `mpv-engine` + wgpu on desktop (software upload); Android video is a plan (`docs/25-VIDEO-ZERO-COPY.md`).

## Open

- **Measurements:** the rebuilt shell has no recorded desktop/device numbers yet.
- **Windows:** builds, but not verified on hardware.
- **Alternatives:** the Rune/Shirei spike decision.

## Method

1. The current stack has the slice; measure it on the real display and the phone.
2. For an alternative (Rune/Shirei), build the same slice and measure it the same way.
3. Compare against the Flutter leafbooru on the same machine/content.
4. Switch only on numbers, not on a feature list. Report the ranking and the numbers.

## Non-goals

- A Starsync rewrite. Starsync remains Flutter and is out of scope.
- Full leafbooru feature parity before the performance proof.
- Android-first.
- A throwaway benchmark that does not exercise the real UI/media path.
