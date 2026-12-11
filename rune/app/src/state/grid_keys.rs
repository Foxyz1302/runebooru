//! Keyboard/AT movement over the grid and the open request it raises.

use rune::{Key, KeyEvent, Tx};

use crate::grid::layout::{self, GridMode};

use super::{Page, Shell};

/// Space kept between the revealed active tile and the grid viewport edge.
const REVEAL_MARGIN: f32 = 16.0;

impl Shell {
    /// Open the tile at `index` from a pointer press. The page guard makes a
    /// second press of a double click (which still targets the grid tree until
    /// the next commit) a no-op instead of reopening the detail page.
    pub(crate) fn open_grid_index(&mut self, index: usize) {
        if self.page != Page::Grid || index >= self.post_count() {
            return;
        }
        self.grid.active.set(Some(index));
        self.open_detail(index);
    }

    /// Keys for the focusable grid container. Rune routes these from the grid
    /// (or any focused descendant) before focus navigation, so the whole 2-D
    /// grid is one Tab stop that keeps focus while its tiles remount.
    pub(crate) fn grid_key(&mut self, key: &KeyEvent, tx: &mut Tx) -> bool {
        // The grid stays mounted under the detail overlay; its keys must
        // not also fire there (detail has its own key handling).
        if self.page != Page::Grid {
            return false;
        }
        self.grid.keyboard_focus.set(true);
        // Ctrl/Cmd+C copies the selected post's link; Ctrl/Cmd+F and `/`
        // focus the search capsule. Rune skips this handler entirely
        // while a text field has focus, so a focused search field keeps
        // its native text editing; the settings guard keeps the modal's
        // keyboard ownership. Decisions live in `state::shortcuts`.
        match super::grid_shortcut(key, tx.text_focused(), self.settings.open) {
            Some(super::GridShortcut::Copy) => return self.copy_grid_link(tx),
            Some(super::GridShortcut::FocusSearch) => {
                tx.focus("query", true);
                return true;
            }
            None => {}
        }
        match &key.key {
            Key::Left => self.step_grid_active(-1, tx),
            Key::Right => self.step_grid_active(1, tx),
            Key::Up => self.move_grid_vertical(false, tx),
            Key::Down => self.move_grid_vertical(true, tx),
            Key::Home => self.set_grid_active(Some(0), tx),
            Key::End => {
                let len = self.grid.tiles.borrow().len();
                self.set_grid_active(len.checked_sub(1), tx)
            }
            Key::PageUp => self.page_grid_active(false, tx),
            Key::PageDown => self.page_grid_active(true, tx),
            Key::Enter => self.request_open_active(),
            Key::Text(text) if text.as_str() == " " => self.request_open_active(),
            // Grid-focused Escape pops the search stack (app `on_key` is
            // the fallback when the grid is not focused); settings keeps
            // its close-first precedence.
            Key::Escape if !self.settings.open => self.pop_search_frame(),
            _ => false,
        }
    }

    fn grid_active_target(&self) -> Option<(usize, usize)> {
        let tiles = self.grid.tiles.borrow();
        let len = tiles.len();
        if len == 0 {
            return None;
        }
        let index = match self.grid.active.get() {
            Some(index) => index.min(len - 1),
            None => {
                // Start from the first tile on screen, not the first post.
                let band = layout::band(
                    &tiles,
                    self.grid.offset.get(),
                    self.grid.viewport_height.get(),
                );
                band.first.min(len - 1)
            }
        };
        Some((len, index))
    }

    pub(crate) fn set_grid_active(&mut self, index: Option<usize>, tx: &mut Tx) -> bool {
        let len = self.grid.tiles.borrow().len();
        let Some(index) = index else {
            return len > 0;
        };
        if len == 0 {
            return false;
        }
        let index = index.min(len - 1);
        if self.grid.active.get() != Some(index) {
            self.grid.active.set(Some(index));
            self.bump_grid();
            self.reveal_grid_active(tx);
            tx.instant();
        }
        true
    }

    fn step_grid_active(&mut self, delta: i32, tx: &mut Tx) -> bool {
        let Some((len, base)) = self.grid_active_target() else {
            return false;
        };
        let next = if self.grid.active.get().is_none() {
            base
        } else {
            (base as i32 + delta).clamp(0, len as i32 - 1) as usize
        };
        self.set_grid_active(Some(next), tx)
    }

    fn move_grid_vertical(&mut self, down: bool, tx: &mut Tx) -> bool {
        let Some((len, base)) = self.grid_active_target() else {
            return false;
        };
        if self.grid.active.get().is_none() {
            return self.set_grid_active(Some(base), tx);
        }
        let next = {
            let tiles = self.grid.tiles.borrow();
            if self.grid.mode == GridMode::Waterfall {
                // Waterfall places tiles in shortest-column order; one row is
                // exactly one column count of placement steps in practice, and
                // clamping keeps a short last row from wrapping.
                let columns = layout::column_count(&tiles).max(1);
                if down {
                    let candidate = base + columns;
                    (candidate < len).then_some(candidate)
                } else {
                    base.checked_sub(columns)
                }
            } else {
                layout::vertical_neighbor(&tiles, base, down)
            }
        };
        match next {
            Some(next) => self.set_grid_active(Some(next), tx),
            None => true,
        }
    }

    fn page_grid_active(&mut self, down: bool, tx: &mut Tx) -> bool {
        let Some((_, base)) = self.grid_active_target() else {
            return false;
        };
        if self.grid.active.get().is_none() {
            return self.set_grid_active(Some(base), tx);
        }
        let viewport = self.grid.viewport_height.get();
        let next = {
            let tiles = self.grid.tiles.borrow();
            layout::page_neighbor(&tiles, base, viewport, down)
        };
        match next {
            Some(next) => self.set_grid_active(Some(next), tx),
            None => true,
        }
    }

    fn request_open_active(&mut self) -> bool {
        if self.page != Page::Grid {
            return false;
        }
        let Some((_, index)) = self.grid_active_target() else {
            return false;
        };
        if self.grid.active.get() != Some(index) {
            self.grid.active.set(Some(index));
            self.bump_grid();
        }
        self.grid.open_request.set(Some(index));
        true
    }

    /// Keep the active tile clear of the floating bar and the viewport edges,
    /// by an instant scroll. Tiles that are not mounted still have rects, so
    /// the offset lands before the band remounts them.
    fn reveal_grid_active(&self, tx: &mut Tx) {
        let Some(index) = self.grid.active.get() else {
            return;
        };
        let viewport = self.grid.viewport_height.get();
        if viewport <= 0.0 {
            return;
        }
        let offset = self.grid.offset.get();
        let top_margin = self.grid.spec.top_inset.max(8.0);
        let bottom_margin = REVEAL_MARGIN;
        let (top, bottom) = {
            let tiles = self.grid.tiles.borrow();
            let Some(tile) = tiles.get(index) else {
                return;
            };
            (tile.rect.y, tile.rect.bottom())
        };
        let mut target = offset;
        if top < offset + top_margin {
            target = top - top_margin;
        } else if bottom > offset + viewport - bottom_margin {
            target = bottom - viewport + bottom_margin;
        }
        let max_offset = (self.grid.content_height.get() - viewport).max(0.0);
        let target = target.clamp(0.0, max_offset);
        if (target - offset).abs() > 0.5 {
            tx.scroll_to_instant("grid-scroll", 0.0, target);
            self.grid.offset.set(target);
        }
    }
}
