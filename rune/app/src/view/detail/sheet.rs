//! Detail facts and tag sheet, with the source link.

use leafbooru_core::models::{Post, Tag, TagKind};
use rune::tok::{self, type_};
use rune::{El, ScrollSpec, Tx, col, el, row, text};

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
/// translucent fill draws alone.
const SHEET_BLUR_SIGMA: f32 = 20.0;
const SHEET_FILL_ALPHA: f32 = 0.72;

/// Sheet height for a content height: 62% of the window, clamped so the
/// card always leaves a strip of media visible above it.
pub(crate) fn sheet_height(content_height: f32) -> f32 {
    (content_height * 0.62).min((content_height - 24.0).max(160.0))
}

/// `(fact columns, tag columns)` for a sheet inner width (after padding).
/// Phone widths keep the original 2-column facts / single tag list; wider
/// sheets fan facts and tags across the width instead of leaving the
/// right half empty.
pub(crate) fn sheet_column_counts(inner_width: f32) -> (usize, usize) {
    if inner_width >= 980.0 {
        (4, 3)
    } else if inner_width >= 640.0 {
        (3, 2)
    } else {
        (2, 1)
    }
}

pub(crate) fn detail_sheet(shell: &Shell, theme: &tok::Theme, safe: [f32; 4]) -> Option<El> {
    let post = shell.model()?.post_at(shell.detail.index)?;
    let [safe_top, safe_right, safe_bottom, safe_left] = safe;
    let content_width = (shell.detail.width - safe_left - safe_right).max(1.0);
    let content_height = (shell.detail.height - safe_top - safe_bottom).max(1.0);
    let width = (content_width - 24.0).max(120.0);
    let height = sheet_height(content_height);
    let (fact_cols, tag_cols) = sheet_column_counts((width - 32.0).max(1.0));
    let mut sheet = col()
        .key("detail-sheet")
        .absolute(safe_left + 12.0, safe_top + content_height - height - 12.0)
        .w(width)
        .h(height)
        .padding(16.0)
        .gap(8.0)
        .radius(16.0)
        .backdrop_blur(frost_blur(SHEET_BLUR_SIGMA))
        .fill(theme.card.alpha(SHEET_FILL_ALPHA))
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
    let groups = tag_groups(&post);
    if tag_cols <= 1 {
        // Narrow/phone: the original single sequential list.
        let mut index = 0usize;
        for (kind, tags) in &groups {
            sheet = sheet.child(tag_header(*kind, theme));
            for tag in tags {
                sheet = sheet.child(tag_row(tag, index, theme));
                index += 1;
            }
        }
    } else {
        // Wide: groups flow down column chunks (a header never lands as a
        // column's last entry) so the tags use the full sheet width.
        let columns = tag_columns(&groups, tag_cols);
        let mut columns_row = row().key("detail-tag-columns").w_full().gap(16.0);
        let mut index = 0usize;
        for (column_index, column) in columns.iter().enumerate() {
            let mut column_el = col()
                .key(format!("detail-tag-col-{column_index}"))
                .grow(1.0)
                .gap(2.0);
            for entry in column {
                match entry {
                    TagColumnEntry::Header(kind) => {
                        column_el = column_el.child(tag_header(*kind, theme));
                    }
                    TagColumnEntry::Tag(tag) => {
                        column_el = column_el.child(tag_row(tag, index, theme));
                        index += 1;
                    }
                }
            }
            columns_row = columns_row.child(column_el);
        }
        sheet = sheet.child(columns_row);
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

fn tag_header(kind: TagKind, theme: &tok::Theme) -> El {
    text(kind_label(kind))
        .font(type_::MONO_CAPTION)
        .color(theme.text_secondary)
        .pt(6.0)
}

fn tag_row(tag: &Tag, index: usize, theme: &tok::Theme) -> El {
    let name = tag.name.clone();
    let mut chip = row()
        .key(format!("tag-row-{index}"))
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
            s.push_search(name.clone());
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
        );
    // Some sources report every count as 0; a column of misleading
    // zeroes is worse than no count at all.
    if tag.count > 0 {
        chip = chip.child(
            text(format!("{}", tag.count))
                .font(type_::MONO_CAPTION)
                .color(theme.text_secondary),
        );
    }
    chip
}

/// Ordered tags (the first 60, as before) grouped by kind, in group order.
fn tag_groups(post: &Post) -> Vec<(TagKind, Vec<&Tag>)> {
    let mut groups: Vec<(TagKind, Vec<&Tag>)> = Vec::new();
    for tag in ordered_tags(post).into_iter().take(60) {
        match groups.last_mut() {
            Some((kind, tags)) if *kind == tag.kind => tags.push(tag),
            _ => groups.push((tag.kind, vec![tag])),
        }
    }
    groups
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum TagColumnEntry<'a> {
    Header(TagKind),
    Tag(&'a Tag),
}

/// Flow grouped tags into at most `ncols` balanced column chunks. A group
/// header is never left as a column's last entry (it moves to the next
/// column with its first tag); a long group may continue at the top of
/// the next column, identified by its rows' kind dots.
pub(crate) fn tag_columns<'a>(
    groups: &[(TagKind, Vec<&'a Tag>)],
    ncols: usize,
) -> Vec<Vec<TagColumnEntry<'a>>> {
    let total: usize = groups.iter().map(|(_, tags)| tags.len() + 1).sum();
    if total == 0 || ncols == 0 {
        return Vec::new();
    }
    let fill = |capacity: usize| -> Vec<Vec<TagColumnEntry<'a>>> {
        let mut columns: Vec<Vec<TagColumnEntry<'a>>> = vec![Vec::new()];
        for (kind, tags) in groups {
            let current = columns.last_mut().expect("column");
            if !current.is_empty() && current.len() + 1 >= capacity {
                columns.push(Vec::new());
            }
            columns
                .last_mut()
                .expect("column")
                .push(TagColumnEntry::Header(*kind));
            for tag in tags {
                if columns.last().expect("column").len() >= capacity {
                    columns.push(Vec::new());
                }
                columns
                    .last_mut()
                    .expect("column")
                    .push(TagColumnEntry::Tag(tag));
            }
        }
        columns.retain(|column| !column.is_empty());
        columns
    };
    let mut capacity = (total + ncols - 1) / ncols;
    loop {
        let columns = fill(capacity.max(2));
        if columns.len() <= ncols || capacity >= total {
            return columns;
        }
        capacity += 1;
    }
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
    fn sheet_column_counts_follow_inner_width() {
        assert_eq!(super::sheet_column_counts(320.0), (2, 1), "phone: unchanged");
        assert_eq!(super::sheet_column_counts(639.0), (2, 1));
        assert_eq!(super::sheet_column_counts(640.0), (3, 2));
        assert_eq!(super::sheet_column_counts(979.0), (3, 2));
        assert_eq!(super::sheet_column_counts(980.0), (4, 3));
        assert_eq!(super::sheet_column_counts(1600.0), (4, 3));
    }

    #[test]
    fn tag_columns_balance_without_orphaning_headers() {
        use leafbooru_core::models::{Tag, TagKind};

        let stored: Vec<Tag> = [
            ("artist_a", TagKind::Artist),
            ("gen_1", TagKind::General),
            ("gen_2", TagKind::General),
            ("gen_3", TagKind::General),
            ("gen_4", TagKind::General),
            ("gen_5", TagKind::General),
            ("gen_6", TagKind::General),
            ("meta_1", TagKind::Meta),
            ("meta_2", TagKind::Meta),
        ]
        .into_iter()
        .map(|(name, kind)| Tag {
            name: name.to_owned(),
            kind,
            count: 7,
        })
        .collect();
        let groups = vec![
            (TagKind::Artist, vec![&stored[0]]),
            (
                TagKind::General,
                stored[1..7].iter().collect::<Vec<_>>(),
            ),
            (
                TagKind::Meta,
                stored[7..9].iter().collect::<Vec<_>>(),
            ),
        ];

        let columns = super::tag_columns(&groups, 3);
        assert!(
            columns.len() >= 2 && columns.len() <= 3,
            "three requested columns yield 2-3 chunks: {}",
            columns.len()
        );
        assert!(
            matches!(columns[0].first(), Some(super::TagColumnEntry::Header(_))),
            "the first column opens with its group header"
        );
        for column in &columns[..columns.len() - 1] {
            assert!(
                !matches!(column.last(), Some(super::TagColumnEntry::Header(_))),
                "no header is orphaned at a column bottom: {column:?}"
            );
        }
        let names: Vec<&str> = columns
            .iter()
            .flatten()
            .filter_map(|entry| match entry {
                super::TagColumnEntry::Tag(tag) => Some(tag.name.as_str()),
                super::TagColumnEntry::Header(_) => None,
            })
            .collect();
        assert_eq!(
            names,
            [
                "artist_a", "gen_1", "gen_2", "gen_3", "gen_4", "gen_5", "gen_6", "meta_1",
                "meta_2"
            ],
            "every tag appears once, in group order"
        );

        let single = super::tag_columns(&groups, 1);
        assert_eq!(single.len(), 1, "narrow keeps one column");
        assert_eq!(
            single[0]
                .iter()
                .filter(|entry| matches!(entry, super::TagColumnEntry::Tag(_)))
                .count(),
            9
        );
    }

    #[test]
    fn wide_sheet_fans_facts_and_tags_across_the_width() {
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
        assert!(rating[1] > score[1] + 5.0, "the fifth fact wraps: {rating:?}");

        let col0 = presented(&rt, "detail-tag-col-0");
        let col1 = presented(&rt, "detail-tag-col-1");
        let col2 = presented(&rt, "detail-tag-col-2");
        assert!(
            col0[0] < col1[0] && col1[0] < col2[0],
            "tag columns sit side by side: {col0:?} {col1:?} {col2:?}"
        );
        assert!(
            (col1[1] - col0[1]).abs() < 1.0 && (col2[1] - col0[1]).abs() < 1.0,
            "tag columns share their top edge"
        );
        let first_tag = presented(&rt, "tag-row-0");
        let last_tag = presented(&rt, "tag-row-6");
        assert!(
            first_tag[0] < col1[0],
            "the first tag starts in column 0: {first_tag:?}"
        );
        assert!(
            last_tag[0] >= col1[0],
            "later tags flow into the columns to the right: {last_tag:?} vs {col1:?}"
        );

        // Tag tap still pushes a search from the wide layout.
        rt.pointer_down(first_tag[0] + first_tag[2] / 2.0, first_tag[1] + first_tag[3] / 2.0);
        rt.pointer_up(first_tag[0] + first_tag[2] / 2.0, first_tag[1] + first_tag[3] / 2.0);
        frame(&mut rt, 3);
        assert_eq!(
            rt.state.query.text, "artist_01",
            "tapping the first wide tag searches it"
        );
    }

    #[test]
    fn narrow_sheet_keeps_the_single_column_layout() {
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
        let first = presented(&rt, "tag-row-0");
        let second = presented(&rt, "tag-row-1");
        assert!(
            (second[0] - first[0]).abs() < 1.0 && second[1] > first[1] + 5.0,
            "phone tags stay a single vertical list: {first:?} {second:?}"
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
                .child(super::tag_row(&zero, 0, &theme))
                .child(super::tag_row(&counted, 1, &theme))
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
    }
}
