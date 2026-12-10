//! Rune shell for leafbooru: core-linked model, search, virtualized waterfall/justified grid,
//! detail pager/zoom/media/video, settings and HUD.
//!
//! Modules: `app` (Rune wiring), `state` (Shell + grid/detail/settings/tasks/hud), `view` (El
//! trees), `grid` (layout/tile/drag/thumbs), `detail` (pager/zoom/media/video), `util`
//! (format/env). `state/detail` and `model` are split further by concern.
//!
//! Status: rework stages 0–7 implemented. Parity gate: `docs/RUNE-PORT-PLAN.md`; plan:
//! `docs/RUNE-REWORK-PLAN.md`.

#![forbid(unsafe_code)]

mod app;
mod state;
pub mod view;

pub mod detail;
pub mod grid;
pub mod model;
pub mod util;

#[cfg(test)]
pub(crate) mod tests;

/// Version, git commit and build time baked by `build.rs`.
pub const fn build_stamp() -> &'static str {
    env!("LEAFBOORU_BUILD_STAMP")
}

pub use app::{app, spec};
pub use state::Shell;
pub use view::view;

pub fn run_desktop() {
    app().run();
}

pub fn start() {
    app().run();
}

rune::android_main!(start);
