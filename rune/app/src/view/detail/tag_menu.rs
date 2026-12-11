//! Tag-chip menu: the small action card a long-press / right-click on a
//! sheet tag chip opens (see `state::tag_menu` for the actions).
//!
//! Anchoring and scrim mirror the copy menu (`copy_menu.rs`): a dimmed
//! full-window scrim whose tap closes, an empty drag handler so gestures
//! never page/dismiss/scroll behind it, and a bottom-centre card above
//! the video control strip on video posts. It only renders while the
//! sheet is up (the menu belongs to the sheet's chips) and mounts above
//! the sheet in `detail_view`. Keyboard selection is app state
//! (`detail.tag_menu.selected`), not Rune focus, so the text-focus
//! guards never fight it.

use rune::tok::{self, type_};
use rune::{Color, El, Tx, col, el, row, text};

use crate::state::{Shell, TagMenuAction, TagMenuItem};
use crate::view::controls::{icon_text, icons};

const ROW_H: f32 = 44.0;
const TITLE_H: f32 = 26.0;
const PAD: f32 = 8.0;
const GAP: f32 = 2.0;
/// Card width cap: a centred column, never wider than the content minus
/// the usual 12 px sheet margins on phones (same cap as the copy menu).
const MAX_CARD_W: f32 = 360.0;

/// The card's height in the same arithmetic the column lays out with:
/// padding, title row, then one gap before each row.
fn card_height(items: usize) -> f32 {
    PAD * 2.0 + TITLE_H + (items as f32) * (GAP + ROW_H)
}

/// The rendered tag-menu layer (scrim + card), or `None` when closed.
pub(crate) fn tag_menu_layer(shell: &Shell, theme: &tok::Theme, safe: [f32; 4]) -> Option<El> {
    let menu = shell.detail.tag_menu.as_ref()?;
    if !shell.detail.sheet {
        return None;
    }
    let items = shell.current_tag_items()?;
    let [safe_top, safe_right, safe_bottom, safe_left] = safe;
    let content_width = (shell.detail.width - safe_left - safe_right).max(1.0);
    let content_height = (shell.detail.height - safe_top - safe_bottom).max(1.0);
    let card_w = MAX_CARD_W.min((content_width - 24.0).max(120.0));
    let card_h = card_height(items.len());
    let x = safe_left + ((content_width - card_w) / 2.0).max(0.0);
    // Above the video control strip on video posts; 12 px off the bottom
    // safe edge otherwise (the copy menu's anchor).
    let bottom_space = if shell.current_post_is_video() {
        84.0
    } else {
        12.0
    };
    let y = (safe_top + content_height - bottom_space - card_h).max(safe_top + 12.0);
    let selected = menu.selected.min(items.len().saturating_sub(1));

    let mut card = col()
        .key("tag-menu")
        .role("dialog")
        .label("Tag options")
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
                .key("tag-menu-title")
                .w_full()
                .h(TITLE_H)
                .px(10.0)
                .gap(8.0)
                .items_center()
                .child(icon_text(icons::TAG, 16.0, theme.text_secondary))
                .child(
                    text(menu.tag.clone())
                        .font(type_::LABEL)
                        .color(theme.text_secondary)
                        .grow(1.0)
                        .truncate()
                        .a11y_hidden(),
                ),
        );
    for (index, item) in items.iter().enumerate() {
        card = card.child(menu_row(item, index, index == selected, theme));
    }

    let scrim = el()
        .key("tag-menu-scrim")
        .role("button")
        .label("Close tag menu")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .fill(Color::BLACK.alpha(0.45))
        .on_press(|s: &mut Shell| s.close_tag_menu())
        .on_drag(|_: &mut Shell, _: &mut rune::Drag, _: &mut Tx| {});
    Some(
        el().key("tag-menu-root")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .child(scrim)
            .child(card),
    )
}

fn menu_row(item: &TagMenuItem, index: usize, selected: bool, theme: &tok::Theme) -> El {
    let glyph = match item.action {
        TagMenuAction::Add => icons::SEARCH,
        TagMenuAction::Exclude => icons::CLOSE,
        TagMenuAction::Copy => icons::COPY,
    };
    let action = item.action;
    let mut row_el = row()
        .key(format!("tag-menu-row-{index}"))
        .w_full()
        .h(ROW_H)
        .px(10.0)
        .gap(10.0)
        .items_center()
        .radius(10.0)
        .role("button")
        .label(item.label)
        .fill(if selected {
            theme.control_track
        } else {
            Color::TRANSPARENT
        })
        .cursor(rune::Cursor::Pointer)
        .on_press(move |s: &mut Shell, tx: &mut Tx| {
            let _ = s.apply_tag_menu_action(action, tx);
        })
        .child(icon_text(glyph, 17.0, theme.text))
        .child(
            text(item.label)
                .font(type_::LABEL)
                .color(theme.text)
                .grow(1.0)
                .truncate()
                .a11y_hidden(),
        );
    if !selected {
        row_el = row_el.hover(theme.text.alpha(0.10));
    }
    row_el
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn card_height_matches_the_column_arithmetic() {
        assert_eq!(card_height(0), PAD * 2.0 + TITLE_H);
        assert_eq!(card_height(3), PAD * 2.0 + TITLE_H + 3.0 * (GAP + ROW_H));
    }

    #[test]
    fn every_action_has_a_row_treatment() {
        // Row construction is pure El building; just prove each action
        // renders without panicking.
        let theme = tok::theme(true);
        for action in [
            TagMenuAction::Add,
            TagMenuAction::Exclude,
            TagMenuAction::Copy,
        ] {
            let item = TagMenuItem { action, label: "x" };
            let _ = menu_row(&item, 0, false, &theme);
            let _ = menu_row(&item, 0, true, &theme);
        }
    }
}
