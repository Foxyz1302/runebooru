//! Detail chrome: back, counter, pager arrows, tags button and video controls.

use rune::tok::{self, type_};
use rune::{Drag, El, Phase, Tx, el, row, text};

use crate::state::{Shell, VideoState};
use crate::view::controls::action_chip;

const EDGE: f32 = 12.0;
const COUNTER_W: f32 = 92.0;

fn leading_x(leading: f32) -> f32 {
    EDGE + leading
}

fn trailing_x(width: f32, trailing: f32, element_w: f32) -> f32 {
    (width - trailing - element_w - EDGE).max(EDGE)
}

fn video_controls_metrics(width: f32, leading: f32, trailing: f32) -> (f32, f32) {
    let usable = (width - leading - trailing - 2.0 * EDGE).max(200.0);
    let controls_w = usable.min(520.0);
    let left = leading + (width - leading - trailing - controls_w) * 0.5;
    (left.max(EDGE), controls_w)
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

fn speed_label(speed: f64) -> String {
    if (speed.fract()).abs() < 0.01 {
        format!("{}×", speed.round() as i32)
    } else {
        format!("{speed:.1}×")
    }
}

pub(crate) fn detail_chrome(shell: &Shell, theme: &tok::Theme, safe: [f32; 4]) -> Vec<El> {
    let count = shell.post_count();
    if count == 0 {
        return Vec::new();
    }
    let [safe_top, safe_right, safe_bottom, safe_left] = safe;
    let content_width = (shell.detail.width - safe_left - safe_right).max(1.0);
    let content_height = (shell.detail.height - safe_top - safe_bottom).max(1.0);
    let mut chrome = Vec::new();
    let leading = shell.ui.chrome_leading.get();
    let trailing = shell.ui.chrome_trailing.get();
    let back = el()
        .key("detail-back")
        .role("button")
        .label("Back to grid")
        .focusable(true)
        .absolute(safe_left + leading_x(leading), safe_top + EDGE)
        .h(34.0)
        .px(12.0)
        .center()
        .radius(8.0)
        .fill(theme.card)
        .on_press(|s: &mut Shell| s.close_detail())
        .child(text("‹ grid").font(type_::LABEL).color(theme.text));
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
            .fill(theme.card)
            .child(counter),
    );
    if count > 1 {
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
                .fill(theme.card)
                .on_press(|s: &mut Shell| s.step_detail(-1))
                .child(text("‹").font(type_::TITLE).color(theme.text)),
        );
        chrome.push(
            el().key("detail-next")
                .role("button")
                .label("Next post")
                .focusable(true)
                .absolute(
                    safe_left + trailing_x(content_width, trailing, 40.0),
                    safe_top + (content_height * 0.5 - 22.0).max(EDGE),
                )
                .size(40.0, 44.0)
                .center()
                .radius(8.0)
                .fill(theme.card)
                .on_press(|s: &mut Shell| s.step_detail(1))
                .child(text("›").font(type_::TITLE).color(theme.text)),
        );
    }
    chrome.push(
        el().key("detail-tags")
            .role("button")
            .label("Tags")
            .focusable(true)
            .absolute(
                safe_left + leading_x(leading),
                safe_top + (content_height - 46.0).max(EDGE),
            )
            .h(34.0)
            .px(12.0)
            .center()
            .radius(8.0)
            .fill(theme.card)
            .on_press(|s: &mut Shell| s.detail.sheet = !s.detail.sheet)
            .child(text("tags").font(type_::LABEL).color(theme.text)),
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
        let position = shell.detail.video_position.clamp(0.0, duration.max(0.0));
        let playing = matches!(state, VideoState::Playing);
        let show_bar = !playing || shell.detail.video_chrome_visible;
        let has_session = shell.detail.video.is_some();
        let time_label = if shell.detail.video_ui_text.is_empty() {
            format!("{position:5.1} / {duration:5.1}")
        } else {
            shell.detail.video_ui_text.clone()
        };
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
        let (left, controls_w) = video_controls_metrics(content_width, leading, trailing);
        let left = safe_left + left;
        if show_bar {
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
                        .a11y_value(format!("{position:.1} / {duration:.1} s"))
                        .focusable(true)
                        .keyboard_focus_only()
                        .absolute(left, safe_top + (content_height - 78.0).max(EDGE))
                        .w(controls_w)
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
                                }
                            }
                        })
                        .child(track),
                );
            }
            let mut controls = row()
                .key("video-controls")
                .absolute(left, safe_top + (content_height - 58.0).max(EDGE))
                .w(controls_w)
                .h(40.0)
                .px(8.0)
                .gap(8.0)
                .items_center()
                .justify_center()
                .radius(10.0)
                .fill(theme.card)
                .child(
                    text(status)
                        .key("video-status")
                        .font(type_::MONO_CAPTION)
                        .color(theme.text_secondary),
                );
            match state {
                VideoState::Failed { .. } => {
                    controls = controls.child(action_chip(
                        "video-retry",
                        "retry",
                        false,
                        theme,
                        |s: &mut Shell| s.retry_video(),
                    ));
                }
                VideoState::Ended => {
                    controls = controls.child(action_chip(
                        "video-replay",
                        "replay",
                        false,
                        theme,
                        |s: &mut Shell| s.replay_video(),
                    ));
                    controls = controls.child(
                        text(time_label)
                            .font(type_::MONO_CAPTION)
                            .color(theme.text_secondary),
                    );
                }
                VideoState::Playing | VideoState::Paused if has_session => {
                    controls = controls
                        .child(action_chip(
                            "video-play",
                            if matches!(state, VideoState::Paused) {
                                "play"
                            } else {
                                "pause"
                            },
                            false,
                            theme,
                            |s: &mut Shell| s.toggle_video_pause(),
                        ))
                        .child(action_chip("video-back10", "−10s", false, theme, |s| {
                            s.seek_video(-10.0)
                        }))
                        .child(action_chip("video-fwd10", "+10s", false, theme, |s| {
                            s.seek_video(10.0)
                        }))
                        .child(action_chip(
                            "video-mute",
                            if settings.video_muted {
                                "muted"
                            } else {
                                "sound"
                            },
                            settings.video_muted,
                            theme,
                            |s| s.toggle_video_mute(),
                        ))
                        .child(action_chip(
                            "video-loop",
                            "loop",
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
                        ))
                        .child(
                            text(time_label)
                                .font(type_::MONO_CAPTION)
                                .color(theme.text_secondary),
                        );
                }
                _ => {}
            }
            chrome.push(controls);
        }
    }
    chrome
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
            next[0] + next[2] <= 1280.0 - 80.0 + 0.5,
            "next ends clear of the trailing buttons: {next:?}"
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
        assert_eq!(scrub["value"], "1.0 / 3.0 s");
        assert!(rt.find("video-controls").is_some());
        assert!(rt.find("video-retry").is_none());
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
}
