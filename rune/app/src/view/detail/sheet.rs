//! Detail facts and tag sheet, with the source link.

use leafbooru_core::models::{Post, Tag, TagKind};
use rune::tok::{self, type_};
use rune::{El, ScrollSpec, Tx, col, el, row, text};

use crate::state::Shell;
use crate::util::format::{compact_duration, format_bytes};

pub(crate) fn detail_sheet(shell: &Shell, theme: &tok::Theme, safe: [f32; 4]) -> Option<El> {
    let post = shell.model()?.post_at(shell.detail.index)?;
    let [safe_top, safe_right, safe_bottom, safe_left] = safe;
    let content_width = (shell.detail.width - safe_left - safe_right).max(1.0);
    let content_height = (shell.detail.height - safe_top - safe_bottom).max(1.0);
    let width = (content_width - 24.0).max(120.0);
    let height = (content_height * 0.62).min((content_height - 24.0).max(160.0));
    let mut sheet = col()
        .key("detail-sheet")
        .absolute(safe_left + 12.0, safe_top + content_height - height - 12.0)
        .w(width)
        .h(height)
        .padding(16.0)
        .gap(8.0)
        .radius(16.0)
        .fill(theme.card)
        .shadow(-2.0, 16.0, rune::Color::BLACK.alpha(0.35))
        .transition(rune::Transition::opacity())
        .scroll(ScrollSpec {
            stick_bottom: false,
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
    for pair in rows.chunks(2) {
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
    let mut last_kind: Option<TagKind> = None;
    for tag in ordered_tags(&post).into_iter().take(60) {
        if last_kind != Some(tag.kind) {
            last_kind = Some(tag.kind);
            sheet = sheet.child(
                text(kind_label(tag.kind))
                    .font(type_::MONO_CAPTION)
                    .color(theme.text_secondary)
                    .pt(6.0),
            );
        }
        let name = tag.name.clone();
        sheet = sheet.child(
            row()
                .w_full()
                .h(30.0)
                .px(8.0)
                .gap(8.0)
                .justify_between()
                .items_center()
                .radius(8.0)
                .role("button")
                .label(format!("search {}", name))
                .cursor(rune::Cursor::Pointer)
                .on_press(move |s: &mut Shell| {
                    s.query.text = name.clone();
                    s.close_detail();
                    s.start_search(name.clone());
                })
                .child(
                    el().size(7.0, 7.0)
                        .radius(2.0)
                        .fill(kind_color(tag.kind))
                        .a11y_hidden(),
                )
                .child(
                    text(tag.name.clone())
                        .font(type_::LABEL)
                        .color(theme.text)
                        .grow(1.0)
                        .truncate(),
                )
                .child(
                    text(format!("{}", tag.count))
                        .font(type_::MONO_CAPTION)
                        .color(theme.text_secondary),
                ),
        );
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
        .on_press(|s: &mut Shell| s.detail.sheet = false)
        .on_drag(|_: &mut Shell, _: &mut rune::Drag, _: &mut Tx| {});
    Some(
        el().key("detail-sheet-root")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .child(scrim)
            .child(sheet),
    )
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
}
