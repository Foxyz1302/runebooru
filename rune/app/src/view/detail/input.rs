//! Detail input handlers: layout, drag, magnify, wheel and double-press.

use std::time::Duration;

use rune::{Drag, Key, KeyEvent, MagnifyEvent, Phase, PointerEvent, Tx, WheelEvent};

use crate::detail::dismiss::DismissPhase;
use crate::detail::pager::{DragAxis, Point};
use crate::state::Shell;
use crate::util::env::detail_log;

/// Tab in detail toggles the tags sheet instead of cycling focus (owner
/// request). Rune's routing puts built-in Tab navigation *before* the
/// focused `App::on_key` fallback but *after* an ancestor's
/// `on_key_preview`, so Tab is claimed here on the detail root: the
/// preview covers a focused chrome button, while app `on_key` covers
/// the nothing-focused case with the same decision. The decision itself
/// (`state::shortcuts::detail_shortcut`) keeps text fields native (the
/// preview also runs for them), settings modal ownership, and
/// Shift+Tab navigation. Nothing else is previewed — the Escape stack
/// and paging keys keep their existing handlers untouched.
pub(crate) fn key_preview(s: &mut Shell, key: &KeyEvent, tx: &mut Tx) -> bool {
    // The copy menu owns the keyboard while open: claim Tab here so
    // Rune's focus navigation cannot cycle behind it (every other menu
    // key flows through `app::on_key`). The tag-chip menu is the same.
    if (s.detail.copy_menu.is_some() || s.detail.tag_menu.is_some()) && matches!(key.key, Key::Tab) {
        return true;
    }
    if !matches!(key.key, Key::Tab) {
        return false;
    }
    match s.detail_shortcut_for(key, tx.text_focused()) {
        Some(crate::state::DetailShortcut::ToggleSheet) => {
            s.apply_detail_shortcut(crate::state::DetailShortcut::ToggleSheet, tx)
        }
        _ => false,
    }
}

/// Minimum vertical travel (logical px) for a release to dismiss the post.
const DISMISS_DISTANCE: f32 = 140.0;
/// Minimum vertical travel before a flick counts on velocity alone.
const DISMISS_MIN_DISTANCE: f32 = 60.0;
/// Release speed (logical px/s) that dismisses after a short vertical flick.
const DISMISS_VELOCITY: f32 = 1200.0;
/// The drag must be this much more vertical than horizontal to dismiss. The
/// pager's own axis lock is stricter still, so a drag it treats as horizontal
/// never dismisses here either.
const DISMISS_VERTICAL_RATIO: f32 = 1.5;
/// A single tap toggles chrome only after this window, so a double-tap
/// (zoom / seek / play-toggle) is not preceded by a chrome flicker. 300 ms
/// is Android's own confirmation delay (`ViewConfiguration`
/// double-tap timeout, `GestureDetector.onSingleTapConfirmed`): most
/// human double-taps land inside it, and slower pairs (Rune recognises up
/// to 500 ms) are covered by the `chrome_toggle_fired` restore on the
/// second tap's Down. 500 ms covered every pair but felt laggy on every
/// single tap.
const DOUBLE_TAP_WINDOW_SECS: f64 = 0.3;
/// How close (logical px) a second tap must land to the first to count as
/// its pair for toggle suppression. Deliberately wider than Rune's 40 pt
/// multi-tap slop: finger taps drift, and a missed pairing used to flip
/// chrome with no zoom.
const TAP_PAIR_SLOP: f32 = 100.0;
/// How soon after the previous tap a release still counts as paired.
const TAP_PAIR_WINDOW_SECS: f64 = 0.55;

pub(crate) fn on_layout(s: &mut Shell, rect: [f32; 4]) {
    if detail_log() {
        eprintln!("detail layout {rect:?}");
    }
    let (width, height) = (rect[2], rect[3]);
    s.detail.pager.set_scale_factor(s.ui.scale.get());
    if (s.detail.width - width).abs() > 0.5 || (s.detail.height - height).abs() > 0.5 {
        s.detail.width = width;
        s.detail.height = height;
        s.detail.pager.set_count(s.post_count());
        s.detail.pager.set_width(width);
        s.update_zoom_bounds();
        s.set_detail_video_target();
        if s.page == crate::state::Page::Detail {
            s.ensure_detail_media();
        }
    }
}

/// Desktop hover reveal: moving the mouse shows chrome while a video is
/// playing. Gated on real movement (the synthetic post-release hover
/// refresh has ~zero delta and must not reveal, which is what killed the
/// previous unconditional move handler) and on no button being held.
pub(crate) fn pointer_move(s: &mut Shell, p: PointerEvent, tx: &mut Tx) {
    let last = s.detail.hover_last;
    s.detail.hover_last = [p.x, p.y];
    let delta = (p.x - last[0]).hypot(p.y - last[1]);
    if delta > 0.0 {
        let now = tx.clock();
        s.detail.hover_moved_at = Some(now);
        // Any real movement — including sub-threshold drift — is
        // activity: while chrome is shown over a playing video it
        // re-arms the auto-hide deadline (the reveal below never runs
        // in that state, so this is the only re-arm a moving pointer
        // gets). The synthetic zero-delta hover refresh never reaches
        // here. A hidden cursor comes back at once: the fresh stamp
        // fails the stillness gate poll would apply.
        s.arm_chrome_deadline_at_if_visible(now);
        if s.detail.cursor_hidden {
            s.sync_video_cursor(tx);
        }
    }
    if p.pressing || s.detail.chrome_visible {
        return;
    }
    if delta < 3.0 {
        return;
    }
    if s.current_video_id().is_some()
        && matches!(s.detail.video_state, crate::state::VideoState::Playing)
    {
        s.set_detail_chrome_visible(true);
        tx.request_poll();
        s.sync_video_cursor(tx);
    }
}

pub(crate) fn drag(s: &mut Shell, drag: &mut Drag, tx: &mut Tx) {
    // The slide-out owns the screen until it closes; a new gesture must not
    // grab the media mid-flight.
    if s.detail.dismiss.phase() == DismissPhase::Out {
        return;
    }
    let reduced_motion = s.ui.reduced_motion.get();
    let now = drag.time();
    let height = s.detail.height.max(1.0);
    match drag.phase {
        Phase::Down => {
            // A new press owns the gesture: cancel a pending tap-toggle so
            // it cannot fire mid-pan, or ahead of this press's double-tap.
            // Cancelling one also marks this press as the pair's second
            // tap: a pending toggle only exists within the debounce
            // window of the previous tap, so this press is within the
            // pair window by construction — no distance pairing needed.
            let had_pending = s.detail.chrome_toggle_at.is_some();
            s.detail.chrome_toggle_at = None;
            s.detail.chrome_was_visible_at_drag_start = s.detail.chrome_visible;
            // `clicks` counts this press in its run (Rune: 1, then 2 within
            // the double-click interval): a second tap must never arm a
            // chrome toggle on release — the double-press owns it. If the
            // first tap's delayed toggle already fired (slow double-tap),
            // restore the visibility it found right now, at Down, instead
            // of flipping chrome and undoing it a frame later.
            s.detail.chrome_tap_suppressed = drag.clicks >= 2 || had_pending;
            if drag.clicks >= 2
                && let Some((fired_at, before)) = s.detail.chrome_toggle_fired.take()
                && tx.clock() - fired_at < 0.55
                && s.detail.chrome_visible != before
            {
                s.set_detail_chrome_visible(before);
            }
            if detail_log() {
                eprintln!(
                    "chrome-decision down clicks={} cancelled={} was_visible={} visible={} fired={:?} clock={:.3}",
                    drag.clicks,
                    drag.cancelled(),
                    s.detail.chrome_was_visible_at_drag_start,
                    s.detail.chrome_visible,
                    s.detail.chrome_toggle_fired,
                    tx.clock()
                );
            }
            s.detail.reset_zoom_on_page_change = false;
            s.detail.drag_last = [drag.x, drag.y];
            s.detail.drag_tracker.reset();
            s.detail.drag_tracker.push(drag.start_x, drag.start_y, now);
            s.detail.pager_handoff = false;
            s.detail.zoom.stop_pan();
            // No settle snap here: a drag that grabs mid-transition must
            // catch the fractional page (begin_drag below does). Record
            // the settle target for the tap path instead: begin_drag
            // overwrites target_page with the fractional page, so reading
            // it at release would strand a tap mid-transition forever.
            s.detail.settle_target_at_down = s
                .detail
                .pager
                .is_animating()
                .then(|| s.detail.pager.target_page());
            let dismissible = !s.detail.sheet && !s.detail.zoom.is_zoomed();
            s.detail.dismiss.begin(height, dismissible);
            if !s.detail.zoom.is_zoomed() {
                s.detail
                    .pager
                    .begin_drag(Point::new(drag.start_x, drag.start_y));
            }
        }
        Phase::Move => {
            // Panning/paging must not resurrect hidden chrome.
            let dx = drag.x - s.detail.drag_last[0];
            let dy = drag.y - s.detail.drag_last[1];
            s.detail.drag_tracker.push(drag.x, drag.y, now);
            let zoomed = s.detail.zoom.is_zoomed();
            if s.detail.pager_handoff {
                s.detail.pager.pan(Point::new(drag.x, drag.y));
            } else if zoomed {
                let horizontal = dx.abs() >= dy.abs() && dx.abs() > 1.0;
                let blocked = !s.detail.zoom.can_pan_x() || s.detail.zoom.at_x_edge(dx);
                if horizontal && blocked && s.edge_paging() {
                    s.detail.pager_handoff = true;
                    s.detail
                        .pager
                        .begin_drag(Point::new(drag.x - dx, drag.y - dy));
                    s.detail.pager.pan(Point::new(drag.x, drag.y));
                } else {
                    s.detail.zoom.pan(Point::new(dx, dy));
                }
            } else {
                s.detail.pager.drag(Point::new(drag.x, drag.y));
                // The pager's axis lock is the authority on page vs. vertical
                // gesture: only a drag it has settled as vertical may follow
                // the finger. The offset is painted by the view through an
                // instant offset, so it tracks 1:1.
                if s.detail.pager.axis() == DragAxis::Vertical
                    && s.detail.dismiss.drag(drag.y - drag.start_y, height)
                {
                    tx.instant();
                }
            }
            s.detail.drag_last = [drag.x, drag.y];
        }
        Phase::Up => {
            // A clean tap (no real travel) toggles the unified chrome instead
            // of ending a pager drag. The bottom band is excluded so taps on
            // the seek track / tags button don't hide chrome mid-interaction.
            let travel_x = drag.x - drag.start_x;
            let travel_y = drag.y - drag.start_y;
            let is_tap = !drag.cancelled()
                && travel_x.hypot(travel_y) < 14.0
                && drag.start_y < height - 110.0;
            if is_tap {
                // A tap mid-settle resumes the transition first: the tap
                // path below cancels a Dragging pager to its drag-start
                // page, which would strand it fractional — but once the
                // settle is running again (Settling, not Dragging) that
                // cancel is a no-op and the page lands animated on the
                // target instead of jumping to it.
                if let Some(target) = s.detail.settle_target_at_down.take() {
                    s.detail.pager.animate_to(target, reduced_motion);
                }
                if s.large_image_gated_current() {
                    // Tap-to-load: a gated large image approves on tap
                    // instead of toggling chrome.
                    s.detail.dismiss.reset();
                    if s.detail.pager_handoff || !s.detail.zoom.is_zoomed() {
                        s.detail.pager.cancel(reduced_motion);
                    } else {
                        s.detail.zoom.stop_pan();
                    }
                    if let Some(id) = s.current_detail_id() {
                        s.approve_large_image(id);
                    }
                    s.detail.chrome_toggle_at = None;
                    s.detail.chrome_toggle_fired = None;
                    s.detail.chrome_tap_suppressed = false;
                    s.detail.last_tap_up = None;
                    s.detail.pager_handoff = false;
                    s.ensure_detail_media();
                    tx.request_poll();
                    return;
                }
                s.detail.dismiss.reset();
                if s.detail.pager_handoff || !s.detail.zoom.is_zoomed() {
                    s.detail.pager.cancel(reduced_motion);
                } else {
                    s.detail.zoom.stop_pan();
                }
                // A second tap of a double-tap arrives here with
                // `clicks >= 2` (its release precedes the double-press in
                // Rune's queue): never arm a toggle for it, whatever the
                // pending state says — Down already cancelled any pending
                // toggle, so re-arming here is exactly how a double-tap
                // used to resurrect chrome after the debounce. Rune's
                // pairing can also miss outright (tap 2 outside its 40 pt
                // slop: clicks stays 1 and no double-press fires), so pair
                // against the previous tap release ourselves too.
                let clock = tx.clock();
                let paired = s.detail.last_tap_up.is_some_and(|(at, x, y)| {
                    clock - at < TAP_PAIR_WINDOW_SECS
                        && (drag.x - x).hypot(drag.y - y) < TAP_PAIR_SLOP
                });
                let suppressed = s.detail.chrome_tap_suppressed || drag.clicks >= 2 || paired;
                s.detail.chrome_tap_suppressed = false;
                s.detail.last_tap_up = Some((clock, drag.x, drag.y));
                if detail_log() {
                    eprintln!(
                        "chrome-decision up-tap clicks={} paired={} suppressed={} was_visible={} visible={} fired={:?} clock={:.3} x={:.0} y={:.0}",
                        drag.clicks,
                        paired,
                        suppressed,
                        s.detail.chrome_was_visible_at_drag_start,
                        s.detail.chrome_visible,
                        s.detail.chrome_toggle_fired,
                        clock,
                        drag.x,
                        drag.y
                    );
                }
                if suppressed {
                    s.detail.chrome_toggle_at = None;
                    // The pair's first tap may already have fired its
                    // toggle (desktop intervals past the debounce): put
                    // chrome back the way that tap found it. The Down
                    // path handles the clicks>=2 case; this covers pairs
                    // Rune's clicks missed.
                    if let Some((fired_at, before)) = s.detail.chrome_toggle_fired.take()
                        && clock - fired_at < 1.0
                        && s.detail.chrome_visible != before
                    {
                        s.set_detail_chrome_visible(before);
                    }
                } else {
                    // Deadline on the handler/poll clock (`Tx::clock`):
                    // `Drag::time` for touch is the platform timestamp
                    // (uptime seconds on Android), a different epoch than
                    // poll's `now`, so a deadline stamped from it would
                    // never fire in poll.
                    s.detail.chrome_toggle_at = Some(tx.clock() + DOUBLE_TAP_WINDOW_SECS);
                    s.detail.chrome_toggle_to = !s.detail.chrome_was_visible_at_drag_start;
                    tx.wake_after(Duration::from_secs_f64(DOUBLE_TAP_WINDOW_SECS));
                }
                s.detail.pager_handoff = false;
                tx.request_poll();
                return;
            }
            s.detail.chrome_tap_suppressed = false;
            s.detail.last_tap_up = None;
            let settle_target_at_down = s.detail.settle_target_at_down.take();
            if detail_log() {
                eprintln!(
                    "chrome-decision up-non-tap clicks={} cancelled={} visible={} clock={:.3}",
                    drag.clicks,
                    drag.cancelled(),
                    s.detail.chrome_visible,
                    tx.clock()
                );
            }
            s.detail.drag_tracker.push(drag.x, drag.y, now);
            let velocity = s.detail.drag_tracker.velocity();
            if drag.cancelled() {
                s.detail.dismiss.reset();
                if s.detail.pager_handoff || !s.detail.zoom.is_zoomed() {
                    // A pinch-preempted grab of an in-flight settle resumes
                    // settling (to the nearest page from wherever the grab
                    // left it); cancelling to the grab point would strand
                    // the pager fractional in Idle forever (poll only ticks
                    // Settling) — frozen mid-page until a tap ends a drag
                    // and settles it abruptly.
                    if settle_target_at_down.is_some() {
                        let target = s.detail.pager.page().round();
                        s.detail.pager.animate_to(target, reduced_motion);
                    } else {
                        s.detail.pager.cancel(reduced_motion);
                    }
                } else {
                    s.detail.zoom.stop_pan();
                }
            } else if s.detail.pager_handoff {
                s.detail.dismiss.reset();
                s.detail.reset_zoom_on_page_change = true;
                s.detail
                    .pager
                    .end_drag(s.detail.drag_tracker.velocity_x(), reduced_motion);
            } else if s.detail.zoom.is_zoomed() {
                s.detail.dismiss.reset();
                let dx = drag.x - s.detail.drag_last[0];
                let dy = drag.y - s.detail.drag_last[1];
                if dx != 0.0 || dy != 0.0 {
                    s.detail.zoom.pan(Point::new(dx, dy));
                }
                s.detail
                    .zoom
                    .fling(Point::new(velocity[0], velocity[1]), reduced_motion);
            } else if s.detail.dismiss.phase() == DismissPhase::Dragging
                && s.detail.pager.axis() == DragAxis::Vertical
                && dismisses(s, drag, velocity[1])
            {
                if s.detail
                    .dismiss
                    .release(true, velocity[1], height, reduced_motion)
                {
                    s.close_detail_at(tx.clock());
                }
            } else {
                if s.detail.dismiss.phase() == DismissPhase::Dragging {
                    s.detail
                        .dismiss
                        .release(false, velocity[1], height, reduced_motion);
                }
                s.detail.reset_zoom_on_page_change = true;
                s.detail
                    .pager
                    .end_drag(s.detail.drag_tracker.velocity_x(), reduced_motion);
            }
            s.detail.pager_handoff = false;
            tx.request_poll();
        }
    }
}

/// A release-to-dismiss: an unzoomed, non-pager gesture (the caller has
/// checked zoom and handoff), with the sheet closed, locked vertical by the
/// pager, and either long enough or fast enough. The stricter distance and
/// speed keep a small diagonal from closing the post by accident.
fn dismisses(s: &Shell, drag: &Drag, velocity_y: f32) -> bool {
    if s.detail.sheet {
        return false;
    }
    let dx = drag.x - drag.start_x;
    let dy = drag.y - drag.start_y;
    let offset = s.detail.dismiss.offset();
    // A reversal after re-grabbing a springing page cancels, it does not
    // dismiss in the direction the page happened to be returning from.
    if offset != 0.0 && dy * offset < 0.0 {
        return false;
    }
    dy.abs() > dx.abs() * DISMISS_VERTICAL_RATIO
        && (dy.abs() >= DISMISS_DISTANCE
            || (dy.abs() >= DISMISS_MIN_DISTANCE && velocity_y.abs() >= DISMISS_VELOCITY))
}

/// Zoom gestures are ignored while the pager is transitioning (settling
/// or mid-drag between pages): the zoom transform is shared across slots
/// for the handoff, so zooming then scales both posts. The transition
/// itself is never disturbed — no snap, no zoom; pinch again once settled.
fn pager_transitioning(s: &Shell) -> bool {
    s.detail.pager.is_animating() || s.detail.pager.page().fract() != 0.0
}

pub(crate) fn magnify(s: &mut Shell, ev: MagnifyEvent, tx: &mut Tx) -> bool {
    if pager_transitioning(s) {
        // The pinch recognizer pre-empts the pager gesture in the arena
        // regardless of this handler's return value, leaving the pager
        // frozen mid-page (a cancelled drag never reaches `end_drag`, so
        // poll never ticks it). Recover by ending the drag properly
        // (settles animated to the nearest page) or restarting the
        // settle spring toward its target. Zoom stays ignored; the
        // gesture itself is unhandled.
        if s.detail.pager.phase() == crate::detail::pager::PagerPhase::Dragging {
            s.detail.pager.end_drag(0.0, s.ui.reduced_motion.get());
        } else if s.detail.pager.is_animating() {
            let target = s.detail.pager.target_page();
            s.detail.pager.animate_to(target, s.ui.reduced_motion.get());
        } else if s.detail.pager.page().fract() != 0.0 {
            // Idle but fractional (a cancelled grab that already settled
            // to its grab point): resume toward the nearest page so the
            // transition completes instead of freezing mid-page.
            let target = s.detail.pager.page().round();
            s.detail.pager.animate_to(target, s.ui.reduced_motion.get());
        }
        tx.request_poll();
        return false;
    }
    // Pinching must not resurrect hidden chrome (and must not leave a tap
    // toggle armed behind it): drop any pending toggle and suppress the
    // tap logic for the rest of this gesture family.
    let center = Point::new(ev.x, ev.y);
    match ev.phase {
        rune::GesturePhase::Began => {
            s.detail.chrome_toggle_at = None;
            s.detail.chrome_tap_suppressed = true;
            s.detail.dismiss.reset();
            s.detail.zoom.begin_pinch(center);
            tx.instant();
        }
        rune::GesturePhase::Moved => {
            s.detail.zoom.pinch(center, 1.0 + ev.delta);
            // Direct manipulation: snap layout instead of animating toward
            // it, so the image tracks the fingers 1:1 like drag pans do.
            tx.instant();
        }
        rune::GesturePhase::Ended => {
            s.detail.zoom.end_pinch();
            tx.request_poll();
        }
    }
    true
}

pub(crate) fn wheel(s: &mut Shell, ev: WheelEvent, tx: &mut Tx) -> bool {
    if ev.touch {
        // Two-finger touchscreen pan: Rune emits these alongside every
        // pinch (the pan channel opens on pinch begin and follows the
        // midpoint). Consume them silently — no chrome reveal, no paging,
        // no zoom; magnify owns the gesture.
        return true;
    }
    let horizontal = ev.dx.abs() > ev.dy.abs();
    if ev.mods.shift || horizontal {
        let delta = if horizontal { ev.dx } else { ev.dy };
        if delta.abs() < 0.5 {
            return false;
        }
        // Wheel paging is an explicit navigation action: it reveals chrome
        // (and re-arms video auto-hide) as before.
        s.note_video_activity();
        s.step_detail(if delta > 0.0 { 1 } else { -1 });
        tx.request_poll();
        return true;
    }
    if ev.dy.abs() < 0.5 {
        return false;
    }
    // Wheel zoom is inspection, like a pinch: it must not reveal hidden
    // chrome (clean view while inspecting) and does not re-arm the
    // auto-hide deadline while chrome is shown.
    let center = Point::new(ev.x, ev.y);
    let factor = (ev.dy / 300.0).exp();
    s.detail.zoom.begin_pinch(center);
    s.detail.zoom.pinch(center, factor);
    s.detail.zoom.end_pinch();
    tx.request_poll();
    true
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VideoDoubleTapZone {
    Left,
    Middle,
    Right,
}

fn video_double_tap_zone(x: f32, width: f32) -> VideoDoubleTapZone {
    let width = width.max(1.0);
    if x < width / 3.0 {
        VideoDoubleTapZone::Left
    } else if x > width * 2.0 / 3.0 {
        VideoDoubleTapZone::Right
    } else {
        VideoDoubleTapZone::Middle
    }
}

pub(crate) fn double_press(s: &mut Shell, tx: &mut Tx) {
    // A double-tap owns the gesture: cancel any pending tap-to-toggle so
    // chrome does not flicker around zoom/seek actions.
    s.detail.chrome_toggle_at = None;
    s.detail.chrome_tap_suppressed = true;
    // A slow double-tap may land after that toggle already fired (desktop
    // double-click intervals can exceed the debounce window):
    // restore the visibility the first tap found, so the double-tap
    // itself leaves chrome untouched. The drag-Down path normally already
    // restored this via `clicks`; this covers pairings `clicks` missed.
    if let Some((fired_at, before)) = s.detail.chrome_toggle_fired.take()
        && tx.clock() - fired_at < 0.55
        && s.detail.chrome_visible != before
    {
        s.set_detail_chrome_visible(before);
    }
    if detail_log() {
        eprintln!(
            "chrome-decision double-press visible={} clock={:.3}",
            s.detail.chrome_visible,
            tx.clock()
        );
    }
    let point = tx
        .press_point()
        .map(|press| Point::new(press.x, press.y))
        .unwrap_or_else(|| Point::new(s.detail.width * 0.5, s.detail.height * 0.5));
    if s.current_video_id().is_some() {
        // Compute the feedback kind from the pre-action state first (a
        // pause toggle would flip Playing<->Paused before the helper
        // reads it). Seek/pause below only re-arm the auto-hide timer;
        // they never reveal hidden chrome.
        s.show_video_double_tap_feedback(point.x, s.detail.width, tx.clock());
        match video_double_tap_zone(point.x, s.detail.width) {
            VideoDoubleTapZone::Left => s.seek_video(-10.0),
            VideoDoubleTapZone::Right => s.seek_video(10.0),
            VideoDoubleTapZone::Middle => s.toggle_video_pause(),
        }
        tx.request_poll();
        return;
    }
    if pager_transitioning(s) {
        return;
    }
    if s.detail.zoom.double_tap(point, s.ui.reduced_motion.get()) {
        tx.request_poll();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::TestEnv;
    use crate::view::view;
    use rune::{Env, GesturePhase, Runtime};

    fn frame(rt: &mut Runtime<Shell>, count: usize) {
        for _ in 0..count {
            rt.frame(1.0 / 60.0);
        }
    }

    #[test]
    fn double_tap_uses_the_tap_point() {
        let env = TestEnv::new("double-tap-point");
        let mut shell = env.shell_with_posts(20);
        shell.open_detail(0);
        shell.detail.requests.clear();
        let mut rt = Runtime::new(shell, view, (1280.0, 800.0), Env::new(true, 1.0));
        rt.poll = Some(crate::app::poll);
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);

        let bounds = rt.state.detail.zoom.image_bounds();
        let tap = (
            bounds.x + bounds.width * 0.2,
            bounds.y + bounds.height * 0.2,
        );
        let anchored = (
            (tap.0 - bounds.x) / rt.state.detail.zoom.scale(),
            (tap.1 - bounds.y) / rt.state.detail.zoom.scale(),
        );
        for _ in 0..2 {
            rt.pointer_down(tap.0, tap.1);
            rt.pointer_up(tap.0, tap.1);
            rt.frame(0.0);
        }
        frame(&mut rt, 20);
        assert!(
            (rt.state.detail.zoom.scale() - 2.5).abs() < 1e-3,
            "the double tap zooms to 2.5, got {}",
            rt.state.detail.zoom.scale()
        );
        let after = rt.state.detail.zoom.image_bounds();
        let screen = (
            after.x + anchored.0 * rt.state.detail.zoom.scale(),
            after.y + anchored.1 * rt.state.detail.zoom.scale(),
        );
        assert!(
            (screen.0 - tap.0).abs() < 1.0 && (screen.1 - tap.1).abs() < 1.0,
            "the tap point stays anchored: tapped {tap:?}, now {screen:?}"
        );
    }

    #[test]
    fn tap_toggles_detail_chrome() {
        let env = TestEnv::new("tap-chrome");
        let mut shell = env.shell_with_posts(20);
        shell.open_detail(0);
        shell.detail.requests.clear();
        let mut rt = Runtime::new(shell, view, (1280.0, 800.0), Env::new(true, 1.0));
        rt.poll = Some(crate::app::poll);
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.detail.chrome_visible, "chrome starts shown");
        assert!(rt.find("detail-back").is_some());

        rt.pointer_down(640.0, 400.0);
        rt.pointer_up(640.0, 400.0);
        rt.frame(0.0);
        assert!(
            rt.state.detail.chrome_visible,
            "a tap arms the toggle but waits out the double-tap window"
        );
        frame(&mut rt, 22);
        assert!(!rt.state.detail.chrome_visible, "the delayed tap hides chrome");
        frame(&mut rt, 30);
        assert!(rt.find("detail-back").is_none(), "chrome unmounts after fade");

        rt.pointer_down(640.0, 400.0);
        rt.pointer_up(640.0, 400.0);
        rt.frame(0.0);
        frame(&mut rt, 22);
        assert!(rt.state.detail.chrome_visible, "a second tap shows chrome again");
        assert!(rt.find("detail-back").is_some());
    }

    #[test]
    fn slow_double_tap_restores_chrome_it_toggled() {
        let env = TestEnv::new("slow-double-tap");
        let mut shell = env.shell_with_posts(20);
        shell.open_detail(0);
        shell.detail.requests.clear();
        let mut rt = Runtime::new(shell, view, (1280.0, 800.0), Env::new(true, 1.0));
        rt.poll = Some(crate::app::poll);
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);

        // First tap: the delayed toggle fires at 300 ms (past it by frame 20).
        rt.pointer_down(640.0, 400.0);
        rt.pointer_up(640.0, 400.0);
        rt.frame(0.0);
        frame(&mut rt, 20);
        assert!(
            !rt.state.detail.chrome_visible,
            "the first tap hid chrome after the debounce"
        );

        // Second tap lands inside Rune's 500 ms double-click window but
        // after the debounce: it is a double-tap (zoom), and it must put
        // chrome back instead of leaving the toggle behind.
        rt.pointer_down(640.0, 400.0);
        rt.pointer_up(640.0, 400.0);
        rt.frame(0.0);
        assert!(
            rt.state.detail.chrome_visible,
            "the double-tap restored the chrome the first tap found"
        );
        frame(&mut rt, 40);
        assert!(
            rt.state.detail.chrome_visible,
            "no pending toggle fires after the double-tap"
        );
        assert!(
            rt.state.detail.zoom.scale() > 1.0,
            "the second tap still counted as a double-tap zoom, got {}",
            rt.state.detail.zoom.scale()
        );
    }

    #[test]
    fn sloppy_second_tap_still_suppresses_the_toggle() {
        // Rune's own pairing misses when tap 2 lands outside its multi-tap
        // slop (clicks stays 1, no double-press zoom): the toggle must
        // still not flip chrome for the pair — that miss was the
        // intermittent "double-tap hid chrome" report. A later single
        // tap outside the pairing window toggles normally again.
        let env = TestEnv::new("sloppy-double-tap");
        let mut rt = detail_runtime(&env);
        assert!(rt.state.detail.chrome_visible);

        rt.pointer_down(640.0, 400.0);
        rt.pointer_up(640.0, 400.0);
        rt.frame(0.0);
        frame(&mut rt, 10);
        // Far outside even our pairing distance: suppression must come
        // from the pending toggle this press cancels at Down.
        rt.pointer_down(1000.0, 600.0);
        rt.pointer_up(1000.0, 600.0);
        rt.frame(0.0);
        frame(&mut rt, 40);
        assert!(
            rt.state.detail.chrome_visible,
            "a sloppy double-tap pair must not toggle chrome"
        );
        assert!(
            (rt.state.detail.zoom.scale() - 1.0).abs() < 1e-3,
            "Rune pairing missed, so no zoom either, got {}",
            rt.state.detail.zoom.scale()
        );

        rt.pointer_down(640.0, 400.0);
        rt.pointer_up(640.0, 400.0);
        rt.frame(0.0);
        frame(&mut rt, 22);
        assert!(
            !rt.state.detail.chrome_visible,
            "a single tap outside the pairing window toggles again"
        );
    }

    #[test]
    fn image_chrome_stays_visible_after_timeout() {
        let env = TestEnv::new("chrome-timeout");
        let mut shell = env.shell_with_posts(20);
        shell.open_detail(0);
        shell.detail.requests.clear();
        let mut rt = Runtime::new(shell, view, (1280.0, 800.0), Env::new(true, 1.0));
        rt.poll = Some(crate::app::poll);
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.detail.chrome_visible);
        frame(&mut rt, 60 * 10);
        assert!(
            rt.state.detail.chrome_visible,
            "image chrome is manual-toggle only: it must not auto-hide"
        );
    }

    fn hide_chrome_with_a_tap(rt: &mut Runtime<Shell>) {
        rt.pointer_down(640.0, 400.0);
        rt.pointer_up(640.0, 400.0);
        rt.frame(0.0);
        frame(rt, 22);
        assert!(!rt.state.detail.chrome_visible, "the tap hid chrome");
        // Let any pairing window lapse so the next taps pair up fresh.
        frame(rt, 30);
    }

    fn double_tap(rt: &mut Runtime<Shell>, x: f32, y: f32) {
        for _ in 0..2 {
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.0);
        }
    }

    #[test]
    fn fast_double_tap_while_chrome_visible_keeps_it_visible() {
        let env = TestEnv::new("fast-double-visible");
        let mut rt = detail_runtime(&env);
        assert!(rt.state.detail.chrome_visible);
        double_tap(&mut rt, 640.0, 400.0);
        frame(&mut rt, 30);
        assert!(
            rt.state.detail.chrome_visible,
            "a fast double-tap must not toggle chrome off"
        );
        assert!(
            rt.state.detail.zoom.scale() > 1.0,
            "the double-tap still zooms, got {}",
            rt.state.detail.zoom.scale()
        );
    }

    #[test]
    fn fast_double_tap_while_chrome_hidden_keeps_it_hidden() {
        let env = TestEnv::new("fast-double-hidden");
        let mut rt = detail_runtime(&env);
        hide_chrome_with_a_tap(&mut rt);
        double_tap(&mut rt, 640.0, 400.0);
        frame(&mut rt, 30);
        assert!(
            !rt.state.detail.chrome_visible,
            "a fast double-tap must not bring hidden chrome back"
        );
        assert!(
            rt.state.detail.zoom.scale() > 1.0,
            "the double-tap still zooms, got {}",
            rt.state.detail.zoom.scale()
        );
    }

    #[test]
    fn slow_double_tap_while_chrome_hidden_keeps_it_hidden() {
        let env = TestEnv::new("slow-double-hidden");
        let mut rt = detail_runtime(&env);
        hide_chrome_with_a_tap(&mut rt);
        // First tap of the double: its delayed toggle fires at 300 ms and
        // would show chrome on its own…
        rt.pointer_down(640.0, 400.0);
        rt.pointer_up(640.0, 400.0);
        rt.frame(0.0);
        frame(&mut rt, 20);
        assert!(
            rt.state.detail.chrome_visible,
            "the first tap's delayed toggle fired (slow double-tap setup)"
        );
        // …the second tap lands inside Rune's 500 ms double-click window:
        // chrome must return to hidden and stay there.
        rt.pointer_down(640.0, 400.0);
        rt.pointer_up(640.0, 400.0);
        rt.frame(0.0);
        assert!(
            !rt.state.detail.chrome_visible,
            "the slow double-tap restored the hidden chrome it found"
        );
        frame(&mut rt, 30);
        assert!(
            !rt.state.detail.chrome_visible,
            "no pending toggle fires after the double-tap"
        );
        assert!(
            rt.state.detail.zoom.scale() > 1.0,
            "the second tap still counted as a double-tap zoom, got {}",
            rt.state.detail.zoom.scale()
        );
    }

    #[test]
    fn hidden_chrome_survives_a_page_swipe() {
        let env = TestEnv::new("hidden-survives-swipe");
        let mut rt = detail_runtime(&env);
        hide_chrome_with_a_tap(&mut rt);
        swipe(&mut rt, (800.0, 400.0), (400.0, 400.0));
        frame(&mut rt, 60);
        assert_eq!(rt.state.detail.index, 1, "the swipe paged");
        assert!(
            !rt.state.detail.chrome_visible,
            "hidden chrome persists across a page change"
        );
    }

    fn video_detail_runtime(env: &TestEnv, state: crate::state::VideoState) -> Runtime<Shell> {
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
        shell.detail.width = 1280.0;
        shell.detail.height = 800.0;
        shell.page = crate::state::Page::Detail;
        shell.detail.index = index;
        shell.detail.pager.set_count(shell.post_count());
        shell.detail.pager.jump_to(index as f32);
        shell.detail.video_state = state;
        shell.detail.video_request = Some((id, 8));
        shell.detail.video_position = 1.0;
        shell.detail.video_duration = 3.0;
        let mut rt = Runtime::new(shell, view, (1280.0, 800.0), Env::new(true, 1.0));
        rt.poll = Some(crate::app::poll);
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        rt
    }

    #[test]
    fn playing_video_chrome_auto_hides() {
        let env = TestEnv::new("video-autohide");
        let mut rt = video_detail_runtime(&env, crate::state::VideoState::Playing);
        assert!(rt.state.detail.chrome_visible);
        frame(&mut rt, 60 * 4);
        assert!(
            !rt.state.detail.chrome_visible,
            "playing-video chrome auto-hides after the quiet timeout"
        );
    }

    #[test]
    fn tap_toggles_chrome_on_a_video_post() {
        let env = TestEnv::new("video-tap-chrome");
        let mut rt = video_detail_runtime(&env, crate::state::VideoState::Paused);
        assert!(rt.state.detail.chrome_visible, "chrome starts shown");
        hide_chrome_with_a_tap(&mut rt);
        rt.pointer_down(640.0, 400.0);
        rt.pointer_up(640.0, 400.0);
        rt.frame(0.0);
        frame(&mut rt, 22);
        assert!(
            rt.state.detail.chrome_visible,
            "a tap on a video shows hidden chrome again"
        );
    }

    #[test]
    fn pinch_while_chrome_hidden_keeps_it_hidden() {
        let env = TestEnv::new("pinch-hidden");
        let mut rt = detail_runtime(&env);
        hide_chrome_with_a_tap(&mut rt);
        // A real two-finger touch pinch whose midpoint drifts: Rune emits
        // touch-pan wheel events alongside magnify, and neither may
        // resurrect chrome.
        rt.touch(1, rune::TouchPhase::Started, 540.0, 400.0, 5.0);
        rt.touch(2, rune::TouchPhase::Started, 740.0, 400.0, 5.01);
        rt.frame(1.0 / 60.0);
        rt.touch(1, rune::TouchPhase::Moved, 500.0, 410.0, 5.05);
        rt.touch(2, rune::TouchPhase::Moved, 810.0, 420.0, 5.06);
        rt.frame(1.0 / 60.0);
        assert!(
            !rt.state.detail.chrome_visible,
            "pinch moves must not reveal hidden chrome"
        );
        rt.touch(2, rune::TouchPhase::Ended, 810.0, 420.0, 5.1);
        rt.touch(1, rune::TouchPhase::Ended, 500.0, 410.0, 5.12);
        frame(&mut rt, 30);
        assert!(
            !rt.state.detail.chrome_visible,
            "pinch release must not reveal hidden chrome"
        );
        assert!(
            rt.state.detail.zoom.scale() > 1.0,
            "the pinch still zooms, got {}",
            rt.state.detail.zoom.scale()
        );
    }

    #[test]
    fn wheel_zoom_while_chrome_hidden_keeps_it_hidden() {
        let env = TestEnv::new("wheel-zoom-hidden");
        let mut rt = detail_runtime(&env);
        hide_chrome_with_a_tap(&mut rt);
        rt.wheel_event(rune::WheelEvent::new(0.0, 300.0).at(640.0, 400.0));
        frame(&mut rt, 10);
        assert!(
            !rt.state.detail.chrome_visible,
            "wheel zoom must not reveal hidden chrome (clean inspection)"
        );
        assert!(
            rt.state.detail.zoom.scale() > 1.5,
            "the wheel still zooms, got {}",
            rt.state.detail.zoom.scale()
        );
        assert!(
            rt.find("detail-back").is_none(),
            "chrome stays unmounted while wheel-zooming hidden"
        );
    }

    #[test]
    fn wheel_page_while_chrome_hidden_reveals_chrome() {
        let env = TestEnv::new("wheel-page-hidden");
        let mut rt = detail_runtime(&env);
        hide_chrome_with_a_tap(&mut rt);
        // Horizontal wheel is the paging path (shift+vertical takes the
        // same branch): explicit navigation still reveals chrome.
        rt.wheel_event(rune::WheelEvent::new(240.0, 0.0).at(640.0, 400.0));
        frame(&mut rt, 60);
        assert_eq!(rt.state.detail.index, 1, "the wheel paged");
        assert!(
            rt.state.detail.chrome_visible,
            "wheel paging reveals hidden chrome as before"
        );
    }

    #[test]
    fn touch_tap_toggles_chrome_on_the_poll_clock() {
        // Android touch timestamps are uptime seconds (a different epoch
        // than poll's clock): a tap deadline stamped from `Drag::time`
        // would never fire. Touch taps must toggle on `Tx::clock`.
        let env = TestEnv::new("touch-tap-chrome");
        let mut rt = detail_runtime(&env);
        assert!(rt.state.detail.chrome_visible);
        rt.touch(1, rune::TouchPhase::Started, 640.0, 400.0, 5000.0);
        rt.touch(1, rune::TouchPhase::Ended, 640.0, 400.0, 5000.05);
        rt.frame(0.0);
        frame(&mut rt, 22);
        assert!(
            !rt.state.detail.chrome_visible,
            "a touch tap hides chrome after the double-tap window"
        );
        frame(&mut rt, 30);
        rt.touch(2, rune::TouchPhase::Started, 640.0, 400.0, 5001.0);
        rt.touch(2, rune::TouchPhase::Ended, 640.0, 400.0, 5001.05);
        rt.frame(0.0);
        frame(&mut rt, 22);
        assert!(
            rt.state.detail.chrome_visible,
            "a second touch tap shows chrome again"
        );
    }

    #[test]
    fn chrome_exit_fades_instead_of_popping() {
        let env = TestEnv::new("chrome-fade");
        let mut rt = detail_runtime(&env);
        rt.pointer_down(640.0, 400.0);
        rt.pointer_up(640.0, 400.0);
        rt.frame(0.0);
        // Just past the 300 ms debounce the toggle has fired; the exit
        // fade (120 ms) must still be playing, not an instant unmount.
        frame(&mut rt, 20);
        assert!(!rt.state.detail.chrome_visible);
        let exiting = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("detail-back"))
            .expect("chrome stays mounted while its exit fade plays");
        assert!(exiting.exiting, "chrome is exiting, not gone");
        assert!(
            exiting.opacity < 0.99,
            "the exit fade is under way, opacity {}",
            exiting.opacity
        );
        frame(&mut rt, 30);
        assert!(
            rt.find("detail-back").is_none(),
            "chrome unmounts once the fade completes"
        );
    }

    #[test]
    fn opening_a_post_fades_the_media_in() {
        let env = TestEnv::new("navigator-open");
        let mut shell = env.shell_with_posts(20);
        shell.grid.viewport_width = 1280.0;
        shell.relayout();
        // Pre-decode post 0 so the detail image mounts on the open commit.
        let post0 = shell.model().and_then(|m| m.post_at(0)).expect("post");
        let cache = shell.grid.cache.clone().expect("cache");
        let image = cache.rgba(64, 64, [200, 80, 80, 255].repeat(64 * 64));
        image.wait().expect("decodes");
        shell.store_detail_image(post0.id, image);
        let mut rt = Runtime::new(shell, view, (1280.0, 800.0), Env::new(true, 1.0));
        rt.poll = Some(crate::app::poll);
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        frame(&mut rt, 10);
        assert!(rt.find("detail-root").is_none(), "starts on the grid");

        let tile_id = rt.state.grid.tiles.borrow()[0].id;
        let tile_prefix = format!("tile-{tile_id}-");
        let tile = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref().is_some_and(|key| key.starts_with(&tile_prefix)))
            .expect("first tile is mounted");
        let (cx, cy) = (
            tile.visible[0] + tile.visible[2] / 2.0,
            tile.visible[1] + tile.visible[3] / 2.0,
        );
        rt.pointer_down(cx, cy);
        rt.pointer_up(cx, cy);
        rt.frame(0.0);

        let grid = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("root"))
            .expect("grid stays present while detail enters");
        assert!(grid.exiting, "the grid crossfades out under the entering detail");
        let image_key = format!("detail-image-{}", post0.id);
        let entering = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(image_key.as_str()))
            .expect("detail image mounts on open");
        assert!(
            entering.opacity < 0.99,
            "the media fades in instead of popping, opacity {}",
            entering.opacity
        );
        frame(&mut rt, 40);
        let settled = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(image_key.as_str()))
            .expect("detail image stays mounted");
        assert!(settled.opacity > 0.99, "the media fade completes");
    }

    #[test]
    fn closing_a_post_animates_the_detail_page_out() {
        // Exit scale+fade over the entering grid (cheap since #5594 layer
        // reuse); the dismiss swipe separately slides out by offset.
        let env = TestEnv::new("navigator-close");
        let mut rt = detail_runtime(&env);
        frame(&mut rt, 40);

        let back = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("detail-back"))
            .expect("back chip is mounted");
        let (cx, cy) = (
            back.visible[0] + back.visible[2] / 2.0,
            back.visible[1] + back.visible[3] / 2.0,
        );
        rt.pointer_down(cx, cy);
        rt.pointer_up(cx, cy);
        rt.frame(0.0);

        assert!(rt.find("root").is_some(), "the grid mounts on close");
        let leaving = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("detail-root"))
            .expect("detail stays mounted while its exit plays");
        assert!(leaving.exiting, "detail is exiting, not popped");
        frame(&mut rt, 40);
        assert!(
            rt.find("detail-root").is_none(),
            "detail unmounts once the exit completes"
        );
    }

    #[test]
    fn mouse_move_reveals_chrome_only_for_a_playing_video() {
        let env = TestEnv::new("hover-reveal");
        let mut rt = video_detail_runtime(&env, crate::state::VideoState::Playing);
        // Establish the pointer position while chrome is visible.
        rt.pointer_move(300.0, 300.0);
        rt.frame(0.0);
        hide_chrome_with_a_tap(&mut rt);
        // A zero-delta move (the synthetic post-release hover refresh at
        // the tap point) must not reveal.
        rt.pointer_move(640.0, 400.0);
        rt.frame(0.0);
        assert!(
            !rt.state.detail.chrome_visible,
            "a zero-delta move stays hidden"
        );
        // Real movement reveals (and re-arms the auto-hide deadline).
        rt.pointer_move(700.0, 430.0);
        rt.frame(0.0);
        assert!(
            rt.state.detail.chrome_visible,
            "mouse movement reveals chrome over a playing video"
        );

        // Image posts: hover never reveals.
        let env = TestEnv::new("hover-image");
        let mut rt = detail_runtime(&env);
        rt.pointer_move(300.0, 300.0);
        rt.frame(0.0);
        hide_chrome_with_a_tap(&mut rt);
        rt.pointer_move(500.0, 350.0);
        rt.frame(0.0);
        assert!(
            !rt.state.detail.chrome_visible,
            "hover does not reveal chrome on images"
        );
    }

    #[test]
    fn continuous_small_pointer_moves_keep_playing_chrome_visible() {
        let env = TestEnv::new("cursor-small-moves-visible");
        let mut rt = video_detail_runtime(&env, crate::state::VideoState::Playing);
        assert!(rt.state.detail.chrome_visible);
        rt.pointer_move(400.0, 400.0);
        rt.frame(0.0);
        // 2 px per event every 0.5 s for 5 s: past the original 3 s
        // auto-hide deadline, but the pointer never stops, so chrome
        // must stay up the whole time.
        let mut x = 400.0;
        for _ in 0..10 {
            x += 2.0;
            rt.pointer_move(x, 400.0);
            rt.frame(0.0);
            frame(&mut rt, 30);
            assert!(
                rt.state.detail.chrome_visible,
                "continuous pointer movement re-arms the auto-hide deadline"
            );
        }
    }

    #[test]
    fn continuous_small_pointer_moves_never_hide_cursor_over_playing_video() {
        let env = TestEnv::new("cursor-small-moves-hidden");
        let mut rt = video_detail_runtime(&env, crate::state::VideoState::Playing);
        rt.pointer_move(400.0, 400.0);
        rt.frame(0.0);
        hide_chrome_with_a_tap(&mut rt);
        let base = rt.state.detail.hover_last;
        // 2 px per event (below the 3 px chrome-reveal gate), 50 ms
        // apart, for ~2 s: cumulative drift is far past the gate, but
        // each event is sub-threshold. The cursor must never hide
        // while the pointer keeps moving, and chrome stays hidden.
        for i in 1..=40 {
            rt.pointer_move(base[0] + 2.0 * i as f32, base[1]);
            rt.frame(0.0);
            assert!(
                !rt.state.detail.cursor_hidden,
                "moving pointer (step {i}) keeps the cursor shown"
            );
            assert!(
                !rt.state.detail.chrome_visible,
                "sub-threshold drift does not pop chrome (step {i})"
            );
            frame(&mut rt, 3);
        }
        // Stopped: still inside the stillness window, cursor stays;
        // past it (chrome already hidden), the cursor hides.
        frame(&mut rt, 30);
        assert!(
            !rt.state.detail.cursor_hidden,
            "cursor stays shown inside the stillness window"
        );
        frame(&mut rt, 30);
        assert!(
            rt.state.detail.cursor_hidden,
            "still pointer over hidden-chrome playing video hides the cursor"
        );
        // Any movement after the hide shows it again at once, without
        // popping chrome for a sub-threshold step.
        let last = rt.state.detail.hover_last;
        rt.pointer_move(last[0] + 1.0, last[1]);
        rt.frame(0.0);
        assert!(
            !rt.state.detail.cursor_hidden,
            "a move after the hide shows the cursor immediately"
        );
        assert!(
            !rt.state.detail.chrome_visible,
            "a 1 px move does not pop chrome"
        );
    }

    #[test]
    fn scrubbing_the_seek_bar_marks_the_drag_and_clears_on_release() {
        let env = TestEnv::new("video-scrub-flag");
        let mut rt = video_detail_runtime(&env, crate::state::VideoState::Playing);
        assert!(!rt.state.detail.video_scrubbing, "not scrubbing yet");
        // The seek track spans the bottom at y=728..744 on a 1280x800 stage.
        rt.pointer_down(640.0, 736.0);
        rt.frame(0.0);
        assert!(
            rt.state.detail.video_scrubbing,
            "pressing the seek bar scrubs (extrapolation off)"
        );
        rt.pointer_move(800.0, 736.0);
        rt.frame(0.0);
        assert!(rt.state.detail.video_scrubbing, "still scrubbing mid-drag");
        rt.pointer_up(800.0, 736.0);
        rt.frame(0.0);
        assert!(
            !rt.state.detail.video_scrubbing,
            "releasing the seek bar ends the scrub"
        );
    }

    #[test]
    fn video_double_tap_shows_feedback_that_expires_and_retriggers() {
        let env = TestEnv::new("video-feedback");
        let mut rt = video_detail_runtime(&env, crate::state::VideoState::Paused);
        hide_chrome_with_a_tap(&mut rt);

        // Middle double-tap on a paused video: play feedback, chrome
        // stays hidden.
        double_tap(&mut rt, 640.0, 400.0);
        assert!(
            !rt.state.detail.chrome_visible,
            "a video double-tap must not reveal chrome"
        );
        assert_eq!(
            rt.state.detail_feedback_kind_code(),
            Some(3),
            "paused + middle double-tap shows play feedback"
        );
        let key = format!("detail-feedback-{}", rt.state.toast_seq());
        assert!(rt.find(&key).is_some(), "feedback pill is mounted: {key}");
        let seq = rt.state.toast_seq();

        frame(&mut rt, 80);
        assert!(
            rt.state.ui.toast.current().is_none(),
            "the feedback pill expires"
        );
        assert!(rt.find(&key).is_none(), "the feedback pill unmounts");

        // Left-zone double-tap: -10s feedback, and the sequence bumps so a
        // repeated double-tap remounts the pill.
        double_tap(&mut rt, 200.0, 400.0);
        assert_eq!(rt.state.detail_feedback_kind_code(), Some(0));
        assert!(
            rt.state.toast_seq() > seq,
            "a repeated double-tap retriggers the feedback"
        );
        assert!(!rt.state.detail.chrome_visible);
    }

    fn zoomed_runtime(env: &TestEnv) -> Runtime<Shell> {
        let mut shell = env.shell_with_posts(20);
        shell.detail.width = 1280.0;
        shell.detail.height = 800.0;
        shell.open_detail(0);
        shell.detail.requests.clear();
        let center = Point::new(640.0, 400.0);
        shell.detail.zoom.begin_pinch(center);
        shell.detail.zoom.pinch(center, 2.5);
        shell.detail.zoom.end_pinch();
        let mut rt = Runtime::new(shell, view, (1280.0, 800.0), Env::new(true, 1.0));
        rt.poll = Some(crate::app::poll);
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        rt
    }

    fn inertia(rt: &Runtime<Shell>) -> Option<[f32; 2]> {
        rt.state.detail.zoom.test_inertia_velocity()
    }

    #[test]
    fn zoomed_release_coasts_with_the_recent_velocity() {
        let env = TestEnv::new("zoom-fling-forward");
        let mut rt = zoomed_runtime(&env);
        rt.pointer_down(640.0, 400.0);
        rt.frame(1.0 / 60.0);
        // A fast drag that bleeds off to under 1 px per frame before Up: its
        // last delta alone is below the fling threshold.
        for (x, y) in [
            (660.0, 408.0),
            (682.0, 418.0),
            (700.0, 426.0),
            (715.0, 433.0),
            (726.0, 438.0),
            (733.0, 441.0),
            (736.5, 442.5),
            (738.0, 443.3),
            (738.4, 443.5),
        ] {
            rt.pointer_move(x, y);
            rt.frame(1.0 / 60.0);
        }
        rt.pointer_up(738.4, 443.5);
        rt.frame(0.0);
        let velocity = inertia(&rt).expect("the windowed velocity still coasts");
        assert!(velocity[0] > 0.0, "x coasted backwards: {velocity:?}");
        assert!(velocity[1] > 0.0, "y coasted backwards: {velocity:?}");

        let before = rt.state.detail.zoom.image_bounds();
        frame(&mut rt, 5);
        let after = rt.state.detail.zoom.image_bounds();
        assert!(
            after.x > before.x && after.y > before.y,
            "the coast moves content right/down: {before:?} -> {after:?}"
        );
    }

    #[test]
    fn zoomed_release_after_a_pause_does_not_coast() {
        let env = TestEnv::new("zoom-fling-pause");
        let mut rt = zoomed_runtime(&env);
        rt.pointer_down(640.0, 400.0);
        rt.frame(1.0 / 60.0);
        rt.pointer_move(740.0, 440.0);
        rt.frame(1.0 / 60.0);
        rt.frame(0.3);
        rt.pointer_up(740.0, 440.0);
        rt.frame(0.0);
        assert!(
            inertia(&rt).is_none(),
            "a stationary pause before Up must not fling at the old speed"
        );
    }

    #[test]
    fn zoomed_release_survives_a_backwards_jitter() {
        let env = TestEnv::new("zoom-fling-jitter");
        let mut rt = zoomed_runtime(&env);
        rt.pointer_down(640.0, 400.0);
        rt.frame(1.0 / 60.0);
        for (x, y) in [
            (660.0, 408.0),
            (682.0, 418.0),
            (700.0, 426.0),
            (715.0, 433.0),
            (726.0, 438.0),
            (733.0, 441.0),
            (736.0, 442.0),
            (734.0, 441.0),
        ] {
            rt.pointer_move(x, y);
            rt.frame(1.0 / 60.0);
        }
        rt.pointer_up(734.0, 441.0);
        rt.frame(0.0);
        let velocity = inertia(&rt).expect("the dominant direction still coasts");
        assert!(
            velocity[0] > 0.0,
            "a 2 px pullback reversed x: {velocity:?}"
        );
        assert!(
            velocity[1] > 0.0,
            "a 1 px pullback reversed y: {velocity:?}"
        );
    }

    #[test]
    fn zoom_to_pager_handoff_continues_the_gesture() {
        let env = TestEnv::new("zoom-handoff");
        let mut shell = env.shell_with_posts(20);
        shell.detail.width = 1280.0;
        shell.detail.height = 800.0;
        shell.open_detail(0);
        shell.detail.requests.clear();
        let center = Point::new(640.0, 400.0);
        shell.detail.zoom.begin_pinch(center);
        shell.detail.zoom.pinch(center, 2.5);
        shell.detail.zoom.end_pinch();
        assert!(shell.detail.zoom.can_pan_x());
        assert!(shell.detail.zoom.pan(Point::new(-10_000.0, 0.0)));
        let edge = shell.detail.zoom.image_bounds();

        let mut rt = Runtime::new(shell, view, (1280.0, 800.0), Env::new(true, 1.0));
        rt.poll = Some(crate::app::poll);
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.detail.index, 0);
        assert!((rt.state.detail.zoom.image_bounds().x - edge.x).abs() < 0.5);

        rt.pointer_down(640.0, 400.0);
        rt.pointer_move(500.0, 400.0);
        rt.frame(1.0 / 60.0);
        assert!(
            rt.state.detail.pager_handoff,
            "the blocked edge hands the gesture to the pager"
        );
        assert!(
            rt.state.detail.pager.page() > 0.05,
            "the forwarding sample moves the page, got {}",
            rt.state.detail.pager.page()
        );
        assert!(
            (rt.state.detail.zoom.image_bounds().x - edge.x).abs() < 0.5,
            "the zoom stops panning once the pager owns the gesture"
        );

        rt.pointer_move(300.0, 400.0);
        rt.frame(1.0 / 60.0);
        assert!(
            rt.state.detail.pager.page() > 0.2,
            "the rest of the gesture keeps paging, got {}",
            rt.state.detail.pager.page()
        );
        assert!((rt.state.detail.zoom.image_bounds().x - edge.x).abs() < 0.5);
        rt.pointer_up(300.0, 400.0);
        frame(&mut rt, 60);
        assert_eq!(
            rt.state.detail.index, 1,
            "the release commits the next page"
        );
    }

    #[test]
    fn swipe_page_change_resets_zoom_but_step_keeps_it() {
        // Swipe (edge handoff) into the next post arrives unzoomed.
        let env = TestEnv::new("swipe-reset-zoom");
        let mut rt = zoomed_runtime(&env);
        assert!(rt.state.detail.zoom.pan(Point::new(-10_000.0, 0.0)));
        rt.pointer_down(640.0, 400.0);
        rt.pointer_move(500.0, 400.0);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.detail.pager_handoff);
        rt.pointer_move(300.0, 400.0);
        rt.frame(1.0 / 60.0);
        rt.pointer_up(300.0, 400.0);
        frame(&mut rt, 60);
        assert_eq!(rt.state.detail.index, 1, "the release commits the next page");
        assert!(
            (rt.state.detail.zoom.scale() - 1.0).abs() < 1e-3,
            "a swipe page change resets zoom, got {}",
            rt.state.detail.zoom.scale()
        );

        // An explicit step (chevron/keyboard) keeps the zoom.
        let env = TestEnv::new("step-keeps-zoom");
        let mut rt = zoomed_runtime(&env);
        rt.update(|shell, _| shell.step_detail(1));
        frame(&mut rt, 10);
        assert_eq!(rt.state.detail.index, 1);
        assert!(
            (rt.state.detail.zoom.scale() - 2.5).abs() < 1e-3,
            "a step page change keeps zoom, got {}",
            rt.state.detail.zoom.scale()
        );
    }

    fn assert_bounds_clamped(bounds: crate::detail::zoom::Rect, viewport: (f32, f32)) {
        let eps = 0.5;
        let clamp_axis = |start: f32, size: f32, extent: f32, axis: &str| {
            let overflow = ((size - extent) * 0.5).max(0.0);
            let centred = (extent - size) * 0.5;
            let (low, high) = (centred - overflow, centred + overflow);
            assert!(
                start >= low - eps && start <= high + eps,
                "{axis} {start} is outside the clamped range {low}..={high}"
            );
        };
        clamp_axis(bounds.x, bounds.width, viewport.0, "x");
        clamp_axis(bounds.y, bounds.height, viewport.1, "y");
    }

    fn detail_runtime(env: &TestEnv) -> Runtime<Shell> {
        let mut shell = env.shell_with_posts(20);
        shell.detail.width = 1280.0;
        shell.detail.height = 800.0;
        shell.open_detail(0);
        shell.detail.requests.clear();
        let mut rt = Runtime::new(shell, view, (1280.0, 800.0), Env::new(true, 1.0));
        rt.poll = Some(crate::app::poll);
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        rt
    }

    fn detail_runtime_with_ambient(env: &TestEnv) -> Runtime<Shell> {
        let mut shell = env.shell_with_posts(20);
        shell.detail.width = 1280.0;
        shell.detail.height = 800.0;
        let post = shell
            .model()
            .and_then(|model| model.post_at(0))
            .expect("post");
        let cache = shell.grid.cache.clone().expect("image cache");
        let image = cache.rgba(64, 64, [40, 90, 140, 255].repeat(64 * 64));
        image.wait().expect("rgba decodes");
        shell.store_detail_image(post.id, image);
        shell.open_detail(0);
        shell.detail.requests.clear();
        let mut rt = Runtime::new(shell, view, (1280.0, 800.0), Env::new(true, 1.0));
        rt.poll = Some(crate::app::poll);
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        rt
    }

    fn swipe(rt: &mut Runtime<Shell>, from: (f32, f32), to: (f32, f32)) {
        rt.pointer_down(from.0, from.1);
        rt.frame(1.0 / 60.0);
        rt.pointer_move(to.0, to.1);
        rt.frame(1.0 / 60.0);
        rt.pointer_up(to.0, to.1);
        rt.frame(1.0 / 60.0);
    }

    #[test]
    fn page_change_keeps_the_zoom_and_reclamps_it() {
        let env = TestEnv::new("page-keeps-zoom");
        let mut shell = env.shell_with_posts(20);
        shell.detail.width = 1280.0;
        shell.detail.height = 800.0;
        shell.open_detail(0);
        shell.detail.requests.clear();
        let center = Point::new(640.0, 400.0);
        shell.detail.zoom.begin_pinch(center);
        shell.detail.zoom.pinch(center, 2.5);
        shell.detail.zoom.end_pinch();
        assert!(shell.detail.zoom.pan(Point::new(-10_000.0, -10_000.0)));
        assert!((shell.detail.zoom.scale() - 2.5).abs() < 1e-3);
        let viewport = (shell.detail.width, shell.detail.height);

        shell.jump_detail(1);
        assert_eq!(shell.detail.index, 1);
        assert!(
            (shell.detail.zoom.scale() - 2.5).abs() < 1e-3,
            "a page change keeps the pinch scale, got {}",
            shell.detail.zoom.scale()
        );
        assert_bounds_clamped(shell.detail.zoom.image_bounds(), viewport);

        shell.close_detail();
        assert!(
            (shell.detail.zoom.scale() - 1.0).abs() < 1e-6,
            "closing resets the zoom, got {}",
            shell.detail.zoom.scale()
        );
        assert!(!shell.detail.zoom.is_zoomed());
        assert_bounds_clamped(shell.detail.zoom.image_bounds(), viewport);
    }

    #[test]
    fn pinch_tracks_each_magnify_event_without_animation() {
        let env = TestEnv::new("pinch-direct");
        let mut rt = detail_runtime(&env);
        let at = |delta: f32| MagnifyEvent::new(delta).at(640.0, 400.0);

        rt.magnify_event(at(0.0).phase(GesturePhase::Began));
        rt.frame(1.0 / 60.0);
        assert!(!rt.state.detail.zoom.is_animating());

        rt.magnify_event(at(0.2).phase(GesturePhase::Moved));
        rt.frame(1.0 / 60.0);
        assert!(
            (rt.state.detail.zoom.scale() - 1.2).abs() < 1e-3,
            "the first move applies its factor immediately, got {}",
            rt.state.detail.zoom.scale()
        );
        assert!(!rt.state.detail.zoom.is_animating());

        rt.magnify_event(at(0.25).phase(GesturePhase::Moved));
        rt.frame(1.0 / 60.0);
        assert!(
            (rt.state.detail.zoom.scale() - 1.5).abs() < 1e-3,
            "the second move multiplies the current scale, got {}",
            rt.state.detail.zoom.scale()
        );
        assert!(!rt.state.detail.zoom.is_animating());

        rt.magnify_event(at(0.0).phase(GesturePhase::Ended));
        rt.frame(1.0 / 60.0);
        assert!((rt.state.detail.zoom.scale() - 1.5).abs() < 1e-3);
        assert!(!rt.state.detail.zoom.is_animating());
    }

    #[test]
    fn edge_paging_toggle_gates_the_handoff() {
        let env = TestEnv::new("edge-paging-toggle");
        let mut shell = env.shell_with_posts(20);
        shell.detail.width = 1280.0;
        shell.detail.height = 800.0;
        shell.open_detail(0);
        shell.detail.requests.clear();
        let center = Point::new(640.0, 400.0);
        shell.detail.zoom.begin_pinch(center);
        shell.detail.zoom.pinch(center, 2.5);
        shell.detail.zoom.end_pinch();
        assert!(shell.detail.zoom.pan(Point::new(-10_000.0, 0.0)));
        assert!(shell.edge_paging(), "edge paging defaults on");
        shell.toggle_edge_paging();
        assert!(!shell.edge_paging());

        let mut rt = Runtime::new(shell, view, (1280.0, 800.0), Env::new(true, 1.0));
        rt.poll = Some(crate::app::poll);
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        let edge = rt.state.detail.zoom.image_bounds().x;

        rt.pointer_down(640.0, 400.0);
        rt.pointer_move(500.0, 400.0);
        rt.frame(1.0 / 60.0);
        assert!(
            !rt.state.detail.pager_handoff,
            "a disabled edge paging keeps the gesture in the zoom"
        );
        assert_eq!(rt.state.detail.pager.page(), 0.0, "the pager never moves");
        assert!(
            (rt.state.detail.zoom.image_bounds().x - edge).abs() < 0.5,
            "the pan clamps at the edge"
        );
        rt.pointer_up(500.0, 400.0);
        frame(&mut rt, 30);
        assert_eq!(rt.state.detail.index, 0, "the release stays on the post");

        rt.update(|shell, _| shell.toggle_edge_paging());
        assert!(rt.state.edge_paging());
        rt.pointer_down(640.0, 400.0);
        rt.pointer_move(500.0, 400.0);
        rt.frame(1.0 / 60.0);
        assert!(
            rt.state.detail.pager_handoff,
            "re-enabled edge paging hands the gesture to the pager"
        );
        rt.pointer_move(300.0, 400.0);
        rt.frame(1.0 / 60.0);
        rt.pointer_up(300.0, 400.0);
        frame(&mut rt, 60);
        assert_eq!(rt.state.detail.index, 1);
        assert!(
            (rt.state.detail.zoom.scale() - 1.0).abs() < 1e-3,
            "a handed-off swipe page change resets the zoom"
        );
    }

    #[test]
    fn video_double_tap_zones_split_thirds() {
        assert_eq!(video_double_tap_zone(0.0, 900.0), VideoDoubleTapZone::Left);
        assert_eq!(video_double_tap_zone(299.0, 900.0), VideoDoubleTapZone::Left);
        assert_eq!(video_double_tap_zone(300.0, 900.0), VideoDoubleTapZone::Middle);
        assert_eq!(video_double_tap_zone(450.0, 900.0), VideoDoubleTapZone::Middle);
        assert_eq!(video_double_tap_zone(600.0, 900.0), VideoDoubleTapZone::Middle);
        assert_eq!(video_double_tap_zone(601.0, 900.0), VideoDoubleTapZone::Right);
        assert_eq!(video_double_tap_zone(900.0, 900.0), VideoDoubleTapZone::Right);
    }

    #[test]
    fn swipe_down_closes_the_detail() {
        let env = TestEnv::new("dismiss-down");
        let mut rt = detail_runtime(&env);
        swipe(&mut rt, (640.0, 300.0), (640.0, 440.0));
        assert_eq!(
            rt.state.detail.dismiss.phase(),
            DismissPhase::Out,
            "the drop starts the slide-out"
        );
        assert_eq!(
            rt.state.page,
            crate::state::Page::Detail,
            "the post must not close on the same frame as the drop"
        );
        frame(&mut rt, 30);
        assert_eq!(
            rt.state.page,
            crate::state::Page::Grid,
            "a long downward swipe closes the post after the slide-out"
        );
    }

    #[test]
    fn reopen_during_dismiss_exit_does_not_slide_the_old_post() {
        let env = TestEnv::new("reopen-during-exit");
        let mut rt = detail_runtime(&env);
        frame(&mut rt, 40);
        let old_id = rt
            .state
            .model()
            .and_then(|model| model.post_at(0))
            .expect("post")
            .id;

        swipe(&mut rt, (640.0, 300.0), (640.0, 440.0));
        assert_eq!(rt.state.detail.dismiss.phase(), DismissPhase::Out);
        let mut frames = 0;
        while rt.state.page != crate::state::Page::Grid && frames < 40 {
            rt.frame(1.0 / 60.0);
            frames += 1;
        }
        assert_eq!(
            rt.state.page,
            crate::state::Page::Grid,
            "the slide-out closes the post"
        );
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.key.as_deref() == Some("detail-root") && e.exiting),
            "the detail exit is still playing when the neighbour is opened"
        );

        rt.update(|shell: &mut Shell, _| shell.open_grid_index(1));
        rt.frame(0.0);
        assert_eq!(rt.state.page, crate::state::Page::Detail);
        assert_eq!(rt.state.detail.index, 1);
        assert_eq!(rt.state.detail.pager.page(), 1.0, "the new post starts at rest");
        assert!(!rt.state.detail.pager.is_animating());
        assert_eq!(rt.state.detail.dismiss.offset(), 0.0);
        assert_eq!(rt.state.detail.dismiss.phase(), DismissPhase::Idle);
        assert!(!rt.state.detail.dismiss.is_animating());

        let old_media_key = format!("detail-media-{old_id}");
        // Layout must land at -1280 (one page left) instantly; the DRAWN rect
        // additionally carries the detail-root enter scale (0.97->1.0 about
        // the window centre), which presents a correct -1280 layout x anywhere
        // in [-1280, -1222]. Assert the layout invariant exactly and the drawn
        // rect beyond the worst-case scaled bound; the pre-fix bug presented
        // the slot at x=0 sliding across.
        for _ in 0..6 {
            if let Some(slot_info) = rt
                .elements()
                .iter()
                .find(|e| e.key.as_deref() == Some("detail-slot-0") && !e.exiting)
            {
                assert!(
                    slot_info.target[0] <= -1279.0,
                    "the neighbour slot's layout lands off-screen at once: {:?}",
                    slot_info.target
                );
            }
            if let Some((old_media, _)) = rt.presented(&old_media_key) {
                assert!(
                    old_media[0] <= -1200.0,
                    "the old post must not slide alongside the new enter: {old_media:?}"
                );
            }
            rt.frame(1.0 / 60.0);
        }
        assert!(
            rt.presented(&format!("detail-media-{}",
                rt.state
                    .model()
                    .and_then(|model| model.post_at(1))
                    .expect("post")
                    .id))
            .is_some(),
            "the new post's media is mounted"
        );
    }

    #[test]
    fn swipe_up_closes_the_detail() {
        let env = TestEnv::new("dismiss-up");
        let mut rt = detail_runtime(&env);
        swipe(&mut rt, (640.0, 500.0), (640.0, 360.0));
        assert_eq!(rt.state.detail.dismiss.phase(), DismissPhase::Out);
        frame(&mut rt, 30);
        assert_eq!(
            rt.state.page,
            crate::state::Page::Grid,
            "a long upward swipe closes the post after the slide-out"
        );
    }

    #[test]
    fn small_vertical_swipe_keeps_the_detail() {
        let env = TestEnv::new("dismiss-small");
        let mut rt = detail_runtime(&env);
        swipe(&mut rt, (640.0, 400.0), (640.0, 440.0));
        assert_eq!(
            rt.state.page,
            crate::state::Page::Detail,
            "a short vertical drag must not dismiss"
        );
        assert_eq!(rt.state.detail.index, 0);
        assert_eq!(
            rt.state.detail.dismiss.phase(),
            DismissPhase::SpringBack,
            "the short drag springs back instead of closing"
        );
        frame(&mut rt, 40);
        assert_eq!(rt.state.detail.dismiss.offset(), 0.0);
        assert_eq!(rt.state.detail.dismiss.phase(), DismissPhase::Idle);
    }

    #[test]
    fn vertical_drag_follows_the_finger_and_leaves_the_chrome() {
        let env = TestEnv::new("dismiss-follow");
        let mut rt = detail_runtime_with_ambient(&env);
        let post = rt
            .state
            .model()
            .and_then(|model| model.post_at(0))
            .expect("post");
        let media_key = format!("detail-media-{}", post.id);
        let (chrome_before, _) = rt.presented("detail-counter").expect("chrome");
        rt.pointer_down(640.0, 400.0);
        rt.frame(1.0 / 60.0);
        rt.pointer_move(640.0, 450.0);
        rt.frame(1.0 / 60.0);
        let offset = rt.state.detail.dismiss.offset();
        assert!(offset > 0.0, "the media follows the drag");
        let (media, _) = rt.presented(&media_key).expect("current media");
        let (chrome, _) = rt.presented("detail-counter").expect("chrome");
        assert!(
            (media[1] - offset).abs() < 1.5,
            "the current media is offset by the live drag: media {media:?}, offset {offset}"
        );
        let (ambient, _) = rt.presented("detail-ambient").expect("ambient");
        assert!(
            ambient[1].abs() < 0.01 && (ambient[3] - 800.0).abs() < 1.0,
            "the background stays mounted and fixed while the media slides: {ambient:?}"
        );
        assert!(
            (chrome[0] - chrome_before[0]).abs() < 0.01,
            "the chrome must stay fixed during the dismiss: {chrome_before:?} -> {chrome:?}"
        );
        rt.pointer_up(640.0, 450.0);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.detail.dismiss.phase(), DismissPhase::SpringBack);
        frame(&mut rt, 40);
        assert_eq!(rt.state.page, crate::state::Page::Detail);
        assert_eq!(rt.state.detail.dismiss.offset(), 0.0);
    }

    #[test]
    fn fast_vertical_flick_closes_the_detail() {
        let env = TestEnv::new("dismiss-flick");
        let mut rt = detail_runtime(&env);
        swipe(&mut rt, (640.0, 400.0), (640.0, 470.0));
        assert_eq!(rt.state.detail.dismiss.phase(), DismissPhase::Out);
        frame(&mut rt, 30);
        assert_eq!(
            rt.state.page,
            crate::state::Page::Grid,
            "a short fast vertical flick closes the post"
        );
    }

    #[test]
    fn vertical_swipe_keeps_the_sheet_open() {
        let env = TestEnv::new("dismiss-sheet");
        let mut rt = detail_runtime(&env);
        rt.update(|shell, _| shell.detail.sheet = true);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.detail.sheet);
        swipe(&mut rt, (640.0, 300.0), (640.0, 440.0));
        assert_eq!(rt.state.page, crate::state::Page::Detail);
        assert_eq!(
            rt.state.detail.dismiss.offset(),
            0.0,
            "the sheet guards the live dismiss too"
        );
    }

    #[test]
    fn a_pinch_cancels_a_started_dismiss() {
        let env = TestEnv::new("dismiss-pinch-cancel");
        let mut rt = detail_runtime(&env);
        rt.pointer_down(640.0, 400.0);
        rt.frame(1.0 / 60.0);
        rt.pointer_move(640.0, 450.0);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.detail.dismiss.offset() > 0.0);
        rt.magnify_event(
            MagnifyEvent::new(0.0)
                .at(640.0, 400.0)
                .phase(GesturePhase::Began),
        );
        rt.frame(1.0 / 60.0);
        assert_eq!(
            rt.state.detail.dismiss.offset(),
            0.0,
            "a second finger drops the dismiss follow"
        );
        rt.pointer_up(640.0, 450.0);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.page, crate::state::Page::Detail);
    }

    #[test]
    fn diagonal_drag_does_not_dismiss() {
        let env = TestEnv::new("dismiss-diagonal");
        let mut rt = detail_runtime(&env);
        // 140 pt down but 80 pt across: below the pager's vertical axis lock.
        swipe(&mut rt, (640.0, 300.0), (720.0, 440.0));
        assert_eq!(
            rt.state.page,
            crate::state::Page::Detail,
            "a diagonal drag is not a dismiss"
        );
        assert_eq!(rt.state.detail.index, 0);
        assert_eq!(rt.state.detail.dismiss.offset(), 0.0);
    }

    #[test]
    fn horizontal_swipe_still_pages() {
        let env = TestEnv::new("swipe-pages");
        let mut rt = detail_runtime(&env);
        rt.pointer_down(800.0, 400.0);
        rt.frame(1.0 / 60.0);
        rt.pointer_move(400.0, 400.0);
        rt.frame(1.0 / 60.0);
        assert!(
            rt.state.detail.pager.page() > 0.2,
            "the horizontal drag moves the pager"
        );
        rt.pointer_up(400.0, 400.0);
        frame(&mut rt, 60);
        assert_eq!(rt.state.page, crate::state::Page::Detail);
        assert_eq!(rt.state.detail.index, 1, "a horizontal release pages");
    }

    #[test]
    fn zoomed_vertical_swipe_pans_without_closing() {
        let env = TestEnv::new("swipe-zoom-pan");
        let mut rt = zoomed_runtime(&env);
        let before = rt.state.detail.zoom.image_bounds();
        rt.pointer_down(640.0, 400.0);
        rt.pointer_move(640.0, 520.0);
        rt.frame(1.0 / 60.0);
        rt.pointer_up(640.0, 520.0);
        rt.frame(0.0);
        assert_eq!(
            rt.state.page,
            crate::state::Page::Detail,
            "a zoomed vertical drag pans, it does not dismiss"
        );
        assert_eq!(rt.state.detail.index, 0);
        assert!(
            rt.state.detail.zoom.image_bounds().y > before.y + 50.0,
            "the zoom panned down: {before:?} -> {:?}",
            rt.state.detail.zoom.image_bounds()
        );
    }
}
