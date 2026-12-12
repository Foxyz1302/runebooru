//! Shared application model: source + paging state, settings, generation guards.
//! Rune's UI thread borrows it briefly and never holds a lock across a frame; workers use the
//! worker-safe methods (`source`, `media_path*`, `authenticate`). Ported from `app/src/model.rs`
//! with GPUI-specific video stats removed (M5 adds them back through the mpv session).

mod settings_saver;
mod source;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Instant;

use leafbooru_core::cache::DiskCache;
use leafbooru_core::config::{self, StoredSettings, load_settings};
use leafbooru_core::fixtures::FixtureSource;
use leafbooru_core::models::{MediaLocation, MediaVariant, Page, Post, PostId, SearchQuery};
use leafbooru_core::net_source::{HttpBooru, SourceCredentials};
use leafbooru_core::source::BooruSource;
use leafbooru_core::state::{AppState, SearchSnapshot};

pub use leafbooru_core::{
    GUEST_POST_CAP, PAGE_SIZE, PAGE_SIZE_OPTIONS, normalize_page_size, page_size_at_index,
    page_size_index,
};
pub use source::SourceChoice;

use settings_saver::SettingsSaver;

/// Determinate download progress for one detail media request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DownloadProgress {
    /// Bytes written to the cache so far.
    pub done: u64,
    /// `Content-Length`, or the finished size when the source reported no
    /// total. `None` while the header is absent and bytes are still arriving.
    pub total: Option<u64>,
}

/// One full-media download for a detail post: the worker thread that runs it
/// and every waiter that re-attaches after the user swipes away and back share
/// this entry, so a post never downloads twice at once. It lives in the model,
/// not the shell, so a page change (which clears the shell's request map and
/// supersedes the `Latest` answer slot) cannot orphan the download or lose
/// its result: returning to the post waits on the same entry instead of
/// starting over from byte zero.
pub(crate) struct DetailDownload {
    generation: u64,
    state: Mutex<Option<Result<PathBuf, String>>>,
    ready: Condvar,
}

impl DetailDownload {
    fn new(generation: u64) -> Self {
        Self {
            generation,
            state: Mutex::new(None),
            ready: Condvar::new(),
        }
    }

    pub(crate) fn finish(&self, result: Result<PathBuf, String>) {
        {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if state.is_none() {
                *state = Some(result);
            }
        }
        self.ready.notify_all();
    }

    pub(crate) fn wait(&self) -> Result<PathBuf, String> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(result) = state.as_ref() {
                return result.clone();
            }
            state = self
                .ready
                .wait(state)
                .unwrap_or_else(|e| e.into_inner());
        }
    }

    pub(crate) fn result(&self) -> Option<Result<PathBuf, String>> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn is_running(&self) -> bool {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).is_none()
    }
}

/// Counting semaphore capping concurrent detail download workers, so swiping
/// through many posts queues threads on a condvar instead of opening many
/// downloads at once (the count matches the old shared `Latest` pool cap).
struct DownloadSlots {
    available: Mutex<usize>,
    ready: Condvar,
}

pub(crate) struct DownloadSlotPermit {
    slots: Arc<DownloadSlots>,
}

impl DownloadSlots {
    fn new(permits: usize) -> Self {
        Self {
            available: Mutex::new(permits),
            ready: Condvar::new(),
        }
    }

    fn acquire(self: &Arc<Self>) -> DownloadSlotPermit {
        let mut available = self.available.lock().unwrap_or_else(|e| e.into_inner());
        while *available == 0 {
            available = self.ready.wait(available).unwrap_or_else(|e| e.into_inner());
        }
        *available -= 1;
        DownloadSlotPermit {
            slots: Arc::clone(self),
        }
    }
}

impl Drop for DownloadSlotPermit {
    fn drop(&mut self) {
        {
            let mut available = self
                .slots
                .available
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            *available += 1;
        }
        self.slots.ready.notify_one();
    }
}

const DETAIL_DOWNLOAD_WORKERS: usize = 4;

/// Thumbnail throughput for the diagnostics HUD (grid page only).
#[derive(Clone, Copy, Debug, Default)]
pub struct ThumbStats {
    /// Thumbnails that finished since the app started.
    pub completed: u64,
    /// Requests issued but not completed yet (queue plus in flight).
    pub pending: u64,
    /// Bytes written by the completed thumbnails (cache file sizes).
    pub bytes: u64,
    /// Mean request-to-ready latency.
    pub avg_ms: f32,
}

struct Inner {
    state: AppState,
    source: Arc<dyn BooruSource>,
    http: Option<Arc<HttpBooru>>,
    choice: SourceChoice,
}

/// Queue/in-flight thumbnail requests, keyed by post id with the moment the
/// request was issued, plus the search generation they belong to.
struct ThumbTrack {
    generation: u64,
    started: HashMap<PostId, Instant>,
}

/// Shared, thread-safe application state. The shell holds one `Arc<AppModel>`.
pub struct AppModel {
    inner: Mutex<Inner>,
    pub settings: Mutex<StoredSettings>,
    pub credentials: Arc<Mutex<SourceCredentials>>,
    pub cache_root: PathBuf,
    settings_saver: SettingsSaver,
    search_gen: AtomicU64,
    /// Detail media download progress, keyed by post id and written by the
    /// worker thread. Polled by the detail timer; never read under the UI lock.
    detail_progress: Mutex<HashMap<PostId, DownloadProgress>>,
    /// Bumped on progress writes so the detail tick knows to repaint.
    detail_progress_rev: AtomicU64,
    /// Last revision the detail tick consumed.
    detail_progress_seen: AtomicU64,
    /// Full-media downloads keyed by post id; see [`DetailDownload`]. Entries
    /// are replaced on a search-generation change or after a failure.
    detail_downloads: Mutex<HashMap<PostId, Arc<DetailDownload>>>,
    /// How many download workers were ever started per post id.
    detail_download_starts: Mutex<HashMap<PostId, u64>>,
    detail_download_slots: Arc<DownloadSlots>,
    /// Queue/in-flight thumbnail requests for the HUD.
    thumb_track: Mutex<ThumbTrack>,
    thumb_completed: AtomicU64,
    thumb_bytes: AtomicU64,
    thumb_micros: AtomicU64,
}

impl AppModel {
    pub fn new() -> Result<Self, String> {
        let mut settings = load_settings();
        apply_fixtures_override(&mut settings, crate::util::cli::fixtures_requested());
        if let Some(source) = crate::util::cli::source_override() {
            settings.source = source;
        }
        Self::with_paths(
            settings,
            config::config_path(),
            config::media_cache_dir(),
        )
    }

    /// Build with explicit settings and paths. Tests use this instead of
    /// mutating process environment (unsafe in edition 2024).
    pub fn with_paths(
        settings: StoredSettings,
        settings_path: PathBuf,
        cache_root: PathBuf,
    ) -> Result<Self, String> {
        let choice = SourceChoice::from_stored(&settings.source);
        let credentials = Arc::new(Mutex::new(SourceCredentials::default()));
        // Preload the stored account so the first search and every media
        // request carry credentials. The session itself is re-established by
        // an explicit sign-in.
        if let Some(kind) = choice.kind() {
            let account = settings.account(kind.id());
            if !account.is_empty() {
                *credentials.lock().unwrap_or_else(|e| e.into_inner()) = SourceCredentials {
                    user: account.user.clone(),
                    key: account.key.clone(),
                    logged_in: false,
                };
            }
        }
        let (source, http) = build_source(choice, &credentials).map_err(|e| e.to_string())?;
        let mut state = AppState::new(
            source.clone(),
            DiskCache::new(&cache_root).map_err(|e| e.to_string())?,
        );
        state.set_page_size(settings.page_size);
        Ok(Self {
            inner: Mutex::new(Inner {
                state,
                source,
                http,
                choice,
            }),
            settings: Mutex::new(settings),
            credentials,
            cache_root,
            settings_saver: SettingsSaver::new(settings_path),
            search_gen: AtomicU64::new(1),
            detail_progress: Mutex::new(HashMap::new()),
            detail_progress_rev: AtomicU64::new(0),
            detail_progress_seen: AtomicU64::new(0),
            detail_downloads: Mutex::new(HashMap::new()),
            detail_download_starts: Mutex::new(HashMap::new()),
            detail_download_slots: Arc::new(DownloadSlots::new(DETAIL_DOWNLOAD_WORKERS)),
            thumb_track: Mutex::new(ThumbTrack {
                generation: 0,
                started: HashMap::new(),
            }),
            thumb_completed: AtomicU64::new(0),
            thumb_bytes: AtomicU64::new(0),
            thumb_micros: AtomicU64::new(0),
        })
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn choice(&self) -> SourceChoice {
        self.inner().choice
    }

    pub fn source_id(&self) -> String {
        self.inner().state.source_id().to_owned()
    }

    /// The current source handle, for workers that run a search off the UI
    /// thread (search and paging).
    pub fn source(&self) -> Arc<dyn BooruSource> {
        Arc::clone(&self.inner().source)
    }

    pub fn is_authenticated(&self) -> bool {
        self.credentials
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .logged_in
    }

    /// The user id of the live session, if one is signed in.
    pub fn signed_in_user(&self) -> Option<String> {
        let credentials = self.credentials.lock().unwrap_or_else(|e| e.into_inner());
        (credentials.logged_in && !credentials.user.trim().is_empty())
            .then(|| credentials.user.clone())
    }

    pub fn post_count(&self) -> usize {
        self.inner().state.post_count()
    }

    pub fn page(&self) -> u32 {
        self.inner().state.page()
    }

    pub fn query(&self) -> String {
        self.inner().state.query().to_owned()
    }

    /// Persist the last submitted query so a restart restores it.
    pub fn remember_query(&self, query: &str) {
        {
            let mut settings = self.settings.lock().unwrap_or_else(|e| e.into_inner());
            if settings.query == query {
                return;
            }
            settings.query = query.to_owned();
        }
        self.persist_settings();
    }

    /// True when the current source has stored (non-empty) account fields.
    pub fn has_stored_account(&self) -> bool {
        let Some(kind) = self.choice().kind() else {
            return false;
        };
        let settings = self.settings.lock().unwrap_or_else(|e| e.into_inner());
        !settings.account(kind.id()).is_empty()
    }

    pub fn posts_snapshot(&self) -> Vec<Post> {
        self.inner().state.posts().to_vec()
    }

    /// Posts from `start` to the end. The append path extends the tiles with only
    /// the new tail instead of cloning every post it already shows.
    pub fn posts_since(&self, start: usize) -> Vec<Post> {
        self.inner()
            .state
            .posts()
            .get(start..)
            .map(|posts| posts.to_vec())
            .unwrap_or_default()
    }

    pub fn post_at(&self, index: usize) -> Option<Post> {
        self.inner().state.posts().get(index).cloned()
    }

    /// Generation for the current search. Workers capture it and results are
    /// discarded when it no longer matches.
    pub fn search_gen(&self) -> u64 {
        self.search_gen.load(Ordering::Acquire)
    }

    /// Start a new search generation (clears the visible list).
    pub fn begin_search(&self, query: &str) -> u64 {
        let generation = self.search_gen.fetch_add(1, Ordering::AcqRel) + 1;
        let page_size = self.page_size();
        let mut inner = self.inner();
        inner.state.set_page_size(page_size);
        inner.state.clear();
        inner.state.set_query(query.to_owned());
        generation
    }

    /// Install the first page of a search if it is still current.
    pub fn apply_page(&self, generation: u64, query: String, page: Page) -> bool {
        if generation != self.search_gen() {
            return false;
        }
        self.inner().state.apply_page(query, page);
        true
    }

    /// Snapshot the live search (posts and paging cursor) for the shell's
    /// search stack. Media stays in the shared caches either way.
    pub fn search_snapshot(&self) -> SearchSnapshot {
        self.inner().state.snapshot()
    }

    /// Install a stack snapshot as the live search and return the new
    /// generation. The bump invalidates search/more answers still in
    /// flight for the frame being replaced; no search is issued, so the
    /// restored frame resumes paging from its saved cursor as-is.
    pub fn restore_search(&self, snapshot: SearchSnapshot) -> u64 {
        let generation = self.search_gen.fetch_add(1, Ordering::AcqRel) + 1;
        self.inner().state.restore(snapshot);
        generation
    }

    /// Append a page if it is still current. Returns the number of new posts.
    pub fn apply_more(&self, generation: u64, page: Page) -> Option<usize> {
        if generation != self.search_gen() {
            return None;
        }
        let before = self.post_count();
        self.inner().state.apply_more(page);
        Some(self.post_count().saturating_sub(before))
    }

    pub fn next_page_query(&self) -> Option<SearchQuery> {
        let limit = self.page_size();
        self.inner()
            .state
            .next_page_query()
            .map(|query| query.with_limit(limit))
    }

    /// The page size searches request: the stored setting, snapped to a
    /// `PAGE_SIZE_OPTIONS` entry. Read fresh so a settings change applies
    /// to the next search or page without a restart.
    pub fn page_size(&self) -> u32 {
        let stored = self
            .settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .page_size;
        normalize_page_size(stored)
    }

    /// Store a new page size (normalized), sync the paging state and
    /// persist. Loaded posts keep the size they were fetched with; the
    /// next search or page uses the new one.
    pub fn set_page_size(&self, limit: u32) {
        let next = normalize_page_size(limit);
        {
            let mut settings = self.settings.lock().unwrap_or_else(|e| e.into_inner());
            settings.page_size = next;
        }
        self.inner().state.set_page_size(next);
        self.persist_settings();
    }

    pub fn has_more(&self) -> bool {
        self.inner().state.has_more()
    }

    /// Sankaku stops serving anonymous users after 200 posts.
    pub fn at_guest_limit(&self) -> bool {
        matches!(self.choice(), SourceChoice::Sankaku)
            && !self.is_authenticated()
            && self.post_count() >= GUEST_POST_CAP
    }

    pub fn take_error(&self) -> Option<String> {
        self.inner().state.take_error()
    }

    // ------------------------------------------------- detail download progress

    /// Worker-safe: record how many bytes of a full-media download have landed.
    /// Only a coarse delta bumps the revision, so a fast link cannot ask the
    /// detail view to repaint more than about once per 64 KiB.
    pub fn note_detail_progress(&self, id: PostId, done: u64, total: Option<u64>) {
        let next = DownloadProgress { done, total };
        let notify = {
            let mut map = self
                .detail_progress
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            match map.insert(id, next) {
                None => true,
                Some(prev) => {
                    prev.total != next.total
                        || next.done.saturating_sub(prev.done) >= 64 * 1024
                        || next
                            .total
                            .is_some_and(|total| next.done >= total && prev.done < total)
                }
            }
        };
        if notify {
            self.detail_progress_rev.fetch_add(1, Ordering::Release);
        }
    }

    /// Latest recorded download progress for `id`, if a download started.
    pub fn detail_progress(&self, id: PostId) -> Option<DownloadProgress> {
        self.detail_progress
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&id)
            .copied()
    }

    /// Keep progress only for ids the detail view still has a worker in flight
    /// for.
    pub fn retain_detail_progress(&self, keep: impl Fn(u64) -> bool) {
        self.detail_progress
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|id, _| keep(*id));
    }

    /// Join the download for `id` under `generation`, creating it when there
    /// is nothing reusable. The bool says whether the caller must run the
    /// download: it is false while a worker is already running and after a
    /// success (the finished path is reused), and true for a first attempt or
    /// a retry after a failure. A generation mismatch (new search or source,
    /// where the same id may name different media) always starts fresh.
    pub(crate) fn begin_detail_download(
        &self,
        id: PostId,
        generation: u64,
    ) -> (Arc<DetailDownload>, bool) {
        let mut downloads = self
            .detail_downloads
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = downloads.get(&id)
            && existing.generation == generation
            && !matches!(existing.result(), Some(Err(_)))
        {
            return (Arc::clone(existing), false);
        }
        let entry = Arc::new(DetailDownload::new(generation));
        downloads.insert(id, Arc::clone(&entry));
        let mut starts = self
            .detail_download_starts
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *starts.entry(id).or_default() += 1;
        (entry, true)
    }

    pub(crate) fn detail_download(&self, id: PostId) -> Option<Arc<DetailDownload>> {
        self.detail_downloads
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&id)
            .cloned()
    }

    #[cfg(test)]
    pub(crate) fn detail_download_starts(&self, id: PostId) -> u64 {
        self.detail_download_starts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&id)
            .copied()
            .unwrap_or(0)
    }

    pub(crate) fn detail_download_running_ids(&self) -> Vec<PostId> {
        self.detail_downloads
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|(_, entry)| entry.is_running())
            .map(|(id, _)| *id)
            .collect()
    }

    /// Forget one download entry so the next `begin_detail_download` starts
    /// a fresh attempt (explicit retry after a failure or a decode error).
    /// A worker still running keeps its entry alive through its own `Arc`.
    pub(crate) fn forget_detail_download(&self, id: PostId) {
        self.detail_downloads
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&id);
    }

    /// Forget every download entry (the disk cache was cleared, so finished
    /// paths point at deleted files). Workers still running keep their entry
    /// alive through their own `Arc` and finish into it harmlessly.
    pub(crate) fn clear_detail_downloads(&self) {
        self.detail_downloads
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    pub(crate) fn acquire_detail_download_slot(&self) -> DownloadSlotPermit {
        Arc::clone(&self.detail_download_slots).acquire()
    }

    /// True once per progress revision.
    pub fn take_detail_progress_update(&self) -> bool {
        let revision = self.detail_progress_rev.load(Ordering::Acquire);
        self.detail_progress_seen.swap(revision, Ordering::AcqRel) != revision
    }

    // --------------------------------------------------------- thumbnail stats

    /// Record a queued thumbnail request. A new search generation starts a new
    /// pending set; the cumulative counters keep running.
    pub fn note_thumb_requested(&self, generation: u64, id: PostId) {
        let mut track = self.thumb_track.lock().unwrap_or_else(|e| e.into_inner());
        if track.generation != generation {
            track.generation = generation;
            track.started.clear();
        }
        track.started.entry(id).or_insert_with(Instant::now);
    }

    /// A queued request was discarded before a worker started it (the visible
    /// band moved). It never completes, so drop it from the pending count.
    pub fn note_thumb_cancelled(&self, generation: u64, id: PostId) {
        let mut track = self.thumb_track.lock().unwrap_or_else(|e| e.into_inner());
        if track.generation == generation {
            track.started.remove(&id);
        }
    }

    /// A thumbnail request failed; it leaves the pending set and is not
    /// counted as a completed load.
    pub fn note_thumb_failed(&self, generation: u64, id: PostId) {
        let mut track = self.thumb_track.lock().unwrap_or_else(|e| e.into_inner());
        if track.generation == generation {
            track.started.remove(&id);
        }
    }

    /// A thumbnail is on disk: count the load and its request-to-ready
    /// latency. `bytes` is the cache file size.
    pub fn note_thumb_loaded(&self, generation: u64, id: PostId, bytes: u64) {
        let micros = {
            let mut track = self.thumb_track.lock().unwrap_or_else(|e| e.into_inner());
            if track.generation != generation {
                return;
            }
            track
                .started
                .remove(&id)
                .map(|start| start.elapsed().as_micros() as u64)
                .unwrap_or(0)
        };
        self.thumb_completed.fetch_add(1, Ordering::Relaxed);
        self.thumb_bytes.fetch_add(bytes, Ordering::Relaxed);
        self.thumb_micros.fetch_add(micros, Ordering::Relaxed);
    }

    /// Snapshot for the HUD. `pending` ignores a stale generation so a new
    /// search starts from zero without waiting for the old results.
    pub fn thumb_stats(&self) -> ThumbStats {
        let completed = self.thumb_completed.load(Ordering::Relaxed);
        let bytes = self.thumb_bytes.load(Ordering::Relaxed);
        let micros = self.thumb_micros.load(Ordering::Relaxed);
        let pending = {
            let track = self.thumb_track.lock().unwrap_or_else(|e| e.into_inner());
            if track.generation == self.search_gen() {
                track.started.len() as u64
            } else {
                0
            }
        };
        ThumbStats {
            completed,
            pending,
            bytes,
            avg_ms: if completed > 0 {
                micros as f32 / completed as f32 / 1000.0
            } else {
                0.0
            },
        }
    }

    /// Switch source, rebuild the state, bump the generation and persist the
    /// choice. The caller re-runs the search.
    pub fn switch_source(&self, choice: SourceChoice) -> Result<(), String> {
        self.search_gen.fetch_add(1, Ordering::AcqRel);
        // Each source has its own stored account; do not carry the previous
        // source's credentials into the new one.
        if let Some(kind) = choice.kind() {
            let account = {
                let settings = self.settings.lock().unwrap_or_else(|e| e.into_inner());
                settings.account(kind.id()).clone()
            };
            *self.credentials.lock().unwrap_or_else(|e| e.into_inner()) = SourceCredentials {
                user: account.user,
                key: account.key,
                logged_in: false,
            };
        } else {
            *self.credentials.lock().unwrap_or_else(|e| e.into_inner()) =
                SourceCredentials::default();
        }
        let (source, http) = build_source(choice, &self.credentials).map_err(|e| e.to_string())?;
        let page_size = self.page_size();
        let mut inner = self.inner();
        let mut state = AppState::new(
            source.clone(),
            DiskCache::new(&self.cache_root).map_err(|e| e.to_string())?,
        );
        state.set_page_size(page_size);
        inner.state = state;
        inner.source = source;
        inner.http = http;
        inner.choice = choice;
        drop(inner);
        {
            let mut settings = self.settings.lock().unwrap_or_else(|e| e.into_inner());
            settings.source = choice.stored_id().to_owned();
        }
        self.persist_settings();
        Ok(())
    }

    /// Worker-safe media fetch: clones the source and uses its own small state,
    /// so it never holds the UI lock or mutates the visible list.
    pub fn media_path(
        &self,
        id: PostId,
        variant: MediaVariant,
        is_video: bool,
    ) -> Result<PathBuf, String> {
        self.media_path_with_progress(id, variant, is_video, &mut |_, _| {})
    }

    /// Worker-safe media fetch that reports download progress as
    /// `(downloaded_bytes, total_bytes)`. A disk-cache hit reports the complete
    /// size immediately.
    pub fn media_path_with_progress(
        &self,
        id: PostId,
        variant: MediaVariant,
        is_video: bool,
        progress: &mut dyn FnMut(u64, Option<u64>),
    ) -> Result<PathBuf, String> {
        let source = Arc::clone(&self.inner().source);
        let cache = DiskCache::new(&self.cache_root).map_err(|e| e.to_string())?;
        let worker = AppState::new(source, cache);
        worker
            .media_path_with_progress(id, variant, is_video, progress)
            .map_err(|e| e.to_string())
    }

    pub fn media_location(&self, id: PostId, variant: MediaVariant) -> Option<MediaLocation> {
        let source = Arc::clone(&self.inner().source);
        source.media_location(id, variant)
    }

    /// Queue the current settings for the debounced writer. Cheap and
    /// non-blocking; safe to call on every slider sample.
    pub fn persist_settings(&self) {
        let settings = self
            .settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        self.settings_saver.queue(settings);
    }

    /// Write the last queued settings now and stop the writer. Called from the
    /// app close/quit hooks; also runs from `Drop`.
    pub fn flush_settings(&self) {
        self.settings_saver.flush();
    }

    /// Apply stored credentials for the current HTTP source (silent restore).
    pub fn restore_credentials(&self) {
        let choice = self.choice();
        let Some(kind) = choice.kind() else {
            return;
        };
        let account = {
            let settings = self.settings.lock().unwrap_or_else(|e| e.into_inner());
            settings.account(kind.id()).clone()
        };
        if account.is_empty() {
            return;
        }
        *self.credentials.lock().unwrap_or_else(|e| e.into_inner()) = SourceCredentials {
            user: account.user,
            key: account.key,
            logged_in: false,
        };
    }

    /// Blocking sign-in against the current HTTP source. Call from a worker.
    pub fn authenticate(&self) -> Result<(), String> {
        let http = self.inner().http.clone();
        match http {
            Some(http) => http.authenticate().map_err(|e| e.to_string()),
            None => Err("the fixture source has no account".to_owned()),
        }
    }

    /// The current HTTP source handle. Capture this for an auth worker so a
    /// source switch cannot redirect an in-flight login at the new source.
    pub fn authenticator(&self) -> Option<Arc<HttpBooru>> {
        self.inner().http.clone()
    }

    /// Forget the session (does not delete stored credentials).
    pub fn deauthenticate(&self) {
        if let Some(http) = self.inner().http.clone() {
            http.deauthenticate();
        }
    }

    /// Save the account fields for the current source and persist them.
    pub fn set_account(&self, source: SourceChoice, user: String, key: String) {
        let Some(kind) = source.kind() else {
            return;
        };
        {
            let mut settings = self.settings.lock().unwrap_or_else(|e| e.into_inner());
            let account = settings.account_mut(kind.id());
            account.user = user.clone();
            account.key = key.clone();
        }
        *self.credentials.lock().unwrap_or_else(|e| e.into_inner()) = SourceCredentials {
            user,
            key,
            logged_in: false,
        };
        self.persist_settings();
    }

    pub fn clear_account(&self, source: SourceChoice) {
        let Some(kind) = source.kind() else {
            return;
        };
        {
            let mut settings = self.settings.lock().unwrap_or_else(|e| e.into_inner());
            *settings.account_mut(kind.id()) = leafbooru_core::config::StoredAccount::default();
        }
        *self.credentials.lock().unwrap_or_else(|e| e.into_inner()) = SourceCredentials::default();
        self.persist_settings();
    }
}

/// `--fixtures`: this launch runs the synthetic source whatever the stored
/// source says. Pure so the override is testable without the process-wide
/// CLI install; `AppModel::new` feeds it the parsed flag.
fn apply_fixtures_override(settings: &mut StoredSettings, fixtures: bool) {
    if fixtures {
        settings.source = leafbooru_core::config::SOURCE_FIXTURE.to_owned();
    }
}

fn build_source(
    choice: SourceChoice,
    credentials: &Arc<Mutex<SourceCredentials>>,
) -> Result<(Arc<dyn BooruSource>, Option<Arc<HttpBooru>>), leafbooru_core::CoreError> {
    match choice.kind() {
        Some(kind) => {
            let http = Arc::new(HttpBooru::new(kind, Arc::clone(credentials))?);
            Ok((http.clone(), Some(http)))
        }
        None => Ok((
            // 240 posts: the Rune M1 gate scrolls 200 tiles offline. The GPUI shell keeps 48;
            // fixture content by id is deterministic, so ids 1..48 match it exactly.
            Arc::new(FixtureSource::new(240).discover_video_path()),
            None,
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixtures_override_replaces_the_stored_source_for_this_launch() {
        let mut settings = StoredSettings::default();
        settings.source = leafbooru_core::config::SOURCE_SANKAKU.to_owned();
        apply_fixtures_override(&mut settings, false);
        assert_eq!(
            settings.source,
            leafbooru_core::config::SOURCE_SANKAKU,
            "without the flag the stored source stands"
        );
        apply_fixtures_override(&mut settings, true);
        assert_eq!(settings.source, leafbooru_core::config::SOURCE_FIXTURE);
    }

    #[test]
    fn the_fixture_source_serves_a_full_page() {
        let credentials = Arc::new(Mutex::new(SourceCredentials::default()));
        let (source, http) = build_source(SourceChoice::Fixture, &credentials).unwrap();
        assert!(http.is_none());
        let page = source
            .search(&SearchQuery::new("").with_limit(PAGE_SIZE))
            .unwrap();
        assert_eq!(page.posts.len(), PAGE_SIZE as usize);
        assert!(page.has_more);
    }
}
