//! Grid footer: search state, retry/load-more and the end-of-results label.

use rune::tok::{self, type_};
use rune::{El, row, text};

use crate::state::Shell;

use super::super::controls::action_chip;

pub(crate) fn footer(shell: &Shell, theme: &tok::Theme) -> Option<El> {
    let model = shell.model()?;
    let (label, retry) = if let Some(error) = &shell.grid.error {
        (format!("stopped · {error}"), true)
    } else if shell.grid.searching {
        ("searching…".to_owned(), false)
    } else if shell.grid.more_loading {
        ("loading next page…".to_owned(), false)
    } else if shell.grid.guest_capped || model.at_guest_limit() {
        (
            "Browsing limit reached · sign in from settings".to_owned(),
            false,
        )
    } else if model.post_count() == 0 {
        ("no posts".to_owned(), false)
    } else if model.has_more() {
        (
            format!("{} posts · more available", model.post_count()),
            false,
        )
    } else {
        (
            format!("End of results · {} posts", model.post_count()),
            false,
        )
    };
    let mut row = row()
        .key("end-footer")
        .enter_in_instant()
        .transition(rune::Transition::none())
        .w_full()
        .h(34.0)
        .gap(10.0)
        .items_center()
        .justify_center()
        .child(
            text(label)
                .font(type_::MONO_CAPTION)
                .color(theme.text_secondary),
        );
    if retry {
        row = row.child(action_chip("retry-more", "retry", false, theme, |s| {
            s.retry_after_error()
        }));
    } else if !shell.grid.searching && !shell.grid.more_loading && model.has_more() {
        row = row.child(action_chip("load-more", "load more", false, theme, |s| {
            s.request_more()
        }));
    } else if shell.grid.guest_capped || model.at_guest_limit() {
        row = row.child(action_chip("sign-in", "settings", false, theme, |s| {
            s.open_settings()
        }));
    }
    Some(row)
}
