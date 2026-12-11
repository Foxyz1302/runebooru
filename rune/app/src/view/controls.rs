//! Shared controls and visual helpers: action chips, sliders, toggles, progress bars,
//! the modal layer and tag chips.

use std::cell::Cell;
use std::rc::Rc;

use rune::tok::{self, type_};
use rune::{Color, Drag, El, Icon, Phase, TextStyle, Tx, col, el, icon, row, text};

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
    slider_control_sized(key, label, value, min, max, step, readout, theme, None, on_change)
}

/// [`slider_control`] at a fixed width instead of full width (compact
/// sliders in dense rows, e.g. the video-controls volume slider).
#[allow(clippy::too_many_arguments)]
pub(crate) fn compact_slider_control(
    key: &str,
    label: &str,
    value: f32,
    min: f32,
    max: f32,
    step: f32,
    readout: &str,
    theme: &tok::Theme,
    width: f32,
    on_change: OnValue,
) -> El {
    slider_control_sized(
        key,
        label,
        value,
        min,
        max,
        step,
        readout,
        theme,
        Some(width),
        on_change,
    )
}

#[allow(clippy::too_many_arguments)]
fn slider_control_sized(
    key: &str,
    label: &str,
    value: f32,
    min: f32,
    max: f32,
    step: f32,
    readout: &str,
    theme: &tok::Theme,
    width: Option<f32>,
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
    let slider = el().key(key)
        .cursor(rune::Cursor::Pointer)
        .role("slider")
        .label(label)
        .a11y_value(readout.to_owned())
        .range_value(value as f64, min as f64, max as f64)
        .range_step(step as f64)
        .focusable(true)
        .keyboard_focus_only()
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
        );
    match width {
        Some(width) => slider.w(width),
        None => slider.w_full(),
    }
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
    pub const COPY: &str = "\u{e0a2}";
    pub const IMAGE: &str = "\u{e0f9}";
    pub const FILE_IMAGE: &str = "\u{e31c}";
    pub const FILE_VIDEO: &str = "\u{e32b}";
    pub const FRAME: &str = "\u{e290}";
    pub const LINK: &str = "\u{e107}";
    pub const LINK_2: &str = "\u{e108}";
    pub const EXTERNAL_LINK: &str = "\u{e0bd}";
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

static LOADER_RING: Icon = Icon {
    name: "detail-loader-ring",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="6" stroke="currentColor" stroke-width="2" fill="none"/>"#,
};

static LOADER_ARC: Icon = Icon {
    name: "detail-loader-arc",
    view: 16.0,
    body: r#"<path d="M8 2A6 6 0 0 1 13.258 10.89" stroke="currentColor" stroke-width="2" stroke-linecap="round" fill="none"/>"#,
};

/// The loading spinner: a faint ring with a rotating arc. The rotation
/// is a `LoopSpec` on the icon leaf (Rune rotates icon leaves only);
/// callers that mount it must keep the app pumping frames while it is
/// up (see `detail_spinner_visible` + the buffering stall in poll).
pub(crate) fn loading_spinner(color: Color) -> El {
    el().key("detail-loading-spinner")
        .size(16.0, 16.0)
        .child(
            icon(&LOADER_RING, 16.0)
                .key("spinner-ring")
                .absolute(0.0, 0.0)
                .color(color)
                .opacity(0.2),
        )
        .child(
            icon(&LOADER_ARC, 16.0)
                .key("spinner-arc")
                .absolute(0.0, 0.0)
                .color(color)
                .looping(rune::LoopSpec::rotation(1.0).fps(24.0)),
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
    let toast = shell.ui.toast.current()?;
    if toast.kind.is_some() {
        return None;
    }
    Some(leaf_ui::toast_pill(
        theme,
        &toast.text,
        toast.icon,
        toast.seq,
        shell.ui.reduced_motion.get(),
        rel_x,
        rel_y,
        rel_w,
    ))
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

/// Caption layout constants from Rune's `window/titlebar/caption.rs`
/// at the pin: the Windows button width (`Titlebar::CAPTION_BUTTON_WIDTH`,
/// public), and the Linux round row's cell, gap, edge pad and circle
/// (private there, mirrored here). The symbol glyph is 10 pt square in
/// both layouts (`symbol_el`), centred in its button/circle.
const CAPTION_BUTTON_WIDTH: f32 = 46.0;
const ROUND_CELL: f32 = 34.0;
const ROUND_GAP: f32 = 3.0;
const ROUND_PAD: f32 = 7.0;
const ROUND_CIRCLE: f32 = 24.0;
const CAPTION_GLYPH: f32 = 10.0;

/// How far the reported inset may sit from a layout's nominal width
/// and still read as that layout: Rune snaps each part to whole
/// pixels at the window scale, which moves a row's total by ~1 pt on
/// fractional scales. The two layouts' widths are ≥5 pt apart, so
/// 2 pt never straddles them.
const CAPTION_INSET_TOLERANCE: f32 = 2.0;

/// One recognised caption row, derived from the reported inset: the
/// button pitch and the distance from the window edge to the outermost
/// glyph's centre. Windows rects: 46-wide cells flush at the edge, so
/// the outer centre is 23 out. Linux rounds: edge pad, then the circle
/// centred in its 34 cell, so the outer centre is 7 + 5 + 12 = 24 out
/// and the pitch is cell + gap = 37.
struct CaptionLayout {
    buttons: usize,
    pitch: f32,
    outer_centre: f32,
}

fn caption_layout(inset: f32) -> Option<CaptionLayout> {
    let mut best: Option<(f32, CaptionLayout)> = None;
    for buttons in 1..=3usize {
        let n = buttons as f32;
        let candidates = [
            (
                CAPTION_BUTTON_WIDTH * n,
                CaptionLayout {
                    buttons,
                    pitch: CAPTION_BUTTON_WIDTH,
                    outer_centre: CAPTION_BUTTON_WIDTH / 2.0,
                },
            ),
            (
                ROUND_PAD + ROUND_CELL * n + ROUND_GAP * (n - 1.0),
                CaptionLayout {
                    buttons,
                    pitch: ROUND_CELL + ROUND_GAP,
                    outer_centre: ROUND_PAD + (ROUND_CELL - ROUND_CIRCLE) / 2.0 + ROUND_CIRCLE / 2.0,
                },
            ),
        ];
        for (predicted, layout) in candidates {
            let drift = (inset - predicted).abs();
            if drift <= CAPTION_INSET_TOLERANCE
                && best.as_ref().is_none_or(|(best_drift, _)| drift < *best_drift)
            {
                best = Some((drift, layout));
            }
        }
    }
    best.map(|(_, layout)| layout)
}

/// Dark pill behind Rune's own-frame caption buttons, whose glyphs are drawn
/// transparent over app content (white in dark mode) and vanish over bright
/// posts. Sized to the glyph cluster the `ChromeInsets` reserve implies
/// (see `caption_layout`), pinned to that corner inside the titlebar band;
/// `None` where no custom frame draws (native decorations, full screen,
/// Android, macOS traffic lights). No handlers: presses resolve through
/// it, and the buttons themselves paint later in Rune's frame, above it,
/// so they keep their presses.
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
    // The pill is the glyph cluster expanded by the same padding on
    // every side: vertically that padding is `(pill_h − glyph)/2`
    // (12 pt in the 44 band, glyphs centred in the band on both
    // layouts), and horizontally the glyph cluster is the outermost
    // glyph centres ±5 pt, so its centre is the pill's centre and the
    // width grows by the same padding twice. The old `width = inset,
    // shifted 6 pt inward` put that centre 6 pt off the glyphs'
    // (Windows 3-button: 24 pt of glyph padding inside, 12 pt outside).
    // An inset no known layout predicts keeps the old sizing as a
    // fallback for whatever Rune draws next.
    let pad = ((pill_h - CAPTION_GLYPH) / 2.0).max(0.0);
    let (pill_w, edge_pin) = match caption_layout(inset) {
        Some(layout) => {
            let span = layout.pitch * (layout.buttons - 1) as f32;
            let glyph_w = CAPTION_GLYPH + span;
            let centre = layout.outer_centre + span / 2.0;
            let width = glyph_w + 2.0 * pad;
            (width, (centre - width / 2.0).max(0.0))
        }
        None => (inset, 6.0),
    };
    let pill = el()
        .key("titlebar-backdrop")
        .w(pill_w)
        .h(pill_h)
        .radius(pill_h / 2.0)
        .fill(theme.card.alpha(0.92))
        .border(1.0, theme.card_border)
        .shadow(2.0, 12.0, Color::BLACK.alpha(0.35))
        .a11y_hidden();
    Some(if at_trailing {
        pill.pin(None, Some(safe_top + top_off), Some(safe_right + edge_pin), None)
    } else {
        pill.pin(Some(safe_left + edge_pin), Some(safe_top + top_off), None, None)
    })
}

/// Shared frosted-glass vibrancy chain for every `backdrop_blur` surface
/// (capsule, detail chips, video bar, tags sheet): the blurred backdrop is
/// desaturated and slightly darkened before the element's translucent fill
/// tints it, so busy colourful tiles recede instead of reading sharp
/// through the tint. Sigma stays per surface; the chain is identical.
pub(crate) const FROST_SATURATION: f32 = 0.75;
pub(crate) const FROST_BRIGHTNESS: f32 = 0.9;

pub(crate) fn frost_blur(enabled: bool, sigma: f32) -> rune::BackdropBlur {
    if !enabled {
        // σ0 is a documented no-op: no blur record, no vibrancy filter;
        // the element's translucent fill draws alone.
        return rune::BackdropBlur::new(0.0);
    }
    rune::BackdropBlur::new(sigma)
        .saturate(FROST_SATURATION)
        .brightness(FROST_BRIGHTNESS)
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

    use super::{FROST_BRIGHTNESS, FROST_SATURATION, caption_backdrop, frost_blur};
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
    fn frost_blur_applies_the_shared_vibrancy_chain() {
        assert_eq!(FROST_SATURATION, 0.75, "pinned frost saturation");
        assert_eq!(FROST_BRIGHTNESS, 0.9, "pinned frost brightness");
        let blur = frost_blur(true, 16.0);
        assert_eq!(blur.sigma(), 16.0);
        assert_eq!(
            blur.matrix(),
            rune::ColorMatrix::saturate(FROST_SATURATION)
                .then(rune::ColorMatrix::brightness(FROST_BRIGHTNESS)),
            "every frosted surface desaturates then darkens the blurred backdrop"
        );
        assert_eq!(frost_blur(true, 20.0).sigma(), 20.0, "sigma stays per surface");
        let off = frost_blur(false, 16.0);
        assert_eq!(off.sigma(), 0.0, "the toggle off drops the blur record");
        assert_eq!(
            off.matrix(),
            rune::ColorMatrix::IDENTITY,
            "the toggle off discards the vibrancy chain with the blur"
        );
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
            (rect[0] - 1148.0).abs() <= 0.5
                && (rect[1] - 5.0).abs() <= 0.5
                && (rect[2] - 126.0).abs() <= 0.5
                && (rect[3] - 34.0).abs() <= 0.5,
            "pill is the glyph cluster plus 12 pt a side: {rect:?}"
        );
        // Every glyph centre (23/69/115 pt in from the right edge) lands
        // inside the pill, clear of its rounded ends.
        for from_right in [23.0, 69.0, 115.0] {
            let gx = 1280.0 - from_right;
            assert!(
                gx > rect[0] && gx < rect[0] + rect[2],
                "glyph at {gx} inside the pill: {rect:?}"
            );
        }
        // The glyph ink spans 18..120 pt from the right edge; the pill
        // spans 6..132. Equal 12 pt padding on both sides, and the
        // same 12 pt vertically (glyphs 17..27 in the band, pill 5..39)
        // — the cluster is optically centred in the pill.
        let pill_right_from_edge = 1280.0 - (rect[0] + rect[2]);
        let pill_left_from_edge = 1280.0 - rect[0];
        assert!(
            (18.0 - pill_right_from_edge - 12.0).abs() <= 0.5
                && (pill_left_from_edge - 120.0 - 12.0).abs() <= 0.5,
            "12 pt of padding each side of the glyphs: {rect:?}"
        );
        assert!(
            (17.0 - rect[1] - 12.0).abs() <= 0.5
                && (rect[1] + rect[3] - 27.0 - 12.0).abs() <= 0.5,
            "12 pt of padding above and below the glyphs: {rect:?}"
        );
    }

    #[test]
    fn caption_layout_derives_each_row_from_its_inset() {
        use super::caption_layout;
        let windows = caption_layout(138.0).expect("the Windows row");
        assert_eq!((windows.buttons, windows.pitch, windows.outer_centre), (3, 46.0, 23.0));
        let windows_one = caption_layout(46.0).expect("a lone Windows close button");
        assert_eq!(windows_one.buttons, 1);
        let linux = caption_layout(115.0).expect("the Linux round row");
        assert_eq!((linux.buttons, linux.pitch, linux.outer_centre), (3, 37.0, 24.0));
        assert_eq!(caption_layout(78.0).expect("two round buttons").buttons, 2);
        assert_eq!(caption_layout(41.0).expect("a lone round close").buttons, 1);
        // Pixel-snapped totals on fractional scales stay within tolerance.
        assert_eq!(caption_layout(116.0).expect("snapped round row").buttons, 3);
        assert!(caption_layout(200.0).is_none(), "no known row is 200 wide");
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
            (rect[0] - 7.0).abs() <= 0.5
                && (rect[1] - 5.0).abs() <= 0.5
                && (rect[2] - 108.0).abs() <= 0.5
                && (rect[3] - 34.0).abs() <= 0.5,
            "pill mirrors to the left corner as the round glyphs plus 12 pt a side: {rect:?}"
        );
        // Round glyph centres sit 24/61/98 pt from the leading edge;
        // their ink spans 19..103 and the pill 7..115 — 12 pt a side,
        // the cluster centred in the pill (and 12 pt above/below).
        let pill_right = rect[0] + rect[2];
        assert!(
            (19.0 - rect[0] - 12.0).abs() <= 0.5 && (pill_right - 103.0 - 12.0).abs() <= 0.5,
            "12 pt of padding each side of the glyphs: {rect:?}"
        );
        for centre in [24.0, 61.0, 98.0] {
            assert!(
                centre > rect[0] && centre < pill_right,
                "glyph centre {centre} inside the pill: {rect:?}"
            );
        }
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
