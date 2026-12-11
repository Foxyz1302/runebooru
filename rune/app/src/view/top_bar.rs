//! Floating search capsule above (or, with `bottom_ui`, below) the grid:
//! back chip when the search stack is non-empty, the search/submit chip,
//! the flexible text field (a grouped container holding the text input
//! and, while the query is non-empty, its clear chip inside the field's
//! own rounded rect at its right edge) and the settings gear — one layout
//! at every width.

use rune::tok::{self, type_};
use rune::{El, TextEdit, Tx, el, row, text, text_input};

use crate::state::Shell;

use super::controls::{frost_blur, icon_text, icons};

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
/// Frosted glass on the capsule itself: the grid tiles behind it blur
/// through, tinted by the translucent card fill. At desktop scale 1 the
/// old σ10 (9.62-pt pyramid level) left photo-scale shapes and full
/// saturation readable through the tint — the owner's "just
/// transparency" report — so the capsule runs σ16 with the shared
/// vibrancy chain (`controls::frost_blur`): still the same pyramid level
/// (7 passes desktop, 9 at phone scale 2.4), but the desaturated,
/// darkened backdrop recedes. Under reduced transparency (or a target
/// Rune cannot copy) the blur is skipped and the same translucent fill
/// draws alone.
const CAPSULE_BLUR_SIGMA: f32 = 16.0;
const CAPSULE_FILL_ALPHA: f32 = 0.62;
/// The text field segment: a grouped pill container (concentric inside
/// the capsule pill — field radius = capsule radius − 4) whose fill and
/// clip the clear chip shares from inside its right edge. Android matches
/// the 44 pt chip height; desktop grows the old 32 pt field to 36 so the
/// in-field clear keeps a 28 pt circular target (4 pt inset all round).
const FIELD_H: f32 = if cfg!(target_os = "android") {
    44.0
} else {
    36.0
};
/// Vertical padding inside the field's text input: leaves an 18 pt
/// content box for the BODY line at both field heights.
const FIELD_PY: f32 = if cfg!(target_os = "android") {
    13.0
} else {
    9.0
};
/// The in-field clear chip: circular, 4 pt inset (top/bottom/right) from
/// the field pill it sits inside.
const CLEAR_H: f32 = FIELD_H - 8.0;
const CLEAR_INSET: f32 = 4.0;

/// One capsule chip: the `icon_chip` look at capsule sizing, with an
/// optional visible text tail (the back chip's "back"). `label` is the
/// accessibility name. Buttons follow the rounded-parent rule: radius is
/// always half the chip height, so an icon-only chip (no tail) is a full
/// circle (width == height, centred glyph) and the labelled back chip is
/// a concentric pill whose icon end is a semicircle. Hover/press washes
/// inherit the same shape from the element radius.
#[allow(clippy::too_many_arguments)]
fn capsule_chip(
    key: &str,
    glyph: &str,
    label: &str,
    tail: Option<&str>,
    height: f32,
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
        .h(height)
        .center()
        .radius(height / 2.0)
        .fill(if active {
            tok::accent(0, true)
        } else {
            theme.control_track
        })
        .on_press(on)
        .hover(theme.text.alpha(0.10));
    if tail.is_none() {
        chip = chip.w(height);
    } else {
        chip = chip.px(CAPSULE_CHIP_PX);
    }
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
        CAPSULE_CHIP_H,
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
        CLEAR_H,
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
        .backdrop_blur(frost_blur(shell.frosted_glass(), CAPSULE_BLUR_SIGMA))
        .fill(theme.card.alpha(CAPSULE_FILL_ALPHA))
        .shadow(2.0, 14.0, rune::Color::BLACK.alpha(0.35))
        .window_drag();
    if !shell.search_stack.is_empty() {
        capsule = capsule.child(search_back_chip(theme, narrow));
    }
    // The one search affordance: the leading magnifier submits. It fills
    // with the accent while a search or page load is in flight; Enter in
    // the field submits too.
    capsule = capsule.child(capsule_chip(
        "search",
        icons::SEARCH,
        "Search",
        None,
        CAPSULE_CHIP_H,
        busy,
        false,
        theme,
        |s: &mut Shell, _tx: &mut Tx| s.submit(),
    ));
    // The field segment is one grouped pill: the container carries the
    // rounded fill/clip the text input used to paint itself, and the
    // clear chip lives inside that same rect at its right edge (only
    // while the query is non-empty), so text never runs under it — the
    // input flexes instead. The input keeps its pill radius for its own
    // focus ring; with the clear chip gone it spans the container save
    // the 4 pt right padding.
    let mut field = row()
        .key("query-field")
        .h(FIELD_H)
        .grow(1.0)
        .min_w(0.0)
        .gap(CLEAR_INSET)
        .pr(CLEAR_INSET)
        .items_center()
        .radius(FIELD_H / 2.0)
        .clip_rounded(FIELD_H / 2.0)
        .fill(theme.control_track)
        .child(
            text_input(&shell.query, type_::BODY)
                .key("query")
                .label("Search")
                .placeholder("Search posts or tags…", theme.text_secondary)
                .color(theme.text)
                .h(FIELD_H)
                .py(FIELD_PY)
                .grow(1.0)
                .min_w(0.0)
                .px(10.0)
                .radius(FIELD_H / 2.0)
                .single_line()
                .on_edit(|s: &mut Shell| &mut s.query)
                .on_submit(|s: &mut Shell, tx: &mut Tx| {
                    s.submit();
                    tx.blur();
                }),
        );
    if !shell.query.text.is_empty() {
        field = field.child(query_clear_chip(theme));
    }
    capsule = capsule.child(field).child(capsule_chip(
        "settings",
        icons::SETTINGS,
        "Settings",
        None,
        CAPSULE_CHIP_H,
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

#[cfg(test)]
mod tests {
    use rune::{ElementInfo, Env, Runtime};

    use super::{CAPSULE_BLUR_SIGMA, CAPSULE_FILL_ALPHA};
    use crate::state::Shell;
    use crate::tests::TestEnv;
    use crate::view::view;

    fn frame(rt: &mut Runtime<Shell>, count: usize) {
        for _ in 0..count {
            rt.frame(1.0 / 60.0);
        }
    }

    fn frost_info<'a>(els: &'a [ElementInfo], key: &str) -> &'a ElementInfo {
        els.iter()
            .find(|e| e.key.as_deref() == Some(key) && !e.exiting)
            .unwrap_or_else(|| panic!("{key} is mounted"))
    }

    fn frosted_keys(els: &[ElementInfo]) -> Vec<String> {
        els.iter()
            .filter(|e| e.backdrop_blur > 0.0 && !e.exiting)
            .map(|e| e.key.clone().unwrap_or_default())
            .collect()
    }

    fn fill_alpha(info: &ElementInfo) -> f32 {
        info.effective_fill.unwrap_or(info.fill).a
    }

    #[test]
    fn capsule_is_the_only_frosted_element_on_the_grid() {
        let env = TestEnv::new("capsule-frosted");
        let mut rt = Runtime::new(
            env.shell_with_posts(20),
            view,
            (1280.0, 800.0),
            Env::new(true, 1.0),
        );
        frame(&mut rt, 2);
        let els = rt.elements();
        let capsule = frost_info(&els, "topbar-capsule");
        assert_eq!(CAPSULE_BLUR_SIGMA, 16.0, "pinned capsule sigma");
        assert_eq!(capsule.backdrop_blur, CAPSULE_BLUR_SIGMA);
        assert!(
            (fill_alpha(capsule) - CAPSULE_FILL_ALPHA).abs() < 1e-4,
            "the capsule tints the blurred tiles with a translucent card: alpha {}",
            fill_alpha(capsule)
        );
        assert_eq!(
            frosted_keys(&els),
            ["topbar-capsule"],
            "tiles and the inner field stay plain: {:?}",
            frosted_keys(&els)
        );

        // Reduced transparency drops the blur; the translucent fill
        // remains the standalone look.
        rt.set_system_reduced_transparency(true);
        frame(&mut rt, 2);
        let els = rt.elements();
        let capsule = frost_info(&els, "topbar-capsule");
        assert_eq!(capsule.backdrop_blur, 0.0, "blur is skipped");
        assert!(
            (fill_alpha(capsule) - CAPSULE_FILL_ALPHA).abs() < 1e-4,
            "the fill still draws at its translucent alpha: {}",
            fill_alpha(capsule)
        );
        assert!(frosted_keys(&els).is_empty());
    }

    #[test]
    fn capsule_frost_toggle_off_is_fill_only_and_back_on_restores_sigma() {
        let env = TestEnv::new("capsule-frost-toggle");
        let mut rt = Runtime::new(
            env.shell_with_posts(20),
            view,
            (1280.0, 800.0),
            Env::new(true, 1.0),
        );
        frame(&mut rt, 2);
        assert!(rt.state.frosted_glass(), "frosted glass defaults on");

        rt.update(|shell, _| shell.toggle_frosted_glass());
        frame(&mut rt, 2);
        let els = rt.elements();
        let capsule = frost_info(&els, "topbar-capsule");
        assert_eq!(capsule.backdrop_blur, 0.0, "the toggle off drops σ to 0");
        assert!(
            (fill_alpha(capsule) - CAPSULE_FILL_ALPHA).abs() < 1e-4,
            "the translucent fill stays when blur is off: {}",
            fill_alpha(capsule)
        );
        assert!(frosted_keys(&els).is_empty(), "nothing is frosted");

        rt.update(|shell, _| shell.toggle_frosted_glass());
        frame(&mut rt, 2);
        let els = rt.elements();
        assert_eq!(
            frost_info(&els, "topbar-capsule").backdrop_blur,
            CAPSULE_BLUR_SIGMA,
            "the toggle back on restores the capsule sigma"
        );
    }

    #[test]
    fn settings_panel_and_scrim_stay_plain() {
        let env = TestEnv::new("capsule-settings-plain");
        let mut rt = Runtime::new(
            env.shell_with_posts(20),
            view,
            (1280.0, 800.0),
            Env::new(true, 1.0),
        );
        frame(&mut rt, 2);
        rt.update(|shell, _| shell.open_settings());
        frame(&mut rt, 2);
        let els = rt.elements();
        assert_eq!(
            frost_info(&els, "settings-panel").backdrop_blur,
            0.0,
            "the settings panel is not frosted"
        );
        assert_eq!(
            frost_info(&els, "settings-scrim").backdrop_blur,
            0.0,
            "the full-window modal scrim is not frosted"
        );
    }

    #[test]
    fn toast_pill_stays_plain_on_the_grid() {
        let env = TestEnv::new("capsule-toast-plain");
        let mut rt = Runtime::new(
            env.shell_with_posts(20),
            view,
            (1280.0, 800.0),
            Env::new(true, 1.0),
        );
        frame(&mut rt, 2);
        rt.update(|shell, tx| shell.show_text_toast("Link copied", tx.clock()));
        frame(&mut rt, 2);
        let key = format!("toast-{}", rt.state.toast_seq());
        let els = rt.elements();
        assert_eq!(
            frost_info(&els, &key).backdrop_blur,
            0.0,
            "the toast pill is not frosted"
        );
        assert_eq!(
            frosted_keys(&els),
            ["topbar-capsule"],
            "the toast adds no blur record: {:?}",
            frosted_keys(&els)
        );
    }

    fn rect_of(rt: &Runtime<Shell>, key: &str) -> [f32; 4] {
        rt.presented(key)
            .unwrap_or_else(|| panic!("{key} is mounted"))
            .0
    }

    fn assert_circle(rt: &Runtime<Shell>, key: &str) {
        let rect = rect_of(rt, key);
        let els = rt.elements();
        let info = frost_info(&els, key);
        assert!(
            (rect[2] - rect[3]).abs() <= 0.6,
            "{key} is square (a circle's box): {rect:?}"
        );
        assert!(
            (info.radius - rect[3] / 2.0).abs() <= 0.6,
            "{key} radius {} is half its height {}",
            info.radius,
            rect[3]
        );
    }

    #[test]
    fn clear_chip_sits_inside_the_field_at_every_width() {
        for (name, width) in [
            ("clear-inside-wide", 1280.0),
            ("clear-inside-phone", 390.0),
            ("clear-inside-narrow", 320.0),
        ] {
            let env = TestEnv::new(name);
            let mut shell = env.shell_with_posts(20);
            shell.query.text = "cats".to_owned();
            let mut rt = Runtime::new(shell, view, (width, 800.0), Env::new(true, 1.0));
            frame(&mut rt, 5);

            let field = rect_of(&rt, "query-field");
            let clear = rect_of(&rt, "query-clear");
            let query = rect_of(&rt, "query");
            assert!(
                clear[0] >= field[0] - 0.5
                    && clear[0] + clear[2] <= field[0] + field[2] + 0.5
                    && clear[1] >= field[1] - 0.5
                    && clear[1] + clear[3] <= field[1] + field[3] + 0.5,
                "at {width} pt the clear chip is inside the field rect: {clear:?} in {field:?}"
            );
            let right_inset = (field[0] + field[2]) - (clear[0] + clear[2]);
            assert!(
                (-0.5..=8.5).contains(&right_inset),
                "at {width} pt the clear chip hugs the field's right edge: inset {right_inset}"
            );
            assert!(
                ((clear[1] + clear[3] / 2.0) - (field[1] + field[3] / 2.0)).abs() <= 1.0,
                "at {width} pt the clear chip is vertically centred in the field"
            );
            assert!(
                query[0] >= field[0] - 0.5
                    && query[0] + query[2] <= clear[0] + 0.5
                    && query[1] >= field[1] - 0.5
                    && query[1] + query[3] <= field[1] + field[3] + 0.5,
                "at {width} pt the text flexes before the clear chip, inside the field: {query:?}"
            );
            assert_circle(&rt, "query-clear");
        }
    }

    #[test]
    fn capsule_icon_buttons_are_circular_back_chip_stays_a_pill() {
        use leafbooru_core::state::SearchSnapshot;

        use crate::model::SourceChoice;
        use crate::state::SearchFrame;

        fn shell_with_stack(name: &str) -> Shell {
            let env = TestEnv::new(name);
            let mut shell = env.shell_with_posts(20);
            shell.search_stack.push(SearchFrame {
                core: SearchSnapshot {
                    query: String::new(),
                    page: 1,
                    posts: Vec::new(),
                    has_more: false,
                    next_cursor: None,
                    selected: None,
                },
                choice: SourceChoice::Fixture,
                scroll_offset: 0.0,
                scroll_anchor: None,
                active: None,
                keyboard_focus: false,
                guest_capped: false,
                return_to: None,
            });
            shell
        }

        // Wide: icon buttons are circles; the labelled back chip keeps a
        // pill body (radius = height/2, wider than tall) whose icon end
        // is a semicircle.
        let mut rt = Runtime::new(
            shell_with_stack("capsule-circular-wide"),
            view,
            (1280.0, 800.0),
            Env::new(true, 1.0),
        );
        frame(&mut rt, 5);
        for key in ["search", "settings"] {
            assert_circle(&rt, key);
        }
        let back = rect_of(&rt, "search-back");
        let els = rt.elements();
        let back_info = frost_info(&els, "search-back");
        assert!(
            back[2] > back[3] + 10.0,
            "the labelled back chip is wider than tall: {back:?}"
        );
        assert!(
            (back_info.radius - back[3] / 2.0).abs() <= 0.6,
            "the back pill radius {} matches half its height {}",
            back_info.radius,
            back[3]
        );

        // Narrow: the back chip drops its label and becomes a circle too.
        let mut rt = Runtime::new(
            shell_with_stack("capsule-circular-narrow"),
            view,
            (320.0, 800.0),
            Env::new(true, 1.0),
        );
        frame(&mut rt, 5);
        for key in ["search-back", "search", "settings"] {
            assert_circle(&rt, key);
        }
    }
}
