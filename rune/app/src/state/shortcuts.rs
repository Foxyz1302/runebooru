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
//! search stack; arrows/Home/End/Page and Space keep their handlers).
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

use leafbooru_core::models::Post;
use rune::{Image, Key, KeyEvent, Tx};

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
fn plain_char(key: &KeyEvent) -> Option<char> {
    if key.mods.cmd || key.mods.alt || key.mods.ctrl {
        return None;
    }
    match &key.key {
        Key::Text(text) if text.chars().count() == 1 => text.chars().next(),
        _ => None,
    }
}

/// A detail-page shortcut decision. Existing detail bindings (Escaping
/// the zoom/sheet/detail stack, arrows/Page/Home/End paging, Space
/// play-pause) are not represented here; they keep their `on_key` arms.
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
/// not-ready rows are present but `enabled: false` with an honest hint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CopyMenuItem {
    pub action: CopyAction,
    pub label: &'static str,
    pub icon: &'static str,
    /// Right-aligned hint: the delivered format/size when knowable from
    /// post metadata without producing bytes, else why a disabled row is
    /// not ready (`loading` / `not downloaded` / `no frame yet`).
    pub hint: Option<String>,
    pub enabled: bool,
}

/// What the current post can copy right now, as the shell knows it without
/// producing any bytes (decoded-image readiness, downloaded-file paths,
/// the live desktop frame size).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct CopyAvailability {
    pub image_ready: bool,
    pub image_path: Option<PathBuf>,
    pub video_path: Option<PathBuf>,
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

/// The copy-menu rows for `post` given `availability`, on (`is_android`)
/// or off it. Hidden rows (never dead): a missing URL/source, the
/// original-file row on Android (the pasteboard plan there delivers
/// stills only as a decoded PNG re-encode and video not at all, so no
/// original-bytes form exists), the whole video-file row off desktop
/// (Android plan is `Unsupported` for video), and the frame row on
/// Android (frames are GPU surfaces with no CPU pixels). Not-ready rows
/// (image still loading, original not downloaded, no frame yet) stay
/// visible but disabled with their hint.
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
            let enabled = availability.video_path.is_some();
            items.push(CopyMenuItem {
                action: CopyAction::VideoFile,
                label: "Copy video file",
                icon: icons::FILE_VIDEO,
                hint: Some(if enabled {
                    file_hint(post).unwrap_or_else(|| "video".to_owned())
                } else {
                    "not downloaded".to_owned()
                }),
                enabled,
            });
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
            let enabled = availability.image_path.is_some();
            items.push(CopyMenuItem {
                action: CopyAction::OriginalFile,
                label: "Copy original file",
                icon: icons::FILE_IMAGE,
                hint: Some(if enabled {
                    file_hint(post).unwrap_or_else(|| "original".to_owned())
                } else {
                    "not downloaded".to_owned()
                }),
                enabled,
            });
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

/// The toast line for a copied original file, from a settled outcome only:
/// `File copied`, plus the exact byte size when the crate held the bytes.
fn file_copied_message(outcome: &leaf_pasteboard::CopyOutcome) -> String {
    original_copied_message(None, outcome)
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
                self.copy_original_file_with_label(local_path, ready, Some(label), tx)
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
        CopyAvailability {
            image_ready: self.ready_detail_image(post).is_some(),
            image_path: if post.is_video() {
                None
            } else {
                match self.detail.paths.get(&id) {
                    Some(Ok(path)) => Some(path.clone()),
                    _ => None,
                }
            },
            video_path: if post.is_video() {
                self.detail.video_paths.get(&id).cloned()
            } else {
                None
            },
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

    /// Run one menu row: close the menu, then copy through leaf-pasteboard
    /// (or, for the desktop frame, its PNG encoder + a direct offer, the
    /// same shape the crate uses internally) and toast the settled
    /// outcome. Returns whether the action was consumed.
    pub(crate) fn apply_copy_action(&mut self, action: CopyAction, tx: &mut Tx) -> bool {
        let Some(post) = self
            .model()
            .and_then(|model| model.post_at(self.detail.index))
        else {
            self.close_copy_menu();
            return false;
        };
        self.close_copy_menu();
        match action {
            CopyAction::ImagePng => self.copy_ready_image(&post, tx),
            CopyAction::OriginalFile => {
                let path = self.copy_availability(&post).image_path;
                let fallback = self.ready_detail_image(&post);
                let label = animated_copy_label(&post, fallback.as_ref(), path.as_deref());
                self.copy_original_file_with_label(path, fallback, label, tx)
            }
            CopyAction::VideoFile => {
                let path = self.copy_availability(&post).video_path;
                self.copy_original_file(path, None, tx)
            }
            CopyAction::FramePng => self.copy_video_frame(&post, tx),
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

    /// Copy a downloaded file's original bytes (the menu is closed first by
    /// the caller). A missing download toasts instead of guessing.
    fn copy_original_file(
        &mut self,
        path: Option<PathBuf>,
        fallback_image: Option<Image>,
        tx: &mut Tx,
    ) -> bool {
        self.copy_original_file_with_label(path, fallback_image, None, tx)
    }

    /// [`Self::copy_original_file`] with the anticipated animated-format
    /// label, when the post is animated: the toast then names the delivered
    /// format from the settled outcome (see `original_copied_message`).
    fn copy_original_file_with_label(
        &mut self,
        path: Option<PathBuf>,
        fallback_image: Option<Image>,
        animated_label: Option<&'static str>,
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
                        Some(label) => original_copied_message(Some(label), &outcome),
                        None => file_copied_message(&outcome),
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
            file_copied_message(&outcome(
                Some("image/jpeg"),
                Some(504),
                Delivery::OriginalBytes
            )),
            "File copied · 504 B"
        );
        assert_eq!(
            file_copied_message(&outcome(Some("video/mp4"), None, Delivery::OriginalBytes)),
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
        // frame, so the first enabled row is the file URL: Enter copies
        // exactly the old direct-copy link.
        let items = rt.state.current_copy_items().expect("items");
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
        // Still loading, nothing downloaded: both file rows disabled with
        // honest hints, URL rows always available.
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
        assert!(!items[1].enabled);
        assert_eq!(items[1].hint.as_deref(), Some("not downloaded"));
        assert!(items[2].enabled && items[3].enabled);

        // Android: the original-file row hides (no original-bytes form);
        // the PNG row remains.
        let ready = CopyAvailability {
            image_ready: true,
            image_path: Some("/cache/full.jpg".into()),
            video_path: None,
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

        // Streaming, no frame yet: file rows present but honest-disabled.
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
        assert!(!items[0].enabled);
        assert_eq!(items[0].hint.as_deref(), Some("not downloaded"));
        assert!(!items[1].enabled);
        assert_eq!(items[1].hint.as_deref(), Some("no frame yet"));
        assert!(items[2].enabled && items[3].enabled && items[4].enabled);

        // Downloaded + live frame: both enabled, hints from metadata.
        let ready = CopyAvailability {
            image_ready: false,
            image_path: None,
            video_path: Some("/cache/clip.mp4".into()),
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
        shell.store_detail_path(id, Ok(path));
        let mut rt = runtime(shell);

        rt.key(copy_shift_key());
        frame(&mut rt, 2);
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
        shell.open_detail(index);
        // Freeze the "streaming, no frame" state the fixture otherwise
        // outruns: forget any downloaded path and stand a request guard
        // so poll cannot restart the download mid-test.
        let video_id = shell.current_detail_id().expect("current post");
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
            !items[0].enabled,
            "streaming video file row is disabled: {items:?} paths={:?}",
            rt.state.detail.video_paths
        );
        assert_eq!(items[1].action, CopyAction::FramePng);
        assert!(!items[1].enabled, "no live frame yet");

        // Digit 1 names the disabled video-file row: nothing happens.
        rt.key(text_key("1"));
        frame(&mut rt, 2);
        assert!(rt.state.detail.copy_menu.is_some(), "menu stays open");
        assert!(rt.take_copy_request().is_none(), "a disabled row never copies");

        // Arrows wrap among enabled rows only: Down from the file URL
        // (selected at open) reaches the post link, skipping nothing
        // enabled; Up returns.
        let file_url_row = items
            .iter()
            .position(|item| item.action == CopyAction::FileUrl)
            .expect("file url row");
        assert_eq!(rt.state.detail.copy_menu.expect("menu").selected, file_url_row);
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
        shell.open_detail(0);
        let id = shell.current_detail_id().expect("current post");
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
        assert!(!items[1].enabled);
        assert_eq!(items[1].hint.as_deref(), Some("not downloaded"));
        // Selection starts on the first enabled (URL) row.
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
        // frame (the video file is not downloaded in the fixture).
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
}
