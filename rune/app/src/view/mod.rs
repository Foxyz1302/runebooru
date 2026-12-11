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

/// The root fill is also Rune's clear colour. On Android the window is full-screen and has no
/// client-side corners, so paint the colour through the clear instead of a full-screen quad.
pub(super) fn root_fill(bg: rune::Color) -> rune::Color {
    if cfg!(target_os = "android") { bg.alpha(0.0) } else { bg }
}

/// Debug HUD overlay (graph + frame/thumb/video lines), shown on both pages
/// while `settings.perf_hud` is on. Frame samples come from
/// `on_frame_encoded` on desktop and poll timing on Android.
pub(crate) fn hud_overlay(
    shell: &Shell,
    theme: &tok::Theme,
    safe: [f32; 4],
    top_pad: f32,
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
    let stats = &shell.ui.frame_stats;
    let mut overlay = col()
        .key("hud-overlay")
        .absolute(left + 12.0, top + top_pad)
        .w(320.0)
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
    let second = if shell.current_video_id().is_some() && !shell.detail.video_stats.is_empty() {
        shell.detail.video_stats.clone()
    } else {
        let thumbs = shell.model().map(|model| model.thumb_stats());
        match thumbs {
            Some(stats) => format!(
                "thumbs {} ready · {} pending · {} · {:.0} ms",
                stats.completed,
                stats.pending,
                format_bytes(stats.bytes),
                stats.avg_ms
            ),
            None => String::new(),
        }
    };
    if !second.is_empty() {
        overlay = overlay.child(
            text(second)
                .font(type_::MONO_CAPTION)
                .color(theme.text_secondary)
                .truncate(),
        );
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
        // The clear colour derives from this outermost fill, so fill it
        // even though the detail root paints its own background.
        return el()
            .key("app-root")
            .w_full()
            .h_full()
            .fill(root_fill(theme.bg))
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
    let status = shell.status_text();
    let hud_lines: Option<(String, String)> = if perf_hud {
        shell.model().map(|model| {
            let stats = model.thumb_stats();
            (
                shell.ui.frame_stats.line(),
                format!(
                    "thumbs {} ready · {} pending · {} · {:.0} ms",
                    stats.completed,
                    stats.pending,
                    format_bytes(stats.bytes),
                    stats.avg_ms
                ),
            )
        })
    } else {
        None
    };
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
    if !cfg!(target_os = "android") {
        root = root.radius(12.0).clip_rounded(12.0);
    }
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
        &status,
        hud_lines
            .as_ref()
            .map(|(frame, thumbs)| (frame.as_str(), thumbs.as_str())),
        window_width,
        [top, right, bottom, left],
        cx.chrome_insets().trailing,
    ));
    if let Some(hud) = hud_overlay(shell, &theme, [top, right, bottom, left], 84.0) {
        root = root.child(hud);
    }
    if let Some(panel) = settings_panel(shell, &theme, [top, right, bottom, left]) {
        root = root.child(panel);
    }
    if env::frame_log() {
        eprintln!(
            "view {:.3} ms grid",
            view_start.elapsed().as_secs_f64() * 1000.0
        );
    }
    // Desktop: paint the app background behind the root's rounded clip so
    // the window corners read as background, not black clear color squares.
    let page = if cfg!(target_os = "android") {
        root
    } else {
        col().key("root-bg")
            .w_full()
            .h_full()
            .fill(theme.bg)
            .child(root)
    };
    // Outermost fill: Rune derives the clear colour from it, so the
    // rounded corners clear to theme.bg instead of opaque black.
    el().key("app-root")
        .w_full()
        .h_full()
        .fill(root_fill(theme.bg))
        .child(page)
}
