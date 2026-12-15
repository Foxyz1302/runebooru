//! Settings, account and cache state and their methods.

use std::sync::Arc;

use leafbooru_core::net_source::SourceCredentials;
use rune::TextEdit;

use crate::grid::tile::TileState;
use crate::model::{AppModel, PAGE_SIZE_OPTIONS, SourceChoice, page_size_at_index};

use super::Shell;
use super::tasks::{AuthAnswer, CacheAnswer};

/// The visible account state. It is separate from the free-form notice line so
/// cache, volume and paste feedback can keep using `auth_status` without
/// overwriting the session state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AuthPhase {
    SignedOut,
    Restoring,
    SigningIn,
    SignedIn { user: String },
    Failed { reason: String },
}

impl AuthPhase {
    pub(crate) fn is_in_flight(&self) -> bool {
        matches!(self, Self::Restoring | Self::SigningIn)
    }

    pub(crate) fn is_failed(&self) -> bool {
        matches!(self, Self::Failed { .. })
    }
}

#[derive(Clone, Copy)]
enum AuthOrigin {
    Restore,
    Explicit,
}

pub(crate) struct SettingsState {
    pub(crate) open: bool,
    pub(crate) user_field: TextEdit,
    pub(crate) key_field: TextEdit,
    pub(crate) paste_field: TextEdit,
    /// The account state, shown under the account heading.
    pub(crate) auth_phase: AuthPhase,
    /// Last auth request id; a late answer for an older request is ignored.
    pub(crate) auth_request: u64,
    /// Transient feedback (paste, cache, volume), shown as a small caption.
    pub(crate) notice: String,
    /// Text form of the last auth/feedback message; `auth_phase` drives the
    /// session display.
    pub(crate) auth_status: String,
    pub(crate) cache_bytes: u64,
    pub(crate) cache_clear_armed: bool,
}

impl Default for SettingsState {
    fn default() -> Self {
        Self {
            open: false,
            user_field: TextEdit::new(""),
            key_field: TextEdit::new(""),
            paste_field: TextEdit::new(""),
            auth_phase: AuthPhase::SignedOut,
            auth_request: 0,
            notice: String::new(),
            auth_status: String::new(),
            cache_bytes: 0,
            cache_clear_armed: false,
        }
    }
}

impl Shell {
    pub(crate) fn open_settings(&mut self) {
        self.settings.open = true;
        self.sync_auth_phase();
        self.load_account_fields();
    }

    fn sync_auth_phase(&mut self) {
        if self.settings.auth_phase.is_in_flight() || self.settings.auth_phase.is_failed() {
            return;
        }
        let Some(model) = self.model() else {
            return;
        };
        self.settings.auth_phase = match model.signed_in_user() {
            Some(user) => AuthPhase::SignedIn { user },
            None => AuthPhase::SignedOut,
        };
    }

    fn load_account_fields(&mut self) {
        self.settings.paste_field = TextEdit::new("");
        let Some(model) = self.model() else {
            return;
        };
        let Some(kind) = model.choice().kind() else {
            self.settings.user_field = TextEdit::new("");
            self.settings.key_field = TextEdit::new("");
            return;
        };
        let settings = model
            .settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let account = settings.account(kind.id());
        self.settings.user_field = TextEdit::new(&account.user);
        self.settings.key_field = TextEdit::new(&account.key);
    }

    pub(crate) fn update_settings(&self, f: impl FnOnce(&mut leafbooru_core::StoredSettings)) {
        let Some(model) = self.model() else {
            return;
        };
        {
            let mut settings = model.settings.lock().unwrap_or_else(|e| e.into_inner());
            f(&mut settings);
        }
        model.persist_settings();
    }

    pub(crate) fn switch_source(&mut self, choice: SourceChoice) {
        let Some(model) = self.model().cloned() else {
            return;
        };
        if model.choice() == choice {
            return;
        }
        if model.switch_source(choice).is_err() {
            return;
        }
        // Frames hold the old source's posts; a switch starts a fresh stack.
        self.search_stack.clear();
        self.cancel_auth();
        self.settings.open = true;
        self.settings.auth_status.clear();
        self.settings.notice.clear();
        self.load_account_fields();
        if model.has_stored_account() {
            self.clear_search_for_auth();
            self.start_auth(AuthOrigin::Restore);
        } else {
            self.settings.auth_phase = AuthPhase::SignedOut;
            self.start_search(String::new());
        }
    }

    fn note(&mut self, text: impl Into<String>) {
        let text = text.into();
        self.settings.auth_status = text.clone();
        self.settings.notice = text;
    }

    fn set_auth_status(&mut self, text: impl Into<String>) {
        self.settings.auth_status = text.into();
    }

    /// The one volume path for both sliders (Settings panel and the
    /// detail video-controls slider): persist `video_volume`, apply it
    /// to the live session, and unmute when raised above zero (dragging
    /// the volume up while muted must be audible). Both surfaces read
    /// the same stored settings on every build, so they stay in sync.
    pub(crate) fn set_video_volume(&mut self, volume: f32) {
        let next = volume.round().clamp(0.0, 100.0) as u8;
        let unmute = next > 0;
        self.update_settings(|settings| {
            settings.video_volume = next;
            if unmute {
                settings.video_muted = false;
            }
        });
        if let Some((_, session)) = &mut self.detail.video {
            session.set_volume(next);
            if unmute {
                session.set_muted(false);
            }
        }
        self.arm_chrome_deadline_if_visible();
    }

    pub(crate) fn set_volume(&mut self, volume: f32) {
        let next = volume.round().clamp(0.0, 100.0) as u8;
        self.set_video_volume(volume);
        self.note(format!("volume {next}%"));
    }

    pub(crate) fn toggle_muted(&mut self) {
        self.update_settings(|settings| settings.video_muted = !settings.video_muted);
    }

    pub(crate) fn toggle_loop(&mut self) {
        self.update_settings(|settings| settings.video_loop = !settings.video_loop);
    }

    pub(crate) fn toggle_hud(&mut self) {
        self.update_settings(|settings| settings.perf_hud = !settings.perf_hud);
    }

    /// Desktop detail ambient follows the playing video (default on).
    pub(crate) fn video_ambience(&self) -> bool {
        self.model()
            .map(|model| {
                model
                    .settings
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .video_ambience
            })
            .unwrap_or(true)
    }

    pub(crate) fn toggle_video_ambience(&mut self) {
        let enabled = !self.video_ambience();
        self.update_settings(|settings| settings.video_ambience = enabled);
    }

    pub(crate) fn toggle_drag_scroll(&mut self) {
        let enabled = !self.grid.drag.enabled.get();
        self.grid.drag.enabled.set(enabled);
        self.update_settings(|settings| settings.drag_scroll = enabled);
    }

    /// Whether a post's thumbnail fades in on its first ready appearance.
    pub(crate) fn thumb_fade(&self) -> bool {
        self.model()
            .map(|model| {
                model
                    .settings
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .thumb_fade
            })
            .unwrap_or(true)
    }

    /// Whether the frosted-glass backdrop blur runs on the capsule, detail
    /// chips, video bar and tags sheet (default on; off is fill-only).
    /// A test-launch env override (`LEAFBOORU_FROSTED_GLASS`) wins for
    /// the session without touching the persisted setting.
    pub(crate) fn frosted_glass(&self) -> bool {
        if let Some(v) = crate::util::env::frosted_glass_override() {
            return v;
        }
        self.model()
            .map(|model| {
                model
                    .settings
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .frosted_glass
            })
            .unwrap_or(true)
    }

    pub(crate) fn toggle_frosted_glass(&mut self) {
        let enabled = !self.frosted_glass();
        self.update_settings(|settings| settings.frosted_glass = enabled);
    }

    /// Whether the detail page draws its blurred ambient backdrop behind
    /// the media (default on; off is the plain theme background and also
    /// stops the ambient cross-blend maintenance during pager drags).
    /// A test-launch env override (`LEAFBOORU_DETAIL_BACKGROUND`) wins
    /// for the session without touching the persisted setting.
    pub(crate) fn detail_background(&self) -> bool {
        if let Some(v) = crate::util::env::detail_background_override() {
            return v;
        }
        self.model()
            .map(|model| {
                model
                    .settings
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .detail_background
            })
            .unwrap_or(true)
    }

    pub(crate) fn toggle_detail_background(&mut self) {
        let enabled = !self.detail_background();
        self.update_settings(|settings| settings.detail_background = enabled);
    }

    /// Whether the tags sheet renders fully opaque (panel + chips),
    /// allowing the nested viewport to take the ScrollBlit path
    /// (default off; frosted translucency). A test-launch env override
    /// (`LEAFBOORU_SHEET_OPAQUE`) wins for the session.
    pub(crate) fn sheet_opaque(&self) -> bool {
        if let Some(v) = crate::util::env::sheet_opaque() {
            return v;
        }
        self.model()
            .map(|model| {
                model
                    .settings
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .sheet_opaque
            })
            .unwrap_or(false)
    }

    pub(crate) fn toggle_sheet_opaque(&mut self) {
        let enabled = !self.sheet_opaque();
        self.update_settings(|settings| settings.sheet_opaque = enabled);
    }

    /// Whether animated-classified band tiles decode motion-capable and
    /// advance at rest (default on; off is the first-frame still decode).
    pub(crate) fn animate_thumbs(&self) -> bool {
        self.model()
            .map(|model| {
                model
                    .settings
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .animate_thumbs
            })
            .unwrap_or(true)
    }

    pub(crate) fn toggle_animate_thumbs(&mut self) {
        let enabled = !self.animate_thumbs();
        self.grid.animate_thumbs.set(enabled);
        self.update_settings(|settings| settings.animate_thumbs = enabled);
        if enabled {
            // Fresh motion-capable decodes attach to the shared transport
            // playing at rest; a gate pause from before the toggle-off
            // must not leave the band frozen.
            self.grid.band_anim_paused.set(false);
            self.grid.band_anim_control.play();
        }
        // Either direction drops decoded handles: off re-decodes through
        // the still tier instead of repainting a cached animated image's
        // advancing frames, on re-decodes motion-capable instead of
        // keeping the first-frame stills the off period produced.
        self.grid.images.borrow_mut().clear();
        self.grid.lru.borrow_mut().clear();
        self.bump_grid();
    }

    /// Whether thumbnail requests reach one viewport past the visible
    /// area (default on; off requests the mounted band only).
    pub(crate) fn prefetch_thumbs(&self) -> bool {
        self.model()
            .map(|model| {
                model
                    .settings
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .prefetch_thumbs
            })
            .unwrap_or(true)
    }

    pub(crate) fn toggle_prefetch_thumbs(&mut self) {
        let enabled = !self.prefetch_thumbs();
        self.grid.prefetch_thumbs.set(enabled);
        self.update_settings(|settings| settings.prefetch_thumbs = enabled);
        // Re-run the band at the new extent on the next poll; requests
        // already in flight are not cancelled.
        self.grid.band_dirty.set(true);
    }

    pub(crate) fn tile_overlays(&self) -> bool {
        self.model()
            .map(|model| {
                model
                    .settings
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .tile_overlays
            })
            .unwrap_or(true)
    }

    pub(crate) fn toggle_tile_overlays(&mut self) {
        let enabled = !self.tile_overlays();
        self.update_settings(|settings| settings.tile_overlays = enabled);
        self.grid
            .no_overlays
            .set(crate::util::env::no_overlays() || !enabled);
        self.bump_grid();
    }

    pub(crate) fn rounded_tiles(&self) -> bool {
        self.model()
            .map(|model| {
                model
                    .settings
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .rounded_tiles
            })
            .unwrap_or(true)
    }

    pub(crate) fn toggle_rounded_tiles(&mut self) {
        let enabled = !self.rounded_tiles();
        self.grid.rounded_tiles.set(enabled);
        self.update_settings(|settings| settings.rounded_tiles = enabled);
        self.bump_grid();
    }

    pub(crate) fn toggle_thumb_fade(&mut self) {
        let enabled = !self.thumb_fade();
        self.grid.thumb_fade.set(enabled);
        self.update_settings(|settings| settings.thumb_fade = enabled);
        if enabled {
            // Tiles already on screen keep their pop-in: claiming them
            // here stops toggling the setting on from fading the whole
            // grid at once. Tiles still loading claim their fade when
            // their thumbnail lands.
            let tiles = self.grid.tiles.borrow();
            let mut seen = self.grid.seen_thumbs.borrow_mut();
            for tile in tiles.iter() {
                if tile.state == TileState::Ready {
                    seen.insert(tile.id);
                }
            }
        }
        self.bump_grid();
    }

    /// Whether a horizontal pan at the zoom edge continues into the pager.
    pub(crate) fn edge_paging(&self) -> bool {
        self.model()
            .map(|model| {
                model
                    .settings
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .edge_paging
            })
            .unwrap_or(true)
    }

    pub(crate) fn toggle_edge_paging(&mut self) {
        let enabled = !self.edge_paging();
        self.update_settings(|settings| settings.edge_paging = enabled);
    }

    /// Whether chrome anchors to the bottom (thumb-reach layout).
    pub(crate) fn bottom_ui(&self) -> bool {
        self.model()
            .map(|model| {
                model
                    .settings
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .bottom_ui
            })
            .unwrap_or(false)
    }

    pub(crate) fn toggle_bottom_ui(&mut self) {
        let enabled = !self.bottom_ui();
        self.update_settings(|settings| settings.bottom_ui = enabled);
        self.relayout();
    }

    /// Neighbours on each side whose full media preloads in detail.
    pub(crate) fn preload_neighbors(&self) -> usize {
        self.model()
            .map(|model| {
                model
                    .settings
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .preload_neighbors
                    .min(5) as usize
            })
            .unwrap_or(1)
    }

    pub(crate) fn set_preload_neighbors(&mut self, value: f32) {
        let count = value.round().clamp(0.0, 5.0) as u8;
        self.update_settings(|settings| settings.preload_neighbors = count);
    }

    /// Size gate for non-video detail posts, in bytes (0 = disabled).
    pub(crate) fn large_image_gate_bytes(&self) -> u64 {
        self.model()
            .map(|model| {
                model
                    .settings
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .large_image_mb as u64
                    * 1024
                    * 1024
            })
            .unwrap_or(0)
    }

    pub(crate) fn set_large_image_mb(&mut self, value: f32) {
        let mb = value.round().clamp(0.0, 100.0) as u32;
        self.update_settings(|settings| settings.large_image_mb = mb);
    }

    /// Posts per page, set by slider index over `PAGE_SIZE_OPTIONS` (the
    /// Flutter slider steps indices, not sizes, because the offered sizes
    /// are not evenly spaced).
    pub(crate) fn set_page_size_index(&mut self, index: f32) {
        let last = (PAGE_SIZE_OPTIONS.len() - 1) as f32;
        let option = page_size_at_index(index.round().clamp(0.0, last) as usize);
        if let Some(model) = self.model().cloned() {
            model.set_page_size(option);
        }
    }

    pub(crate) fn paste_account(&mut self) {
        let Some(model) = self.model() else {
            return;
        };
        if model.choice() != SourceChoice::Gelbooru {
            self.note("paste works for Gelbooru");
            return;
        }
        let text = self.settings.paste_field.text.clone();
        self.settings.paste_field = TextEdit::new("");
        match SourceCredentials::from_gelbooru_paste(&text) {
            Some(credentials) => {
                self.settings.user_field = TextEdit::new(&credentials.user);
                self.settings.key_field = TextEdit::new(&credentials.key);
                self.note("pasted");
            }
            None => {
                self.note("paste needs user_id and api_key");
            }
        }
    }

    fn cancel_auth(&mut self) {
        self.tasks.auth.cancel();
        self.settings.auth_request = self.settings.auth_request.wrapping_add(1);
        if self.settings.auth_phase.is_in_flight() {
            self.settings.auth_phase = AuthPhase::SignedOut;
        }
    }

    fn start_auth(&mut self, origin: AuthOrigin) {
        let Some(model) = self.model().cloned() else {
            return;
        };
        if model.choice().kind().is_none() || self.settings.auth_phase.is_in_flight() {
            return;
        }
        if matches!(origin, AuthOrigin::Restore) {
            model.restore_credentials();
        }
        self.settings.auth_request = self.settings.auth_request.wrapping_add(1);
        let request = self.settings.auth_request;
        let choice = model.choice();
        // Capture the source now: a switch while the worker runs must not make
        // this login mutate the next source's credentials.
        let http = model.authenticator();
        let restoring = matches!(origin, AuthOrigin::Restore);
        self.settings.auth_phase = if restoring {
            AuthPhase::Restoring
        } else {
            AuthPhase::SigningIn
        };
        self.settings.notice.clear();
        self.set_auth_status(if restoring {
            "restoring stored account…"
        } else {
            "signing in…"
        });
        self.tasks.auth.request((), move |_| AuthAnswer {
            request,
            choice,
            result: http.map_or_else(
                || Err("the fixture source has no account".to_owned()),
                |http| http.authenticate().map_err(|error| error.to_string()),
            ),
        });
    }

    pub(crate) fn restore_stored_account(&mut self) {
        self.start_auth(AuthOrigin::Restore);
    }

    pub(crate) fn retry_auth(&mut self) {
        if self.settings.auth_phase.is_in_flight() {
            return;
        }
        self.start_auth(AuthOrigin::Restore);
    }

    pub(crate) fn browse_signed_out(&mut self) {
        let Some(model) = self.model().cloned() else {
            return;
        };
        if model.choice().kind().is_none() {
            return;
        }
        self.cancel_auth();
        model.deauthenticate();
        self.settings.auth_phase = AuthPhase::SignedOut;
        self.settings.notice.clear();
        self.set_auth_status("browsing signed out");
        self.start_search(self.grid.last_query.clone());
    }

    pub(crate) fn sign_out(&mut self) {
        let Some(model) = self.model().cloned() else {
            return;
        };
        if model.choice().kind().is_none() {
            self.set_auth_status("the fixture source has no account");
            return;
        }
        self.cancel_auth();
        model.deauthenticate();
        self.settings.auth_phase = AuthPhase::SignedOut;
        self.settings.notice.clear();
        self.set_auth_status("signed out");
        self.refresh_after_session_change();
    }

    pub(crate) fn forget_saved_login(&mut self) {
        let Some(model) = self.model().cloned() else {
            return;
        };
        let choice = model.choice();
        if choice.kind().is_none() {
            return;
        }
        self.cancel_auth();
        model.clear_account(choice);
        model.deauthenticate();
        self.settings.user_field = TextEdit::new("");
        self.settings.key_field = TextEdit::new("");
        self.settings.paste_field = TextEdit::new("");
        self.settings.auth_phase = AuthPhase::SignedOut;
        self.settings.notice.clear();
        self.set_auth_status("saved login cleared");
        self.start_search(self.grid.last_query.clone());
    }

    fn refresh_after_session_change(&mut self) {
        let has_content = self.grid.searching
            || !self.grid.tiles.borrow().is_empty()
            || !self.grid.last_query.is_empty();
        if has_content {
            self.start_search(self.grid.last_query.clone());
        }
    }

    pub(crate) fn sign_in(&mut self) {
        let Some(model) = self.model().cloned() else {
            return;
        };
        if self.settings.auth_phase.is_in_flight() {
            return;
        }
        if model.choice().kind().is_none() {
            self.settings.auth_phase = AuthPhase::Failed {
                reason: "the fixture source has no account".to_owned(),
            };
            self.set_auth_status("the fixture source has no account");
            return;
        }
        let user = self.settings.user_field.text.trim().to_owned();
        let key = self.settings.key_field.text.trim().to_owned();
        if user.is_empty() || key.is_empty() {
            self.note("user id and api key are required");
            return;
        }
        model.set_account(model.choice(), user, key);
        self.start_auth(AuthOrigin::Explicit);
    }

    pub(crate) fn handle_auth_answer(&mut self, answer: AuthAnswer) -> bool {
        let Some(model) = self.model().cloned() else {
            return false;
        };
        if answer.request != self.settings.auth_request || answer.choice != model.choice() {
            return false;
        }
        match answer.result {
            Ok(()) => {
                let user = model.signed_in_user().unwrap_or_default();
                self.settings.auth_phase = AuthPhase::SignedIn { user };
                self.settings.notice.clear();
                self.set_auth_status("signed in");
                self.grid.error = None;
                self.grid.guest_capped = false;
                self.start_search(self.grid.last_query.clone());
                true
            }
            Err(error) => {
                let reason = auth_error_text(&error);
                // A failed re-auth must not leave an older token or a live
                // session flag in place behind a failed status.
                model.deauthenticate();
                self.settings.auth_phase = AuthPhase::Failed {
                    reason: reason.clone(),
                };
                self.settings.notice.clear();
                self.set_auth_status(format!("sign in failed: {reason}"));
                true
            }
        }
    }

    pub(crate) fn scan_cache(&self) {
        let Some(model) = self.model() else {
            return;
        };
        let root = model.cache_root.clone();
        self.tasks.cache_scan.request((), move |_| CacheAnswer {
            bytes: cache_size(&root),
        });
    }

    pub(crate) fn clear_cache_click(&mut self) {
        if !self.settings.cache_clear_armed {
            self.settings.cache_clear_armed = true;
            self.note("click clear again to confirm");
            return;
        }
        self.settings.cache_clear_armed = false;
        self.note("cache cleared");
        self.clear_cache();
    }

    fn clear_cache(&mut self) {
        let Some(model) = self.model().cloned() else {
            return;
        };
        // Invalidate thumbnail work before touching the directory: queued
        // requests are dropped and late results are filtered by epoch.
        let epoch = self.grid.cache_epoch.get().wrapping_add(1);
        self.grid.cache_epoch.set(epoch);
        if let Some(thumbs) = &self.grid.thumbs {
            thumbs.clear_queue();
        }
        let root = model.cache_root.clone();
        // Rename the old directory aside so the re-requests below write into a
        // fresh root; deleting the old contents stays off the UI thread and
        // cannot remove a file a new request just produced.
        let trash = root.with_file_name(format!(
            "{}.clear-{}-{epoch}",
            root.file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("cache"),
            std::process::id()
        ));
        if std::fs::rename(&root, &trash).is_ok() {
            let _ = std::fs::create_dir_all(&root);
            self.tasks.cache_scan.request((), move |_| {
                let _ = std::fs::remove_dir_all(&trash);
                CacheAnswer { bytes: 0 }
            });
        } else {
            // A failed rename is rare (missing root, or an open handle on
            // Windows); clear in place before any new request can repopulate
            // the directory.
            let _ = std::fs::remove_dir_all(&root);
            let _ = std::fs::create_dir_all(&root);
            self.tasks
                .cache_scan
                .request((), |_| CacheAnswer { bytes: 0 });
        }
        self.grid.images.borrow_mut().clear();
        self.grid.lru.borrow_mut().clear();
        self.clear_detail_media();
        for tile in self.grid.tiles.borrow_mut().iter_mut() {
            let had_path = tile.thumb_path.take().is_some();
            if had_path || tile.state == TileState::Failed {
                tile.state = if tile.post.has_media_urls() {
                    TileState::Loading
                } else {
                    TileState::NoPreview
                };
            }
        }
        // Every entry refers to the deleted cache directory; both sets must be
        // empty so the active band can request the files again.
        self.grid.failed.borrow_mut().clear();
        self.grid.pending.borrow_mut().clear();
        // Seen thumbnails stay claimed (no re-fade after a clear), but a
        // fade claimed before the clear must not fire on the re-download.
        self.grid.thumb_fade_pending.borrow_mut().clear();
        self.grid.thumb_fade_due.set(false);
        self.grid.thumb_withheld.borrow_mut().clear();
        self.grid.band_dirty.set(true);
        self.request_band();
        self.bump_grid();
        if let Some(waker) = &self.ui.waker {
            waker();
        }
    }

}

/// One bounded line for a failed sign-in. Core already masks URLs and headers;
/// this only drops stray whitespace/newlines and caps the length.
fn auth_error_text(error: &str) -> String {
    let line = error.lines().next().unwrap_or("").trim();
    let line = if line.is_empty() { "sign in failed" } else { line };
    if line.chars().count() > 120 {
        let mut text: String = line.chars().take(117).collect();
        text.push('…');
        text
    } else {
        line.to_owned()
    }
}

pub(crate) fn settings_thumb_fade(model: &Result<Arc<AppModel>, String>) -> bool {
    model
        .as_ref()
        .ok()
        .map(|model| {
            model
                .settings
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .thumb_fade
        })
        .unwrap_or(true)
}

pub(crate) fn settings_animate_thumbs(model: &Result<Arc<AppModel>, String>) -> bool {
    model
        .as_ref()
        .ok()
        .map(|model| {
            model
                .settings
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .animate_thumbs
        })
        .unwrap_or(true)
}

pub(crate) fn settings_prefetch_thumbs(model: &Result<Arc<AppModel>, String>) -> bool {
    model
        .as_ref()
        .ok()
        .map(|model| {
            model
                .settings
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .prefetch_thumbs
        })
        .unwrap_or(true)
}

pub(crate) fn settings_tile_overlays(model: &Result<Arc<AppModel>, String>) -> bool {
    model
        .as_ref()
        .ok()
        .map(|model| {
            model
                .settings
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .tile_overlays
        })
        .unwrap_or(true)
}

pub(crate) fn settings_rounded_tiles(model: &Result<Arc<AppModel>, String>) -> bool {
    model
        .as_ref()
        .ok()
        .map(|model| {
            model
                .settings
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .rounded_tiles
        })
        .unwrap_or(true)
}

pub(crate) fn settings_drag_scroll(model: &Result<Arc<AppModel>, String>) -> bool {
    model
        .as_ref()
        .ok()
        .map(|model| {
            model
                .settings
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .drag_scroll
        })
        .unwrap_or(false)
}

fn cache_size(root: &std::path::Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(root) else {
        return 0;
    };
    let mut total = 0;
    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_dir() {
            total += cache_size(&entry.path());
        } else {
            total += meta.len();
        }
    }
    total
}
