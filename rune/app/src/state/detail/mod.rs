//! Detail state: pager/zoom, viewport, media maps, video session and sheet flags.

mod ambient;
mod media;
mod video;

use std::cell::Cell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;

use leafbooru_core::contain_size;
use leafbooru_core::models::PostId;
use rune::Image;

use crate::detail::dismiss::Dismiss;
use crate::detail::pager::Pager;
use crate::detail::video::VideoSession;
use crate::detail::zoom::{Size as ZoomSize, Zoom};
use ambient::DetailAmbient;

use super::Shell;

pub(crate) use video::VideoState;

/// Digit places tracked by the rolling time label: index 0 is tenths,
/// 1 is ones, then tens/hundreds/... — 8 places cover any real runtime.
pub(crate) const TIME_ROLL_PLACES: usize = 8;

/// How long the sheet's scroll offset must sit still (poll clock) before
/// the frosted panel gets its backdrop blur back after a scroll.
pub(crate) const SHEET_FROST_SETTLE_SECS: f64 = 0.15;

/// One odometer digit cell of the video time label. `pos` is the column's
/// continuous digit position (resting values are whole digits; a roll
/// animates `from → target`, which may be -1 or 10 across a 9↔0 wrap —
/// the view's column has duplicate 9/0 rows at both ends for exactly
/// that). `digit` is the place's current digit (`None` = blank leading
/// place). Rolls are ticked manually in poll like the pager, so they
/// play identically in instant poll commits.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct DigitRoll {
    pub(crate) pos: f32,
    pub(crate) from: f32,
    pub(crate) target: f32,
    pub(crate) start: f64,
    pub(crate) duration: f64,
    pub(crate) active: bool,
    pub(crate) digit: Option<u8>,
}

/// Totals below this keep a tenths digit; at or above it the label drops
/// the decimal entirely (`m:ss`). 60 s is where the tenths digit stops
/// carrying information (a tenth of a minute) and the minutes format
/// becomes the natural reading, so the spin there is pure noise. The
/// format is chosen from the total alone, so it is fixed for a video
/// once the total is known; an unknown/zero total (opening, a live-ish
/// stream with no duration) reads as whole seconds, where a tenths
/// digit would be meaningless.
pub(crate) const TIME_TENTHS_MAX_SECS: f64 = 60.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum TimeLabelFormat {
    /// Raw seconds with a rolling tenths place (`45.3 / 52.1`).
    Tenths,
    /// Whole seconds, minutes past 59 kept as `mmm:ss` (`1:23`, `125:04`).
    #[default]
    MinutesSeconds,
}

pub(crate) fn time_label_format(total: f64) -> TimeLabelFormat {
    if total.is_finite() && total > 0.0 && total < TIME_TENTHS_MAX_SECS {
        TimeLabelFormat::Tenths
    } else {
        TimeLabelFormat::MinutesSeconds
    }
}

fn clamped_seconds(value: f64) -> f64 {
    if value.is_finite() && value > 0.0 {
        value
    } else {
        0.0
    }
}

/// `m:ss` for a seconds value, rounded to the nearest second (the carry
/// `59.6 → 1:00` falls out of the division); minutes grow past 59
/// (`mmm:ss`) instead of adding an hours place.
pub(crate) fn format_mmss(value: f64) -> String {
    let total = clamped_seconds(value).round() as i64;
    format!("{}:{:02}", total / 60, total % 60)
}

/// The time label as plain text, in the format its total selects. Used
/// for the a11y value and as the poll change-detection string.
pub(crate) fn format_time_pair(elapsed: f64, total: f64) -> String {
    match time_label_format(total) {
        TimeLabelFormat::Tenths => {
            format!("{:.1} / {:.1}", clamped_seconds(elapsed), clamped_seconds(total))
        }
        TimeLabelFormat::MinutesSeconds => {
            format!("{} / {}", format_mmss(elapsed), format_mmss(total))
        }
    }
}

/// The open copy menu (detail Ctrl+C on video / Ctrl+Shift+C): presence
/// means open; `selected` indexes the current menu items (see
/// `state::shortcuts::copy_menu_items`), kept on an enabled row by the
/// menu key handler. Cleared on page change, detail close and selection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct CopyMenuState {
    pub(crate) selected: usize,
}

/// The open tag-chip menu (long-press / right-click on a sheet tag chip):
/// presence means open; `selected` indexes the current menu items (see
/// `state::tag_menu::tag_menu_items`), which depend on the live query.
/// Cleared on page change, detail close, sheet close and selection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TagMenuState {
    pub(crate) tag: String,
    pub(crate) selected: usize,
}

/// Transient double-tap feedback shown over a video post.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DetailFeedback {
    Back10,
    Forward10,
    Pause,
    Play,
}

pub(crate) struct DetailState {
    pub(crate) pager: Pager,
    pub(crate) zoom: Zoom,
    /// Swipe-up/down dismiss: live offset, spring-back and slide-out.
    pub(crate) dismiss: Dismiss,
    /// The page-level 64 px ambient texture and its per-post blur cache.
    pub(crate) ambient: DetailAmbient,
    pub(crate) index: usize,
    /// Post index detail opened at. A close whose settled index still
    /// equals this leaves the grid offset untouched; a moved index follows.
    pub(crate) opened_index: usize,
    pub(crate) width: f32,
    pub(crate) height: f32,
    pub(crate) paths: HashMap<PostId, Result<PathBuf, String>>,
    /// Least-recently used order for [`Self::paths`]; newest at the back.
    pub(crate) path_order: VecDeque<PostId>,
    /// Downloaded video files; never decoded as images.
    pub(crate) video_paths: HashMap<PostId, PathBuf>,
    pub(crate) images: HashMap<PostId, Image>,
    /// Least-recently used order for [`Self::images`]; newest at the back.
    pub(crate) image_order: VecDeque<PostId>,
    /// Native pixels for the current static post while zoomed.
    pub(crate) full_image: Option<(PostId, Image)>,
    pub(crate) full_ready_seen: bool,
    /// Large non-video posts the user tapped to load past the size gate,
    /// for this detail session.
    pub(crate) large_approved: HashSet<PostId>,
    /// The next media element to mount (image/video) fades in; set on
    /// open, consumed by the first media build (see `media_enter_transition`).
    pub(crate) media_fade_pending: Cell<bool>,
    pub(crate) requests: HashMap<PostId, u64>,
    pub(crate) next_request: u64,
    /// The attached session; only the UI thread owns it.
    pub(crate) video: Option<(PostId, VideoSession)>,
    /// Identity of the most recent open attempt, kept on failure so a late
    /// answer can never attach to a different request or post.
    pub(crate) video_request: Option<(PostId, u64)>,
    pub(crate) video_next_request: u64,
    pub(crate) video_state: VideoState,
    pub(crate) video_error: Option<String>,
    pub(crate) buffering: bool,
    /// Committed position/duration label; a sample commits only on a change.
    pub(crate) video_ui_text: String,
    /// Last sampled playhead/duration, in seconds, for the scrub bar.
    pub(crate) video_position: f64,
    /// Position the chrome renders at: the sampled playhead extrapolated
    /// to `ui.now` while playing (see `Shell::video_display_position`),
    /// refreshed by poll ticks and seeks. Equals `video_position` whenever
    /// extrapolation is gated off (paused, buffering, scrubbing).
    pub(crate) video_shown_position: f64,
    /// True while the seek bar is being dragged: extrapolation is off and
    /// the shown position is exactly the drag target, with no lag.
    pub(crate) video_scrubbing: bool,
    /// Last extrapolated-display tick (`ui.now` seconds). Poll also runs
    /// on every video-frame wake, so the 50 ms display cadence is gated
    /// on this instead of rebuilding the view per frame.
    pub(crate) video_display_tick_at: f64,
    /// Per-place roll state for the elapsed and total time-label digits;
    /// refreshed from the shown position/duration whenever either moves.
    pub(crate) elapsed_rolls: [DigitRoll; TIME_ROLL_PLACES],
    pub(crate) total_rolls: [DigitRoll; TIME_ROLL_PLACES],
    /// The format `elapsed_rolls`/`total_rolls` are currently decomposed
    /// in. A refresh that would switch it (the total landing at load)
    /// snaps every place instead of rolling across place meanings.
    pub(crate) time_format: TimeLabelFormat,
    pub(crate) video_duration: f64,
    /// Cached extent in seconds (0 when a local file has no cache).
    pub(crate) video_buffered: f64,
    /// Playback speed for this session; reset to 1.0 on a post change.
    pub(crate) video_speed: f64,
    pub(crate) video_sampled_at: f64,
    /// `ui.last_now` when the current open request was issued; the wait is
    /// bounded from here so a stream that never opens goes idle.
    pub(crate) video_wait_started: f64,
    /// Unified detail chrome visibility (back/counter/arrows/tags + video
    /// controls). Tap toggles it manually; it auto-hides only while a video
    /// is playing. Visibility persists across pager page changes; opening
    /// detail fresh starts visible.
    pub(crate) chrome_visible: bool,
    pub(crate) chrome_deadline: Option<f64>,
    /// Set when input revealed/toggled hidden chrome; `poll` must report it.
    pub(crate) chrome_dirty: bool,
    /// Chrome visibility captured on drag Down, before pointer-move reveals;
    /// a clean tap restores the opposite of this.
    pub(crate) chrome_was_visible_at_drag_start: bool,
    /// Set when a drag release hands off to the pager; the resulting swipe
    /// page change resets zoom (chevron/keyboard steps keep it).
    pub(crate) reset_zoom_on_page_change: bool,
    /// Pending tap-to-toggle: fires after the double-tap window unless a
    /// second tap (double-tap) cancels it.
    pub(crate) chrome_toggle_at: Option<f64>,
    pub(crate) chrome_toggle_to: bool,
    /// When the delayed tap-toggle last fired and the visibility it found:
    /// a slow double-tap (past the debounce, inside Rune's 500 ms
    /// double-click window) restores this, so the double-tap leaves
    /// chrome untouched.
    pub(crate) chrome_toggle_fired: Option<(f64, bool)>,
    /// Settle target captured at drag Down while the pager was settling:
    /// a tap release snaps to it (a drag release discards it and catches
    /// the fractional page instead).
    pub(crate) settle_target_at_down: Option<f32>,
    /// Last tap release (`Tx::clock` seconds, x, y): the app's own tap
    /// pairing backstop. Rune's pairing misses when tap 2 lands outside
    /// its 40 pt multi-tap slop (`clicks` stays 1, no double-press), but
    /// a tap this soon and this close is still the second tap of a pair
    /// and must not arm a toggle either.
    pub(crate) last_tap_up: Option<(f64, f32, f32)>,
    /// The current press is the second tap of a double-tap (`Drag::clicks`
    /// >= 2 on Down): its release must not arm a tap-toggle.
    pub(crate) chrome_tap_suppressed: bool,
    /// Last pointer position seen by hover tracking (desktop chrome reveal).
    pub(crate) hover_last: [f32; 2],
    /// `Tx::clock` stamp of the last real pointer move (position actually
    /// changed; the synthetic zero-delta hover refresh does not count).
    /// The video-cursor hide is gated on stillness since this stamp, and
    /// any move while chrome is shown re-arms the auto-hide deadline.
    pub(crate) hover_moved_at: Option<f64>,
    /// Last applied video-cursor visibility request (desktop): true while
    /// the OS cursor is hidden over playing video with chrome hidden. Polled
    /// against [`Shell::video_cursor_should_hide`] so transitions apply
    /// exactly once.
    pub(crate) cursor_hidden: bool,
    /// Preformatted two-line video stats for the debug HUD, sampled at
    /// poll cadence while playing.
    pub(crate) video_stats: crate::detail::video::VideoStats,
    /// The window went to the background (Android `onPause`/`onStop`,
    /// desktop minimised/occluded) while a video was playing or opening
    /// and has not come back yet. While set, playback is paused at its
    /// seek position and a session that attaches late attaches paused;
    /// foregrounding clears it without resuming (the user taps play).
    pub(crate) video_backgrounded: bool,
    /// Video fullscreen toggle (Android: orientation lock; desktop: window
    /// fullscreen). Reset with the video session.
    pub(crate) video_fullscreen: bool,
    pub(crate) sheet: bool,
    /// The sheet's scroll viewport moved recently: the panel drops its
    /// backdrop-blur (σ→0, fill unchanged) while this is set, because
    /// re-blurring the dimmed media behind a scrolling sheet costs
    /// several ms per frame on the phone GPU (owner measurement
    /// 2026-12-11: sheet scroll 34 ms plain vs 40-42 frosted). Set from
    /// the sheet's `on_scroll_offset`, cleared by poll after
    /// [`SHEET_FROST_SETTLE_SECS`] of stillness. Shared cell: the scroll
    /// callback has no `&mut Shell`.
    pub(crate) sheet_moving: Rc<Cell<bool>>,
    /// Last sheet scroll offset from `on_scroll_offset`, shared with poll's
    /// settle tracking (the callback has no `&mut Shell`).
    pub(crate) sheet_offset: Rc<Cell<f32>>,
    /// Poll-side settle tracking for the frost gate: the last sheet
    /// offset poll saw and the poll time it last changed at.
    pub(crate) sheet_last_offset: f32,
    pub(crate) sheet_last_move_at: f64,
    /// The open copy menu, if any (see [`CopyMenuState`]).
    pub(crate) copy_menu: Option<CopyMenuState>,
    /// The open tag-chip menu, if any (see [`TagMenuState`]).
    pub(crate) tag_menu: Option<TagMenuState>,
    /// The current gesture was handed from a zoom pan to the pager; the pager
    /// owns the rest of it and the zoom must not pan until the finger lifts.
    pub(crate) pager_handoff: bool,
    pub(crate) image_ready_seen: bool,
    pub(crate) drag_last: [f32; 2],
    pub(crate) drag_tracker: crate::detail::velocity::VelocityTracker,
}

impl Default for DetailState {
    fn default() -> Self {
        Self {
            pager: Pager::new(),
            zoom: Zoom::new(),
            dismiss: Dismiss::default(),
            ambient: DetailAmbient::default(),
            index: 0,
            opened_index: 0,
            width: 0.0,
            height: 0.0,
            paths: HashMap::new(),
            path_order: VecDeque::new(),
            video_paths: HashMap::new(),
            images: HashMap::new(),
            image_order: VecDeque::new(),
            full_image: None,
            full_ready_seen: false,
            large_approved: HashSet::new(),
            media_fade_pending: Cell::new(false),
            requests: HashMap::new(),
            next_request: 1,
            video: None,
            video_request: None,
            video_next_request: 1,
            video_state: VideoState::Idle,
            video_error: None,
            buffering: false,
            video_ui_text: String::new(),
            video_position: 0.0,
            video_shown_position: 0.0,
            video_scrubbing: false,
            video_display_tick_at: 0.0,
            elapsed_rolls: [DigitRoll::default(); TIME_ROLL_PLACES],
            total_rolls: [DigitRoll::default(); TIME_ROLL_PLACES],
            time_format: TimeLabelFormat::default(),
            video_duration: 0.0,
            video_buffered: 0.0,
            video_speed: 1.0,
            video_sampled_at: 0.0,
            video_wait_started: 0.0,
            chrome_visible: true,
            chrome_deadline: None,
            chrome_dirty: false,
            chrome_was_visible_at_drag_start: true,
            reset_zoom_on_page_change: false,
            chrome_toggle_at: None,
            chrome_toggle_to: true,
            chrome_toggle_fired: None,
            settle_target_at_down: None,
            last_tap_up: None,
            chrome_tap_suppressed: false,
            hover_last: [-1.0e9, -1.0e9],
            hover_moved_at: None,
            cursor_hidden: false,
            video_stats: crate::detail::video::VideoStats::default(),
            video_backgrounded: false,
            video_fullscreen: false,
            sheet: false,
            sheet_moving: Rc::new(Cell::new(false)),
            sheet_offset: Rc::new(Cell::new(0.0)),
            sheet_last_offset: 0.0,
            sheet_last_move_at: 0.0,
            copy_menu: None,
            tag_menu: None,
            pager_handoff: false,
            image_ready_seen: false,
            drag_last: [0.0; 2],
            drag_tracker: Default::default(),
        }
    }
}

impl Shell {
    pub(crate) fn open_detail(&mut self, index: usize) {
        let count = self.post_count();
        if count == 0 {
            return;
        }
        self.page = super::Page::Detail;
        self.grid.saved_grid_offset = self.grid.offset.get();
        self.grid.saved_grid_anchor = {
            let tiles = self.grid.tiles.borrow();
            crate::grid::layout::scroll_anchor(&tiles, self.grid.saved_grid_offset)
        };
        self.grid.open_grid_offset = self.grid.offset.get();
        self.clear_return_highlight();
        self.detail.index = index.min(count - 1);
        self.detail.opened_index = self.detail.index;
        self.detail.pager_handoff = false;
        self.detail.chrome_toggle_at = None;
        self.detail.chrome_toggle_fired = None;
        self.detail.last_tap_up = None;
        self.detail.dismiss.reset();
        self.detail.settle_target_at_down = None;
        self.detail.reset_zoom_on_page_change = false;
        self.detail.ambient.clear();
        self.detail.large_approved.clear();
        self.detail.media_fade_pending.set(true);
        self.detail.zoom.reset();
        self.detail.pager.set_count(count);
        self.detail.pager.set_scale_factor(self.ui.scale.get());
        self.detail.pager.set_width(self.detail.width.max(1.0));
        self.detail.pager.jump_to(self.detail.index as f32);
        self.on_detail_index_changed();
        self.update_zoom_bounds();
        self.ensure_detail_media();
        // A fresh open always starts with chrome shown, whatever the last
        // detail session left behind; page changes within detail preserve
        // visibility instead (see `sync_detail`).
        self.detail.chrome_visible = true;
        self.detail.chrome_deadline = None;
        self.detail.chrome_tap_suppressed = false;
        self.clear_feedback_toast();
        self.refresh_detail_ambient();
        crate::detail::video::set_system_immersive(true);
    }

    /// Close to the grid at the last poll-clock stamp (`ui.now`): the
    /// follow/highlight entry point for callers without a `Tx` (tests;
    /// production callers pass a `Tx::clock` stamp to `close_detail_at`).
    #[cfg(test)]
    pub(crate) fn close_detail(&mut self) {
        let now = self.ui.now;
        self.close_detail_inner(true, now);
    }

    /// Close to the grid, stamping the return highlight from `now` (a
    /// `Tx::clock` reading; poll passes its own clock).
    pub(crate) fn close_detail_at(&mut self, now: f64) {
        self.close_detail_inner(true, now);
    }

    /// Close without follow or highlight: the tag-push and search-replace
    /// paths, where the posts (or the frame below) are being replaced and
    /// the snapshot already captured the pre-open grid state.
    pub(crate) fn close_detail_no_follow(&mut self) {
        self.close_detail_inner(false, self.ui.now);
    }

    fn close_detail_inner(&mut self, follow: bool, now: f64) {
        // Resolve the settled post before any teardown: the grid return
        // position and the highlight both name it. Live follow in
        // `sync_detail` already moved `saved_grid_offset` here; recomputing
        // keeps every close path (including a dismiss released before the
        // next settle tick) on the current post. An unmoved index leaves
        // the saved offset exactly as it was at open.
        let highlight = (follow && self.page == super::Page::Detail)
            .then(|| {
                let count = self.post_count();
                let current = if self.detail.pager.count() > 0 {
                    self.detail.pager.current()
                } else {
                    self.detail.index
                }
                .min(count.saturating_sub(1));
                if current != self.detail.opened_index
                    && let Some(offset) = self.follow_offset_for(current)
                {
                    self.grid.saved_grid_offset = offset;
                    // Followed landing wins over the open-time anchor.
                    self.grid.saved_grid_anchor = None;
                }
                self.model()
                    .and_then(|model| model.post_at(current))
                    .map(|post| post.id)
                    .or_else(|| self.grid.tiles.borrow().get(current).map(|tile| tile.id))
            })
            .flatten();
        self.page = super::Page::Grid;
        if let Some(id) = highlight {
            self.set_return_highlight(id, now);
        }
        crate::detail::video::set_system_immersive(false);
        // The grid remounts on return, but no search content changed:
        // suppress the content enter transition for that mount (the
        // page crossfade plays instead). See `suppress_next_content_enter`.
        self.grid.suppress_next_content_enter.set(true);
        self.grid.restore_scroll_frames = 3;
        self.reset_video();
        self.detail.zoom.reset();
        self.detail.pager.set_count(0);
        self.detail.requests.clear();
        self.detail.images.clear();
        self.detail.image_order.clear();
        self.detail.full_image = None;
        self.detail.full_ready_seen = false;
        self.detail.paths.clear();
        self.detail.path_order.clear();
        self.detail.sheet = false;
        self.detail.copy_menu = None;
        self.detail.tag_menu = None;
        self.detail.large_approved.clear();
        self.detail.pager_handoff = false;
        self.detail.dismiss.reset();
        self.detail.ambient.clear();
        // Progress for running registry downloads (and a pending
        // download-then-copy) survives the trip to the grid: reopening the
        // post shows the same download continuing, not a restart.
        let pending_id = self.pending_copy.as_ref().map(|job| job.post_id);
        if let Some(model) = self.model().cloned() {
            let running = model.detail_download_running_ids();
            model.retain_detail_progress(|id| {
                running.contains(&id) || Some(id) == pending_id
            });
        }
    }

    pub(crate) fn step_detail(&mut self, delta: i32) {
        let count = self.post_count();
        if count == 0 {
            return;
        }
        // Chain from the in-flight target when settling, so rapid repeats
        // keep stepping instead of re-targeting the same page.
        let base = if self.detail.pager.is_animating() {
            self.detail.pager.target_page().round() as i32
        } else {
            self.detail.pager.current() as i32
        };
        let next = (base + delta).clamp(0, count as i32 - 1);
        // Animate: the pager settles over ~0.3 s and the ambient blend
        // follows the fractional page (sync_detail flips the index at the
        // midpoint, poll ticks the settle).
        let reduced = self.ui.reduced_motion.get();
        self.detail.pager.animate_to(next as f32, reduced);
        self.sync_detail();
    }

    pub(crate) fn jump_detail(&mut self, index: usize) {
        let count = self.post_count();
        if count == 0 {
            return;
        }
        self.detail.pager.jump_to(index.min(count - 1) as f32);
        self.sync_detail();
        self.refresh_detail_ambient();
    }

    pub(crate) fn sync_detail(&mut self) {
        let index = self
            .detail
            .pager
            .current()
            .min(self.post_count().saturating_sub(1));
        if index != self.detail.index {
            // Chrome visibility persists across page changes within detail;
            // only a fresh open resets it (see `open_detail`).
            self.detail.index = index;
            // The copy menu belongs to the post it opened on.
            self.detail.copy_menu = None;
            // Live follow: the grid is unmounted under detail, so moving
            // the saved return offset here is the whole follow — closing
            // (any path) then restores to this post. `open_grid_offset`
            // keeps the pre-open position for a tag-push snapshot. The
            // followed pixel offset wins over the open-time anchor (which
            // names the originally opened post), so clear it; a later
            // resize re-captures a fresh anchor from the settled offset.
            if let Some(offset) = self.follow_offset_for(index) {
                self.grid.saved_grid_offset = offset;
                self.grid.saved_grid_anchor = None;
            }
            if self.detail.reset_zoom_on_page_change {
                self.detail.reset_zoom_on_page_change = false;
                self.detail.zoom.reset();
            }
            self.on_detail_index_changed();
            self.ensure_detail_media();
        } else if !self.detail.pager.is_animating() {
            // A drag that snapped back never changed page; drop the request.
            self.detail.reset_zoom_on_page_change = false;
        }
        self.update_zoom_bounds();
    }

    pub(crate) fn update_zoom_bounds(&mut self) {
        let viewport = ZoomSize::new(self.detail.width.max(0.0), self.detail.height.max(0.0));
        let post = self
            .model()
            .and_then(|model| model.post_at(self.detail.index));
        let aspect = post
            .as_ref()
            .map(|post| {
                if post.height == 0 {
                    1.0
                } else {
                    post.width as f32 / post.height as f32
                }
            })
            .unwrap_or(1.0);
        let (width, height) = contain_size(viewport.width, viewport.height, aspect);
        // Dynamic zoom ceiling for images, from the post's reported native
        // dimensions capped by what the tiers deliver: Zoom derives it
        // from the contained size set below. Animated images take the
        // same rule (they are still images). Videos keep the fixed cap:
        // a live decoded surface is GPU-bound and there is no
        // pixel-peeping need (owner asked for images). Images with no
        // reported dimensions get the dynamic floor instead of the
        // fixed cap — there is no file size to derive a ceiling from,
        // and the old 5x invited over-zooming blur.
        let (native, delivered_max, fallback_max) = match &post {
            Some(post) if !post.is_video() && post.width > 0 && post.height > 0 => {
                let animated = self.detail_post_animated(post.id);
                (
                    Some(ZoomSize::new(post.width as f32, post.height as f32)),
                    Some(crate::detail::media::delivered_max_px(
                        post.width.max(post.height) as f32,
                        animated,
                        self.ui.scale.get(),
                    )),
                    crate::detail::zoom::DYNAMIC_MIN_SCALE,
                )
            }
            // A video: the fixed cap, unchanged.
            Some(post) if post.is_video() => (None, None, crate::detail::zoom::FIXED_MAX_SCALE),
            // No post (layout before the page lands): the fixed cap.
            None => (None, None, crate::detail::zoom::FIXED_MAX_SCALE),
            // An image without reported dimensions: the dynamic floor.
            _ => (None, None, crate::detail::zoom::DYNAMIC_MIN_SCALE),
        };
        self.detail.zoom.set_bounds_and_native(
            viewport,
            ZoomSize::new(width, height),
            native,
            delivered_max,
            fallback_max,
        );
    }
}
