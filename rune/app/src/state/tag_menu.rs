//! Tag-chip menu: the small action card a long-press (touch) or
//! secondary-press (desktop right-click) on a sheet tag chip opens.
//!
//! Deliberately a parallel small menu next to the copy menu
//! (`state::shortcuts` + `view::detail::copy_menu`) rather than shared
//! infrastructure: the copy menu's rows are post-bound with
//! availability/enabled states and hints, while these three rows are
//! unconditional actions on one tag string. Sharing would couple the
//! copy menu's enabled-row stepping to query state for no gain; the
//! keyboard contract mirrors it instead (arrows wrap, Enter/Space and
//! digits 1–3 activate, Esc closes first — also the Android back route).
//!
//! Query semantics follow the Flutter sheet (`post_sheet.dart`):
//! "Add to search" appends the tag to the current query, "Exclude from
//! search" appends `-tag`, "Copy tag" copies the bare name. The Rune
//! search stack differs from Flutter's push: add/exclude mutate the
//! live query in place and re-search the top frame (the typed-submit
//! replace in `Shell::submit`), so back still pops to the frame below.

use rune::{Key, KeyEvent, TextEdit, Tx};

use super::shortcuts::plain_char;
use super::{Page, Shell, TagMenuState};

/// One tag-menu row's action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TagMenuAction {
    /// Append the tag to the current query and re-search in place.
    Add,
    /// Append `-tag` to the current query and re-search in place.
    Exclude,
    /// Copy the bare tag name to the clipboard.
    Copy,
}

/// One rendered tag-menu row. Every row is always enabled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TagMenuItem {
    pub action: TagMenuAction,
    pub label: &'static str,
}

/// `current` with `tag` appended for an add-to-search: trimmed, one
/// space between. An empty tag leaves the trimmed query unchanged.
pub(crate) fn query_with_tag_added(current: &str, tag: &str) -> String {
    let current = current.trim();
    let tag = tag.trim();
    if tag.is_empty() {
        return current.to_owned();
    }
    if current.is_empty() {
        return tag.to_owned();
    }
    format!("{current} {tag}")
}

/// `current` with `-tag` appended for an exclude-from-search. An empty
/// tag leaves the trimmed query unchanged.
pub(crate) fn query_with_tag_excluded(current: &str, tag: &str) -> String {
    let current = current.trim();
    let tag = tag.trim();
    if tag.is_empty() {
        return current.to_owned();
    }
    if current.is_empty() {
        return format!("-{tag}");
    }
    format!("{current} -{tag}")
}

/// The rows for `tag` against the live query `current`. Mirrors the
/// Flutter sheet: "Add tag" only appears against a non-empty query (with
/// nothing to append to it is the tag tap again); exclude and copy are
/// always offered. An empty tag name offers nothing.
pub(crate) fn tag_menu_items(current: &str, tag: &str) -> Vec<TagMenuItem> {
    if tag.trim().is_empty() {
        return Vec::new();
    }
    let mut items = Vec::new();
    if !current.trim().is_empty() {
        items.push(TagMenuItem {
            action: TagMenuAction::Add,
            label: "Add tag",
        });
    }
    items.push(TagMenuItem {
        action: TagMenuAction::Exclude,
        label: "Exclude tag",
    });
    items.push(TagMenuItem {
        action: TagMenuAction::Copy,
        label: "Copy tag",
    });
    items
}

impl Shell {
    /// The live top-frame query tag actions append to: the last started
    /// search, not the capsule's draft text (the draft may be mid-typing
    /// and is not what the grid shows; Flutter passes the active search
    /// query the same way).
    pub(crate) fn current_tag_base_query(&self) -> String {
        self.grid.last_query.trim().to_owned()
    }

    /// Open the tag menu on `tag`, selected on its first row. Only detail
    /// with the sheet up owns tag chips, and an empty name has no actions.
    pub(crate) fn open_tag_menu(&mut self, tag: String) -> bool {
        if self.page != Page::Detail || !self.detail.sheet || tag.trim().is_empty() {
            return false;
        }
        self.detail.tag_menu = Some(TagMenuState { tag, selected: 0 });
        true
    }

    /// Close the tag menu silently (Esc, scrim tap/click, selection,
    /// sheet close, page change).
    pub(crate) fn close_tag_menu(&mut self) {
        self.detail.tag_menu = None;
    }

    /// The open menu's rows against the live query, or `None` when no
    /// menu is open (or the tag went empty under it).
    pub(crate) fn current_tag_items(&self) -> Option<Vec<TagMenuItem>> {
        let menu = self.detail.tag_menu.as_ref()?;
        let items = tag_menu_items(&self.current_tag_base_query(), &menu.tag);
        (!items.is_empty()).then_some(items)
    }

    /// Run one menu row. Add/exclude close the menu and replace the top
    /// search frame in place (via `submit`, which also clears the frame
    /// below's origin return); copy closes and copies the bare tag
    /// through leaf-pasteboard, toasting the settled outcome.
    pub(crate) fn apply_tag_menu_action(&mut self, action: TagMenuAction, tx: &mut Tx) -> bool {
        let Some(menu) = self.detail.tag_menu.take() else {
            return false;
        };
        match action {
            TagMenuAction::Add | TagMenuAction::Exclude => {
                let base = self.current_tag_base_query();
                let query = match action {
                    TagMenuAction::Add => query_with_tag_added(&base, &menu.tag),
                    _ => query_with_tag_excluded(&base, &menu.tag),
                };
                self.query = TextEdit::new(&query);
                // Typed-submit replace: same stack semantics as a search
                // typed into the capsule (no push, frame below keeps its
                // posts, its origin return is cleared — see `submit`).
                // `start_search` closes detail, which clears sheet/menu.
                self.submit();
                true
            }
            TagMenuAction::Copy => {
                if menu.tag.trim().is_empty() {
                    self.show_text_toast("Nothing to copy", tx.clock());
                    return true;
                }
                self.pasteboard.copy_text(
                    tx,
                    menu.tag,
                    Box::new(move |s: &mut Shell, res, tx| {
                        s.show_text_toast(
                            if res.is_ok() {
                                "Tag copied"
                            } else {
                                "Copy failed"
                            },
                            tx.clock(),
                        );
                    }),
                );
                true
            }
        }
    }

    /// The tag menu owns the keyboard while open (called from `on_key`
    /// after the copy menu and before every other detail key): arrows
    /// move wrapping, Enter/Space/digits 1–3 activate, Escape closes —
    /// and closes before the zoom/sheet/detail stack, which is also the
    /// Android back route. Every other key is inert. Always consumed
    /// while the menu is open.
    pub(crate) fn handle_tag_menu_key(&mut self, key: &KeyEvent, tx: &mut Tx) -> bool {
        let Some(items) = self.current_tag_items() else {
            self.close_tag_menu();
            return true;
        };
        let selected = self
            .detail
            .tag_menu
            .as_ref()
            .map(|menu| menu.selected.min(items.len().saturating_sub(1)))
            .unwrap_or(0);
        match &key.key {
            Key::Escape => {
                self.close_tag_menu();
            }
            Key::Up => {
                if let Some(menu) = &mut self.detail.tag_menu {
                    menu.selected = (selected + items.len() - 1) % items.len();
                }
            }
            Key::Down => {
                if let Some(menu) = &mut self.detail.tag_menu {
                    menu.selected = (selected + 1) % items.len();
                }
            }
            Key::Enter => {
                let _ = self.apply_tag_menu_action(items[selected].action, tx);
            }
            _ if plain_char(key) == Some(' ') => {
                let _ = self.apply_tag_menu_action(items[selected].action, tx);
            }
            _ => {
                if let Some(digit) = plain_char(key).and_then(|ch| ch.to_digit(10)) {
                    let index = digit.saturating_sub(1) as usize;
                    if let Some(item) = items.get(index) {
                        let action = item.action;
                        let _ = self.apply_tag_menu_action(action, tx);
                    }
                }
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use rune::{Env, Key, KeyEvent, Mods, Runtime};

    use super::*;
    use crate::state::Page;
    use crate::tests::TestEnv;
    use crate::view::view;

    fn frame(rt: &mut Runtime<Shell>, count: usize) {
        for _ in 0..count {
            rt.frame(1.0 / 60.0);
        }
    }

    fn key(k: Key) -> KeyEvent {
        KeyEvent {
            key: k,
            mods: Mods::default(),
        }
    }

    fn runtime(shell: Shell) -> Runtime<Shell> {
        let mut rt = Runtime::new(shell, view, (1280.0, 800.0), Env::new(true, 1.0));
        rt.poll = Some(crate::app::poll);
        rt.on_key = Some(crate::app::on_key);
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        rt
    }

    fn sheet_shell(name: &str, last_query: &str) -> (TestEnv, Shell) {
        let env = TestEnv::new(name);
        let mut shell = env.shell_with_posts(20);
        shell.open_detail(0);
        shell.detail.sheet = true;
        shell.grid.last_query = last_query.to_owned();
        shell.query = TextEdit::new(last_query);
        (env, shell)
    }

    #[test]
    fn query_append_shapes() {
        assert_eq!(query_with_tag_added("foo bar", "baz"), "foo bar baz");
        assert_eq!(query_with_tag_added("", "baz"), "baz");
        assert_eq!(query_with_tag_added("  foo  ", "baz"), "foo baz");
        assert_eq!(query_with_tag_added("foo", ""), "foo");
        assert_eq!(query_with_tag_added("", ""), "");
        assert_eq!(query_with_tag_excluded("foo bar", "baz"), "foo bar -baz");
        assert_eq!(query_with_tag_excluded("", "baz"), "-baz");
        assert_eq!(query_with_tag_excluded("  foo ", "baz"), "foo -baz");
        assert_eq!(query_with_tag_excluded("foo", ""), "foo");
    }

    #[test]
    fn menu_items_hide_add_without_a_query_and_empty_tags_offer_nothing() {
        let items = tag_menu_items("foo", "bar");
        let actions: Vec<TagMenuAction> = items.iter().map(|item| item.action).collect();
        assert_eq!(
            actions,
            [
                TagMenuAction::Add,
                TagMenuAction::Exclude,
                TagMenuAction::Copy
            ]
        );
        assert_eq!(items[0].label, "Add tag");
        assert_eq!(items[1].label, "Exclude tag");
        assert_eq!(items[2].label, "Copy tag");

        let items = tag_menu_items("  ", "bar");
        let actions: Vec<TagMenuAction> = items.iter().map(|item| item.action).collect();
        assert_eq!(actions, [TagMenuAction::Exclude, TagMenuAction::Copy]);

        assert!(tag_menu_items("foo", "").is_empty());
        assert!(tag_menu_items("foo", "  ").is_empty());
    }

    #[test]
    fn open_tag_menu_guards_detail_sheet_and_empty_name() {
        let env = TestEnv::new("tag-menu-open-guards");
        let mut shell = env.shell_with_posts(20);
        assert!(
            !shell.open_tag_menu("bar".to_owned()),
            "no menu on the grid"
        );
        shell.open_detail(0);
        assert!(
            !shell.open_tag_menu("bar".to_owned()),
            "no menu without the sheet"
        );
        shell.detail.sheet = true;
        assert!(
            !shell.open_tag_menu("  ".to_owned()),
            "no menu for an empty tag"
        );
        assert!(shell.open_tag_menu("bar".to_owned()));
        assert_eq!(shell.detail.tag_menu.as_ref().expect("menu").tag, "bar");
        assert_eq!(shell.detail.tag_menu.as_ref().expect("menu").selected, 0);
    }

    #[test]
    fn apply_add_replaces_top_frame_in_place() {
        let (_env, mut shell) = sheet_shell("tag-menu-add", "foo");
        let mut tx = Tx::default();
        assert!(shell.open_tag_menu("bar".to_owned()));
        let stack_before = shell.search_stack.len();
        assert!(shell.apply_tag_menu_action(TagMenuAction::Add, &mut tx));
        assert_eq!(
            shell.search_stack.len(),
            stack_before,
            "add does not push a frame"
        );
        assert_eq!(shell.grid.last_query, "foo bar");
        assert_eq!(shell.query.text, "foo bar");
        assert_eq!(
            shell.model().expect("model").query(),
            "foo bar",
            "the top frame re-searched in place"
        );
        assert_eq!(
            shell.page,
            Page::Grid,
            "detail closes for the replaced search"
        );
        assert!(
            shell.detail.tag_menu.is_none(),
            "the menu closes on selection"
        );
    }

    #[test]
    fn apply_exclude_appends_minus_tag_in_place() {
        let (_env, mut shell) = sheet_shell("tag-menu-exclude", "foo");
        let mut tx = Tx::default();
        assert!(shell.open_tag_menu("bar".to_owned()));
        assert!(shell.apply_tag_menu_action(TagMenuAction::Exclude, &mut tx));
        assert_eq!(shell.grid.last_query, "foo -bar");
        assert_eq!(shell.query.text, "foo -bar");
        assert_eq!(shell.search_stack.len(), 0, "exclude does not push");

        // Against an empty live query the exclude stands alone.
        let (_env2, mut shell) = sheet_shell("tag-menu-exclude-empty", "");
        assert!(shell.open_tag_menu("bar".to_owned()));
        assert!(shell.apply_tag_menu_action(TagMenuAction::Exclude, &mut tx));
        assert_eq!(shell.grid.last_query, "-bar");
    }

    #[test]
    fn copy_tag_copies_bare_name_and_toasts_on_settle() {
        let env = TestEnv::new("tag-menu-copy");
        let mut shell = env.shell_with_posts(20);
        shell.open_detail(0);
        shell.detail.sheet = true;
        shell.grid.last_query = "foo".to_owned();
        let mut rt = runtime(shell);

        rt.update(|shell, tx| {
            assert!(shell.open_tag_menu("bar_tag".to_owned()));
            let _ = shell.apply_tag_menu_action(TagMenuAction::Copy, tx);
        });
        frame(&mut rt, 2);
        assert!(
            rt.state.detail.tag_menu.is_none(),
            "selection closes the menu"
        );
        assert!(
            rt.state.detail.sheet,
            "copy keeps the sheet (and detail) open"
        );
        let write = rt
            .take_copy_request()
            .expect("Copy tag queues a text clipboard write");
        assert_eq!(
            write.content().text(),
            "bar_tag",
            "the bare tag name, nothing else"
        );
        let copy_id = write.id().expect("completion id");
        assert!(rt.complete_copy(copy_id, Ok(())));
        frame(&mut rt, 2);
        assert_eq!(
            rt.state.ui.toast.current().map(|toast| toast.text.as_str()),
            Some("Tag copied".to_string().as_str())
        );
    }

    #[test]
    fn menu_keys_wrap_activate_and_escape_first() {
        let env = TestEnv::new("tag-menu-keys");
        let mut shell = env.shell_with_posts(20);
        shell.open_detail(0);
        shell.detail.sheet = true;
        shell.grid.last_query = "foo".to_owned();
        shell.query = TextEdit::new("foo");
        let mut rt = runtime(shell);

        rt.update(|shell, _| {
            assert!(shell.open_tag_menu("bar".to_owned()));
        });
        frame(&mut rt, 2);
        assert!(rt.find("tag-menu").is_some(), "the tag menu card mounts");
        assert_eq!(rt.state.detail.tag_menu.as_ref().expect("menu").selected, 0);

        // Up wraps to the last row (Copy); Down wraps back to Add.
        rt.key(key(Key::Up));
        frame(&mut rt, 1);
        assert_eq!(rt.state.detail.tag_menu.as_ref().expect("menu").selected, 2);
        rt.key(key(Key::Down));
        frame(&mut rt, 1);
        assert_eq!(rt.state.detail.tag_menu.as_ref().expect("menu").selected, 0);

        // Esc closes the menu first: sheet and detail stay.
        rt.key(key(Key::Escape));
        frame(&mut rt, 1);
        assert!(rt.state.detail.tag_menu.is_none(), "Esc closes the menu");
        assert!(rt.state.detail.sheet, "the sheet survives the menu's Esc");
        assert_eq!(rt.state.page, Page::Detail);

        // Digit 2 activates Exclude directly.
        rt.update(|shell, _| {
            assert!(shell.open_tag_menu("bar".to_owned()));
        });
        frame(&mut rt, 1);
        rt.key(key(Key::Text("2".to_owned())));
        frame(&mut rt, 2);
        assert!(rt.state.detail.tag_menu.is_none());
        assert_eq!(rt.state.grid.last_query, "foo -bar");
        assert_eq!(
            rt.state.page,
            Page::Grid,
            "exclude re-searches the top frame"
        );
    }

    #[test]
    fn closing_sheet_and_page_change_clear_the_tag_menu() {
        let env = TestEnv::new("tag-menu-clears");
        let mut shell = env.shell_with_posts(20);
        shell.open_detail(0);
        shell.detail.sheet = true;
        assert!(shell.open_tag_menu("bar".to_owned()));
        // Page change inside detail resets the sheet (and its menu) via
        // on_detail_index_changed.
        shell.jump_detail(1);
        assert!(
            shell.detail.tag_menu.is_none(),
            "a page change clears the tag menu"
        );
        assert!(!shell.detail.sheet, "a page change also closes the sheet");
    }
}
