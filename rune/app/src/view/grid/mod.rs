//! Grid page: the scroll viewport, its virtual items and the footer below them.

pub(crate) mod footer;
pub(crate) mod items;
pub(crate) mod tile;

use std::rc::Rc;

use rune::tok;
use rune::{Curve, Drag, Easing, El, ScrollPos, ScrollSpec, Transition, Tx, WheelEvent, col, el};

use crate::grid::layout;
use crate::state::Shell;

use footer::footer;
use items::key_for;

pub(crate) fn grid_view(shell: &Shell, theme: &tok::Theme) -> El {
    // The virtual builder reads the reduced-motion mirror (its `Rc` cells
    // are shared, `ui.reduced_motion` is not).
    shell
        .grid
        .highlight_reduced
        .set(shell.ui.reduced_motion.get());
    // The virtual builder wakes poll when it withholds a ready image for
    // its two-phase fade; keep its waker mirror fresh like the ring's.
    *shell.grid.thumb_wake.borrow_mut() = shell.ui.waker.clone();
    let (height, gutter, tile_width) = (
        shell.grid.content_height.get(),
        shell.grid.spec.gutter,
        shell.grid.spec.tile_width,
    );
    // The content element keys on the search-content epoch/direction:
    // a push landing, a typed replace landing, or a grid-landing pop
    // remounts it, playing the directional fade/slide (see
    // `state::search_stack`). The scroll container key stays stable, so
    // scroll state and the restore-scroll poll logic are untouched.
    let content_key = format!(
        "grid-content-{}-{}",
        shell.grid.content_epoch,
        shell.grid.content_dir.tag()
    );
    // A mount that is not a content change (the grid remounting after
    // detail closes) must not replay the enter transition: `close_detail`
    // arms a one-shot suppress, consumed here. Later builds carry the
    // directional transition again, so the content's exit side and the
    // next landing are unaffected.
    let suppress_enter = shell.grid.suppress_next_content_enter.take();
    let content_transition = if suppress_enter {
        Transition::none()
    } else {
        shell.grid.content_dir.transition()
    };
    let Some(items) = shell.grid_items() else {
        return el()
            .key(content_key)
            .transition(content_transition)
            .w_full()
            .h(1.0);
    };
    items.set_metrics(gutter, tile_width);
    items.refresh_band();
    let (active_key, columns, rows) = {
        let tiles = shell.grid.tiles.borrow();
        if tiles.is_empty() {
            (String::new(), None, None)
        } else {
            let active_key = shell
                .grid
                .active
                .get()
                .and_then(|index| tiles.get(index))
                .map(|tile| key_for(tile, true))
                .unwrap_or_default();
            let (columns, rows) = layout::counts(shell.grid.mode, &tiles);
            (active_key, Some(columns), Some(rows))
        }
    };
    let mut content = el()
        .key(content_key)
        .transition(content_transition)
        .transition_motion(
            Curve::tween(0.18, Easing::EASE_OUT),
            Curve::tween(0.15, Easing::EASE_IN),
        )
        .w_full()
        .h((height + 24.0).max(1.0))
        .virtual_items({
            let items: Rc<dyn rune::VirtualItems> = items.clone();
            items
        });
    if !suppress_enter {
        content = content.enter_in_instant();
    }
    let mut scroll_child = col().w_full().child(content);
    if let Some(footer) = footer(shell, theme) {
        scroll_child = scroll_child.child(footer);
    }
    let content_height = Rc::clone(&shell.grid.content_height);
    let latch = Rc::clone(&shell.grid.latch);
    let near_end_due = Rc::clone(&shell.grid.near_end_due);
    let band_dirty = Rc::clone(&shell.grid.band_dirty);
    let wake = shell.ui.waker.clone();
    let scroll_items = Rc::clone(&items);
    let scroll_drag = Rc::clone(&shell.grid.drag);
    let mut grid = col()
        .key("grid-scroll")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        // One focusable grid, NSTableView-style: Rune keeps focus on this
        // container while virtual tiles mount and unmount, and `on_key` runs
        // before focus navigation from the grid or any focused descendant.
        .role("grid")
        .label("Posts")
        .focusable(true)
        .active_descendant(active_key)
        .on_key(|s: &mut Shell, key: &rune::KeyEvent, tx: &mut Tx| s.grid_key(key, tx))
        .on_press(|s: &mut Shell, _tx: &mut Tx| {
            // Background tap: pointer modality (hides any keyboard ring).
            s.grid.keyboard_focus.set(false);
        })
        .on_layout(move |s: &mut Shell, rect: [f32; 4]| {
            let width = rect[2];
            let mut relayout = false;
            if (s.grid.viewport_width - width).abs() > 0.5 {
                s.grid.viewport_width = width;
                relayout = true;
            }
            // The root starts at the window top; the status-bar inset lives in the
            // tile layout so scrolled content draws under it. With the search
            // capsule anchored to the bottom, only the status inset remains.
            let top_inset = if s.bottom_ui() {
                layout::TOP_MARGIN + s.ui.safe_top.get()
            } else {
                layout::BAR_SPACE + layout::TOP_MARGIN + s.ui.safe_top.get()
            };
            if (s.grid.spec.top_inset - top_inset).abs() > 0.5 {
                s.grid.spec.top_inset = top_inset;
                relayout = true;
            }
            s.grid.viewport_height.set(rect[3]);
            if relayout {
                s.relayout();
                // Re-read the per-tile keys; tiles whose rects changed remount.
                s.bump_grid();
            }
            if let Some(items) = s.grid_items() {
                items.scrolled(s.grid.offset.get(), rect[3]);
            }
        })
        .on_scroll_offset(move |pos: ScrollPos| {
            // The callback has no `&mut Shell` and no `Tx`. It only updates the
            // shared cells; the waker runs poll for band/near-end work.
            let band_changed = scroll_items.scrolled(pos.offset[1], pos.viewport[1]);
            let mut near = latch.get();
            let near_trip = layout::near_end_trip(
                &mut near,
                content_height.get(),
                pos.offset[1],
                pos.viewport[1],
            );
            latch.set(near);
            if band_changed {
                band_dirty.set(true);
            }
            if near_trip {
                near_end_due.set(true);
            }
            if (band_changed || near_trip)
                && let Some(wake) = &wake
            {
                wake();
            }
        });
    if scroll_drag.enabled.get() {
        grid = grid
            .on_drag(move |_: &mut Shell, drag: &mut Drag, tx: &mut Tx| {
                scroll_drag.step_viewport(drag, tx);
            })
            .on_wheel(|s: &mut Shell, ev: WheelEvent, tx: &mut Tx| {
                if ev.touch || (ev.dx == 0.0 && ev.dy == 0.0) {
                    return false;
                }
                if !s.grid.drag.momentum_active() {
                    return false;
                }
                s.grid.drag.cancel_momentum();
                if !ev.notch || ev.dy == 0.0 {
                    return false;
                }
                let max_offset = (s.grid.content_height.get() - s.grid.viewport_height.get()).max(0.0);
                let target = (s.grid.offset.get() - ev.dy).clamp(0.0, max_offset);
                tx.scroll_to("grid-scroll", 0.0, target);
                true
            });
    }
    let mut grid = grid.child(scroll_child);
    if let Some(columns) = columns {
        grid = grid.column_count(columns);
    }
    if let Some(rows) = rows {
        grid = grid.row_count(rows);
    }
    grid
}

#[cfg(test)]
mod tests {
    use rune::{Key, KeyEvent, Mods};
    use serde_json::Value;

    use crate::grid::layout;
    use crate::state::{Page, Shell};
    use crate::tests::TestEnv;

    use super::items::key_for;

    fn find_a11y<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
        if value["key"] == key {
            return Some(value);
        }
        value["children"]
            .as_array()?
            .iter()
            .find_map(|child| find_a11y(child, key))
    }

    fn collect_named_buttons<'a>(value: &'a Value, out: &mut Vec<&'a Value>) {
        if value["role"] == "button"
            && value["name"]
                .as_str()
                .is_some_and(|name| name.starts_with("post "))
        {
            out.push(value);
        }
        if let Some(children) = value["children"].as_array() {
            for child in children {
                collect_named_buttons(child, out);
            }
        }
    }

    fn has_state(node: &Value, state: &str) -> bool {
        node["states"]
            .as_array()
            .is_some_and(|states| states.iter().any(|value| value == state))
    }

    fn has_action(node: &Value, action: &str) -> bool {
        node["actions"]
            .as_array()
            .is_some_and(|actions| actions.iter().any(|value| value == action))
    }

    fn grid_runtime(name: &str, count: usize) -> (TestEnv, rune::Runtime<Shell>) {
        let env = TestEnv::new(name);
        let mut shell = env.shell_with_posts(count);
        shell.grid.viewport_width = 1280.0;
        shell.relayout();
        let mut rt = rune::Runtime::new(
            shell,
            crate::view::view,
            (1280.0, 800.0),
            rune::Env::new(true, 1.0),
        );
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        (env, rt)
    }

    fn press(rt: &mut rune::Runtime<Shell>, key: Key) {
        rt.key(KeyEvent {
            key,
            mods: Mods::default(),
        });
        rt.frame(1.0 / 60.0);
    }

    fn focus_grid(rt: &mut rune::Runtime<Shell>) {
        rt.update(|_, tx| tx.focus("grid-scroll", false));
        rt.frame(1.0 / 60.0);
        assert_eq!(
            rt.presented_focus_key(),
            Some("grid-scroll"),
            "the grid container takes keyboard focus"
        );
    }

    #[test]
    fn buttons_and_tiles_are_keyboard_reachable() {
        let (_env, rt) = grid_runtime("grid-a11y", 20);
        let tree = rt.accessibility_json();
        let grid = find_a11y(&tree, "grid-scroll").expect("the grid container is in the a11y tree");
        assert_eq!(grid["role"], "grid");
        assert_eq!(grid["name"], "Posts");
        assert!(
            has_action(grid, "focus"),
            "the grid is one keyboard stop: {grid}"
        );

        let mut tiles = Vec::new();
        collect_named_buttons(&tree, &mut tiles);
        assert_eq!(tiles.len(), 20, "every mounted tile is a named button");
        for tile in &tiles {
            assert_eq!(tile["role"], "button");
            assert!(
                !has_action(tile, "focus"),
                "a tile is not a Tab stop: {tile}"
            );
        }

        let elements = rt.elements();
        let grid = elements
            .iter()
            .find(|element| element.key.as_deref() == Some("grid-scroll"))
            .expect("grid element");
        assert!(grid.focusable, "the grid container is focusable");
        let tile = elements
            .iter()
            .find(|element| {
                element
                    .label
                    .as_deref()
                    .is_some_and(|label| label.starts_with("post "))
            })
            .expect("tile element");
        assert!(!tile.focusable, "tiles are not Tab stops");
    }

    #[test]
    fn tile_grid_arrow_keys_move_active() {
        let (_env, mut rt) = grid_runtime("grid-arrows", 20);
        // A click in the gutter (no tile) focuses the grid without selecting.
        rt.pointer_down(4.0, 400.0);
        rt.pointer_up(4.0, 400.0);
        rt.frame(1.0 / 60.0);
        assert_eq!(
            rt.presented_focus_key(),
            Some("grid-scroll"),
            "a gap click focuses the grid"
        );
        assert_eq!(
            rt.state.grid.active.get(),
            None,
            "a gap click selects no tile"
        );

        press(&mut rt, Key::Right);
        assert_eq!(
            rt.state.grid.active.get(),
            Some(0),
            "the first arrow selects the first visible tile"
        );
        press(&mut rt, Key::Right);
        assert_eq!(rt.state.grid.active.get(), Some(1), "Right moves by one");

        let columns = {
            let tiles = rt.state.grid.tiles.borrow();
            layout::column_count(&tiles)
        };
        assert!(columns > 1, "the fixture lays out a multi-column grid");
        press(&mut rt, Key::Down);
        assert_eq!(
            rt.state.grid.active.get(),
            Some(1 + columns),
            "Down moves by the column count in waterfall"
        );

        let tree = rt.accessibility_json();
        let grid = find_a11y(&tree, "grid-scroll").expect("grid node");
        let active_key = grid["activeDescendant"]
            .as_str()
            .expect("the grid names the active tile");
        let active = find_a11y(&tree, active_key).expect("the active tile is presented");
        assert_eq!(active["role"], "button");
        assert!(
            active["name"]
                .as_str()
                .is_some_and(|name| name.starts_with("post ")),
            "the active tile keeps its name"
        );
        assert!(has_state(active, "selected"), "the active tile is selected");
        assert!(rt.presented(active_key).is_some());

        press(&mut rt, Key::End);
        for _ in 0..6 {
            rt.frame(1.0 / 60.0);
        }
        assert_eq!(
            rt.presented_focus_key(),
            Some("grid-scroll"),
            "the grid keeps focus while its tiles remount"
        );
        let last = rt.state.grid.tiles.borrow().len() - 1;
        assert_eq!(rt.state.grid.active.get(), Some(last));
        assert!(
            rt.state.grid.offset.get() > 0.0,
            "End scrolls the last tile into view"
        );
        let last_key = {
            let tiles = rt.state.grid.tiles.borrow();
            key_for(&tiles[last], true)
        };
        assert!(
            rt.presented(&last_key).is_some(),
            "the revealed last tile mounts"
        );
    }

    #[test]
    fn enter_opens_active_tile() {
        let (_env, mut rt) = grid_runtime("grid-enter", 20);
        rt.poll = Some(crate::app::poll);
        focus_grid(&mut rt);
        press(&mut rt, Key::Right);
        press(&mut rt, Key::Right);
        assert_eq!(rt.state.grid.active.get(), Some(1));

        press(&mut rt, Key::Enter);
        rt.frame(1.0 / 60.0);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.page, Page::Detail, "Enter opens the active post");
        assert_eq!(rt.state.detail.index, 1, "the active index opens");
    }

    fn fade_runtime(
        name: &str,
        fade: bool,
    ) -> (
        TestEnv,
        rune::Runtime<Shell>,
        leafbooru_core::models::PostId,
        std::path::PathBuf,
    ) {
        let env = TestEnv::new(name);
        let mut shell = env.shell_with_posts(20);
        if fade != shell.thumb_fade() {
            shell.toggle_thumb_fade();
        }
        shell.grid.viewport_width = 1280.0;
        shell.relayout();
        let post = shell.model().and_then(|m| m.post_at(0)).expect("post");
        let path = shell
            .model()
            .expect("model")
            .media_path(
                post.id,
                leafbooru_core::models::MediaVariant::Thumbnail,
                post.is_video(),
            )
            .expect("fixture thumbnail");
        let id = post.id;
        let mut rt = rune::Runtime::new(
            shell,
            crate::view::view,
            (1280.0, 800.0),
            rune::Env::new(true, 1.0),
        );
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        (env, rt, id, path)
    }

    fn make_ready(
        rt: &mut rune::Runtime<Shell>,
        id: leafbooru_core::models::PostId,
        path: std::path::PathBuf,
    ) {
        rt.update(|shell, tx| {
            shell.claim_thumb_fade(id);
            let mut tiles = shell.grid.tiles.borrow_mut();
            tiles[0].thumb_path = Some(path);
            tiles[0].state = crate::grid::tile::TileState::Ready;
            drop(tiles);
            shell.bump_grid();
            tx.animated();
        });
    }

    #[test]
    fn first_ready_thumbnail_fades_in_once() {
        let (_env, mut rt, id, path) = fade_runtime("tile-fade", true);
        let wrap_key = format!("thumb-fade-{id}");
        assert!(
            rt.find(&wrap_key).is_none(),
            "no image wrapper while loading"
        );

        make_ready(&mut rt, id, path);
        rt.frame(0.0);
        let entering = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(wrap_key.as_str()))
            .expect("the ready image mounts its fade wrapper");
        assert!(
            entering.opacity < 0.99,
            "the first ready appearance fades in, opacity {}",
            entering.opacity
        );

        for _ in 0..40 {
            rt.frame(1.0 / 60.0);
        }
        let settled = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(wrap_key.as_str()))
            .expect("the wrapper stays mounted");
        assert!(settled.opacity > 0.99, "the fade completes");

        // A remount (revision change, as after a relayout) lands whole:
        // the seen set is spent, so nothing fades a second time.
        rt.update(|shell, tx| {
            shell.grid.tiles.borrow_mut()[0].revision += 1;
            shell.bump_grid();
            tx.animated();
        });
        rt.frame(0.0);
        let remounted = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(wrap_key.as_str()))
            .expect("the wrapper remounts with the tile");
        assert!(
            remounted.opacity > 0.99,
            "a remount does not re-fade, opacity {}",
            remounted.opacity
        );
        assert!(!rt.state.claim_thumb_fade(id), "no second claim either");
    }

    #[test]
    fn thumb_fade_off_pops_without_wrapper_or_state() {
        let (_env, mut rt, id, path) = fade_runtime("tile-fade-off", false);
        make_ready(&mut rt, id, path);
        rt.frame(0.0);
        assert!(
            rt.find(&format!("thumb-fade-{id}")).is_none(),
            "fade off keeps the plain card image"
        );
        assert!(
            !rt.state.grid.seen_thumbs.borrow().contains(&id),
            "fade off records no seen state"
        );
        assert!(
            rt.state.grid.thumb_fade_pending.borrow().is_empty(),
            "fade off claims no pending fade"
        );
    }

    fn ready_before_mount_runtime(
        name: &str,
        fade: bool,
        failed: bool,
    ) -> (
        TestEnv,
        rune::Runtime<Shell>,
        leafbooru_core::models::PostId,
    ) {
        let env = TestEnv::new(name);
        let mut shell = env.shell_with_posts(20);
        if fade != shell.thumb_fade() {
            shell.toggle_thumb_fade();
        }
        shell.grid.viewport_width = 1280.0;
        shell.relayout();
        let post = shell.model().and_then(|m| m.post_at(0)).expect("post");
        let path = shell
            .model()
            .expect("model")
            .media_path(
                post.id,
                leafbooru_core::models::MediaVariant::Thumbnail,
                post.is_video(),
            )
            .expect("fixture thumbnail");
        let id = post.id;
        let mut tiles = shell.grid.tiles.borrow_mut();
        tiles[0].thumb_path = Some(path);
        tiles[0].state = if failed {
            crate::grid::tile::TileState::Failed
        } else {
            crate::grid::tile::TileState::Ready
        };
        drop(tiles);
        // Drain only claims on success; a failed tile never claims.
        if !failed {
            shell.claim_thumb_fade(id);
        }
        let mut rt = rune::Runtime::new(
            shell,
            crate::view::view,
            (1280.0, 800.0),
            rune::Env::new(true, 1.0),
        );
        rt.poll = Some(crate::app::poll);
        (env, rt, id)
    }

    fn wrapper_opacity(
        rt: &rune::Runtime<Shell>,
        id: leafbooru_core::models::PostId,
    ) -> Option<f32> {
        let wrap_key = format!("thumb-fade-{id}");
        rt.elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(wrap_key.as_str()))
            .map(|e| e.opacity)
    }

    #[test]
    fn ready_before_mount_fades_in_once_on_release() {
        // The stack-pop interleaving: the thumbnail is ready and its fade
        // claimed before the tile's first build (cached thumb drained
        // ahead of the mount). Probe at this pin: the wrapper landed at
        // opacity 1.0 (virtual `Mount::Initial` propagates through the
        // fresh subtree). The builder now withholds that first build —
        // the card mounts Loading — and poll releases it next tick, so
        // the wrapper mounts under a present card and fades.
        let (_env, mut rt, id) = ready_before_mount_runtime("tile-restore-fade", true, false);
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        match wrapper_opacity(&rt, id) {
            None => {}
            Some(opacity) => assert!(
                opacity < 0.99,
                "first presented wrapper is entering, not landed whole: {opacity}"
            ),
        }
        // The first presented wrapper must be mid-fade, never whole.
        let mut first_presented = None;
        for _ in 0..12 {
            rt.frame(1.0 / 60.0);
            if let Some(opacity) = wrapper_opacity(&rt, id) {
                first_presented = Some(opacity);
                break;
            }
        }
        let first_presented = first_presented.expect("the released wrapper mounts");
        assert!(
            first_presented < 0.99,
            "restore mount fades in, opacity {first_presented}"
        );
        for _ in 0..40 {
            rt.frame(1.0 / 60.0);
        }
        let settled = wrapper_opacity(&rt, id).expect("the wrapper stays mounted");
        assert!(settled > 0.99, "the restore fade completes");
        assert!(
            rt.state.grid.thumb_fade_pending.borrow().is_empty(),
            "the claim is spent"
        );
        assert!(
            rt.state.grid.thumb_withheld.borrow().is_empty(),
            "no withheld release remains"
        );

        // Scroll-back / remount within the same search never re-fades:
        // the seen set is spent, so a remount lands whole.
        rt.update(|shell, tx| {
            shell.grid.tiles.borrow_mut()[0].revision += 1;
            shell.bump_grid();
            tx.animated();
        });
        rt.frame(0.0);
        let remounted = wrapper_opacity(&rt, id).expect("the wrapper remounts");
        assert!(
            remounted > 0.99,
            "a same-search remount does not re-fade, opacity {remounted}"
        );
        assert!(!rt.state.claim_thumb_fade(id), "no second claim either");
    }

    #[test]
    fn ready_before_mount_with_fade_off_never_withholds() {
        let (_env, mut rt, id) = ready_before_mount_runtime("tile-restore-off", false, false);
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        assert!(
            wrapper_opacity(&rt, id).is_none(),
            "fade off keeps the plain card image from the first build"
        );
        assert!(
            rt.find(&format!("tile-{id}-3")).is_some(),
            "the card itself mounts"
        );
        assert!(
            rt.state.grid.thumb_withheld.borrow().is_empty(),
            "fade off withholds nothing"
        );
        assert!(
            !rt.state.grid.seen_thumbs.borrow().contains(&id),
            "fade off records no seen state"
        );
    }

    #[test]
    fn failed_tile_before_mount_never_fades_or_withholds() {
        let (_env, mut rt, id) = ready_before_mount_runtime("tile-restore-failed", true, true);
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        assert!(
            wrapper_opacity(&rt, id).is_none(),
            "a failed tile has no image wrapper"
        );
        assert!(
            rt.state.grid.thumb_withheld.borrow().is_empty(),
            "a failed tile is never withheld"
        );
        assert!(
            !rt.state.grid.thumb_fade_pending.borrow().contains(&id),
            "a failed tile claims no fade"
        );
    }

    #[test]
    fn double_click_does_not_open_twice() {
        let (_env, mut rt) = grid_runtime("grid-double", 20);
        let keys = rt.state.test_item_keys();
        assert!(keys.len() >= 2, "two mounted tiles: {keys:?}");
        let (first_x, first_y) = rt.find(&keys[0]).expect("first tile point");
        let (second_x, second_y) = rt.find(&keys[1]).expect("second tile point");

        // Two presses on the same tile are one input turn's double click; a
        // third on another tile proves a stale press cannot reopen. All three
        // are queued before the next commit, so all target the still-mounted
        // grid tree. The first opens; the rest must see Detail and no-op.
        rt.pointer_down(first_x, first_y);
        rt.pointer_up(first_x, first_y);
        rt.pointer_down(first_x, first_y);
        rt.pointer_up(first_x, first_y);
        rt.pointer_down(second_x, second_y);
        rt.pointer_up(second_x, second_y);
        rt.frame(1.0 / 60.0);
        rt.frame(1.0 / 60.0);

        assert_eq!(rt.state.page, Page::Detail);
        assert_eq!(
            rt.state.detail.index, 0,
            "only the first press may open; no second open or index jump"
        );
    }

    /// 1x1, 3-frame animated GIF (the detail-media fixture bytes).
    const BAND_GIF: &[u8] = &[
        0x47, 0x49, 0x46, 0x38, 0x39, 0x61, 0x01, 0x00, 0x01, 0x00, 0x91, 0x00, 0x00, 0xFF, 0x00,
        0x00, 0x00, 0xFF, 0x00, 0x00, 0x00, 0xFF, 0x00, 0x00, 0x00, 0x21, 0xFF, 0x0B, b'N', b'E',
        b'T', b'S', b'C', b'A', b'P', b'E', b'2', b'.', b'0', 0x03, 0x01, 0x00, 0x00, 0x00, 0x21,
        0xF9, 0x04, 0x00, 0x0A, 0x00, 0x00, 0x00, 0x2C, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x01,
        0x00, 0x00, 0x02, 0x02, 0x44, 0x01, 0x00, 0x21, 0xF9, 0x04, 0x00, 0x0A, 0x00, 0x00, 0x00,
        0x2C, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0x02, 0x02, 0x4C, 0x01, 0x00,
        0x21, 0xF9, 0x04, 0x00, 0x0A, 0x00, 0x00, 0x00, 0x2C, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00,
        0x01, 0x00, 0x00, 0x02, 0x02, 0x54, 0x01, 0x00, 0x3B,
    ];

    #[test]
    fn band_animation_pauses_on_fast_scroll_and_resumes_at_rest() {
        // Phone measurement (owner, 2026-12-11): real-content grid fling
        // costs 15-19 ms/frame at 120 Hz while the fixture grid (still
        // thumbs) costs ~8 ms; every animated band thumbnail advancing
        // uploads a new frame per tile per tick. The band now paints
        // through one shared transport that the velocity gate pauses on
        // fast scroll and resumes at rest.
        let env = TestEnv::new("band-anim-gate");
        let mut shell = env.shell_with_posts(20);
        shell.grid.viewport_width = 1280.0;
        shell.relayout();
        let post = shell
            .model()
            .and_then(|m| m.post_at(0))
            .expect("fixture post");
        let gif = {
            let cache = shell.grid.cache.clone().expect("image cache");
            let image = cache.load(BAND_GIF.to_vec());
            image.wait().expect("gif decodes");
            assert!(image.is_animated(), "the fixture gif keeps its motion");
            image
        };
        let thumb_path = shell
            .model()
            .expect("model")
            .media_path(
                post.id,
                leafbooru_core::models::MediaVariant::Thumbnail,
                post.is_video(),
            )
            .expect("fixture thumbnail");
        {
            let tile = shell.tile_index_of(post.id).expect("tile");
            let mut tiles = shell.grid.tiles.borrow_mut();
            tiles[tile].animated = true;
            tiles[tile].thumb_path = Some(thumb_path);
            tiles[tile].state = crate::grid::tile::TileState::Ready;
        }
        shell.grid.images.borrow_mut().insert(post.id, gif);
        shell.bump_grid();
        let mut rt = rune::Runtime::new(
            shell,
            crate::view::view,
            (1280.0, 800.0),
            rune::Env::new(true, 1.0),
        );
        rt.poll = Some(crate::app::poll);
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);

        assert!(
            !rt.state.grid.band_anim_paused.get(),
            "band animation plays at rest"
        );
        assert!(
            rt.state.grid.band_anim_control.is_playing(),
            "the shared transport is playing"
        );
        assert!(
            crate::view::detail::media::animated_image_visible(&rt.state),
            "the frame pump wakes for the animated band thumb"
        );

        let items = rt.state.grid_items().expect("grid items");
        // A slow deliberate scroll keeps animating.
        items.scrolled(0.5, 800.0);
        items.scrolled(1.0, 800.0);
        assert!(
            !rt.state.grid.band_anim_paused.get(),
            "a slow scroll does not pause the band"
        );
        assert!(rt.state.grid.band_anim_control.is_playing());

        // A fling-sized delta pauses the transport and stops the pump.
        for offset in [80.0, 240.0, 480.0] {
            items.scrolled(offset, 800.0);
        }
        assert!(
            rt.state.grid.band_anim_paused.get(),
            "fast scroll pauses band animation"
        );
        assert!(
            !rt.state.grid.band_anim_control.is_playing(),
            "the shared transport is paused mid-fling"
        );
        assert!(
            !crate::view::detail::media::animated_image_visible(&rt.state),
            "no vsync pump spins while the band is frozen"
        );

        // Once the scroll settles, poll resumes playback.
        for _ in 0..40 {
            rt.frame(0.05);
            if !rt.state.grid.band_anim_paused.get() {
                break;
            }
        }
        assert!(
            !rt.state.grid.band_anim_paused.get(),
            "band animation resumes after the scroll settles"
        );
        assert!(
            rt.state.grid.band_anim_control.is_playing(),
            "the shared transport is playing again"
        );

        // Back to the top: the animated tile re-enters the band and the
        // pump re-arms (the return scroll pauses again en route, then
        // the settle resumes at rest).
        for i in (0..12).rev() {
            items.scrolled(i as f32 * 40.0, 800.0);
        }
        for _ in 0..40 {
            rt.frame(0.05);
            if !rt.state.grid.band_anim_paused.get() {
                break;
            }
        }
        assert!(
            !rt.state.grid.band_anim_paused.get(),
            "band animation resumes at the top too"
        );
        assert!(
            crate::view::detail::media::animated_image_visible(&rt.state),
            "the frame pump wakes for the band again"
        );
    }

    /// Manual profile harness (not part of the suite): animated-band scroll
    /// CPU stages with the velocity gate playing (slow scroll) vs paused
    /// (fast scroll). Run with `cargo test --release --features profile
    /// profile_band -- --ignored --nocapture`. CPU stages only (`Runtime`
    /// has no GPU upload — the cost the gate actually removes is the
    /// per-frame upload on the GPU path, which headless fixtures cannot
    /// stage because fixture posts are stills).
    #[cfg(feature = "profile")]
    #[test]
    #[ignore = "manual profile harness"]
    fn profile_band_scroll_stages() {
        fn pct(mut vals: Vec<f64>, p: f64) -> f64 {
            vals.sort_by(|a, b| a.partial_cmp(b).unwrap());
            vals[((vals.len() - 1) as f64 * p) as usize]
        }
        fn report(label: &str, totals: &[f64], phases: &[[f64; 6]]) {
            let names = ["view", "commit", "layout", "text", "paint", "apply"];
            eprintln!(
                "profile-band {label}: total p50 {:.3} p95 {:.3} mean {:.3} ms (n={})",
                pct(totals.to_vec(), 0.5),
                pct(totals.to_vec(), 0.95),
                totals.iter().sum::<f64>() / totals.len() as f64,
                totals.len(),
            );
            for (i, name) in names.iter().enumerate() {
                let vals: Vec<f64> = phases.iter().map(|p| p[i]).collect();
                eprintln!(
                    "profile-band {label} {name}: p50 {:.3} p95 {:.3} mean {:.3} ms",
                    pct(vals.clone(), 0.5),
                    pct(vals.clone(), 0.95),
                    vals.iter().sum::<f64>() / vals.len() as f64,
                );
            }
        }

        let env = TestEnv::new("profile-band");
        let mut shell = env.shell_with_posts(20);
        shell.grid.viewport_width = 1280.0;
        shell.relayout();
        let gif = {
            let cache = shell.grid.cache.clone().expect("image cache");
            let image = cache.load(BAND_GIF.to_vec());
            image.wait().expect("gif decodes");
            image
        };
        let ids: Vec<_> = {
            let tiles = shell.grid.tiles.borrow();
            tiles.iter().take(12).map(|t| t.id).collect()
        };
        for id in &ids {
            let post = shell
                .model()
                .and_then(|m| m.posts_snapshot().into_iter().find(|p| p.id == *id))
                .expect("tile post");
            let thumb_path = shell
                .model()
                .expect("model")
                .media_path(
                    post.id,
                    leafbooru_core::models::MediaVariant::Thumbnail,
                    post.is_video(),
                )
                .expect("fixture thumbnail");
            let tile = shell.tile_index_of(post.id).expect("tile");
            let mut tiles = shell.grid.tiles.borrow_mut();
            tiles[tile].animated = true;
            tiles[tile].thumb_path = Some(thumb_path);
            tiles[tile].state = crate::grid::tile::TileState::Ready;
        }
        shell
            .grid
            .images
            .borrow_mut()
            .extend(ids.iter().map(|id| (*id, gif.clone())));
        shell.bump_grid();
        let mut rt = rune::Runtime::new(
            shell,
            crate::view::view,
            (1280.0, 800.0),
            rune::Env::new(true, 1.0),
        );
        rt.poll = Some(crate::app::poll);
        for _ in 0..12 {
            rt.frame(1.0 / 60.0);
            let _ = rune::take_frame_phases();
        }
        let items = rt.state.grid_items().expect("grid items");

        // Playing: slow deliberate scroll steps (below the gate threshold).
        let mut totals = Vec::new();
        let mut phases = Vec::new();
        for i in 0..16 {
            items.scrolled(i as f32 * 1.0, 800.0);
            let started = std::time::Instant::now();
            rt.frame(1.0 / 60.0);
            totals.push(started.elapsed().as_secs_f64() * 1000.0);
            let t = rune::take_frame_phases();
            phases.push([t[0], t[1], t[2], t[3], t[4], t[5]]);
        }
        assert!(
            !rt.state.grid.band_anim_paused.get(),
            "slow scroll keeps the band playing"
        );
        report("playing-slow-scroll", &totals, &phases);

        // Paused: fling-sized steps trip the velocity gate.
        let mut totals = Vec::new();
        let mut phases = Vec::new();
        for i in 0..16 {
            items.scrolled(16.0 + i as f32 * 160.0, 800.0);
            let started = std::time::Instant::now();
            rt.frame(1.0 / 60.0);
            totals.push(started.elapsed().as_secs_f64() * 1000.0);
            let t = rune::take_frame_phases();
            phases.push([t[0], t[1], t[2], t[3], t[4], t[5]]);
        }
        assert!(
            rt.state.grid.band_anim_paused.get(),
            "fast scroll paused the band"
        );
        report("paused-fast-scroll", &totals, &phases);
    }

    #[test]
    fn animate_thumbs_off_decodes_first_frame_only_and_stops_the_pump() {
        // Bisect toggle (owner A/B on device): with `animate_thumbs` off
        // an animated-classified band tile decodes through the still tier
        // (first frame only, like the pre-animated-band grid) and the
        // poll frame pump stays off; toggling back on re-decodes
        // motion-capable. Exercised through a real gif file on disk so
        // the builder's tier decision is what is under test, not a
        // pre-inserted handle.
        let env = TestEnv::new("animate-thumbs-off");
        let mut shell = env.shell_with_posts(20);
        shell.grid.viewport_width = 1280.0;
        shell.relayout();
        assert!(shell.animate_thumbs(), "animate defaults on");
        assert!(shell.grid.animate_thumbs.get());

        let gif_path = std::env::temp_dir().join(format!(
            "leafbooru-band-anim-off-{}.gif",
            std::process::id()
        ));
        std::fs::write(&gif_path, BAND_GIF).expect("write gif fixture");
        let id = shell.grid.tiles.borrow()[0].id;
        {
            let mut tiles = shell.grid.tiles.borrow_mut();
            tiles[0].animated = true;
            tiles[0].thumb_path = Some(gif_path.clone());
            tiles[0].state = crate::grid::tile::TileState::Ready;
        }
        shell.bump_grid();
        let mut rt = rune::Runtime::new(
            shell,
            crate::view::view,
            (1280.0, 800.0),
            rune::Env::new(true, 1.0),
        );
        rt.poll = Some(crate::app::poll);
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        let on_image = rt
            .state
            .grid
            .images
            .borrow()
            .get(&id)
            .cloned()
            .expect("the band tile decoded its thumbnail");
        assert!(on_image.is_animated(), "on: the gif decodes animated");
        assert!(
            crate::view::detail::media::animated_image_visible(&rt.state),
            "on: the frame pump wakes for the band"
        );

        rt.update(|shell, _| shell.toggle_animate_thumbs());
        assert!(
            !rt.state.animate_thumbs(),
            "the setting flipped off"
        );
        assert!(
            !rt.state.grid.animate_thumbs.get(),
            "the runtime cell flipped"
        );
        assert!(
            rt.state
                .model()
                .expect("model")
                .settings
                .lock()
                .unwrap()
                .animate_thumbs
                == false,
            "the stored setting flipped off"
        );
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        let off_image = rt
            .state
            .grid
            .images
            .borrow()
            .get(&id)
            .cloned()
            .expect("the tile still decodes a thumbnail with animate off");
        assert!(
            !off_image.is_animated(),
            "off: the same gif decodes first-frame only (still tier)"
        );
        assert!(
            !crate::view::detail::media::animated_image_visible(&rt.state),
            "off: no vsync pump for a still band"
        );

        rt.update(|shell, _| shell.toggle_animate_thumbs());
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        let back_on = rt
            .state
            .grid
            .images
            .borrow()
            .get(&id)
            .cloned()
            .expect("the tile decodes again toggled back on");
        assert!(back_on.is_animated(), "back on: motion-capable again");
        let _ = std::fs::remove_file(&gif_path);
    }
}
