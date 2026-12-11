//! Floating search capsule above (or, with `bottom_ui`, below) the grid:
//! back chip when the search stack is non-empty, the search/submit chip,
//! the flexible text field, a clear chip while the query is non-empty and
//! the settings gear — one layout at every width.

use rune::tok::{self, type_};
use rune::{El, TextEdit, Tx, el, row, text, text_input};

use crate::state::Shell;

use super::controls::{icon_text, icons};

/// Widest the capsule ever gets: past ~720 pt of available width the
/// capsule stays centred at this width instead of stretching with the
/// window (the field flexes to fill it).
const CAPSULE_MAX_W: f32 = 720.0;
/// Horizontal breathing room on each side of the capsule within the
/// available width (window minus safe insets and the titlebar trailing
/// reserve): wider than the grid gutter so the capsule reads floating.
const CAPSULE_SIDE_MARGIN: f32 = 20.0;
/// Below this available width the capsule slims down: tighter padding and
/// gaps and an icon-only back chip, so back + field + gear stay usable on
/// a narrow phone.
const NARROW_W: f32 = 360.0;
const CAPSULE_H: f32 = if cfg!(target_os = "android") {
    48.0
} else {
    44.0
};
/// Capsule chips are 30 pt tall on desktop (the `icon_chip` language) and
/// a full 44 pt touch target on Android.
const CAPSULE_CHIP_H: f32 = if cfg!(target_os = "android") {
    44.0
} else {
    30.0
};
const CAPSULE_CHIP_PX: f32 = if cfg!(target_os = "android") {
    14.0
} else {
    10.0
};

/// One capsule chip: the `icon_chip` look at capsule sizing, with an
/// optional visible text tail (the back chip's "back"). `label` is the
/// accessibility name.
#[allow(clippy::too_many_arguments)]
fn capsule_chip(
    key: &str,
    glyph: &str,
    label: &str,
    tail: Option<&str>,
    active: bool,
    focus_on_press: bool,
    theme: &tok::Theme,
    on: impl Fn(&mut Shell, &mut Tx) + 'static,
) -> El {
    let ink = if active { theme.bg } else { theme.text };
    let mut chip = el()
        .key(key)
        .cursor(rune::Cursor::Pointer)
        .role("button")
        .label(label)
        .checked(active)
        .focusable(true)
        .keyboard_focus_only()
        .h(CAPSULE_CHIP_H)
        .px(CAPSULE_CHIP_PX)
        .center()
        .radius(7.0)
        .fill(if active {
            tok::accent(0, true)
        } else {
            theme.control_track
        })
        .on_press(on)
        .hover(theme.text.alpha(0.10));
    if focus_on_press {
        chip = chip.focus_on_press();
    }
    chip = chip.child({
        let mut inner = row()
            .gap(6.0)
            .items_center()
            .child(icon_text(glyph, 16.0, ink));
        if let Some(tail) = tail {
            inner = inner.child(
                text(tail.to_owned())
                    .font(type_::LABEL)
                    .color(ink)
                    .a11y_hidden(),
            );
        }
        inner
    });
    chip
}

/// Back to the search below the live one; only shown while the stack is
/// non-empty. Inside the capsule it docks with the bar (bottom included).
/// Icon-only on narrow widths so the field keeps room beside it.
fn search_back_chip(theme: &tok::Theme, narrow: bool) -> El {
    capsule_chip(
        "search-back",
        icons::CHEVRON_LEFT,
        "back",
        if narrow { None } else { Some("back") },
        false,
        true,
        theme,
        |s: &mut Shell, _tx: &mut Tx| {
            s.pop_search_frame();
        },
    )
}

/// Clear the draft query without searching. Deliberately does not submit:
/// emptying the field resets the draft and keeps focus in it (caret back
/// in the field, no focus ring for this pointer-driven hand-back); the
/// grid keeps showing the previous search until Enter or the search chip
/// runs a new one.
fn query_clear_chip(theme: &tok::Theme) -> El {
    capsule_chip(
        "query-clear",
        icons::CLOSE,
        "Clear search",
        None,
        false,
        false,
        theme,
        |s: &mut Shell, tx: &mut Tx| {
            s.query = TextEdit::new("");
            tx.focus("query", false);
        },
    )
}

pub(crate) fn top_bar(
    shell: &Shell,
    theme: &tok::Theme,
    window_width: f32,
    safe: [f32; 4],
    trailing: f32,
) -> El {
    let [safe_top, safe_right, safe_bottom, safe_left] = safe;
    let bottom_ui = shell.bottom_ui();
    // The titlebar trailing reserve always shrinks the available width, in
    // both docking modes, so neither the gear nor (at the bottom) the
    // docked capsule can slide under the caption buttons.
    let available = (window_width - safe_left - safe_right - trailing).max(1.0);
    let capsule_w = (available - 2.0 * CAPSULE_SIDE_MARGIN)
        .max(200.0)
        .min(available)
        .min(CAPSULE_MAX_W);
    let narrow = available < NARROW_W;
    let busy = shell.grid.searching || shell.grid.more_loading;

    let mut capsule = row()
        .key("topbar-capsule")
        .w(capsule_w)
        .h(CAPSULE_H)
        .px(if narrow { 8.0 } else { 12.0 })
        .gap(if narrow { 6.0 } else { 8.0 })
        .items_center()
        .radius(CAPSULE_H / 2.0)
        .fill(theme.card)
        .shadow(2.0, 14.0, rune::Color::BLACK.alpha(0.35))
        .window_drag();
    if !shell.search_stack.is_empty() {
        capsule = capsule.child(search_back_chip(theme, narrow));
    }
    // The one search affordance: the leading magnifier submits. It fills
    // with the accent while a search or page load is in flight; Enter in
    // the field submits too.
    capsule = capsule
        .child(capsule_chip(
            "search",
            icons::SEARCH,
            "Search",
            None,
            busy,
            false,
            theme,
            |s: &mut Shell, _tx: &mut Tx| s.submit(),
        ))
        .child(
            text_input(&shell.query, type_::BODY)
                .key("query")
                .label("Search")
                .placeholder("Search posts or tags…", theme.text_secondary)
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
        );
    if !shell.query.text.is_empty() {
        capsule = capsule.child(query_clear_chip(theme));
    }
    capsule = capsule.child(capsule_chip(
        "settings",
        icons::SETTINGS,
        "Settings",
        None,
        false,
        true,
        theme,
        |s: &mut Shell, _tx: &mut Tx| s.open_settings(),
    ));

    let bar = row()
        .key("topbar")
        .h(68.0)
        .items_center()
        .justify_center()
        .child(capsule);
    if bottom_ui {
        bar.pin(
            Some(safe_left),
            None,
            Some(safe_right + trailing),
            Some(safe_bottom),
        )
    } else {
        bar.pin(
            Some(safe_left),
            Some(safe_top),
            Some(safe_right + trailing),
            None,
        )
    }
}
