//! Desktop keyboard shortcuts: key decisions and the actions behind them.
//!
//! Precedence (see also `app::on_key` / `grid_keys`): a focused text field
//! keeps its native editing/copy — Rune's editor consumes edit commands
//! before the focused `on_key` fallback, `El::on_key` (grid keys) is
//! skipped while a text field has focus, and every decision here checks
//! `Tx::text_focused()` first. The settings panel keeps its close-first
//! Escape and modal ownership: no shortcut fires while it is open. The
//! existing bindings keep their order around these (`Escape` stack in
//! detail: zoom reset, sheet close, detail close; grid `Escape` pops the
//! search stack; arrows/Home/End/Page and Space keep their handlers).
//! Copy results report through the toast (`state::toast`) from
//! leaf-pasteboard outcomes: the crate re-encodes decoded images to PNG
//! itself, so the toast carries the exact delivered byte size when the
//! encode path ran, and omits it (never estimates) on Rune's fallback
//! path where the size is unknowable here.

use leafbooru_core::models::Post;
use rune::{Key, KeyEvent, Tx};

use super::{Page, Shell};

/// Whether `key` is the platform copy command: Ctrl+C off macOS, Cmd+C on
/// macOS (`KeyEvent::is_command` matches the `Key::Command` form Rune sends
/// for command chords on every platform).
pub(crate) fn is_copy_command(key: &KeyEvent) -> bool {
    key.is_command('c')
}

/// The single character `key` types with no command modifiers held
/// (Shift is allowed — it is how `+`, `_`, `S` arrive). Command chords
/// arrive as `Key::Command`, never `Text`, so a `Text` key here is a
/// plain typing key.
fn plain_char(key: &KeyEvent) -> Option<char> {
    if key.mods.cmd || key.mods.alt || key.mods.ctrl {
        return None;
    }
    match &key.key {
        Key::Text(text) if text.chars().count() == 1 => text.chars().next(),
        _ => None,
    }
}

/// A detail-page shortcut decision. Existing detail bindings (Escaping
/// the zoom/sheet/detail stack, arrows/Page/Home/End paging, Space
/// play-pause) are not represented here; they keep their `on_key` arms.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DetailShortcut {
    Copy,
    ToggleSheet,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    Fullscreen,
    Mute,
    Loop,
}

/// Decide a detail shortcut. `Tab` (plain only) and `S` toggle the tags
/// sheet; zoom and video keys (`F`/`M`/`L`) are video/media actions that
/// stay off while the sheet covers the media; copy works in every detail
/// state (its toast paints above the sheet). A text-focused or
/// settings-open keyboard decides nothing.
pub(crate) fn detail_shortcut(
    key: &KeyEvent,
    text_focused: bool,
    settings_open: bool,
    sheet_open: bool,
    is_video: bool,
) -> Option<DetailShortcut> {
    if text_focused || settings_open {
        return None;
    }
    if is_copy_command(key) {
        return Some(DetailShortcut::Copy);
    }
    if matches!(key.key, Key::Tab) && !key.mods.shift && !key.mods.alt && !key.mods.cmd {
        return Some(DetailShortcut::ToggleSheet);
    }
    let ch = plain_char(key)?.to_ascii_lowercase();
    match ch {
        's' => Some(DetailShortcut::ToggleSheet),
        '+' | '=' if !sheet_open => Some(DetailShortcut::ZoomIn),
        '-' | '_' if !sheet_open => Some(DetailShortcut::ZoomOut),
        '0' if !sheet_open => Some(DetailShortcut::ZoomReset),
        'f' if is_video && !sheet_open => Some(DetailShortcut::Fullscreen),
        'm' if is_video && !sheet_open => Some(DetailShortcut::Mute),
        'l' if is_video && !sheet_open => Some(DetailShortcut::Loop),
        _ => None,
    }
}

/// A grid-page shortcut decision beyond the existing grid keys (arrows,
/// Home/End/Page, Enter/Space open, Escape pop).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GridShortcut {
    Copy,
    FocusSearch,
}

pub(crate) fn grid_shortcut(
    key: &KeyEvent,
    text_focused: bool,
    settings_open: bool,
) -> Option<GridShortcut> {
    if text_focused || settings_open {
        return None;
    }
    if is_copy_command(key) {
        return Some(GridShortcut::Copy);
    }
    if key.is_command('f') || plain_char(key) == Some('/') {
        return Some(GridShortcut::FocusSearch);
    }
    None
}

impl Shell {
    /// Ctrl/Cmd+C in detail. Consumed (returns true) whenever detail shows
    /// a post: an image copies only when its full decoded `Image` is ready
    /// (a preview or a still-downloading post toasts "Still loading…"
    /// instead of silently copying a lesser tier); a video copies its file
    /// URL (falling back to the post URL) as text. The caller has already
    /// applied the text-focus/settings guards.
    pub(crate) fn copy_detail(&mut self, tx: &mut Tx) -> bool {
        let Some(post) = self
            .model()
            .and_then(|model| model.post_at(self.detail.index))
        else {
            return false;
        };
        if post.is_video() {
            return self.copy_link(&post, "Video link copied", tx);
        }
        let image = self
            .detail
            .full_image
            .as_ref()
            .filter(|(id, image)| *id == post.id && image.is_ready())
            .map(|(_, image)| image.clone())
            .or_else(|| {
                self.detail
                    .images
                    .get(&post.id)
                    .filter(|image| image.is_ready())
                    .cloned()
            });
        let Some(image) = image else {
            self.show_text_toast("Still loading…", tx.clock());
            return true;
        };
        self.pasteboard.copy_image(
            tx,
            &image,
            Box::new(move |s: &mut Shell, res, tx| {
                let text = match res {
                    Ok(outcome) => leaf_pasteboard::image_copied_message(&outcome),
                    Err(_) => "Copy failed".to_owned(),
                };
                s.show_text_toast(text, tx.clock());
            }),
        );
        true
    }

    /// Settle pasteboard worker jobs (large image encodes, file reads)
    /// from the poll tick. Returns true when a copy settled.
    pub(crate) fn poll_pasteboard(&mut self, tx: &mut Tx) -> bool {
        let mut pasteboard =
            std::mem::replace(&mut self.pasteboard, leaf_pasteboard::Pasteboard::default());
        let changed = pasteboard.poll(self, tx);
        self.pasteboard = pasteboard;
        changed
    }

    /// Ctrl/Cmd+C on the grid: copy the keyboard-selected post's link
    /// (file URL, falling back to the post URL). With no selection it
    /// toasts instead of guessing a post.
    pub(crate) fn copy_grid_link(&mut self, tx: &mut Tx) -> bool {
        if self.page != Page::Grid || self.settings.open {
            return false;
        }
        let Some(index) = self.grid.active.get() else {
            self.show_text_toast("Select a post first", tx.clock());
            return true;
        };
        let Some(post) = self.model().and_then(|model| model.post_at(index)) else {
            return false;
        };
        self.copy_link(&post, "Link copied", tx)
    }

    fn copy_link(&mut self, post: &Post, success: &'static str, tx: &mut Tx) -> bool {
        let Some(url) = post
            .file_url
            .clone()
            .or_else(|| post.post_url.clone())
            .filter(|url| !url.is_empty())
        else {
            self.show_text_toast("No link to copy", tx.clock());
            return true;
        };
        self.pasteboard.copy_text(
            tx,
            url,
            Box::new(move |s: &mut Shell, res, tx| {
                s.show_text_toast(
                    if res.is_ok() { success } else { "Copy failed" },
                    tx.clock(),
                );
            }),
        );
        true
    }

    /// Apply a decided detail shortcut. Returns whether the key is
    /// consumed (every decided shortcut consumes).
    pub(crate) fn apply_detail_shortcut(&mut self, action: DetailShortcut, tx: &mut Tx) -> bool {
        match action {
            DetailShortcut::Copy => self.copy_detail(tx),
            DetailShortcut::ToggleSheet => {
                self.detail.sheet = !self.detail.sheet;
                true
            }
            DetailShortcut::ZoomIn => {
                self.step_detail_zoom(1.25);
                true
            }
            DetailShortcut::ZoomOut => {
                self.step_detail_zoom(1.0 / 1.25);
                true
            }
            DetailShortcut::ZoomReset => {
                self.detail.zoom.reset();
                true
            }
            DetailShortcut::Fullscreen => {
                self.toggle_video_fullscreen(tx);
                true
            }
            DetailShortcut::Mute => {
                self.toggle_video_mute();
                true
            }
            DetailShortcut::Loop => {
                self.toggle_video_loop();
                true
            }
        }
    }

    /// One keyboard zoom step around the viewport centre (see
    /// `Zoom::step_zoom`); poll ticks the animation like a double-tap zoom.
    pub(crate) fn step_detail_zoom(&mut self, factor: f32) {
        let reduced = self.ui.reduced_motion.get();
        self.detail.zoom.step_zoom(factor, reduced);
    }

    /// Whether the current detail post is a video (the detail-shortcut
    /// decision's video gate, shared by `on_key` and the Tab preview).
    pub(crate) fn current_post_is_video(&self) -> bool {
        self.model()
            .and_then(|model| model.post_at(self.detail.index))
            .is_some_and(|post| post.is_video())
    }

    /// The decided detail shortcut for `key` in the current state.
    pub(crate) fn detail_shortcut_for(&self, key: &KeyEvent, text_focused: bool) -> Option<DetailShortcut> {
        detail_shortcut(
            key,
            text_focused,
            self.settings.open,
            self.detail.sheet,
            self.current_post_is_video(),
        )
    }
}

#[cfg(test)]
mod tests {
    use rune::{CopyError, Env, ImageCache, Key, KeyEvent, Mods, Runtime};

    use super::*;
    use crate::state::Page;
    use crate::tests::TestEnv;
    use crate::view::view;

    fn frame(rt: &mut Runtime<Shell>, count: usize) {
        for _ in 0..count {
            rt.frame(1.0 / 60.0);
        }
    }

    fn copy_key() -> KeyEvent {
        KeyEvent {
            key: Key::Command('c'),
            mods: Mods {
                cmd: true,
                ctrl: true,
                ..Default::default()
            },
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

    fn toast_text(rt: &Runtime<Shell>) -> Option<String> {
        rt.state.ui.toast.current().map(|toast| toast.text.clone())
    }

    /// A ready 2×1 image stored as the current post's detail image.
    fn ready_image(shell: &mut Shell, id: leafbooru_core::models::PostId) {
        let cache = ImageCache::new(std::sync::Arc::new(|| {}));
        let image = cache.rgba(2, 1, vec![255, 0, 0, 255, 0, 255, 0, 255]);
        image.wait().expect("synthetic image decodes");
        shell.store_detail_image(id, image);
    }

    #[test]
    fn ctrl_c_copies_ready_image_and_toasts_dimensions_and_size() {
        let env = TestEnv::new("copy-image-ready");
        let mut shell = env.shell_with_posts(20);
        shell.open_detail(0);
        let id = shell.current_detail_id().expect("current post");
        ready_image(&mut shell, id);
        let mut rt = runtime(shell);
        assert_eq!(rt.state.page, Page::Detail);

        rt.key(copy_key());
        frame(&mut rt, 2);
        let write = rt
            .take_copy_request()
            .expect("Ctrl+C queues an image clipboard write");
        // The pasteboard re-encodes the decoded pixels to PNG itself, so
        // the queued payload is measurable here and must match the size
        // the toast reports after the write settles.
        let pixels = [255, 0, 0, 255, 0, 255, 0, 255];
        let expected_png = leaf_pasteboard::encode_png_rgba(2, 1, &pixels).expect("reference encode");
        let payload = write
            .clipboard_offer()
            .and_then(|offer| offer.resolve("image/png"))
            .expect("the queued offer carries image/png");
        assert_eq!(payload, expected_png, "queued payload is our measured PNG");
        let copy_id = write.id().expect("completion id");
        assert!(toast_text(&rt).is_none(), "no toast before the write settles");

        assert!(rt.complete_copy(copy_id, Ok(())));
        frame(&mut rt, 2);
        assert_eq!(
            toast_text(&rt).as_deref(),
            Some(format!("Image copied · 2×1 · {}", leaf_pasteboard::format_bytes(expected_png.len())).as_str())
        );
    }

    #[test]
    fn ctrl_c_on_loading_image_toasts_without_copying() {
        let env = TestEnv::new("copy-image-loading");
        let mut shell = env.shell_with_posts(20);
        shell.open_detail(0);
        let id = shell.current_detail_id().expect("current post");
        shell.detail.images.remove(&id);
        shell.detail.full_image = None;
        let mut rt = runtime(shell);

        rt.key(copy_key());
        frame(&mut rt, 2);
        assert_eq!(toast_text(&rt).as_deref(), Some("Still loading…"));
        assert!(
            rt.take_copy_request().is_none(),
            "a still-loading image must never copy a lesser tier silently"
        );
    }

    #[test]
    fn ctrl_c_image_failure_toasts_copy_failed() {
        let env = TestEnv::new("copy-image-failed");
        let mut shell = env.shell_with_posts(20);
        shell.open_detail(0);
        let id = shell.current_detail_id().expect("current post");
        ready_image(&mut shell, id);
        let mut rt = runtime(shell);

        rt.key(copy_key());
        frame(&mut rt, 2);
        let copy_id = rt
            .take_copy_request()
            .expect("Ctrl+C queues a write")
            .id()
            .expect("completion id");
        assert!(rt.complete_copy(copy_id, Err(CopyError::Failed("busy".into()))));
        frame(&mut rt, 2);
        assert_eq!(toast_text(&rt).as_deref(), Some("Copy failed"));
    }

    fn video_index(shell: &Shell) -> (usize, String) {
        let model = shell.model().expect("fixture model");
        let tiles = shell.grid.tiles.borrow();
        let (index, _) = tiles
            .iter()
            .enumerate()
            .find(|(_, tile)| tile.video)
            .expect("fixture video");
        let post = model.post_at(index).expect("video post");
        let url = post
            .file_url
            .clone()
            .or_else(|| post.post_url.clone())
            .expect("fixture video has a link");
        (index, url)
    }

    #[test]
    fn ctrl_c_on_video_copies_file_link() {
        let env = TestEnv::new("copy-video-link");
        let mut shell = env.shell_with_posts(20);
        let (index, url) = video_index(&shell);
        shell.open_detail(index);
        let mut rt = runtime(shell);

        rt.key(copy_key());
        frame(&mut rt, 2);
        let write = rt.take_copy_request().expect("Ctrl+C queues a text write");
        assert_eq!(write.content().text(), url, "the copied text is the file link");
        let copy_id = write.id().expect("completion id");
        assert!(rt.complete_copy(copy_id, Ok(())));
        frame(&mut rt, 2);
        assert_eq!(toast_text(&rt).as_deref(), Some("Video link copied"));
    }

    #[test]
    fn ctrl_c_with_search_focused_keeps_native_text_copy() {
        let env = TestEnv::new("copy-text-focused");
        let mut rt = runtime(env.shell_with_posts(20));
        rt.update(|shell, _| shell.grid.active.set(Some(0)));
        let (x, y) = rt.find("query").expect("the search field shows");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        frame(&mut rt, 2);
        assert_eq!(rt.presented_focus_key(), Some("query"), "search owns focus");

        rt.key(copy_key());
        frame(&mut rt, 2);
        assert!(
            rt.take_copy_request().is_none(),
            "a focused text field handles Ctrl+C itself; the app must not copy a post link"
        );
        assert!(toast_text(&rt).is_none(), "no app toast over a text copy");
    }

    #[test]
    fn ctrl_c_on_grid_copies_selected_post_link() {
        let env = TestEnv::new("copy-grid-link");
        let shell = env.shell_with_posts(20);
        shell.grid.active.set(Some(2));
        let post = shell.model().unwrap().post_at(2).expect("post 2").clone();
        let url = post
            .file_url
            .clone()
            .or_else(|| post.post_url.clone())
            .expect("fixture post has a link");
        let mut rt = runtime(shell);

        rt.key(copy_key());
        frame(&mut rt, 2);
        let write = rt.take_copy_request().expect("Ctrl+C queues a text write");
        assert_eq!(write.content().text(), url);
        let copy_id = write.id().expect("completion id");
        assert!(rt.complete_copy(copy_id, Ok(())));
        frame(&mut rt, 2);
        assert_eq!(toast_text(&rt).as_deref(), Some("Link copied"));
    }

    #[test]
    fn ctrl_c_on_grid_without_selection_toasts() {
        let env = TestEnv::new("copy-grid-none");
        let mut rt = runtime(env.shell_with_posts(20));
        assert!(rt.state.grid.active.get().is_none(), "nothing selected yet");

        rt.key(copy_key());
        frame(&mut rt, 2);
        assert_eq!(toast_text(&rt).as_deref(), Some("Select a post first"));
        assert!(rt.take_copy_request().is_none());
    }

    #[test]
    fn ctrl_c_does_not_fire_while_settings_open() {
        let env = TestEnv::new("copy-settings-guard");
        let mut shell = env.shell_with_posts(20);
        shell.grid.active.set(Some(0));
        shell.settings.open = true;
        let mut rt = runtime(shell);

        rt.key(copy_key());
        frame(&mut rt, 2);
        assert!(rt.take_copy_request().is_none(), "settings owns the keyboard");
        assert!(toast_text(&rt).is_none());
    }

    fn text_key(text: &str) -> KeyEvent {
        KeyEvent {
            key: Key::Text(text.to_owned()),
            mods: Mods::default(),
        }
    }

    fn shifted(text: &str) -> KeyEvent {
        KeyEvent {
            key: Key::Text(text.to_owned()),
            mods: Mods {
                shift: true,
                ..Default::default()
            },
        }
    }

    #[test]
    fn detail_decisions_gate_on_focus_settings_sheet_and_video() {
        let decide = |key: &KeyEvent, text: bool, settings: bool, sheet: bool, video: bool| {
            detail_shortcut(key, text, settings, sheet, video)
        };
        // Tab: plain only; Shift+Tab keeps native reverse navigation.
        let tab = KeyEvent {
            key: Key::Tab,
            mods: Mods::default(),
        };
        assert_eq!(decide(&tab, false, false, false, false), Some(DetailShortcut::ToggleSheet));
        assert_eq!(decide(&tab, false, false, true, true), Some(DetailShortcut::ToggleSheet));
        let shift_tab = KeyEvent {
            key: Key::Tab,
            mods: Mods { shift: true, ..Default::default() },
        };
        assert_eq!(decide(&shift_tab, false, false, false, false), None);
        // Guards beat everything, Tab and copy included.
        assert_eq!(decide(&tab, true, false, false, false), None, "text focus keeps Tab native");
        assert_eq!(decide(&tab, false, true, false, false), None, "settings owns Tab");
        assert_eq!(decide(&copy_key(), true, false, false, false), None);
        assert_eq!(decide(&copy_key(), false, true, false, false), None);
        // Copy works with the sheet open and on either media kind.
        assert_eq!(decide(&copy_key(), false, false, true, false), Some(DetailShortcut::Copy));
        assert_eq!(decide(&copy_key(), false, false, false, true), Some(DetailShortcut::Copy));
        // Sheet toggle alias and zoom keys (sheet-closed only).
        assert_eq!(decide(&text_key("s"), false, false, true, false), Some(DetailShortcut::ToggleSheet));
        assert_eq!(decide(&shifted("S"), false, false, false, false), Some(DetailShortcut::ToggleSheet));
        assert_eq!(decide(&shifted("+"), false, false, false, false), Some(DetailShortcut::ZoomIn));
        assert_eq!(decide(&text_key("="), false, false, false, false), Some(DetailShortcut::ZoomIn));
        assert_eq!(decide(&text_key("-"), false, false, false, false), Some(DetailShortcut::ZoomOut));
        assert_eq!(decide(&shifted("_"), false, false, false, false), Some(DetailShortcut::ZoomOut));
        assert_eq!(decide(&text_key("0"), false, false, false, false), Some(DetailShortcut::ZoomReset));
        assert_eq!(decide(&text_key("+"), false, false, true, false), None, "no zoom behind the sheet");
        assert_eq!(decide(&text_key("0"), false, false, true, false), None);
        // Video keys: video posts only, sheet closed.
        for (key, want) in [
            ("f", DetailShortcut::Fullscreen),
            ("m", DetailShortcut::Mute),
            ("l", DetailShortcut::Loop),
        ] {
            assert_eq!(decide(&text_key(key), false, false, false, true), Some(want), "{key}");
            assert_eq!(decide(&text_key(key), false, false, false, false), None, "{key} on an image");
            assert_eq!(decide(&text_key(key), false, false, true, true), None, "{key} behind the sheet");
            assert_eq!(decide(&shifted(&key.to_ascii_uppercase()), false, false, false, true), Some(want), "{key} shifted");
        }
        // Existing bindings are not this layer's business.
        for key in [
            text_key(" "),
            text_key("x"),
            KeyEvent { key: Key::Escape, mods: Mods::default() },
            KeyEvent { key: Key::Left, mods: Mods::default() },
            KeyEvent { key: Key::Right, mods: Mods::default() },
        ] {
            assert_eq!(decide(&key, false, false, false, true), None, "{key:?}");
        }
    }

    #[test]
    fn grid_decisions_copy_and_focus_search() {
        let ctrl_f = KeyEvent {
            key: Key::Command('f'),
            mods: Mods { cmd: true, ctrl: true, ..Default::default() },
        };
        assert_eq!(grid_shortcut(&ctrl_f, false, false), Some(GridShortcut::FocusSearch));
        assert_eq!(grid_shortcut(&text_key("/"), false, false), Some(GridShortcut::FocusSearch));
        assert_eq!(grid_shortcut(&copy_key(), false, false), Some(GridShortcut::Copy));
        // Guards: a focused field types `/`; settings owns the keyboard.
        assert_eq!(grid_shortcut(&text_key("/"), true, false), None);
        assert_eq!(grid_shortcut(&ctrl_f, true, false), None);
        assert_eq!(grid_shortcut(&ctrl_f, false, true), None);
        assert_eq!(grid_shortcut(&text_key("s"), false, false), None, "S is a detail-only alias");
        assert_eq!(grid_shortcut(&text_key("f"), false, false), None, "plain f does not search");
    }

    #[test]
    fn tab_toggles_sheet_in_detail_without_focus_and_with_button_focus() {
        let env = TestEnv::new("tab-sheet");
        let mut shell = env.shell_with_posts(20);
        shell.detail.width = 1280.0;
        shell.detail.height = 800.0;
        shell.open_detail(0);
        let mut rt = runtime(shell);
        let tab = KeyEvent {
            key: Key::Tab,
            mods: Mods::default(),
        };

        assert!(!rt.state.detail.sheet);
        rt.key(tab.clone());
        frame(&mut rt, 2);
        assert!(rt.state.detail.sheet, "Tab opens the tags sheet in detail");

        // With a chrome button focused, Tab must still toggle (preview
        // claims it before focus navigation) rather than cycle focus.
        rt.update(|_, tx| tx.focus("detail-tags", true));
        frame(&mut rt, 2);
        assert_eq!(rt.presented_focus_key(), Some("detail-tags"));
        rt.key(tab);
        frame(&mut rt, 2);
        assert!(!rt.state.detail.sheet, "Tab closes the sheet with a button focused");
        assert_eq!(
            rt.presented_focus_key(),
            Some("detail-tags"),
            "Tab did not cycle focus away"
        );
    }

    #[test]
    fn s_toggles_sheet_in_detail_only() {
        let env = TestEnv::new("s-sheet");
        let mut shell = env.shell_with_posts(20);
        shell.detail.width = 1280.0;
        shell.detail.height = 800.0;
        shell.open_detail(0);
        let mut rt = runtime(shell);

        rt.key(text_key("s"));
        frame(&mut rt, 2);
        assert!(rt.state.detail.sheet, "S opens the sheet in detail");
        rt.key(text_key("s"));
        frame(&mut rt, 2);
        assert!(!rt.state.detail.sheet, "S closes it again");

        // Escape precedence is untouched: with the sheet open, Escape
        // closes the sheet (not detail, not the search stack).
        rt.key(text_key("s"));
        frame(&mut rt, 2);
        assert!(rt.state.detail.sheet);
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        frame(&mut rt, 2);
        assert!(!rt.state.detail.sheet, "Escape closes the sheet");
        assert_eq!(rt.state.page, Page::Detail, "Escape did not fall through to close");
    }

    #[test]
    fn zoom_keys_step_and_reset_detail_zoom() {
        let env = TestEnv::new("zoom-keys");
        let mut shell = env.shell_with_posts(20);
        shell.detail.width = 1280.0;
        shell.detail.height = 800.0;
        shell.open_detail(0);
        shell.update_zoom_bounds();
        let mut rt = runtime(shell);
        assert!(!rt.state.detail.zoom.is_zoomed());

        rt.key(text_key("+"));
        frame(&mut rt, 40);
        let scale = rt.state.detail.zoom.scale();
        assert!(
            (scale - 1.25).abs() < 0.01,
            "'+' steps zoom to 1.25x, got {scale}"
        );

        rt.key(text_key("-"));
        frame(&mut rt, 40);
        let scale = rt.state.detail.zoom.scale();
        assert!((scale - 1.0).abs() < 0.01, "'-' steps back to fit, got {scale}");

        rt.key(text_key("+"));
        frame(&mut rt, 5);
        assert!(rt.state.detail.zoom.is_zoomed());
        rt.key(text_key("0"));
        frame(&mut rt, 2);
        assert!(!rt.state.detail.zoom.is_zoomed(), "'0' resets zoom to fit");
        assert_eq!(rt.state.detail.zoom.scale(), 1.0);
    }

    #[test]
    fn video_keys_toggle_mute_loop_and_fullscreen() {
        let env = TestEnv::new("video-keys");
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
        shell.open_detail(index);
        shell.detail.video_request = Some((id, 3));
        shell.detail.video_state = crate::state::VideoState::Paused;
        let model = shell.model().unwrap().clone();
        let mut rt = runtime(shell);

        let settings = || {
            let locked = model.settings.lock().unwrap();
            (locked.video_muted, locked.video_loop)
        };
        assert_eq!(settings(), (false, false));

        rt.key(text_key("m"));
        frame(&mut rt, 2);
        assert_eq!(settings(), (true, false), "M toggles mute via the chip path");
        rt.key(text_key("l"));
        frame(&mut rt, 2);
        assert_eq!(settings(), (true, true), "L toggles loop via the chip path");
        rt.key(text_key("f"));
        frame(&mut rt, 2);
        assert!(rt.state.detail.video_fullscreen, "F toggles fullscreen");
        rt.key(text_key("f"));
        frame(&mut rt, 2);
        assert!(!rt.state.detail.video_fullscreen, "F toggles back");
    }

    #[test]
    fn video_keys_are_noops_on_image_posts() {
        let env = TestEnv::new("video-keys-image");
        let mut shell = env.shell_with_posts(20);
        shell.detail.width = 1280.0;
        shell.detail.height = 800.0;
        shell.open_detail(0);
        let model = shell.model().unwrap().clone();
        let mut rt = runtime(shell);

        for key in ["m", "l", "f"] {
            rt.key(text_key(key));
        }
        frame(&mut rt, 3);
        let locked = model.settings.lock().unwrap();
        assert!(!locked.video_muted && !locked.video_loop, "image post: M/L do nothing");
        assert!(!rt.state.detail.video_fullscreen, "image post: F does nothing");
    }

    #[test]
    fn slash_and_ctrl_f_focus_search_from_grid() {
        let env = TestEnv::new("focus-search");
        let mut rt = runtime(env.shell_with_posts(20));

        rt.key(text_key("/"));
        frame(&mut rt, 3);
        assert_eq!(
            rt.presented_focus_key(),
            Some("query"),
            "'/' focuses the search capsule"
        );
        assert!(rt.state.query.text.is_empty(), "'/' focused instead of typing");

        // Already focused: '/' is plain typing for the field.
        rt.key(text_key("/"));
        frame(&mut rt, 2);
        assert_eq!(rt.state.query.text, "/", "a focused field receives '/' as text");
    }

    #[test]
    fn ctrl_f_focuses_search_from_grid() {
        let env = TestEnv::new("ctrl-f-search");
        let mut rt = runtime(env.shell_with_posts(20));

        rt.key(KeyEvent {
            key: Key::Command('f'),
            mods: Mods { cmd: true, ctrl: true, ..Default::default() },
        });
        frame(&mut rt, 3);
        assert_eq!(rt.presented_focus_key(), Some("query"), "Ctrl+F focuses search");
    }
}
