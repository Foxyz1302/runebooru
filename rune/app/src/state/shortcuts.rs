//! Desktop keyboard shortcuts: the clipboard actions behind Ctrl/Cmd+C.
//!
//! Precedence (see also `app::on_key` / `grid_keys`): a focused text field
//! keeps its native copy — Rune's editor consumes the edit command before
//! the focused `on_key` fallback, `El::on_key` (grid keys) is skipped while
//! a text field has focus, and every entry point here additionally checks
//! `Tx::text_focused()`. The settings panel keeps its close-first Escape
//! and modal ownership: no shortcut fires while it is open. Copy results
//! report through the toast (`state::toast`): the `copy_*_then` callbacks
//! carry only `Ok(())` / an error — no byte count — so the image toast
//! shows the copied image's own dimensions (`Image::size`) and never a
//! fabricated size.

use leafbooru_core::models::Post;
use rune::{KeyEvent, Tx};

use super::{Page, Shell};

/// Whether `key` is the platform copy command: Ctrl+C off macOS, Cmd+C on
/// macOS (`KeyEvent::is_command` matches the `Key::Command` form Rune sends
/// for command chords on every platform).
pub(crate) fn is_copy_command(key: &KeyEvent) -> bool {
    key.is_command('c')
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
        let dims = image.size().map(|[w, h]| format!("{w}×{h}"));
        tx.copy_image_then(&image, move |s: &mut Shell, res, tx| {
            let text = match (&dims, res) {
                (_, Err(_)) => "Copy failed".to_owned(),
                (Some(dims), Ok(())) => format!("Image copied · {dims}"),
                (None, Ok(())) => "Image copied".to_owned(),
            };
            s.show_text_toast(text, tx.clock());
        });
        true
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
        tx.copy_then(url, move |s: &mut Shell, res, tx| {
            s.show_text_toast(
                if res.is_ok() { success } else { "Copy failed" },
                tx.clock(),
            );
        });
        true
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
        rt.state.ui.toast.as_ref().map(|toast| toast.text.clone())
    }

    /// A ready 2×1 image stored as the current post's detail image.
    fn ready_image(shell: &mut Shell, id: leafbooru_core::models::PostId) {
        let cache = ImageCache::new(std::sync::Arc::new(|| {}));
        let image = cache.rgba(2, 1, vec![255, 0, 0, 255, 0, 255, 0, 255]);
        image.wait().expect("synthetic image decodes");
        shell.store_detail_image(id, image);
    }

    #[test]
    fn ctrl_c_copies_ready_image_and_toasts_dimensions() {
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
        let copy_id = write.id().expect("copy_image_then exposes a completion id");
        assert!(toast_text(&rt).is_none(), "no toast before the write settles");

        assert!(rt.complete_copy(copy_id, Ok(())));
        frame(&mut rt, 2);
        assert_eq!(toast_text(&rt).as_deref(), Some("Image copied · 2×1"));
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
}
