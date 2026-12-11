//! Detail video lifecycle: the explicit state machine, session commands and the
//! asynchronous open path.

use std::sync::Arc;
use std::time::Duration;

use leafbooru_core::models::PostId;
use rune::Tx;

use crate::detail::video::{VideoSession, VideoSource, fit_render_size};
use crate::util::env::detail_log;

use super::{DetailFeedback, Shell};
use crate::state::tasks::VideoOpenAnswer;

/// Opening a session builds an mpv engine on a worker; the UI keeps a bounded
/// wait so a stream that never opens falls to `Failed` instead of spinning.
const VIDEO_OPEN_TIMEOUT_SECS: f64 = 10.0;
/// Opening has no frames to wake the UI; poll it at this rate until the answer
/// arrives (or the timeout fires).
const VIDEO_OPEN_POLL_MS: u64 = 100;
/// Playing samples position/duration at this rate (the buffering flag
/// is read every poll — see `apply_buffering`). Frames themselves
/// bypass poll through `Pixels`; this timer only keeps a stalled stream alive.
const VIDEO_SAMPLE_SECS: f64 = 0.5;
/// While playing with chrome visible, poll ticks at this rate to advance
/// the extrapolated (shown) position so the seek fill/knob and time label
/// move smoothly between 0.5 s samples instead of stepping per sample.
/// No tick runs while chrome is hidden, buffering, or scrubbing.
const VIDEO_DISPLAY_TICK_MS: u64 = 50;
const VIDEO_DISPLAY_TICK_SECS: f64 = 0.05;
/// The scrub/control bar hides after this long without input while playing.
const CHROME_HIDE_SECS: f64 = 3.0;
/// The pointer must have been still this long before poll may hide the
/// desktop cursor over hidden-chrome playing video. 750 ms covers the
/// gaps between real move events (slow drift crosses a poll tick with
/// the stamp at most a frame old) without noticeably delaying the hide
/// once the user actually stops: chrome auto-hide already waited 3 s of
/// quiet, and a tap-hidden chrome over a still pointer keeps its
/// long-stale stamp, so the cursor still goes promptly.
const CURSOR_STILLNESS_SECS: f64 = 0.75;
/// How long a video double-tap feedback pill stays up before poll clears it
/// (its exit fade plays as part of the clearing commit).
pub(crate) const DETAIL_FEEDBACK_SECS: f64 = 0.7;
/// Cycle order for the speed chip; session-only, never persisted.
const VIDEO_SPEEDS: [f64; 4] = [0.5, 1.0, 1.5, 2.0];

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum VideoState {
    Idle,
    Opening { request: u64, id: PostId },
    Playing,
    Paused,
    Ended,
    Failed { message: String },
}

/// Whether playback is stalled on the cache: mpv's `paused-for-cache`
/// while the user intends playback. A user pause is never a buffering
/// stall (mpv clears/reports cache state separately, and this state
/// machine stops sampling while `Paused`), so paused-then-filling
/// stays quiet. A seek into an uncached region reports through the
/// same flag while intent is playing — equally a wait for data.
pub(crate) fn buffering_stall(intent_playing: bool, paused_for_cache: bool) -> bool {
    intent_playing && paused_for_cache
}

/// Duration of one odometer digit roll in the time label.
const TIME_ROLL_SECS: f64 = 0.18;
/// Duration of a tenths-place roll: a tenth step arrives every ~100 ms
/// at 1×, so a roll that long lands just as the next step starts and
/// continuous playback reads as odometer flow instead of a perpetually
/// blurred digit (the 0.18 s integer roll would never settle).
const TIME_TENTHS_ROLL_SECS: f64 = 0.10;

/// Decompose a seconds value into time-label digit places for the rolling
/// tenths readout: index 0 is tenths, 1 is ones, 2 is tens, and so on.
/// Leading integer places above the most significant nonzero digit are
/// blank (`None`), matching the old space-padded `{:5.1}` rendering —
/// ones is always present, even for 0. Returns the places and how many
/// of them (from index 0) the value occupies.
fn decompose_time_places(
    value: f64,
    min_int_places: usize,
) -> ([Option<u8>; super::TIME_ROLL_PLACES], usize) {
    let value = if value.is_finite() && value > 0.0 {
        value
    } else {
        0.0
    };
    let total_tenths = (value * 10.0).round() as i64;
    let int_part = total_tenths / 10;
    let mut needed = 1usize;
    let mut rest = int_part;
    while rest >= 10 {
        needed += 1;
        rest /= 10;
    }
    let int_places = needed
        .max(min_int_places)
        .min(super::TIME_ROLL_PLACES - 1);
    let mut places = [None; super::TIME_ROLL_PLACES];
    places[0] = Some((total_tenths % 10) as u8);
    let mut pow: i64 = 1;
    for place in places.iter_mut().skip(1).take(int_places) {
        let digit = ((int_part / pow) % 10) as u8;
        *place = if int_part < pow && pow > 1 { None } else { Some(digit) };
        pow *= 10;
    }
    (places, int_places + 1)
}

/// Decompose a seconds value for the whole-seconds readout: index 0 is
/// seconds ones, 1 is seconds tens, 2 is minutes ones, and so on —
/// minutes past 59 grow further places (`mmm:ss`, no hours place).
/// Seconds are always both present; minutes are blank above the most
/// significant digit but never below `min_minutes_places` (the total's
/// minute width, so both sides keep their columns aligned). Rounding
/// to whole seconds carries `59.6` into the minutes place naturally.
fn decompose_mmss_places(
    value: f64,
    min_minutes_places: usize,
) -> [Option<u8>; super::TIME_ROLL_PLACES] {
    let value = if value.is_finite() && value > 0.0 {
        value
    } else {
        0.0
    };
    let total_secs = value.round() as i64;
    let seconds = total_secs % 60;
    let minutes = total_secs / 60;
    let mut places = [None; super::TIME_ROLL_PLACES];
    places[0] = Some((seconds % 10) as u8);
    places[1] = Some(((seconds / 10) % 10) as u8);
    let mut needed = 1usize;
    let mut rest = minutes;
    while rest >= 10 {
        needed += 1;
        rest /= 10;
    }
    let minute_places = needed
        .max(min_minutes_places)
        .min(super::TIME_ROLL_PLACES - 2);
    let mut pow: i64 = 1;
    for place in places.iter_mut().skip(2).take(minute_places) {
        let digit = ((minutes / pow) % 10) as u8;
        *place = if minutes < pow && pow > 1 { None } else { Some(digit) };
        pow *= 10;
    }
    places
}

/// Minutes places the total needs (at least 1): both sides decompose
/// with this floor so their seconds columns stay aligned.
fn total_minutes_places(total: f64) -> usize {
    let total = if total.is_finite() && total > 0.0 {
        total
    } else {
        0.0
    };
    let minutes = total.round() as i64 / 60;
    let mut places = 1usize;
    let mut rest = minutes;
    while rest >= 10 {
        places += 1;
        rest /= 10;
    }
    places.min(super::TIME_ROLL_PLACES - 2)
}

/// Fold freshly decomposed digits into one side's roll cells. A place
/// rolls only on a single-step change (shortest signed delta ±1 — so
/// 9→0 carries forward and 0→9 rolls back one) on a natural-progression
/// refresh: the caller gates `allow_roll` on chrome visible, not
/// scrubbing and motion allowed, and forces snaps for seeks, replays,
/// loads and format switches. Every other change — multi-step jumps,
/// blank crossings, snaps — lands instantly. The tenths place rolls
/// like any other, on its shorter duration (see `tick_digit_rolls`).
fn update_digit_places(
    rolls: &mut [super::DigitRoll; super::TIME_ROLL_PLACES],
    places: &[Option<u8>; super::TIME_ROLL_PLACES],
    allow_roll: bool,
    format: super::TimeLabelFormat,
    now: f64,
) {
    for (index, roll) in rolls.iter_mut().enumerate() {
        let new_digit = places[index];
        if roll.digit == new_digit {
            continue;
        }
        let delta = match (roll.digit, new_digit) {
            (Some(a), Some(b)) => {
                let forward = (i32::from(b) - i32::from(a)).rem_euclid(10);
                if forward > 5 {
                    forward - 10
                } else {
                    forward
                }
            }
            _ => 0,
        };
        if allow_roll && delta.abs() == 1 {
            // Continue from the current (possibly fractional, mid-roll)
            // position, but land on the exact next digit: the previous
            // roll's landing normalized to 0..=9, plus this step. The
            // target may be -1 or 10 across a wrap, through the
            // column's duplicate end rows. Landing on `from + delta`
            // instead would freeze a fractional offset forever when a
            // short tenths roll is re-targeted mid-flight.
            let mut base = roll.pos % 10.0;
            if base < 0.0 {
                base += 10.0;
            }
            let mut prev = roll.target % 10.0;
            if prev < 0.0 {
                prev += 10.0;
            }
            let prev = prev.round();
            // Pick the representative of the current position nearest
            // the previous landing, so a mid-roll re-target across the
            // 9↔0 wrap travels forward through the duplicate rows
            // (9.97 → -0.03 → 1) instead of sweeping backwards.
            let from = if (base - 10.0 - prev).abs() < (base - prev).abs() {
                base - 10.0
            } else {
                base
            };
            roll.from = from;
            roll.pos = from;
            roll.target = prev + delta as f32;
            roll.start = now;
            roll.duration = if format == super::TimeLabelFormat::Tenths && index == 0 {
                TIME_TENTHS_ROLL_SECS
            } else {
                TIME_ROLL_SECS
            };
            roll.active = true;
        } else {
            roll.pos = new_digit.map_or(0.0, |digit| digit as f32);
            roll.from = roll.pos;
            roll.target = roll.pos;
            roll.duration = 0.0;
            roll.active = false;
        }
        roll.digit = new_digit;
    }
}

/// Advance every active roll toward its target with an ease-out cubic.
/// Returns whether any roll was active (poll must then report a change
/// and keep waking until they settle).
fn tick_digit_rolls(
    rolls: &mut [super::DigitRoll; super::TIME_ROLL_PLACES],
    now: f64,
) -> bool {
    let mut any = false;
    for roll in rolls.iter_mut() {
        if !roll.active {
            continue;
        }
        any = true;
        let duration = if roll.duration > 0.0 {
            roll.duration
        } else {
            TIME_ROLL_SECS
        };
        let t = ((now - roll.start) / duration).clamp(0.0, 1.0);
        let ease = (1.0 - (1.0 - t).powi(3)) as f32;
        roll.pos = roll.from + (roll.target - roll.from) * ease;
        if t >= 1.0 {
            roll.active = false;
            roll.pos = roll.target;
        }
    }
    any
}

/// Engine/render errors go through here before they reach the UI. Never keep
/// the URL, headers, local path or mpv message: those leak credentials and the
/// cache layout.
pub(crate) fn mask_video_error(_error: &str) -> String {
    "video playback failed".to_owned()
}

impl Shell {
    /// Drop the video attempt/session. Cancels a queued or running open so a
    /// late answer is discarded instead of attaching to a page it no longer
    /// belongs to.
    pub(crate) fn reset_video(&mut self) {
        self.tasks.video_open.cancel();
        self.detail.video = None;
        self.detail.video_request = None;
        self.detail.video_state = VideoState::Idle;
        self.detail.video_error = None;
        self.detail.buffering = false;
        self.detail.video_ui_text.clear();
        self.detail.video_position = 0.0;
        self.detail.video_shown_position = 0.0;
        self.detail.video_scrubbing = false;
        self.detail.video_duration = 0.0;
        self.detail.video_buffered = 0.0;
        self.detail.video_speed = 1.0;
        self.detail.video_sampled_at = 0.0;
        self.detail.video_wait_started = 0.0;
        // Chrome visibility is not per-post state: it persists across pager
        // page changes (which reset the video) and is only reset by a fresh
        // `open_detail`. Pending toggle/feedback are per-gesture and drop.
        self.detail.chrome_toggle_at = None;
        self.detail.chrome_toggle_fired = None;
        self.detail.chrome_tap_suppressed = false;
        self.clear_feedback_toast();
        self.clear_time_digit_rolls();
        self.detail.video_stats.clear();
        if self.detail.video_fullscreen {
            self.detail.video_fullscreen = false;
            crate::detail::video::set_video_orientation(-1);
        }
    }

    /// Close the session from the app close/quit flush hooks.
    pub(crate) fn shutdown_video(&mut self) {
        self.reset_video();
    }

    /// A session, a live open request, or a remembered failure for `id`. The
    /// remembered failure keeps `ensure_detail_media` from reopening on every
    /// frame; `retry_video` clears it.
    pub(crate) fn video_is_current(&self, id: PostId) -> bool {
        self.detail
            .video
            .as_ref()
            .is_some_and(|(video_id, _)| *video_id == id)
            || self
                .detail
                .video_request
                .is_some_and(|(video_id, _)| video_id == id)
            || matches!(
                self.detail.video_state,
                VideoState::Opening { id: video_id, .. } if video_id == id
            )
    }

    /// The current detail post when it owns the video state (or a failed
    /// attempt). Chrome uses this to decide whether the video HUD belongs on
    /// screen.
    pub(crate) fn current_video_id(&self) -> Option<PostId> {
        let current = self.current_detail_id()?;
        self.video_is_current(current).then_some(current)
    }

    /// Queue the engine construction on a worker. Only the request identity and
    /// the target size are built here; the UI thread never calls `Engine::video`,
    /// `attach_sw_render` or `load`.
    pub(crate) fn open_video(&mut self, id: PostId, source: VideoSource) {
        let Some(model) = self.model().cloned() else {
            return;
        };
        let Some(post) = model.post_at(self.detail.index) else {
            return;
        };
        if post.id != id {
            return;
        }
        let settings = model
            .settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let scale = self.ui.scale.get().max(0.1);
        let aspect = if post.height == 0 {
            1.0
        } else {
            post.width as f32 / post.height as f32
        };
        let (media_width, media_height) =
            leafbooru_core::contain_size(self.detail.width, self.detail.height, aspect);
        let destination = (
            (media_width * scale).round() as u32,
            (media_height * scale).round() as u32,
        );
        let source_size = (post.width > 0 && post.height > 0).then_some((post.width, post.height));
        let target = fit_render_size(destination, source_size);
        let request = self.detail.video_next_request.max(1);
        self.detail.video_next_request = request.wrapping_add(1);
        // A fresh open is initiated from the foreground (input cannot
        // happen while backgrounded); the previous attempt's background
        // pause must not make this one attach paused.
        self.detail.video_backgrounded = false;
        self.tasks.video_open.cancel();
        self.detail.video = None;
        let native_generation = crate::detail::video::prepare_native_surface(target.0, target.1);
        self.detail.video_request = Some((id, request));
        self.detail.video_state = VideoState::Opening { request, id };
        self.detail.video_error = None;
        self.detail.buffering = false;
        self.detail.video_ui_text.clear();
        self.detail.video_position = 0.0;
        self.detail.video_shown_position = 0.0;
        self.detail.video_scrubbing = false;
        self.detail.video_duration = 0.0;
        self.detail.video_buffered = 0.0;
        self.detail.video_speed = 1.0;
        self.detail.video_sampled_at = 0.0;
        self.clear_time_digit_rolls();
        // `ui.now` can still be 0 on the first frame; the timeout only needs a
        // non-zero anchor.
        self.detail.video_wait_started = self.ui.now.max(1e-6);
        // Not a fresh open: preserve chrome visibility across page changes
        // (a fresh `open_detail` sets it visible itself). The auto-hide
        // deadline re-arms when the session attaches and starts playing.
        self.detail.chrome_deadline = None;
        // A successful open replaces a remembered path error for this post.
        self.detail.paths.remove(&id);
        self.detail.path_order.retain(|queued| *queued != id);
        if detail_log() {
            let origin = match &source {
                VideoSource::Path(path) => path.display().to_string(),
                VideoSource::Stream { .. } => "stream".to_owned(),
            };
            eprintln!(
                "video open request {request} id {id} target {target:?} detail {:?} source {origin}",
                (self.detail.width, self.detail.height)
            );
        }
        let waker = self.ui.waker.clone().unwrap_or_else(|| Arc::new(|| {}));
        self.tasks.video_open.request(
            (
                request,
                id,
                source,
                target,
                settings.video_volume,
                settings.video_muted,
                settings.video_loop,
                waker,
                native_generation,
            ),
            |(request, id, source, target, volume, muted, looping, waker, native_generation)| {
                let result = VideoSession::open(
                    source,
                    target,
                    volume,
                    muted,
                    looping,
                    waker,
                    native_generation,
                );
                VideoOpenAnswer {
                    request,
                    id,
                    result,
                }
            },
        );
    }

    /// Attach a session answer only when it still belongs to the current post
    /// and request. Anything else is a stale answer and is dropped.
    pub(crate) fn accept_video_open(&mut self, answer: VideoOpenAnswer) -> bool {
        let Some((id, request)) = self.detail.video_request else {
            return false;
        };
        if id != answer.id || request != answer.request {
            return false;
        }
        if !matches!(
            self.detail.video_state,
            VideoState::Opening { request: open, id: post } if open == answer.request && post == answer.id
        ) {
            return false;
        }
        if self.current_detail_id() != Some(answer.id) {
            return false;
        }
        match answer.result {
            Ok(mut session) => {
                if detail_log() {
                    eprintln!(
                        "video attached request {} id {} size {:?}",
                        answer.request,
                        answer.id,
                        session.size()
                    );
                }
                // A window that backgrounded during the open attaches
                // paused at position 0: foregrounding does not resume
                // (see `note_video_foregrounded`), the user taps play.
                let paused = session.is_paused() || self.detail.video_backgrounded;
                if self.detail.video_backgrounded {
                    session.set_paused(true);
                }
                session.set_speed(self.detail.video_speed);
                self.detail.video = Some((answer.id, session));
                self.detail.video_state = if paused {
                    VideoState::Paused
                } else {
                    VideoState::Playing
                };
                self.detail.video_error = None;
                self.detail.buffering = false;
                self.detail.video_wait_started = 0.0;
                self.detail.video_sampled_at = self.ui.now;
                self.detail.video_position = 0.0;
                self.detail.video_shown_position = 0.0;
                self.detail.video_duration = 0.0;
                self.detail.video_ui_text.clear();
                self.refresh_time_digits_snapping(self.ui.now);
                self.arm_chrome_deadline_if_visible();
                self.set_detail_video_target();
                true
            }
            Err(error) => {
                if detail_log() {
                    eprintln!(
                        "video open failed request {} id {}",
                        answer.request, answer.id
                    );
                }
                let message = mask_video_error(&error);
                self.detail.video = None;
                self.detail.video_error = Some(message.clone());
                self.detail.video_state = VideoState::Failed { message };
                self.detail.buffering = false;
                self.detail.video_wait_started = 0.0;
                self.detail.chrome_visible = true;
                self.detail.chrome_deadline = None;
                true
            }
        }
    }

    /// Map an engine/render/download error to a masked message and stop the
    /// session. The identity stays in `video_request` so a late open answer
    /// cannot attach.
    pub(crate) fn fail_video(&mut self, id: PostId, error: &str) {
        if let Some(model) = self.model() {
            model.retain_detail_progress(|keep| keep != id);
        }
        let message = mask_video_error(error);
        self.detail.video = None;
        if self.detail.video_request.map(|(video_id, _)| video_id) != Some(id) {
            self.detail.video_request = Some((id, 0));
        }
        self.detail.video_error = Some(message.clone());
        self.detail.video_state = VideoState::Failed { message };
        self.detail.buffering = false;
        self.detail.video_wait_started = 0.0;
        self.detail.chrome_visible = true;
        self.detail.chrome_deadline = None;
        self.detail.chrome_dirty = false;
    }

    /// Drop the failed session/state and open the current video again. The
    /// source is resolved from `video_paths`/the stream location, so a deleted
    /// download falls back to the stream.
    pub(crate) fn retry_video(&mut self) {
        self.reset_video();
        self.ensure_detail_media();
    }

    /// Whether the unified detail chrome auto-hides after a quiet period:
    /// only while a video is playing. Images are manual-toggle only, and
    /// paused/ended/failed/opening videos keep their controls. The facts
    /// sheet disarms it while open.
    fn chrome_auto_hide_armed(&self) -> bool {
        self.page == crate::state::Page::Detail
            && !self.detail.sheet
            && matches!(self.detail.video_state, VideoState::Playing)
    }

    fn arm_chrome_deadline_at(&mut self, now: f64) {
        self.detail.chrome_deadline = if self.chrome_auto_hide_armed() {
            Some(now + CHROME_HIDE_SECS)
        } else {
            None
        };
    }

    fn arm_chrome_deadline(&mut self) {
        self.arm_chrome_deadline_at(self.ui.now);
    }

    /// Restart the auto-hide timer without changing visibility. Video
    /// commands (seek, pause toggle, ...) use this so acting — including
    /// by double-tap — never reveals hidden chrome.
    pub(crate) fn arm_chrome_deadline_if_visible(&mut self) {
        if self.detail.chrome_visible {
            self.arm_chrome_deadline();
        }
    }

    /// [`Self::arm_chrome_deadline_if_visible`] stamped from a handler's
    /// `Tx::clock` instead of the last poll's `ui.now`: pointer-move
    /// activity re-arms the deadline at the move, not at the next poll.
    pub(crate) fn arm_chrome_deadline_at_if_visible(&mut self, now: f64) {
        if self.detail.chrome_visible {
            self.arm_chrome_deadline_at(now);
        }
    }

    /// Show the transient feedback pill for a video double-tap at window
    /// x over `width`, when a seek/pause action applies (playing, paused
    /// or ended; opening/failed/idle show nothing). The zone split matches
    /// the input handler's thirds. `now` is a `Tx::clock` timestamp
    /// (poll's epoch); the toast sequence bumps so a repeated double-tap
    /// remounts and replays the entrance. The pill itself is a kind-coded
    /// toast (see `state::toast`); poll expires it after the feedback
    /// window.
    pub(crate) fn show_video_double_tap_feedback(&mut self, x: f32, width: f32, now: f64) {
        let Some(kind) = self.detail_feedback_for_double_tap(x, width) else {
            return;
        };
        self.show_feedback_toast(kind, DETAIL_FEEDBACK_SECS, now);
    }

    fn detail_feedback_for_double_tap(
        &self,
        x: f32,
        width: f32,
    ) -> Option<DetailFeedback> {
        if self.current_video_id().is_none() {
            return None;
        }
        let width = width.max(1.0);
        if x < width / 3.0 {
            self.detail_feedback_seek(DetailFeedback::Back10)
        } else if x > width * 2.0 / 3.0 {
            self.detail_feedback_seek(DetailFeedback::Forward10)
        } else {
            match self.detail.video_state {
                VideoState::Playing => Some(DetailFeedback::Pause),
                VideoState::Paused | VideoState::Ended => Some(DetailFeedback::Play),
                _ => None,
            }
        }
    }

    fn detail_feedback_seek(&self, kind: DetailFeedback) -> Option<DetailFeedback> {
        matches!(
            self.detail.video_state,
            VideoState::Playing | VideoState::Paused | VideoState::Ended
        )
        .then_some(kind)
    }

    /// Relative seek with the double-tap feedback pill (keyboard
    /// Left/Right on a video post): show the −10s/+10s pill when the
    /// seek applies (playing/paused/ended, as on double-tap), then
    /// seek. Arms only the auto-hide timer, never reveals chrome.
    pub(crate) fn seek_video_with_feedback(&mut self, delta: f64, now: f64) {
        let kind = if delta < 0.0 {
            DetailFeedback::Back10
        } else if delta > 0.0 {
            DetailFeedback::Forward10
        } else {
            return;
        };
        if self.detail_feedback_seek(kind).is_some() {
            self.show_feedback_toast(kind, DETAIL_FEEDBACK_SECS, now);
        }
        self.seek_video(delta);
    }

    /// Desktop activity (keyboard, wheel paging) shows the chrome again and
    /// restarts the timer where auto-hide applies. Wheel zoom must not use
    /// this — it is inspection like a pinch and stays silent. Video commands
    /// and touch gestures must not use this either — they only re-arm the
    /// timer via [`Self::arm_chrome_deadline_if_visible`], so they never
    /// reveal hidden chrome.
    pub(crate) fn note_video_activity(&mut self) {
        if !self.detail.chrome_visible {
            self.detail.chrome_visible = true;
            self.detail.chrome_dirty = true;
        }
        self.arm_chrome_deadline();
    }

    /// Whether the desktop OS cursor should be hidden right now: detail is
    /// open on a playing (not buffering) video, the unified chrome is
    /// hidden, the facts sheet is closed, the last tracked pointer
    /// position is inside the detail area, and the pointer has been
    /// still for at least [`CURSOR_STILLNESS_SECS`] (a recent move — any
    /// move, however small — keeps it shown). Any reveal (hover move,
    /// tap, pause, page change, close) flips one of these facts and the
    /// cursor comes back on the next poll.
    pub(crate) fn video_cursor_should_hide(&self, now: f64) -> bool {
        if self.page != crate::state::Page::Detail
            || self.detail.sheet
            || self.detail.copy_menu.is_some()
            || self.detail.chrome_visible
            || self.detail.buffering
            || !matches!(self.detail.video_state, VideoState::Playing)
            || self.current_video_id().is_none()
        {
            return false;
        }
        let Some(moved_at) = self.detail.hover_moved_at else {
            return false;
        };
        if now - moved_at < CURSOR_STILLNESS_SECS {
            return false;
        }
        let (width, height) = (self.detail.width, self.detail.height);
        let [x, y] = self.detail.hover_last;
        width > 0.0
            && height > 0.0
            && x >= 0.0
            && y >= 0.0
            && x <= width
            && y <= height
    }

    /// Apply the cursor decision to the window (desktop only). Rune's
    /// programmatic pointer mode with `PointerGrab::None` hides the OS
    /// cursor without diverting pointer input, so the movement-gated
    /// hover reveal keeps working while hidden; the call is a no-op when
    /// the mode is unchanged, and this helper only issues it on
    /// transitions either way. Android stays free (the API is a no-op
    /// there and hover tracking never arms).
    pub(crate) fn sync_video_cursor(&mut self, tx: &mut Tx) {
        let want = self.video_cursor_should_hide(tx.clock());
        if want {
            // Hidden-only mode buffers raw motion/buttons nobody reads;
            // drain so a long hidden stretch cannot accumulate them.
            let _ = tx.take_raw_pointer_motion();
            let _ = tx.take_raw_pointer_buttons();
        }
        if want == self.detail.cursor_hidden {
            return;
        }
        self.detail.cursor_hidden = want;
        #[cfg(not(target_os = "android"))]
        tx.set_pointer_mode(if want {
            rune::PointerMode::hidden()
        } else {
            rune::PointerMode::FREE
        });
    }

    /// Set unified chrome visibility (tap toggle). Showing re-arms the timer
    /// where auto-hide applies; hiding disarms it.
    pub(crate) fn set_detail_chrome_visible(&mut self, visible: bool) {
        if self.detail.chrome_visible != visible {
            self.detail.chrome_visible = visible;
            self.detail.chrome_dirty = true;
        }
        if visible {
            self.arm_chrome_deadline();
        } else {
            self.detail.chrome_deadline = None;
        }
    }

    /// Fullscreen toggle for the current video. Android locks orientation to
    /// the video's aspect (sensor variant); desktop toggles window fullscreen.
    pub(crate) fn toggle_video_fullscreen(&mut self, tx: &mut Tx) {
        let Some((width, height)) = self
            .model()
            .and_then(|model| model.post_at(self.detail.index))
            .filter(|post| post.is_video())
            .map(|post| (post.width, post.height))
        else {
            return;
        };
        let on = !self.detail.video_fullscreen;
        self.detail.video_fullscreen = on;
        #[cfg(target_os = "android")]
        {
            let mode = if !on {
                -1 // SCREEN_ORIENTATION_UNSPECIFIED
            } else if width >= height {
                6 // SCREEN_ORIENTATION_SENSOR_LANDSCAPE
            } else {
                7 // SCREEN_ORIENTATION_SENSOR_PORTRAIT
            };
            crate::detail::video::set_video_orientation(mode);
        }
        #[cfg(not(target_os = "android"))]
        {
            let _ = (width, height);
            tx.set_full_screen(on);
        }
        self.arm_chrome_deadline_if_visible();
    }

    pub(crate) fn toggle_video_pause(&mut self) {
        let Some(current) = self.current_video_id() else {
            return;
        };
        let play = match self.detail.video_state {
            VideoState::Playing => false,
            VideoState::Paused => true,
            VideoState::Ended => {
                self.replay_video();
                return;
            }
            _ => return,
        };
        let changed = if let Some((id, session)) = &self.detail.video
            && *id == current
        {
            session.set_paused(!play);
            true
        } else {
            false
        };
        if !changed {
            return;
        }
        self.freeze_display_position(self.ui.now);
        self.detail.video_state = if play {
            VideoState::Playing
        } else {
            self.detail.buffering = false;
            VideoState::Paused
        };
        self.arm_chrome_deadline_if_visible();
    }

    /// The window left the foreground: pause detail playback at its
    /// current (extrapolated) position so nothing keeps sounding or
    /// decoding unseen. Wired from Rune's `on_focus(false)` on Android
    /// (`RuneActivity.onPause` — the earliest backgrounding signal,
    /// ahead of `onStop`) and `on_visibility(false)` everywhere
    /// (Android `onStop`; desktop minimised/hidden/covered whole).
    /// Returns whether anything changed; a second background signal
    /// (Android fires focus then visibility back to back) is a no-op.
    ///
    /// While `Opening` there is no session to pause yet: the flag makes
    /// [`Self::accept_video_open`] attach the late session paused, and
    /// the open timeout is re-anchored on foregrounding so background
    /// time never fails a healthy open. Paused/ended/failed/idle are
    /// untouched — a user pause stays a user pause.
    pub(crate) fn pause_video_for_background(&mut self, now: f64) -> bool {
        if self.detail.video_backgrounded {
            return false;
        }
        match self.detail.video_state {
            VideoState::Playing => {
                self.detail.video_backgrounded = true;
                // Freeze the extrapolated position first, exactly like a
                // user pause, so the seek position kept is the one on
                // screen; mpv then holds its playhead under the pause.
                self.freeze_display_position(now);
                if let Some(current) = self.current_video_id()
                    && let Some((id, session)) = &self.detail.video
                    && *id == current
                {
                    session.set_paused(true);
                }
                self.detail.buffering = false;
                self.detail.video_state = VideoState::Paused;
                self.detail.chrome_deadline = None;
                true
            }
            VideoState::Opening { .. } => {
                self.detail.video_backgrounded = true;
                true
            }
            _ => false,
        }
    }

    /// The window came back to the foreground. Clears the background
    /// flag and re-anchors a still-running open's timeout, but
    /// deliberately does NOT resume playback: a video the system paused
    /// stays paused until the user taps play, so returning to the app
    /// never restarts sound the user walked away from. Returns whether
    /// the window had been backgrounded.
    pub(crate) fn note_video_foregrounded(&mut self, now: f64) -> bool {
        if !self.detail.video_backgrounded {
            return false;
        }
        self.detail.video_backgrounded = false;
        if matches!(self.detail.video_state, VideoState::Opening { .. })
            && self.detail.video_wait_started > 0.0
        {
            self.detail.video_wait_started = now.max(1e-6);
        }
        true
    }

    pub(crate) fn seek_video(&mut self, delta: f64) {
        let target = self.detail.video_position + delta;
        self.seek_video_to(target);
    }

    pub(crate) fn seek_video_to(&mut self, seconds: f64) {
        let Some(current) = self.current_video_id() else {
            return;
        };
        let duration = self.detail.video_duration.max(0.0);
        let target = if duration > 0.0 {
            seconds.clamp(0.0, duration)
        } else {
            seconds.max(0.0)
        };
        let seeked = if let Some((id, session)) = &self.detail.video
            && *id == current
        {
            session.seek_to(target);
            true
        } else {
            false
        };
        if seeked {
            self.detail.video_position = target;
            self.detail.video_shown_position = target;
            if self.ui.now > 0.0 {
                self.detail.video_sampled_at = self.ui.now;
            }
            if matches!(self.detail.video_state, VideoState::Ended) {
                self.detail.video_state = VideoState::Paused;
            }
            self.detail.video_ui_text = super::format_time_pair(target, duration);
            self.refresh_time_digits_snapping(self.ui.now);
        }
        self.arm_chrome_deadline_if_visible();
    }

    /// Restart an ended video from 0 without closing the session.
    pub(crate) fn replay_video(&mut self) {
        let Some(current) = self.current_video_id() else {
            return;
        };
        let duration = self.detail.video_duration.max(0.0);
        let replayed = if let Some((id, session)) = &self.detail.video
            && *id == current
        {
            session.seek_to(0.0);
            session.set_paused(false);
            true
        } else {
            false
        };
        if !replayed {
            return;
        }
        self.detail.video_state = VideoState::Playing;
        self.detail.video_position = 0.0;
        self.detail.video_shown_position = 0.0;
        self.detail.video_sampled_at = self.ui.now;
        self.detail.video_ui_text = super::format_time_pair(0.0, duration);
        self.refresh_time_digits_snapping(self.ui.now);
        self.arm_chrome_deadline_if_visible();
    }

    pub(crate) fn toggle_video_mute(&mut self) {
        let mut muted = false;
        self.update_settings(|settings| {
            settings.video_muted = !settings.video_muted;
            muted = settings.video_muted;
        });
        if let Some((_, session)) = &mut self.detail.video {
            session.set_muted(muted);
        }
        self.arm_chrome_deadline_if_visible();
    }

    pub(crate) fn toggle_video_loop(&mut self) {
        let mut looping = false;
        self.update_settings(|settings| {
            settings.video_loop = !settings.video_loop;
            looping = settings.video_loop;
        });
        if let Some((_, session)) = &mut self.detail.video {
            session.set_looping(looping);
        }
        self.arm_chrome_deadline_if_visible();
    }

    /// Cycle the session speed 0.5 → 1.0 → 1.5 → 2.0. Session-only: a post
    /// change resets it in `reset_video`.
    pub(crate) fn cycle_video_speed(&mut self) {
        let index = VIDEO_SPEEDS
            .iter()
            .position(|speed| (speed - self.detail.video_speed).abs() < 0.01)
            .unwrap_or(1);
        let next = VIDEO_SPEEDS[(index + 1) % VIDEO_SPEEDS.len()];
        self.freeze_display_position(self.ui.now);
        self.detail.video_speed = next;
        if let Some((_, session)) = &mut self.detail.video {
            session.set_speed(next);
        }
        self.arm_chrome_deadline_if_visible();
    }

    /// The playhead the chrome renders at `now`: the last sampled position
    /// extrapolated by elapsed time × playback speed while playing, clamped
    /// to the duration. Extrapolation is off whenever it would lie —
    /// paused/ended/opening/failed, buffering (the sampled flag at sample
    /// time), scrubbing (the drag target is exact), before the first
    /// sample, or with no known duration — and falls back to the sampled
    /// position. Each 0.5 s sample re-anchors it, so drift is bounded by
    /// one sample interval plus any mid-interval buffering stall.
    pub(crate) fn video_display_position(&self, now: f64) -> f64 {
        let position = self.detail.video_position.max(0.0);
        let duration = self.detail.video_duration.max(0.0);
        if duration <= 0.0 {
            return position;
        }
        let extrapolating = matches!(self.detail.video_state, VideoState::Playing)
            && !self.detail.buffering
            && !self.detail.video_scrubbing
            && self.detail.video_sampled_at > 0.0;
        if extrapolating {
            let elapsed = (now - self.detail.video_sampled_at).max(0.0);
            (position + elapsed * self.detail.video_speed.max(0.0)).clamp(0.0, duration)
        } else {
            position.clamp(0.0, duration)
        }
    }

    /// Fold the extrapolated position back into the sampled anchor at
    /// `now`, so a speed change or pause/resume continues from exactly
    /// what was on screen instead of jumping by the stale-sample amount.
    fn freeze_display_position(&mut self, now: f64) {
        let shown = self.video_display_position(now);
        self.detail.video_position = shown;
        self.detail.video_shown_position = shown;
        self.detail.video_sampled_at = now;
        self.refresh_time_digits(now);
    }

    /// Fold one mpv `paused-for-cache` reading into the stall flag.
    /// Onset freezes the extrapolated display position in place (the
    /// fold runs while extrapolation is still on, so the bar/digits
    /// stop exactly where they are shown — no advance, no snap-back);
    /// resume re-anchors the extrapolation clock at the frozen point
    /// and the next position sample resyncs to mpv's playhead (a hop
    /// of at most the onset detection lag). Returns whether the stall
    /// flag flipped.
    pub(crate) fn apply_buffering(&mut self, paused_for_cache: bool, now: f64) -> bool {
        let stall = buffering_stall(
            matches!(self.detail.video_state, VideoState::Playing),
            paused_for_cache,
        );
        if stall == self.detail.buffering {
            return false;
        }
        if stall {
            self.freeze_display_position(now);
        } else {
            self.detail.video_sampled_at = now;
        }
        self.detail.buffering = stall;
        if stall {
            self.arm_chrome_deadline_if_visible();
        }
        true
    }

    /// Fold one 0.5 s position sample into the display anchors.
    /// While stalled the frozen anchors stand (mpv's playhead still
    /// sits at the stall point behind them); duration and the cached
    /// extent still refresh. Returns whether anything visibly moved.
    pub(crate) fn apply_video_sample(
        &mut self,
        position: f64,
        duration: f64,
        buffered: f64,
        now: f64,
    ) -> bool {
        let mut changed = false;
        self.detail.video_sampled_at = now;
        if !self.detail.buffering {
            self.detail.video_position = position;
            if !self.detail.video_scrubbing {
                self.detail.video_shown_position = position;
            }
        }
        self.detail.video_duration = duration;
        let buffered = if duration > 0.0 {
            buffered.clamp(position, duration)
        } else {
            0.0
        };
        if (buffered - self.detail.video_buffered).abs() > 0.05 {
            self.detail.video_buffered = buffered;
            changed = true;
        }
        let text = super::format_time_pair(self.detail.video_shown_position, duration);
        if text != self.detail.video_ui_text {
            self.detail.video_ui_text = text;
            changed = true;
        }
        self.refresh_time_digits(now);
        changed
    }

    /// Whether time digits may roll right now: chrome on screen (a roll
    /// nobody can see only wastes wakes), not scrubbing (digits must
    /// track the finger exactly), not buffering-stalled (the frozen
    /// digits hold), and motion allowed.
    fn time_roll_allowed(&self) -> bool {
        self.detail.chrome_visible
            && !self.detail.video_scrubbing
            && !self.detail.buffering
            && !self.ui.reduced_motion.get()
    }

    /// Re-decompose the shown position and duration into the time
    /// label's digit rolls at `now`, in the format the total selects.
    /// Called wherever the shown position or duration moves (samples,
    /// display ticks, freezes, end); places that did not change are
    /// untouched. A refresh that switches the format (the total landing
    /// at load) snaps every place: the same index means a different
    /// place in the other format, so no delta across the switch is a
    /// real one-step roll.
    pub(crate) fn refresh_time_digits(&mut self, now: f64) {
        self.refresh_time_digits_inner(now, self.time_roll_allowed());
    }

    /// [`Self::refresh_time_digits`] with every place snapped: seeks,
    /// replays and loads are not one playback step, however small the
    /// coincident per-place delta happens to be.
    pub(crate) fn refresh_time_digits_snapping(&mut self, now: f64) {
        self.refresh_time_digits_inner(now, false);
    }

    fn refresh_time_digits_inner(&mut self, now: f64, allow_roll: bool) {
        let format = super::time_label_format(self.detail.video_duration.max(0.0));
        let format_switched = format != self.detail.time_format;
        if format_switched {
            self.detail.time_format = format;
        }
        let allow_roll = allow_roll && !format_switched;
        let (elapsed, total) = match format {
            super::TimeLabelFormat::Tenths => {
                let (elapsed, _) = decompose_time_places(self.detail.video_shown_position, 3);
                let (total, _) = decompose_time_places(self.detail.video_duration, 3);
                (elapsed, total)
            }
            super::TimeLabelFormat::MinutesSeconds => {
                let minutes = total_minutes_places(self.detail.video_duration);
                (
                    decompose_mmss_places(self.detail.video_shown_position, minutes),
                    decompose_mmss_places(self.detail.video_duration, minutes),
                )
            }
        };
        update_digit_places(
            &mut self.detail.elapsed_rolls,
            &elapsed,
            allow_roll,
            format,
            now,
        );
        update_digit_places(&mut self.detail.total_rolls, &total, allow_roll, format, now);
    }

    /// Advance active digit rolls; true while any was animating.
    pub(crate) fn tick_time_digit_rolls(&mut self, now: f64) -> bool {
        let elapsed = tick_digit_rolls(&mut self.detail.elapsed_rolls, now);
        let total = tick_digit_rolls(&mut self.detail.total_rolls, now);
        elapsed || total
    }

    fn clear_time_digit_rolls(&mut self) {
        self.detail.elapsed_rolls = [super::DigitRoll::default(); super::TIME_ROLL_PLACES];
        self.detail.total_rolls = [super::DigitRoll::default(); super::TIME_ROLL_PLACES];
        self.detail.time_format = super::TimeLabelFormat::default();
    }

    /// Poll while the detail page is up: attach frames, errors and the end of
    /// playback to the explicit state machine, and arm the one timer the state
    /// needs. Paused/ended/failed return without scheduling a wake.
    pub(crate) fn poll_video(&mut self, now: f64, tx: &mut Tx) -> bool {
        let chrome_visible_before = self.detail.chrome_visible;
        let mut changed = std::mem::take(&mut self.detail.chrome_dirty);
        if let Some(at) = self.detail.chrome_toggle_at
            && now >= at
        {
            self.detail.chrome_toggle_at = None;
            let to = self.detail.chrome_toggle_to;
            let before = self.detail.chrome_visible;
            self.detail.chrome_toggle_fired = Some((now, before));
            self.set_detail_chrome_visible(to);
            changed = true;
            if crate::util::env::detail_log() {
                eprintln!(
                    "chrome-decision poll-fire now={now:.3} before={before} to={to} visible={}",
                    self.detail.chrome_visible
                );
            }
        }
        // The double-tap feedback pill expires in `poll_toast` (called
        // from `poll` on both pages); its clearing commit is marked
        // animated there so the exit fade plays.
        // Rolling time digits tick on the poll clock like the pager:
        // frame-paced wakes for the ~0.18 s bursts only.
        let rolls_animating = self.tick_time_digit_rolls(now);
        if rolls_animating {
            changed = true;
        }
        if let VideoState::Opening { request, id } = self.detail.video_state {
            let waited = self.detail.video_wait_started;
            // While backgrounded the open timeout must not fire: the
            // host may not poll for a long while, and the clock jump on
            // return would fail a healthy open. Foregrounding
            // re-anchors `video_wait_started` (see
            // `note_video_foregrounded`).
            if waited > 0.0
                && !self.detail.video_backgrounded
                && now - waited >= VIDEO_OPEN_TIMEOUT_SECS
            {
                self.tasks.video_open.cancel();
                self.detail.video_request = Some((id, request));
                self.detail.video_error = Some("video failed to open".to_owned());
                self.detail.video_state = VideoState::Failed {
                    message: "video failed to open".to_owned(),
                };
                self.detail.video_wait_started = 0.0;
                self.detail.buffering = false;
                self.detail.chrome_visible = true;
                self.detail.chrome_deadline = None;
                changed = true;
            } else if !self.detail.video_backgrounded {
                tx.wake_after(Duration::from_millis(VIDEO_OPEN_POLL_MS));
            }
        }

        let current = self.current_detail_id();
        let playing = matches!(self.detail.video_state, VideoState::Playing);
        let active = matches!(
            self.detail.video_state,
            VideoState::Playing | VideoState::Paused
        );
        let last_position = self.detail.video_position;
        let last_duration = self.detail.video_duration;
        let last_buffered = self.detail.video_buffered;
        let sampled_at = self.detail.video_sampled_at;
        let mut buffering_read = None;
        let mut sample = None;
        let mut ended = None;
        let mut session_error = None;
        let mut stats_sample = None;
        if let Some((id, session)) = &mut self.detail.video
            && current == Some(*id)
        {
            let before = session.size();
            session.poll();
            if session.size() != before {
                changed = true;
            }
            if let Some(error) = session.take_error() {
                session_error = Some((*id, error));
            } else if active && session.ended() && !session.is_looping() {
                ended = Some((
                    session.position().unwrap_or(last_position),
                    session.duration().unwrap_or(last_duration),
                ));
            } else if playing {
                // Buffering flag every poll (50 ms display ticks while
                // playing with chrome up, the 0.5 s sample wake
                // otherwise, vsync-paced while stalled): a stall
                // freezes extrapolation at onset, not at the next
                // position sample. The position sample itself stays
                // at 0.5 s. Applied after this block (the session
                // borrow ends first) at the same `now`.
                buffering_read = Some(session.buffering());
                if now - sampled_at >= VIDEO_SAMPLE_SECS {
                    sample = Some((
                        session.position().unwrap_or(last_position),
                        session.duration().unwrap_or(last_duration),
                        session.buffered().unwrap_or(last_buffered),
                    ));
                    stats_sample = Some(session.stats_lines());
                }
            }
        }

        if let Some(stats) = stats_sample
            && self.detail.video_stats != stats
        {
            self.detail.video_stats = stats;
            changed = true;
        }

        let mut buffering_flipped = false;
        if let Some(paused_for_cache) = buffering_read
            && self.apply_buffering(paused_for_cache, now)
        {
            changed = true;
            buffering_flipped = true;
        }

        if let Some((position, duration, buffered)) = sample
            && self.apply_video_sample(position, duration, buffered, now)
        {
            changed = true;
        }

        if let Some((id, error)) = session_error {
            self.fail_video(id, &error);
            changed = true;
        } else if let Some((position, duration)) = ended {
            self.detail.video_position = position;
            self.detail.video_shown_position = position;
            self.detail.video_duration = duration;
            self.detail.video_buffered = duration;
            self.detail.video_ui_text = super::format_time_pair(position, duration);
            self.detail.video_state = VideoState::Ended;
            self.detail.buffering = false;
            self.detail.chrome_visible = true;
            self.detail.chrome_deadline = None;
            self.refresh_time_digits(now);
            changed = true;
        }

        // Extrapolated display tick: while playing with chrome on screen
        // (the only time the seek bar/label exist), advance the shown
        // position between samples so knob and label glide instead of
        // stepping every 0.5 s. Hidden/buffering/scrubbing/paused skip it
        // entirely — no wakes, no rebuilds — and samples keep `shown`
        // current while hidden so a reveal lands at the right place.
        let display_active = matches!(self.detail.video_state, VideoState::Playing)
            && self.detail.chrome_visible
            && !self.detail.buffering
            && !self.detail.video_scrubbing
            && self.detail.video_sampled_at > 0.0
            && self.detail.video_duration > 0.0;
        if display_active && now - self.detail.video_display_tick_at >= VIDEO_DISPLAY_TICK_SECS {
            self.detail.video_display_tick_at = now;
            let shown = self.video_display_position(now);
            self.detail.video_shown_position = shown;
            let text = super::format_time_pair(shown, self.detail.video_duration.max(0.0));
            if text != self.detail.video_ui_text {
                self.detail.video_ui_text = text;
            }
            self.refresh_time_digits(now);
            changed = true;
        }

        let mut wake: Option<Duration> = None;
        let mut arm_wake = |due: Duration| {
            wake = Some(wake.map_or(due, |current: Duration| current.min(due)));
        };
        if self.detail.chrome_visible && self.chrome_auto_hide_armed() {
            let deadline = *self
                .detail
                .chrome_deadline
                .get_or_insert(now + CHROME_HIDE_SECS);
            if now >= deadline {
                self.detail.chrome_visible = false;
                self.detail.chrome_deadline = None;
                changed = true;
            } else {
                arm_wake(Duration::from_secs_f64(
                    (deadline - now).min(VIDEO_SAMPLE_SECS),
                ));
            }
        } else {
            if !self.chrome_auto_hide_armed() {
                // A deadline armed by an earlier playing stint must not
                // fire the moment playback resumes.
                self.detail.chrome_deadline = None;
            }
            if matches!(self.detail.video_state, VideoState::Playing) {
                arm_wake(Duration::from_secs_f64(VIDEO_SAMPLE_SECS));
            }
        }
        if display_active {
            arm_wake(Duration::from_millis(VIDEO_DISPLAY_TICK_MS));
        }
        if rolls_animating {
            arm_wake(Duration::ZERO);
        }
        if let Some(due) = wake {
            tx.wake_after(due);
        }
        // A poll commit is unprompted, so mounts/unmounts land at once and
        // the chrome fade would pop. When poll itself flipped chrome
        // visibility, ask for an animated commit so the exit/enter
        // transitions play. (Toast expiry marks its own commit animated
        // in `poll_toast`.)
        if self.detail.chrome_visible != chrome_visible_before || buffering_flipped {
            // Buffering flips mount/unmount the buffering chip the same
            // way; animated commits fade it instead of popping.
            tx.animated();
        }
        changed
    }

    pub(crate) fn set_detail_video_target(&mut self) {
        let Some(post) = self
            .model()
            .and_then(|model| model.post_at(self.detail.index))
        else {
            return;
        };
        let scale = self.ui.scale.get().max(0.1);
        let aspect = if post.height == 0 {
            1.0
        } else {
            post.width as f32 / post.height as f32
        };
        let (media_width, media_height) =
            leafbooru_core::contain_size(self.detail.width, self.detail.height, aspect);
        let destination = (
            (media_width * scale).round() as u32,
            (media_height * scale).round() as u32,
        );
        let source_size = (post.width > 0 && post.height > 0).then_some((post.width, post.height));
        let target = fit_render_size(destination, source_size);
        let Some((id, session)) = &mut self.detail.video else {
            return;
        };
        if *id != post.id {
            return;
        }
        session.set_target(target);
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::state::Page;
    use crate::tests::TestEnv;
    use crate::view::view;

    fn video_fixture(shell: &mut Shell) -> (usize, PostId) {
        let tiles = shell.grid.tiles.borrow();
        tiles
            .iter()
            .enumerate()
            .find(|(_, tile)| tile.video)
            .map(|(index, tile)| (index, tile.id))
            .expect("the fixture grid has a video post")
    }

    #[test]
    fn video_open_is_async() {
        let env = TestEnv::new("video-async");
        let mut shell = env.shell_with_posts(20);
        let (index, id) = video_fixture(&mut shell);
        shell
            .detail
            .video_paths
            .insert(id, PathBuf::from("/cache/clip.mp4"));
        shell.open_detail(index);

        let next = shell.detail.video_next_request;
        match &shell.detail.video_state {
            VideoState::Opening {
                request,
                id: open_id,
            } => {
                assert_eq!(*open_id, id);
                assert_eq!(*request, next.wrapping_sub(1));
            }
            other => panic!("expected Opening before any answer, got {other:?}"),
        }
        assert!(
            shell.detail.video.is_none(),
            "the session is only attached by poll, never synchronously"
        );
        assert!(
            shell.detail.requests.is_empty(),
            "a downloaded video path must not start another media request"
        );
    }

    #[test]
    fn video_error_is_masked() {
        let masked = mask_video_error("mpv failed on https://secret.example/x?token=abc");
        assert_eq!(masked, "video playback failed");
        assert!(!masked.contains("https://"));
        assert!(!masked.contains("secret.example"));
        assert!(!masked.contains("token"));
    }

    #[test]
    fn video_retry_reopens() {
        let env = TestEnv::new("video-retry");
        let mut shell = env.shell_with_posts(20);
        let (index, id) = video_fixture(&mut shell);
        shell
            .detail
            .video_paths
            .insert(id, PathBuf::from("/cache/clip.mp4"));
        shell.open_detail(index);
        let first = match &shell.detail.video_state {
            VideoState::Opening { request, .. } => *request,
            other => panic!("expected Opening, got {other:?}"),
        };
        shell.fail_video(id, "boom https://secret.example/x");
        assert!(matches!(
            shell.detail.video_state,
            VideoState::Failed { .. }
        ));
        assert_eq!(
            shell.detail.video_error.as_deref(),
            Some("video playback failed")
        );

        shell.retry_video();
        match &shell.detail.video_state {
            VideoState::Opening {
                request,
                id: open_id,
            } => {
                assert_eq!(*open_id, id);
                assert!(
                    *request > first,
                    "retry issues a fresh request id: {first} -> {request}"
                );
            }
            other => panic!("retry must reopen, got {other:?}"),
        }
        assert!(shell.detail.video.is_none());
        assert!(shell.detail.video_error.is_none());
    }

    #[test]
    fn video_accepts_only_the_current_request() {
        let env = TestEnv::new("video-stale-answer");
        let mut shell = env.shell_with_posts(20);
        let (index, id) = video_fixture(&mut shell);
        shell.page = Page::Detail;
        shell.detail.index = index;
        shell.detail.video_request = Some((id, 2));
        shell.detail.video_state = VideoState::Opening { request: 2, id };

        let stale = crate::state::tasks::VideoOpenAnswer {
            request: 1,
            id,
            result: Err("late".to_owned()),
        };
        assert!(!shell.accept_video_open(stale), "an old request is dropped");
        assert!(matches!(
            shell.detail.video_state,
            VideoState::Opening { request: 2, .. }
        ));

        let wrong_post = crate::state::tasks::VideoOpenAnswer {
            request: 2,
            id: id + 1000,
            result: Err("late".to_owned()),
        };
        assert!(
            !shell.accept_video_open(wrong_post),
            "an answer for another post is dropped"
        );
        assert!(shell.detail.video_error.is_none());
    }

    #[test]
    fn paused_video_is_idle() {
        let env = TestEnv::new("video-paused-idle");
        let mut shell = env.shell_with_posts(20);
        let (index, id) = video_fixture(&mut shell);
        shell.page = Page::Detail;
        shell.detail.index = index;
        let mut rt = rune::Runtime::new(shell, view, (1280.0, 800.0), rune::Env::new(true, 1.0));
        rt.frame(0.0);
        let before = rt.wake_deadline();
        rt.update(|shell, tx| {
            shell.detail.video_state = VideoState::Paused;
            shell.detail.video_request = Some((id, 7));
            shell.detail.video_wait_started = 0.0;
            assert!(
                !crate::app::poll(shell, 5.0, tx),
                "a paused video must not report a visible change"
            );
        });
        assert_eq!(
            rt.wake_deadline(),
            before,
            "a paused video must not schedule a wake"
        );
    }

    #[test]
    fn video_backend_exists_and_requests_media() {
        assert!(
            crate::detail::video::available(),
            "every packaged target has the mpv video backend"
        );

        let env = TestEnv::new("video-request");
        let mut shell = env.shell_with_posts(20);
        let (index, id) = video_fixture(&mut shell);
        shell.open_detail(index);
        assert!(
            shell.detail.requests.contains_key(&id),
            "a video post without a downloaded path requests its media"
        );
        assert!(
            shell.detail.video.is_none(),
            "the session is only attached by poll, never synchronously"
        );
        assert!(
            !matches!(shell.detail.video_state, VideoState::Failed { .. }),
            "no unavailable placeholder, got {:?}",
            shell.detail.video_state
        );
    }

    #[test]
    fn video_cursor_hides_only_while_playing_hidden_over_media() {
        let env = TestEnv::new("video-cursor-hide");
        let mut shell = env.shell_with_posts(20);
        let (index, id) = video_fixture(&mut shell);
        shell.page = Page::Detail;
        shell.detail.index = index;
        shell.detail.width = 1280.0;
        shell.detail.height = 800.0;
        shell.detail.video_request = Some((id, 1));
        shell.detail.video_state = VideoState::Playing;
        shell.detail.chrome_visible = false;
        shell.detail.hover_last = [640.0, 400.0];
        // Long-stale move stamp: still at the test clock (0.0).
        shell.detail.hover_moved_at = Some(-10.0);

        assert!(
            shell.video_cursor_should_hide(0.0),
            "playing, chrome hidden, pointer over the detail area hides"
        );
        let mut tx = Tx::default();
        shell.sync_video_cursor(&mut tx);
        assert!(shell.detail.cursor_hidden, "the hidden request is applied");
        shell.sync_video_cursor(&mut tx);
        assert!(
            shell.detail.cursor_hidden,
            "an unchanged decision stays applied (no re-request churn)"
        );

        shell.set_detail_chrome_visible(true);
        assert!(
            !shell.video_cursor_should_hide(0.0),
            "revealed chrome shows the cursor again"
        );
        shell.sync_video_cursor(&mut tx);
        assert!(!shell.detail.cursor_hidden);

        shell.detail.chrome_visible = false;
        shell.detail.buffering = true;
        assert!(
            !shell.video_cursor_should_hide(0.0),
            "buffering keeps the cursor visible"
        );
        shell.detail.buffering = false;
        shell.detail.video_state = VideoState::Paused;
        assert!(!shell.video_cursor_should_hide(0.0), "paused shows it");
        shell.detail.video_state = VideoState::Playing;
        shell.detail.hover_last = [-1.0e9, -1.0e9];
        assert!(
            !shell.video_cursor_should_hide(0.0),
            "no tracked pointer (never moved) shows it"
        );
        shell.detail.hover_last = [2000.0, 400.0];
        assert!(
            !shell.video_cursor_should_hide(0.0),
            "a pointer outside the detail area shows it"
        );
        shell.detail.hover_last = [10.0, 10.0];
        shell.detail.sheet = true;
        assert!(!shell.video_cursor_should_hide(0.0), "the sheet shows it");
        shell.detail.sheet = false;
        shell.detail.hover_moved_at = Some(-0.1);
        assert!(
            !shell.video_cursor_should_hide(0.0),
            "a move inside the stillness window shows it"
        );
        shell.detail.hover_moved_at = None;
        assert!(
            !shell.video_cursor_should_hide(0.0),
            "no tracked move shows it"
        );
        shell.detail.hover_moved_at = Some(-CURSOR_STILLNESS_SECS);
        assert!(
            shell.video_cursor_should_hide(0.0),
            "still for exactly the stillness window hides it"
        );
        shell.page = Page::Grid;
        assert!(!shell.video_cursor_should_hide(0.0), "leaving detail shows it");
    }

    fn playing_shell(name: &str) -> Shell {
        let env = TestEnv::new(name);
        let mut shell = env.shell_with_posts(20);
        let (index, id) = video_fixture(&mut shell);
        shell.page = Page::Detail;
        shell.detail.index = index;
        shell.detail.video_request = Some((id, 1));
        shell.detail.video_state = VideoState::Playing;
        shell.detail.video_position = 10.0;
        shell.detail.video_shown_position = 10.0;
        shell.detail.video_duration = 60.0;
        shell.detail.video_sampled_at = 100.0;
        shell
    }

    #[test]
    fn display_position_extrapolates_only_while_playing_cleanly() {
        let mut shell = playing_shell("display-extrapolate");
        assert!(
            (shell.video_display_position(100.25) - 10.25).abs() < 1e-9,
            "1x playback advances with the clock"
        );
        shell.detail.video_speed = 2.0;
        assert!(
            (shell.video_display_position(100.25) - 10.5).abs() < 1e-9,
            "the extrapolation scales with playback speed"
        );
        shell.detail.video_speed = 1.0;
        assert!(
            (shell.video_display_position(200.0) - 60.0).abs() < 1e-9,
            "extrapolation clamps at the duration"
        );
        assert!(
            (shell.video_display_position(50.0) - 10.0).abs() < 1e-9,
            "a clock before the sample anchor never rewinds"
        );

        shell.detail.buffering = true;
        assert!(
            (shell.video_display_position(100.25) - 10.0).abs() < 1e-9,
            "buffering freezes the shown position at the sample"
        );
        shell.detail.buffering = false;
        shell.detail.video_scrubbing = true;
        assert!(
            (shell.video_display_position(100.25) - 10.0).abs() < 1e-9,
            "scrubbing shows the exact drag position"
        );
        shell.detail.video_scrubbing = false;
        shell.detail.video_state = VideoState::Paused;
        assert!(
            (shell.video_display_position(100.25) - 10.0).abs() < 1e-9,
            "paused shows the sampled position"
        );
        shell.detail.video_state = VideoState::Playing;
        shell.detail.video_sampled_at = 0.0;
        assert!(
            (shell.video_display_position(100.25) - 10.0).abs() < 1e-9,
            "before the first sample there is nothing to extrapolate from"
        );
    }

    #[test]
    fn poll_display_tick_advances_shown_between_samples_only_when_visible() {
        let mut shell = playing_shell("display-tick");
        let mut tx = Tx::default();
        // Before the 0.5 s sample is due, the display tick still advances
        // the shown position past the sampled one.
        assert!(
            shell.poll_video(100.3, &mut tx),
            "the display tick reports a change between samples"
        );
        assert!(
            (shell.detail.video_shown_position - 10.3).abs() < 1e-9,
            "shown extrapolated 0.3 s past the sample, got {}",
            shell.detail.video_shown_position
        );
        // Inside the same 50 ms tick window poll stays quiet (video-frame
        // wakes must not rebuild the view every frame).
        assert!(
            !shell.poll_video(100.32, &mut tx),
            "the 50 ms tick gate suppresses frame-rate rebuilds"
        );
        // Chrome hidden: no tick, shown frozen at the last tick/sample.
        shell.detail.chrome_visible = false;
        assert!(
            !shell.poll_video(100.9, &mut tx),
            "hidden chrome runs no display tick"
        );
        assert!(
            (shell.detail.video_shown_position - 10.3).abs() < 1e-9,
            "shown stays put while hidden, got {}",
            shell.detail.video_shown_position
        );
    }

    #[test]
    fn decompose_time_places_blanks_leading_places_like_the_old_format() {
        let (places, len) = decompose_time_places(3.4, 3);
        assert_eq!(len, 4);
        assert_eq!(places[0], Some(4), "tenths");
        assert_eq!(places[1], Some(3), "ones");
        assert_eq!(places[2], None, "tens blank");
        assert_eq!(places[3], None, "hundreds blank");

        let (places, _) = decompose_time_places(0.0, 3);
        assert_eq!(places[0], Some(0));
        assert_eq!(places[1], Some(0), "ones is always present");
        assert_eq!(places[2], None);

        let (places, len) = decompose_time_places(12.3, 3);
        assert_eq!(len, 4);
        assert_eq!([places[0], places[1], places[2]], [Some(3), Some(2), Some(1)]);

        let (places, _) = decompose_time_places(99.9, 3);
        assert_eq!([places[0], places[1], places[2]], [Some(9), Some(9), Some(9)]);
        let (places, len) = decompose_time_places(100.0, 3);
        assert_eq!(len, 4, "tenths + three integer places at 100 s");
        assert_eq!(
            [places[0], places[1], places[2], places[3]],
            [Some(0), Some(0), Some(0), Some(1)]
        );

        let (places, len) = decompose_time_places(3600.5, 3);
        assert_eq!(len, 5, "tenths + four integer places at 3600 s");
        assert_eq!(places[5], None, "beyond the value stays blank");
        assert_eq!(
            [places[0], places[1], places[2], places[3], places[4]],
            [Some(5), Some(0), Some(0), Some(6), Some(3)]
        );

        let (places, _) = decompose_time_places(9.99, 3);
        assert_eq!(
            [places[0], places[1], places[2]],
            [Some(0), Some(0), Some(1)],
            "9.99 rounds to 10.0 with the carry"
        );
        let (places, _) = decompose_time_places(-3.0, 3);
        assert_eq!([places[0], places[1]], [Some(0), Some(0)], "negatives clamp to 0");
    }

    #[test]
    fn time_digits_roll_on_carry_and_snap_on_jumps() {
        let mut shell = playing_shell("time-rolls");
        // Under the 60 s threshold the label stays in tenths format.
        shell.detail.video_duration = 45.0;
        shell.detail.video_shown_position = 9.8;
        shell.refresh_time_digits(100.0);
        let ones = &shell.detail.elapsed_rolls[1];
        assert_eq!(ones.digit, Some(9));
        assert_eq!(ones.pos, 9.0);
        assert!(!ones.active, "first decomposition snaps");

        // 9.8 -> 10.0: ones carries 9->0 rolling forward through the
        // duplicate 0 at position 10; tens appears by snap (blank->1);
        // tenths 8->0 is a two-step change, so it snaps like any jump.
        shell.detail.video_shown_position = 10.0;
        shell.refresh_time_digits(101.0);
        let ones = &shell.detail.elapsed_rolls[1];
        assert!(ones.active, "the carry rolls");
        assert_eq!(ones.from, 9.0);
        assert_eq!(ones.target, 10.0, "forward through the duplicate 0 row");
        let tens = &shell.detail.elapsed_rolls[2];
        assert_eq!(tens.digit, Some(1));
        assert_eq!(tens.pos, 1.0);
        assert!(!tens.active, "a blank place appearing snaps");
        let tenths = &shell.detail.elapsed_rolls[0];
        assert_eq!(tenths.digit, Some(0));
        assert!(!tenths.active, "a two-step tenths change snaps");

        assert!(shell.tick_time_digit_rolls(101.09), "mid-roll reports active");
        let ones = &shell.detail.elapsed_rolls[1];
        assert!(
            (ones.pos - 9.875).abs() < 1e-4,
            "ease-out cubic at t=0.5 is 0.875, got {}",
            ones.pos
        );
        assert!(shell.tick_time_digit_rolls(101.18));
        let ones = &shell.detail.elapsed_rolls[1];
        assert!(!ones.active);
        assert_eq!(ones.pos, 10.0, "settles on the duplicate 0 row");
        assert!(
            !shell.tick_time_digit_rolls(101.3),
            "settled rolls stop reporting activity"
        );

        // 10.0 -> 9.9 (backward over the boundary): ones 0->9 rolls
        // backward one step through the duplicate 9 row at position -1.
        shell.detail.video_shown_position = 9.9;
        shell.refresh_time_digits(102.0);
        let ones = &shell.detail.elapsed_rolls[1];
        assert!(ones.active);
        assert_eq!(ones.from, 0.0, "resting duplicate 0 normalizes to 0");
        assert_eq!(ones.target, -1.0);
        assert!(shell.tick_time_digit_rolls(102.2));
        assert_eq!(shell.detail.elapsed_rolls[1].pos, -1.0);

        // Scrubbing snaps even a single-step change: digits track the
        // finger exactly, with no roll lag.
        shell.detail.video_scrubbing = true;
        shell.detail.video_shown_position = 10.0;
        shell.refresh_time_digits(103.0);
        let ones = &shell.detail.elapsed_rolls[1];
        assert!(!ones.active, "scrubbing snaps");
        assert_eq!(ones.pos, 0.0);

        // Reduced motion snaps too.
        shell.detail.video_scrubbing = false;
        shell.ui.reduced_motion.set(true);
        shell.detail.video_shown_position = 11.0;
        shell.refresh_time_digits(104.0);
        let ones = &shell.detail.elapsed_rolls[1];
        assert!(!ones.active, "reduced motion snaps");
        assert_eq!(ones.pos, 1.0);
    }

    #[test]
    fn time_digits_snap_when_duration_first_lands() {
        let mut shell = playing_shell("time-total-load");
        shell.detail.video_duration = 0.0;
        shell.detail.video_shown_position = 0.0;
        shell.refresh_time_digits(100.0);
        assert_eq!(shell.detail.total_rolls[1].digit, Some(0));

        shell.detail.video_duration = 45.5;
        shell.refresh_time_digits(100.5);
        let tens = &shell.detail.total_rolls[2];
        assert_eq!(tens.digit, Some(4));
        assert!(!tens.active, "the total appearing on load snaps, no roll");
        assert_eq!(tens.pos, 4.0);
        let ones = &shell.detail.total_rolls[1];
        assert_eq!(ones.digit, Some(5));
        assert!(!ones.active, "a multi-step total change snaps");
        assert_eq!(ones.pos, 5.0);
    }

    #[test]
    fn time_label_format_selects_precision_by_total() {
        use super::super::format_mmss;
        use crate::state::{TimeLabelFormat, format_time_pair, time_label_format};
        for (total, expected) in [
            (-3.0, TimeLabelFormat::MinutesSeconds),
            (0.0, TimeLabelFormat::MinutesSeconds),
            (f64::NAN, TimeLabelFormat::MinutesSeconds),
            (f64::INFINITY, TimeLabelFormat::MinutesSeconds),
            (0.1, TimeLabelFormat::Tenths),
            (59.94, TimeLabelFormat::Tenths),
            (59.999, TimeLabelFormat::Tenths),
            (60.0, TimeLabelFormat::MinutesSeconds),
            (754.0, TimeLabelFormat::MinutesSeconds),
            (36000.0, TimeLabelFormat::MinutesSeconds),
        ] {
            assert_eq!(
                time_label_format(total),
                expected,
                "total {total} selects {expected:?}"
            );
        }
        assert_eq!(format_mmss(0.0), "0:00");
        assert_eq!(format_mmss(-3.0), "0:00");
        assert_eq!(format_mmss(59.6), "1:00", "rounding carries into minutes");
        assert_eq!(format_mmss(83.4), "1:23");
        assert_eq!(format_mmss(6000.0), "100:00", "minutes grow past 59");
        assert_eq!(format_time_pair(45.34, 52.1), "45.3 / 52.1");
        assert_eq!(format_time_pair(83.6, 125.2), "1:24 / 2:05");
        assert_eq!(format_time_pair(0.0, 0.0), "0:00 / 0:00");
    }

    #[test]
    fn decompose_mmss_places_carry_and_grow_minutes() {
        let places = decompose_mmss_places(59.6, 1);
        assert_eq!(
            [places[0], places[1], places[2]],
            [Some(0), Some(0), Some(1)],
            "59.6 rounds to 1:00"
        );
        let places = decompose_mmss_places(83.4, 2);
        assert_eq!(
            [places[0], places[1], places[2], places[3]],
            [Some(3), Some(2), Some(1), None],
            "1:23 blank-padded to the total's two minute places"
        );
        let places = decompose_mmss_places(6000.0, 1);
        assert_eq!(
            [places[0], places[1], places[2], places[3], places[4]],
            [Some(0), Some(0), Some(0), Some(0), Some(1)],
            "100 minutes grows a hundreds place (mmm:ss)"
        );
        let places = decompose_mmss_places(3599.6, 1);
        assert_eq!(
            [places[0], places[1], places[2], places[3]],
            [Some(0), Some(0), Some(0), Some(6)],
            "3599.6 rounds to 60:00"
        );
        let places = decompose_mmss_places(-3.0, 2);
        assert_eq!(
            [places[0], places[1], places[2], places[3]],
            [Some(0), Some(0), Some(0), None],
            "negatives clamp to 0:00"
        );
    }

    #[test]
    fn tenths_roll_on_single_steps_with_short_duration_and_land_exact() {
        let mut shell = playing_shell("time-tenths-roll");
        shell.detail.video_duration = 30.0;
        shell.detail.video_shown_position = 1.0;
        shell.refresh_time_digits(100.0);

        // One tenth forward rolls on the short tenths duration.
        shell.detail.video_shown_position = 1.1;
        shell.refresh_time_digits(100.1);
        let tenths = &shell.detail.elapsed_rolls[0];
        assert!(tenths.active, "a one-step tenths change rolls");
        assert_eq!(tenths.from, 0.0);
        assert_eq!(tenths.target, 1.0);
        assert!(
            (tenths.duration - TIME_TENTHS_ROLL_SECS).abs() < 1e-12,
            "tenths rolls take {}, not the integer {}", 
            tenths.duration, TIME_ROLL_SECS
        );
        assert!(shell.tick_time_digit_rolls(100.15));
        let tenths = &shell.detail.elapsed_rolls[0];
        assert!(
            (tenths.pos - 0.875).abs() < 1e-4,
            "ease-out cubic at t=0.5, got {}",
            tenths.pos
        );
        assert!(shell.tick_time_digit_rolls(100.21));
        let tenths = &shell.detail.elapsed_rolls[0];
        assert!(!tenths.active);
        assert_eq!(tenths.pos, 1.0, "lands exactly on the digit");

        // A multi-step jump snaps.
        shell.detail.video_shown_position = 1.5;
        shell.refresh_time_digits(101.0);
        let tenths = &shell.detail.elapsed_rolls[0];
        assert!(!tenths.active, "a multi-step change snaps");
        assert_eq!(tenths.pos, 5.0);

        // The snapping refresh (seeks/replays/loads) snaps even ±1.
        shell.detail.video_shown_position = 1.6;
        shell.refresh_time_digits_snapping(102.0);
        let tenths = &shell.detail.elapsed_rolls[0];
        assert!(!tenths.active, "the snapping refresh never rolls");
        assert_eq!(tenths.pos, 6.0);
    }

    #[test]
    fn tenths_roll_retargeted_mid_wrap_lands_on_the_next_digit() {
        let mut shell = playing_shell("time-tenths-wrap");
        shell.detail.video_duration = 30.0;
        shell.detail.video_shown_position = 0.9;
        shell.refresh_time_digits(100.0);

        // 0.9 -> 1.0: tenths 9->0 rolls forward through position 10.
        shell.detail.video_shown_position = 1.0;
        shell.refresh_time_digits(100.1);
        let tenths = &shell.detail.elapsed_rolls[0];
        assert!(tenths.active);
        assert_eq!(tenths.target, 10.0);

        // Re-targeted halfway to the next tenth: the roll continues
        // forward from the equivalent negative representative and
        // lands exactly on 1 — not a fractional offset, and not a
        // backwards sweep through every digit.
        assert!(shell.tick_time_digit_rolls(100.15));
        shell.detail.video_shown_position = 1.1;
        shell.refresh_time_digits(100.15);
        let tenths = &shell.detail.elapsed_rolls[0];
        assert!(tenths.active);
        assert!(
            (tenths.from - -0.125).abs() < 1e-4,
            "mid-roll 9.875 re-bases to -0.125, got {}",
            tenths.from
        );
        assert_eq!(tenths.target, 1.0);
        assert!(shell.tick_time_digit_rolls(100.26));
        let tenths = &shell.detail.elapsed_rolls[0];
        assert!(!tenths.active);
        assert_eq!(tenths.pos, 1.0);
    }

    #[test]
    fn mmss_digits_roll_on_carry_and_snap_blank_crossings() {
        let mut shell = playing_shell("time-mmss-roll");
        shell.detail.video_duration = 660.0;
        shell.detail.video_shown_position = 539.0;
        shell.refresh_time_digits(100.0);
        assert_eq!(
            shell.detail.time_format,
            crate::state::TimeLabelFormat::MinutesSeconds
        );
        let elapsed = &shell.detail.elapsed_rolls;
        assert_eq!(elapsed[2].digit, Some(8), "8:59 minutes ones");
        assert_eq!(elapsed[3].digit, None, "minutes tens blank at 8 min");

        // 8:59 -> 9:00: seconds ones carries 9->0 and minutes ones
        // 8->9, both single steps; seconds tens 5->0 is five steps.
        shell.detail.video_shown_position = 540.0;
        shell.refresh_time_digits(101.0);
        let ones = &shell.detail.elapsed_rolls[0];
        assert!(ones.active, "seconds ones carries");
        assert_eq!(ones.target, 10.0);
        assert!(
            (ones.duration - TIME_ROLL_SECS).abs() < 1e-12,
            "whole-seconds places keep the integer roll duration"
        );
        let minutes = &shell.detail.elapsed_rolls[2];
        assert!(minutes.active, "minutes ones steps");
        assert_eq!(minutes.target, 9.0);
        let tens = &shell.detail.elapsed_rolls[1];
        assert!(!tens.active, "seconds tens 5->0 snaps");
        assert_eq!(tens.pos, 0.0);
        assert!(shell.tick_time_digit_rolls(101.2));

        // 9:59 -> 10:00: the minutes tens place appears by snap.
        shell.detail.video_shown_position = 599.0;
        shell.refresh_time_digits_snapping(102.0);
        shell.detail.video_shown_position = 600.0;
        shell.refresh_time_digits(103.0);
        let minutes_tens = &shell.detail.elapsed_rolls[3];
        assert_eq!(minutes_tens.digit, Some(1));
        assert_eq!(minutes_tens.pos, 1.0);
        assert!(!minutes_tens.active, "a blank place appearing snaps");
        let minutes_ones = &shell.detail.elapsed_rolls[2];
        assert!(minutes_ones.active, "minutes ones carries 9->0");
        assert_eq!(minutes_ones.target, 10.0);
    }

    #[test]
    fn time_digits_snap_when_the_format_switches() {
        let mut shell = playing_shell("time-format-switch");
        // Unknown total decomposes as whole seconds: 0:09.
        shell.detail.video_duration = 0.0;
        shell.detail.video_shown_position = 9.0;
        shell.refresh_time_digits(100.0);
        assert_eq!(
            shell.detail.elapsed_rolls[0].digit,
            Some(9),
            "seconds ones at 0:09"
        );

        // The total lands short: the same indices now mean tenths and
        // ones, where both deltas would read as one-step rolls. The
        // switch snaps instead.
        shell.detail.video_duration = 30.0;
        shell.refresh_time_digits(101.0);
        assert_eq!(
            shell.detail.time_format,
            crate::state::TimeLabelFormat::Tenths
        );
        let tenths = &shell.detail.elapsed_rolls[0];
        assert_eq!(tenths.digit, Some(0));
        assert!(!tenths.active, "no roll across a format switch");
        assert_eq!(tenths.pos, 0.0);
        let ones = &shell.detail.elapsed_rolls[1];
        assert_eq!(ones.digit, Some(9));
        assert!(!ones.active, "no roll across a format switch");
        assert_eq!(ones.pos, 9.0);
    }

    #[test]
    fn buffering_stall_requires_playing_intent() {
        assert!(buffering_stall(true, true));
        assert!(!buffering_stall(true, false));
        assert!(
            !buffering_stall(false, true),
            "user-paused cache fill is not a buffering stall"
        );
        assert!(!buffering_stall(false, false));
    }

    #[test]
    fn buffering_onset_freezes_extrapolation_and_resume_reanchors() {
        let mut shell = playing_shell("buffering-freeze");
        shell.detail.video_duration = 45.0;
        shell.detail.video_shown_position = 10.0;
        shell.refresh_time_digits(100.0);

        // A tenths roll in flight at onset (0 -> 1 active).
        shell.detail.video_shown_position = 10.1;
        shell.refresh_time_digits(100.1);
        assert!(shell.detail.elapsed_rolls[0].active, "roll active pre-stall");

        // Stall onset 250 ms after the sample: the extrapolated shown
        // position folds into the anchor and freezes there.
        assert!(shell.apply_buffering(true, 100.25));
        assert!(shell.detail.buffering);
        assert!(
            (shell.detail.video_position - 10.25).abs() < 1e-9,
            "anchor folded to the shown position, got {}",
            shell.detail.video_position
        );
        assert!(
            (shell.video_display_position(110.0) - 10.25).abs() < 1e-9,
            "display frozen at the onset value"
        );
        // Digits hold at the frozen value (10.25 -> 10.3) and never roll on.
        assert_eq!(shell.detail.elapsed_rolls[0].digit, Some(3));
        assert!(!shell.apply_buffering(true, 101.0), "no flip while stalled");
        shell.refresh_time_digits(101.0);
        assert_eq!(shell.detail.elapsed_rolls[0].digit, Some(3));

        // Samples while stalled keep the frozen anchors (mpv still sits
        // at its stall point behind them) but refresh duration/cache.
        shell.apply_video_sample(10.0, 45.0, 20.0, 101.0);
        assert!((shell.video_display_position(102.0) - 10.25).abs() < 1e-9);
        assert_eq!(shell.detail.video_buffered, 20.0);
        // Poll runs no display tick while stalled: shown stays frozen.
        let mut tx = Tx::default();
        shell.poll_video(102.0, &mut tx);
        assert!(
            (shell.detail.video_shown_position - 10.25).abs() < 1e-9,
            "shown frozen through poll, got {}",
            shell.detail.video_shown_position
        );

        // Resume re-anchors the clock at the frozen point: no leap by
        // the stall duration, extrapolation continues 1:1.
        assert!(shell.apply_buffering(false, 110.0));
        assert!(!shell.detail.buffering);
        assert!((shell.video_display_position(110.0) - 10.25).abs() < 1e-9);
        assert!((shell.video_display_position(110.25) - 10.5).abs() < 1e-9);
        // The next clean sample resyncs to mpv's playhead.
        shell.apply_video_sample(10.1, 45.0, 45.0, 110.5);
        assert!((shell.video_display_position(110.5) - 10.1).abs() < 1e-9);
    }

    #[test]
    fn paused_intent_never_enters_a_buffering_stall() {
        let mut shell = playing_shell("buffering-paused");
        shell.detail.video_state = VideoState::Paused;
        assert!(!shell.apply_buffering(true, 100.25));
        assert!(!shell.detail.buffering);
        assert!(
            (shell.detail.video_position - 10.0).abs() < 1e-9,
            "anchors untouched while paused"
        );
    }

    #[test]
    fn volume_setter_is_the_shared_persisted_path() {
        let env = TestEnv::new("volume-shared");
        let mut shell = env.shell_with_posts(20);
        let model = shell.model().unwrap().clone();
        let state = || {
            let locked = model.settings.lock().unwrap();
            (locked.video_volume, locked.video_muted)
        };
        shell.set_video_volume(42.0);
        assert_eq!(state(), (42, false));
        // The Settings-slider path shares it (adds only its note).
        shell.set_volume(10.0);
        assert_eq!(state(), (10, false));
        // Raising the volume while muted unmutes on the same path.
        shell.update_settings(|settings| settings.video_muted = true);
        shell.set_video_volume(50.0);
        assert_eq!(state(), (50, false), "raising volume unmutes");
        // Zero leaves the mute state as it was.
        shell.update_settings(|settings| settings.video_muted = true);
        shell.set_video_volume(0.0);
        assert_eq!(state(), (0, true));
        // Fractional drags round like the settings slider always did.
        shell.set_video_volume(33.6);
        assert_eq!(state().0, 34);
    }

    #[test]
    fn video_speed_cycles_and_resets() {
        let env = TestEnv::new("video-speed");
        let mut shell = env.shell_with_posts(20);
        assert_eq!(shell.detail.video_speed, 1.0);
        shell.cycle_video_speed();
        assert_eq!(shell.detail.video_speed, 1.5);
        shell.cycle_video_speed();
        assert_eq!(shell.detail.video_speed, 2.0);
        shell.cycle_video_speed();
        assert_eq!(shell.detail.video_speed, 0.5);
        shell.cycle_video_speed();
        assert_eq!(shell.detail.video_speed, 1.0);
        shell.cycle_video_speed();
        assert_eq!(shell.detail.video_speed, 1.5);
        shell.reset_video();
        assert_eq!(
            shell.detail.video_speed, 1.0,
            "speed resets on a post change"
        );
    }

    #[test]
    fn background_pauses_playing_at_the_shown_position_without_auto_resume() {
        let mut shell = playing_shell("background-pause");
        shell.detail.chrome_deadline = Some(103.0);

        assert!(shell.pause_video_for_background(100.25));
        assert_eq!(shell.detail.video_state, VideoState::Paused);
        assert!(
            (shell.detail.video_position - 10.25).abs() < 1e-9,
            "the extrapolated position at backgrounding is kept: {}",
            shell.detail.video_position
        );
        assert!(!shell.detail.buffering);
        assert_eq!(shell.detail.chrome_deadline, None);
        assert!(shell.detail.video_backgrounded);

        // While buffering-stalled the shown position is the frozen stall
        // point, and that is what backgrounding keeps.
        shell.detail.video_state = VideoState::Playing;
        shell.detail.video_backgrounded = false;
        shell.detail.buffering = true;
        assert!(shell.pause_video_for_background(100.25));
        assert!(
            (shell.detail.video_position - 10.25).abs() < 1e-9,
            "stall-frozen position kept: {}",
            shell.detail.video_position
        );
        assert!(!shell.detail.buffering, "the stall flag clears on pause");

        // Android fires onPause (focus) then onStop (visibility) back to
        // back; the second signal must be a no-op.
        assert!(!shell.pause_video_for_background(100.3));
        assert_eq!(shell.detail.video_state, VideoState::Paused);

        // Returning to the foreground clears the flag but never resumes:
        // the user taps play.
        assert!(shell.note_video_foregrounded(200.0));
        assert!(!shell.detail.video_backgrounded);
        assert_eq!(
            shell.detail.video_state,
            VideoState::Paused,
            "no surprise auto-resume on foreground"
        );
        assert!((shell.detail.video_position - 10.25).abs() < 1e-9);

        // Re-entering detail media keeps the paused session instead of
        // reopening it into playback.
        shell.ensure_detail_media();
        assert_eq!(shell.detail.video_state, VideoState::Paused);
    }

    #[test]
    fn background_during_opening_neither_wedges_nor_times_out_the_open() {
        let mut shell = playing_shell("background-opening");
        shell.detail.video_state = VideoState::Opening {
            request: 1,
            id: shell.current_video_id().expect("current video"),
        };
        shell.detail.video_wait_started = 10.0;

        assert!(shell.pause_video_for_background(11.0));
        assert!(matches!(
            shell.detail.video_state,
            VideoState::Opening { .. }
        ));
        assert!(shell.detail.video_backgrounded);

        // The open timeout cannot fire while backgrounded, however much
        // clock time passes unseen.
        let mut tx = Tx::default();
        shell.poll_video(10_000.0, &mut tx);
        assert!(
            matches!(shell.detail.video_state, VideoState::Opening { .. }),
            "background time must not fail a healthy open"
        );

        // Foregrounding re-anchors the timeout at return time.
        assert!(shell.note_video_foregrounded(2_000.0));
        assert!(!shell.detail.video_backgrounded);
        assert_eq!(shell.detail.video_wait_started, 2_000.0);
        assert!(
            matches!(shell.detail.video_state, VideoState::Opening { .. }),
            "still opening after foreground; accept attaches it paused"
        );
    }

    #[test]
    fn background_leaves_user_pause_and_terminal_states_alone() {
        let mut shell = playing_shell("background-states");
        shell.detail.video_state = VideoState::Paused;
        assert!(!shell.pause_video_for_background(100.25));
        assert!(!shell.detail.video_backgrounded);
        assert_eq!(shell.detail.video_state, VideoState::Paused);

        shell.detail.video_state = VideoState::Ended;
        assert!(!shell.pause_video_for_background(100.25));
        assert_eq!(shell.detail.video_state, VideoState::Ended);

        shell.detail.video_state = VideoState::Idle;
        assert!(!shell.pause_video_for_background(100.25));
        assert_eq!(shell.detail.video_state, VideoState::Idle);

        // A foreground signal with no preceding background is a no-op.
        assert!(!shell.note_video_foregrounded(100.25));
    }

    #[test]
    fn hud_video_lines_fit_a_phone_width_window() {
        let env = TestEnv::new("hud-video-fit");
        let mut shell = env.shell_with_posts(20);
        let (index, id) = video_fixture(&mut shell);
        shell.page = Page::Detail;
        shell.detail.index = index;
        shell.detail.video_request = Some((id, 1));
        shell.detail.video_state = VideoState::Playing;
        shell.detail.video_stats = crate::detail::video::format_stats_lines(
            "H.264 / AVC / MPEG-4 AVC / MPEG-4 part 10",
            "mediacodec-copy",
            (3840, 2160),
            (1920, 1080),
            120.0,
            Some(120.0),
            12345,
            6789,
            123456,
        );
        shell
            .model()
            .expect("fixture model")
            .settings
            .lock()
            .unwrap()
            .perf_hud = true;

        let mut rt = rune::Runtime::new(shell, view, (390.0, 844.0), rune::Env::new(true, 3.0));
        for _ in 0..3 {
            rt.frame(1.0 / 60.0);
        }
        let (overlay, _) = rt.presented("hud-overlay").expect("hud overlay");
        assert!(
            overlay[0] >= 0.0 && overlay[0] + overlay[2] <= 390.0 + 0.5,
            "the video HUD overflows a phone-width window: {overlay:?}"
        );
        for key in ["hud-video-1", "hud-video-2"] {
            let (line, _) = rt.presented(key).expect("hud video line");
            assert!(
                line[0] >= overlay[0] && line[0] + line[2] <= overlay[0] + overlay[2] - 8.0 + 0.5,
                "{key} escapes the overlay padding: line {line:?} overlay {overlay:?}"
            );
        }
        // Rects alone cannot prove non-truncation (text rects stretch to
        // the box), so read the drawn text: a snapshot run's `display`
        // is elided when truncated. The worst-case lines must be drawn
        // in full, with no ellipsis.
        let snap = rt.frame_snapshot(1.0 / 60.0);
        let drawn = |key: &str| {
            let mut text = String::new();
            for cmd in &snap.snapshot.commands {
                if let rune::PaintCommand::Text(run) = cmd
                    && run.key.as_deref() == Some(key)
                {
                    text.push_str(&run.display);
                }
            }
            text
        };
        assert_eq!(
            drawn("hud-video-1"),
            "H.264 · mediacodec-copy · 3840x2160→1920x1080",
            "line 1 drawn in full at 390 pt"
        );
        assert_eq!(
            drawn("hud-video-2"),
            "120.0/120 fps · vo 12345 · dec 6789 · push 123456",
            "line 2 drawn in full at 390 pt"
        );
    }
}
