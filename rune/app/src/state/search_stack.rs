//! Search navigation stack: a tag tap pushes the current grid as a frame
//! and searches the tag as the new top frame; going back pops the frame
//! and restores it exactly (posts, paging cursor, scroll, active tile)
//! with no new search request. A typed submit instead replaces the top
//! frame's query in place, so back still returns to the frame below.
//!
//! A frame pushed from detail also carries the detail it was pushed from
//! (`return_to`): popping back to that frame reopens the same post with
//! the sheet flag as captured (zoom is reset, as on any fresh open). A
//! typed submit in the frame above clears the frame below's `return_to`
//! — the user took over with a search of their own, so back from there
//! lands on that grid alone. Deeper frames keep their own `return_to`.
//!
//! Search-content animation: pushes, typed replaces and grid-landing
//! pops bump `grid.content_epoch` with a direction, and the grid content
//! element is keyed by that epoch, so the incoming posts fade/slide in
//! (180 ms) over the outgoing ones in both directions. Push/replace
//! bump when the new page lands in poll (the request itself first closes
//! detail / clears the old tiles, so there is nothing to animate yet);
//! other searches (initial, source switch, auth, retry, paging) never
//! bump. A pop that reopens its origin detail skips the bump: the
//! grid↔detail page transition is the animation there. Detail
//! open/close is not a content change either: closing detail remounts
//! the grid subtree, and that mount is suppressed transitionless
//! (`suppress_next_content_enter`, armed in `close_detail`) so it
//! cannot replay the enter slide — the page crossfade plays instead.

use leafbooru_core::models::PostId;
use leafbooru_core::state::SearchSnapshot;
use rune::{TextEdit, Transition};

use crate::grid::layout::{self, ScrollAnchor};
use crate::model::SourceChoice;

use super::{Page, Shell};

/// Cap on pushed frames below the live search; the oldest (bottom) frame
/// is evicted first. Identical queries push like any other.
pub(crate) const SEARCH_STACK_CAP: usize = 16;

/// The detail a frame was pushed from: post position and sheet flag at
/// push time. Zoom/pager offset are not restored (a fresh open resets
/// zoom); the post is resolved by id at pop, with the index as the
/// positional cross-check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DetailOrigin {
    pub(crate) index: usize,
    pub(crate) id: PostId,
    pub(crate) sheet: bool,
}

/// Direction of the last search-content change, for the grid-content
/// transition: `Forward` (push / typed replace) enters from the trailing
/// side and exits leading; `Backward` (pop) is the mirror.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ContentAnim {
    Forward,
    Backward,
}

impl ContentAnim {
    pub(crate) fn tag(self) -> &'static str {
        match self {
            ContentAnim::Forward => "fwd",
            ContentAnim::Backward => "back",
        }
    }

    /// Small horizontal travel (20 pt) with a fade, asymmetric so the
    /// incoming content arrives from the navigation side and the
    /// outgoing leaves the opposite one. Motion curves are set by the
    /// view (`transition_motion`); reduced motion collapses the travel
    /// to a plain fade inside Rune.
    pub(crate) fn transition(self) -> Transition {
        let (insertion_x, removal_x) = match self {
            ContentAnim::Forward => (20.0, -20.0),
            ContentAnim::Backward => (-20.0, 20.0),
        };
        Transition::asymmetric(
            Transition::offset(insertion_x, 0.0).combined(Transition::opacity()),
            Transition::offset(removal_x, 0.0).combined(Transition::opacity()),
        )
    }
}

/// One pushed search: the core paging snapshot plus the grid readouts
/// needed to put the exact grid back. Decoded thumbnails and detail
/// media stay in the shared caches; tiles rebuild from the posts.
pub(crate) struct SearchFrame {
    pub(crate) core: SearchSnapshot,
    pub(crate) choice: SourceChoice,
    pub(crate) scroll_offset: f32,
    /// Post-based anchor for the same position; takes precedence over
    /// `scroll_offset` at pop when its post is in the restored list,
    /// so a rotation between push and pop restores the same post
    /// instead of the same pixels. The frame is app-side (core's
    /// `SearchSnapshot` knows nothing about scroll geometry), and the
    /// pixel offset stays as the fallback for an anchorless capture
    /// or a post that left the list.
    pub(crate) scroll_anchor: Option<ScrollAnchor>,
    pub(crate) active: Option<usize>,
    pub(crate) keyboard_focus: bool,
    pub(crate) guest_capped: bool,
    /// Detail to reopen when a pop restores this frame; captured only
    /// when the push came from detail (a tag tap).
    pub(crate) return_to: Option<DetailOrigin>,
}

impl Shell {
    /// Push the current search and start `query` as the new top frame.
    fn snapshot_frame(&self) -> Option<SearchFrame> {
        let model = self.model()?;
        // In detail the grid offset cell is stale and `saved_grid_offset`
        // follows the pager; a frame must capture the pre-open grid state
        // (snapshot runs before the push's own close, which never follows).
        let scroll_offset = if self.page == Page::Detail {
            self.grid.open_grid_offset
        } else {
            self.grid.offset.get()
        };
        // Same source offset, current rects: in detail the tile rects
        // are still the grid's last layout, the pair `saved_grid_offset`
        // was captured against.
        let scroll_anchor = {
            let tiles = self.grid.tiles.borrow();
            layout::scroll_anchor(&tiles, scroll_offset)
        };
        let return_to = (self.page == Page::Detail)
            .then(|| {
                let index = self.detail.index;
                model.post_at(index).map(|post| DetailOrigin {
                    index,
                    id: post.id,
                    sheet: self.detail.sheet,
                })
            })
            .flatten();
        Some(SearchFrame {
            core: model.search_snapshot(),
            choice: model.choice(),
            scroll_offset,
            scroll_anchor,
            active: self.grid.active.get(),
            keyboard_focus: self.grid.keyboard_focus.get(),
            guest_capped: self.grid.guest_capped,
            return_to,
        })
    }

    /// Record a search-content change: the grid content element keys on
    /// (epoch, direction), so this remounts it under its presence
    /// transition.
    pub(crate) fn bump_content_anim(&mut self, dir: ContentAnim) {
        self.grid.content_epoch = self.grid.content_epoch.wrapping_add(1);
        self.grid.content_dir = dir;
        // A real content landing supersedes any pending detail-close
        // suppress (a push from detail closes it first): the landing
        // mount must play its directional enter.
        self.grid.suppress_next_content_enter.set(false);
    }

    /// Push a snapshot of the live search, then run `query` as a fresh
    /// top frame. From detail this closes the page first, so detail
    /// always belongs to the frame that opened it. The content
    /// animation is armed here and bumped by poll when the pushed page
    /// lands.
    pub(crate) fn push_search(&mut self, query: String) {
        if let Some(frame) = self.snapshot_frame() {
            if self.search_stack.len() >= SEARCH_STACK_CAP {
                self.search_stack.remove(0);
            }
            self.search_stack.push(frame);
        }
        if self.page != Page::Grid {
            // The snapshot above already captured the pre-open grid; this
            // close must not follow the pager into it or ring the old post.
            self.close_detail_no_follow();
        }
        self.start_search(query);
        self.grid.pending_content_anim = Some(ContentAnim::Forward);
    }

    /// Resolve an origin post inside the just-restored posts: by id via
    /// the tile index, falling back to the captured index when it still
    /// names the same post.
    fn origin_index(&self, origin: DetailOrigin) -> Option<usize> {
        if let Some(index) = self.tile_index_of(origin.id) {
            return Some(index);
        }
        let index = origin.index;
        (index < self.post_count()
            && self
                .model()
                .and_then(|model| model.post_at(index))
                .is_some_and(|post| post.id == origin.id))
        .then_some(index)
    }

    /// Pop the frame below the live search and restore it. Returns
    /// `false` when there is nothing below (or while detail is open:
    /// back there closes detail first). Restoring bumps the search
    /// generation once to invalidate in-flight work and cancels the
    /// search/more tasks; it issues no new search, so paging resumes
    /// from the frame's saved cursor.
    ///
    /// When the popped frame carries a `return_to`, the origin detail is
    /// reopened through `open_detail` (media/ambient/preload behave as
    /// on a normal open; zoom resets) with the sheet flag as captured.
    /// The `return_to` is consumed with the frame, so the next back
    /// press follows the usual detail precedence (sheet, then close)
    /// and can never loop into the same origin again.
    pub(crate) fn pop_search_frame(&mut self) -> bool {
        if self.page != Page::Grid {
            return false;
        }
        let Some(model) = self.model().cloned() else {
            return false;
        };
        // Frames belong to the source they were captured on. A source
        // switch clears the stack, so this only discards frames a
        // switch somehow missed.
        while self
            .search_stack
            .last()
            .is_some_and(|frame| frame.choice != model.choice())
        {
            self.search_stack.pop();
        }
        let Some(frame) = self.search_stack.pop() else {
            return false;
        };
        let SearchFrame {
            core,
            scroll_offset,
            scroll_anchor,
            active,
            keyboard_focus,
            guest_capped,
            return_to,
            ..
        } = frame;
        let query = core.query.clone();
        self.tasks.search.cancel();
        self.tasks.more.cancel();
        // An in-flight pushed/replaced search this pop supersedes must
        // not bump the content animation when its answer is discarded.
        self.grid.pending_content_anim = None;
        let generation = model.restore_search(core);
        model.remember_query(&query);
        self.grid.searching = false;
        self.reset_visible_grid(generation);
        self.adopt_posts();
        self.relayout();
        self.grid.last_query = query.clone();
        self.query = TextEdit::new(&query);
        self.grid.guest_capped = guest_capped;
        let len = self.grid.tiles.borrow().len();
        self.grid.active.set(active.filter(|index| *index < len));
        self.grid.keyboard_focus.set(keyboard_focus);
        // Anchor-first: the frame was captured at the width the grid
        // had at push; resolving its post against the restored
        // layout lands on the same post after a rotation, where the
        // raw pixel offset would land mid-list elsewhere. The pixel
        // offset is the fallback when the anchor is missing or its
        // post is not in the restored list. The poll restore
        // re-resolves the same anchor, so a further resize between
        // the pop and those frames cannot drift it either.
        let resolved = scroll_anchor
            .and_then(|anchor| self.anchor_offset(&anchor))
            .unwrap_or(scroll_offset);
        self.grid.open_grid_offset = scroll_offset;
        let max_offset =
            (self.grid.content_height.get() - self.grid.viewport_height.get()).max(0.0);
        let target = resolved.clamp(0.0, max_offset);
        self.grid.saved_grid_offset = target;
        self.grid.saved_grid_anchor = scroll_anchor;
        self.grid.restore_scroll_frames = 3;
        self.grid.offset.set(target);
        self.rearm_near_end();
        self.set_status();
        let reopen = return_to
            .and_then(|origin| self.origin_index(origin).map(|index| (index, origin.sheet)));
        match reopen {
            Some((index, sheet)) => {
                self.open_detail(index);
                self.detail.sheet = sheet;
            }
            None => self.bump_content_anim(ContentAnim::Backward),
        }
        true
    }
}
