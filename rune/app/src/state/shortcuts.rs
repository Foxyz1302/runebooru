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
//! search stack; Home/End/Page and Space keep their handlers; detail
//! arrows decide in [`DetailArrow`] below).
//! Copy results report through the toast (`state::toast`) from
//! leaf-pasteboard outcomes: the crate re-encodes decoded images to PNG
//! itself, so the toast carries the exact delivered byte size when the
//! encode path ran, and omits it (never estimates) on Rune's fallback
//! path where the size is unknowable here. The one exception is an
//! animated image (GIF / animated WebP / APNG): direct Ctrl+C copies the
//! downloaded file's original bytes instead of a PNG frame, and the toast
//! names the delivered format (see `animated_copy_label`).
//!
//! The detail copy menu: plain Ctrl/Cmd+C on a video and Ctrl/Cmd+Shift+C
//! on either kind open it instead of copying directly (plain Ctrl+C on an
//! image and on the grid keep their direct copies). Rune's `KeyEvent`
//! distinguishes the shifted chord: `is_command('c')` matches both forms
//! ("check `mods.shift` for ⇧⌘ chords" — rune-edit `keys.rs`), and
//! Ctrl+Shift+C is not an edit command, so it reaches `on_key` instead of
//! a focused text field. While the menu is open it owns the keyboard and
//! Escape closes it before the zoom/sheet/detail stack.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use leafbooru_core::models::{Post, PostId};
use rune::{Image, Key, KeyEvent, Tx};

use crate::model::{DetailDownload, DownloadProgress};

use super::{CopyMenuState, Page, Shell};

/// Whether `key` is the platform copy command: Ctrl+C off macOS, Cmd+C on
/// macOS (`KeyEvent::is_command` matches the `Key::Command` form Rune sends
/// for command chords on every platform). Matches the shifted chord too;
/// use [`copy_chord`] to tell them apart.
pub(crate) fn is_copy_command(key: &KeyEvent) -> bool {
    key.is_command('c')
}

/// Which copy chord `key` is, at the pin's `KeyEvent` (`rune-edit`): the
/// letter arrives as `Key::Command('c')` for both forms and `mods.shift`
/// carries the difference, so Ctrl+Shift+C is told apart from Ctrl+C by
/// the shift flag alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CopyChord {
    Plain,
    Shifted,
}

pub(crate) fn copy_chord(key: &KeyEvent) -> Option<CopyChord> {
    if !is_copy_command(key) {
        return None;
    }
    Some(if key.mods.shift {
        CopyChord::Shifted
    } else {
        CopyChord::Plain
    })
}

/// The single character `key` types with no command modifiers held
/// (Shift is allowed — it is how `+`, `_`, `S` arrive). Command chords
/// arrive as `Key::Command`, never `Text`, so a `Text` key here is a
/// plain typing key.
pub(crate) fn plain_char(key: &KeyEvent) -> Option<char> {
    if key.mods.cmd || key.mods.alt || key.mods.ctrl {
        return None;
    }
    match &key.key {
        Key::Text(text) if text.chars().count() == 1 => text.chars().next(),
        _ => None,
    }
}

/// A detail-page shortcut decision. Existing detail bindings (Escaping
/// the zoom/sheet/detail stack, Page/Home/End paging, Space play-pause)
/// are not represented here; they keep their `on_key` arms. Arrows have
/// their own layer ([`DetailArrow`]) beside this one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DetailShortcut {
    Copy,
    CopyMenu,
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
/// state (its toast paints above the sheet). Plain Ctrl/Cmd+C copies an
/// image directly but opens the copy menu on a video; the shifted chord
/// always opens the menu. A text-focused, settings-open or
/// copy-menu-open keyboard decides nothing here (the menu's own keys are
/// handled by `Shell::handle_copy_menu_key` before this decision).
pub(crate) fn detail_shortcut(
    key: &KeyEvent,
    text_focused: bool,
    settings_open: bool,
    sheet_open: bool,
    is_video: bool,
    copy_menu_open: bool,
) -> Option<DetailShortcut> {
    if text_focused || settings_open || copy_menu_open {
        return None;
    }
    match copy_chord(key) {
        Some(CopyChord::Shifted) => return Some(DetailShortcut::CopyMenu),
        Some(CopyChord::Plain) if is_video => return Some(DetailShortcut::CopyMenu),
        Some(CopyChord::Plain) => return Some(DetailShortcut::Copy),
        None => {}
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

/// A detail arrow-key decision. On a video post Left/Right seek ∓10 s
/// (the double-tap thirds path, feedback pill included); on an image
/// Left/Right keep paging posts, and Up/Down page prev/next on every
/// detail post. PgUp/PgDn/Home/End are not arrows and keep their
/// page/first/last arms in `app::on_key` on all posts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DetailArrow {
    SeekBack10,
    SeekForward10,
    PrevPost,
    NextPost,
}

/// Decide a detail arrow key. Precedence mirrors [`detail_shortcut`]:
/// a focused text field, the settings modal or the copy menu own the
/// keyboard and decide nothing here. Seek is gated to video posts
/// with the tags sheet closed (the sheet covers the video controls,
/// like `F`/`M`/`L`); behind the sheet Left/Right fall back to paging,
/// as they always did. Up/Down paging is not sheet-gated.
pub(crate) fn detail_arrow(
    key: &KeyEvent,
    text_focused: bool,
    settings_open: bool,
    copy_menu_open: bool,
    sheet_open: bool,
    is_video: bool,
) -> Option<DetailArrow> {
    if text_focused || settings_open || copy_menu_open {
        return None;
    }
    match key.key {
        Key::Left if is_video && !sheet_open => Some(DetailArrow::SeekBack10),
        Key::Right if is_video && !sheet_open => Some(DetailArrow::SeekForward10),
        Key::Left | Key::Up => Some(DetailArrow::PrevPost),
        Key::Right | Key::Down => Some(DetailArrow::NextPost),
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

/// One copy-menu row's action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CopyAction {
    /// Re-encode the decoded detail image to PNG and copy it.
    ImagePng,
    /// Copy the downloaded image file's original bytes.
    OriginalFile,
    /// Copy the downloaded video file's original bytes.
    VideoFile,
    /// Copy the current desktop video frame as PNG.
    FramePng,
    /// Copy the media file URL.
    FileUrl,
    /// Copy the source page (post) URL.
    PostLink,
    /// Copy the upstream source URL (`Post::source_url`).
    SourceUrl,
}

/// One rendered copy-menu row. Platform/post-impossible rows are absent;
/// not-ready rows are present but `enabled: false` with an honest hint —
/// except the file rows, which stay enabled and download-then-copy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CopyMenuItem {
    pub action: CopyAction,
    pub label: &'static str,
    pub icon: &'static str,
    /// Right-aligned hint: the delivered format/size when knowable from
    /// post metadata without producing bytes, live `Downloading… N% · size`
    /// while a file download runs, else why a disabled row is not ready
    /// (`loading` / `no frame yet`).
    pub hint: Option<String>,
    pub enabled: bool,
}

/// A copy-menu file row chosen before its file was downloaded
/// (download-then-copy): the post/action to copy once the joined registry
/// download lands. The entry `Arc` is held directly, so completion is
/// observed on exactly the download the user joined even if the registry
/// entry is later replaced (new search, cache clear drops the job with
/// the entry — see `clear_detail_media`). One job at a time on the shell;
/// arming another file copy replaces it (the earlier download keeps
/// running in the registry and lands in the cache, it just no longer
/// auto-copies). There is deliberately no cancel-download path: a
/// finished download in the cache is harmless and useful, and registry
/// dedup means re-selecting never downloads twice.
pub(crate) struct PendingCopy {
    pub(crate) post_id: PostId,
    pub(crate) action: CopyAction,
    pub(crate) download: Arc<DetailDownload>,
}

/// What the current post can copy right now, as the shell knows it without
/// producing any bytes (decoded-image readiness, downloaded-file paths,
/// the live desktop frame size).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct CopyAvailability {
    pub image_ready: bool,
    pub image_path: Option<PathBuf>,
    pub video_path: Option<PathBuf>,
    /// The post's file download is running in the model registry (started
    /// by detail loading, a neighbour preload, or an earlier
    /// download-then-copy selection): its progress, with `done: 0` /
    /// `total: None` while the worker is queued and no bytes have landed
    /// yet. `None` when no download is running (never started, finished —
    /// the path then surfaces as `image_path`/`video_path` — or failed).
    pub file_download: Option<DownloadProgress>,
    /// Desktop only: the live session frame's size when its pixels are
    /// readable (Android frames paint into a native surface; the row is
    /// hidden there).
    pub frame_size: Option<(u32, u32)>,
}

fn file_hint(post: &Post) -> Option<String> {
    if let Some(size) = post.file_size {
        return Some(crate::util::format::format_bytes(size));
    }
    post.extension
        .as_deref()
        .filter(|ext| !ext.is_empty())
        .map(|ext| ext.to_ascii_uppercase())
}

/// The right-aligned hint while a file download runs: percent + total
/// size when a total is known (the worker's `Content-Length`, else the
/// post metadata size), else the bytes landed so far.
fn downloading_hint(progress: &DownloadProgress, post: &Post) -> String {
    match progress.total.or(post.file_size).filter(|total| *total > 0) {
        Some(total) => {
            let pct = (progress.done.saturating_mul(100) / total).min(100);
            format!(
                "Downloading… {pct}% · {}",
                crate::util::format::format_bytes(total)
            )
        }
        None if progress.done > 0 => format!(
            "Downloading… · {}",
            crate::util::format::format_bytes(progress.done)
        ),
        None => "Downloading…".to_owned(),
    }
}

/// One original-file menu row (image or video). The row is enabled in
/// every state the platform supports it: downloaded copies at once,
/// anything else starts (or joins) the registry download and copies when
/// it lands — so the hint always carries the metadata file size when the
/// post reports one, downloaded or not.
fn copy_file_item(
    post: &Post,
    path_present: bool,
    file_download: Option<DownloadProgress>,
    action: CopyAction,
    label: &'static str,
    icon: &'static str,
    ready_fallback: &'static str,
) -> CopyMenuItem {
    let hint = if path_present {
        file_hint(post).unwrap_or_else(|| ready_fallback.to_owned())
    } else if let Some(progress) = &file_download {
        downloading_hint(progress, post)
    } else {
        file_hint(post).unwrap_or_else(|| "not downloaded".to_owned())
    };
    CopyMenuItem {
        action,
        label,
        icon,
        hint: Some(hint),
        enabled: true,
    }
}

/// The copy-menu rows for `post` given `availability`, on (`is_android`)
/// or off it. Hidden rows (never dead): a missing URL/source, the
/// original-file row on Android (the pasteboard plan there delivers
/// stills only as a decoded PNG re-encode and video not at all, so no
/// original-bytes form exists), the whole video-file row off desktop
/// (Android plan is `Unsupported` for video), and the frame row on
/// Android (frames are GPU surfaces with no CPU pixels). File rows are
/// enabled in every shown state (download-then-copy covers not-yet /
/// still-downloading files); the still-not-ready rows that stay disabled
/// are the image PNG (`loading`) and the desktop frame (`no frame yet`).
pub(crate) fn copy_menu_items(
    post: &Post,
    availability: &CopyAvailability,
    is_android: bool,
) -> Vec<CopyMenuItem> {
    use crate::view::controls::icons;
    fn non_empty(url: &Option<String>) -> Option<&str> {
        url.as_deref().filter(|url| !url.is_empty())
    }
    let mut items = Vec::new();
    if post.is_video() {
        // The pasteboard plan is `Unsupported` for video on Android (no
        // video clipboard form there), so the row hides there; enablement
        // off Android is the local download, not the plan.
        let video_file_supported =
            leaf_pasteboard::plan_file_delivery(is_android, Some("video/mp4"))
                != leaf_pasteboard::FilePlan::Unsupported;
        if video_file_supported {
            items.push(copy_file_item(
                post,
                availability.video_path.is_some(),
                availability.file_download,
                CopyAction::VideoFile,
                "Copy video file",
                icons::FILE_VIDEO,
                "video",
            ));
        }
        if !is_android {
            let enabled = availability.frame_size.is_some();
            items.push(CopyMenuItem {
                action: CopyAction::FramePng,
                label: "Copy frame",
                icon: icons::FRAME,
                hint: Some(match availability.frame_size {
                    Some((width, height)) => format!("{width}×{height} PNG"),
                    None => "no frame yet".to_owned(),
                }),
                enabled,
            });
        }
        if non_empty(&post.file_url).is_some() {
            items.push(CopyMenuItem {
                action: CopyAction::FileUrl,
                label: "Copy file URL",
                icon: icons::LINK,
                hint: None,
                enabled: true,
            });
        }
    } else {
        items.push(CopyMenuItem {
            action: CopyAction::ImagePng,
            label: "Copy image",
            icon: icons::IMAGE,
            hint: Some(if availability.image_ready {
                // An animated post's PNG row delivers frame 0 only; say so
                // where the original-file row right below it does not have
                // to. (The settled toast names the delivered format too.)
                if post.is_animated_image() {
                    "PNG · frame 0".to_owned()
                } else {
                "PNG".to_owned()
                }
            } else {
                "loading".to_owned()
            }),
            enabled: availability.image_ready,
        });
        if !is_android {
            items.push(copy_file_item(
                post,
                availability.image_path.is_some(),
                availability.file_download,
                CopyAction::OriginalFile,
                "Copy original file",
                icons::FILE_IMAGE,
                "original",
            ));
        }
        if non_empty(&post.file_url).is_some() {
            items.push(CopyMenuItem {
                action: CopyAction::FileUrl,
                label: "Copy image URL",
                icon: icons::LINK,
                hint: None,
                enabled: true,
            });
        }
    }
    if non_empty(&post.post_url).is_some() {
        items.push(CopyMenuItem {
            action: CopyAction::PostLink,
            label: "Copy post link",
            icon: icons::EXTERNAL_LINK,
            hint: None,
            enabled: true,
        });
    }
    if non_empty(&post.source_url).is_some() {
        items.push(CopyMenuItem {
            action: CopyAction::SourceUrl,
            label: "Copy source URL",
            icon: icons::LINK_2,
            hint: None,
            enabled: true,
        });
    }
    items
}

/// The toast line for a copied original file, from a settled outcome only:
/// `{label} copied` (`File` for an image original, `Video file` for a
/// video), plus the exact byte size when the crate held the bytes.
fn file_copied_message(outcome: &leaf_pasteboard::CopyOutcome, label: &'static str) -> String {
    let mut text = format!("{label} copied");
    if let Some(bytes) = outcome.bytes {
        text.push_str(&format!(" · {}", leaf_pasteboard::format_bytes(bytes)));
    }
    text
}

/// The delivered-format label when this post's image is animated:
/// byte-sniff of the downloaded file first (GIF looping extension, WebP
/// animation flag/`ANMF`, APNG `acTL`, `avis`), then a decoded animated
/// image's format (an animated decode under a `png`/extensionless post is
/// an APNG). An extension alone never earns the label — a still WebP must
/// keep the measured-PNG Ctrl+C path, so `webp` by extension is not proof
/// of animation. `None` = not (provably) animated.
fn animated_copy_label(
    post: &Post,
    ready_image: Option<&Image>,
    local_path: Option<&Path>,
) -> Option<&'static str> {
    if post.is_video() {
        return None;
    }
    if let Some(path) = local_path
        && let Some(format) = leafbooru_core::models::sniff_animated_image_file(path)
    {
        return Some(format.label());
    }
    if ready_image.is_some_and(|image| image.is_animated()) {
        return Some(match post.animated_image_format() {
            Some(format) => format.label(),
            // An animated decode whose post names no animated-capable
            // extension is an APNG (the only animated `png`).
            None => leafbooru_core::models::AnimatedImageFormat::Apng.label(),
        });
    }
    None
}

/// How a direct Ctrl+C on an image routes: an animated post with its
/// original file downloaded copies the original bytes (the menu's
/// "Copy original file" semantics), except on Android without a decoded
/// fallback image — there the pasteboard plan can only deliver a decoded
/// PNG, and with no decode ready the honest answer is the still-loading
/// toast on the PNG path, not a failed file copy. Everything else keeps
/// the PNG re-encode path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DetailCopyRoute {
    AnimatedOriginal(&'static str),
    ImagePng,
}

fn detail_copy_route(
    animated_label: Option<&'static str>,
    has_local_file: bool,
    has_ready_image: bool,
    is_android: bool,
) -> DetailCopyRoute {
    match animated_label {
        Some(label) if has_local_file && !(is_android && !has_ready_image) => {
            DetailCopyRoute::AnimatedOriginal(label)
        }
        _ => DetailCopyRoute::ImagePng,
    }
}

/// The toast line for a copied original file, from a settled outcome only.
/// Animated copies name the *delivered* format — the outcome's MIME when
/// the original bytes landed (`GIF copied · 2.4 MB`), the anticipated
/// animated label for an APNG delivered under `image/png`, and an honest
/// `PNG` when Android's plan delivered a decoded still instead of the
/// original animated bytes. Without an animated label this stays the
/// plain `File copied` line.
fn original_copied_message(
    animated_label: Option<&'static str>,
    outcome: &leaf_pasteboard::CopyOutcome,
) -> String {
    let name = if animated_label.is_some()
        && outcome.delivery != leaf_pasteboard::Delivery::OriginalBytes
    {
        "PNG"
    } else {
        match outcome.mime {
            Some("image/gif") => "GIF",
            Some("image/webp") => "WebP",
            Some("image/avif") => "AVIF",
            _ => animated_label.unwrap_or("File"),
        }
    };
    let mut text = format!("{name} copied");
    if let Some(bytes) = outcome.bytes {
        text.push_str(&format!(" · {}", leaf_pasteboard::format_bytes(bytes)));
    }
    text
}

/// The toast label for an original-file copy action.
fn file_copy_label(action: CopyAction) -> &'static str {
    match action {
        CopyAction::VideoFile => "Video file",
        _ => "File",
    }
}

impl Shell {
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
        // Animated images copy their original bytes, not a PNG frame of
        // them: a GIF pasted from Ctrl+C must arrive as a GIF. Stills keep
        // the measured-PNG path below.
        let local_path = match self.detail.paths.get(&post.id) {
            Some(Ok(path)) => Some(path.clone()),
            _ => None,
        };
        let ready = self.ready_detail_image(&post);
        let label = animated_copy_label(&post, ready.as_ref(), local_path.as_deref());
        match detail_copy_route(
            label,
            local_path.is_some(),
            ready.is_some(),
            cfg!(target_os = "android"),
        ) {
            DetailCopyRoute::AnimatedOriginal(label) => {
                self.copy_original_file_with_label(local_path, ready, Some(label), "File", tx)
            }
            DetailCopyRoute::ImagePng => self.copy_ready_image(&post, tx),
        }
    }

    /// The current post's decoded image when it is ready at full tier (the
    /// native full-res handle, else the stored detail decode): the only
    /// tier a copy may use — previews and still-downloading posts never
    /// copy silently.
    fn ready_detail_image(&self, post: &Post) -> Option<Image> {
        self.detail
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
            })
    }

    /// Copy the ready detail image as PNG re-encoded by leaf-pasteboard
    /// (the direct Ctrl+C path and the menu's Copy image row). A
    /// still-loading post toasts "Still loading…" instead of copying.
    fn copy_ready_image(&mut self, post: &Post, tx: &mut Tx) -> bool {
        let Some(image) = self.ready_detail_image(post) else {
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

    /// What the current post can copy right now (see [`CopyAvailability`]).
    pub(crate) fn copy_availability(&self, post: &Post) -> CopyAvailability {
        let id = post.id;
        let frame_size = if post.is_video() {
            self.detail
                .video
                .as_ref()
                .filter(|(video_id, _)| *video_id == id)
                .and_then(|(_, session)| {
                    let (width, height) = session.pixels().size();
                    (width > 0 && height > 0).then_some((width, height))
                })
        } else {
            None
        };
        let mut image_path = if post.is_video() {
            None
        } else {
            match self.detail.paths.get(&id) {
                Some(Ok(path)) => Some(path.clone()),
                _ => None,
            }
        };
        let mut video_path = if post.is_video() {
            self.detail.video_paths.get(&id).cloned()
        } else {
            None
        };
        // A registry download the shell maps have not caught up with yet
        // (it finished while another post was showing): a finished entry's
        // path is the downloaded file; a running one reports progress for
        // the download-then-copy row. A failed entry is neither — the row
        // falls back to its not-downloaded state and re-selecting retries.
        let mut file_download = None;
        let local_path = if post.is_video() {
            &video_path
        } else {
            &image_path
        };
        if local_path.is_none()
            && let Some(model) = self.model()
            && let Some(entry) = model.detail_download(id)
        {
            match entry.result() {
                Some(Ok(path)) => {
                    if post.is_video() {
                        video_path = Some(path);
                    } else {
                        image_path = Some(path);
                    }
                }
                Some(Err(_)) => {}
                None => {
                    file_download = Some(model.detail_progress(id).unwrap_or(DownloadProgress {
                        done: 0,
                        total: None,
                    }));
                }
            }
        }
        CopyAvailability {
            image_ready: self.ready_detail_image(post).is_some(),
            image_path,
            video_path,
            file_download,
            frame_size,
        }
    }

    /// The current post's menu items (platform = this build's target), or
    /// `None` when detail shows no post.
    pub(crate) fn current_copy_items(&self) -> Option<Vec<CopyMenuItem>> {
        let post = self.model()?.post_at(self.detail.index)?;
        let availability = self.copy_availability(&post);
        Some(copy_menu_items(
            &post,
            &availability,
            cfg!(target_os = "android"),
        ))
    }

    /// Open the copy menu on the current post, selected on its first
    /// enabled row. A post with nothing to copy at all toasts instead of
    /// opening an empty card.
    pub(crate) fn open_copy_menu(&mut self, tx: &mut Tx) -> bool {
        let Some(items) = self.current_copy_items() else {
            return false;
        };
        if items.is_empty() {
            self.show_text_toast("Nothing to copy", tx.clock());
            return true;
        }
        let selected = items
            .iter()
            .position(|item| item.enabled)
            .unwrap_or(0);
        self.detail.copy_menu = Some(CopyMenuState { selected });
        self.detail.chrome_dirty = true;
        true
    }

    /// Close the copy menu silently (Esc, scrim tap/click, selection).
    pub(crate) fn close_copy_menu(&mut self) {
        self.detail.copy_menu = None;
    }

    /// Run one menu row: copy through leaf-pasteboard (or, for the desktop
    /// frame, its PNG encoder + a direct offer, the same shape the crate
    /// uses internally) and toast the settled outcome. Most rows close the
    /// menu first; a file row whose download has not landed keeps the menu
    /// open showing live progress instead (see
    /// [`Self::apply_copy_file_action`]). Returns whether the action was
    /// consumed.
    pub(crate) fn apply_copy_action(&mut self, action: CopyAction, tx: &mut Tx) -> bool {
        let Some(post) = self
            .model()
            .and_then(|model| model.post_at(self.detail.index))
        else {
            self.close_copy_menu();
            return false;
        };
        match action {
            CopyAction::OriginalFile | CopyAction::VideoFile => {
                self.apply_copy_file_action(&post, action, tx)
            }
            _ => self.apply_copy_action_now(&post, action, tx),
        }
    }

    /// Every non-file menu row: close the menu, then act at once.
    fn apply_copy_action_now(&mut self, post: &Post, action: CopyAction, tx: &mut Tx) -> bool {
        self.close_copy_menu();
        match action {
            CopyAction::ImagePng => self.copy_ready_image(post, tx),
            CopyAction::OriginalFile | CopyAction::VideoFile => unreachable!("file rows"),
            CopyAction::FramePng => self.copy_video_frame(post, tx),
            CopyAction::FileUrl => {
                let success = if post.is_video() {
                    "Video link copied"
                } else {
                    "Image link copied"
                };
                self.copy_url(post.file_url.as_deref(), success, tx)
            }
            CopyAction::PostLink => self.copy_url(post.post_url.as_deref(), "Post link copied", tx),
            CopyAction::SourceUrl => {
                self.copy_url(post.source_url.as_deref(), "Source link copied", tx)
            }
        }
    }

    /// A file row (Copy video file / Copy original file): with the file
    /// downloaded, close the menu and copy now (superseding any pending
    /// download-then-copy for this post). Otherwise arm the pending copy:
    /// start (or join) the registry download and keep the menu open so
    /// the row shows live progress; closing the menu, paging away or
    /// leaving detail never cancels it — `poll_pending_copy` dispatches
    /// the copy when the download lands.
    fn apply_copy_file_action(&mut self, post: &Post, action: CopyAction, tx: &mut Tx) -> bool {
        let availability = self.copy_availability(post);
        let (path, fallback) = match action {
            CopyAction::VideoFile => (availability.video_path, None),
            _ => (availability.image_path, self.ready_detail_image(post)),
        };
        if let Some(path) = path {
            self.close_copy_menu();
            if self
                .pending_copy
                .as_ref()
                .is_some_and(|job| job.post_id == post.id)
            {
                self.pending_copy = None;
            }
            return self.copy_original_file(Some(path), fallback, action, tx);
        }
        self.arm_pending_copy(post, action, tx)
    }

    /// Start (or join) the registry download for a download-then-copy
    /// selection and remember the intent. Joining is the registry's job:
    /// a running entry is reused as-is (never a parallel re-download —
    /// a streaming video's mpv session is a separate HTTP fetch and does
    /// not count), a failed entry starts one fresh attempt. Selecting
    /// again while running just re-affirms the same job.
    fn arm_pending_copy(&mut self, post: &Post, action: CopyAction, tx: &mut Tx) -> bool {
        let Some(model) = self.model().cloned() else {
            self.show_text_toast("Download failed", tx.clock());
            return true;
        };
        if action == CopyAction::OriginalFile {
            // The copy explicitly wants the bytes: the large-image gate
            // must not hold the download this selection asked for.
            self.approve_large_image(post.id);
        }
        let download = Self::start_detail_download(&model, post.id, post.is_video());
        self.pending_copy = Some(PendingCopy {
            post_id: post.id,
            action,
            download,
        });
        true
    }

    /// Settle a pending download-then-copy from the poll tick, on
    /// whatever page the user is on now. Running: nothing (the menu row
    /// reads registry progress each frame; progress revisions repaint in
    /// `app::poll`). Landed: store the path like a detail answer would
    /// (a video keeps its streaming session — only the copy uses the
    /// file), close the menu if it is still open on this post, and
    /// dispatch the pasteboard copy (its own settled outcome toasts
    /// `Video file copied · …` / `File copied · …`). Failed: toast
    /// `Download failed` and drop the job — an open menu's row falls
    /// back to its not-downloaded hint and can be selected again to
    /// retry. Returns true when a job settled.
    pub(crate) fn poll_pending_copy(&mut self, tx: &mut Tx) -> bool {
        let Some(job) = self.pending_copy.as_ref() else {
            return false;
        };
        let (post_id, action, download) = (job.post_id, job.action, Arc::clone(&job.download));
        let Some(result) = download.result() else {
            return false;
        };
        self.pending_copy = None;
        let is_current = self.page == Page::Detail && self.current_detail_id() == Some(post_id);
        match result {
            Ok(path) => {
                if is_current {
                    self.close_copy_menu();
                }
                if action == CopyAction::VideoFile {
                    // Insert directly: `store_video_path` also clears the
                    // full-image handle, which may belong to the post the
                    // user has since paged to.
                    self.detail.video_paths.insert(post_id, path.clone());
                } else {
                    self.store_detail_path(post_id, Ok(path.clone()));
                    if is_current {
                        // No Latest waiter may exist (gated image, or the
                        // waiter was superseded): decode from the path
                        // we just stored.
                        self.ensure_detail_media();
                    }
                }
                let fallback = if action == CopyAction::OriginalFile {
                    self.model()
                        .and_then(|model| {
                            model
                                .posts_snapshot()
                                .into_iter()
                                .find(|post| post.id == post_id)
                        })
                        .and_then(|post| self.ready_detail_image(&post))
                } else {
                    None
                };
                self.copy_original_file(Some(path), fallback, action, tx)
            }
            Err(_) => {
                if let Some(model) = self.model().cloned() {
                    model.retain_detail_progress(|keep| keep != post_id);
                }
                self.show_text_toast("Download failed", tx.clock());
                true
            }
        }
    }

    /// Whether poll must keep waking for a copy download: a pending job
    /// is running (its settlement toasts/dispatches even from the grid),
    /// or the open copy menu's post has a registry download running
    /// (the row's live progress). The registry worker thread has no
    /// waker, so without this pump a paused streamed video would sleep
    /// through both the progress updates and the completion.
    pub(crate) fn copy_download_visible(&self) -> bool {
        if self.pending_copy.is_some() {
            return true;
        }
        if self.detail.copy_menu.is_none() {
            return false;
        }
        self.model()
            .and_then(|model| model.post_at(self.detail.index))
            .is_some_and(|post| self.copy_availability(&post).file_download.is_some())
    }

    /// Copy a downloaded file's original bytes. A missing path toasts
    /// instead of guessing (defensive: the file-row paths arm a download
    /// instead of reaching here pathless).
    fn copy_original_file(
        &mut self,
        path: Option<PathBuf>,
        fallback_image: Option<Image>,
        action: CopyAction,
        tx: &mut Tx,
    ) -> bool {
        self.copy_original_file_with_label(
            path,
            fallback_image,
            None,
            file_copy_label(action),
            tx,
        )
    }

    /// [`Self::copy_original_file`] with the anticipated animated-format
    /// label, when the post is animated: the toast then names the delivered
    /// format from the settled outcome (see `original_copied_message`).
    fn copy_original_file_with_label(
        &mut self,
        path: Option<PathBuf>,
        fallback_image: Option<Image>,
        animated_label: Option<&'static str>,
        label: &'static str,
        tx: &mut Tx,
    ) -> bool {
        let Some(path) = path else {
            self.show_text_toast("Not downloaded yet", tx.clock());
            return true;
        };
        self.pasteboard.copy_file_bytes(
            path,
            fallback_image,
            Box::new(move |s: &mut Shell, res, tx| {
                let text = match res {
                    Ok(outcome) => match animated_label {
                        Some(animated) => original_copied_message(Some(animated), &outcome),
                        None => file_copied_message(&outcome, label),
                    },
                    Err(_) => "Copy failed".to_owned(),
                };
                s.show_text_toast(text, tx.clock());
            }),
        );
        true
    }

    /// Copy the current video frame as PNG. Desktop frames live in the
    /// session's `Pixels` handle (`VideoSession::pixels` +
    /// `Pixels::to_rgba`, worker backend), so the pixels are already on
    /// the UI thread: encode them here and offer the exact byte count.
    /// Android sessions paint into a native surface and their `Pixels`
    /// stay empty, so this toasts instead — the menu hides the row there.
    fn copy_video_frame(&mut self, post: &Post, tx: &mut Tx) -> bool {
        let frame = self
            .detail
            .video
            .as_ref()
            .filter(|(id, _)| *id == post.id)
            .and_then(|(_, session)| session.pixels().to_rgba());
        let Some((width, height, rgba)) = frame else {
            self.show_text_toast("No frame to copy", tx.clock());
            return true;
        };
        let Ok(bytes) = leaf_pasteboard::encode_png_rgba(width, height, &rgba) else {
            self.show_text_toast("Copy failed", tx.clock());
            return true;
        };
        if bytes.len() > leaf_pasteboard::MAX_FORMAT_BYTES {
            self.show_text_toast("Copy failed", tx.clock());
            return true;
        }
        let outcome = leaf_pasteboard::CopyOutcome {
            mime: Some("image/png"),
            bytes: Some(bytes.len()),
            width: Some(width),
            height: Some(height),
            delivery: leaf_pasteboard::Delivery::EncodedPng,
        };
        tx.copy_formats_then(
            rune::ClipboardOffer::new().mime("image/png", bytes),
            move |s: &mut Shell, res, tx| {
                let text = match res {
                    Ok(_) => leaf_pasteboard::image_copied_message(&outcome),
                    Err(_) => "Copy failed".to_owned(),
                };
                s.show_text_toast(text, tx.clock());
            },
        );
        true
    }

    /// The copy menu owns the keyboard while open (called from `on_key`
    /// before every other detail key, settings' Escape above it excepted):
    /// arrows move among enabled rows (wrapping), Enter/Space/digits 1–5
    /// activate, Escape closes — and closes before the zoom/sheet/detail
    /// stack, which is also the Android back route. Every other key is
    /// inert. Always consumed while the menu is open.
    pub(crate) fn handle_copy_menu_key(&mut self, key: &KeyEvent, tx: &mut Tx) -> bool {
        let Some(items) = self.current_copy_items() else {
            self.close_copy_menu();
            return true;
        };
        let selected = self
            .detail
            .copy_menu
            .map(|menu| menu.selected.min(items.len().saturating_sub(1)))
            .unwrap_or(0);
        let enabled_at = |index: usize| items.get(index).is_some_and(|item| item.enabled);
        let step = |from: usize, delta: i32| -> usize {
            if items.is_empty() {
                return 0;
            }
            let len = items.len() as i32;
            let mut next = (from as i32 + delta).rem_euclid(len) as usize;
            while !enabled_at(next) {
                next = (next as i32 + delta).rem_euclid(len) as usize;
                if next == from {
                    break;
                }
            }
            next
        };
        match &key.key {
            Key::Escape => {
                self.close_copy_menu();
            }
            Key::Up => {
                if let Some(menu) = &mut self.detail.copy_menu {
                    menu.selected = step(selected, -1);
                }
            }
            Key::Down => {
                if let Some(menu) = &mut self.detail.copy_menu {
                    menu.selected = step(selected, 1);
                }
            }
            Key::Enter => {
                if enabled_at(selected) {
                    let _ = self.apply_copy_action(items[selected].action, tx);
                }
            }
            _ if plain_char(key) == Some(' ') => {
                if enabled_at(selected) {
                    let _ = self.apply_copy_action(items[selected].action, tx);
                }
            }
            _ => {
                if let Some(digit) = plain_char(key).and_then(|ch| ch.to_digit(10)) {
                    let index = digit.saturating_sub(1) as usize;
                    if enabled_at(index) {
                        let _ = self.apply_copy_action(items[index].action, tx);
                    }
                }
            }
        }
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
        let url = post
            .file_url
            .as_deref()
            .filter(|url| !url.is_empty())
            .or_else(|| post.post_url.as_deref().filter(|url| !url.is_empty()));
        self.copy_url(url, success, tx)
    }

    /// Copy one exact URL as text (a menu link row). A missing URL toasts
    /// instead of guessing another tier.
    fn copy_url(&mut self, url: Option<&str>, success: &'static str, tx: &mut Tx) -> bool {
        let Some(url) = url.filter(|url| !url.is_empty()).map(str::to_owned) else {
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
            DetailShortcut::CopyMenu => self.open_copy_menu(tx),
            DetailShortcut::ToggleSheet => {
                self.detail.sheet = !self.detail.sheet;
                // The tag menu belongs to the sheet it opened from.
                self.detail.tag_menu = None;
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

    /// Apply a decided detail arrow. Always consumed: the decision
    /// already applied the precedence guards, so `app::on_key` must
    /// not fall through to its old paging arms for an undecided arrow.
    pub(crate) fn apply_detail_arrow(&mut self, action: DetailArrow, tx: &mut Tx) -> bool {
        match action {
            DetailArrow::SeekBack10 => self.seek_video_with_feedback(-10.0, tx.clock()),
            DetailArrow::SeekForward10 => self.seek_video_with_feedback(10.0, tx.clock()),
            DetailArrow::PrevPost => self.step_detail(-1),
            DetailArrow::NextPost => self.step_detail(1),
        }
        true
    }

    /// The decided detail arrow for `key` in the current state.
    pub(crate) fn detail_arrow_for(
        &self,
        key: &KeyEvent,
        text_focused: bool,
    ) -> Option<DetailArrow> {
        detail_arrow(
            key,
            text_focused,
            self.settings.open,
            self.detail.copy_menu.is_some(),
            self.detail.sheet,
            self.current_post_is_video(),
        )
    }

    /// The decided detail shortcut for `key` in the current state.
    pub(crate) fn detail_shortcut_for(
        &self,
        key: &KeyEvent,
        text_focused: bool,
    ) -> Option<DetailShortcut> {
        detail_shortcut(
            key,
            text_focused,
            self.settings.open,
            self.detail.sheet,
            self.current_post_is_video(),
            self.detail.copy_menu.is_some(),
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

    fn copy_shift_key() -> KeyEvent {
        KeyEvent {
            key: Key::Command('c'),
            mods: Mods {
                cmd: true,
                ctrl: true,
                shift: true,
                ..Default::default()
            },
        }
    }

    fn esc_key() -> KeyEvent {
        KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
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
        let expected_png =
            leaf_pasteboard::encode_png_rgba(2, 1, &pixels).expect("reference encode");
        let payload = write
            .clipboard_offer()
            .and_then(|offer| offer.resolve("image/png"))
            .expect("the queued offer carries image/png");
        assert_eq!(payload, expected_png, "queued payload is our measured PNG");
        let copy_id = write.id().expect("completion id");
        assert!(
            toast_text(&rt).is_none(),
            "no toast before the write settles"
        );

        assert!(rt.complete_copy(copy_id, Ok(())));
        frame(&mut rt, 2);
        assert_eq!(
            toast_text(&rt).as_deref(),
            Some(
                format!(
                    "Image copied · 2×1 · {}",
                    leaf_pasteboard::format_bytes(expected_png.len())
                )
                .as_str()
            )
        );
    }

    #[test]
    fn animated_copy_route_prefers_original_bytes_with_android_fallback() {
        // Desktop, animated, downloaded: original bytes win.
        assert_eq!(
            detail_copy_route(Some("GIF"), true, true, false),
            DetailCopyRoute::AnimatedOriginal("GIF")
        );
        assert_eq!(
            detail_copy_route(Some("WebP"), true, false, false),
            DetailCopyRoute::AnimatedOriginal("WebP"),
            "desktop needs no decoded fallback to copy the file"
        );
        // Android with a decoded fallback: still routes to the file copy,
        // whose plan delivers a decoded PNG (toast says PNG).
        assert_eq!(
            detail_copy_route(Some("GIF"), true, true, true),
            DetailCopyRoute::AnimatedOriginal("GIF")
        );
        // Android without one: the PNG path's still-loading toast is the
        // honest answer, not a doomed file copy.
        assert_eq!(
            detail_copy_route(Some("GIF"), true, false, true),
            DetailCopyRoute::ImagePng
        );
        // Not downloaded, or not animated: PNG path unchanged.
        assert_eq!(
            detail_copy_route(Some("GIF"), false, true, false),
            DetailCopyRoute::ImagePng
        );
        assert_eq!(
            detail_copy_route(None, true, true, false),
            DetailCopyRoute::ImagePng
        );
        assert_eq!(
            detail_copy_route(None, false, false, true),
            DetailCopyRoute::ImagePng
        );
    }

    #[test]
    fn original_copied_message_names_the_delivered_format() {
        let outcome = |mime, bytes, delivery| leaf_pasteboard::CopyOutcome {
            mime,
            bytes,
            width: None,
            height: None,
            delivery,
        };
        use leaf_pasteboard::Delivery;
        // Original animated bytes: format + measured size.
        assert_eq!(
            original_copied_message(
                Some("GIF"),
                &outcome(Some("image/gif"), Some(2048), Delivery::OriginalBytes)
            ),
            "GIF copied · 2.0 KB"
        );
        assert_eq!(
            original_copied_message(
                Some("WebP"),
                &outcome(Some("image/webp"), Some(512), Delivery::OriginalBytes)
            ),
            "WebP copied · 512 B"
        );
        // APNG original bytes travel under image/png; the anticipated
        // label names them.
        assert_eq!(
            original_copied_message(
                Some("APNG"),
                &outcome(Some("image/png"), Some(1024), Delivery::OriginalBytes)
            ),
            "APNG copied · 1.0 KB"
        );
        // Android decode fallback: PNG is what landed, size unknown.
        assert_eq!(
            original_copied_message(Some("GIF"), &outcome(None, None, Delivery::RuneImage)),
            "PNG copied"
        );
        // No animated label: the plain File line (still/video menu rows).
        assert_eq!(
            file_copied_message(
                &outcome(Some("image/jpeg"), Some(504), Delivery::OriginalBytes),
                "File"
            ),
            "File copied · 504 B"
        );
        assert_eq!(
            file_copied_message(
                &outcome(Some("video/mp4"), None, Delivery::OriginalBytes),
                "File"
            ),
            "File copied"
        );
    }

    #[test]
    fn ctrl_c_on_downloaded_gif_copies_original_bytes_and_toasts_gif() {
        let env = TestEnv::new("copy-animated-gif");
        let mut shell = env.shell_with_posts(20);
        shell.open_detail(0);
        let id = shell.current_detail_id().expect("current post");
        ready_image(&mut shell, id);
        // A GIF file: magic + NETSCAPE2.0 looping extension (the sniff
        // marker) + filler. The pasteboard delivers these bytes untouched.
        let mut bytes = b"GIF89a".to_vec();
        bytes.extend([1, 0, 1, 0, 0, 0, 0]);
        bytes.extend(b"NETSCAPE2.0");
        bytes.extend(std::iter::repeat_n(7u8, 500));
        let path = std::env::temp_dir().join(format!(
            "leafbooru-copy-gif-test-{}.gif",
            std::process::id()
        ));
        std::fs::write(&path, &bytes).expect("write gif fixture");
        let cleanup = path.clone();
        shell.store_detail_path(id, Ok(path));
        let mut rt = runtime(shell);

        rt.key(copy_key());
        // The original-bytes read settles on the pasteboard worker via poll.
        let mut payload = None;
        let mut copy_id = None;
        // Generous bound: the worker thread settling the file read races
        // the (virtual-time) frames under parallel test load.
        for _ in 0..2000 {
            frame(&mut rt, 1);
            if let Some(write) = rt.take_copy_request() {
                payload = write
                    .clipboard_offer()
                    .and_then(|offer| offer.resolve("image/gif"));
                copy_id = write.id();
                break;
            }
        }
        assert_eq!(
            payload.as_deref(),
            Some(bytes.as_slice()),
            "Ctrl+C on a GIF delivers the original GIF bytes, not a PNG frame"
        );
        assert!(rt.complete_copy(copy_id.expect("completion id"), Ok(())));
        frame(&mut rt, 2);
        assert_eq!(
            toast_text(&rt).as_deref(),
            Some(
                format!(
                    "GIF copied · {}",
                    leaf_pasteboard::format_bytes(bytes.len())
                )
                .as_str()
            )
        );
        let _ = std::fs::remove_file(&cleanup);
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
    fn ctrl_c_on_video_opens_copy_menu_then_enter_copies_file_link() {
        let env = TestEnv::new("copy-video-menu");
        let mut shell = env.shell_with_posts(20);
        let (index, url) = video_index(&shell);
        shell.open_detail(index);
        // Freeze "streaming, no frame, not downloaded" (the fixture
        // download otherwise outruns the assertion): no path, no live
        // request, and a guard against poll restarting either.
        let video_id = shell.current_detail_id().expect("current post");
        shell.detail.video_paths.remove(&video_id);
        shell.detail.video = None;
        shell.detail.video_request = None;
        shell.detail.video_state = crate::state::VideoState::Idle;
        shell.detail.requests.insert(video_id, 999);
        let mut rt = runtime(shell);

        // Plain Ctrl+C on a video asks first: the menu opens, nothing is
        // copied yet.
        rt.key(copy_key());
        frame(&mut rt, 2);
        assert!(rt.state.detail.copy_menu.is_some(), "Ctrl+C opens the copy menu on video");
        assert!(rt.find("copy-menu").is_some(), "the menu card mounts");
        assert!(
            rt.take_copy_request().is_none(),
            "opening the menu copies nothing"
        );
        // The streaming fixture video is not downloaded and has no live
        // frame: the file row is enabled (download-then-copy) and
        // selected first, the frame row is disabled. Down skips the
        // frame to the file URL; Enter there copies exactly the old
        // direct-copy link.
        let items = rt.state.current_copy_items().expect("items");
        let selected = rt.state.detail.copy_menu.expect("menu").selected;
        assert_eq!(items[selected].action, CopyAction::VideoFile);
        rt.key(KeyEvent {
            key: Key::Down,
            mods: Mods::default(),
        });
        frame(&mut rt, 1);
        let selected = rt.state.detail.copy_menu.expect("menu").selected;
        assert_eq!(items[selected].action, CopyAction::FileUrl);

        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        frame(&mut rt, 2);
        assert!(rt.state.detail.copy_menu.is_none(), "selection closes the menu");
        let write = rt.take_copy_request().expect("Enter queues a text write");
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
            detail_shortcut(key, text, settings, sheet, video, false)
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
        assert_eq!(decide(&copy_shift_key(), true, false, false, false), None);
        assert_eq!(decide(&copy_shift_key(), false, true, false, false), None);
        // Copy works with the sheet open; the chord + media kind route it:
        // plain on an image copies directly, plain on a video and the
        // shifted chord on either kind open the menu.
        assert_eq!(decide(&copy_key(), false, false, true, false), Some(DetailShortcut::Copy));
        assert_eq!(decide(&copy_key(), false, false, false, false), Some(DetailShortcut::Copy));
        assert_eq!(decide(&copy_key(), false, false, true, true), Some(DetailShortcut::CopyMenu));
        assert_eq!(decide(&copy_key(), false, false, false, true), Some(DetailShortcut::CopyMenu));
        assert_eq!(decide(&copy_shift_key(), false, false, false, false), Some(DetailShortcut::CopyMenu));
        assert_eq!(decide(&copy_shift_key(), false, false, true, true), Some(DetailShortcut::CopyMenu));
        // While the menu is open this layer decides nothing (its own keys
        // own the keyboard before the decision runs).
        assert_eq!(
            detail_shortcut(&copy_key(), false, false, false, false, true),
            None,
            "menu open: copy chord inert here"
        );
        assert_eq!(
            detail_shortcut(&tab, false, false, false, false, true),
            None,
            "menu open: Tab does not toggle the sheet"
        );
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
            assert_eq!(
                decide(&text_key(key), false, false, false, true),
                Some(want),
                "{key}"
            );
            assert_eq!(
                decide(&text_key(key), false, false, false, false),
                None,
                "{key} on an image"
            );
            assert_eq!(
                decide(&text_key(key), false, false, true, true),
                None,
                "{key} behind the sheet"
            );
            assert_eq!(
                decide(
                    &shifted(&key.to_ascii_uppercase()),
                    false,
                    false,
                    false,
                    true
                ),
                Some(want),
                "{key} shifted"
            );
        }
        // Existing bindings are not this layer's business.
        for key in [
            text_key(" "),
            text_key("x"),
            KeyEvent {
                key: Key::Escape,
                mods: Mods::default(),
            },
            KeyEvent {
                key: Key::Left,
                mods: Mods::default(),
            },
            KeyEvent {
                key: Key::Right,
                mods: Mods::default(),
            },
        ] {
            assert_eq!(decide(&key, false, false, false, true), None, "{key:?}");
        }
    }

    fn arrow_event(key: Key) -> KeyEvent {
        KeyEvent {
            key,
            mods: Mods::default(),
        }
    }

    #[test]
    fn detail_arrow_decisions_by_kind_sheet_and_guards() {
        let decide = |key: Key, text: bool, settings: bool, menu: bool, sheet: bool, video: bool| {
            detail_arrow(
                &arrow_event(key),
                text,
                settings,
                menu,
                sheet,
                video,
            )
        };
        // Video: Left/Right seek, Up/Down page.
        assert_eq!(
            decide(Key::Left, false, false, false, false, true),
            Some(DetailArrow::SeekBack10)
        );
        assert_eq!(
            decide(Key::Right, false, false, false, false, true),
            Some(DetailArrow::SeekForward10)
        );
        assert_eq!(
            decide(Key::Up, false, false, false, false, true),
            Some(DetailArrow::PrevPost)
        );
        assert_eq!(
            decide(Key::Down, false, false, false, false, true),
            Some(DetailArrow::NextPost)
        );
        // Image: all four arrows page, Left/Right exactly as before.
        assert_eq!(
            decide(Key::Left, false, false, false, false, false),
            Some(DetailArrow::PrevPost)
        );
        assert_eq!(
            decide(Key::Right, false, false, false, false, false),
            Some(DetailArrow::NextPost)
        );
        assert_eq!(
            decide(Key::Up, false, false, false, false, false),
            Some(DetailArrow::PrevPost)
        );
        assert_eq!(
            decide(Key::Down, false, false, false, false, false),
            Some(DetailArrow::NextPost)
        );
        // Sheet open: seek falls back to paging on video (the sheet
        // covers the controls, like F/M/L); Up/Down paging unchanged.
        assert_eq!(
            decide(Key::Left, false, false, false, true, true),
            Some(DetailArrow::PrevPost)
        );
        assert_eq!(
            decide(Key::Right, false, false, false, true, true),
            Some(DetailArrow::NextPost)
        );
        assert_eq!(
            decide(Key::Down, false, false, false, true, true),
            Some(DetailArrow::NextPost)
        );
        // Guards own every arrow: text focus, settings, copy menu.
        for key in [Key::Left, Key::Right, Key::Up, Key::Down] {
            assert_eq!(decide(key.clone(), true, false, false, false, true), None, "{key:?} text");
            assert_eq!(decide(key.clone(), false, true, false, false, true), None, "{key:?} settings");
            assert_eq!(decide(key.clone(), false, false, true, false, true), None, "{key:?} menu");
            assert_eq!(decide(key.clone(), true, false, false, false, false), None, "{key:?} image text");
        }
        // Non-arrows are not this layer: PgUp/PgDn/Home/End keep their arms.
        for key in [Key::PageUp, Key::PageDown, Key::Home, Key::End] {
            assert_eq!(decide(key.clone(), false, false, false, false, true), None, "{key:?}");
            assert_eq!(decide(key.clone(), false, false, false, false, false), None, "{key:?} image");
        }
    }

    #[test]
    fn arrows_seek_on_video_posts_and_page_with_up_down() {
        let env = TestEnv::new("arrows-video");
        let mut shell = env.shell_with_posts(20);
        let (index, _url) = video_index(&shell);
        shell.detail.width = 1280.0;
        shell.detail.height = 800.0;
        shell.open_detail(index);
        let id = shell.current_detail_id().expect("current post");
        shell.detail.video_request = Some((id, 3));
        shell.detail.video_state = crate::state::VideoState::Paused;
        let mut rt = runtime(shell);
        assert_eq!(rt.state.detail.index, index);

        // Left/Right seek with the double-tap feedback pill; no paging.
        rt.key(arrow_event(Key::Left));
        frame(&mut rt, 3);
        assert_eq!(rt.state.detail.index, index, "Left on video seeks, never pages");
        assert_eq!(rt.state.detail_feedback_kind_code(), Some(0), "-10s pill");
        rt.key(arrow_event(Key::Right));
        frame(&mut rt, 3);
        assert_eq!(rt.state.detail.index, index);
        assert_eq!(rt.state.detail_feedback_kind_code(), Some(1), "+10s pill");

        // Up/Down page on video too.
        rt.key(arrow_event(Key::Down));
        frame(&mut rt, 40);
        assert_eq!(rt.state.detail.index, index + 1, "Down pages to the next post");
        rt.key(arrow_event(Key::Up));
        frame(&mut rt, 40);
        assert_eq!(rt.state.detail.index, index, "Up pages back");

        // PgDn keeps paging on video (unchanged everywhere).
        rt.key(arrow_event(Key::PageDown));
        frame(&mut rt, 40);
        assert_eq!(rt.state.detail.index, index + 1, "PgDn still pages on video");
    }

    #[test]
    fn arrows_page_on_images_and_settings_owns_them() {
        let env = TestEnv::new("arrows-image");
        let mut shell = env.shell_with_posts(20);
        let index = {
            let tiles = shell.grid.tiles.borrow();
            tiles
                .iter()
                .enumerate()
                .find(|(index, tile)| *index > 0 && !tile.video)
                .map(|(index, _)| index)
                .expect("fixture image past the first post")
        };
        shell.detail.width = 1280.0;
        shell.detail.height = 800.0;
        shell.open_detail(index);
        let mut rt = runtime(shell);

        rt.key(arrow_event(Key::Left));
        frame(&mut rt, 40);
        assert_eq!(rt.state.detail.index, index - 1, "Left pages on images");
        rt.key(arrow_event(Key::Right));
        frame(&mut rt, 40);
        assert_eq!(rt.state.detail.index, index, "Right pages on images");
        rt.key(arrow_event(Key::Down));
        frame(&mut rt, 40);
        assert_eq!(rt.state.detail.index, index + 1, "Down pages on images");
        rt.key(arrow_event(Key::Up));
        frame(&mut rt, 40);
        assert_eq!(rt.state.detail.index, index, "Up pages on images");

        // While settings is open, arrows are inert in detail: no seek
        // feedback, no paging behind the modal.
        let env = TestEnv::new("arrows-settings-guard");
        let mut shell = env.shell_with_posts(20);
        let (index, _url) = video_index(&shell);
        shell.detail.width = 1280.0;
        shell.detail.height = 800.0;
        shell.open_detail(index);
        let id = shell.current_detail_id().expect("current post");
        shell.detail.video_request = Some((id, 3));
        shell.detail.video_state = crate::state::VideoState::Paused;
        shell.settings.open = true;
        let mut rt = runtime(shell);
        for key in [Key::Left, Key::Right, Key::Down] {
            rt.key(arrow_event(key.clone()));
            frame(&mut rt, 3);
            assert_eq!(rt.state.detail.index, index, "{key:?} inert behind settings");
            assert_eq!(rt.state.detail_feedback_kind_code(), None, "{key:?} no seek pill");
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

    #[test]
    fn copy_chord_distinguishes_shift_by_mods_only() {
        // At the pin, `is_command('c')` matches both chords; `mods.shift`
        // is the sole distinguisher (rune-edit `keys.rs`).
        assert!(is_copy_command(&copy_key()));
        assert!(is_copy_command(&copy_shift_key()));
        assert_eq!(copy_chord(&copy_key()), Some(CopyChord::Plain));
        assert_eq!(copy_chord(&copy_shift_key()), Some(CopyChord::Shifted));
        assert_eq!(copy_chord(&text_key("c")), None, "plain typing is no chord");
        // A menu-open keyboard decides no detail shortcut at all.
        for key in [copy_key(), copy_shift_key()] {
            assert_eq!(
                detail_shortcut(&key, false, false, false, false, true),
                None,
                "{key:?}"
            );
        }
    }

    fn fixture_post(env: &TestEnv) -> Post {
        env.shell_with_posts(20)
            .model()
            .and_then(|model| model.post_at(0))
            .expect("fixture post")
            .clone()
    }

    fn actions(items: &[CopyMenuItem]) -> Vec<CopyAction> {
        items.iter().map(|item| item.action).collect()
    }

    #[test]
    fn menu_items_image_desktop_ready_and_downloaded() {
        let env = TestEnv::new("menu-items-image");
        let mut post = fixture_post(&env);
        post.source_url = Some("https://example.invalid/src/1".to_owned());
        post.file_size = Some(12_345);
        let availability = CopyAvailability {
            image_ready: true,
            image_path: Some("/cache/full.jpg".into()),
            video_path: None,
            file_download: None,
            frame_size: None,
        };
        let items = copy_menu_items(&post, &availability, false);
        assert_eq!(
            actions(&items),
            [
                CopyAction::ImagePng,
                CopyAction::OriginalFile,
                CopyAction::FileUrl,
                CopyAction::PostLink,
                CopyAction::SourceUrl,
            ]
        );
        assert!(items.iter().all(|item| item.enabled), "{items:?}");
        assert_eq!(items[0].hint.as_deref(), Some("PNG"));
        assert_eq!(
            items[1].hint.as_deref(),
            Some(crate::util::format::format_bytes(12_345).as_str()),
            "the original row hints the metadata file size, no bytes produced"
        );
    }

    #[test]
    fn menu_png_row_hints_frame_zero_for_animated_posts() {
        let env = TestEnv::new("menu-items-animated-hint");
        let mut post = fixture_post(&env);
        post.extension = Some("webp".to_owned());
        post.file_url = Some("https://example.invalid/anim.webp".to_owned());
        let ready = CopyAvailability {
            image_ready: true,
            image_path: Some("/cache/full.webp".into()),
            video_path: None,
            frame_size: None,
            file_download: None,
        };
        let items = copy_menu_items(&post, &ready, false);
        assert_eq!(items[0].action, CopyAction::ImagePng);
        assert_eq!(
            items[0].hint.as_deref(),
            Some("PNG · frame 0"),
            "the PNG row must not promise the animation"
        );
        assert_eq!(items[1].action, CopyAction::OriginalFile);
        assert!(items[1].enabled);
    }

    #[test]
    fn menu_items_image_loading_and_android_rows() {
        let env = TestEnv::new("menu-items-image-loading");
        let mut post = fixture_post(&env);
        post.source_url = None;
        // Still loading, nothing downloaded: the PNG row is disabled,
        // the original-file row is enabled download-then-copy carrying
        // the metadata size, URL rows always available.
        let loading = CopyAvailability::default();
        let items = copy_menu_items(&post, &loading, false);
        assert_eq!(
            actions(&items),
            [
                CopyAction::ImagePng,
                CopyAction::OriginalFile,
                CopyAction::FileUrl,
                CopyAction::PostLink,
            ]
        );
        assert!(!items[0].enabled);
        assert_eq!(items[0].hint.as_deref(), Some("loading"));
        assert!(items[1].enabled, "original file downloads-then-copies");
        assert_eq!(
            items[1].hint.as_deref(),
            Some(crate::util::format::format_bytes(12_345).as_str()),
            "the size shows even before the download"
        );
        assert!(items[2].enabled && items[3].enabled);

        // Android: the original-file row hides (no original-bytes form);
        // the PNG row remains.
        let ready = CopyAvailability {
            image_ready: true,
            image_path: Some("/cache/full.jpg".into()),
            video_path: None,
            file_download: None,
            frame_size: None,
        };
        let items = copy_menu_items(&post, &ready, true);
        assert_eq!(
            actions(&items),
            [CopyAction::ImagePng, CopyAction::FileUrl, CopyAction::PostLink],
            "Android image menu hides the original-file row"
        );
    }

    #[test]
    fn menu_items_video_desktop_and_android() {
        use leafbooru_core::models::MediaKind;
        let env = TestEnv::new("menu-items-video");
        let mut post = fixture_post(&env);
        post.kind = MediaKind::Video;
        post.source_url = Some("https://example.invalid/src/9".to_owned());
        post.file_size = Some(9_000_000);

        // Streaming, no frame yet: the video-file row is enabled
        // download-then-copy and shows the metadata size; the frame row
        // stays honest-disabled.
        let streaming = CopyAvailability::default();
        let items = copy_menu_items(&post, &streaming, false);
        assert_eq!(
            actions(&items),
            [
                CopyAction::VideoFile,
                CopyAction::FramePng,
                CopyAction::FileUrl,
                CopyAction::PostLink,
                CopyAction::SourceUrl,
            ]
        );
        assert!(items[0].enabled, "video file downloads-then-copies");
        assert_eq!(
            items[0].hint.as_deref(),
            Some(crate::util::format::format_bytes(9_000_000).as_str()),
            "the size shows while streaming, before any download"
        );
        assert!(!items[1].enabled);
        assert_eq!(items[1].hint.as_deref(), Some("no frame yet"));
        assert!(items[2].enabled && items[3].enabled && items[4].enabled);

        // Downloaded + live frame: both enabled, hints from metadata.
        let ready = CopyAvailability {
            image_ready: false,
            image_path: None,
            video_path: Some("/cache/clip.mp4".into()),
            file_download: None,
            frame_size: Some((640, 360)),
        };
        let items = copy_menu_items(&post, &ready, false);
        assert!(items[0].enabled);
        assert_eq!(
            items[0].hint.as_deref(),
            Some(crate::util::format::format_bytes(9_000_000).as_str())
        );
        assert!(items[1].enabled);
        assert_eq!(items[1].hint.as_deref(), Some("640×360 PNG"));

        // Download running: the row shows live progress (percent + total).
        let downloading = CopyAvailability {
            file_download: Some(crate::model::DownloadProgress {
                done: 4_300_000,
                total: Some(10_000_000),
            }),
            ..CopyAvailability::default()
        };
        let items = copy_menu_items(&post, &downloading, false);
        assert!(items[0].enabled, "a running download stays selectable (joins)");
        assert_eq!(
            items[0].hint.as_deref(),
            Some(
                format!(
                    "Downloading… 43% · {}",
                    crate::util::format::format_bytes(10_000_000)
                )
                .as_str()
            )
        );

        // Android: video-file and frame rows hide outright (the file row
        // would be the pasteboard's `Unsupported` plan; frames have no
        // CPU pixels), even when a path/frame is claimed available.
        let items = copy_menu_items(&post, &ready, true);
        assert_eq!(
            actions(&items),
            [CopyAction::FileUrl, CopyAction::PostLink, CopyAction::SourceUrl],
            "Android video menu keeps only the URL rows"
        );
        assert!(items.iter().all(|item| item.enabled));
    }

    #[test]
    fn menu_items_hide_missing_urls() {
        use leafbooru_core::models::MediaKind;
        let env = TestEnv::new("menu-items-missing-urls");
        let mut post = fixture_post(&env);
        post.file_url = None;
        post.post_url = None;
        post.source_url = Some(String::new());
        let items = copy_menu_items(&post, &CopyAvailability::default(), false);
        assert_eq!(
            actions(&items),
            [CopyAction::ImagePng, CopyAction::OriginalFile],
            "no URL rows for a post that has none (empty source_url is missing)"
        );

        post.kind = MediaKind::Video;
        let items = copy_menu_items(&post, &CopyAvailability::default(), false);
        assert_eq!(
            actions(&items),
            [CopyAction::VideoFile, CopyAction::FramePng],
            "a URL-less video keeps only its (here disabled) file rows"
        );
        let items = copy_menu_items(&post, &CopyAvailability::default(), true);
        assert!(items.is_empty(), "an Android URL-less video menu is honestly empty");
    }

    #[test]
    fn ctrl_shift_c_opens_menu_on_image_without_copying() {
        let env = TestEnv::new("copy-menu-shift-image");
        let mut shell = env.shell_with_posts(20);
        shell.open_detail(0);
        let id = shell.current_detail_id().expect("current post");
        ready_image(&mut shell, id);
        let mut rt = runtime(shell);

        rt.key(copy_shift_key());
        frame(&mut rt, 2);
        assert!(rt.state.detail.copy_menu.is_some());
        assert!(rt.find("copy-menu").is_some(), "the menu card mounts");
        assert!(rt.take_copy_request().is_none(), "opening copies nothing");
        // Default selection: the first enabled row, Copy image.
        let items = rt.state.current_copy_items().expect("items");
        let selected = rt.state.detail.copy_menu.expect("menu").selected;
        assert_eq!(items[selected].action, CopyAction::ImagePng);
    }

    #[test]
    fn menu_copy_image_row_copies_png_and_toasts_size() {
        let env = TestEnv::new("copy-menu-image-row");
        let mut shell = env.shell_with_posts(20);
        shell.open_detail(0);
        let id = shell.current_detail_id().expect("current post");
        ready_image(&mut shell, id);
        let mut rt = runtime(shell);

        rt.key(copy_shift_key());
        frame(&mut rt, 2);
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        frame(&mut rt, 2);
        assert!(rt.state.detail.copy_menu.is_none(), "selection closes the menu");
        let write = rt
            .take_copy_request()
            .expect("Copy image queues an image clipboard write");
        let pixels = [255, 0, 0, 255, 0, 255, 0, 255];
        let expected_png = leaf_pasteboard::encode_png_rgba(2, 1, &pixels).expect("reference encode");
        let payload = write
            .clipboard_offer()
            .and_then(|offer| offer.resolve("image/png"))
            .expect("the queued offer carries image/png");
        assert_eq!(payload, expected_png);
        let copy_id = write.id().expect("completion id");
        assert!(rt.complete_copy(copy_id, Ok(())));
        frame(&mut rt, 2);
        assert_eq!(
            toast_text(&rt).as_deref(),
            Some(format!("Image copied · 2×1 · {}", leaf_pasteboard::format_bytes(expected_png.len())).as_str())
        );
    }

    #[test]
    fn menu_original_file_row_copies_original_bytes() {
        let env = TestEnv::new("copy-menu-original-row");
        let mut shell = env.shell_with_posts(20);
        shell.open_detail(0);
        let id = shell.current_detail_id().expect("current post");
        ready_image(&mut shell, id);
        // A synthetic "JPEG": sniffable header + filler, as the
        // leaf-pasteboard file test builds one.
        let mut bytes = vec![0xff, 0xd8, 0xff, 0xe0];
        bytes.extend(std::iter::repeat_n(7u8, 500));
        let path = std::env::temp_dir().join(format!(
            "leafbooru-copy-menu-test-{}.jpg",
            std::process::id()
        ));
        std::fs::write(&path, &bytes).expect("write fixture");
        let cleanup = path.clone();
        shell.store_detail_path(id, Ok(path.clone()));
        let mut rt = runtime(shell);

        rt.key(copy_shift_key());
        frame(&mut rt, 2);
        // The media-ready answer settles on the first polls and stores
        // the decoded fixture's path; re-store the JPEG after it so the
        // menu's availability reads the original file path.
        rt.state.store_detail_path(id, Ok(path.clone()));
        // Copy image is row 1 and selected: Down lands on the original.
        rt.key(KeyEvent {
            key: Key::Down,
            mods: Mods::default(),
        });
        frame(&mut rt, 1);
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        // The file read settles on the pasteboard worker via poll.
        let mut payload = None;
        let mut copy_id = None;
        for _ in 0..200 {
            frame(&mut rt, 1);
            // Harness frames are virtual and elapse far faster than the
            // pasteboard worker thread can read the file; yield real
            // time so the worker can settle (the loop is a wait, not a
            // frame count).
            std::thread::sleep(std::time::Duration::from_millis(1));
            if let Some(write) = rt.take_copy_request() {
                payload = write
                    .clipboard_offer()
                    .and_then(|offer| offer.resolve("image/jpeg"));
                copy_id = write.id();
                break;
            }
        }
        assert_eq!(payload.as_deref(), Some(bytes.as_slice()), "original bytes untouched");
        assert!(rt.complete_copy(copy_id.expect("completion id"), Ok(())));
        frame(&mut rt, 2);
        assert_eq!(
            toast_text(&rt).as_deref(),
            Some(format!("File copied · {}", leaf_pasteboard::format_bytes(bytes.len())).as_str())
        );
        let _ = std::fs::remove_file(&cleanup);
    }

    #[test]
    fn menu_arrows_skip_disabled_rows_digits_ignore_them_and_enter_activates() {
        let env = TestEnv::new("copy-menu-nav");
        let mut shell = env.shell_with_posts(20);
        let (index, _) = video_index(&shell);
        let video_id = shell
            .model()
            .expect("fixture model")
            .post_at(index)
            .expect("video post")
            .id;
        // Pin a workerless running registry entry BEFORE opening, so the
        // open joins it instead of spawning the fixture worker, and digit
        // 1 arms the download-then-copy deterministically.
        let (model, entry) = pinned_download(&shell, video_id);
        shell.open_detail(index);
        // Freeze the "streaming, no frame" state the fixture otherwise
        // outruns: forget any downloaded path and stand a request guard
        // so poll cannot restart anything mid-test.
        shell.detail.video_paths.remove(&video_id);
        shell.detail.video = None;
        shell.detail.video_request = None;
        shell.detail.video_state = crate::state::VideoState::Idle;
        shell.detail.requests.insert(video_id, 999);
        let mut rt = runtime(shell);

        rt.key(copy_key());
        frame(&mut rt, 2);
        let items = rt.state.current_copy_items().expect("items");
        assert_eq!(items[0].action, CopyAction::VideoFile);
        assert!(
            items[0].enabled,
            "streaming video file row downloads-then-copies: {items:?} paths={:?}",
            rt.state.detail.video_paths
        );
        assert_eq!(items[1].action, CopyAction::FramePng);
        assert!(!items[1].enabled, "no live frame yet");

        // Digit 2 names the disabled frame row: nothing happens.
        rt.key(text_key("2"));
        frame(&mut rt, 2);
        assert!(rt.state.detail.copy_menu.is_some(), "menu stays open");
        assert!(rt.state.pending_copy.is_none(), "a disabled row arms nothing");
        assert!(rt.take_copy_request().is_none(), "a disabled row never copies");

        // Digit 1 arms download-then-copy on the running entry (joined,
        // not restarted); the menu stays open showing progress.
        rt.key(text_key("1"));
        frame(&mut rt, 2);
        assert!(rt.state.detail.copy_menu.is_some(), "arming keeps the menu open");
        let job = rt.state.pending_copy.as_ref().expect("pending copy armed");
        assert_eq!(job.post_id, video_id);
        assert_eq!(job.action, CopyAction::VideoFile);
        assert!(
            std::sync::Arc::ptr_eq(&job.download, &entry),
            "the running entry is joined"
        );
        assert_eq!(model.detail_download_starts(video_id), 1, "no second download");
        assert!(rt.take_copy_request().is_none(), "nothing copies until it lands");

        // Arrows move among enabled rows only (the frame row is skipped):
        // Down from the video file (selected at open) lands on the file
        // URL, Down again on the post link; Up returns.
        let file_url_row = items
            .iter()
            .position(|item| item.action == CopyAction::FileUrl)
            .expect("file url row");
        assert_eq!(rt.state.detail.copy_menu.expect("menu").selected, 0);
        rt.key(KeyEvent {
            key: Key::Down,
            mods: Mods::default(),
        });
        frame(&mut rt, 1);
        assert_eq!(
            rt.state.detail.copy_menu.expect("menu").selected,
            file_url_row,
            "Down skips the disabled frame row"
        );
        rt.key(KeyEvent {
            key: Key::Down,
            mods: Mods::default(),
        });
        frame(&mut rt, 1);
        assert_eq!(
            rt.state.detail.copy_menu.expect("menu").selected,
            file_url_row + 1,
            "Down lands on the next enabled row"
        );
        rt.key(KeyEvent {
            key: Key::Up,
            mods: Mods::default(),
        });
        frame(&mut rt, 1);
        assert_eq!(rt.state.detail.copy_menu.expect("menu").selected, file_url_row);

        // Space activates (here: the file URL), like Enter.
        rt.key(text_key(" "));
        frame(&mut rt, 2);
        assert!(rt.state.detail.copy_menu.is_none());
        let write = rt.take_copy_request().expect("Space queues the file URL copy");
        let expected = rt
            .state
            .model()
            .and_then(|model| model.post_at(rt.state.detail.index))
            .and_then(|post| post.file_url)
            .expect("fixture file url");
        assert_eq!(write.content().text(), expected, "the file URL was copied");
    }

    #[test]
    fn menu_on_loading_image_marks_file_rows_loading() {
        let env = TestEnv::new("copy-menu-loading");
        let mut shell = env.shell_with_posts(20);
        let id = shell
            .model()
            .expect("fixture model")
            .post_at(0)
            .expect("image post")
            .id;
        // Pin a workerless running entry before opening so the loading
        // download state is deterministic (the open joins it).
        let _pinned = pinned_download(&shell, id).1;
        shell.open_detail(0);
        shell.detail.images.remove(&id);
        shell.detail.full_image = None;
        // Freeze the loading state: a standing request stops poll from
        // restarting the download mid-test.
        shell.detail.requests.insert(id, 999);
        let mut rt = runtime(shell);

        rt.key(copy_shift_key());
        frame(&mut rt, 2);
        assert!(rt.state.detail.copy_menu.is_some(), "the menu still opens");
        let items = rt.state.current_copy_items().expect("items");
        assert_eq!(items[0].action, CopyAction::ImagePng);
        assert!(!items[0].enabled, "Copy image is disabled while loading");
        assert_eq!(items[0].hint.as_deref(), Some("loading"));
        assert!(items[1].enabled, "the original row downloads-then-copies");
        assert_eq!(
            items[1].hint.as_deref(),
            Some(
                format!(
                    "Downloading… 0% · {}",
                    crate::util::format::format_bytes(12_345)
                )
                .as_str()
            ),
            "the loading download shows progress + the metadata size"
        );
        // Selection starts on the first enabled row (the original file).
        let selected = rt.state.detail.copy_menu.expect("menu").selected;
        assert!(items[selected].enabled, "selection never rests on a disabled row");
        assert!(rt.take_copy_request().is_none());
    }

    #[test]
    fn esc_closes_menu_before_sheet_and_detail() {
        let env = TestEnv::new("copy-menu-esc-precedence");
        let mut shell = env.shell_with_posts(20);
        shell.open_detail(0);
        shell.detail.sheet = true;
        let mut rt = runtime(shell);

        rt.key(copy_shift_key());
        frame(&mut rt, 2);
        assert!(rt.state.detail.copy_menu.is_some());
        assert!(rt.state.detail.sheet, "sheet still open under the menu");

        rt.key(esc_key());
        frame(&mut rt, 2);
        assert!(rt.state.detail.copy_menu.is_none(), "Esc closes the menu first");
        assert!(rt.state.detail.sheet, "the sheet survives the first Esc");
        assert_eq!(rt.state.page, Page::Detail, "detail survives too");

        rt.key(esc_key());
        frame(&mut rt, 2);
        assert!(!rt.state.detail.sheet, "the next Esc closes the sheet");
        assert_eq!(rt.state.page, Page::Detail);
    }

    #[test]
    fn menu_other_shortcuts_are_inert_and_scrim_click_closes() {
        let env = TestEnv::new("copy-menu-inert-scrim");
        let mut shell = env.shell_with_posts(20);
        let (index, _) = video_index(&shell);
        shell.open_detail(index);
        let before = shell.detail.index;
        let mut rt = runtime(shell);

        rt.key(copy_key());
        frame(&mut rt, 2);
        assert!(rt.state.detail.copy_menu.is_some());
        // Paging/zoom/tab keys must not act behind the menu.
        for key in [
            KeyEvent {
                key: Key::Right,
                mods: Mods::default(),
            },
            KeyEvent {
                key: Key::Tab,
                mods: Mods::default(),
            },
            text_key("+"),
            text_key("s"),
        ] {
            rt.key(key);
            frame(&mut rt, 1);
        }
        assert_eq!(rt.state.detail.index, before, "no paging behind the menu");
        assert!(!rt.state.detail.sheet, "no sheet toggle behind the menu");
        assert!(rt.state.detail.copy_menu.is_some(), "menu still open");
        assert!(rt.take_copy_request().is_none());

        // Clicking the scrim away from the card closes silently.
        let scrim = rt.presented("copy-menu-scrim").expect("scrim mounted").0;
        rt.pointer_down(scrim[0] + 5.0, scrim[1] + 5.0);
        rt.pointer_up(scrim[0] + 5.0, scrim[1] + 5.0);
        frame(&mut rt, 2);
        assert!(rt.state.detail.copy_menu.is_none(), "scrim click closes the menu");
        assert!(rt.take_copy_request().is_none(), "closing copies nothing");
        assert!(toast_text(&rt).is_none(), "cancel is silent");
    }

    #[test]
    fn ctrl_shift_c_does_not_open_menu_while_settings_open() {
        let env = TestEnv::new("copy-menu-settings-guard");
        let mut shell = env.shell_with_posts(20);
        shell.open_detail(0);
        shell.settings.open = true;
        let mut rt = runtime(shell);

        rt.key(copy_shift_key());
        frame(&mut rt, 2);
        assert!(rt.state.detail.copy_menu.is_none(), "settings owns the keyboard");
        assert!(rt.take_copy_request().is_none());
    }

    #[test]
    fn ctrl_shift_c_with_search_focused_keeps_native_copy() {
        let env = TestEnv::new("copy-menu-text-focused");
        let mut rt = runtime(env.shell_with_posts(20));
        let (x, y) = rt.find("query").expect("the search field shows");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        frame(&mut rt, 2);
        assert_eq!(rt.presented_focus_key(), Some("query"), "search owns focus");

        rt.key(copy_shift_key());
        frame(&mut rt, 2);
        assert!(rt.state.detail.copy_menu.is_none(), "no menu over a text copy");
        assert!(rt.take_copy_request().is_none());
    }

    #[test]
    fn frame_action_without_session_toasts_no_frame() {
        let env = TestEnv::new("copy-menu-frame-missing");
        let mut shell = env.shell_with_posts(20);
        let (index, _) = video_index(&shell);
        shell.open_detail(index);
        let mut rt = runtime(shell);

        rt.update(|s, tx| {
            let _ = s.apply_copy_action(CopyAction::FramePng, tx);
        });
        frame(&mut rt, 2);
        assert_eq!(toast_text(&rt).as_deref(), Some("No frame to copy"));
        assert!(rt.take_copy_request().is_none());
    }

    #[cfg(not(target_os = "android"))]
    #[test]
    fn menu_frame_row_copies_the_live_desktop_frame() {
        use crate::detail::video::{VideoSession, VideoSource};
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/clip.mp4");
        if !path.exists() {
            return;
        }
        let waker: rune::Waker = std::sync::Arc::new(|| {});
        let mut session = match VideoSession::open(
            VideoSource::Path(path),
            (640, 360),
            100,
            true,
            false,
            waker,
            0,
        ) {
            Ok(session) => session,
            Err(_) => return, // no libmpv on this host: the desktop gate runs it where installed
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < deadline && session.size().0 == 0 {
            session.poll();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        if session.size().0 == 0 {
            return; // fixture clip produced no frame on this host
        }
        let env = TestEnv::new("copy-menu-frame-live");
        let mut shell = env.shell_with_posts(20);
        let (index, _) = video_index(&shell);
        let id = shell.model().unwrap().post_at(index).expect("video post").id;
        shell.open_detail(index);
        // Keep the hand-opened session authoritative: no downloaded path
        // (so the frame is the first enabled row) and a request identity
        // the async open's late answer cannot match.
        shell.detail.video_paths.remove(&id);
        shell.detail.requests.insert(id, 999);
        shell.detail.video = Some((id, session));
        shell.detail.video_request = Some((id, 4242));
        shell.detail.video_state = crate::state::VideoState::Playing;
        let mut rt = runtime(shell);

        rt.key(copy_key());
        frame(&mut rt, 2);
        let items = rt.state.current_copy_items().expect("items");
        let frame_item = items
            .iter()
            .find(|item| item.action == CopyAction::FramePng)
            .expect("desktop video menu has a frame row");
        assert!(frame_item.enabled, "live frame enables the row: {frame_item:?}");
        // Plain Ctrl+C selection starts at the first enabled row: the
        // video file (download-then-copy). Down lands on the frame.
        let selected = rt.state.detail.copy_menu.expect("menu").selected;
        assert_eq!(items[selected].action, CopyAction::VideoFile);
        rt.key(KeyEvent {
            key: Key::Down,
            mods: Mods::default(),
        });
        frame(&mut rt, 1);
        let selected = rt.state.detail.copy_menu.expect("menu").selected;
        assert_eq!(items[selected].action, CopyAction::FramePng);

        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        frame(&mut rt, 2);
        let write = rt.take_copy_request().expect("Copy frame queues a PNG write");
        let payload = write
            .clipboard_offer()
            .and_then(|offer| offer.resolve("image/png"))
            .expect("the queued offer carries image/png");
        assert!(payload.starts_with(&[0x89, b'P', b'N', b'G']), "PNG payload");
        let copy_id = write.id().expect("completion id");
        assert!(rt.complete_copy(copy_id, Ok(())));
        frame(&mut rt, 2);
        let toast = toast_text(&rt).expect("frame copy toasts");
        assert!(
            toast.starts_with("Image copied · "),
            "frame toast carries the settled outcome: {toast}"
        );
    }

    /// A sniffable synthetic MP4 (ftypisom box + filler) on disk, as a
    /// finished registry download would leave in the cache.
    fn synthetic_mp4(tag: &str) -> (PathBuf, Vec<u8>) {
        let mut bytes = vec![0u8, 0, 0, 24];
        bytes.extend_from_slice(b"ftypisom");
        bytes.extend(std::iter::repeat_n(7u8, 500));
        let path = std::env::temp_dir().join(format!(
            "leafbooru-dlcopy-{tag}-{}.mp4",
            std::process::id()
        ));
        std::fs::write(&path, &bytes).expect("write fixture");
        (path, bytes)
    }

    /// Pin a workerless running registry entry for `id` (the download
    /// dedupe tests' idiom): detail visits join it, nothing downloads.
    fn pinned_download(
        shell: &Shell,
        id: leafbooru_core::models::PostId,
    ) -> (std::sync::Arc<crate::model::AppModel>, std::sync::Arc<crate::model::DetailDownload>) {
        let model = shell.model().expect("fixture model").clone();
        let (entry, started) = model.begin_detail_download(id, model.search_gen());
        assert!(started, "first pin starts the (workerless) entry");
        (model, entry)
    }

    /// Frame until the pasteboard worker queues a file copy; return its
    /// payload at `mime` and the completion id.
    fn await_file_copy(rt: &mut Runtime<Shell>, mime: &str) -> (Vec<u8>, u64) {
        for _ in 0..200 {
            frame(rt, 1);
            if let Some(write) = rt.take_copy_request() {
                let payload = write
                    .clipboard_offer()
                    .and_then(|offer| offer.resolve(mime))
                    .expect("the queued offer carries the file mime");
                return (payload, write.id().expect("completion id"));
            }
        }
        panic!("the finished download queues a {mime} copy");
    }

    fn enter_key() -> KeyEvent {
        KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        }
    }

    #[test]
    fn download_then_copy_video_joins_download_shows_progress_and_copies_on_finish() {
        let env = TestEnv::new("dlcopy-video-finish");
        let mut shell = env.shell_with_posts(20);
        let (index, _) = video_index(&shell);
        let id = shell
            .model()
            .expect("fixture model")
            .post_at(index)
            .expect("video post")
            .id;
        let (model, entry) = pinned_download(&shell, id);
        model.note_detail_progress(id, 8_600, Some(20_000));
        shell.open_detail(index);
        // Freeze streaming: no session/path may outrun the pinned entry.
        shell.detail.video_paths.remove(&id);
        shell.detail.video = None;
        shell.detail.video_request = None;
        shell.detail.video_state = crate::state::VideoState::Idle;
        shell.detail.requests.insert(id, 999);
        let mut rt = runtime(shell);

        rt.key(copy_key());
        frame(&mut rt, 2);
        assert!(rt.find("copy-menu").is_some(), "the menu opens");
        assert!(rt.find("copy-menu-row-0").is_some(), "the video file row mounts");
        let items = rt.state.current_copy_items().expect("items");
        assert_eq!(items[0].action, CopyAction::VideoFile);
        assert!(items[0].enabled);
        assert_eq!(
            items[0].hint.as_deref(),
            Some(
                format!(
                    "Downloading… 43% · {}",
                    crate::util::format::format_bytes(20_000)
                )
                .as_str()
            ),
            "the row shows live progress before any selection"
        );

        // Selecting arms the pending copy on the joined entry; the menu
        // stays open (no copy, no toast yet) and no second download starts.
        rt.key(enter_key());
        frame(&mut rt, 2);
        assert!(rt.state.detail.copy_menu.is_some(), "arming keeps the menu open");
        let job = rt.state.pending_copy.as_ref().expect("pending copy armed");
        assert_eq!(job.post_id, id);
        assert_eq!(job.action, CopyAction::VideoFile);
        assert!(std::sync::Arc::ptr_eq(&job.download, &entry), "joined, not restarted");
        assert_eq!(model.detail_download_starts(id), 1);
        assert!(rt.take_copy_request().is_none());
        assert!(toast_text(&rt).is_none());
        assert!(rt.state.copy_download_visible(), "poll pumps while it runs");

        // Progress keeps painting into the open row.
        model.note_detail_progress(id, 15_000, Some(20_000));
        frame(&mut rt, 2);
        let items = rt.state.current_copy_items().expect("items");
        assert_eq!(
            items[0].hint.as_deref(),
            Some(
                format!(
                    "Downloading… 75% · {}",
                    crate::util::format::format_bytes(20_000)
                )
                .as_str()
            )
        );

        // Closing the menu does not cancel: finish still copies + toasts.
        rt.key(esc_key());
        frame(&mut rt, 1);
        assert!(rt.state.detail.copy_menu.is_none());
        assert!(rt.state.pending_copy.is_some(), "the job survives the menu");
        assert!(rt.state.copy_download_visible(), "poll still pumps for the job");
        let (path, bytes) = synthetic_mp4("video-finish");
        entry.finish(Ok(path.clone()));
        let (payload, copy_id) = await_file_copy(&mut rt, "video/mp4");
        assert_eq!(payload, bytes, "the original file bytes are copied");
        assert!(rt.state.pending_copy.is_none(), "the job settles once");
        assert!(rt.complete_copy(copy_id, Ok(())));
        frame(&mut rt, 2);
        assert_eq!(
            toast_text(&rt).as_deref(),
            Some(format!("Video file copied · {}", leaf_pasteboard::format_bytes(bytes.len())).as_str())
        );
        assert_eq!(rt.state.detail.video_paths.get(&id), Some(&path));
        assert!(!rt.state.copy_download_visible(), "settled: pump stops");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn pending_copy_survives_close_and_reopen_of_the_same_video() {
        let env = TestEnv::new("dlcopy-video-reopen");
        let mut shell = env.shell_with_posts(20);
        let (index, _) = video_index(&shell);
        let id = shell
            .model()
            .expect("fixture model")
            .post_at(index)
            .expect("video post")
            .id;
        let (model, entry) = pinned_download(&shell, id);
        model.note_detail_progress(id, 8_600, Some(20_000));
        shell.open_detail(index);
        shell.detail.video_paths.remove(&id);
        shell.detail.video = None;
        shell.detail.video_request = None;
        shell.detail.video_state = crate::state::VideoState::Idle;
        shell.detail.requests.insert(id, 999);
        let mut rt = runtime(shell);

        rt.key(copy_key());
        frame(&mut rt, 2);
        rt.key(enter_key());
        frame(&mut rt, 2);
        assert!(rt.state.pending_copy.is_some(), "armed on the first visit");

        // Leave detail entirely and come back: job and progress survive.
        rt.key(esc_key());
        frame(&mut rt, 1);
        rt.update(|s, _| s.close_detail());
        frame(&mut rt, 2);
        assert_eq!(rt.state.page, Page::Grid);
        assert!(rt.state.pending_copy.is_some(), "closing detail keeps the job");
        assert_eq!(
            model.detail_progress(id),
            Some(crate::model::DownloadProgress {
                done: 8_600,
                total: Some(20_000)
            }),
            "running progress survives the trip to the grid"
        );
        rt.update(|s, _| {
            s.open_detail(index);
            s.detail.video_paths.remove(&id);
            s.detail.video = None;
            s.detail.video_request = None;
            s.detail.video_state = crate::state::VideoState::Idle;
            s.detail.requests.insert(id, 999);
        });
        frame(&mut rt, 2);
        assert_eq!(model.detail_download_starts(id), 1, "reopen joins, never restarts");

        // The reopened menu shows the same download still running.
        rt.key(copy_key());
        frame(&mut rt, 2);
        assert!(rt.find("copy-menu-row-0").is_some(), "the video file row mounts again");
        let items = rt.state.current_copy_items().expect("items");
        assert_eq!(
            items[0].hint.as_deref(),
            Some(
                format!(
                    "Downloading… 43% · {}",
                    crate::util::format::format_bytes(20_000)
                )
                .as_str()
            )
        );

        let (path, bytes) = synthetic_mp4("video-reopen");
        entry.finish(Ok(path.clone()));
        let (payload, copy_id) = await_file_copy(&mut rt, "video/mp4");
        assert_eq!(payload, bytes);
        assert!(rt.complete_copy(copy_id, Ok(())));
        frame(&mut rt, 2);
        assert_eq!(
            toast_text(&rt).as_deref(),
            Some(format!("Video file copied · {}", leaf_pasteboard::format_bytes(bytes.len())).as_str())
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn download_then_copy_failure_toasts_resets_row_and_retries_fresh() {
        let env = TestEnv::new("dlcopy-video-failure");
        let mut shell = env.shell_with_posts(20);
        let (index, _) = video_index(&shell);
        let id = shell
            .model()
            .expect("fixture model")
            .post_at(index)
            .expect("video post")
            .id;
        let (model, entry) = pinned_download(&shell, id);
        model.note_detail_progress(id, 8_600, Some(20_000));
        shell.open_detail(index);
        shell.detail.video_paths.remove(&id);
        shell.detail.video = None;
        shell.detail.video_request = None;
        shell.detail.video_state = crate::state::VideoState::Idle;
        shell.detail.requests.insert(id, 999);
        let mut rt = runtime(shell);

        rt.key(copy_key());
        frame(&mut rt, 2);
        rt.key(enter_key());
        frame(&mut rt, 2);
        assert!(rt.state.pending_copy.is_some(), "armed");

        entry.finish(Err("network down".to_owned()));
        frame(&mut rt, 3);
        assert_eq!(toast_text(&rt).as_deref(), Some("Download failed"));
        assert!(rt.state.pending_copy.is_none(), "the failed job is dropped");
        assert!(!rt.state.copy_download_visible(), "settled: pump stops");
        assert!(rt.take_copy_request().is_none(), "a failed download copies nothing");
        assert_eq!(model.detail_progress(id), None, "stale progress is cleared");
        assert!(rt.state.detail.copy_menu.is_some(), "the menu stays to show the reset");

        let items = rt.state.current_copy_items().expect("items");
        assert_eq!(items[0].action, CopyAction::VideoFile);
        assert!(items[0].enabled, "the row can be selected again to retry");
        assert_eq!(
            items[0].hint.as_deref(),
            Some(crate::util::format::format_bytes(12_345).as_str()),
            "reset to the not-downloaded size hint"
        );

        // Re-selecting starts exactly one fresh attempt (the failed entry
        // is not replayed). Dispatched synchronously via `update` and
        // asserted before any poll: the spawned fixture worker may finish
        // into its entry off-stage afterwards, which is harmless.
        rt.update(|s, tx| {
            let _ = s.apply_copy_action(CopyAction::VideoFile, tx);
        });
        let job = rt.state.pending_copy.as_ref().expect("retry armed");
        assert!(!std::sync::Arc::ptr_eq(&job.download, &entry));
        assert_eq!(model.detail_download_starts(id), 2);
    }

    #[test]
    fn download_then_copy_image_original_joins_and_copies_on_finish() {
        let env = TestEnv::new("dlcopy-image-finish");
        let mut shell = env.shell_with_posts(20);
        let id = shell
            .model()
            .expect("fixture model")
            .post_at(0)
            .expect("image post")
            .id;
        let (model, entry) = pinned_download(&shell, id);
        model.note_detail_progress(id, 10_000, Some(20_000));
        shell.open_detail(0);
        let mut rt = runtime(shell);

        rt.key(copy_shift_key());
        frame(&mut rt, 2);
        assert!(rt.find("copy-menu").is_some(), "the menu opens");
        let items = rt.state.current_copy_items().expect("items");
        assert_eq!(items[0].action, CopyAction::ImagePng);
        assert!(!items[0].enabled, "still loading");
        assert_eq!(items[1].action, CopyAction::OriginalFile);
        assert!(items[1].enabled);
        assert_eq!(
            items[1].hint.as_deref(),
            Some(
                format!(
                    "Downloading… 50% · {}",
                    crate::util::format::format_bytes(20_000)
                )
                .as_str()
            )
        );
        assert_eq!(rt.state.detail.copy_menu.expect("menu").selected, 1);

        rt.key(enter_key());
        frame(&mut rt, 2);
        assert!(rt.state.detail.copy_menu.is_some(), "arming keeps the menu open");
        let job = rt.state.pending_copy.as_ref().expect("pending copy armed");
        assert_eq!(job.action, CopyAction::OriginalFile);
        assert!(std::sync::Arc::ptr_eq(&job.download, &entry), "joined, not restarted");
        assert_eq!(model.detail_download_starts(id), 1);
        assert!(rt.take_copy_request().is_none());

        let mut bytes = vec![0xff, 0xd8, 0xff, 0xe0];
        bytes.extend(std::iter::repeat_n(7u8, 500));
        let path = std::env::temp_dir().join(format!(
            "leafbooru-dlcopy-image-{}.jpg",
            std::process::id()
        ));
        std::fs::write(&path, &bytes).expect("write fixture");
        entry.finish(Ok(path.clone()));
        let (payload, copy_id) = await_file_copy(&mut rt, "image/jpeg");
        assert_eq!(payload, bytes, "the original bytes are copied untouched");
        assert!(rt.state.pending_copy.is_none());
        assert!(rt.complete_copy(copy_id, Ok(())));
        frame(&mut rt, 2);
        assert_eq!(
            toast_text(&rt).as_deref(),
            Some(format!("File copied · {}", leaf_pasteboard::format_bytes(bytes.len())).as_str())
        );
        assert_eq!(rt.state.detail.paths.get(&id), Some(&Ok(path.clone())));
        let _ = std::fs::remove_file(&path);
    }
}
