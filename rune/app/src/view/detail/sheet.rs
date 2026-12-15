//! Detail facts and tag sheet, with the source link.

use leafbooru_core::models::{Post, Tag, TagKind};
use rune::tok::{self, type_};
use rune::{Curve, Drag, Easing, El, Phase, ScrollPos, ScrollSpec, Transition, Tx, col, el, row, text};

use crate::state::Shell;
use crate::util::format::{compact_duration, format_bytes};
use crate::view::controls::frost_blur;

/// Frosted glass on the sheet panel only: it blurs the dimmed media the
/// scrim (drawn first, plain) already darkened. σ20 with the shared
/// vibrancy chain (`controls::frost_blur`) — the sheet is the largest
/// frosted surface, so it takes the deepest melt; σ20 crosses one
/// pyramid level past σ16 on both scales (9 passes desktop / 11 at phone
/// scale 2.4 instead of 7 / 9), but the added passes run at the deepest
/// mip (region/16+ texels), i.e. fixed overhead over negligible texel
/// work. Under reduced transparency the blur is skipped and the
/// translucent fill draws alone. The σ20 blur applies whenever the
/// global frosted-glass toggle is on, including while the sheet scrolls
/// (owner preference, 2026-12-11): re-blurring per scroll frame measured
/// ~34 ms plain vs 40-42 ms frosted on sheet scroll, and a σ→0-while-
/// moving gate saved that ~6 ms at the cost of the frost visibly
/// popping out and back on every scroll — the owner accepts the delta
/// for consistent frost. The gate that did this is gone; the toggle
/// (σ→0 everywhere) is the only off switch.
const SHEET_BLUR_SIGMA: f32 = 20.0;

/// Release speed (finger, pt/s) above which a sheet drag flings: the
/// panel handler glides to `offset - velocity × SHEET_DRAG_FLING_SECS`.
const SHEET_DRAG_MIN_FLING_VY: f32 = 60.0;
const SHEET_DRAG_FLING_SECS: f32 = 0.22;
const SHEET_FILL_ALPHA: f32 = 0.72;

/// Presence travel for the sheet: it enters from this far below its rest
/// place (and exits back there), fading with the travel. 200 ms in /
/// 180 ms out ease curves below match the grid-content motion language.
const SHEET_SLIDE_PT: f32 = 32.0;
const SHEET_ENTER_SECS: f32 = 0.20;
const SHEET_EXIT_SECS: f32 = 0.18;

/// The sheet panel's presence transition. Normal motion slides up from
/// below while fading in (and reverses on close); reduced motion is the
/// plain fade only. Rune also collapses spatial presence tracks under
/// reduced motion, so the travel never plays there either way.
fn sheet_transition(reduced_motion: bool) -> Transition {
    if reduced_motion {
        Transition::opacity()
    } else {
        Transition::offset(0.0, SHEET_SLIDE_PT).combined(Transition::opacity())
    }
}

/// Sheet height for a content height: 62% of the window, clamped so the
/// card always leaves a strip of media visible above it.
pub(crate) fn sheet_height(content_height: f32) -> f32 {
    (content_height * 0.62).min((content_height - 24.0).max(160.0))
}

/// Fact columns for a sheet inner width (after padding). Phone widths
/// keep the original 2-column facts; wider sheets fan facts across the
/// width instead of leaving the right half empty. Tags no longer take
/// columns: they flow as wrapping chips at every width.
pub(crate) fn sheet_fact_columns(inner_width: f32) -> usize {
    if inner_width >= 980.0 {
        4
    } else if inner_width >= 640.0 {
        3
    } else {
        2
    }
}

/// Panel drag-to-scroll, the mouse/claimed half of sheet scrolling.
///
/// Why the panel needs this at all: Rune picks a press's target as the
/// topmost element under the point that takes primary input. The panel
/// itself took none, so a press on a gap, a text row or padding fell
/// through the handlerless panel to the full-window scrim sibling below
/// it — whose empty `on_drag` claimed the gesture (a swipe there did
/// nothing, and even a tap closed the sheet). Only presses landing on
/// chips (which carry `on_press`) scrolled, via Rune's native touch pan.
/// Giving the panel an `on_drag` makes it a primary target everywhere
/// inside the sheet, so no press starting in the panel can reach the
/// scrim (or the pager behind it) again.
///
/// The two axis hints split the remaining cases by modality:
/// - `.touch_drag_axis(true)` (panel drags horizontally on touch only):
///   a vertical finger leaving touch slop does NOT enter this handler —
///   Rune pans the sheet's own scroll viewport natively instead
///   (momentum, rubber-band and all), and this handler only hears the
///   resulting cancelled `Up`, which it ignores below. A horizontal
///   finger enters `Mode::Drag` here and scrolls nothing vertical,
///   exactly as the scrim's empty drag behaved before.
/// - No `claims_drag_axis`: a vertical touch starting on a chip pans
///   native too (unified with gap starts — the claim used to divert
///   chip-start touches into this handler's hard-clamped instant
///   scroll, a second, laggier-feeling scroll behaviour with no
///   rubber band). The cost is desktop-only: a mouse drag starting on
///   a chip scrolls nothing (mouse cannot native-pan; the wheel and
///   gap-start drags still do). Mouse drags never pan a Rune scroll
///   viewport on their own, so mouse drags from gaps live or die by
///   this handler.
/// /// `Down` stashes the sheet offset in the drag scratch; `Move` tracks
/// the finger 1:1 via instant scroll (an animated request would lag the
/// drag, as in the grid's drag-to-scroll); a clean `Up` released at
/// speed glides on by `velocity × SHEET_DRAG_FLING_SECS` (clamped by
/// Rune). Taps never reach a `Move`, so a tap on a chip still pushes
/// its search and a touch hold still opens the tag menu — a pan
/// needs travel, and long-press needs stillness.
fn sheet_drag_scroll(offset: &std::rc::Rc<std::cell::Cell<f32>>, drag: &mut Drag, tx: &mut Tx) {
    match drag.phase {
        Phase::Down => drag.data = offset.get(),
        Phase::Move => {
            let target = drag.data - drag.dy;
            tx.scroll_to_instant("detail-sheet", 0.0, target);
        }
        Phase::Up => {
            if drag.cancelled() {
                return;
            }
            let vy = drag.velocity()[1];
            if vy.abs() > SHEET_DRAG_MIN_FLING_VY {
                let target = offset.get() - vy * SHEET_DRAG_FLING_SECS;
                tx.scroll_to("detail-sheet", 0.0, target);
            }
        }
    }
}

pub(crate) fn detail_sheet(
    shell: &Shell,
    theme: &tok::Theme,
    safe: [f32; 4],
) -> Option<(El, El)> {
    let post = shell.model()?.post_at(shell.detail.index)?;
    let [safe_top, safe_right, safe_bottom, safe_left] = safe;
    let content_width = (shell.detail.width - safe_left - safe_right).max(1.0);
    let content_height = (shell.detail.height - safe_top - safe_bottom).max(1.0);
    let width = (content_width - 24.0).max(120.0);
    let height = sheet_height(content_height);
    let inner_width = (width - 32.0).max(1.0);
    let fact_cols = sheet_fact_columns(inner_width);
    // No scroll frost gate: σ20 applies whenever the frosted-glass
    // toggle is on, even mid-scroll (see `SHEET_BLUR_SIGMA`).
    let frost_on = shell.frosted_glass();
    let opaque = shell.sheet_opaque();
    let sheet_offset = std::rc::Rc::clone(&shell.detail.sheet_offset);
    let sheet_drag_offset = std::rc::Rc::clone(&shell.detail.sheet_offset);
    let mut sheet = col()
        .key("detail-sheet")
        .absolute(safe_left + 12.0, safe_top + content_height - height - 12.0)
        .w(width)
        .h(height)
        .padding(16.0)
        .gap(8.0)
        .radius(16.0)
        .backdrop_blur(if opaque {
            rune::BackdropBlur::new(0.0)
        } else {
            frost_blur(frost_on, SHEET_BLUR_SIGMA)
        })
        .fill(if opaque {
            theme.card
        } else {
            theme.card.alpha(SHEET_FILL_ALPHA)
        })
        .shadow(-2.0, 16.0, rune::Color::BLACK.alpha(0.35))
        // Presence slide: up from below + fade on open, reverse on close.
        // Drag-to-close physics are the detail pager's, not this track's;
        // the sheet's own scroll/drag consumption is unchanged.
        .transition(sheet_transition(shell.ui.reduced_motion.get()))
        .transition_motion(
            Curve::tween(SHEET_ENTER_SECS, Easing::EASE_OUT),
            Curve::tween(SHEET_EXIT_SECS, Easing::EASE_IN),
        )
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        // Mouse drag-to-scroll from panel gaps (see below; touch pans native).
        .on_drag(move |_s: &mut Shell, drag: &mut Drag, tx: &mut Tx| {
            sheet_drag_scroll(&sheet_drag_offset, drag, tx)
        })
        .touch_drag_axis(true)
        .on_scroll_offset(move |pos: ScrollPos| {
            // No `&mut Shell`/`Tx` here: record the offset for the drag
            // handler's next `Down`, mirroring the grid scroll callback.
            if (pos.offset[1] - sheet_offset.get()).abs() > 0.01 {
                sheet_offset.set(pos.offset[1]);
            }
        })
        .child(
            row()
                .w_full()
                .justify_center()
                .child(
                    el().key("sheet-handle")
                        .w(36.0)
                        .h(4.0)
                        .radius(2.0)
                        .fill(theme.separator),
                ),
        )
        .child(text("facts").font(type_::LABEL).color(theme.text_secondary));
    let rows = fact_rows(&post);
    let mut facts = col().key("detail-facts").w_full().gap(10.0);
    for pair in rows.chunks(fact_cols) {
        let mut cells = row().w_full().gap(16.0);
        for (id, label, value) in pair {
            cells = cells.child(fact_row(id, label, value.clone(), theme));
        }
        facts = facts.child(cells);
    }
    sheet = sheet.child(facts).child(
        el().key("sheet-divider")
            .w_full()
            .h(1.0)
            .fill(theme.separator),
    );
    if let Some(url) = post.post_url.clone() {
        sheet = sheet.child(
            el().key("detail-source")
                .role("link")
                .label("Open source page")
                .focusable(true)
                .h(28.0)
                .px(10.0)
                .center()
                .radius(7.0)
                .fill(theme.control_track)
                .cursor(rune::Cursor::Pointer)
                .on_press(move |_s: &mut Shell, tx: &mut Tx| {
                    let _ = tx.open_url(&url);
                })
                .child(text("open source").font(type_::LABEL).color(theme.text)),
        );
    }
    sheet = sheet.child(
        row()
            .w_full()
            .justify_between()
            .items_center()
            .pt(4.0)
            .child(text("tags").font(type_::TITLE).color(theme.text))
            .child(
                text(format!("{}", post.tags.len()))
                    .font(type_::MONO_CAPTION)
                    .color(theme.text_secondary),
            ),
    );
    // Tags flow as chips in a wrapping row per group (Flutter's
    // `Wrap(spacing: 6, runSpacing: 6)`), at every width: Rune's
    // `flex_wrap` packs the shrink-to-content chips into lines and
    // breaks before one that would cross the sheet's inner width, so no
    // manual text measuring is needed here.
    let groups = tag_groups(&post);
    let mut index = 0usize;
    for (kind, tags) in &groups {
        sheet = sheet.child(tag_header(*kind, theme));
        let mut chips = row()
            .key(format!(
                "detail-tag-chips-{}",
                kind_label(*kind).to_ascii_lowercase()
            ))
            .w_full()
            .flex_wrap()
            .gaps(6.0, 6.0);
        for tag in tags {
            chips = chips.child(tag_chip(tag, index, theme, inner_width, opaque));
            index += 1;
        }
        sheet = sheet.child(chips);
    }
    // Dimmed scrim behind the card: tap closes the sheet, and its empty
    // drag handler keeps sheet-area drags from paging/dismissing behind.
    let scrim = el()
        .key("detail-sheet-scrim")
        .role("button")
        .label("Close details")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .fill(rune::Color::BLACK.alpha(0.45))
        // The scrim keeps its plain fade, timed with the panel's slide so
        // both finish together.
        .transition(Transition::opacity())
        .transition_opacity_motion(
            Curve::tween(SHEET_ENTER_SECS, Easing::EASE_OUT),
            Curve::tween(SHEET_EXIT_SECS, Easing::EASE_IN),
        )
        .on_press(|s: &mut Shell| {
            s.detail.sheet = false;
            s.detail.tag_menu = None;
        })
        .on_drag(|_: &mut Shell, _: &mut rune::Drag, _: &mut Tx| {});
    // No wrapper element around the pair: a wrapper mounting with the sheet
    // plays the default presence fade itself, and an ancestor below full
    // opacity is a Backdrop Root — the panel's blur then samples only what
    // the wrapper's layer has drawn (nothing), so frost pops in only when
    // the enter lands. Scrim and panel mount as siblings under the detail
    // root instead; each carries its own timed transition.
    Some((scrim, sheet))
}

fn tag_header(kind: TagKind, theme: &tok::Theme) -> El {
    text(kind_label(kind))
        .font(type_::MONO_CAPTION)
        .color(theme.text_secondary)
        .pt(6.0)
}

/// One tag chip, sized by its text (Flutter's `_TagChip` look adapted to
/// the theme): kind-colour dot, tint fill and border in the kind colour
/// at Flutter's alphas, the proportional-font name, and the post count
/// inside the chip when the source reports one. Tap pushes the tag as a
/// new search frame (unchanged stack behaviour); long-press (touch /
/// mouse hold) and secondary-press (right-click) open the tag menu —
/// Rune's hold claims the touch at its 0.5 s threshold and suppresses
/// the tap, so a hold never scrolls the sheet or searches by accident.
/// `max_w` is the sheet's inner width: a very long tag caps there and
/// its name truncates instead of overflowing the row.
fn tag_chip(tag: &Tag, index: usize, theme: &tok::Theme, max_w: f32, opaque: bool) -> El {
    let color = kind_color(tag.kind);
    let name = tag.name.clone();
    let long_name = tag.name.clone();
    let secondary_name = tag.name.clone();
    let mut chip = row()
        .key(format!("tag-chip-{index}"))
        .h(30.0)
        .px(10.0)
        .gap(6.0)
        .items_center()
        .radius(6.0)
        .fill(if opaque {
            theme.control_track
        } else {
            color.alpha(0.14)
        })
        .border(
            1.0,
            if opaque {
                color
            } else {
                color.alpha(0.40)
            },
        )
        .role("button")
        .label(format!("search {name}"))
        .cursor(rune::Cursor::Pointer)
        .max_w(max_w)
        .on_press(move |s: &mut Shell| {
            s.query.text = name.clone();
            s.push_search(name.clone());
        })
        .on_long_press(move |s: &mut Shell, _press, _tx| {
            s.open_tag_menu(long_name.clone());
        })
        .on_secondary_press(move |s: &mut Shell, _press, _tx| {
            s.open_tag_menu(secondary_name.clone());
        })
        .press(color.alpha(0.24))
        .child(el().size(7.0, 7.0).radius(2.0).fill(color).a11y_hidden())
        .child(
            text(tag.name.clone())
                .font(type_::LABEL)
                .color(theme.text)
                .truncate(),
        );
    #[cfg(not(target_os = "android"))]
    {
        chip = chip.hover(color.alpha(0.24));
    }
    // Some sources report every count as 0; a chip of misleading zeroes
    // is worse than no count at all, so zero counts stay hidden.
    if tag.count > 0 {
        chip = chip.child(
            text(format!("{}", tag.count))
                .font(type_::MONO_CAPTION)
                .color(color.alpha(0.85)),
        );
    }
    chip
}

/// Ordered tags (the first 60, as before) grouped by kind, in group
/// order, each group sorted by count descending. The sort is stable, so
/// equal counts (including a source's all-zero counts) keep their
/// source order. Empty names never render a chip (Flutter's grouping
/// skips them too).
fn tag_groups(post: &Post) -> Vec<(TagKind, Vec<&Tag>)> {
    let mut groups: Vec<(TagKind, Vec<&Tag>)> = Vec::new();
    for tag in ordered_tags(post)
        .into_iter()
        .filter(|tag| !tag.name.is_empty())
        .take(60)
    {
        match groups.last_mut() {
            Some((kind, tags)) if *kind == tag.kind => tags.push(tag),
            _ => groups.push((tag.kind, vec![tag])),
        }
    }
    for (_, tags) in &mut groups {
        tags.sort_by(|a, b| b.count.cmp(&a.count));
    }
    groups
}

fn kind_label(kind: TagKind) -> &'static str {
    match kind {
        TagKind::Artist => "ARTIST",
        TagKind::Copyright => "COPYRIGHT",
        TagKind::Character => "CHARACTER",
        TagKind::General => "GENERAL",
        TagKind::Meta => "META",
    }
}

fn kind_color(kind: TagKind) -> rune::Color {
    use crate::view::controls::rgba;
    rgba(
        match kind {
            TagKind::Artist => 0xffb4ab,
            TagKind::Copyright => 0x8e24aa,
            TagKind::Character => 0x43a047,
            TagKind::General => 0x1e88e5,
            TagKind::Meta => 0xffa000,
        },
        1.0,
    )
}

fn fact_rows(post: &Post) -> Vec<(&'static str, &'static str, String)> {
    let mut rows = vec![
        ("score", "score", post.score.to_string()),
        (
            "dimensions",
            "dimensions",
            format!("{} × {}", post.width, post.height),
        ),
    ];
    if let Some(size) = post.file_size {
        rows.push(("file", "file", format_bytes(size)));
    }
    if let Some(extension) = non_empty(post.extension.as_deref()) {
        rows.push(("ext", "ext", extension.to_owned()));
    }
    if let Some(rating) = non_empty(post.rating.as_deref()) {
        rows.push(("rating", "rating", rating_label(rating)));
    }
    if let Some(duration) = post.duration_ms {
        rows.push(("length", "length", compact_duration(duration)));
    }
    if let Some(uploader) = non_empty(post.uploader.as_deref()) {
        rows.push(("uploader", "uploader", uploader.to_owned()));
    }
    if let Some(created) = non_empty(post.created_at.as_deref()) {
        let date: String = created.chars().take(10).collect();
        if !date.is_empty() {
            rows.push(("created", "created", date));
        }
    }
    rows
}

fn fact_row(id: &str, label: &str, value: String, theme: &tok::Theme) -> El {
    col()
        .key(format!("fact-{id}"))
        .role("group")
        .label(format!("{label} {value}"))
        .grow(1.0)
        .gap(1.0)
        .child(
            text(label.to_owned())
                .font(type_::MONO_CAPTION)
                .color(theme.text_secondary)
                .a11y_hidden(),
        )
        .child(
            text(value)
                .font(type_::LABEL)
                .color(theme.text)
                .truncate()
                .a11y_hidden(),
        )
}

fn ordered_tags(post: &Post) -> Vec<&Tag> {
    let mut ordered = Vec::with_capacity(post.tags.len());
    for kind in TagKind::group_order() {
        ordered.extend(post.tags.iter().filter(|tag| tag.kind == kind));
    }
    ordered
}

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.filter(|text| !text.is_empty())
}

fn rating_label(rating: &str) -> String {
    match rating.to_ascii_lowercase().as_str() {
        "s" => "safe".to_owned(),
        "q" => "questionable".to_owned(),
        "e" => "explicit".to_owned(),
        other => other.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use leafbooru_core::models::Post;
    use rune::{Env, Runtime};
    use serde_json::Value;

    use crate::state::Shell;
    use crate::tests::TestEnv;
    use crate::view::view;

    use super::fact_rows;

    fn frame(rt: &mut Runtime<Shell>, count: usize) {
        for _ in 0..count {
            rt.frame(1.0 / 60.0);
        }
    }

    fn find_a11y<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
        if v["key"] == key {
            return Some(v);
        }
        v["children"]
            .as_array()?
            .iter()
            .find_map(|child| find_a11y(child, key))
    }

    fn fact<'a>(tree: &'a Value, id: &str) -> &'a Value {
        find_a11y(tree, &format!("fact-{id}"))
            .unwrap_or_else(|| panic!("fact-{id} is in the accessibility tree"))
    }

    #[test]
    fn fact_sheet_shows_metadata() {
        let env = TestEnv::new("fact-sheet");
        let mut shell = env.shell_with_posts(20);
        shell.open_detail(0);
        shell.detail.sheet = true;
        shell.detail.width = 1280.0;
        shell.detail.height = 800.0;
        let post = shell
            .model()
            .and_then(|model| model.post_at(0))
            .expect("fixture post");
        let mut rt = Runtime::new(shell, view, (1280.0, 800.0), Env::new(true, 1.0));
        frame(&mut rt, 2);

        let tree = rt.accessibility_json();
        assert!(
            find_a11y(&tree, "detail-sheet").is_some(),
            "the sheet is mounted"
        );
        assert_eq!(
            fact(&tree, "score")["name"],
            format!("score {}", post.score)
        );
        assert_eq!(
            fact(&tree, "dimensions")["name"],
            format!("dimensions {} × {}", post.width, post.height)
        );
        assert_eq!(fact(&tree, "file")["name"], "file 12.1 KB");
        assert_eq!(
            fact(&tree, "ext")["name"],
            format!("ext {}", post.extension.as_deref().unwrap_or("png"))
        );
        assert_eq!(fact(&tree, "rating")["name"], "rating safe");
        assert_eq!(fact(&tree, "uploader")["name"], "uploader fixture");
        assert_eq!(fact(&tree, "created")["name"], "created 2026-01-01");
        assert!(
            find_a11y(&tree, "fact-length").is_none(),
            "an image has no duration row"
        );

        let mut video = post;
        video.duration_ms = Some(3_000);
        let rows = fact_rows(&video);
        assert!(
            rows.iter()
                .any(|(id, _, value)| *id == "length" && value == "0:03"),
            "a video gets a duration row: {rows:?}"
        );
    }

    #[test]
    fn tags_follow_group_order() {
        let env = TestEnv::new("tag-order");
        let shell = env.shell_with_posts(20);
        let post = shell
            .model()
            .and_then(|model| model.post_at(0))
            .expect("fixture post");
        let tags = super::ordered_tags(&post);
        let ranks: Vec<usize> = tags
            .iter()
            .map(|tag| {
                leafbooru_core::models::TagKind::group_order()
                    .iter()
                    .position(|kind| *kind == tag.kind)
                    .expect("tag kind is in the group order")
            })
            .collect();
        assert!(
            ranks.windows(2).all(|pair| pair[0] <= pair[1]),
            "tags keep their groups together: {ranks:?}"
        );
        assert_eq!(tags.len(), post.tags.len(), "every tag is kept");
    }

    fn presented(rt: &Runtime<Shell>, key: &str) -> [f32; 4] {
        rt.presented(key)
            .unwrap_or_else(|| panic!("{key} is mounted"))
            .0
    }

    #[test]
    fn sheet_fact_columns_follow_inner_width() {
        assert_eq!(super::sheet_fact_columns(320.0), 2, "phone: unchanged");
        assert_eq!(super::sheet_fact_columns(639.0), 2);
        assert_eq!(super::sheet_fact_columns(640.0), 3);
        assert_eq!(super::sheet_fact_columns(979.0), 3);
        assert_eq!(super::sheet_fact_columns(980.0), 4);
        assert_eq!(super::sheet_fact_columns(1600.0), 4);
    }

    #[test]
    fn sheet_transition_slides_normally_and_fades_only_when_reduced() {
        assert_eq!(
            super::sheet_transition(true),
            rune::Transition::opacity(),
            "reduced motion: plain fade, no travel"
        );
        assert_eq!(
            super::sheet_transition(false),
            rune::Transition::offset(0.0, super::SHEET_SLIDE_PT)
                .combined(rune::Transition::opacity()),
            "normal motion: up from below with a fade"
        );
    }

    #[test]
    fn tag_groups_sort_by_count_descending_stably() {
        use leafbooru_core::models::{Tag, TagKind};

        let env = TestEnv::new("tag-group-sort");
        let shell = env.shell_with_posts(20);
        let mut post: Post = shell
            .model()
            .and_then(|model| model.post_at(0))
            .expect("fixture post");
        let tag = |name: &str, kind: TagKind, count: u32| Tag {
            name: name.to_owned(),
            kind,
            count,
        };
        post.tags = vec![
            tag("gen_b", TagKind::General, 5),
            tag("gen_a", TagKind::General, 5),
            tag("gen_c", TagKind::General, 0),
            tag("gen_d", TagKind::General, 9),
            tag("gen_e", TagKind::General, 0),
            tag("artist_low", TagKind::Artist, 1),
            tag("artist_high", TagKind::Artist, 50),
            tag("", TagKind::Meta, 999),
        ];
        let groups = super::tag_groups(&post);
        let kinds: Vec<TagKind> = groups.iter().map(|(kind, _)| *kind).collect();
        assert_eq!(
            kinds,
            [TagKind::Artist, TagKind::General],
            "group order stands and the empty meta name is skipped: {kinds:?}"
        );
        let names = |kind: TagKind| -> Vec<&str> {
            groups
                .iter()
                .find(|(checked, _)| *checked == kind)
                .expect("group present")
                .1
                .iter()
                .map(|tag| tag.name.as_str())
                .collect()
        };
        assert_eq!(names(TagKind::Artist), ["artist_high", "artist_low"]);
        assert_eq!(
            names(TagKind::General),
            ["gen_d", "gen_b", "gen_a", "gen_c", "gen_e"],
            "count descending; equal counts (5s and 0s) keep source order"
        );
    }

    #[test]
    fn wide_sheet_fans_facts_and_flows_tag_chips() {
        let env = TestEnv::new("sheet-wide");
        let mut shell = env.shell_with_posts(20);
        shell.open_detail(0);
        shell.detail.sheet = true;
        shell.detail.width = 1600.0;
        shell.detail.height = 900.0;
        let mut rt = Runtime::new(shell, view, (1600.0, 900.0), Env::new(true, 1.0));
        frame(&mut rt, 3);

        let score = presented(&rt, "fact-score");
        let dimensions = presented(&rt, "fact-dimensions");
        let file = presented(&rt, "fact-file");
        let ext = presented(&rt, "fact-ext");
        assert!(
            (dimensions[1] - score[1]).abs() < 1.0
                && (file[1] - score[1]).abs() < 1.0
                && (ext[1] - score[1]).abs() < 1.0,
            "four facts share the first row at wide widths: {score:?} {dimensions:?} {file:?} {ext:?}"
        );
        assert!(
            score[0] < dimensions[0] && dimensions[0] < file[0] && file[0] < ext[0],
            "facts march across the row: {score:?} {dimensions:?} {file:?} {ext:?}"
        );
        let rating = presented(&rt, "fact-rating");
        assert!(
            rating[1] > score[1] + 5.0,
            "the fifth fact wraps: {rating:?}"
        );

        assert!(rt.find("detail-tag-columns").is_none(), "no tag column row");
        assert!(rt.find("detail-tag-col-0").is_none(), "no tag columns");
        assert!(
            rt.find("detail-tag-chips-artist").is_some(),
            "the artist chips wrap element mounts"
        );
        // Chip indices follow group order then count-descending order:
        // 0 artist, 1 copyright, 2 character, 3-4 general, 5-6 meta
        // (synthetic 1000 before fixture 900).
        let sheet = presented(&rt, "detail-sheet");
        for index in 0..7 {
            let chip = presented(&rt, &format!("tag-chip-{index}"));
            assert!(
                chip[0] >= sheet[0] - 1.0 && chip[0] + chip[2] <= sheet[0] + sheet[2] + 1.0,
                "chip {index} stays inside the sheet: {chip:?} vs {sheet:?}"
            );
        }
        let artist = presented(&rt, "tag-chip-0");
        let copyright = presented(&rt, "tag-chip-1");
        let character = presented(&rt, "tag-chip-2");
        assert!(
            artist[1] < copyright[1] && copyright[1] < character[1],
            "groups stack vertically, header over chips: {artist:?} {copyright:?} {character:?}"
        );
        let gen_a = presented(&rt, "tag-chip-3");
        let gen_b = presented(&rt, "tag-chip-4");
        assert!(
            (gen_b[1] - gen_a[1]).abs() < 1.0 && gen_b[0] > gen_a[0] + 5.0,
            "both general chips share one wrap row at wide widths: {gen_a:?} {gen_b:?}"
        );
        let meta_a = presented(&rt, "tag-chip-5");
        let meta_b = presented(&rt, "tag-chip-6");
        assert!(
            (meta_b[1] - meta_a[1]).abs() < 1.0 && meta_b[0] > meta_a[0] + 5.0,
            "meta chips share one wrap row, highest count first: {meta_a:?} {meta_b:?}"
        );

        // Tag tap still pushes a search from the wide layout.
        rt.pointer_down(artist[0] + artist[2] / 2.0, artist[1] + artist[3] / 2.0);
        rt.pointer_up(artist[0] + artist[2] / 2.0, artist[1] + artist[3] / 2.0);
        frame(&mut rt, 3);
        assert_eq!(
            rt.state.query.text, "artist_01",
            "tapping the first wide tag searches it"
        );
        assert_eq!(
            rt.state.search_stack.len(),
            1,
            "a chip tap still pushes a frame (not a replace)"
        );
    }

    #[test]
    fn narrow_sheet_keeps_phone_facts_and_wraps_chips_inside_the_sheet() {
        let env = TestEnv::new("sheet-narrow");
        let mut shell = env.shell_with_posts(20);
        shell.open_detail(0);
        shell.detail.sheet = true;
        shell.detail.width = 390.0;
        shell.detail.height = 844.0;
        let mut rt = Runtime::new(shell, view, (390.0, 844.0), Env::new(true, 1.0));
        frame(&mut rt, 3);

        let score = presented(&rt, "fact-score");
        let dimensions = presented(&rt, "fact-dimensions");
        let file = presented(&rt, "fact-file");
        assert!(
            (dimensions[1] - score[1]).abs() < 1.0 && file[1] > score[1] + 5.0,
            "phone facts stay two-per-row: {score:?} {dimensions:?} {file:?}"
        );
        assert!(
            rt.find("detail-tag-columns").is_none(),
            "no tag column row at phone width"
        );
        let sheet = presented(&rt, "detail-sheet");
        for index in 0..7 {
            let chip = presented(&rt, &format!("tag-chip-{index}"));
            assert!(
                chip[0] >= sheet[0] - 1.0 && chip[0] + chip[2] <= sheet[0] + sheet[2] + 1.0,
                "chip {index} stays inside the sheet at phone width: {chip:?} vs {sheet:?}"
            );
        }
        let artist = presented(&rt, "tag-chip-0");
        let copyright = presented(&rt, "tag-chip-1");
        let character = presented(&rt, "tag-chip-2");
        assert!(
            artist[1] < copyright[1] && copyright[1] < character[1],
            "phone groups still stack: {artist:?} {copyright:?} {character:?}"
        );
        let gen_a = presented(&rt, "tag-chip-3");
        let gen_b = presented(&rt, "tag-chip-4");
        let same_row = (gen_b[1] - gen_a[1]).abs() < 1.0 && gen_b[0] > gen_a[0] + 5.0;
        let wrapped = gen_b[1] > gen_a[1] + 5.0 && gen_b[0] <= gen_a[0] + 1.0;
        assert!(
            same_row || wrapped,
            "the second general chip sits right of or below-left of the first: {gen_a:?} {gen_b:?}"
        );
    }

    #[test]
    fn chips_wrap_into_rows_and_cap_at_the_row_width() {
        use leafbooru_core::models::{Tag, TagKind};
        use rune::tok;

        fn stage(_shell: &Shell, _cx: &mut rune::Cx<Shell>) -> rune::El {
            let theme = tok::theme(true);
            let tag = |name: &str, count: u32| Tag {
                name: name.to_owned(),
                kind: TagKind::General,
                count,
            };
            rune::col().key("chip-wrap-stage").size(200.0, 300.0).child(
                rune::row()
                    .key("chip-wrap-row")
                    .w_full()
                    .flex_wrap()
                    .gaps(6.0, 6.0)
                    .child(super::tag_chip(
                        &tag("aaaa_long_tag", 500),
                        0,
                        &theme,
                        200.0,
                        false,
                    ))
                    .child(super::tag_chip(&tag("bbbb_tag", 400), 1, &theme, 200.0, false))
                    .child(super::tag_chip(&tag("cccc", 0), 2, &theme, 200.0, false))
                    .child(super::tag_chip(
                        &tag("dddddddddddddddddddddddddddd_long", 300),
                        3,
                        &theme,
                        200.0,
                        false,
                    )),
            )
        }

        let env = TestEnv::new("chip-wrap-stage");
        let shell = env.shell();
        let mut rt = Runtime::new(shell, stage, (200.0, 300.0), Env::new(true, 1.0));
        frame(&mut rt, 2);

        let first = presented(&rt, "tag-chip-0");
        let second = presented(&rt, "tag-chip-1");
        let third = presented(&rt, "tag-chip-2");
        let long = presented(&rt, "tag-chip-3");
        for (label, chip) in [
            ("first", first),
            ("second", second),
            ("third", third),
            ("long", long),
        ] {
            assert!(
                chip[0] >= -1.0 && chip[0] + chip[2] <= 201.0,
                "{label} chip fits the 200 pt row: {chip:?}"
            );
        }
        assert!(
            second[1] > first[1] + 5.0 && second[0] <= first[0] + 1.0,
            "the second chip wraps to the next row's left edge: {first:?} {second:?}"
        );
        assert!(
            (third[1] - second[1]).abs() < 1.0 && third[0] > second[0] + 5.0,
            "the small third chip fills the second row beside it: {second:?} {third:?}"
        );
        assert!(
            long[2] <= 200.0,
            "an over-long tag caps at the row width instead of overflowing: {long:?}"
        );
    }

    fn sheet_runtime(name: &str, width: f32, height: f32) -> (TestEnv, Runtime<Shell>) {
        let env = TestEnv::new(name);
        let mut shell = env.shell_with_posts(20);
        shell.open_detail(0);
        shell.detail.sheet = true;
        shell.detail.width = width;
        shell.detail.height = height;
        shell.grid.last_query = "foo".to_owned();
        shell.query.text = "foo".to_owned();
        let mut rt = Runtime::new(shell, view, (width, height), Env::new(true, 1.0));
        // Let the sheet's enter slide settle so chip rects are at rest.
        frame(&mut rt, 20);
        (env, rt)
    }

    #[test]
    fn touch_hold_on_a_chip_opens_the_tag_menu_without_tapping() {
        let (_env, mut rt) = sheet_runtime("sheet-long-press", 390.0, 844.0);
        let chip = presented(&rt, "tag-chip-0");
        let (x, y) = (chip[0] + chip[2] / 2.0, chip[1] + chip[3] / 2.0);

        rt.touch(1, rune::TouchPhase::Started, x, y, 0.0);
        rt.frame(0.7);
        let menu = rt
            .state
            .detail
            .tag_menu
            .clone()
            .expect("a touch hold opens the tag menu");
        assert_eq!(menu.tag, "artist_01", "the held chip's tag");
        assert!(rt.find("tag-menu").is_some(), "the menu card mounts");

        rt.touch(1, rune::TouchPhase::Ended, x, y, 0.75);
        frame(&mut rt, 3);
        assert_eq!(
            rt.state.query.text, "foo",
            "lifting after the hold does not tap-search the chip"
        );
        assert_eq!(rt.state.search_stack.len(), 0, "no push from a hold");
        assert_eq!(
            rt.state.page,
            crate::state::Page::Detail,
            "still in detail after the hold"
        );
    }

    #[test]
    fn right_click_on_a_chip_opens_the_tag_menu() {
        let (_env, mut rt) = sheet_runtime("sheet-secondary-press", 390.0, 844.0);
        let chip = presented(&rt, "tag-chip-0");
        let (x, y) = (chip[0] + chip[2] / 2.0, chip[1] + chip[3] / 2.0);

        rt.button_down(x, y, rune::PointerButton::Secondary);
        frame(&mut rt, 1);
        rt.button_up(x, y, rune::PointerButton::Secondary);
        frame(&mut rt, 2);

        let menu = rt
            .state
            .detail
            .tag_menu
            .clone()
            .expect("a right-click opens the tag menu");
        assert_eq!(menu.tag, "artist_01");
        assert_eq!(rt.state.query.text, "foo", "no search from a right-click");
        assert_eq!(rt.state.search_stack.len(), 0);
    }

    #[test]
    fn sheet_slides_up_on_open_and_fades_in_place_under_reduced_motion() {
        fn run(name: &str, reduced: bool) -> ([f32; 4], [f32; 4], f32) {
            let env = TestEnv::new(name);
            let mut shell = env.shell_with_posts(20);
            shell.open_detail(0);
            shell.detail.width = 1280.0;
            shell.detail.height = 800.0;
            let mut rt = Runtime::new(shell, view, (1280.0, 800.0), Env::new(true, 1.0));
            if reduced {
                rt.set_system_reduced_motion(true);
            }
            rt.frame(0.0);
            frame(&mut rt, 3);
            assert!(rt.find("detail-sheet").is_none(), "the sheet starts closed");

            // Open, let the enter finish, and record the settled rect.
            rt.update(|shell, tx| {
                shell.detail.sheet = true;
                tx.animated();
            });
            frame(&mut rt, 30);
            let settled = presented(&rt, "detail-sheet");

            // Close fully, reopen, and sample the first entering frame.
            rt.update(|shell, tx| {
                shell.detail.sheet = false;
                tx.animated();
            });
            frame(&mut rt, 30);
            rt.update(|shell, tx| {
                shell.detail.sheet = true;
                tx.animated();
            });
            rt.frame(0.0);
            let entering = presented(&rt, "detail-sheet");
            let opacity = rt
                .elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some("detail-sheet") && !e.exiting)
                .expect("the entering sheet is mounted")
                .opacity;
            drop(env);
            (settled, entering, opacity)
        }

        let (settled, entering, opacity) = run("sheet-slide", false);
        assert!(
            opacity < 0.99,
            "the entering sheet is still fading in: opacity {opacity}"
        );
        assert!(
            entering[1] > settled[1] + 10.0,
            "the entering sheet starts below its rest place: entering {entering:?} settled {settled:?}"
        );

        let (settled, entering, opacity) = run("sheet-slide-reduced", true);
        assert!(
            opacity < 0.99,
            "under reduced motion the sheet still fades in: opacity {opacity}"
        );
        assert!(
            (entering[1] - settled[1]).abs() < 2.0,
            "under reduced motion there is no slide travel: entering {entering:?} settled {settled:?}"
        );
    }

    #[test]
    fn sheet_keeps_its_blur_sigma_through_enter_and_exit() {
        // The panel's backdrop blur must be presented for the whole slide,
        // not only once the enter lands: a wrapper ancestor playing its own
        // default fade made the panel sample an empty layer mid-enter, so
        // frost popped in at rest. The panel (and scrim) now mount directly
        // under the detail root — pinned by their element paths.
        let env = TestEnv::new("sheet-frost-enter");
        let mut shell = env.shell_with_posts(20);
        shell.open_detail(0);
        shell.detail.width = 1280.0;
        shell.detail.height = 800.0;
        let mut rt = Runtime::new(shell, view, (1280.0, 800.0), Env::new(true, 1.0));
        rt.frame(0.0);
        frame(&mut rt, 3);

        let sheet_info = |rt: &Runtime<Shell>, exiting: bool| {
            rt.elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some("detail-sheet") && e.exiting == exiting)
                .expect("the sheet is mounted")
        };

        rt.update(|shell, tx| {
            shell.detail.sheet = true;
            tx.animated();
        });
        rt.frame(0.0);
        let entering = sheet_info(&rt, false);
        assert!(
            entering.opacity < 0.99,
            "the entering sheet is still fading in: opacity {}",
            entering.opacity
        );
        assert_eq!(
            entering.backdrop_blur, super::SHEET_BLUR_SIGMA,
            "the entering sheet presents its blur sigma from the first frame"
        );
        assert!(
            entering.path.ends_with("/detail-sheet")
                && !entering.path.contains("detail-sheet-root"),
            "the panel mounts directly under the detail root: {}",
            entering.path
        );
        let scrim = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("detail-sheet-scrim") && !e.exiting)
            .expect("the scrim is mounted");
        assert!(
            scrim.path.ends_with("/detail-sheet-scrim"),
            "the scrim mounts directly under the detail root: {}",
            scrim.path
        );
        assert_eq!(
            scrim.path.rsplit_once('/').map(|(parent, _)| parent),
            entering.path.rsplit_once('/').map(|(parent, _)| parent),
            "scrim and panel are siblings, with no wrapper ancestor"
        );

        // Mid-enter the blur sigma is still presented while faded.
        frame(&mut rt, 3);
        let mid = sheet_info(&rt, false);
        assert!(
            mid.opacity < 0.99,
            "mid-enter the sheet is still fading: opacity {}",
            mid.opacity
        );
        assert_eq!(mid.backdrop_blur, super::SHEET_BLUR_SIGMA);

        // Settled, then the exit keeps the sigma while it plays.
        frame(&mut rt, 30);
        let settled = sheet_info(&rt, false);
        assert_eq!(settled.opacity, 1.0, "the sheet has landed");
        assert_eq!(settled.backdrop_blur, super::SHEET_BLUR_SIGMA);

        rt.update(|shell, tx| {
            shell.detail.sheet = false;
            tx.animated();
        });
        frame(&mut rt, 3);
        let exiting = sheet_info(&rt, true);
        assert!(
            exiting.opacity < 0.99,
            "the exiting sheet is still fading out: opacity {}",
            exiting.opacity
        );
        assert_eq!(
            exiting.backdrop_blur, super::SHEET_BLUR_SIGMA,
            "the exiting sheet keeps its blur until it unmounts"
        );
    }

    #[test]
    fn zero_tag_counts_are_hidden() {
        use leafbooru_core::models::{Tag, TagKind};
        use rune::tok;

        fn stage(shell: &Shell, _cx: &mut rune::Cx<Shell>) -> rune::El {
            let theme = tok::theme(true);
            let zero = Tag {
                name: "zeroed".to_owned(),
                kind: TagKind::General,
                count: 0,
            };
            let counted = Tag {
                name: "counted".to_owned(),
                kind: TagKind::General,
                count: 500,
            };
            let _ = shell;
            rune::col()
                .key("tag-count-stage")
                .size(300.0, 100.0)
                .child(super::tag_chip(&zero, 0, &theme, 300.0, false))
                .child(super::tag_chip(&counted, 1, &theme, 300.0, false))
        }

        fn collect_names(value: &Value, names: &mut Vec<String>) {
            if let Some(name) = value["name"].as_str() {
                names.push(name.to_owned());
            }
            if let Some(children) = value["children"].as_array() {
                for child in children {
                    collect_names(child, names);
                }
            }
        }

        let env = TestEnv::new("tag-zero-count");
        let shell = env.shell();
        let mut rt = Runtime::new(shell, stage, (300.0, 100.0), Env::new(true, 1.0));
        frame(&mut rt, 1);
        let tree = rt.accessibility_json();
        let mut names = Vec::new();
        collect_names(&tree, &mut names);
        assert!(
            !names.iter().any(|name| name == "0"),
            "a zero count renders no misleading 0: {names:?}"
        );
        assert!(
            names.iter().any(|name| name == "500"),
            "a real count still shows: {names:?}"
        );
    }

    #[test]
    fn missing_facts_are_skipped() {
        let env = TestEnv::new("facts-missing");
        let shell = env.shell_with_posts(20);
        let mut post: Post = shell
            .model()
            .and_then(|model| model.post_at(0))
            .expect("fixture post");
        post.file_size = None;
        post.extension = None;
        post.rating = None;
        post.uploader = None;
        post.created_at = None;
        let ids: Vec<&str> = fact_rows(&post).into_iter().map(|row| row.0).collect();
        assert_eq!(ids, ["score", "dimensions"]);
    }

    fn frost_info<'a>(els: &'a [rune::ElementInfo], key: &str) -> &'a rune::ElementInfo {
        els.iter()
            .find(|e| e.key.as_deref() == Some(key) && !e.exiting)
            .unwrap_or_else(|| panic!("{key} is mounted"))
    }

    #[test]
    fn sheet_panel_is_frosted_sheet_scrim_stays_plain() {
        let env = TestEnv::new("sheet-frosted");
        let mut shell = env.shell_with_posts(20);
        shell.open_detail(0);
        shell.detail.sheet = true;
        shell.detail.width = 1280.0;
        shell.detail.height = 800.0;
        let mut rt = Runtime::new(shell, view, (1280.0, 800.0), Env::new(true, 1.0));
        frame(&mut rt, 3);

        let els = rt.elements();
        let sheet = frost_info(&els, "detail-sheet");
        assert_eq!(super::SHEET_BLUR_SIGMA, 20.0, "pinned sheet sigma");
        assert_eq!(sheet.backdrop_blur, super::SHEET_BLUR_SIGMA);
        let sheet_alpha = sheet.effective_fill.unwrap_or(sheet.fill).a;
        assert!(
            (sheet_alpha - super::SHEET_FILL_ALPHA).abs() < 1e-4,
            "the panel tints the blurred dimmed media translucently: alpha {sheet_alpha}"
        );
        assert_eq!(
            frost_info(&els, "detail-sheet-scrim").backdrop_blur,
            0.0,
            "the sheet scrim stays a plain dim"
        );
        let mut expected = vec![
            "detail-back",
            "detail-counter",
            "detail-tags",
            "detail-sheet",
        ];
        if !cfg!(target_os = "android") {
            expected.push("detail-prev");
            expected.push("detail-next");
        }
        let mut frosted: Vec<String> = els
            .iter()
            .filter(|e| e.backdrop_blur > 0.0 && !e.exiting)
            .map(|e| e.key.clone().unwrap_or_default())
            .collect();
        frosted.sort();
        expected.sort();
        assert_eq!(
            frosted, expected,
            "only the chips and the sheet panel are frosted"
        );

        // Reduced transparency drops the blur but keeps the translucent
        // fill, so the panel still reads over the media on its own.
        rt.set_system_reduced_transparency(true);
        frame(&mut rt, 2);
        let els = rt.elements();
        let sheet = frost_info(&els, "detail-sheet");
        assert_eq!(sheet.backdrop_blur, 0.0, "blur is skipped");
        let sheet_alpha = sheet.effective_fill.unwrap_or(sheet.fill).a;
        assert!(
            (sheet_alpha - super::SHEET_FILL_ALPHA).abs() < 1e-4,
            "the fill still draws at its translucent alpha: {sheet_alpha}"
        );

        // The Settings toggle off drops σ to 0 the same way, fill intact,
        // and back on restores the sheet sigma.
        rt.set_system_reduced_transparency(false);
        rt.update(|shell, _| shell.toggle_frosted_glass());
        frame(&mut rt, 2);
        let els = rt.elements();
        let sheet = frost_info(&els, "detail-sheet");
        assert_eq!(sheet.backdrop_blur, 0.0, "the toggle off drops σ to 0");
        let sheet_alpha = sheet.effective_fill.unwrap_or(sheet.fill).a;
        assert!(
            (sheet_alpha - super::SHEET_FILL_ALPHA).abs() < 1e-4,
            "the fill still draws at its translucent alpha: {sheet_alpha}"
        );

        rt.update(|shell, _| shell.toggle_frosted_glass());
        frame(&mut rt, 2);
        assert_eq!(
            frost_info(&rt.elements(), "detail-sheet").backdrop_blur,
            super::SHEET_BLUR_SIGMA,
            "the toggle back on restores the sheet sigma"
        );
    }

    #[test]
    fn sheet_frost_stays_on_while_sheet_scrolls() {
        // Owner preference (2026-12-11): consistent frost over the
        // ~6 ms a σ→0-while-moving gate saved (sheet scroll measured
        // ~34 ms plain vs 40-42 ms frosted on the phone). The gate is
        // gone: the panel keeps σ20 at every scroll offset while the
        // frosted-glass toggle is on; the toggle-off σ0 path stays
        // covered by `sheet_panel_is_frosted_sheet_scrim_stays_plain`.
        let env = TestEnv::new("sheet-frost-scroll");
        let mut shell = env.shell_with_posts(20);
        shell.open_detail(0);
        shell.detail.sheet = true;
        // Short window: the sheet (62% of 400) is far shorter than its
        // content, so the wheel actually scrolls it (the
        // `wheel_over_sheet_scrolls_sheet` staging).
        shell.detail.width = 1280.0;
        shell.detail.height = 400.0;
        let mut rt = Runtime::new(shell, view, (1280.0, 400.0), Env::new(true, 1.0));
        rt.poll = Some(crate::app::poll);
        frame(&mut rt, 3);
        assert_eq!(
            frost_info(&rt.elements(), "detail-sheet").backdrop_blur,
            super::SHEET_BLUR_SIGMA,
            "at rest the panel is frosted"
        );
        let sheet = presented(&rt, "detail-sheet");
        rt.wheel(
            sheet[0] + sheet[2] * 0.5,
            sheet[1] + sheet[3] * 0.5,
            -300.0,
        );
        frame(&mut rt, 3);
        assert!(
            rt.state.detail.sheet_offset.get() > 1.0,
            "the wheel scroll moved the sheet (offset {})",
            rt.state.detail.sheet_offset.get()
        );
        assert_eq!(
            frost_info(&rt.elements(), "detail-sheet").backdrop_blur,
            super::SHEET_BLUR_SIGMA,
            "while the sheet scrolls the panel keeps its backdrop blur"
        );
        let sheet_alpha = {
            let els = rt.elements();
            let sheet_el = frost_info(&els, "detail-sheet");
            sheet_el.effective_fill.unwrap_or(sheet_el.fill).a
        };
        assert!(
            (sheet_alpha - super::SHEET_FILL_ALPHA).abs() < 1e-4,
            "the translucent fill is unchanged while scrolling: alpha {sheet_alpha}"
        );

        // And it is still there once the scroll settles.
        frame(&mut rt, 30);
        assert_eq!(
            frost_info(&rt.elements(), "detail-sheet").backdrop_blur,
            super::SHEET_BLUR_SIGMA,
            "at rest the frosted panel is still frosted"
        );
    }


    // ── Sheet scroll-from-anywhere (owner regression, 2026-12-11) ───────────
    //
    // A press on a handlerless part of the panel (gap, text, padding) used
    // to fall through to the scrim sibling below: its empty `on_drag`
    // claimed every swipe (nothing scrolled) and its `on_press` closed the
    // sheet on a tap. Only chip starts scrolled. The panel now carries
    // the drag handler (see `sheet_drag_scroll`); these pin every start.

    fn sheet_gap_point(rt: &Runtime<Shell>) -> (f32, f32) {
        // Inside the panel on no child: the right padding band.
        let s = presented(rt, "detail-sheet");
        (s[0] + s[2] - 6.0, s[1] + s[3] * 0.5)
    }

    fn sheet_text_point(rt: &Runtime<Shell>) -> (f32, f32) {
        let f = presented(rt, "fact-score");
        (f[0] + f[2] / 2.0, f[1] + f[3] / 2.0)
    }

    fn sheet_chip_point(rt: &Runtime<Shell>) -> (f32, f32) {
        let c = presented(rt, "tag-chip-0");
        (c[0] + c[2] / 2.0, c[1] + c[3] / 2.0)
    }

    fn touch_drag_sheet(
        name: &str,
        pick: &dyn Fn(&Runtime<Shell>) -> (f32, f32),
    ) -> (TestEnv, Runtime<Shell>) {
        let (env, mut rt) = sheet_runtime(name, 1280.0, 800.0);
        rt.poll = Some(crate::app::poll);
        let (x, y) = pick(&rt);
        rt.touch(1, rune::TouchPhase::Started, x, y, 0.0);
        rt.touch(1, rune::TouchPhase::Moved, x, y - 25.0, 0.05);
        frame(&mut rt, 2);
        rt.touch(1, rune::TouchPhase::Moved, x, y - 55.0, 0.10);
        frame(&mut rt, 2);
        (env, rt)
    }

    fn assert_sheet_drag_side_effects_free(rt: &Runtime<Shell>) {
        assert_eq!(rt.state.query.text, "foo", "a sheet drag never searches");
        assert_eq!(rt.state.search_stack.len(), 0, "a sheet drag never pushes");
        assert!(rt.state.detail.sheet, "a sheet drag never closes the sheet");
        assert_eq!(rt.state.detail.pager.page(), 0.0, "a sheet drag never pages");
        assert_eq!(rt.state.detail.index, 0, "a sheet drag never changes the post");
    }

    #[test]
    fn touch_drag_from_sheet_gap_and_text_scrolls_sheet() {
        for (name, pick) in [
            ("sheet-touch-gap", &sheet_gap_point as &dyn Fn(&Runtime<Shell>) -> (f32, f32)),
            ("sheet-touch-text", &sheet_text_point),
        ] {
            let (_env, mut rt) = touch_drag_sheet(name, pick);
            assert!(
                rt.state.detail.sheet_offset.get() > 20.0,
                "{name}: a finger drag from a handlerless start scrolls the sheet (offset {})",
                rt.state.detail.sheet_offset.get()
            );
            assert_sheet_drag_side_effects_free(&rt);
            let (x, y) = pick(&rt);
            rt.touch(1, rune::TouchPhase::Ended, x, y - 55.0, 0.15);
            frame(&mut rt, 10);
            assert_sheet_drag_side_effects_free(&rt);
        }
    }

    #[test]
    fn touch_drag_from_chip_scrolls_sheet_without_tapping() {
        let (_env, mut rt) = touch_drag_sheet("sheet-touch-chip", &sheet_chip_point);
        assert!(
            rt.state.detail.sheet_offset.get() > 20.0,
            "a finger drag from a chip scrolls the sheet (offset {})",
            rt.state.detail.sheet_offset.get()
        );
        assert_sheet_drag_side_effects_free(&rt);

        let (x, y) = sheet_chip_point(&rt);
        rt.touch(1, rune::TouchPhase::Ended, x, y - 55.0, 0.15);
        frame(&mut rt, 10);
        assert_sheet_drag_side_effects_free(&rt);
    }

    #[test]
    fn mouse_drag_from_sheet_gap_scrolls_chip_does_not() {
        // Gap start: the panel handler scrolls (mouse cannot native-pan).
        let (_env, mut rt) = sheet_runtime("sheet-mouse-gap", 1280.0, 800.0);
        rt.poll = Some(crate::app::poll);
        let (x, y) = sheet_gap_point(&rt);
        rt.pointer_down(x, y);
        rt.pointer_move(x, y - 25.0);
        frame(&mut rt, 2);
        rt.pointer_move(x, y - 55.0);
        frame(&mut rt, 2);
        assert!(
            rt.state.detail.sheet_offset.get() > 20.0,
            "sheet-mouse-gap: a mouse drag from a gap scrolls the sheet (offset {})",
            rt.state.detail.sheet_offset.get()
        );
        assert_sheet_drag_side_effects_free(&rt);
        rt.pointer_up(x, y - 55.0);
        frame(&mut rt, 10);
        assert_sheet_drag_side_effects_free(&rt);

        // Chip start: no claiming ancestor (touch must native-pan unified),
        // and mouse cannot pan — the drag cancels the chip press and
        // scrolls nothing. No tap/search fires either.
        let (_env, mut rt) = sheet_runtime("sheet-mouse-chip", 1280.0, 800.0);
        rt.poll = Some(crate::app::poll);
        let (x, y) = sheet_chip_point(&rt);
        rt.pointer_down(x, y);
        rt.pointer_move(x, y - 25.0);
        frame(&mut rt, 2);
        rt.pointer_move(x, y - 55.0);
        frame(&mut rt, 2);
        assert!(
            rt.state.detail.sheet_offset.get() < 1.0,
            "sheet-mouse-chip: a mouse drag from a chip does not scroll (offset {})",
            rt.state.detail.sheet_offset.get()
        );
        assert_sheet_drag_side_effects_free(&rt);
        rt.pointer_up(x, y - 55.0);
        frame(&mut rt, 10);
        assert_sheet_drag_side_effects_free(&rt);
        assert!(rt.state.detail.sheet, "sheet-mouse-chip: sheet stays open");
    }

    #[test]
    fn tap_inside_sheet_stays_open_tap_on_scrim_closes() {
        // Handlerless starts inside the panel belong to the panel now:
        // neither a touch tap nor a mouse tap there reaches the scrim.
        for (name, touch) in [("sheet-tap-gap-touch", true), ("sheet-tap-text-mouse", false)] {
            let (_env, mut rt) = sheet_runtime(name, 1280.0, 800.0);
            rt.poll = Some(crate::app::poll);
            let (x, y) = if touch {
                sheet_gap_point(&rt)
            } else {
                sheet_text_point(&rt)
            };
            if touch {
                rt.touch(1, rune::TouchPhase::Started, x, y, 0.0);
                rt.touch(1, rune::TouchPhase::Ended, x, y, 0.05);
            } else {
                rt.pointer_down(x, y);
                rt.pointer_up(x, y);
            }
            frame(&mut rt, 5);
            assert!(
                rt.state.detail.sheet,
                "{name}: a tap inside the panel must not close the sheet"
            );
            assert_eq!(rt.state.query.text, "foo", "{name}: no search from a gap tap");
            assert_eq!(rt.state.search_stack.len(), 0);
        }

        // The scrim outside the panel still closes on tap.
        let (_env, mut rt) = sheet_runtime("sheet-tap-scrim", 1280.0, 800.0);
        rt.poll = Some(crate::app::poll);
        rt.touch(1, rune::TouchPhase::Started, 640.0, 150.0, 0.0);
        rt.touch(1, rune::TouchPhase::Ended, 640.0, 150.0, 0.05);
        frame(&mut rt, 5);
        assert!(
            !rt.state.detail.sheet,
            "a tap on the scrim outside the panel closes the sheet"
        );
    }

    /// Manual profile harness (not part of the suite): sheet-scroll stage
    /// attribution at `profile` feature timing, real vs no tags. Run with
    /// `cargo test --release --features profile profile_sheet -- --ignored
    /// --nocapture`. CPU stages only (`Runtime` has no GPU encode); the
    /// headless script `profile-sheet.json` covers the GPU path.
    #[cfg(feature = "profile")]
    #[test]
    #[ignore = "manual profile harness"]
    fn profile_sheet_scroll_stages() {
        use leafbooru_core::BooruSource as _;
        use leafbooru_core::fixtures::FixtureSource;
        use leafbooru_core::models::{SearchQuery, Tag, TagKind};

        fn pct(mut vals: Vec<f64>, p: f64) -> f64 {
            vals.sort_by(|a, b| a.partial_cmp(b).unwrap());
            vals[((vals.len() - 1) as f64 * p) as usize]
        }
        for (label, tag_count) in [("no-tags", 0usize), ("many-tags-200", 200usize)] {
            let env = TestEnv::new(&format!("profile-sheet-{label}"));
            let model = env.model();
            let mut page = FixtureSource::new(20)
                .search(&SearchQuery::new("").with_limit(20))
                .expect("fixture page");
            page.posts[0].tags = (0..tag_count)
                .map(|i| Tag {
                    name: format!("tag_{i}"),
                    kind: match i % 5 {
                        0 => TagKind::Artist,
                        1 => TagKind::Copyright,
                        2 => TagKind::Character,
                        3 => TagKind::General,
                        _ => TagKind::Meta,
                    },
                    count: (200 - i) as u32,
                })
                .collect();
            let generation = model.begin_search("");
            model.apply_page(generation, String::new(), page);
            let mut shell = Shell::with_model(Ok(model));
            shell.adopt_posts();
            shell.open_detail(0);
            shell.detail.sheet = true;
            shell.detail.width = 1280.0;
            shell.detail.height = 400.0;
            let mut rt = Runtime::new(shell, view, (1280.0, 400.0), rune::Env::new(true, 1.0));
            rt.poll = Some(crate::app::poll);
            for _ in 0..12 {
                rt.frame(1.0 / 60.0);
                let _ = rune::take_frame_phases();
            }
            let sheet = presented(&rt, "detail-sheet");
            let (cx, cy) = (sheet[0] + sheet[2] * 0.5, sheet[1] + sheet[3] * 0.5);
            let mut totals = Vec::new();
            let mut phases: Vec<[f64; 6]> = Vec::new();
            for _ in 0..16 {
                rt.wheel(cx, cy, -20.0);
                let started = std::time::Instant::now();
                rt.frame(1.0 / 60.0);
                totals.push(started.elapsed().as_secs_f64() * 1000.0);
                let taken = rune::take_frame_phases();
                phases.push([taken[0], taken[1], taken[2], taken[3], taken[4], taken[5]]);
            }
            let names = ["view", "commit", "layout", "text", "paint", "apply"];
            eprintln!(
                "profile-sheet {label} ({} tags on post, 60-chip cap): total p50 {:.3} p95 {:.3} mean {:.3} ms",
                tag_count,
                pct(totals.clone(), 0.5),
                pct(totals.clone(), 0.95),
                totals.iter().sum::<f64>() / totals.len() as f64,
            );
            for (i, name) in names.iter().enumerate() {
                let vals: Vec<f64> = phases.iter().map(|p| p[i]).collect();
                eprintln!(
                    "profile-sheet {label} {name}: p50 {:.3} p95 {:.3} mean {:.3} ms",
                    pct(vals.clone(), 0.5),
                    pct(vals.clone(), 0.95),
                    vals.iter().sum::<f64>() / vals.len() as f64,
                );
            }
        }
    }

    #[cfg(feature = "profile")]
    thread_local! {
        static PROFILE_SHEET_SHELL: std::cell::RefCell<Option<Shell>> =
            const { std::cell::RefCell::new(None) };
    }

    #[cfg(feature = "profile")]
    fn profile_sheet_init() -> Shell {
        PROFILE_SHEET_SHELL
            .with(|slot| slot.borrow_mut().take())
            .expect("profile sheet shell staged")
    }

    /// Manual profile harness (not part of the suite): sheet-scroll GPU
    /// pass timestamps via Rune's `HeadlessStepper` (the `--script` CLI path
    /// never emits `PassTimings`). Run with `cargo test --release
    /// --features profile profile_sheet_gpu -- --ignored --nocapture`.
    /// Desktop GPU numbers only — not Adreno evidence.
    #[cfg(feature = "profile")]
    #[test]
    #[ignore = "manual profile harness"]
    fn profile_sheet_gpu_passes() {
        use leafbooru_core::BooruSource as _;
        use leafbooru_core::fixtures::FixtureSource;
        use leafbooru_core::models::{SearchQuery, Tag, TagKind};
        use rune::tooling::{HeadlessStepperConfig, PassTimings};

        fn pct(mut vals: Vec<f64>, p: f64) -> f64 {
            vals.retain(|v| v.is_finite());
            if vals.is_empty() {
                return f64::NAN;
            }
            vals.sort_by(|a, b| a.partial_cmp(b).unwrap());
            vals[((vals.len() - 1) as f64 * p) as usize]
        }
        fn report(label: &str, frames: &[PassTimings]) {
            let gpu: Vec<f64> = frames.iter().filter_map(|t| t.gpu_ms).collect();
            eprintln!(
                "profile-sheet-gpu {label}: gpu_ms p50 {:.3} p95 {:.3} (n_gpu={}/{}) total_cpu p50 {:.3} extra_passes p50 {:.1} layer_alloc_sum {}",
                pct(gpu.clone(), 0.5),
                pct(gpu, 0.95),
                frames.iter().filter(|t| t.gpu_ms.is_some()).count(),
                frames.len(),
                pct(frames.iter().map(|t| t.total_cpu_ms()).collect(), 0.5),
                pct(
                    frames.iter().map(|t| t.extra_passes as f64).collect(),
                    0.5
                ),
                frames.iter().map(|t| t.layer_allocations).sum::<u64>(),
            );
            for pass in ["upload", "frame", "compositor", "alpha", "submit"] {
                let cpu: Vec<f64> = frames
                    .iter()
                    .flat_map(|t| t.passes.iter().filter(|p| p.name == pass).map(|p| p.cpu_ms))
                    .collect();
                if cpu.is_empty() {
                    continue;
                }
                let pgpu: Vec<f64> = frames
                    .iter()
                    .flat_map(|t| {
                        t.passes
                            .iter()
                            .filter(|p| p.name == pass)
                            .filter_map(|p| p.gpu_ms)
                    })
                    .collect();
                eprintln!(
                    "profile-sheet-gpu {label} pass {pass}: cpu p50 {:.3} gpu p50 {:.3} (n_gpu_pass={})",
                    pct(cpu, 0.5),
                    pct(pgpu.clone(), 0.5),
                    pgpu.len(),
                );
            }
        }

        let env = TestEnv::new("profile-sheet-gpu");
        let model = env.model();
        let mut page = FixtureSource::new(20)
            .search(&SearchQuery::new("").with_limit(20))
            .expect("fixture page");
        page.posts[0].tags = (0..200)
            .map(|i| Tag {
                name: format!("tag_{i}"),
                kind: match i % 5 {
                    0 => TagKind::Artist,
                    1 => TagKind::Copyright,
                    2 => TagKind::Character,
                    3 => TagKind::General,
                    _ => TagKind::Meta,
                },
                count: (200 - i) as u32,
            })
            .collect();
        let generation = model.begin_search("");
        model.apply_page(generation, String::new(), page);
        let mut shell = Shell::with_model(Ok(model));
        shell.adopt_posts();
        shell.open_detail(0);
        shell.detail.sheet = true;
        shell.detail.width = 1280.0;
        shell.detail.height = 400.0;
        // AppSpec::new takes a plain fn pointer factory; stage the shell in
        // a thread-local slot the init fn drains (this harness is
        // ignored/manual, so no other test stages into it).
        PROFILE_SHEET_SHELL.with(|slot| *slot.borrow_mut() = Some(shell));
        let spec = rune::AppSpec {
            fonts: &[include_bytes!("../../../assets/lucide.ttf")],
            setup: Some(crate::app::setup),
            poll: Some(crate::app::poll),
            ..rune::AppSpec::new(
                "runebooru",
                (1280.0, 400.0),
                profile_sheet_init,
                view,
            )
        };
        let mut stepper = rune::App::new(spec)
            .headless_stepper(
                HeadlessStepperConfig::default()
                    .size(1280.0, 400.0)
                    .scale(1.0)
                    .fps(60.0)
                    .gpu_timestamps(true)
                    .run_on_ready(false),
            )
            .expect("headless stepper");

        // Warm up (first frames carry pipeline/text compiles), then rest
        // frames with the frosted sheet open, then wheel-scroll frames.
        stepper.step_frames(16).expect("warmup frames");
        let rest = stepper.step_frames(8).expect("rest frames");
        report("rest-frosted", &rest);

        let sheet = stepper
            .runtime()
            .presented("detail-sheet")
            .expect("sheet mounted")
            .0;
        let (cx, cy) = (sheet[0] + sheet[2] * 0.5, sheet[1] + sheet[3] * 0.5);
        let mut frames = Vec::new();
        for _ in 0..16 {
            stepper.runtime_mut().wheel(cx, cy, -20.0);
            frames.push(stepper.step_frame().expect("scroll frame"));
        }
        report("wheel-scroll", &frames);
    }
}
