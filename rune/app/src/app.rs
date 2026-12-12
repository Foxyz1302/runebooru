//! Rune app wiring: setup, first-frame readiness, poll, key handling and the app spec.

use std::rc::Rc;
use std::sync::Arc;

use rune::{App, AppSpec, ImageCache, Titlebar, Tx, Waker};

use crate::grid::thumbs::ThumbPool;
use crate::state::hud;
use crate::util::env::{detail_log, frame_log, grid_log};
use crate::util::format::friendly_more_error;
use crate::view::view;

use crate::state::{Page, Shell};

/// Called before frame 1. Nothing that touches the network or walks the cache
/// starts here; [`Shell::on_ready`] owns that so the first frame is visible
/// first.
pub fn setup(shell: &mut Shell, waker: Waker) {
    let Some(model) = shell.model().cloned() else {
        return;
    };
    shell.tasks.search.set_waker(waker.clone());
    shell.tasks.more.set_waker(waker.clone());
    shell.tasks.detail_latest.set_waker(waker.clone());
    shell.tasks.video_open.set_waker(waker.clone());
    shell.tasks.auth.set_waker(waker.clone());
    shell.tasks.cache_scan.set_waker(waker.clone());
    shell.pasteboard.set_waker(waker.clone());
    shell.grid.cache = Some(Rc::new(ImageCache::new(waker.clone())));
    *shell.grid.items.borrow_mut() = None;
    let thumbs = ThumbPool::new(Arc::clone(&model));
    thumbs.set_waker(waker.clone());
    shell.grid.thumbs = Some(thumbs);
    shell.ui.waker = Some(waker);
}

impl Shell {
    /// Runs once after the first frame. Restored search, silent auth and the
    /// cache scan start here, not in `setup`.
    pub(crate) fn on_ready(&mut self, tx: &mut Tx) {
        if self.ui.started {
            return;
        }
        self.ui.started = true;
        // `--search` replaces the restored query before auth is kicked off,
        // so a held restored search (stored account) runs the intent query
        // once sign-in answers, and an unheld one runs it right below.
        if let Some(query) = self.startup.search.take() {
            self.query = rune::TextEdit::new(&query);
            self.grid.last_query = query;
        }
        if let Some(model) = self.model().cloned()
            && model.has_stored_account()
            && self.settings.auth_request == 0
            && !self.settings.auth_phase.is_in_flight()
        {
            self.restore_stored_account();
        }
        // A stored account must answer before the auto-search runs; otherwise
        // the first page is fetched anonymously and the signed-in grid never
        // replaces it. A failure waits for an explicit retry or guest browse.
        if !self.settings.auth_phase.is_in_flight()
            && !self.settings.auth_phase.is_failed()
            // A source switch or a submitted search before readiness already has a
            // request in flight; keep that result instead of starting a second one.
            && !self.grid.searching
            && self.grid.tiles.borrow().is_empty()
        {
            let query = self.grid.last_query.clone();
            self.start_search(query);
        }
        if self.startup.settings {
            self.startup.settings = false;
            self.open_settings();
        }
        self.scan_cache();
        tx.instant();
    }
}

pub fn poll(shell: &mut Shell, now: f64, tx: &mut Tx) -> bool {
    let mut changed = false;
    let poll_start = std::time::Instant::now();
    let frame_dt = now - shell.ui.last_now;
    shell.ui.now = now;
    if shell.poll_toast(now, tx) {
        changed = true;
    }
    if shell.poll_pasteboard(tx) {
        changed = true;
    }
    if shell.poll_return_highlight(now, tx) {
        changed = true;
    }
    shell.sync_video_cursor(tx);
    let _perf_hud = shell.model().is_some_and(|model| {
        model
            .settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .perf_hud
    });
    #[cfg(target_os = "android")]
    if _perf_hud
        && crate::state::hud::note_poll_frame(&mut shell.ui.frame_stats, now)
        && crate::state::hud::take_poll_publish(&mut shell.ui.frame_stats, now)
    {
        // Throttled publish: committing per sample would keep the host
        // redrawing at vsync on a static screen.
        changed = true;
    }

    if let Some(answer) = shell.tasks.search.take() {
        shell.grid.searching = false;
        if let Some(model) = shell.model().cloned()
            && answer.generation == model.search_gen()
        {
            match answer.result {
                Ok(page) => {
                    model.apply_page(answer.generation, answer.query, page);
                    shell.adopt_posts();
                    shell.relayout();
                    shell.rearm_near_end();
                    // A pushed/replaced search animates its content in
                    // as it lands; the entrance plays even in this
                    // instant commit via `enter_in_instant` on the
                    // rekeyed grid content.
                    if let Some(dir) = shell.grid.pending_content_anim.take() {
                        shell.bump_content_anim(dir);
                    }
                    tx.scroll_to("grid-scroll", 0.0, 0.0);
                    tx.instant();
                    changed = true;
                    // `--open n`: land directly on detail once the first
                    // successful page is in. Stale generations and failed
                    // searches never reach here, so the intent survives
                    // until a grid actually loads.
                    if shell.post_count() > 0
                        && let Some(index) = shell.startup.open.take()
                    {
                        shell.open_detail(index);
                        if shell.startup.sheet {
                            shell.startup.sheet = false;
                            shell.detail.sheet = true;
                        }
                        tx.animated();
                    }
                }
                Err(error) => {
                    // No content landed, so no content animation.
                    shell.grid.pending_content_anim = None;
                    shell.grid.error = Some(error);
                    changed = true;
                }
            }
        }
    }

    if let Some(answer) = shell.tasks.more.take() {
        shell.grid.more_loading = false;
        if let Some(model) = shell.model().cloned()
            && answer.generation == model.search_gen()
        {
            match answer.result {
                Ok(page) => {
                    let page_no = page.page;
                    let source_has_more = page.has_more;
                    let added = model.apply_more(answer.generation, page);
                    if grid_log() {
                        eprintln!(
                            "more: page {page_no} added {:?} source_has_more {source_has_more} posts {}",
                            added,
                            model.post_count()
                        );
                    }
                    if added.is_some_and(|added| added > 0) {
                        shell.adopt_posts();
                        shell.relayout();
                        // A page is one growth step larger than the re-arm band at some widths;
                        // let the next poll re-evaluate near-end against the new content.
                        shell.rearm_near_end();
                        changed = true;
                    }
                }
                Err(error) => {
                    shell.grid.error = Some(friendly_more_error(&error));
                    changed = true;
                }
            }
        }
    }

    if shell.drain_thumbs() {
        changed = true;
    }
    if shell.take_thumb_fade_due() {
        // A thumbnail landed ready for its one-time fade-in. Poll commits
        // are unprompted (new mounts would land at once); mark this one
        // animated so the wrapper entrance plays, as the detail open
        // below does for the same reason.
        tx.animated();
    }
    if shell.poll_thumb_release(tx) {
        // A first build withheld its ready image (ready-before-mount):
        // this rebuild mounts the wrapper under the now-present card.
        changed = true;
    }

    if let Some(answer) = shell.tasks.auth.take() {
        if shell.handle_auth_answer(answer) {
            changed = true;
        }
    }
    if let Some(answer) = shell.tasks.cache_scan.take() {
        shell.settings.cache_bytes = answer.bytes;
        // The byte count only exists on screen while the panel is open.
        if shell.settings.open {
            changed = true;
        }
    }

    if let Some(answer) = shell.tasks.detail_latest.take() {
        if detail_log() {
            eprintln!(
                "detail answer request {} id {} ok {}",
                answer.request,
                answer.id,
                answer.result.is_ok()
            );
        }
        if shell.detail.requests.get(&answer.id) == Some(&answer.request) {
            shell.detail.requests.remove(&answer.id);
            match answer.result {
                Ok(path) => {
                    if answer.video {
                        shell.store_video_path(answer.id, path.clone());
                    } else {
                        shell.store_detail_path(answer.id, Ok(path.clone()));
                    }
                    // Paths, tiers and video sources are all in the state
                    // module; this decodes an image or opens the video.
                    shell.ensure_detail_media();
                    if let Some(model) = shell.model() {
                        model.retain_detail_progress(|keep| keep != answer.id);
                    }
                    shell.update_zoom_bounds();
                }
                Err(error) => {
                    if answer.video {
                        shell.fail_video(answer.id, &error);
                    } else {
                        shell.store_detail_path(answer.id, Err(error));
                    }
                }
            }
            changed = true;
        }
    }

    // Download-then-copy settlement runs after the detail answer above (a
    // joined waiter may already have stored the path) and on every page:
    // closing the menu, paging away or leaving detail never drops the job.
    if shell.poll_pending_copy(tx) {
        changed = true;
    }

    if let Some(index) = shell.grid.open_request.take() {
        shell.open_detail(index);
        // Poll commits are unprompted (would unmount/mount at once); mark
        // this one animated so the detail enter transition plays.
        tx.animated();
        changed = true;
    }

    if let Some(answer) = shell.tasks.video_open.take() {
        if detail_log() {
            eprintln!(
                "video open answer request {} id {} ok {}",
                answer.request,
                answer.id,
                answer.result.is_ok()
            );
        }
        if shell.accept_video_open(answer) {
            changed = true;
        }
    }

    if shell.page == Page::Detail {
        let scale = shell.ui.scale.get();
        if shell.detail.pager.scale_factor() != scale {
            shell.detail.pager.set_scale_factor(scale);
        }
        if shell.sync_detail_tier() {
            changed = true;
        }
        shell.set_detail_video_target();
        if let Some(post) = shell
            .model()
            .and_then(|model| model.post_at(shell.detail.index))
        {
            let ready = shell
                .detail
                .images
                .get(&post.id)
                .is_some_and(|image| image.is_ready());
            if ready != shell.detail.image_ready_seen {
                shell.detail.image_ready_seen = ready;
                changed = true;
            }
            let full_ready = shell
                .detail
                .full_image
                .as_ref()
                .is_some_and(|(id, image)| *id == post.id && image.is_ready());
            if full_ready != shell.detail.full_ready_seen {
                shell.detail.full_ready_seen = full_ready;
                changed = true;
            }
        }
        if shell.poll_video(now, tx) {
            changed = true;
        }
        // No sheet scroll frost gate: the panel keeps its backdrop blur
        // at every scroll offset while the frosted-glass toggle is on
        // (owner preference, 2026-12-11 — consistent frost over the
        // ~6 ms a σ→0-while-moving gate saved). Nothing to settle here.
    }

    let dt = (now - shell.ui.last_now).clamp(0.0, 0.05);
    shell.ui.last_now = now;
    if shell.page == Page::Detail {
        shell.drop_stale_detail_progress();
        let video_id = shell.detail.video.as_ref().map(|(id, _)| *id);
        let current_request = shell
            .current_detail_id()
            .filter(|id| shell.detail.requests.contains_key(id));
        if let Some(model) = shell.model()
            && model.take_detail_progress_update()
        {
            // The copy menu's file row reads registry progress too: while
            // it is open on this post (or a pending copy targets it), a
            // progress revision must repaint even when no detail/media
            // request is waiting on those bytes.
            let pending_id = shell.pending_copy.as_ref().map(|job| job.post_id);
            let menu_id = shell
                .detail
                .copy_menu
                .is_some()
                .then(|| shell.current_detail_id())
                .flatten();
            let active = current_request.is_some_and(|id| model.detail_progress(id).is_some())
                || video_id.is_some_and(|id| model.detail_progress(id).is_some())
                || pending_id.is_some_and(|id| model.detail_progress(id).is_some())
                || menu_id.is_some_and(|id| model.detail_progress(id).is_some());
            if active {
                changed = true;
            }
        }
        let reduced_motion = shell.ui.reduced_motion.get();
        if shell.detail.pager.is_animating() {
            shell
                .detail
                .pager
                .tick(std::time::Duration::from_secs_f64(dt), reduced_motion);
            shell.sync_detail();
            changed = true;
            tx.wake_after(std::time::Duration::ZERO);
        }
        if shell.detail.zoom.is_animating() {
            shell
                .detail
                .zoom
                .tick(std::time::Duration::from_secs_f64(dt), reduced_motion);
            changed = true;
            tx.wake_after(std::time::Duration::ZERO);
        }
        if shell.detail.dismiss.is_animating() {
            match shell
                .detail
                .dismiss
                .tick(std::time::Duration::from_secs_f64(dt), reduced_motion)
            {
                crate::detail::dismiss::DismissStep::Close => {
                    shell.close_detail_at(now);
                    // Poll commits are unprompted (would unmount at once);
                    // mark animated so the detail exit transition plays
                    // from the slid-out position.
                    tx.animated();
                    changed = true;
                    tx.request_poll();
                }
                crate::detail::dismiss::DismissStep::Moving => {
                    changed = true;
                    tx.wake_after(std::time::Duration::ZERO);
                }
                crate::detail::dismiss::DismissStep::Idle => {
                    changed = true;
                }
            }
        }
        if shell.refresh_detail_ambient() {
            changed = true;
        }
    }

    // State telemetry for scripted free-form perf recording
    // (scripts/device-perf.py --freeform): log quantized detail-state
    // transitions with the poll clock so present intervals from a
    // Perfetto trace can be grouped by what the app was doing.
    if crate::util::env::state_log() {
        use crate::detail::dismiss::DismissPhase;
        use crate::detail::pager::PagerPhase;
        let page = shell.detail.pager.page();
        let phase = shell.detail.pager.phase();
        let (phase_n, phase_s) = match phase {
            PagerPhase::Idle => (0u64, "Idle"),
            PagerPhase::Dragging => (1u64, "Dragging"),
            PagerPhase::Settling => (2u64, "Settling"),
        };
        let dis_phase = shell.detail.dismiss.phase();
        let (dis_n, dis_s) = match dis_phase {
            DismissPhase::Idle => (0u64, "Idle"),
            DismissPhase::Dragging => (1u64, "Dragging"),
            DismissPhase::SpringBack => (2u64, "SpringBack"),
            DismissPhase::Out => (3u64, "Out"),
        };
        let page_q = (page * 20.0).round() as i64;
        let zoom_q = (shell.detail.zoom.scale() * 20.0).round() as i64;
        let dis_q = (shell.detail.dismiss.offset() / 10.0).round() as i64;
        let sheet_q = (shell.detail.sheet_offset.get() * 0.04).round() as i64;
        let mut h: u64 = 0xcbf29ce484222325;
        for v in [
            page_q as u64,
            phase_n,
            zoom_q as u64,
            dis_n,
            dis_q as u64,
            sheet_q as u64,
            shell.detail.sheet as u64,
            shell.settings.open as u64,
        ] {
            h ^= v.wrapping_add(0x9e3779b97f4a7c15);
            h = h.wrapping_mul(0x100000001b3);
        }
        if h != shell.state_log_key {
            shell.state_log_key = h;
            eprintln!(
                "STATE t={} page={:.3} phase={} zoom={:.2} dismiss={}/{:.0} sheet={} sheet_off={:.0} settings={}",
                (now * 1000.0) as u64,
                page,
                phase_s,
                shell.detail.zoom.scale(),
                dis_s,
                shell.detail.dismiss.offset(),
                shell.detail.sheet as u8,
                shell.detail.sheet_offset.get(),
                shell.settings.open as u8
            );
        }
    }

    if shell.page == Page::Grid {
        shell.grid.drag.set_now(now);
        if shell.grid.restore_scroll_frames > 0 {
            let (content, viewport) = (
                shell.grid.content_height.get(),
                shell.grid.viewport_height.get(),
            );
            let max_offset = (content - viewport).max(0.0);
            if max_offset > 0.0 {
                // Anchor-first: a width change since the save (rotation
                // in detail, a stack pop at a new width) must land on
                // the saved post, not the saved pixel offset.
                let target = shell.saved_scroll_target().clamp(0.0, max_offset);
                tx.scroll_to_instant("grid-scroll", 0.0, target);
                shell.grid.offset.set(target);
                shell.grid.restore_scroll_frames =
                    shell.grid.restore_scroll_frames.saturating_sub(1);
                changed = true;
                tx.request_poll();
            }
        }
        let max_offset =
            (shell.grid.content_height.get() - shell.grid.viewport_height.get()).max(0.0);
        if let Some(next) = shell.grid.drag.tick(now, max_offset) {
            tx.scroll_to_instant("grid-scroll", 0.0, next);
            // Mirror the restore path: programmatic scrolls don't reliably
            // round-trip through on_scroll_offset into our cell.
            shell.grid.offset.set(next);
            changed = true;
            tx.request_poll();
        }
        // The scroll callback updates the latch and raises `near_end_due` only on an
        // allowed trip; poll just starts the page. The launch guard (`offset > 0.5`,
        // or a first page shorter than the viewport) lives in `layout::near_end_trip`.
        if shell.grid.near_end_due.get() {
            shell.grid.near_end_due.set(false);
            shell.request_more();
        }
        // Thumbnails follow the band, a new page or an explicit invalidate; an
        // unchanged band costs one cheap comparison.
        shell.refresh_band();
        // Animated-band velocity gate, settle half: `GridItems::scrolled`
        // pauses playback on fast scroll events and resumes it when they
        // slow down, but a dead stop produces no more events. Track the
        // offset here and resume once it has sat still for the settle
        // window; while paused, keep poll turning at vsync pace so the
        // resume (and its first animated frame) lands promptly — bounded
        // by the settle window after the last movement.
        if shell.grid.band_anim_paused.get() {
            let offset = shell.grid.offset.get();
            if (offset - shell.grid.band_anim_last_offset).abs() > 0.01 {
                shell.grid.band_anim_last_offset = offset;
                shell.grid.band_anim_last_move_at = now;
            }
            if now - shell.grid.band_anim_last_move_at >= crate::state::BAND_ANIM_SETTLE_SECS {
                shell.grid.band_anim_paused.set(false);
                shell.grid.band_anim_control.play();
            } else {
                tx.wake_after(std::time::Duration::ZERO);
            }
        } else {
            shell.grid.band_anim_last_offset = shell.grid.offset.get();
            shell.grid.band_anim_last_move_at = now;
        }
    }
    if frame_log() && frame_dt > 0.0 {
        eprintln!(
            "frame dt {:.3} ms poll {:.3} ms offset {:.1}",
            frame_dt * 1000.0,
            poll_start.elapsed().as_secs_f64() * 1000.0,
            shell.grid.offset.get()
        );
    }
    // A running download-then-copy (pending job, or the open menu's file
    // download) pumps like the loading spinner: its worker has no waker.
    let spinner_visible = crate::view::detail::media::detail_spinner_visible(shell)
        || shell.copy_download_visible();
    let animated_visible = crate::view::detail::media::animated_image_visible(shell);
    // A buffering stall pumps like the loading spinner: its chip arc
    // rotates on the animation clock, and poll must keep reading
    // `paused-for-cache` so resume lands promptly.
    let buffering_stalled = shell.page == Page::Detail && shell.detail.buffering;
    if hud::wants_frame_pump(spinner_visible || buffering_stalled, animated_visible) {
        tx.wake_after(std::time::Duration::ZERO);
    }
    changed
}

/// Window focus changed. On Android this is the `onPause`/`onResume`
/// pair (`RuneActivity` → native pause/resume → `SetActive`), i.e. the
/// earliest signal that the app left the foreground — ahead of
/// `onStop`/visibility — so a playing detail video pauses (and stays
/// paused on return) before its surface goes away. On desktop focus
/// loss is not backgrounding (the window may stay visible on another
/// monitor), so only visibility drives the pause there.
fn on_focus(shell: &mut Shell, focused: bool, tx: &mut Tx) {
    if cfg!(target_os = "android") {
        if focused {
            shell.note_video_foregrounded(tx.clock());
        } else {
            shell.pause_video_for_background(tx.clock());
        }
    }
}

/// Window visibility changed: Android `onStart`/`onStop`, desktop
/// minimised/hidden/covered-whole (Rune's `Sight`). Going invisible
/// pauses detail video; coming back only clears the background flag —
/// never an auto-resume.
fn on_visibility(shell: &mut Shell, visible: bool, tx: &mut Tx) {
    if visible {
        shell.note_video_foregrounded(tx.clock());
    } else {
        shell.pause_video_for_background(tx.clock());
    }
}

/// Write the last queued settings before the window goes away. Rune calls
/// close and quit as `fn` pointers, so this stays a free function.
fn flush_settings(shell: &mut Shell, _tx: &mut Tx) {
    shell.shutdown_video();
    if let Some(model) = shell.model() {
        model.flush_settings();
    }
}

pub(crate) fn on_key(shell: &mut Shell, key: &rune::KeyEvent, tx: &mut Tx) -> bool {
    if shell.settings.open && matches!(key.key, rune::Key::Escape) {
        shell.settings.open = false;
        return true;
    }
    // Grid back: pop the search stack. Android system back arrives here
    // as Escape (RuneActivity -> dispatch_back_escape), so this is also
    // the Android back path; in detail the branch below keeps its
    // zoom/sheet/close precedence, one press at a time.
    if matches!(key.key, rune::Key::Escape)
        && shell.page == Page::Grid
        && shell.pop_search_frame()
    {
        return true;
    }
    // Grid desktop shortcuts (see `state::shortcuts`): a focused text
    // field keeps its native editing/copy — Rune's editor consumes edit
    // commands before this fallback, and `text_focused` guards the paths
    // where this handler runs first. The settings panel's modal ownership
    // above keeps every shortcut off while it is open.
    if shell.page == Page::Grid
        && let Some(action) =
            crate::state::grid_shortcut(key, tx.text_focused(), shell.settings.open)
    {
        return match action {
            crate::state::GridShortcut::Copy => shell.copy_grid_link(tx),
            crate::state::GridShortcut::FocusSearch => {
                tx.focus("query", true);
                true
            }
        };
    }
    if shell.page != Page::Detail {
        return false;
    }
    // The copy menu owns the keyboard while open: its Escape closes it
    // before the zoom/sheet/detail stack below (Android back arrives as
    // Escape here too), arrows/Enter/digits drive it, everything else is
    // inert. Settings' Escape above still wins while settings is open.
    if shell.detail.copy_menu.is_some() {
        return shell.handle_copy_menu_key(key, tx);
    }
    // The tag-chip menu owns the keyboard the same way while open: its
    // Escape closes it before the sheet/detail stack below (Android back
    // arrives as Escape here too). It can only be open over the sheet.
    if shell.detail.tag_menu.is_some() {
        return shell.handle_tag_menu_key(key, tx);
    }
    shell.note_video_activity();
    if let Some(action) = shell.detail_shortcut_for(key, tx.text_focused()) {
        return shell.apply_detail_shortcut(action, tx);
    }
    // Detail arrows (see `DetailArrow`): Left/Right seek on video,
    // page on images; Up/Down page everywhere. An undecided arrow
    // (text field focused, settings open) is not ours — return false
    // so the focused editor/modal keeps it instead of paging/seeking
    // behind it. PgUp/PgDn/Home/End below page on every post.
    if matches!(
        key.key,
        rune::Key::Left | rune::Key::Right | rune::Key::Up | rune::Key::Down
    ) {
        return match shell.detail_arrow_for(key, tx.text_focused()) {
            Some(action) => shell.apply_detail_arrow(action, tx),
            None => false,
        };
    }
    match &key.key {
        rune::Key::Escape => {
            if shell.detail.zoom.is_zoomed() {
                shell.detail.zoom.reset();
            } else if shell.detail.sheet {
                shell.detail.sheet = false;
                shell.detail.tag_menu = None;
            } else {
                shell.close_detail_at(tx.clock());
            }
            true
        }
        rune::Key::PageUp => {
            shell.step_detail(-1);
            true
        }
        rune::Key::PageDown => {
            shell.step_detail(1);
            true
        }
        rune::Key::Home => {
            shell.jump_detail(0);
            true
        }
        rune::Key::End => {
            shell.jump_detail(shell.post_count().saturating_sub(1));
            true
        }
        rune::Key::Text(text) if text.as_str() == " " && shell.current_video_id().is_some() => {
            shell.toggle_video_pause();
            true
        }
        _ => false,
    }
}

pub fn spec() -> AppSpec<Shell> {
    AppSpec {
        fonts: &[include_bytes!("../assets/lucide.ttf")],
        setup: Some(setup),
        poll: Some(poll),
        on_key: Some(on_key),
        ..AppSpec::new("runebooru", (1280.0, 800.0), Shell::new, view)
    }
}

/// One-line summary of the last presented frame's damage, for the
/// `LEAFBOORU_FRAME_LOG` frosted-glass discriminator: `rects:N` is a
/// partial (damage-armed) present, `whole:<reason>` a whole-frame draw
/// (the reason is the host planner's, e.g. `alpha`, `kept behind`, or a
/// `draw_armed` rejection such as `backdrop blur`), `none` before any
/// GPU window frame (headless, or a CPU-painted window, which never
/// records GPU present damage).
fn presented_summary(presented: &Option<rune::PresentedDamage>) -> String {
    match presented {
        None => "none".to_owned(),
        Some(rune::PresentedDamage::Rects(rects)) => format!("rects:{}", rects.len()),
        Some(rune::PresentedDamage::Whole(reason)) => format!("whole:{reason}"),
        Some(_) => "unknown".to_owned(),
    }
}

/// Logs each presented-damage summary once per change, so a scrolled
/// capsule under `LEAFBOORU_FRAME_LOG=1` prints transitions instead of
/// one line per frame.
#[derive(Default)]
struct PresentedLog {
    last: std::sync::Mutex<Option<String>>,
}

impl PresentedLog {
    fn note(&self, summary: &str) -> bool {
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        if last.as_deref() == Some(summary) {
            return false;
        }
        *last = Some(summary.to_owned());
        true
    }
}

pub fn app() -> App<Shell> {
    let hud = hud::install();
    let app = App::new(spec())
        // Compile the effect pipelines this shell actually draws
        // (backdrop-blur frost, isolated presence layers) in the
        // background after the first frames, so the first frame that
        // shows one never stalls on a synchronous driver compile. This
        // covers first use after launch only — it cannot (and must not
        // try to) keep clocks warm across idle; the post-idle spike is
        // DVFS/PowerHAL territory (upstream ADPF workload-reset hints
        // already fire at the pin) and needs the owner's Perfetto
        // capture, see AGENTS.md phone backlog.
        .prewarm_effects(rune::PrewarmEffects::BACKDROP_BLUR | rune::PrewarmEffects::ISOLATION)
        .app_id("dev.foxyz.leafbooru.rune")
        .titlebar(Titlebar::new(44.0).own_frame(true))
        // Desktop only: the transparent clear colour lets the rounded root
        // clip show the desktop through the corners. Android evaluates to
        // the opaque default, so its RuneView stays opaque.
        .transparent(!cfg!(target_os = "android"))
        .on_focus(on_focus)
        .on_visibility(on_visibility)
        .on_close(flush_settings)
        .on_quit(flush_settings);
    let handle = app.handle();
    let hook = hud.clone();
    let hook_handle = handle.clone();
    #[cfg(feature = "profile")]
    let profile_log = Arc::new(crate::profile::ProfileLog::from_env());
    #[cfg(feature = "profile")]
    let profile_encoded = Arc::clone(&profile_log);
    let presented_log = Arc::new(PresentedLog::default());
    let app = app
        .on_frame_encoded(move |frame| {
            #[cfg(feature = "profile")]
            profile_encoded.observe_encoded(frame);
            if !hook.enabled() {
                return;
            }
            let Some(stats) = hook.observe(frame) else {
                return;
            };
            hook_handle.update_if(move |shell, _| hud::commit(shell, stats));
        })
        .on_frame_drawn(move |rt| {
            if !frame_log() {
                return;
            }
            let summary = presented_summary(&rt.frame_damage().presented);
            if presented_log.note(&summary) {
                eprintln!("leafbooru: presented damage {summary}");
            }
        })
        .on_ready(move |_| {
            handle.update(|shell, tx| shell.on_ready(tx));
        });
    #[cfg(feature = "profile")]
    let app = app.on_frame_stage(move |event| profile_log.observe_stage(event));
    app
}

#[cfg(test)]
mod tests {
    use rune::PresentedDamage;

    use super::{PresentedLog, presented_summary};

    #[test]
    fn presented_summary_names_partial_whole_and_unrecorded() {
        assert_eq!(presented_summary(&None), "none");
        assert_eq!(
            presented_summary(&Some(PresentedDamage::Rects(vec![[0.0, 0.0, 1.0, 1.0]]))),
            "rects:1"
        );
        assert_eq!(
            presented_summary(&Some(PresentedDamage::Rects(vec![
                [0.0, 0.0, 1.0, 1.0],
                [2.0, 2.0, 3.0, 3.0],
            ]))),
            "rects:2"
        );
        assert_eq!(
            presented_summary(&Some(PresentedDamage::Whole("backdrop blur"))),
            "whole:backdrop blur"
        );
    }

    #[test]
    fn presented_log_notes_each_change_once() {
        let log = PresentedLog::default();
        assert!(log.note("whole:alpha"));
        assert!(!log.note("whole:alpha"));
        assert!(log.note("rects:1"));
        assert!(log.note("whole:alpha"));
    }
}
