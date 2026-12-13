//! Root view: page router, safe areas and window chrome.

pub(crate) mod controls;
pub(crate) mod detail;
pub(crate) mod grid;
pub(crate) mod settings;
pub(crate) mod top_bar;

use rune::tok::{self, type_};
use rune::{Cx, El, col, el, row, text};

use crate::state::{AuthPhase, Page, Shell, hud};
use crate::util::env;
use crate::util::format::format_bytes;

use controls::{action_chip, caption_backdrop};
use detail::detail_view;
use grid::grid_view;
use settings::settings_panel;
use top_bar::top_bar;

/// Fill for the inner page roots, painted inside their rounded clip. On
/// Android the window is full-screen and has no client-side corners, so the
/// opaque clear colour provides the background instead of this quad.
pub(super) fn root_fill(bg: rune::Color) -> rune::Color {
    if cfg!(target_os = "android") { bg.alpha(0.0) } else { bg }
}

/// Fill for the outermost `app-root`: never paints. On Android Rune derives
/// the opaque clear colour from its RGB (alpha ignored); on desktop the
/// transparent clear colour leaves the corners showing the desktop, and
/// the inner roots paint the background inside the clip.
fn app_root_fill(bg: rune::Color) -> rune::Color {
    bg.alpha(0.0)
}

/// Whether this window's renderer paints frosted glass degraded (fill
/// only): the CPU painter paints root `backdrop_blur` records without
/// their GPU modifier, so every frosted surface shows its translucent
/// fill alone. `Cx::renderer_kind`/`render_tier` are Rune's supported
/// detection hooks, and a settled tier/kind change invalidates the view,
/// so checking in `view` runs exactly on the transition frame.
fn frost_degraded_on_cpu(kind: rune::RendererKind, tier: Option<rune::RenderTier>) -> bool {
    kind.is_cpu() || tier.is_some_and(rune::RenderTier::is_cpu)
}

static CPU_FROST_LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn note_cpu_frost_degradation(cx: &Cx<Shell>) {
    if frost_degraded_on_cpu(cx.renderer_kind(), cx.render_tier())
        && !CPU_FROST_LOGGED.swap(true, std::sync::atomic::Ordering::Relaxed)
    {
        eprintln!(
            "leafbooru: frosted glass degraded to fill-only: window settled on the CPU renderer (tier {:?}); backdrop blur needs the GPU",
            cx.render_tier()
        );
    }
}

const WINDOW_CORNER_RADIUS: f32 = 12.0;

/// Apply the desktop window corners to a page root. Radii are
/// `[top_left, top_right, bottom_right, bottom_left]`: maximized or
/// fullscreen squares every corner, and a tiled corner squares when
/// either adjacent edge is tiled (`cx.tiled_edges()`, reported on Linux
/// Wayland/X11; `None` elsewhere and headless keeps the radius).
/// Android has no client-side corners and gets none. Rune's retained
/// layer morphs radii over a few frames after a state change; settled
/// values are exact, so don't fight the morph.
pub(crate) fn window_corners(el: El, cx: &Cx<Shell>) -> El {
    if cfg!(target_os = "android") {
        return el;
    }
    let radii = if cx.is_maximized() || cx.is_full_screen() {
        [0.0; 4]
    } else {
        match cx.tiled_edges() {
            Some(tiled) => [
                if tiled.top || tiled.left {
                    0.0
                } else {
                    WINDOW_CORNER_RADIUS
                },
                if tiled.top || tiled.right {
                    0.0
                } else {
                    WINDOW_CORNER_RADIUS
                },
                if tiled.bottom || tiled.right {
                    0.0
                } else {
                    WINDOW_CORNER_RADIUS
                },
                if tiled.bottom || tiled.left {
                    0.0
                } else {
                    WINDOW_CORNER_RADIUS
                },
            ],
            None => [WINDOW_CORNER_RADIUS; 4],
        }
    };
    if radii == [0.0; 4] {
        el
    } else if radii == [WINDOW_CORNER_RADIUS; 4] {
        el.radius(WINDOW_CORNER_RADIUS)
            .clip_rounded(WINDOW_CORNER_RADIUS)
    } else {
        el.corners(radii).clip_corners(radii)
    }
}

/// Overlay width in video mode: the two video lines (codec/hwdec/sizes,
/// then the presented/source fps pair with drops/pushes) need more room
/// than the one-line stats they replaced, which truncated at phone
/// width. The box grows past the grid-mode 320 pt up to 366 pt, but
/// never past the window minus the safe insets and the 12 pt leading
/// offset + margin, so at 390 pt it lands at 366 pt with its right edge
/// inside the window. Widening the box beats dropping HUD fields.
pub(crate) fn hud_video_width(window_width: f32, safe: [f32; 4]) -> f32 {
    let [_, right, _, left] = safe;
    let avail = (window_width - left - right - 24.0).max(160.0);
    avail.min(366.0)
}

/// Debug HUD overlay (graph + frame/thumb/video lines), shown on both pages
/// while `settings.perf_hud` is on. Frame samples come from
/// `on_frame_encoded` on both platforms (CPU cost on desktop, Drawn-commit
/// intervals on Android).
pub(crate) fn hud_overlay(
    shell: &Shell,
    theme: &tok::Theme,
    safe: [f32; 4],
    top_pad: f32,
    window_width: f32,
) -> Option<El> {
    let perf_hud = shell.model().is_some_and(|model| {
        model
            .settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .perf_hud
    });
    if !perf_hud {
        return None;
    }
    let [top, _, _, left] = safe;
    let video_stats = shell
        .current_video_id()
        .filter(|_| !shell.detail.video_stats.is_empty())
        .map(|_| &shell.detail.video_stats);
    let stats = &shell.ui.frame_stats;
    let mut overlay = col()
        .key("hud-overlay")
        .absolute(left + 12.0, top + top_pad)
        .w(if video_stats.is_some() {
            hud_video_width(window_width, safe)
        } else {
            320.0
        })
        .padding(8.0)
        .gap(4.0)
        .radius(10.0)
        .fill(theme.card.alpha(0.92))
        .child(
            text(stats.line())
                .font(type_::MONO_CAPTION)
                .color(theme.text)
                .truncate(),
        );
    let skip = stats.samples.len().saturating_sub(72);
    let mut graph = row().h(26.0).gap(1.0).items_end().a11y_hidden();
    for v in stats.samples.iter().skip(skip) {
        let h = (v / 33.0 * 26.0).clamp(1.0, 26.0) as f32;
        graph = graph.child(
            el().w(3.0)
                .h(h)
                .fill(if *v <= 17.0 {
                    tok::accent(0, true)
                } else {
                    tok::accent(2, true)
                }),
        );
    }
    overlay = overlay.child(graph);
    if let Some(video) = video_stats {
        // Two short lines sized to the wider video-mode box (see
        // `hud_video_width`): stream/engine facts, then the
        // presented/source fps pair and mpv's per-session drop counters.
        // The format budget keeps both inside the box at 390 pt, so the
        // truncate guard never engages there.
        overlay = overlay
            .child(
                text(video.line1.clone())
                    .key("hud-video-1")
                    .font(type_::MONO_CAPTION)
                    .color(theme.text_secondary)
                    .truncate(),
            )
            .child(
                text(video.line2.clone())
                    .key("hud-video-2")
                    .font(type_::MONO_CAPTION)
                    .color(theme.text_secondary)
                    .truncate(),
            );
    } else {
        let thumbs = shell.model().map(|model| model.thumb_stats());
        let second = match thumbs {
            Some(stats) => format!(
                "thumbs {} ready · {} pending · {} · {:.0} ms",
                stats.completed,
                stats.pending,
                format_bytes(stats.bytes),
                stats.avg_ms
            ),
            None => String::new(),
        };
        if !second.is_empty() {
            overlay = overlay.child(
                text(second)
                    .font(type_::MONO_CAPTION)
                    .color(theme.text_secondary)
                    .truncate(),
            );
        }
    }
    Some(overlay)
}

pub fn view(shell: &Shell, cx: &mut Cx<Shell>) -> El {
    let view_start = std::time::Instant::now();
    let theme = tok::theme(true);
    let reduced_motion = env::reduce_motion_override().unwrap_or_else(|| cx.is_reduced_motion());
    shell.ui.reduced_motion.set(reduced_motion);
    cx.reduced_motion(reduced_motion);
    let insets = cx.chrome_insets();
    shell.ui.chrome_leading.set(insets.leading);
    shell.ui.chrome_trailing.set(insets.trailing);
    shell.ui.chrome_height.set(insets.height);
    // Rune's default caption glyph polarity follows the OS colour scheme,
    // but this app's theme is always dark: pin the glyphs to theme.text so
    // they match the backdrop pill regardless of the host's mode.
    if !cfg!(target_os = "android") {
        cx.caption_color(theme.text);
    }
    note_cpu_frost_degradation(cx);
    shell.ui.scale.set(cx.env().scale);
    shell.ui.safe_top.set(cx.safe_area()[0]);
    shell.ui.safe_bottom.set(cx.safe_area()[2]);
    let perf_hud = shell.model().is_some_and(|model| {
        model
            .settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .perf_hud
    });
    hud::set_enabled(perf_hud);
    // One stable app-root with a single page child: presence transitions
    // crossfade the outgoing/incoming pages for ~150 ms, then only one
    // tree paints. (Keeping the grid mounted under detail forever cost a
    // full extra tree paint on every transition and video frame.)
    let detail_open = shell.page == Page::Detail;
    if detail_open {
        let detail = detail_view(shell, cx, &theme);
        if env::frame_log() {
            eprintln!(
                "view {:.3} ms detail",
                view_start.elapsed().as_secs_f64() * 1000.0
            );
        }
        return el()
            .key("app-root")
            .w_full()
            .h_full()
            .fill(app_root_fill(theme.bg))
            .child(detail);
    }
    let [top, right, bottom, left] = cx.safe_area();
    let keyboard = cx.keyboard_inset();
    let bottom = bottom.max(keyboard);
    // The grid draws under both system bars. The top inset moves into the tile
    // layout (`spec.top_inset`, synced in `on_layout`); only the keyboard lifts
    // the bottom.
    let (root_top, root_bottom) = if cfg!(target_os = "android") {
        (0.0, keyboard)
    } else {
        (top, bottom)
    };
    let window_width = cx.window_size().0;
    let body = if let Err(error) = &shell.model {
        col()
            .key("model-error")
            .grow(1.0)
            .w_full()
            .center()
            .child(text("model error").font(type_::TITLE).color(theme.text))
            .child(
                text(error.clone())
                    .font(type_::BODY)
                    .color(theme.text_secondary),
            )
    } else {
        let mut body = col().key("body").grow(1.0).w_full().min_h(0.0);
        if shell.grid.tiles.borrow().is_empty() && !shell.grid.searching {
            match &shell.settings.auth_phase {
                AuthPhase::Restoring | AuthPhase::SigningIn => {
                    body = body.child(
                        row()
                            .key("auth-wait")
                            .w_full()
                            .mt(top)
                            .h(34.0)
                            .px(16.0)
                            .items_center()
                            .fill(theme.card)
                            .child(
                                text(if matches!(&shell.settings.auth_phase, AuthPhase::Restoring) {
                                    "signing in with the saved login…"
                                } else {
                                    "signing in…"
                                })
                                .font(type_::LABEL)
                                .color(theme.text_secondary),
                            ),
                    );
                }
                AuthPhase::Failed { reason } => {
                    body = body.child(
                        row()
                            .key("auth-banner")
                            .w_full()
                            .mt(top)
                            .min_h(40.0)
                            .px(16.0)
                            .py(6.0)
                            .gap(12.0)
                            .items_center()
                            .justify_between()
                            .fill(theme.card)
                            .child(
                                text(format!("sign-in failed · {reason}"))
                                    .font(type_::LABEL)
                                    .color(theme.text)
                                    .grow(1.0)
                                    .min_w(0.0)
                                    .truncate(),
                            )
                            .child(
                                row()
                                    .gap(6.0)
                                    .child(action_chip(
                                        "auth-retry",
                                        "retry",
                                        false,
                                        &theme,
                                        |s: &mut Shell| s.retry_auth(),
                                    ))
                                    .child(action_chip(
                                        "auth-browse",
                                        "browse signed out",
                                        false,
                                        &theme,
                                        |s: &mut Shell| s.browse_signed_out(),
                                    )),
                            ),
                    );
                }
                AuthPhase::SignedOut | AuthPhase::SignedIn { .. } => {}
            }
        }
        if let Some(error) = &shell.grid.error {
            body = body.child(
                row()
                    .key("error-banner")
                    .w_full()
                    .mt(top)
                    .h(34.0)
                    .px(16.0)
                    .gap(12.0)
                    .items_center()
                    .justify_between()
                    .fill(theme.card)
                    .child(text(error.clone()).font(type_::LABEL).color(theme.text))
                    .child(
                        el().key("retry")
                            .role("button")
                            .label("Retry search")
                            .focusable(true)
                            .h(26.0)
                            .px(10.0)
                            .center()
                            .radius(7.0)
                            .fill(theme.control_track)
                            .on_press(|s: &mut Shell| {
                                let query = s.grid.last_query.clone();
                                s.start_search(query);
                            })
                            .child(text("retry").font(type_::LABEL).color(theme.text)),
                    ),
            );
        }
        body = body.child(grid_view(shell, &theme));
        body
    };
    let mut root = col()
        .key("root")
        // Exit fade only matters: on open the grid crossfades out under the
        // entering detail (now cheap with layer reuse, #5594) instead of
        // vanishing instantly to black clear color.
        .transition(rune::Transition::opacity())
        .w_full()
        .h_full()
        .pt(root_top)
        .pr(right)
        .pb(root_bottom)
        .pl(left)
        .fill(root_fill(theme.bg));
    root = window_corners(root, cx);
    root = root.child(body);
    if let Some(backdrop) = caption_backdrop(
        &theme,
        [top, right, bottom, left],
        insets.leading,
        insets.trailing,
        insets.height,
    ) {
        root = root.child(backdrop);
    }
    root = root.child(top_bar(
        shell,
        &theme,
        window_width,
        [top, right, bottom, left],
        cx.chrome_insets().trailing,
    ));
    if let Some(hud) = hud_overlay(shell, &theme, [top, right, bottom, left], 84.0, window_width) {
        root = root.child(hud);
    }
    if let Some(panel) = settings_panel(shell, &theme, [top, right, bottom, left]) {
        root = root.child(panel);
    }
    // Text toasts (copy link feedback) paint last on the grid too. The row
    // is relative to the root's padding box: full padding width, lifted
    // clear of the bottom edge (and of the docked capsule under
    // `bottom_ui`).
    let win_h = cx.window_size().1;
    let pad_w = (window_width - left - right).max(1.0);
    let pad_h = (win_h - root_top - root_bottom).max(1.0);
    if let Some(toast) = controls::toast_pill(shell, &theme, 0.0, (pad_h - 100.0).max(0.0), pad_w) {
        root = root.child(toast);
    }
    if env::frame_log() {
        eprintln!(
            "view {:.3} ms grid",
            view_start.elapsed().as_secs_f64() * 1000.0
        );
    }
    el().key("app-root")
        .w_full()
        .h_full()
        .fill(app_root_fill(theme.bg))
        .child(root)
}

#[cfg(test)]
mod tests {
    use rune::{RenderTier, RendererKind};

    use super::frost_degraded_on_cpu;

    #[test]
    fn frost_degrades_only_on_the_cpu_renderer() {
        assert!(!frost_degraded_on_cpu(RendererKind::Gpu, None));
        assert!(!frost_degraded_on_cpu(
            RendererKind::Gpu,
            Some(RenderTier::HardwareGpu)
        ));
        assert!(!frost_degraded_on_cpu(
            RendererKind::Gpu,
            Some(RenderTier::SoftwareGpu)
        ));
        assert!(frost_degraded_on_cpu(RendererKind::Cpu, None));
        assert!(frost_degraded_on_cpu(
            RendererKind::Gpu,
            Some(RenderTier::SoftwareCpu)
        ));
        assert!(frost_degraded_on_cpu(
            RendererKind::Cpu,
            Some(RenderTier::SoftwareCpu)
        ));
    }
}
