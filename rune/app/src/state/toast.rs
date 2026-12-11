//! Toast adapter: the app-facing half of leaf-ui's `ToastState`.
//!
//! The generic state (show/replace/expire on a caller clock, sequence
//! counter) and the pill rendering live in leaf-ui; this module maps the
//! app's `DetailFeedback` kind onto it and owns the poll tick's frame
//! scheduling (expiry wake + animated commit), exactly as before the
//! extraction. Text toasts carry plain text; video feedback toasts carry
//! their [`DetailFeedback`] kind (the view maps kind to icon/label, so
//! this layer stays free of view glyph constants).

use std::time::Duration;

use leaf_ui::ToastPoll;
use rune::Tx;

use super::{DetailFeedback, Shell};

impl Shell {
    /// Show a text toast now, replacing any toast already up. `now` is a
    /// `Tx::clock` timestamp (the poll clock).
    pub(crate) fn show_text_toast(&mut self, text: impl Into<String>, now: f64) {
        self.ui.toast.show_text(text, now);
    }

    /// Show a video-feedback toast (kind selects icon/label in the view).
    pub(crate) fn show_feedback_toast(&mut self, kind: DetailFeedback, duration: f64, now: f64) {
        self.ui.toast.show("", None, Some(kind), duration, now);
    }

    /// Drop the toast only when it is a video-feedback one (session resets
    /// and fresh detail opens drop the pill; a text toast survives them).
    pub(crate) fn clear_feedback_toast(&mut self) {
        self.ui.toast.clear_kind();
    }

    pub(crate) fn toast_seq(&self) -> u64 {
        self.ui.toast.seq()
    }

    /// 0 = back 10s, 1 = forward 10s, 2 = pause, 3 = play, for the view's
    /// icon/label mapping (the feedback enum itself stays state-private).
    pub(crate) fn detail_feedback_kind_code(&self) -> Option<u8> {
        self.ui
            .toast
            .current()
            .and_then(|toast| toast.kind)
            .map(|kind| match kind {
                DetailFeedback::Back10 => 0,
                DetailFeedback::Forward10 => 1,
                DetailFeedback::Pause => 2,
                DetailFeedback::Play => 3,
            })
    }

    /// Expire the toast on the poll clock. Returns true when a toast
    /// expired (poll must then report a change; the commit is marked
    /// animated so the pill's exit fade plays instead of popping).
    /// While a toast is up it schedules the expiry wake.
    pub(crate) fn poll_toast(&mut self, now: f64, tx: &mut Tx) -> bool {
        match self.ui.toast.poll(now) {
            ToastPoll::Expired => {
                tx.animated();
                true
            }
            ToastPoll::Pending(left) => {
                // Clamp like the pre-extraction poll: never busy-wake,
                // never sleep past the toast's own duration.
                let span = self
                    .ui
                    .toast
                    .current()
                    .map(|t| t.duration)
                    .unwrap_or(left)
                    .max(0.01);
                tx.wake_after(Duration::from_secs_f64(left.clamp(0.01, span)));
                false
            }
            ToastPoll::Idle => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use rune::Tx;

    use crate::tests::TestEnv;

    use super::*;

    #[test]
    fn text_toast_mounts_on_grid_and_expires_via_poll() {
        use rune::{Env, Runtime};

        use crate::view::view;

        let env = TestEnv::new("toast-grid");
        let mut rt = Runtime::new(env.shell_with_posts(20), view, (1280.0, 800.0), Env::new(true, 1.0));
        rt.poll = Some(crate::app::poll);
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);

        rt.update(|shell, tx| shell.show_text_toast("Link copied", tx.clock()));
        rt.frame(1.0 / 60.0);
        let key = format!("toast-{}", rt.state.toast_seq());
        assert!(rt.find(&key).is_some(), "the toast pill mounts on the grid: {key}");
        assert!(rt.state.ui.toast.current().is_some());

        // 1.8 s of poll time expires it (poll schedules the wake; stepping
        // frames at 60 Hz walks the same clock).
        for _ in 0..140 {
            rt.frame(1.0 / 60.0);
        }
        assert!(rt.state.ui.toast.current().is_none(), "the toast expires via poll");
        assert!(rt.find(&key).is_none(), "the toast pill unmounts");
    }

    #[test]
    fn feedback_toast_kind_code_and_selective_clear() {
        let env = TestEnv::new("toast-feedback");
        let mut shell = env.shell();
        shell.show_feedback_toast(DetailFeedback::Forward10, 0.7, 3.0);
        assert_eq!(shell.detail_feedback_kind_code(), Some(1));
        shell.show_text_toast("Image copied", 4.0);
        assert_eq!(shell.detail_feedback_kind_code(), None);
        // A session reset must not swallow a text toast…
        shell.clear_feedback_toast();
        assert!(shell.ui.toast.current().is_some(), "text toast survives a feedback clear");
        // …but must drop a feedback pill.
        shell.show_feedback_toast(DetailFeedback::Play, 0.7, 5.0);
        shell.clear_feedback_toast();
        assert!(shell.ui.toast.current().is_none(), "feedback toast is cleared");
    }

    #[test]
    fn poll_toast_schedules_wake_and_expires_at_deadline() {
        let env = TestEnv::new("toast-expire");
        let mut shell = env.shell();
        let mut tx = Tx::default();
        shell.show_text_toast("copied", 10.0);
        assert!(!shell.poll_toast(11.0, &mut tx), "1.0 s in: still up");
        assert!(shell.ui.toast.current().is_some());
        assert!(shell.poll_toast(11.8, &mut tx), "at 1.8 s: expired");
        assert!(shell.ui.toast.current().is_none());
        assert!(!shell.poll_toast(20.0, &mut tx), "no toast, no change");
    }
}
