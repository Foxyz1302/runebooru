//! Transient toast: one small pill at a time, on either page.
//!
//! Generalizes the detail video double-tap feedback pill (which lived in
//! `DetailState` and expired inside `poll_video`) into `UiState` so grid
//! actions (copy link) and detail actions (copy image) share one mechanism:
//! showing replaces the previous toast, poll expires it after its duration,
//! and the sequence counter persists across toasts so a repeated show
//! remounts the pill and replays its entrance. Video feedback toasts carry
//! their [`DetailFeedback`] kind (the view maps kind to icon/label, so this
//! layer stays free of view glyph constants); text toasts carry plain text.

use std::time::Duration;

use rune::Tx;

use super::{DetailFeedback, Shell};

/// How long a text toast (copy results, still-loading notices) stays up.
pub(crate) const TOAST_SECS: f64 = 1.8;

/// One transient toast. `feedback` is set for video double-tap toasts
/// (text/icon are then derived by the view); text toasts leave it `None`.
#[derive(Clone, Debug)]
pub(crate) struct Toast {
    pub(crate) text: String,
    pub(crate) icon: Option<&'static str>,
    pub(crate) feedback: Option<DetailFeedback>,
    pub(crate) shown_at: f64,
    pub(crate) duration: f64,
    pub(crate) seq: u64,
}

impl Shell {
    /// Show a text toast now, replacing any toast already up. `now` is a
    /// `Tx::clock` timestamp (the poll clock).
    pub(crate) fn show_text_toast(&mut self, text: impl Into<String>, now: f64) {
        self.show_toast(text, None, None, TOAST_SECS, now);
    }

    pub(crate) fn show_toast(
        &mut self,
        text: impl Into<String>,
        icon: Option<&'static str>,
        feedback: Option<DetailFeedback>,
        duration: f64,
        now: f64,
    ) {
        self.ui.toast_seq = self.ui.toast_seq.wrapping_add(1).max(1);
        let seq = self.ui.toast_seq;
        self.ui.toast = Some(Toast {
            text: text.into(),
            icon,
            feedback,
            shown_at: now,
            duration,
            seq,
        });
    }

    /// Drop the toast only when it is a video-feedback one (session resets
    /// and fresh detail opens drop the pill; a text toast survives them).
    pub(crate) fn clear_feedback_toast(&mut self) {
        if self
            .ui
            .toast
            .as_ref()
            .is_some_and(|toast| toast.feedback.is_some())
        {
            self.ui.toast = None;
        }
    }

    pub(crate) fn toast_seq(&self) -> u64 {
        self.ui.toast_seq
    }

    /// 0 = back 10s, 1 = forward 10s, 2 = pause, 3 = play, for the view's
    /// icon/label mapping (the feedback enum itself stays state-private).
    pub(crate) fn detail_feedback_kind_code(&self) -> Option<u8> {
        self.ui
            .toast
            .as_ref()
            .and_then(|toast| toast.feedback)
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
        let Some(toast) = &self.ui.toast else {
            return false;
        };
        let expiry = toast.shown_at + toast.duration;
        if now >= expiry {
            self.ui.toast = None;
            tx.animated();
            true
        } else {
            tx.wake_after(Duration::from_secs_f64(
                (expiry - now).clamp(0.01, toast.duration.max(0.01)),
            ));
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use rune::Tx;

    use crate::tests::TestEnv;

    use super::*;

    #[test]
    fn text_toast_replaces_previous_and_bumps_sequence() {
        let env = TestEnv::new("toast-replace");
        let mut shell = env.shell();
        shell.show_text_toast("first", 10.0);
        let first = shell.ui.toast.clone().expect("first toast");
        assert_eq!(first.text, "first");
        assert_eq!(first.duration, TOAST_SECS);
        assert!(first.feedback.is_none());

        shell.show_text_toast("second", 10.5);
        let second = shell.ui.toast.clone().expect("second toast");
        assert_eq!(second.text, "second", "a new toast replaces the old one");
        assert!(second.seq > first.seq, "the sequence bumps so the pill remounts");
        assert_eq!(shell.toast_seq(), second.seq);
    }

    #[test]
    fn text_toast_expires_on_poll_clock_not_before() {
        let env = TestEnv::new("toast-expire");
        let mut shell = env.shell();
        let mut tx = Tx::default();
        shell.show_text_toast("copied", 10.0);
        assert!(!shell.poll_toast(11.0, &mut tx), "1.0 s in: still up");
        assert!(shell.ui.toast.is_some());
        assert!(shell.poll_toast(11.8, &mut tx), "at 1.8 s: expired");
        assert!(shell.ui.toast.is_none());
        assert!(!shell.poll_toast(20.0, &mut tx), "no toast, no change");
    }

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
        assert!(rt.state.ui.toast.is_some());

        // 1.8 s of poll time expires it (poll schedules the wake; stepping
        // frames at 60 Hz walks the same clock).
        for _ in 0..140 {
            rt.frame(1.0 / 60.0);
        }
        assert!(rt.state.ui.toast.is_none(), "the toast expires via poll");
        assert!(rt.find(&key).is_none(), "the toast pill unmounts");
    }

    #[test]
    fn feedback_toast_kind_code_and_selective_clear() {
        let env = TestEnv::new("toast-feedback");
        let mut shell = env.shell();
        shell.show_toast(
            "",
            None,
            Some(DetailFeedback::Forward10),
            0.7,
            3.0,
        );
        assert_eq!(shell.detail_feedback_kind_code(), Some(1));
        shell.show_text_toast("Image copied", 4.0);
        assert_eq!(shell.detail_feedback_kind_code(), None);
        // A session reset must not swallow a text toast…
        shell.clear_feedback_toast();
        assert!(shell.ui.toast.is_some(), "text toast survives a feedback clear");
        // …but must drop a feedback pill.
        shell.show_toast("", None, Some(DetailFeedback::Play), 0.7, 5.0);
        shell.clear_feedback_toast();
        assert!(shell.ui.toast.is_none(), "feedback toast is cleared");
    }
}
