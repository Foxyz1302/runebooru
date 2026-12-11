//! Floating search capsule above the grid: compact, medium and wide layouts.

use rune::tok::{self, type_};
use rune::{El, Tx, col, el, row, text, text_input};

use crate::state::Shell;

use super::controls::{icon_chip, icon_text_chip, icons};

/// Back to the search below the live one; only shown while the stack is
/// non-empty. Inside the capsule it docks with the bar (bottom included).
fn search_back_chip(theme: &tok::Theme) -> El {
    icon_text_chip(
        "search-back",
        icons::CHEVRON_LEFT,
        "back",
        false,
        theme,
        |s: &mut Shell| {
            s.pop_search_frame();
        },
    )
    .focus_on_press()
}

/// Two-line HUD block: frame timings first, thumbnail stats second.
fn hud_column(frame: &str, thumbs: &str, width: f32, theme: &tok::Theme) -> El {
    col()
        .gap(1.0)
        .w(width)
        .child(
            text(frame.to_owned())
                .key("hud-frame")
                .font(type_::MONO_CAPTION)
                .color(theme.text)
                .max_w(width)
                .truncate(),
        )
        .child(
            text(thumbs.to_owned())
                .key("hud-thumbs")
                .font(type_::MONO_CAPTION)
                .color(theme.text_secondary)
                .max_w(width)
                .truncate(),
        )
}

pub(crate) fn top_bar(
    shell: &Shell,
    theme: &tok::Theme,
    status: &str,
    hud: Option<(&str, &str)>,
    window_width: f32,
    safe: [f32; 4],
    trailing: f32,
) -> El {
    let [safe_top, safe_right, safe_bottom, safe_left] = safe;
    let bottom_ui = shell.bottom_ui();
    let available = (window_width - safe_left - safe_right - trailing).max(1.0);
    let compact = available < 760.0;
    let medium = !compact && available < 1400.0;
    let capsule_w = if compact {
        // Inset wider than the grid gutter (12 pt) so the capsule reads as
        // floating above the grid instead of flush with its edges.
        (available - 40.0).max(200.0).min(available)
    } else if medium {
        (available * 0.86).clamp(560.0, 1100.0).min(available)
    } else {
        (available * 0.62).clamp(560.0, 1000.0).min(available)
    };
    let busy = if shell.grid.searching {
        "searching…"
    } else if shell.grid.more_loading {
        "loading more…"
    } else {
        ""
    };
    let field_width = if compact {
        0.0
    } else {
        (capsule_w * 0.38).clamp(200.0, 360.0)
    };

    let mut capsule = row()
        .key("topbar-capsule")
        .w(capsule_w)
        .h(44.0)
        .px(12.0)
        .gap(8.0)
        .items_center()
        .radius(22.0)
        .fill(theme.card)
        .shadow(2.0, 14.0, rune::Color::BLACK.alpha(0.35))
        .window_drag();
    let has_back = !shell.search_stack.is_empty();
    if compact {
        if has_back {
            capsule = capsule.child(search_back_chip(theme));
        }
        capsule = capsule
            .child(
                text_input(&shell.query, type_::BODY)
                    .key("query")
                    .label("Search")
                    .placeholder("tags", theme.text_secondary)
                    .color(theme.text)
                    .h(32.0)
                    .py(7.0)
                    .grow(1.0)
                    .min_w(0.0)
                    .px(10.0)
                    .radius(16.0)
                    .fill(theme.control_track)
                    .single_line()
                    .on_edit(|s: &mut Shell| &mut s.query)
                    .on_submit(|s: &mut Shell, tx: &mut Tx| {
                        s.submit();
                        tx.blur();
                    }),
            )
            .child(icon_chip("search", icons::SEARCH, "Search", false, theme, |s| {
                s.submit()
            }))
            .child(
                icon_chip("settings", icons::SETTINGS, "Settings", false, theme, |s| {
                    s.open_settings()
                })
                .focus_on_press(),
            );
    } else if medium {
        if has_back {
            capsule = capsule.child(search_back_chip(theme));
        }
        capsule = capsule.child(text("leafbooru").font(type_::TITLE).color(theme.text));
        if let Some((frame, thumbs)) = hud {
            let primary = if busy.is_empty() { frame } else { busy };
            capsule = capsule.child(hud_column(
                primary,
                thumbs,
                (capsule_w * 0.28).clamp(180.0, 320.0),
                theme,
            ));
        }
        capsule = capsule
            .child(el().grow(1.0))
            .child(
                text_input(&shell.query, type_::BODY)
                    .key("query")
                    .label("Search")
                    .placeholder("tags to search", theme.text_secondary)
                    .color(theme.text)
                    .h(32.0)
                    .py(7.0)
                    .grow(1.0)
                    .min_w(120.0)
                    .px(10.0)
                    .radius(16.0)
                    .fill(theme.control_track)
                    .single_line()
                    .on_edit(|s: &mut Shell| &mut s.query)
                    .on_submit(|s: &mut Shell, tx: &mut Tx| {
                        s.submit();
                        tx.blur();
                    }),
            )
            .child(icon_chip("search", icons::SEARCH, "Search", false, theme, |s| {
                s.submit()
            }))
            .child(
                icon_chip("settings", icons::SETTINGS, "Settings", false, theme, |s| {
                    s.open_settings()
                })
                .focus_on_press(),
            );
    } else {
        let search = text_input(&shell.query, type_::BODY)
            .key("query")
            .label("Search")
            .placeholder("tags to search", theme.text_secondary)
            .color(theme.text)
            .h(32.0)
            .py(7.0)
            .w(field_width)
            .px(10.0)
            .radius(16.0)
            .fill(theme.control_track)
            .single_line()
            .on_edit(|s: &mut Shell| &mut s.query)
            .on_submit(|s: &mut Shell, tx: &mut Tx| {
                s.submit();
                tx.blur();
            });
        let status_text = if busy.is_empty() { status } else { busy };
        if has_back {
            capsule = capsule.child(search_back_chip(theme));
        }
        capsule = capsule
            .child(text("leafbooru").font(type_::TITLE).color(theme.text))
            .child(el().w(1.0).h(14.0).fill(theme.separator));
        if let Some((frame, thumbs)) = hud {
            let primary = if busy.is_empty() { frame } else { busy };
            capsule = capsule.child(hud_column(
                primary,
                thumbs,
                (capsule_w * 0.34).max(140.0),
                theme,
            ));
        } else {
            capsule = capsule.child(
                text(status_text.to_owned())
                    .key("topbar-status")
                    .font(type_::MONO_CAPTION)
                    .color(theme.text_secondary)
                    .w((capsule_w * 0.34).max(120.0))
                    .truncate()
                    .enter_in_instant()
                    .transition(rune::Transition::none()),
            );
        }
        capsule = capsule
            .child(el().grow(1.0))
            .child(search)
            .child(icon_chip("search", icons::SEARCH, "Search", false, theme, |s| {
                s.submit()
            }))
            .child(
                icon_chip("settings", icons::SETTINGS, "Settings", false, theme, |s| {
                    s.open_settings()
                })
                .focus_on_press(),
            );
    }
    let bar = row()
        .key("topbar")
        .h(68.0)
        .items_center()
        .justify_center()
        .child(capsule);
    if bottom_ui {
        bar.pin(Some(safe_left), None, Some(safe_right + trailing), Some(safe_bottom))
    } else {
        bar.pin(Some(safe_left), Some(safe_top), Some(safe_right + trailing), None)
    }
}
