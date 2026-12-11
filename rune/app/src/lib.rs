//! Rune shell for runebooru: core-linked model, search, virtualized waterfall/justified grid,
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
#[cfg(feature = "profile")]
mod profile;
mod state;
pub mod view;

pub mod detail;
pub mod grid;
pub mod model;
pub mod util;

#[cfg(test)]
pub(crate) mod tests;

/// Manual perf-bisect harness (ignored tests, `profile` feature only).
/// See `profile_harness` for the run command and the not-Adreno caveat.
#[cfg(all(test, feature = "profile"))]
mod profile_harness;

/// Version, git commit and build time baked by `build.rs`.
pub const fn build_stamp() -> &'static str {
    env!("LEAFBOORU_BUILD_STAMP")
}

pub use app::{app, spec};
pub use state::Shell;
pub use view::view;

pub fn run_desktop() {
    // Install the startup hooks (profile sandbox, fixtures, open-at-spot)
    // before Rune builds the shell, so model construction already sees the
    // sandbox. A malformed hook aborts the launch instead of falling back
    // to the live profile. `--version` returns in `main` before this.
    if let Err(error) = util::cli::install_from_env() {
        eprintln!("runebooru: {error}");
        std::process::exit(2);
    }
    app().run();
}

pub fn start() {
    app().run();
}

rune::android_main!(start);
