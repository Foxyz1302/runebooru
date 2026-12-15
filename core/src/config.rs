//! Persisted user settings: selected source, last query and per-source
//! credentials. Kept UI-agnostic so every shell shares one file format.
//!
//! The file lives at `$XDG_CONFIG_HOME/leafbooru/config.json` (falling back to
//! `~/.config/leafbooru/config.json`) and is written atomically with `0600`
//! permissions on Unix. Credentials are plain text on disk (the same approach
//! as the Flutter app's Hive `booru_auth` box); the login state itself is not
//! persisted.

use std::ffi::OsStr;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

use crate::models::{CoreError, PAGE_SIZE, Result};

pub const SOURCE_FIXTURE: &str = "fixture";
pub const SOURCE_GELBOORU: &str = "gelbooru";
pub const SOURCE_SANKAKU: &str = "sankaku";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StoredAccount {
    pub user: String,
    pub key: String,
}

impl StoredAccount {
    pub fn is_empty(&self) -> bool {
        self.user.trim().is_empty() && self.key.trim().is_empty()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StoredSettings {
    /// `fixture`, `gelbooru` or `sankaku`.
    pub source: String,
    /// Last submitted query, restored into the search field on startup.
    pub query: String,
    pub gelbooru: StoredAccount,
    pub sankaku: StoredAccount,
    /// Video player volume, 0..=100. The UI clamps input; the file stores
    /// whatever it is given so a round trip never loses the user's value.
    pub video_volume: u8,
    pub video_muted: bool,
    pub video_loop: bool,
    /// Detail video ambience: the sharp video element gets a blurred,
    /// enlarged clone behind it (GPU clone-blur, both platforms — no CPU
    /// frame sampling). Default differs by platform (see
    /// [`default_video_ambience`]); a stored value always wins.
    #[serde(default = "default_video_ambience")]
    pub video_ambience: bool,
    /// Show the diagnostic performance overlay (UI/video frame pacing).
    pub perf_hud: bool,
    /// Grid layout: `waterfall` (masonry) or `justified` (full-width rows).
    pub grid_layout: String,
    /// Desktop: ease wheel scrolling instead of applying deltas instantly.
    pub smooth_scroll: bool,
    /// Desktop: left-button drag scrolls the grid.
    pub drag_scroll: bool,
    /// Detail: a horizontal pan that reaches the zoom edge continues into the
    /// pager and changes the post. Off means the pan clamps at the edge.
    pub edge_paging: bool,
    /// Reachable layout: the search capsule anchors to the bottom and the
    /// detail back/tags buttons mirror to the bottom for thumb use.
    pub bottom_ui: bool,
    /// Detail: how many neighbours on each side preload their full media
    /// in the background while a post is open (0 = current post only).
    pub preload_neighbors: u8,
    /// Detail: non-video posts larger than this (MiB) do not download
    /// until tapped. 0 disables the gate.
    pub large_image_mb: u32,
    /// Justified layout target row height in logical px (140-360).
    pub justified_row_height: u32,
    /// Waterfall maximum tile width in logical px (160-420).
    pub waterfall_tile_width: u32,
    /// Blurred tile thumbnails behind the tag/info chips (frosted glass).
    pub frosted_tags: bool,
    /// Frosted-glass backdrop blur on the search capsule, detail chips,
    /// video bar and tags sheet. Off draws the same translucent fills
    /// without the blur passes. Old files keep the default (`true`)
    /// through the container serde default.
    pub frosted_glass: bool,
    /// Grid: a post's thumbnail fades in the first time it becomes ready
    /// this search session instead of popping in. Old files keep the
    /// default (`true`) through the container serde default.
    pub thumb_fade: bool,
    /// Grid: animated thumbnails decode motion-capable and advance in the
    /// mounted band (still subject to the scroll-velocity pause). Off
    /// decodes an animated-classified tile's first frame only, like the
    /// pre-animated-band behaviour. Old files keep the default (`true`)
    /// through the container serde default.
    pub animate_thumbs: bool,
    /// Grid: thumbnail decode requests reach one viewport past the visible
    /// area on each side instead of only the mounted band (±200 px). Off
    /// requests the mounted band only. Old files keep the default (`true`)
    /// through the container serde default.
    pub prefetch_thumbs: bool,
    /// Grid: draw the per-tile overlay chips (file/resolution info,
    /// duration and tag badges). Off draws the thumbnail only. Old files
    /// keep the default (`true`) through the container serde default.
    pub tile_overlays: bool,
    /// Grid: round tile corners (radius 10 with a rounded clip). Off is
    /// square tiles at radius 0 with no rounded clip. Old files keep the
    /// default (`true`) through the container serde default.
    pub rounded_tiles: bool,
    /// Detail: draw the blurred ambient backdrop behind the media (and
    /// maintain its cross-blend texture during pager drags). Off draws
    /// the plain theme background. Old files keep the default (`true`)
    /// through the container serde default.
    pub detail_background: bool,
    /// Detail sheet: render the panel and tag chips fully opaque
    /// (enables the ScrollBlit path for the nested viewport; frosted
    /// translucency off). Default off (translucent). Old files keep
    /// the default (`false`) through the container serde default.
    pub sheet_opaque: bool,
    /// Posts requested per search page (the Flutter `postsPerPage`): the UI
    /// only writes a `PAGE_SIZE_OPTIONS` value, but the file stores whatever
    /// it is given and shells normalize at the point of use. Old files
    /// without the field load the pre-setting behaviour (20).
    #[serde(default = "default_page_size")]
    pub page_size: u32,
}

fn default_page_size() -> u32 {
    PAGE_SIZE
}

/// Platform default for `video_ambience` when a settings file does not
/// carry the field: on for desktop, off on Android. The clone-blur glow
/// is an extra full-screen blur pyramid over the video's layer target;
/// on Android that stacks on a 4K60 decode path that already measures
/// GPU-bound on the target phone, and it is unmeasured there — new
/// installs stay off until an on-device check says otherwise. Desktop
/// GPUs absorb the pyramid comfortably, so desktop defaults on. A
/// stored value (either platform) is preserved verbatim.
pub fn default_video_ambience() -> bool {
    !cfg!(target_os = "android")
}

impl Default for StoredSettings {
    fn default() -> Self {
        Self {
            source: SOURCE_FIXTURE.to_owned(),
            query: String::new(),
            gelbooru: StoredAccount::default(),
            sankaku: StoredAccount::default(),
            video_volume: 100,
            video_muted: false,
            video_loop: false,
            video_ambience: default_video_ambience(),
            perf_hud: false,
            grid_layout: "waterfall".to_owned(),
            smooth_scroll: true,
            drag_scroll: false,
            edge_paging: true,
            bottom_ui: false,
            preload_neighbors: 1,
            large_image_mb: 20,
            justified_row_height: 220,
            waterfall_tile_width: 280,
            frosted_tags: true,
            frosted_glass: true,
            thumb_fade: true,
            animate_thumbs: true,
            prefetch_thumbs: true,
            tile_overlays: true,
            rounded_tiles: true,
            detail_background: true,
            sheet_opaque: false,
            page_size: PAGE_SIZE,
        }
    }
}

impl StoredSettings {
    pub fn account(&self, source: &str) -> &StoredAccount {
        match source {
            SOURCE_GELBOORU => &self.gelbooru,
            SOURCE_SANKAKU => &self.sankaku,
            _ => &self.gelbooru,
        }
    }

    pub fn account_mut(&mut self, source: &str) -> &mut StoredAccount {
        match source {
            SOURCE_GELBOORU => &mut self.gelbooru,
            SOURCE_SANKAKU => &mut self.sankaku,
            _ => &mut self.gelbooru,
        }
    }
}

/// Environment fallback for the profile sandbox; the `--profile-dir`
/// command-line flag wins over it. See [`profile_dir`].
pub const PROFILE_DIR_ENV: &str = "LEAFBOORU_PROFILE_DIR";

static PROFILE_DIR: OnceLock<PathBuf> = OnceLock::new();

/// Install the explicit profile directory (the CLI's `--profile-dir`).
/// The first call wins; later calls are ignored so a relaunch or a second
/// caller cannot silently move the sandbox mid-process. Relative paths are
/// resolved against the current directory: an explicit sandbox must never
/// silently degrade to the live profile. Returns `true` when this call
/// installed the directory.
pub fn set_profile_dir(path: impl Into<PathBuf>) -> bool {
    PROFILE_DIR.set(absolutize(path.into())).is_ok()
}

/// The active profile sandbox, if any. Precedence: the directory installed
/// by [`set_profile_dir`] (CLI `--profile-dir`), then
/// `$LEAFBOORU_PROFILE_DIR`, then `None` (the live XDG profile).
///
/// Layout mirrors the XDG structure minus the host dirs, so a sandbox at
/// `<profile>` is exactly `XDG_CONFIG_HOME=<profile>/config` plus
/// `XDG_CACHE_HOME=<profile>/cache`:
/// - config: `<profile>/config/leafbooru/config.json`
/// - media cache: `<profile>/cache/leafbooru/media`
///   (the tag-type cache sits next to it in `<profile>/cache/leafbooru/`)
pub fn profile_dir() -> Option<PathBuf> {
    if let Some(dir) = PROFILE_DIR.get() {
        return Some(dir.clone());
    }
    let cwd = std::env::current_dir().unwrap_or_default();
    resolve_profile_dir(None, std::env::var_os(PROFILE_DIR_ENV).as_deref(), &cwd)
}

/// Pure precedence/layout resolution behind [`profile_dir`], testable
/// without mutating the process environment (unsafe in edition 2024).
/// Empty candidates count as unset; the first non-empty of CLI then env
/// wins and is absolutized against `cwd`.
pub fn resolve_profile_dir(cli: Option<&Path>, env: Option<&OsStr>, cwd: &Path) -> Option<PathBuf> {
    let raw = cli
        .filter(|path| !path.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .or_else(|| {
            env.filter(|value| !value.is_empty())
                .map(PathBuf::from)
        })?;
    Some(if raw.is_absolute() {
        raw
    } else {
        cwd.join(raw)
    })
}

fn absolutize(path: PathBuf) -> PathBuf {
    if path.is_absolute() {
        path
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(&path))
            .unwrap_or(path)
    }
}

/// Config file inside a profile sandbox; see [`profile_dir`] for the layout.
pub fn profile_config_path(profile: &Path) -> PathBuf {
    profile.join("config").join("leafbooru").join("config.json")
}

/// Media cache directory inside a profile sandbox; see [`profile_dir`].
pub fn profile_media_cache_dir(profile: &Path) -> PathBuf {
    profile.join("cache").join("leafbooru").join("media")
}

pub fn config_path() -> PathBuf {
    // A profile sandbox (CLI or env) wins over every other override so an
    // automated run can never read or write the live profile.
    if let Some(profile) = profile_dir() {
        return profile_config_path(&profile);
    }
    // Android has no XDG dirs and HOME may be unset; the host passes its
    // app-private files directory through this variable before first use.
    if let Some(dir) = std::env::var_os("LEAFBOORU_CONFIG_DIR")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
    {
        return dir.join("config.json");
    }
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config"))
        })
        .unwrap_or_else(|| PathBuf::from(".config"));
    base.join("leafbooru").join("config.json")
}

/// Directory for downloadable media and thumbnails.
///
/// A profile sandbox overrides it; next, `LEAFBOORU_CACHE_DIR` overrides it
/// (the Android host points this at the
/// app's private cache directory). Desktop defaults to
/// `$XDG_CACHE_HOME/leafbooru/media` and **must not** fall back to
/// `temp_dir()`: on most Linux desktops `/tmp` is a tmpfs whose pages the
/// kernel swaps into zram, so a multi-gigabyte video cache silently becomes
/// resident RAM. See `docs/22-MEMORY-AND-CACHE.md`.
pub fn media_cache_dir() -> PathBuf {
    // A profile sandbox wins here too (see `config_path`): downloads, the
    // LRU eviction and the tag-type cache all stay under the sandbox.
    if let Some(profile) = profile_dir() {
        return profile_media_cache_dir(&profile);
    }
    if let Some(dir) = std::env::var_os("LEAFBOORU_CACHE_DIR")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
    {
        return dir;
    }
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache"))
        })
        .unwrap_or_else(|| PathBuf::from(".cache"));
    base.join("leafbooru").join("media")
}

/// Small JSON cache of Gelbooru tag name -> type id, kept next to the media
/// directory (not inside it, so the media LRU never treats it as media).
pub fn tag_type_cache_path() -> PathBuf {
    let media = media_cache_dir();
    media
        .parent()
        .map(|dir| dir.join("gelbooru-tag-types.json"))
        .unwrap_or_else(|| media.join("gelbooru-tag-types.json"))
}

pub fn load_settings() -> StoredSettings {
    load_settings_from(&config_path())
}

/// Missing or unreadable files fall back to defaults; a corrupt settings file
/// must never stop the app from starting.
pub fn load_settings_from(path: &Path) -> StoredSettings {
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

pub fn save_settings(settings: &StoredSettings) -> Result<PathBuf> {
    save_settings_to(&config_path(), settings)
}

pub fn save_settings_to(path: &Path, settings: &StoredSettings) -> Result<PathBuf> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
        }
    }
    let json = serde_json::to_vec_pretty(settings)
        .map_err(|err| CoreError::Config(err.to_string()))?;
    let tmp = path.with_extension("json.tmp");
    {
        let mut options = fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp)?;
        file.write_all(&json)?;
        file.sync_all()?;
    }
    fs::rename(&tmp, path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    Ok(path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    fn temp_path() -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir()
            .join(format!("leafbooru-settings-{nanos}"))
            .join("config.json")
    }

    #[test]
    fn settings_round_trip_per_source_accounts() {
        let path = temp_path();
        let mut settings = StoredSettings::default();
        settings.source = SOURCE_SANKAKU.to_owned();
        settings.query = "rating:s".to_owned();
        settings.sankaku = StoredAccount {
            user: "user@example.invalid".to_owned(),
            key: "secret".to_owned(),
        };
        settings.gelbooru = StoredAccount {
            user: "42".to_owned(),
            key: "abcdef".to_owned(),
        };
        save_settings_to(&path, &settings).unwrap();
        let loaded = load_settings_from(&path);
        assert_eq!(loaded, settings);
        assert_eq!(loaded.account(SOURCE_SANKAKU).user, "user@example.invalid");
        assert_eq!(loaded.account(SOURCE_GELBOORU).key, "abcdef");
        assert!(!loaded.account(SOURCE_GELBOORU).is_empty());
    }

    #[test]
    fn missing_or_corrupt_settings_fall_back_to_defaults() {
        let missing = temp_path();
        assert_eq!(load_settings_from(&missing), StoredSettings::default());

        let corrupt = temp_path();
        fs::create_dir_all(corrupt.parent().unwrap()).unwrap();
        fs::write(&corrupt, b"{not json").unwrap();
        assert_eq!(load_settings_from(&corrupt), StoredSettings::default());
        assert_eq!(StoredSettings::default().source, SOURCE_FIXTURE);
    }

    #[test]
    fn old_settings_files_get_video_defaults() {
        // Shape written before video preferences existed.
        let old = r#"{
            "source": "sankaku",
            "query": "rating:s",
            "gelbooru": {"user": "42", "key": "abcdef"},
            "sankaku": {"user": "user@example.invalid", "key": "secret"}
        }"#;
        let settings: StoredSettings = serde_json::from_str(old).unwrap();
        assert_eq!(settings.source, SOURCE_SANKAKU);
        assert_eq!(settings.query, "rating:s");
        assert_eq!(settings.video_volume, 100);
        assert!(!settings.video_muted);
        assert!(!settings.video_loop);
        assert_eq!(
            settings.video_ambience,
            default_video_ambience(),
            "old files get the platform ambience default"
        );
        assert!(!settings.perf_hud);
        assert!(
            settings.edge_paging,
            "an old file keeps the current edge-paging default"
        );
        assert!(
            settings.thumb_fade,
            "an old file keeps the thumb-fade default"
        );
        assert!(
            settings.animate_thumbs,
            "an old file keeps animated thumbnails on"
        );
        assert!(
            settings.prefetch_thumbs,
            "an old file keeps thumbnail prefetch on"
        );
        assert!(
            settings.frosted_glass,
            "an old file keeps frosted glass on"
        );
        assert_eq!(
            settings.page_size, 20,
            "an old file without page_size keeps the pre-setting page size"
        );
        // The rest of the document survives too.
        assert_eq!(
            settings.account(SOURCE_SANKAKU).user,
            "user@example.invalid"
        );
        assert_eq!(settings.account(SOURCE_GELBOORU).key, "abcdef");
    }

    #[test]
    fn video_ambience_default_is_platform_gated_and_stored_values_win() {
        // The platform default fn is the single source for both the
        // struct Default and the serde-missing-field default.
        assert_eq!(default_video_ambience(), !cfg!(target_os = "android"));
        assert_eq!(
            StoredSettings::default().video_ambience,
            default_video_ambience()
        );
        // A stored value survives on both platforms, whichever way the
        // platform default points on this build.
        for stored in [true, false] {
            let json = format!(r#"{{"video_ambience": {stored}}}"#);
            let settings: StoredSettings = serde_json::from_str(&json).unwrap();
            assert_eq!(settings.video_ambience, stored, "stored {stored} preserved");
        }
        // Missing field -> serde default fn (== struct default here).
        let settings: StoredSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(settings.video_ambience, default_video_ambience());
    }

    #[test]
    fn video_preferences_round_trip() {
        let path = temp_path();
        let mut settings = StoredSettings::default();
        // Stored verbatim: the UI clamps volume, not the config layer.
        settings.video_volume = 0;
        settings.video_muted = true;
        settings.video_loop = true;
        settings.perf_hud = true;
        save_settings_to(&path, &settings).unwrap();
        let loaded = load_settings_from(&path);
        assert_eq!(loaded, settings);
        assert_eq!(loaded.video_volume, 0);
        assert!(loaded.video_muted);
        assert!(loaded.video_loop);
        assert!(loaded.perf_hud);
    }

    #[test]
    fn preload_and_large_gate_round_trip() {
        let path = temp_path();
        let mut settings = StoredSettings::default();
        assert_eq!(settings.preload_neighbors, 1);
        assert_eq!(settings.large_image_mb, 20);
        settings.preload_neighbors = 3;
        settings.large_image_mb = 50;
        save_settings_to(&path, &settings).unwrap();
        let loaded = load_settings_from(&path);
        assert_eq!(loaded, settings);
        assert_eq!(loaded.preload_neighbors, 3);
        assert_eq!(loaded.large_image_mb, 50);
    }

    #[test]
    fn page_size_round_trips_and_defaults() {
        assert_eq!(StoredSettings::default().page_size, 20);
        let path = temp_path();
        let mut settings = StoredSettings::default();
        settings.page_size = 40;
        save_settings_to(&path, &settings).unwrap();
        let loaded = load_settings_from(&path);
        assert_eq!(loaded, settings);
        assert_eq!(loaded.page_size, 40);

        // A hand-written non-default value loads verbatim; shells normalize.
        let written: StoredSettings = serde_json::from_str(r#"{"page_size": 75}"#).unwrap();
        assert_eq!(written.page_size, 75);
        assert_eq!(written.source, SOURCE_FIXTURE);
    }

    #[test]
    fn edge_paging_round_trips() {
        let path = temp_path();
        let mut settings = StoredSettings::default();
        assert!(settings.edge_paging, "edge paging is on by default");
        settings.edge_paging = false;
        save_settings_to(&path, &settings).unwrap();
        let loaded = load_settings_from(&path);
        assert_eq!(loaded, settings);
        assert!(!loaded.edge_paging);
    }

    #[test]
    fn frosted_glass_round_trips_and_defaults_on() {
        assert!(StoredSettings::default().frosted_glass);

        let path = temp_path();
        let mut settings = StoredSettings::default();
        settings.frosted_glass = false;
        save_settings_to(&path, &settings).unwrap();
        let loaded = load_settings_from(&path);
        assert_eq!(loaded, settings);
        assert!(!loaded.frosted_glass);

        let written: StoredSettings = serde_json::from_str(r#"{"frosted_glass": false}"#).unwrap();
        assert!(!written.frosted_glass);
    }

    #[test]
    fn thumb_fade_round_trips_and_defaults_on() {
        assert!(StoredSettings::default().thumb_fade);

        let path = temp_path();
        let mut settings = StoredSettings::default();
        settings.thumb_fade = false;
        save_settings_to(&path, &settings).unwrap();
        let loaded = load_settings_from(&path);
        assert_eq!(loaded, settings);
        assert!(!loaded.thumb_fade);
    }

    #[test]
    fn animate_and_prefetch_thumbs_round_trip_and_default_on() {
        assert!(StoredSettings::default().animate_thumbs);
        assert!(StoredSettings::default().prefetch_thumbs);

        let path = temp_path();
        let mut settings = StoredSettings::default();
        settings.animate_thumbs = false;
        settings.prefetch_thumbs = false;
        save_settings_to(&path, &settings).unwrap();
        let loaded = load_settings_from(&path);
        assert_eq!(loaded, settings);
        assert!(!loaded.animate_thumbs);
        assert!(!loaded.prefetch_thumbs);

        // Missing fields keep the on defaults (container serde default).
        let written: StoredSettings = serde_json::from_str("{}").unwrap();
        assert!(written.animate_thumbs);
        assert!(written.prefetch_thumbs);

        // A stored false survives verbatim.
        let written: StoredSettings =
            serde_json::from_str(r#"{"animate_thumbs": false, "prefetch_thumbs": false}"#).unwrap();
        assert!(!written.animate_thumbs);
        assert!(!written.prefetch_thumbs);
    }

    #[test]
    fn tile_overlays_and_rounded_tiles_round_trip_and_default_on() {
        assert!(StoredSettings::default().tile_overlays);
        assert!(StoredSettings::default().rounded_tiles);

        let path = temp_path();
        let mut settings = StoredSettings::default();
        settings.tile_overlays = false;
        settings.rounded_tiles = false;
        save_settings_to(&path, &settings).unwrap();
        let loaded = load_settings_from(&path);
        assert_eq!(loaded, settings);
        assert!(!loaded.tile_overlays);
        assert!(!loaded.rounded_tiles);

        let written: StoredSettings = serde_json::from_str("{}").unwrap();
        assert!(written.tile_overlays);
        assert!(written.rounded_tiles);

        let written: StoredSettings =
            serde_json::from_str(r#"{"tile_overlays": false, "rounded_tiles": false}"#).unwrap();
        assert!(!written.tile_overlays);
        assert!(!written.rounded_tiles);
    }

    #[test]
    fn detail_background_defaults_on_and_round_trips() {
        assert!(StoredSettings::default().detail_background);
        let mut settings = StoredSettings::default();
        settings.detail_background = false;
        let written = serde_json::to_string(&settings).unwrap();
        let loaded: StoredSettings = serde_json::from_str(&written).unwrap();
        assert!(!loaded.detail_background);
        let loaded: StoredSettings = serde_json::from_str(r#"{}"#).unwrap();
        assert!(loaded.detail_background);
    }

    #[test]
    fn sheet_opaque_defaults_off_and_round_trips() {
        assert!(!StoredSettings::default().sheet_opaque);
        let mut settings = StoredSettings::default();
        settings.sheet_opaque = true;
        let written = serde_json::to_string(&settings).unwrap();
        let loaded: StoredSettings = serde_json::from_str(&written).unwrap();
        assert!(loaded.sheet_opaque);
        let loaded: StoredSettings = serde_json::from_str(r#"{}"#).unwrap();
        assert!(!loaded.sheet_opaque);
    }

    #[test]
    fn profile_dir_precedence_is_cli_then_env_then_none() {
        let cwd = Path::new("/work");
        let cli = Path::new("/tmp/cli-profile");
        let env = std::ffi::OsStr::new("/tmp/env-profile");
        assert_eq!(
            resolve_profile_dir(Some(cli), Some(env), cwd),
            Some(PathBuf::from("/tmp/cli-profile")),
            "CLI wins over env"
        );
        assert_eq!(
            resolve_profile_dir(None, Some(env), cwd),
            Some(PathBuf::from("/tmp/env-profile")),
            "env wins over the live profile"
        );
        assert_eq!(resolve_profile_dir(None, None, cwd), None);
        assert_eq!(
            resolve_profile_dir(None, Some(std::ffi::OsStr::new("")), cwd),
            None,
            "an empty env value counts as unset"
        );
        assert_eq!(
            resolve_profile_dir(Some(Path::new("")), Some(env), cwd),
            Some(PathBuf::from("/tmp/env-profile")),
            "an empty CLI value does not mask the env"
        );
    }

    #[test]
    fn profile_dir_relative_paths_are_absolutized() {
        let cwd = Path::new("/work");
        assert_eq!(
            resolve_profile_dir(Some(Path::new("sandbox")), None, cwd),
            Some(PathBuf::from("/work/sandbox")),
            "a relative sandbox must stay a sandbox, never the live profile"
        );
        assert_eq!(
            resolve_profile_dir(
                None,
                Some(std::ffi::OsStr::new("nested/sandbox")),
                cwd
            ),
            Some(PathBuf::from("/work/nested/sandbox"))
        );
    }

    #[test]
    fn profile_layout_mirrors_xdg_minus_host_dirs() {
        let profile = Path::new("/tmp/test-profile");
        assert_eq!(
            profile_config_path(profile),
            PathBuf::from("/tmp/test-profile/config/leafbooru/config.json")
        );
        let media = profile_media_cache_dir(profile);
        assert_eq!(
            media,
            PathBuf::from("/tmp/test-profile/cache/leafbooru/media")
        );
        // The tag-type cache derives from the media dir's parent, so it
        // stays inside the sandbox too.
        assert_eq!(
            media.parent().unwrap().join("gelbooru-tag-types.json"),
            PathBuf::from("/tmp/test-profile/cache/leafbooru/gelbooru-tag-types.json")
        );
    }

    #[test]
    fn sandbox_settings_round_trip_never_touches_live_paths() {
        let profile = temp_path().parent().unwrap().to_path_buf();
        let path = profile_config_path(&profile);
        let mut settings = StoredSettings::default();
        settings.query = "fixture".to_owned();
        save_settings_to(&path, &settings).unwrap();
        assert_eq!(load_settings_from(&path).query, "fixture");
        assert!(
            path.starts_with(&profile),
            "sandbox config stays under the profile: {}",
            path.display()
        );
    }

    #[cfg(unix)]
    #[test]
    fn saved_file_is_private() {
        use std::os::unix::fs::PermissionsExt as _;

        let path = temp_path();
        save_settings_to(&path, &StoredSettings::default()).unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
}
