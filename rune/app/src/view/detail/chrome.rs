//! Detail chrome: back, counter, pager arrows, tags button and video controls.

use std::rc::Rc;

use rune::tok::{self, type_};
use rune::{Curve, Drag, Easing, El, Phase, Transition, Tx, col, el, row, text};

use crate::state::{
    DigitRoll, Shell, TimeLabelFormat, VideoState, format_time_pair, time_label_format,
};
use crate::view::controls::{
    action_chip, caption_backdrop, compact_slider_control, frost_blur, icon_chip, icon_text,
    icon_text_chip, icons, loading_spinner,
};

const EDGE: f32 = 12.0;
const COUNTER_W: f32 = 92.0;
/// Frosted glass on the detail chips (back, counter, prev/next, tags):
/// consecutive siblings, so their blur records batch into one pass under
/// Rune's compact union copy. σ16 with the shared vibrancy chain
/// (`controls::frost_blur`) — the old σ10 left full-saturation photo
/// shapes readable through the tint. Same pyramid level bucket as σ10
/// (7 passes desktop, 9 at phone scale 2.4), so the stronger frost is
/// free in pass count. The caption pill ahead of them and the video seek
/// track stay plain. Under reduced transparency the blur is skipped and
/// the translucent fills draw alone.
const CHIP_BLUR_SIGMA: f32 = 16.0;
const CHIP_FILL_ALPHA: f32 = 0.62;
/// The video scrim-bar only: chips on the bar keep their plain fills, so
/// no second blur record is forced inside the bar. σ16 like the chips
/// (was 12): same pass buckets on both scales, and the moving backdrop
/// behind the bar needs the stronger melt to stop distracting.
const VIDEO_BAR_BLUR_SIGMA: f32 = 16.0;
const VIDEO_BAR_FILL_ALPHA: f32 = 0.45;

fn leading_x(leading: f32) -> f32 {
    EDGE + leading
}

fn trailing_x(width: f32, trailing: f32, element_w: f32) -> f32 {
    (width - trailing - element_w - EDGE).max(EDGE)
}

fn video_status(state: &VideoState, buffering: bool) -> String {
    match state {
        VideoState::Idle => "video".to_owned(),
        VideoState::Opening { .. } => "loading video…".to_owned(),
        VideoState::Playing if buffering => "buffering…".to_owned(),
        VideoState::Playing => "playing".to_owned(),
        VideoState::Paused => "paused".to_owned(),
        VideoState::Ended => "ended".to_owned(),
        VideoState::Failed { message } => format!("failed · {message}"),
    }
}

/// Played, cached-ahead and rest fractions of the seek track. `buffered`
/// behind the playhead adds nothing.
fn seek_extents(position: f64, buffered: f64, duration: f64) -> (f32, f32, f32) {
    if duration <= 0.0 {
        return (0.0, 0.0, 1.0);
    }
    let played = (position / duration).clamp(0.0, 1.0) as f32;
    let cached = (buffered / duration).clamp(played as f64, 1.0) as f32;
    (played, (cached - played).max(0.0), (1.0 - cached).max(0.0))
}

/// One odometer digit cell: a clipped, line-height window over a column
/// of glyphs ordered `9, 0..9, 0`, shifted by the roll's continuous
/// position so ±1 steps (including the 9→0 carry and 0→9 borrow) roll
/// through the duplicate end rows. Blank leading places render a plain
/// space at mono advance width, matching the old padded text. The mono
/// family keeps every digit (and the blank) the same advance width in
/// every state, so columns never jitter horizontally.
fn digit_cell(roll: &DigitRoll, key: String, theme: &tok::Theme) -> El {
    let font = type_::MONO_CAPTION.mono();
    let height = type_::MONO_CAPTION.line_px();
    match roll.digit {
        None => el()
            .key(key)
            .h(height)
            .center()
            .a11y_hidden()
            .child(text(" ").font(font).color(theme.text_secondary)),
        Some(_) => {
            let mut column = col().offset(0.0, -(roll.pos + 1.0) * height);
            for digit in [9u8, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 0] {
                column = column.child(
                    el().h(height)
                        .center()
                        .a11y_hidden()
                        .child(
                            text(digit.to_string())
                                .font(font)
                                .color(theme.text_secondary),
                        ),
                );
            }
            el().key(key)
                .h(height)
                .clip_soft(0.0)
                .a11y_hidden()
                .child(column)
        }
    }
}

/// One side (elapsed or total) of the rolling time label. In the
/// tenths format the integer digit cells run most-significant first,
/// then the point and the tenths cell; place indices run from the
/// right (1 = ones … 0 = tenths) so cells keep their identity when a
/// new leading place appears at 10/100/… seconds. In the whole-seconds
/// format the places are seconds ones/tens (0/1) behind a colon and
/// minutes ones and up (2, 3, …) ahead of it, blank-padded to the
/// widest minute place either side carries.
fn time_side(
    rolls: &[DigitRoll],
    prefix: &str,
    theme: &tok::Theme,
    format: TimeLabelFormat,
    top: usize,
) -> El {
    let font = type_::MONO_CAPTION.mono();
    let mut side = row().key(prefix.to_owned()).gap(0.0).items_center();
    match format {
        TimeLabelFormat::Tenths => {
            for index in (1..=top).rev() {
                side = side.child(digit_cell(
                    &rolls[index],
                    format!("{prefix}-{index}"),
                    theme,
                ));
            }
            side = side.child(
                text(".")
                    .key(format!("{prefix}-point"))
                    .font(font)
                    .color(theme.text_secondary),
            );
            side = side.child(digit_cell(&rolls[0], format!("{prefix}-0"), theme));
        }
        TimeLabelFormat::MinutesSeconds => {
            for index in (2..=top).rev() {
                side = side.child(digit_cell(
                    &rolls[index],
                    format!("{prefix}-{index}"),
                    theme,
                ));
            }
            side = side
                .child(
                    text(":")
                        .key(format!("{prefix}-colon"))
                        .font(font)
                        .color(theme.text_secondary),
                )
                .child(digit_cell(&rolls[1], format!("{prefix}-1"), theme))
                .child(digit_cell(&rolls[0], format!("{prefix}-0"), theme));
        }
    }
    side
}

fn video_time_label(shell: &Shell, theme: &tok::Theme) -> El {
    let format = time_label_format(shell.detail.video_duration.max(0.0));
    // Both sides render to the same top place (the widest either side
    // carries, with the format's floor: three integer places in the
    // tenths format, matching the old `{:5.1}` padding), so the point
    // / colon and the seconds columns stay aligned as the elapsed side
    // grows into places the total already occupies.
    let floor = match format {
        TimeLabelFormat::Tenths => 3,
        TimeLabelFormat::MinutesSeconds => 2,
    };
    let top = [shell.detail.elapsed_rolls, shell.detail.total_rolls]
        .iter()
        .map(|rolls| {
            (floor..rolls.len())
                .rev()
                .find(|&index| rolls[index].digit.is_some())
                .unwrap_or(floor)
        })
        .max()
        .unwrap_or(floor)
        .min(shell.detail.elapsed_rolls.len() - 1);
    row()
        .key("video-time")
        .gap(0.0)
        .items_center()
        .child(time_side(
            &shell.detail.elapsed_rolls,
            "video-time-elapsed",
            theme,
            format,
            top,
        ))
        .child(
            text(" / ")
                .font(type_::MONO_CAPTION.mono())
                .color(theme.text_secondary),
        )
        .child(time_side(
            &shell.detail.total_rolls,
            "video-time-total",
            theme,
            format,
            top,
        ))
}

fn speed_label(speed: f64) -> String {
    if (speed.fract()).abs() < 0.01 {
        format!("{}×", speed.round() as i32)
    } else {
        format!("{speed:.1}×")
    }
}

/// The buffering-stall chip: centred just above where the seek track
/// sits. It is media state, not chrome — mounted independently of
/// chrome visibility (a stall while chrome is auto-hidden must still
/// say so, and the frozen seek fill is off-screen then), with the same
/// opacity transition the chrome mapping applies (applied here too so
/// the chrome-hidden early return fades it the same way). Handlerless:
/// presses pass through to the detail area beneath.
fn buffering_chip(shell: &Shell, theme: &tok::Theme, safe: [f32; 4]) -> El {
    let [safe_top, safe_right, safe_bottom, safe_left] = safe;
    let content_width = (shell.detail.width - safe_left - safe_right).max(1.0);
    let content_height = (shell.detail.height - safe_top - safe_bottom).max(1.0);
    const CHIP_W: f32 = 140.0;
    const CHIP_H: f32 = 28.0;
    let x = safe_left + ((content_width - CHIP_W) * 0.5).max(0.0);
    let y = safe_top + (content_height - CHIP_H - 84.0).max(EDGE);
    el().key("video-buffering")
        .label("Buffering")
        .absolute(x, y)
        .size(CHIP_W, CHIP_H)
        .center()
        .radius(CHIP_H / 2.0)
        .fill(theme.card.alpha(0.85))
        .transition(Transition::opacity())
        .transition_opacity_motion(
            Curve::tween(0.15, Easing::EASE_OUT),
            Curve::tween(0.12, Easing::EASE_IN),
        )
        .child(
            row()
                .gap(6.0)
                .items_center()
                .child(loading_spinner(theme.text))
                .child(
                    text("Buffering…")
                        .font(type_::LABEL)
                        .color(theme.text)
                        .a11y_hidden(),
                ),
        )
}

pub(crate) fn detail_chrome(shell: &Shell, theme: &tok::Theme, safe: [f32; 4]) -> Vec<El> {
    let count = shell.post_count();
    let [safe_top, safe_right, safe_bottom, safe_left] = safe;
    let mut chrome = Vec::new();
    // Behind the caption buttons, under every chrome chip below. In detail
    // it follows the unified chrome visibility (true clean view): mounted
    // only while chrome is shown, so the shared opacity transition below
    // fades it out with the rest instead of popping. The caption glyphs
    // Rune draws itself stay mounted regardless — over bright content they
    // go faint without the pill, which is accepted. Grid keeps its pill
    // unconditionally (see `view::view`).
    if shell.detail.chrome_visible
        && let Some(backdrop) = caption_backdrop(
            theme,
            safe,
            shell.ui.chrome_leading.get(),
            shell.ui.chrome_trailing.get(),
            shell.ui.chrome_height.get(),
        )
    {
        chrome.push(backdrop);
    }
    if shell.detail.buffering
        && matches!(shell.detail.video_state, VideoState::Playing)
        && shell.current_video_id().is_some()
    {
        chrome.push(buffering_chip(shell, theme, safe));
    }
    if count == 0 || !shell.detail.chrome_visible {
        return chrome;
    }
    let content_width = (shell.detail.width - safe_left - safe_right).max(1.0);
    let content_height = (shell.detail.height - safe_top - safe_bottom).max(1.0);
    let leading = shell.ui.chrome_leading.get();
    let trailing = shell.ui.chrome_trailing.get();
    // Reversed (thumb-reach) layout: back/tags anchor to the bottom strip
    // instead of the top; the counter stays top-right as information.
    let reversed = shell.bottom_ui();
    let frosted_glass = shell.frosted_glass();
    // On video posts the bottom bar owns the lowest strip; tags floats above
    // the seek track instead of overlapping the play chip.
    let tags_bottom = if shell.current_video_id().is_some() {
        114.0
    } else {
        46.0
    };
    let back = el()
        .key("detail-back")
        .role("button")
        .label("Back to grid")
        .focusable(true)
        .absolute(
            safe_left + leading_x(leading),
            if reversed {
                safe_top + (content_height - tags_bottom).max(EDGE)
            } else {
                safe_top + EDGE
            },
        )
        .h(34.0)
        .px(12.0)
        .center()
        .radius(8.0)
        .backdrop_blur(frost_blur(frosted_glass, CHIP_BLUR_SIGMA))
        .fill(theme.card.alpha(CHIP_FILL_ALPHA))
        .cursor(rune::Cursor::Pointer)
        .on_press(|s: &mut Shell, tx: &mut Tx| s.close_detail_at(tx.clock()))
        .child(
            row()
                .gap(4.0)
                .items_center()
                .child(icon_text(icons::CHEVRON_LEFT, 16.0, theme.text))
                .child(text("grid").font(type_::LABEL).color(theme.text)),
        );
    chrome.push(back);
    let counter = text(format!("{} / {count}", shell.detail.index + 1))
        .font(type_::LABEL)
        .color(theme.text);
    chrome.push(
        row()
            .key("detail-counter")
            .absolute(
                safe_left + trailing_x(content_width, trailing, COUNTER_W).max(leading_x(leading)),
                safe_top + EDGE,
            )
            .w(COUNTER_W)
            .justify_center()
            .px(8.0)
            .py(4.0)
            .radius(6.0)
            .backdrop_blur(frost_blur(frosted_glass, CHIP_BLUR_SIGMA))
            .fill(theme.card.alpha(CHIP_FILL_ALPHA))
            .child(counter),
    );
    // Prev/next chevrons are desktop affordances; on mobile the swipe pager
    // is strictly better and the buttons just cover the media.
    if count > 1 && !cfg!(target_os = "android") {
        chrome.push(
            el().key("detail-prev")
                .role("button")
                .label("Previous post")
                .focusable(true)
                .absolute(
                    safe_left + leading_x(leading),
                    safe_top + (content_height * 0.5 - 22.0).max(EDGE),
                )
                .size(40.0, 44.0)
                .center()
                .radius(8.0)
                .backdrop_blur(frost_blur(frosted_glass, CHIP_BLUR_SIGMA))
                .fill(theme.card.alpha(CHIP_FILL_ALPHA))
                .on_press(|s: &mut Shell| s.step_detail(-1))
                .child(icon_text(icons::CHEVRON_LEFT, 22.0, theme.text)),
        );
        chrome.push(
            el().key("detail-next")
                .role("button")
                .label("Next post")
                .focusable(true)
                .absolute(
                    // Mid-height chrome hugs the right edge; the titlebar
                    // trailing reserve only applies to the top counter.
                    safe_left + trailing_x(content_width, 0.0, 40.0),
                    safe_top + (content_height * 0.5 - 22.0).max(EDGE),
                )
                .size(40.0, 44.0)
                .center()
                .radius(8.0)
                .backdrop_blur(frost_blur(frosted_glass, CHIP_BLUR_SIGMA))
                .fill(theme.card.alpha(CHIP_FILL_ALPHA))
                .on_press(|s: &mut Shell| s.step_detail(1))
                .child(icon_text(icons::CHEVRON_RIGHT, 22.0, theme.text)),
        );
    }
    chrome.push(
        el().key("detail-tags")
            .role("button")
            .label("Tags")
            .focusable(true)
            .absolute(
                if reversed {
                    safe_left + trailing_x(content_width, 0.0, 72.0)
                } else {
                    safe_left + leading_x(leading)
                },
                safe_top + (content_height - tags_bottom).max(EDGE),
            )
            .h(34.0)
            .px(12.0)
            .center()
            .radius(8.0)
            .backdrop_blur(frost_blur(frosted_glass, CHIP_BLUR_SIGMA))
            .fill(theme.card.alpha(CHIP_FILL_ALPHA))
            .cursor(rune::Cursor::Pointer)
            .on_press(|s: &mut Shell| {
                s.detail.sheet = !s.detail.sheet;
                // The tag menu belongs to the sheet it opened from.
                s.detail.tag_menu = None;
                s.note_video_activity();
            })
            .child(
                row()
                    .gap(6.0)
                    .items_center()
                    .child(icon_text(icons::TAG, 15.0, theme.text))
                    .child(text("tags").font(type_::LABEL).color(theme.text)),
            ),
    );
    if shell.current_video_id().is_some() {
        let settings = shell
            .model()
            .map(|model| {
                model
                    .settings
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone()
            })
            .unwrap_or_default();
        let state = &shell.detail.video_state;
        let duration = shell.detail.video_duration.max(0.0);
        // Extrapolated between samples while playing, exact while
        // scrubbing/paused (see `Shell::video_display_position`).
        let position = shell
            .video_display_position(shell.ui.now)
            .clamp(0.0, duration.max(0.0));
        let has_session = shell.detail.video.is_some();
        let status = if let VideoState::Failed { message } = state {
            shell
                .detail
                .video_error
                .as_ref()
                .map(|masked| format!("failed · {masked}"))
                .unwrap_or_else(|| format!("failed · {message}"))
        } else {
            video_status(state, shell.detail.buffering)
        };
        let bar_w = (content_width - 2.0 * EDGE).max(200.0);
        let bar_left = safe_left + EDGE;
        {
            if duration > 0.0
                && matches!(
                    state,
                    VideoState::Playing | VideoState::Paused | VideoState::Ended
                )
            {
                let buffered = shell.detail.video_buffered;
                let (played, cached, rest) = seek_extents(position, buffered, duration);
                let track = row()
                    .w_full()
                    .h(5.0)
                    .radius(3.0)
                    .clip_rounded(3.0)
                    .fill(theme.control_track)
                    .a11y_hidden()
                    .child(
                        el().grow(played.max(0.0001))
                            .h_full()
                            .fill(tok::accent(0, true)),
                    )
                    .child(
                        el().grow(cached.max(0.0001))
                            .h_full()
                            .fill(theme.text_secondary.alpha(0.35)),
                    )
                    .child(el().grow(rest.max(0.0001)).h_full());
                chrome.push(
                    el().key("video-seek")
                        .role("slider")
                        .label("Playback position")
                        .range_value(position, 0.0, duration.max(1e-6))
                        .range_step(5.0)
                        .a11y_value(format_time_pair(position, duration))
                        .focusable(true)
                        .keyboard_focus_only()
                        .absolute(bar_left, safe_top + (content_height - 72.0).max(EDGE))
                        .w(bar_w)
                        .h(16.0)
                        .items_center()
                        .on_step(|s: &mut Shell, steps: i32, _tx: &mut Tx| {
                            s.seek_video(f64::from(steps) * 5.0);
                        })
                        .on_step_limit(|s: &mut Shell, to_max: bool, _tx: &mut Tx| {
                            let duration = s.detail.video_duration.max(0.0);
                            s.seek_video_to(if to_max { duration } else { 0.0 });
                        })
                        .on_set_value(|s: &mut Shell, value: f64, _tx: &mut Tx| {
                            s.seek_video_to(value);
                        })
                        .on_drag(|s: &mut Shell, drag: &mut Drag, tx: &mut Tx| {
                            let width = drag.w;
                            if width <= 0.0 {
                                return;
                            }
                            let duration = s.detail.video_duration.max(0.0);
                            let to_time =
                                |x: f32| f64::from((x / width).clamp(0.0, 1.0)) * duration;
                            match drag.phase {
                                Phase::Down => {
                                    s.detail.video_scrubbing = true;
                                    drag.data = s.detail.video_position as f32;
                                    s.seek_video_to(to_time(drag.x));
                                }
                                Phase::Move => {
                                    s.seek_video_to(to_time(drag.x));
                                    tx.instant();
                                }
                                Phase::Up => {
                                    let target = if drag.cancelled() {
                                        f64::from(drag.data)
                                    } else {
                                        to_time(drag.x)
                                    };
                                    s.seek_video_to(target);
                                    s.detail.video_scrubbing = false;
                                    s.detail.video_sampled_at = tx.clock();
                                    s.detail.video_display_tick_at = 0.0;
                                }
                            }
                        })
                        .child(track)
                        .child(
                            el().absolute(
                                (played * bar_w - 6.0).clamp(0.0, (bar_w - 12.0).max(0.0)),
                                2.0,
                            )
                            .size(12.0, 12.0)
                            .radius(6.0)
                            .fill(tok::accent(0, true))
                            .a11y_hidden(),
                        ),
                );
            }
            let mut controls = row()
                .key("video-controls")
                .absolute(bar_left, safe_top + (content_height - 47.0).max(EDGE))
                .w(bar_w)
                .h(40.0)
                .gap(8.0)
                .items_center();
            // Buffering is not an in-bar status: the stall chip above
            // the seek track carries it (also with chrome hidden), and
            // the time label below stays, frozen at the stall point.
            let show_status = matches!(
                state,
                VideoState::Opening { .. } | VideoState::Failed { .. } | VideoState::Ended
            );
            if show_status {
                controls = controls.child(
                    text(status)
                        .key("video-status")
                        .font(type_::MONO_CAPTION)
                        .color(theme.text_secondary),
                );
            }
            match state {
                VideoState::Failed { .. } => {
                    controls = controls.child(icon_text_chip(
                        "video-retry",
                        icons::REFRESH_CCW,
                        "retry",
                        false,
                        theme,
                        |s: &mut Shell| s.retry_video(),
                    ));
                }
                VideoState::Ended => {
                    controls = controls.child(icon_text_chip(
                        "video-replay",
                        icons::ROTATE_CCW,
                        "replay",
                        false,
                        theme,
                        |s: &mut Shell| s.replay_video(),
                    ));
                    controls =
                        controls.child(video_time_label(shell, theme));
                }
                VideoState::Playing | VideoState::Paused if has_session => {
                    let paused = matches!(state, VideoState::Paused);
                    controls = controls
                        .child(icon_chip(
                            "video-play",
                            if paused { icons::PLAY } else { icons::PAUSE },
                            if paused { "Play" } else { "Pause" },
                            false,
                            theme,
                            |s: &mut Shell| s.toggle_video_pause(),
                        ))
                        .child(icon_chip(
                            "video-back10",
                            icons::REWIND,
                            "Back 10 seconds",
                            false,
                            theme,
                            |s| s.seek_video(-10.0),
                        ))
                        .child(icon_chip(
                            "video-fwd10",
                            icons::FAST_FORWARD,
                            "Forward 10 seconds",
                            false,
                            theme,
                            |s| s.seek_video(10.0),
                        ))
                        .child(icon_chip(
                            "video-mute",
                            if settings.video_muted {
                                icons::VOLUME_OFF
                            } else {
                                icons::VOLUME_ON
                            },
                            if settings.video_muted {
                                "Unmute"
                            } else {
                                "Mute"
                            },
                            settings.video_muted,
                            theme,
                            |s| s.toggle_video_mute(),
                        ))
                        .child(compact_slider_control(
                            "video-volume",
                            "Volume",
                            settings.video_volume as f32,
                            0.0,
                            100.0,
                            1.0,
                            &format!("{}%", settings.video_volume),
                            theme,
                            80.0,
                            Rc::new(|s: &mut Shell, value: f32| s.set_video_volume(value)),
                        ))
                        .child(video_time_label(shell, theme));
                }
                _ => {}
            }
            if matches!(state, VideoState::Playing | VideoState::Paused) {
                controls = controls.child(el().grow(1.0).h_full());
                if has_session {
                    controls = controls
                        .child(icon_chip(
                            "video-loop",
                            icons::REPEAT,
                            "Loop",
                            settings.video_loop,
                            theme,
                            |s| s.toggle_video_loop(),
                        ))
                        .child(action_chip(
                            "video-speed",
                            &speed_label(shell.detail.video_speed),
                            (shell.detail.video_speed - 1.0).abs() > 0.01,
                            theme,
                            |s| s.cycle_video_speed(),
                        ));
                }
                controls = controls.child(
                    el().key("video-fullscreen")
                        .role("button")
                        .label("Toggle fullscreen")
                        .checked(shell.detail.video_fullscreen)
                        .focusable(true)
                        .keyboard_focus_only()
                        .h(30.0)
                        .px(10.0)
                        .center()
                        .radius(7.0)
                        .fill(if shell.detail.video_fullscreen {
                            tok::accent(0, true)
                        } else {
                            theme.control_track
                        })
                        .on_press(|s: &mut Shell, tx: &mut Tx| {
                            s.toggle_video_fullscreen(tx)
                        })
                        .child(icon_text(
                            if shell.detail.video_fullscreen {
                                icons::MINIMIZE
                            } else {
                                icons::MAXIMIZE
                            },
                            16.0,
                            if shell.detail.video_fullscreen {
                                theme.bg
                            } else {
                                theme.text
                            },
                        )),
                );
            }
            chrome.push(
                el().key("video-scrim")
                    .absolute(safe_left, safe_top + (content_height - 54.0).max(EDGE))
                    .w(content_width)
                    .h(54.0)
                    .backdrop_blur(frost_blur(frosted_glass, VIDEO_BAR_BLUR_SIGMA))
                    .fill(theme.bg.alpha(VIDEO_BAR_FILL_ALPHA))
                    .a11y_hidden(),
            );
            chrome.push(controls);
        }
    }
    // Unified fade for every chrome element: short enter/exit opacity tweens
    // instead of pop-in/out when the tap toggle or auto-hide fires. The
    // explicit opacity transition is the presence track the opacity-motion
    // curves override; poll commits that flip visibility ask `Tx::animated`
    // so the exit actually plays instead of unmounting at once.
    chrome
        .into_iter()
        .map(|el| {
            el.transition(Transition::opacity()).transition_opacity_motion(
                Curve::tween(0.15, Easing::EASE_OUT),
                Curve::tween(0.12, Easing::EASE_IN),
            )
        })
        .collect()
}

/// Transient feedback pill for a video double-tap (−10s / pause / play /
/// +10s), centred over the media. Rendered independently of chrome
/// visibility — a double-tap while chrome is hidden still shows it. It
/// carries no input handlers, so presses resolve through to the detail
/// area beneath it. Poll clears it after its visible window; the exit
/// fade plays from the transition.
pub(crate) fn detail_feedback(shell: &Shell, theme: &tok::Theme, safe: [f32; 4]) -> Option<El> {
    let code = shell.detail_feedback_kind_code()?;
    let (icon, label) = match code {
        0 => (icons::REWIND, "-10s"),
        1 => (icons::FAST_FORWARD, "+10s"),
        2 => (icons::PAUSE, "Paused"),
        _ => (icons::PLAY, "Playing"),
    };
    let [safe_top, safe_right, safe_bottom, safe_left] = safe;
    let content_width = (shell.detail.width - safe_left - safe_right).max(1.0);
    let content_height = (shell.detail.height - safe_top - safe_bottom).max(1.0);
    const PILL_W: f32 = 150.0;
    const PILL_H: f32 = 64.0;
    let x = safe_left + ((content_width - PILL_W) * 0.5).max(0.0);
    let y = safe_top + ((content_height - PILL_H) * 0.5).max(0.0);
    // Reduced motion: a plain opacity fade, no scale travel.
    let transition = if shell.ui.reduced_motion.get() {
        Transition::opacity()
    } else {
        Transition::opacity().combined(Transition::scale(0.85))
    };
    Some(
        el().key(format!("detail-feedback-{}", shell.toast_seq()))
            .absolute(x, y)
            .size(PILL_W, PILL_H)
            .center()
            .radius(16.0)
            .fill(theme.card)
            .a11y_hidden()
            .transition(transition)
            .transition_opacity_motion(
                Curve::tween(0.12, Easing::EASE_OUT),
                Curve::tween(0.18, Easing::EASE_IN),
            )
            .child(
                row()
                    .gap(8.0)
                    .items_center()
                    .child(icon_text(icon, 26.0, theme.text))
                    .child(text(label).font(type_::TITLE).color(theme.text)),
            ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Page;
    use crate::tests::TestEnv;
    use crate::view::view;
    use rune::{Env, Runtime, col};
    use serde_json::Value;

    fn chrome_stage(shell: &Shell, _cx: &mut rune::Cx<Shell>) -> El {
        let theme = tok::theme(true);
        let mut root = col()
            .key("chrome-stage")
            .size(shell.detail.width, shell.detail.height);
        for element in detail_chrome(shell, &theme, [0.0; 4]) {
            root = root.child(element);
        }
        root
    }

    #[test]
    fn detail_counter_clears_chrome_insets() {
        let env = TestEnv::new("detail-chrome-insets");
        let mut shell = env.shell_with_posts(20);
        shell.page = Page::Detail;
        shell.detail.index = 0;
        shell.detail.width = 1280.0;
        shell.detail.height = 800.0;
        shell.ui.chrome_leading.set(40.0);
        shell.ui.chrome_trailing.set(80.0);
        let mut rt = Runtime::new(shell, chrome_stage, (1280.0, 800.0), Env::new(true, 1.0));
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);

        let (counter, _) = rt
            .presented("detail-counter")
            .expect("the counter is mounted");
        assert!(
            counter[0] >= 80.0,
            "the counter starts clear of the trailing buttons: {counter:?}"
        );
        assert!(
            counter[0] + counter[2] <= 1280.0 - 80.0 + 0.5,
            "the counter ends clear of the trailing buttons: {counter:?}"
        );
        let (back, _) = rt.presented("detail-back").expect("back is mounted");
        assert!(
            back[0] >= 40.0,
            "back starts clear of the leading buttons: {back:?}"
        );
        let (next, _) = rt.presented("detail-next").expect("next is mounted");
        assert!(
            (next[0] + next[2] - (1280.0 - EDGE)).abs() <= 0.5,
            "next hugs the right edge (the trailing reserve is top-only): {next:?}"
        );
    }

    #[cfg(not(any(target_os = "android", target_os = "macos")))]
    #[test]
    fn detail_backdrop_follows_chrome_visibility() {
        let env = TestEnv::new("detail-backdrop-follows-chrome");
        let mut shell = env.shell_with_posts(20);
        shell.page = Page::Detail;
        shell.detail.index = 0;
        shell.detail.width = 1280.0;
        shell.detail.height = 800.0;
        shell.ui.chrome_trailing.set(138.0);
        shell.ui.chrome_height.set(44.0);
        assert!(shell.detail.chrome_visible, "chrome starts shown");
        let mut rt = Runtime::new(shell, chrome_stage, (1280.0, 800.0), Env::new(true, 1.0));
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);

        let (backdrop, _) = rt
            .presented("titlebar-backdrop")
            .expect("the caption backdrop is mounted with shown chrome");
        assert!(
            (backdrop[0] - 1148.0).abs() <= 0.5
                && (backdrop[1] - 5.0).abs() <= 0.5
                && (backdrop[2] - 126.0).abs() <= 0.5
                && (backdrop[3] - 34.0).abs() <= 0.5,
            "the backdrop keeps its place behind the window controls: {backdrop:?}"
        );

        // Hiding chrome fades the pill out with it (shared opacity exit),
        // then unmounts it — a true clean view in detail.
        rt.update(|shell, _| shell.set_detail_chrome_visible(false));
        for _ in 0..3 {
            rt.frame(1.0 / 60.0);
        }
        let exiting = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("titlebar-backdrop"))
            .expect("the backdrop stays mounted while its exit fade plays");
        assert!(exiting.exiting, "the backdrop is exiting, not popped");
        assert!(
            exiting.opacity < 0.99,
            "the backdrop exit fade is under way, opacity {}",
            exiting.opacity
        );
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        assert!(
            rt.presented("titlebar-backdrop").is_none(),
            "the backdrop unmounts once hidden chrome settles"
        );
        assert!(
            rt.presented("detail-counter").is_none(),
            "the counter hides with the chrome"
        );

        // A stage that starts hidden never mounts the pill.
        let env = TestEnv::new("detail-backdrop-hidden-chrome");
        let mut shell = env.shell_with_posts(20);
        shell.page = Page::Detail;
        shell.detail.index = 0;
        shell.detail.width = 1280.0;
        shell.detail.height = 800.0;
        shell.ui.chrome_trailing.set(138.0);
        shell.ui.chrome_height.set(44.0);
        shell.detail.chrome_visible = false;
        let mut rt = Runtime::new(shell, chrome_stage, (1280.0, 800.0), Env::new(true, 1.0));
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        assert!(
            rt.presented("titlebar-backdrop").is_none(),
            "no pill while detail chrome is hidden"
        );
        assert!(
            rt.presented("detail-counter").is_none(),
            "the counter itself hides with the chrome"
        );
    }

    #[test]
    fn detail_counter_stays_visible_at_a_narrow_width() {
        let env = TestEnv::new("detail-chrome-narrow");
        let mut shell = env.shell_with_posts(20);
        shell.page = Page::Detail;
        shell.detail.index = 0;
        shell.detail.width = 360.0;
        shell.detail.height = 800.0;
        shell.ui.chrome_leading.set(40.0);
        shell.ui.chrome_trailing.set(80.0);
        let mut rt = Runtime::new(shell, chrome_stage, (360.0, 800.0), Env::new(true, 1.0));
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        let (counter, _) = rt
            .presented("detail-counter")
            .expect("the counter is mounted");
        assert!(
            counter[0] >= 80.0 && counter[0] + counter[2] <= 360.5,
            "the counter stays visible at a narrow width: {counter:?}"
        );
    }

    fn find_a11y<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
        if value["key"] == key {
            return Some(value);
        }
        value["children"]
            .as_array()?
            .iter()
            .find_map(|child| find_a11y(child, key))
    }

    fn video_shell(name: &str, state: VideoState) -> (rune::Runtime<Shell>, serde_json::Value) {
        let env = TestEnv::new(name);
        let mut shell = env.shell_with_posts(20);
        let (index, id) = {
            let tiles = shell.grid.tiles.borrow();
            tiles
                .iter()
                .enumerate()
                .find(|(_, tile)| tile.video)
                .map(|(index, tile)| (index, tile.id))
                .expect("fixture video")
        };
        shell.page = Page::Detail;
        shell.detail.index = index;
        shell.detail.pager.set_count(shell.post_count());
        shell.detail.video_state = state;
        shell.detail.video_request = Some((id, 8));
        shell.detail.video_position = 1.0;
        shell.detail.video_duration = 3.0;
        shell.detail.video_ui_text = "  1.0 /   3.0".to_owned();
        let mut rt = Runtime::new(shell, view, (1280.0, 800.0), Env::new(true, 1.0));
        rt.frame(0.0);
        let tree = rt.accessibility_json();
        (rt, tree)
    }

    #[test]
    fn video_chrome_exposes_the_scrub_slider() {
        let (rt, tree) = video_shell("video-chrome-slider", VideoState::Paused);
        let scrub = find_a11y(&tree, "video-seek").expect("scrub bar in the a11y tree");
        assert_eq!(scrub["role"], "slider");
        assert_eq!(scrub["name"], "Playback position");
        assert_eq!(scrub["range"], serde_json::json!([1.0, 0.0, 3.0, 5.0]));
        assert_eq!(scrub["value"], "1.0 / 3.0");
        assert!(rt.find("video-controls").is_some());
        assert!(rt.find("video-retry").is_none());
    }

    #[test]
    fn video_chrome_exposes_fullscreen_toggle() {
        let (rt, tree) = video_shell("video-chrome-fullscreen", VideoState::Paused);
        assert!(find_a11y(&tree, "video-fullscreen").is_some(), "fullscreen chip");
        assert!(rt.find("video-fullscreen").is_some());
    }

    #[test]
    fn video_failure_shows_a_masked_retry_chip() {
        let (_rt, tree) = video_shell(
            "video-chrome-failed",
            VideoState::Failed {
                message: "video playback failed".to_owned(),
            },
        );
        assert!(find_a11y(&tree, "video-retry").is_some(), "retry chip");
        assert!(find_a11y(&tree, "video-seek").is_none());
        let status = find_a11y(&tree, "video-status").expect("status label");
        assert_eq!(status["name"], "failed · video playback failed");
    }

    #[test]
    fn video_time_label_renders_digit_cells_for_each_place() {
        // Ended renders the label without a session (playing/paused gate
        // theirs on a live session).
        let (mut rt, _tree) = video_shell("video-time-cells", VideoState::Ended);
        rt.update(|shell, _tx| {
            shell.detail.video_shown_position = 1.0;
            shell.refresh_time_digits(10.0);
        });
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        for key in [
            "video-time-elapsed-1",
            "video-time-elapsed-2",
            "video-time-elapsed-3",
            "video-time-elapsed-0",
            "video-time-total-1",
            "video-time-total-0",
        ] {
            assert!(rt.find(key).is_some(), "digit cell {key} is mounted");
        }
        assert!(
            rt.find("video-time-elapsed-4").is_none(),
            "no fourth integer place at 1.0 s"
        );
    }

    #[test]
    fn video_time_label_renders_mmss_cells_for_long_videos() {
        // Ended renders the label without a session (playing/paused gate
        // theirs on a live session).
        let (mut rt, _tree) = video_shell("video-time-mmss", VideoState::Ended);
        rt.update(|shell, _tx| {
            // 1:05 of 12:34: the elapsed side blank-pads its minutes
            // tens place so both colons and seconds columns align.
            shell.detail.video_shown_position = 65.0;
            shell.detail.video_duration = 754.0;
            shell.refresh_time_digits(10.0);
        });
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        for key in [
            "video-time-elapsed-3",
            "video-time-elapsed-2",
            "video-time-elapsed-colon",
            "video-time-elapsed-1",
            "video-time-elapsed-0",
            "video-time-total-3",
            "video-time-total-2",
            "video-time-total-colon",
            "video-time-total-1",
            "video-time-total-0",
        ] {
            assert!(rt.find(key).is_some(), "digit cell {key} is mounted");
        }
        assert!(
            rt.find("video-time-elapsed-point").is_none()
                && rt.find("video-time-total-point").is_none(),
            "long videos carry no decimal point"
        );
        assert!(
            rt.find("video-time-elapsed-4").is_none(),
            "no hundreds-of-minutes place at 12:34"
        );
    }

    #[test]
    fn seek_extents_split_played_cached_and_rest() {
        let (played, cached, rest) = seek_extents(1.0, 2.0, 4.0);
        assert!((played - 0.25).abs() < 1e-4);
        assert!((cached - 0.25).abs() < 1e-4);
        assert!((rest - 0.5).abs() < 1e-4);

        let (played, cached, rest) = seek_extents(3.0, 2.0, 4.0);
        assert!((played - 0.75).abs() < 1e-4, "played={played}");
        assert_eq!(cached, 0.0, "a cache behind the playhead adds nothing");
        assert!((rest - 0.25).abs() < 1e-4);

        assert_eq!(seek_extents(1.0, 2.0, 0.0), (0.0, 0.0, 1.0));
    }

    #[test]
    fn speed_label_is_compact() {
        assert_eq!(speed_label(0.5), "0.5×");
        assert_eq!(speed_label(1.0), "1×");
        assert_eq!(speed_label(1.5), "1.5×");
        assert_eq!(speed_label(2.0), "2×");
    }

    #[test]
    fn buffering_chip_shows_regardless_of_chrome_and_only_while_playing() {
        let (mut rt, _tree) = video_shell("video-buffering-chip", VideoState::Playing);
        rt.update(|shell, _| shell.detail.buffering = true);
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        assert!(rt.find("video-buffering").is_some(), "chip mounts while stalled");
        let tree = rt.accessibility_json();
        let chip = find_a11y(&tree, "video-buffering").expect("chip in the a11y tree");
        assert_eq!(chip["name"], "Buffering");

        // Media state, not chrome: hiding the chrome (auto-hide) keeps
        // the chip while the controls bar unmounts.
        rt.update(|shell, _| shell.set_detail_chrome_visible(false));
        for _ in 0..3 {
            rt.frame(1.0 / 60.0);
        }
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.key.as_deref() == Some("video-buffering") && !e.exiting),
            "chip stays mounted with chrome hidden"
        );
        assert!(
            rt.elements()
                .iter()
                .all(|e| e.key.as_deref() != Some("video-controls") || e.exiting),
            "the controls bar hid with the chrome"
        );

        // Resume unmounts it (after the exit fade settles).
        rt.update(|shell, _| shell.detail.buffering = false);
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        assert!(rt.presented("video-buffering").is_none(), "chip unmounts on resume");

        // Paused intent is never a stall, whatever the flag says.
        rt.update(|shell, _| {
            shell.detail.video_state = VideoState::Paused;
            shell.detail.buffering = true;
            shell.detail.chrome_visible = true;
        });
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        assert!(
            rt.find("video-buffering").is_none(),
            "paused + cache filling shows no stall chip"
        );
    }

    #[test]
    fn video_volume_slider_mounts_and_drag_persists_in_sync() {
        let env = TestEnv::new("video-volume-slider");
        let mut shell = env.shell_with_posts(20);
        let (index, id) = {
            let tiles = shell.grid.tiles.borrow();
            tiles
                .iter()
                .enumerate()
                .find(|(_, tile)| tile.video)
                .map(|(index, tile)| (index, tile.id))
                .expect("fixture video")
        };
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/clip.mp4");
        if !path.exists() {
            return;
        }
        let session = match crate::detail::video::VideoSession::open(
            crate::detail::video::VideoSource::Path(path),
            (640, 360),
            100,
            false,
            false,
            std::sync::Arc::new(|| {}),
            0,
        ) {
            Ok(session) => session,
            Err(_) => return, // no libmpv on this host (the desktop gate runs it)
        };
        shell.page = Page::Detail;
        shell.detail.index = index;
        shell.detail.pager.set_count(shell.post_count());
        shell.detail.video = Some((id, session));
        shell.detail.video_request = Some((id, 1));
        shell.detail.video_state = VideoState::Paused;
        shell.detail.video_duration = 3.0;
        shell.detail.video_position = 1.0;
        let model = shell.model().unwrap().clone();
        let mut rt = Runtime::new(shell, view, (1280.0, 800.0), Env::new(true, 1.0));
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);

        let tree = rt.accessibility_json();
        let slider = find_a11y(&tree, "video-volume").expect("volume slider in the controls");
        assert_eq!(slider["role"], "slider");
        assert_eq!(slider["name"], "Volume");
        assert_eq!(slider["range"][1], 0.0);
        assert_eq!(slider["range"][2], 100.0);
        let ([x, y, w, h], _) = rt.presented("video-volume").expect("slider presented");
        assert!(w > 60.0 && w < 110.0, "compact ~80 pt slider, got w={w}");
        let mid = y + h / 2.0;
        rt.pointer_down(x + w * 0.8, mid);
        rt.pointer_move(x + w * 0.25, mid);
        rt.pointer_up(x + w * 0.25, mid);
        rt.frame(1.0 / 60.0);
        rt.frame(1.0 / 60.0);

        assert_eq!(
            model.settings.lock().unwrap().video_volume,
            25,
            "the drag persists through the one settings path"
        );
        assert_eq!(
            rt.state.detail.video.as_ref().map(|(_, session)| session.volume()),
            Some(25),
            "the live session follows the drag"
        );
        // And the rebuilt slider reads the stored value back (the same
        // source the Settings slider reads).
        let tree = rt.accessibility_json();
        let slider = find_a11y(&tree, "video-volume").expect("slider after the drag");
        assert_eq!(slider["range"][0], 25.0);
    }

    fn frost_info<'a>(els: &'a [rune::ElementInfo], key: &str) -> &'a rune::ElementInfo {
        els.iter()
            .find(|e| e.key.as_deref() == Some(key) && !e.exiting)
            .unwrap_or_else(|| panic!("{key} is mounted"))
    }

    fn frosted_keys(els: &[rune::ElementInfo]) -> Vec<String> {
        els.iter()
            .filter(|e| e.backdrop_blur > 0.0 && !e.exiting)
            .map(|e| e.key.clone().unwrap_or_default())
            .collect()
    }

    fn fill_alpha(info: &rune::ElementInfo) -> f32 {
        info.effective_fill.unwrap_or(info.fill).a
    }

    #[test]
    fn detail_chips_are_frosted_as_consecutive_siblings() {
        let env = TestEnv::new("chrome-frosted-chips");
        let mut shell = env.shell_with_posts(20);
        shell.page = Page::Detail;
        shell.detail.index = 0;
        shell.detail.width = 1280.0;
        shell.detail.height = 800.0;
        shell.ui.chrome_trailing.set(138.0);
        shell.ui.chrome_height.set(44.0);
        let mut rt = Runtime::new(shell, chrome_stage, (1280.0, 800.0), Env::new(true, 1.0));
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        let els = rt.elements();
        let frosted = [
            "detail-back",
            "detail-counter",
            "detail-prev",
            "detail-next",
            "detail-tags",
        ];
        let mut previous = 0usize;
        for key in frosted {
            let position = els
                .iter()
                .position(|e| e.key.as_deref() == Some(key) && !e.exiting)
                .unwrap_or_else(|| panic!("{key} is mounted"));
            assert!(
                position >= previous,
                "chips keep their sibling paint order at {key}"
            );
            previous = position;
            let info = frost_info(&els, key);
            assert_eq!(CHIP_BLUR_SIGMA, 16.0, "pinned chip sigma");
            assert_eq!(
                info.backdrop_blur, CHIP_BLUR_SIGMA,
                "{key} blurs the media behind it"
            );
            assert!(
                (fill_alpha(info) - CHIP_FILL_ALPHA).abs() < 1e-4,
                "{key} tints the blur with a translucent card: alpha {}",
                fill_alpha(info)
            );
        }
        assert_eq!(
            frosted_keys(&els).len(),
            frosted.len(),
            "only the five chips are frosted in the chrome stage: {:?}",
            frosted_keys(&els)
        );
        #[cfg(not(any(target_os = "android", target_os = "macos")))]
        assert_eq!(
            frost_info(&els, "titlebar-backdrop").backdrop_blur,
            0.0,
            "the caption pill ahead of the chips stays plain"
        );
    }

    #[test]
    fn video_scrim_bar_is_frosted_seek_and_controls_stay_plain() {
        let (rt, _tree) = video_shell("video-chrome-frosted", VideoState::Paused);
        let els = rt.elements();
        let scrim = frost_info(&els, "video-scrim");
        assert_eq!(VIDEO_BAR_BLUR_SIGMA, 16.0, "pinned video bar sigma");
        assert_eq!(scrim.backdrop_blur, VIDEO_BAR_BLUR_SIGMA);
        assert!(
            (fill_alpha(scrim) - VIDEO_BAR_FILL_ALPHA).abs() < 1e-4,
            "the bar keeps its existing scrim tint over the blur: alpha {}",
            fill_alpha(scrim)
        );
        assert_eq!(
            frost_info(&els, "video-seek").backdrop_blur,
            0.0,
            "the seek track ahead of the bar is not blurred"
        );
        assert_eq!(
            frost_info(&els, "video-controls").backdrop_blur,
            0.0,
            "the controls row on the bar is not blurred"
        );
        for key in ["detail-back", "detail-counter", "detail-tags"] {
            assert_eq!(
                frost_info(&els, key).backdrop_blur,
                CHIP_BLUR_SIGMA,
                "{key} is frosted over the video"
            );
        }
    }

    #[test]
    fn frost_toggle_off_drops_chip_and_video_bar_sigma_to_zero() {
        let (mut rt, _tree) = video_shell("video-chrome-frost-toggle", VideoState::Paused);
        assert!(rt.state.frosted_glass(), "frosted glass defaults on");
        assert_eq!(
            frost_info(&rt.elements(), "video-scrim").backdrop_blur,
            VIDEO_BAR_BLUR_SIGMA,
            "the bar is frosted while the toggle is on"
        );

        rt.update(|shell, _| shell.toggle_frosted_glass());
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        let els = rt.elements();
        for key in ["detail-back", "detail-counter", "detail-tags", "video-scrim"] {
            assert_eq!(
                frost_info(&els, key).backdrop_blur,
                0.0,
                "{key} is fill-only while frosted glass is off"
            );
        }
        assert!(
            frosted_keys(&els).is_empty(),
            "no frosted element remains: {:?}",
            frosted_keys(&els)
        );

        rt.update(|shell, _| shell.toggle_frosted_glass());
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        let els = rt.elements();
        assert_eq!(
            frost_info(&els, "video-scrim").backdrop_blur,
            VIDEO_BAR_BLUR_SIGMA,
            "the toggle back on restores the video bar sigma"
        );
        assert_eq!(
            frost_info(&els, "detail-back").backdrop_blur,
            CHIP_BLUR_SIGMA,
            "the toggle back on restores the chip sigma"
        );
    }

    fn feedback_stage(shell: &Shell, _cx: &mut rune::Cx<Shell>) -> El {
        let theme = tok::theme(true);
        detail_feedback(shell, &theme, [0.0; 4])
            .unwrap_or_else(|| el().key("feedback-none").size(1.0, 1.0))
    }

    #[test]
    fn feedback_pill_stays_plain() {
        use crate::state::DetailFeedback;

        let env = TestEnv::new("chrome-feedback-plain");
        let mut shell = env.shell_with_posts(20);
        shell.page = Page::Detail;
        shell.detail.width = 1280.0;
        shell.detail.height = 800.0;
        shell.show_feedback_toast(DetailFeedback::Play, 0.7, 0.0);
        let key = format!("detail-feedback-{}", shell.toast_seq());
        let mut rt = Runtime::new(shell, feedback_stage, (1280.0, 800.0), Env::new(true, 1.0));
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        let els = rt.elements();
        assert_eq!(
            frost_info(&els, &key).backdrop_blur,
            0.0,
            "the transient feedback pill is not frosted"
        );
        assert!(
            frosted_keys(&els).is_empty(),
            "nothing in the feedback stage is frosted: {:?}",
            frosted_keys(&els)
        );
    }
}
