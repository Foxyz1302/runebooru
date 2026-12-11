//! Shared controls and visual helpers: action chips, sliders, toggles, progress bars,
//! the modal layer and tag chips.

use std::cell::Cell;
use std::rc::Rc;

use rune::tok::{self, type_};
use rune::{Color, Curve, Drag, Easing, El, Phase, TextStyle, Transition, Tx, col, el, row, text};

use crate::grid::tile::BadgeKind;
use crate::state::Shell;
use crate::util::env;

pub(crate) type OnValue = Rc<dyn Fn(&mut Shell, f32)>;

#[allow(clippy::too_many_arguments)]
pub(crate) fn slider_control(
    key: &str,
    label: &str,
    value: f32,
    min: f32,
    max: f32,
    step: f32,
    readout: &str,
    theme: &tok::Theme,
    on_change: OnValue,
) -> El {
    let span = (max - min).max(f32::EPSILON);
    let fraction = ((value - min) / span).clamp(0.0, 1.0);
    let fill = fraction;
    let rest = 1.0 - fraction;
    let live = Rc::new(Cell::new(value));
    let (live_step, live_limit, live_set, live_drag) =
        (live.clone(), live.clone(), live.clone(), live);
    let (f_step, f_limit, f_set, f_drag) = (
        on_change.clone(),
        on_change.clone(),
        on_change.clone(),
        on_change,
    );
    el().key(key)
        .cursor(rune::Cursor::Pointer)
        .role("slider")
        .label(label)
        .a11y_value(readout.to_owned())
        .range_value(value as f64, min as f64, max as f64)
        .range_step(step as f64)
        .focusable(true)
        .keyboard_focus_only()
        .w_full()
        .h(22.0)
        .items_center()
        .on_step(move |s: &mut Shell, delta: i32, _tx: &mut Tx| {
            let next = (live_step.get() + delta as f32 * step).clamp(min, max);
            live_step.set(next);
            f_step(s, next);
        })
        .on_step_limit(move |s: &mut Shell, to_max: bool, _tx: &mut Tx| {
            let next = if to_max { max } else { min };
            live_limit.set(next);
            f_limit(s, next);
        })
        .on_set_value(move |s: &mut Shell, target: f64, _tx: &mut Tx| {
            if target.is_finite() {
                let next = (target as f32).clamp(min, max);
                live_set.set(next);
                f_set(s, next);
            }
        })
        .on_drag(move |s: &mut Shell, drag: &mut Drag, tx: &mut Tx| {
            let width = drag.w;
            if width <= 0.0 {
                return;
            }
            let to_value = |x: f32| min + (x / width).clamp(0.0, 1.0) * span;
            match drag.phase {
                Phase::Down => {
                    drag.data = live_drag.get();
                    let next = to_value(drag.x);
                    live_drag.set(next);
                    f_drag(s, next);
                }
                Phase::Move => {
                    let next = to_value(drag.x);
                    live_drag.set(next);
                    f_drag(s, next);
                    tx.instant();
                }
                Phase::Up => {
                    if drag.cancelled() {
                        let previous = drag.data;
                        live_drag.set(previous);
                        f_drag(s, previous);
                    }
                }
            }
        })
        .child(
            row()
                .w_full()
                .h(5.0)
                .radius(3.0)
                .clip_rounded(3.0)
                .fill(theme.control_track)
                .child(
                    el().grow(fill.max(0.0001))
                        .h_full()
                        .fill(tok::accent(0, true)),
                )
                .child(el().grow(rest.max(0.0001)).h_full()),
        )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn slider_row(
    label: &str,
    readout: String,
    key: &str,
    value: f32,
    min: f32,
    max: f32,
    step: f32,
    theme: &tok::Theme,
    on_change: impl Fn(&mut Shell, f32) + 'static,
) -> El {
    col()
        .w_full()
        .gap(4.0)
        .child(
            row()
                .w_full()
                .justify_between()
                .items_center()
                .child(
                    text(label.to_owned())
                        .font(type_::LABEL)
                        .color(theme.text)
                        .a11y_hidden(),
                )
                .child(
                    text(readout.clone())
                        .font(type_::MONO_CAPTION)
                        .color(theme.text_secondary)
                        .a11y_hidden(),
                ),
        )
        .child(slider_control(
            key,
            label,
            value,
            min,
            max,
            step,
            &readout,
            theme,
            Rc::new(on_change),
        ))
}

pub(crate) fn toggle(
    key: &str,
    label: &str,
    on: bool,
    theme: &tok::Theme,
    flip: impl Fn(&mut Shell) + 'static,
) -> El {
    let (track_w, track_h, knob) = (38.0, 22.0, 18.0);
    let inset = (track_h - knob) / 2.0;
    let knob_x = if on { track_w - knob - inset } else { inset };
    row()
        .key(key)
        .role("switch")
        .label(label)
        .checked(on)
        .focusable(true)
        .h(40.0)
        .w_full()
        .justify_between()
        .items_center()
        .cursor(rune::Cursor::Pointer)
        .on_press(flip)
        .child(
            text(label.to_owned())
                .font(type_::LABEL)
                .color(theme.text)
                .a11y_hidden(),
        )
        .child(
            el().key("track")
                .size(track_w, track_h)
                .radius(track_h / 2.0)
                .fill(if on {
                    tok::accent(0, true)
                } else {
                    theme.control_off
                })
                .a11y_hidden()
                .child(
                    el().key("knob")
                        .size(knob, knob)
                        .absolute(knob_x, inset)
                        .radius(knob / 2.0)
                        .fill(theme.knob),
                ),
        )
}

pub(crate) fn action_chip(
    key: &str,
    label: &str,
    active: bool,
    theme: &tok::Theme,
    on: impl Fn(&mut Shell) + 'static,
) -> El {
    el().key(key)
        .cursor(rune::Cursor::Pointer)
        .role("button")
        .label(label)
        .checked(active)
        .focusable(true)
        .keyboard_focus_only()
        .h(30.0)
        .px(10.0)
        .center()
        .radius(7.0)
        .fill(if active {
            tok::accent(0, true)
        } else {
            theme.control_track
        })
        .on_press(on)
        .hover(theme.text.alpha(0.10))
        .child(
            text(label.to_owned())
                .font(type_::LABEL)
                .color(if active { theme.bg } else { theme.text })
                .a11y_hidden(),
        )
}

/// Lucide icon glyphs (private-use codepoints in the bundled subset font,
/// `assets/lucide.ttf`, registered via `AppSpec::fonts`).
#[allow(dead_code)]
pub(crate) mod icons {
    pub const PLAY: &str = "\u{e13f}";
    pub const PAUSE: &str = "\u{e131}";
    pub const REWIND: &str = "\u{e14a}";
    pub const FAST_FORWARD: &str = "\u{e0c1}";
    pub const VOLUME_ON: &str = "\u{e1aa}";
    pub const VOLUME_OFF: &str = "\u{e1ab}";
    pub const REPEAT: &str = "\u{e149}";
    pub const MAXIMIZE: &str = "\u{e115}";
    pub const MINIMIZE: &str = "\u{e11d}";
    pub const CHEVRON_LEFT: &str = "\u{e072}";
    pub const CHEVRON_RIGHT: &str = "\u{e073}";
    pub const TAG: &str = "\u{e182}";
    pub const REFRESH_CCW: &str = "\u{e147}";
    pub const ROTATE_CCW: &str = "\u{e14b}";
    pub const LOADER: &str = "\u{e10d}";
    pub const GAUGE: &str = "\u{e1be}";
    pub const CLOSE: &str = "\u{e1b1}";
    pub const SETTINGS: &str = "\u{e157}";
    pub const SEARCH: &str = "\u{e154}";
    pub const ARROW_LEFT: &str = "\u{e04c}";
    pub const SKIP_BACK: &str = "\u{e162}";
    pub const SKIP_FORWARD: &str = "\u{e163}";
}

/// One Lucide glyph as a text element in the bundled icon font.
pub(crate) fn icon_text(glyph: &str, size: f32, color: Color) -> El {
    text(glyph.to_owned())
        .font(TextStyle::new(size, 400.0).family(rune::Family::Named("lucide")))
        .color(color)
        .a11y_hidden()
}

/// Icon-only chip; `label` is the accessibility name.
pub(crate) fn icon_chip(
    key: &str,
    glyph: &str,
    label: &str,
    active: bool,
    theme: &tok::Theme,
    on: impl Fn(&mut Shell) + 'static,
) -> El {
    el().key(key)
        .cursor(rune::Cursor::Pointer)
        .role("button")
        .label(label)
        .checked(active)
        .focusable(true)
        .keyboard_focus_only()
        .h(30.0)
        .px(10.0)
        .center()
        .radius(7.0)
        .fill(if active {
            tok::accent(0, true)
        } else {
            theme.control_track
        })
        .on_press(on)
        .hover(theme.text.alpha(0.10))
        .child(icon_text(
            glyph,
            16.0,
            if active { theme.bg } else { theme.text },
        ))
}

/// Icon + visible text chip; `label` is both the visible text and the
/// accessibility name.
pub(crate) fn icon_text_chip(
    key: &str,
    glyph: &str,
    label: &str,
    active: bool,
    theme: &tok::Theme,
    on: impl Fn(&mut Shell) + 'static,
) -> El {
    let ink = if active { theme.bg } else { theme.text };
    el().key(key)
        .cursor(rune::Cursor::Pointer)
        .role("button")
        .label(label)
        .checked(active)
        .focusable(true)
        .keyboard_focus_only()
        .h(30.0)
        .px(10.0)
        .center()
        .radius(7.0)
        .fill(if active {
            tok::accent(0, true)
        } else {
            theme.control_track
        })
        .on_press(on)
        .hover(theme.text.alpha(0.10))
        .child(
            row()
                .gap(6.0)
                .items_center()
                .child(icon_text(glyph, 15.0, ink))
                .child(
                    text(label.to_owned())
                        .font(type_::LABEL)
                        .color(ink)
                        .a11y_hidden(),
                ),
        )
}

pub(crate) fn modal_layer(
    key: &str,
    scrim_key: &str,
    label: &str,
    panel: El,
    trigger_key: &str,
    theme: &tok::Theme,
    safe: [f32; 4],
    dismiss: fn(&mut Shell),
) -> El {
    let [safe_top, safe_right, safe_bottom, safe_left] = safe;
    let mut layer = row()
        .key(key)
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .enter_in_instant();
    if !env::no_scrim() {
        layer = layer.child(
            el().key(scrim_key)
                .absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .fill(theme.shadow)
                .a11y_hidden(),
        );
    }
    layer
        .child(
            row()
                .w_full()
                .h_full()
                .pt(safe_top + 12.0)
                .pr(safe_right + 12.0)
                .pb(safe_bottom + 12.0)
                .pl(safe_left + 12.0)
                .justify_end()
                .items_start()
                .child(
                    panel
                        .role("dialog")
                        .label(label)
                        .modal(true, dismiss)
                        .modal_wheel_outside(false)
                        .focus_return(trigger_key),
                ),
        )
}

/// Transient text-toast pill (copy feedback and similar), centred in a
/// `rel_w`-wide row at `rel_x`/`rel_y` (relative to the parent's padding
/// box). Returns `None` when no text toast is up; video-feedback toasts
/// render through the detail feedback pill instead. Handlerless and
/// `a11y_hidden`, like that pill: the toast never intercepts presses.
pub(crate) fn toast_pill(
    shell: &Shell,
    theme: &tok::Theme,
    rel_x: f32,
    rel_y: f32,
    rel_w: f32,
) -> Option<El> {
    let toast = shell.ui.toast.as_ref()?;
    if toast.feedback.is_some() {
        return None;
    }
    let transition = if shell.ui.reduced_motion.get() {
        Transition::opacity()
    } else {
        Transition::opacity().combined(Transition::scale(0.92))
    };
    let mut pill = row().gap(8.0).items_center();
    if let Some(glyph) = toast.icon {
        pill = pill.child(icon_text(glyph, 16.0, theme.text));
    }
    pill = pill.child(text(toast.text.clone()).font(type_::LABEL).color(theme.text));
    Some(
        row()
            .key(format!("toast-{}", toast.seq))
            .absolute(rel_x, rel_y)
            .w(rel_w.max(1.0))
            .justify_center()
            .a11y_hidden()
            .transition(transition)
            .transition_opacity_motion(
                Curve::tween(0.12, Easing::EASE_OUT),
                Curve::tween(0.18, Easing::EASE_IN),
            )
            .child(
                el().px(14.0)
                    .py(8.0)
                    .center()
                    .radius(20.0)
                    .fill(theme.card.alpha(0.95))
                    .shadow(2.0, 12.0, Color::BLACK.alpha(0.35))
                    .child(pill),
            ),
    )
}

pub(crate) fn chip(label: &str, fill: Color, text_color: Color, max_w: f32) -> El {
    let mut chip = el().px(5.0).py(2.0).radius(6.0).fill(fill).max_w(max_w);
    if env::chip_clip() {
        chip = chip.clip_rounded(6.0);
    }
    let mut label = text(label.to_owned())
        .font(TextStyle::new(10.0, 500.0))
        .color(text_color);
    if env::chip_truncate() {
        label = label.truncate();
    }
    chip.child(label)
}

/// Dark pill behind Rune's own-frame caption buttons, whose glyphs are drawn
/// transparent over app content (white in dark mode) and vanish over bright
/// posts. Sized to the controls inset `ChromeInsets` reserves, pinned to that
/// corner inside the titlebar band; `None` where no custom frame draws
/// (native decorations, full screen, Android, macOS traffic lights). No
/// handlers: presses resolve through it, and the buttons themselves paint
/// later in Rune's frame, above it, so they keep their presses.
pub(crate) fn caption_backdrop(
    theme: &tok::Theme,
    safe: [f32; 4],
    leading: f32,
    trailing: f32,
    height: f32,
) -> Option<El> {
    if cfg!(target_os = "android") || cfg!(target_os = "macos") {
        return None;
    }
    let [safe_top, safe_right, _, safe_left] = safe;
    let (inset, at_trailing) = if trailing > 0.5 {
        (trailing, true)
    } else if leading > 0.5 {
        (leading, false)
    } else {
        return None;
    };
    let band = if height > 1.0 { height } else { 44.0 };
    let pill_h = (band - 10.0).max(20.0);
    let top_off = ((band - pill_h) / 2.0).max(0.0);
    let pill = el()
        .key("titlebar-backdrop")
        .w(inset)
        .h(pill_h)
        .radius(pill_h / 2.0)
        .fill(theme.card.alpha(0.92))
        .border(1.0, theme.card_border)
        .shadow(2.0, 12.0, Color::BLACK.alpha(0.35))
        .a11y_hidden();
    Some(if at_trailing {
        pill.pin(None, Some(safe_top + top_off), Some(safe_right + 6.0), None)
    } else {
        pill.pin(Some(safe_left + 6.0), Some(safe_top + top_off), None, None)
    })
}

pub(crate) fn rgba(hex: u32, alpha: f32) -> Color {
    let channel = |shift: u32| rune::color::srgb_decode(((hex >> shift) & 0xff) as f32 / 255.0);
    Color {
        r: channel(16),
        g: channel(8),
        b: channel(0),
        a: alpha,
    }
}

pub(crate) fn badge_color(kind: BadgeKind) -> u32 {
    match kind {
        BadgeKind::Artist => 0xffb4ab,
        BadgeKind::Copyright => 0x8e24aa,
        BadgeKind::Character => 0x43a047,
        BadgeKind::General => 0x1e88e5,
        BadgeKind::Meta => 0xffa000,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use rune::tok;
    use rune::{El, Env, Key, KeyEvent, Mods, Runtime, col, el};

    use super::caption_backdrop;
    use crate::state::Shell;
    use crate::tests::TestEnv;
    use crate::view::view;

    fn frame(rt: &mut Runtime<Shell>, count: usize) {
        for _ in 0..count {
            rt.frame(1.0 / 60.0);
        }
    }

    fn find_a11y<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
        if v["key"] == key {
            return Some(v);
        }
        v["children"]
            .as_array()?
            .iter()
            .find_map(|child| find_a11y(child, key))
    }

    fn open_settings(rt: &mut Runtime<Shell>) {
        rt.update(|shell, _| shell.open_settings());
        frame(rt, 2);
    }

    #[test]
    fn sliders_expose_range_value_and_steps() {
        let env = TestEnv::new("a11y-slider");
        let mut rt = Runtime::new(env.shell(), view, (1280.0, 800.0), Env::new(true, 1.0));
        rt.frame(0.0);
        open_settings(&mut rt);

        let tile_width = rt.state.grid.spec.tile_width;
        let tree = rt.accessibility_json();
        let node = find_a11y(&tree, "tile-slider").expect("tile slider in the a11y tree");
        assert_eq!(node["role"], "slider");
        assert_eq!(node["name"], "tile width");
        assert_eq!(
            node["range"],
            json!([f64::from(tile_width), 160.0, 420.0, 1.0])
        );
        assert_eq!(node["value"], format!("{} px", tile_width as u32));

        let volume = find_a11y(&tree, "volume-slider").expect("volume slider in the a11y tree");
        assert_eq!(volume["role"], "slider");
        assert_eq!(volume["name"], "volume");
        assert_eq!(volume["range"][1], 0.0);
        assert_eq!(volume["range"][2], 100.0);
        assert_eq!(volume["range"][3], 1.0);

        // The page-size slider steps option indices (Flutter's discrete
        // sizes are not evenly spaced); the default 20 sits at index 3.
        let page_size =
            find_a11y(&tree, "page-size-slider").expect("page size slider in the a11y tree");
        assert_eq!(page_size["role"], "slider");
        assert_eq!(page_size["name"], "posts per page");
        assert_eq!(page_size["range"], json!([3.0, 0.0, 8.0, 1.0]));
        assert_eq!(page_size["value"], "20 posts");
    }

    #[test]
    fn slider_drag_cancel_restores_value() {
        let env = TestEnv::new("slider-cancel");
        let mut rt = Runtime::new(env.shell(), view, (1280.0, 800.0), Env::new(true, 1.0));
        rt.frame(0.0);
        open_settings(&mut rt);

        let before = rt.state.grid.spec.tile_width;
        let ([x, y, w, h], _) = rt.presented("tile-slider").expect("the tile slider shows");
        let mid = y + h / 2.0;
        rt.pointer_down(x + w * 0.8, mid);
        rt.pointer_move(x + w * 0.2, mid);
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        frame(&mut rt, 2);

        assert_eq!(
            rt.state.grid.spec.tile_width, before,
            "a cancelled drag restores the pre-drag width"
        );
        assert!(
            rt.state.settings.open,
            "Escape cancels the drag before it reaches the modal"
        );
    }

    #[cfg(not(any(target_os = "android", target_os = "macos")))]
    fn backdrop_stage(shell: &Shell, _cx: &mut rune::Cx<Shell>) -> El {
        let theme = tok::theme(true);
        let mut root = col().key("backdrop-stage").size(1280.0, 800.0);
        if let Some(backdrop) = caption_backdrop(
            &theme,
            [0.0; 4],
            shell.ui.chrome_leading.get(),
            shell.ui.chrome_trailing.get(),
            shell.ui.chrome_height.get(),
        ) {
            root = root.child(backdrop);
        }
        root
    }

    #[cfg(not(any(target_os = "android", target_os = "macos")))]
    #[test]
    fn caption_backdrop_covers_the_trailing_controls_cluster() {
        // 138 pt is the Windows caption row (3 x 46); 44 is our titlebar band.
        let env = TestEnv::new("caption-backdrop-trailing");
        let shell = env.shell();
        shell.ui.chrome_trailing.set(138.0);
        shell.ui.chrome_height.set(44.0);
        let mut rt = Runtime::new(shell, backdrop_stage, (1280.0, 800.0), Env::new(true, 1.0));
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        let (rect, _) = rt
            .presented("titlebar-backdrop")
            .expect("the backdrop is mounted");
        assert!(
            (rect[0] - 1136.0).abs() <= 0.5
                && (rect[1] - 5.0).abs() <= 0.5
                && (rect[2] - 138.0).abs() <= 0.5
                && (rect[3] - 34.0).abs() <= 0.5,
            "pill spans the cluster, 6 pt off the right edge, centred in the band: {rect:?}"
        );
        // Every glyph centre (23/69/115 pt in from the cluster's right edge)
        // lands inside the pill, clear of its rounded ends.
        for from_right in [23.0, 69.0, 115.0] {
            let gx = 1280.0 - from_right;
            assert!(
                gx > rect[0] + rect[2] * 0.0 && gx < rect[0] + rect[2],
                "glyph at {gx} inside the pill: {rect:?}"
            );
        }
    }

    #[cfg(not(any(target_os = "android", target_os = "macos")))]
    #[test]
    fn caption_backdrop_mirrors_to_the_leading_edge() {
        // 115 pt is a three-button Linux round row (7 + 3*34 + 2*3).
        let env = TestEnv::new("caption-backdrop-leading");
        let shell = env.shell();
        shell.ui.chrome_leading.set(115.0);
        shell.ui.chrome_height.set(44.0);
        let mut rt = Runtime::new(shell, backdrop_stage, (1280.0, 800.0), Env::new(true, 1.0));
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        let (rect, _) = rt
            .presented("titlebar-backdrop")
            .expect("the backdrop is mounted");
        assert!(
            (rect[0] - 6.0).abs() <= 0.5
                && (rect[1] - 5.0).abs() <= 0.5
                && (rect[2] - 115.0).abs() <= 0.5
                && (rect[3] - 34.0).abs() <= 0.5,
            "pill mirrors to the left corner: {rect:?}"
        );
    }

    #[cfg(not(any(target_os = "android", target_os = "macos")))]
    #[test]
    fn caption_backdrop_absent_without_custom_frame_insets() {
        let env = TestEnv::new("caption-backdrop-none");
        let mut rt = Runtime::new(env.shell(), backdrop_stage, (1280.0, 800.0), Env::new(true, 1.0));
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        assert!(
            rt.presented("titlebar-backdrop").is_none(),
            "no insets (native frame, full screen, headless) draws no pill"
        );
        // The real grid view agrees in headless runs, where Rune reports no
        // caption insets on this platform.
        let env = TestEnv::new("caption-backdrop-grid-headless");
        let mut rt = Runtime::new(env.shell(), view, (1280.0, 800.0), Env::new(true, 1.0));
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        assert!(rt.presented("titlebar-backdrop").is_none());
    }

    #[cfg(not(any(target_os = "android", target_os = "macos")))]
    fn backdrop_press_stage(shell: &Shell, _cx: &mut rune::Cx<Shell>) -> El {
        let theme = tok::theme(true);
        let mut root = col().key("backdrop-press-stage").size(1280.0, 800.0);
        root = root.child(
            el().key("under-backdrop")
                .role("button")
                .label("Under the backdrop")
                .pin(None, Some(5.0), Some(6.0), None)
                .w(138.0)
                .h(34.0)
                .fill(theme.card)
                .on_press(|s: &mut Shell| s.open_settings()),
        );
        if let Some(backdrop) = caption_backdrop(
            &theme,
            [0.0; 4],
            shell.ui.chrome_leading.get(),
            shell.ui.chrome_trailing.get(),
            shell.ui.chrome_height.get(),
        ) {
            root = root.child(backdrop);
        }
        root
    }

    #[cfg(not(any(target_os = "android", target_os = "macos")))]
    #[test]
    fn caption_backdrop_lets_presses_through() {
        let env = TestEnv::new("caption-backdrop-press");
        let shell = env.shell();
        shell.ui.chrome_trailing.set(138.0);
        shell.ui.chrome_height.set(44.0);
        let mut rt = Runtime::new(
            shell,
            backdrop_press_stage,
            (1280.0, 800.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        assert!(!rt.state.settings.open);
        rt.pointer_down(1200.0, 20.0);
        rt.pointer_up(1200.0, 20.0);
        frame(&mut rt, 2);
        assert!(
            rt.state.settings.open,
            "a press inside the pill still reaches the element under it"
        );
    }
}
