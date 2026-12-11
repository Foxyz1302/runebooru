//! Search navigation stack: a tag tap pushes the current grid as a frame
//! and searches the tag as the new top frame; going back pops the frame
//! and restores it exactly (posts, paging cursor, scroll, active tile)
//! with no new search request. A typed submit instead replaces the top
//! frame's query in place, so back still returns to the frame below.

use leafbooru_core::state::SearchSnapshot;
use rune::TextEdit;

use crate::model::SourceChoice;

use super::{Page, Shell};

/// Cap on pushed frames below the live search; the oldest (bottom) frame
/// is evicted first. Identical queries push like any other.
pub(crate) const SEARCH_STACK_CAP: usize = 16;

/// One pushed search: the core paging snapshot plus the grid readouts
/// needed to put the exact grid back. Decoded thumbnails and detail
/// media stay in the shared caches; tiles rebuild from the posts.
pub(crate) struct SearchFrame {
    pub(crate) core: SearchSnapshot,
    pub(crate) choice: SourceChoice,
    pub(crate) scroll_offset: f32,
    pub(crate) active: Option<usize>,
    pub(crate) keyboard_focus: bool,
    pub(crate) guest_capped: bool,
}

impl Shell {
    /// Push the current search and start `query` as the new top frame.
    fn snapshot_frame(&self) -> Option<SearchFrame> {
        let model = self.model()?;
        // In detail the grid offset cell is stale; `open_detail` saved the
        // grid's offset when the page opened.
        let scroll_offset = if self.page == Page::Detail {
            self.grid.saved_grid_offset
        } else {
            self.grid.offset.get()
        };
        Some(SearchFrame {
            core: model.search_snapshot(),
            choice: model.choice(),
            scroll_offset,
            active: self.grid.active.get(),
            keyboard_focus: self.grid.keyboard_focus.get(),
            guest_capped: self.grid.guest_capped,
        })
    }

    /// Push a snapshot of the live search, then run `query` as a fresh
    /// top frame. From detail this closes the page first, so detail
    /// always belongs to the frame that opened it.
    pub(crate) fn push_search(&mut self, query: String) {
        if let Some(frame) = self.snapshot_frame() {
            if self.search_stack.len() >= SEARCH_STACK_CAP {
                self.search_stack.remove(0);
            }
            self.search_stack.push(frame);
        }
        if self.page != Page::Grid {
            self.close_detail();
        }
        self.start_search(query);
    }

    /// Pop the frame below the live search and restore it. Returns
    /// `false` when there is nothing below (or while detail is open:
    /// back there closes detail first). Restoring bumps the search
    /// generation once to invalidate in-flight work and cancels the
    /// search/more tasks; it issues no new search, so paging resumes
    /// from the frame's saved cursor.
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
            active,
            keyboard_focus,
            guest_capped,
            ..
        } = frame;
        let query = core.query.clone();
        self.tasks.search.cancel();
        self.tasks.more.cancel();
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
        self.grid.saved_grid_offset = scroll_offset;
        self.grid.restore_scroll_frames = 3;
        let max_offset =
            (self.grid.content_height.get() - self.grid.viewport_height.get()).max(0.0);
        self.grid.offset.set(scroll_offset.clamp(0.0, max_offset));
        self.rearm_near_end();
        self.set_status();
        true
    }
}
