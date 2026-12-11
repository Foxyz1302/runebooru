//! Detail copy menu: the floating card Ctrl+C (video) / Ctrl+Shift+C
//! opens instead of copying directly (see `state::shortcuts`).
//!
//! Anchoring: bottom-centre of the safe content rect, above the video
//! control strip (72 px) on video posts — thumb-reachable on Android,
//! under the pointer on desktop, and clear of the seek bar it must not
//! cover while deciding. The sheet's scrim pattern carries it: a dimmed
//! full-window scrim whose tap closes, an empty drag handler so gestures
//! never page/dismiss behind it, and the card above. Keyboard selection
//! is app state (`detail.copy_menu.selected`), not Rune focus, so the
//! text-focus guards never fight it.

use rune::tok::{self, type_};
use rune::{Color, El, Tx, col, el, row, text};

use crate::state::{CopyMenuItem, Shell};
use crate::view::controls::{icon_text, icons};

const ROW_H: f32 = 44.0;
const TITLE_H: f32 = 26.0;
const PAD: f32 = 8.0;
const GAP: f32 = 2.0;
/// Card width cap: a centred column, never wider than the content minus
/// the usual 12 px sheet margins on phones.
const MAX_CARD_W: f32 = 360.0;

/// The card's height in the same arithmetic the column lays out with:
/// padding, title row, then one gap before each row.
fn card_height(items: usize) -> f32 {
    PAD * 2.0 + TITLE_H + (items as f32) * (GAP + ROW_H)
}

/// The rendered copy-menu layer (scrim + card), or `None` when closed.
pub(crate) fn copy_menu_layer(shell: &Shell, theme: &tok::Theme, safe: [f32; 4]) -> Option<El> {
    let menu = shell.detail.copy_menu.as_ref()?;
    let items = shell.current_copy_items()?;
    let [safe_top, safe_right, safe_bottom, safe_left] = safe;
    let content_width = (shell.detail.width - safe_left - safe_right).max(1.0);
    let content_height = (shell.detail.height - safe_top - safe_bottom).max(1.0);
    let card_w = MAX_CARD_W.min((content_width - 24.0).max(120.0));
    let card_h = card_height(items.len());
    let x = safe_left + ((content_width - card_w) / 2.0).max(0.0);
    // Above the video control strip on video posts; 12 px off the bottom
    // safe edge otherwise (the same margin the sheet keeps).
    let bottom_space = if shell.current_post_is_video() {
        84.0
    } else {
        12.0
    };
    let y = (safe_top + content_height - bottom_space - card_h).max(safe_top + 12.0);
    let selected = menu.selected.min(items.len().saturating_sub(1));

    let mut card = col()
        .key("copy-menu")
        .role("dialog")
        .label("Copy options")
        .absolute(x, y)
        .w(card_w)
        .padding(PAD)
        .gap(GAP)
        .radius(16.0)
        .fill(theme.card)
        .shadow(-2.0, 16.0, Color::BLACK.alpha(0.35))
        .transition(rune::Transition::opacity())
        .on_drag(|_: &mut Shell, _: &mut rune::Drag, _: &mut Tx| {})
        .child(
            row()
                .key("copy-menu-title")
                .w_full()
                .h(TITLE_H)
                .px(10.0)
                .gap(8.0)
                .items_center()
                .child(icon_text(icons::COPY, 16.0, theme.text_secondary))
                .child(
                    text("Copy")
                        .font(type_::LABEL)
                        .color(theme.text_secondary)
                        .grow(1.0)
                        .a11y_hidden(),
                ),
        );
    for (index, item) in items.iter().enumerate() {
        card = card.child(menu_row(item, index, index == selected, theme));
    }

    let scrim = el()
        .key("copy-menu-scrim")
        .role("button")
        .label("Close copy menu")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .fill(Color::BLACK.alpha(0.45))
        .on_press(|s: &mut Shell| s.close_copy_menu())
        .on_drag(|_: &mut Shell, _: &mut rune::Drag, _: &mut Tx| {});
    Some(
        el().key("copy-menu-root")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .child(scrim)
            .child(card),
    )
}

fn menu_row(item: &CopyMenuItem, index: usize, selected: bool, theme: &tok::Theme) -> El {
    let ink = if item.enabled {
        theme.text
    } else {
        theme.text_secondary
    };
    let action = item.action;
    let mut row_el = row()
        .key(format!("copy-menu-row-{index}"))
        .w_full()
        .h(ROW_H)
        .px(10.0)
        .gap(10.0)
        .items_center()
        .radius(10.0)
        .role("button")
        .label(item.label)
        .fill(if selected && item.enabled {
            theme.control_track
        } else {
            Color::TRANSPARENT
        })
        .child(icon_text(item.icon, 17.0, ink))
        .child(
            text(item.label)
                .font(type_::LABEL)
                .color(ink)
                .grow(1.0)
                .truncate()
                .a11y_hidden(),
        );
    if let Some(hint) = &item.hint {
        row_el = row_el.child(
            text(hint.clone())
                .font(type_::MONO_CAPTION)
                .color(theme.text_secondary)
                .a11y_hidden(),
        );
    }
    if item.enabled {
        row_el = row_el
            .cursor(rune::Cursor::Pointer)
            .on_press(move |s: &mut Shell, tx: &mut Tx| {
                let _ = s.apply_copy_action(action, tx);
            });
        if !selected {
            row_el = row_el.hover(theme.text.alpha(0.10));
        }
    }
    row_el
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::shortcuts::CopyAction;

    #[test]
    fn card_height_matches_the_column_arithmetic() {
        assert_eq!(card_height(0), PAD * 2.0 + TITLE_H);
        assert_eq!(card_height(5), PAD * 2.0 + TITLE_H + 5.0 * (GAP + ROW_H));
    }

    #[test]
    fn every_action_has_a_row_treatment() {
        // Row construction is pure El building; just prove each action
        // renders (disabled rows included) without panicking.
        let theme = tok::theme(true);
        for action in [
            CopyAction::ImagePng,
            CopyAction::OriginalFile,
            CopyAction::VideoFile,
            CopyAction::FramePng,
            CopyAction::FileUrl,
            CopyAction::PostLink,
            CopyAction::SourceUrl,
        ] {
            let item = CopyMenuItem {
                action,
                label: "x",
                icon: icons::LINK,
                hint: Some("hint".to_owned()),
                enabled: false,
            };
            let _ = menu_row(&item, 0, false, &theme);
            let _ = menu_row(&item, 0, true, &theme);
        }
    }
}
