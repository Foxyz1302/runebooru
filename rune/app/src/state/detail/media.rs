//! Detail media: active-set retention, tier selection and the request path for
//! images and video downloads.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;

use leafbooru_core::models::{MediaVariant, Post, PostId};
use rune::Image;

use crate::detail::media::{
    DETAIL_IMAGE_BYTES, DETAIL_IMAGE_LIMIT, DETAIL_PATH_LIMIT, DetailTier, detail_image,
    detail_tier, retain_detail_images, retain_detail_paths, video_source_for,
};
use crate::model::{AppModel, DetailDownload};
use crate::util::env::detail_log;

use super::Shell;
use super::video::VideoState;
use crate::state::tasks::DetailAnswer;

fn touch_order(order: &mut VecDeque<PostId>, id: PostId) {
    if let Some(position) = order.iter().position(|queued| *queued == id) {
        order.remove(position);
    }
    order.push_back(id);
}

impl Shell {
    /// Drop every detail path and decoded frame after the disk cache is
    /// cleared; the old paths point at deleted files. On the detail page the
    /// current post is requested again immediately, so an open video reopens
    /// its session instead of keeping a dead one. Downloaded video paths are
    /// gone too, so the reopened video falls back to the stream.
    pub(crate) fn clear_detail_media(&mut self) {
        // The cache (and every registry entry) is gone: a pending
        // download-then-copy would dispatch a deleted path, so drop it.
        self.pending_copy = None;
        self.detail.images.clear();
        self.detail.image_order.clear();
        self.detail.full_image = None;
        self.detail.full_ready_seen = false;
        self.detail.paths.clear();
        self.detail.path_order.clear();
        self.detail.video_paths.clear();
        self.detail.requests.clear();
        self.reset_video();
        self.detail.image_ready_seen = false;
        if let Some(model) = self.model() {
            model.retain_detail_progress(|_| false);
            model.clear_detail_downloads();
        }
        if self.page == crate::state::Page::Detail {
            self.ensure_detail_media();
        }
    }

    /// Reset per-post media after the index moved: close the old video, drop
    /// the native full-res handle, keep only the active pager set and clear
    /// progress for media nobody is waiting on.
    pub(super) fn on_detail_index_changed(&mut self) {
        self.reset_video();
        self.detail.image_ready_seen = false;
        self.detail.full_ready_seen = false;
        self.detail.full_image = None;
        let near = self.detail_ids(1);
        // A latest-wins request for the previous post supersedes any unanswered
        // one; drop those ids so returning to a post can request it again.
        // A page change keeps the current zoom: `sync_detail` re-clamps the
        // translation against the new post's bounds instead of snapping to 1.0.
        self.detail.requests.retain(|id, _| near.contains(id));
        self.detail.sheet = false;
        self.detail.tag_menu = None;
        self.retain_detail_media();
        self.drop_stale_detail_progress();
        self.request_detail_previews();
        self.request_neighbor_preload();
    }

    /// Keep the pager neighbours' grid previews warm so a drag shows them
    /// immediately instead of a placeholder.
    fn request_detail_previews(&self) {
        let (Some(model), Some(thumbs)) = (self.model(), &self.grid.thumbs) else {
            if crate::util::env::detail_log() {
                eprintln!("detail previews: missing model or thumbs");
            }
            return;
        };

        let generation = model.search_gen();
        let epoch = self.grid.cache_epoch.get();
        let count = model.post_count();
        let radius = self.preload_neighbors().max(1);
        let low = self.detail.index.saturating_sub(radius);
        let high = (self.detail.index + radius).min(count.saturating_sub(1));
        let candidates: Vec<usize> = (low..=high)
            .filter(|&index| index != self.detail.index)
            .collect();
        for index in candidates {
            let Some(post) = model.post_at(index) else {
                continue;
            };
            let Some(position) = self.tile_index_of(post.id) else {
                continue;
            };
            let (has_thumb, is_video) = {
                let tiles = self.grid.tiles.borrow();
                let Some(tile) = tiles.get(position) else {
                    continue;
                };
                (tile.thumb_path.is_some(), tile.video)
            };
            if has_thumb || self.grid.failed.borrow().contains(&post.id) {
                continue;
            }
            if self.grid.pending.borrow_mut().insert(post.id) {
                if crate::util::env::detail_log() {
                    eprintln!("detail preview request {}", post.id);
                }
                model.note_thumb_requested(generation, post.id);
                thumbs.request(epoch, generation, post.id, is_video);
            }
        }
    }

    /// Ids of the posts at `index - radius ..= index + radius`, clamped to the
    /// loaded range.
    fn detail_ids(&self, radius: usize) -> Vec<PostId> {
        let Some(model) = self.model() else {
            return Vec::new();
        };
        let count = model.post_count();
        if count == 0 {
            return Vec::new();
        }
        let low = self.detail.index.saturating_sub(radius);
        let high = (self.detail.index + radius).min(count - 1);
        (low..=high)
            .filter_map(|index| model.post_at(index).map(|post| post.id))
            .collect()
    }

    pub(crate) fn current_detail_id(&self) -> Option<PostId> {
        self.model()
            .and_then(|model| model.post_at(self.detail.index))
            .map(|post| post.id)
    }

    /// Enforce the decoded-image cap and the path cap around the current post.
    fn retain_detail_media(&mut self) {
        let Some(current) = self.current_detail_id() else {
            return;
        };
        let near = self.detail_ids(self.preload_neighbors().max(1));
        retain_detail_images(
            &mut self.detail.images,
            &mut self.detail.image_order,
            &near,
            current,
            DETAIL_IMAGE_LIMIT,
            DETAIL_IMAGE_BYTES,
        );
        self.retain_detail_paths();
    }

    fn retain_detail_paths(&mut self) {
        let keep = self.detail_ids(self.preload_neighbors().max(2));
        retain_detail_paths(
            &mut self.detail.paths,
            &mut self.detail.path_order,
            &keep,
            DETAIL_PATH_LIMIT,
        );
    }

    /// Keep progress for the current post's live request, the current video
    /// and every download still running in the background; neighbours may be
    /// downloading but their progress never paints (the loading slot reads
    /// only its own post's entry). Dropping a running download's progress
    /// here is what made returning to it flash a restarted bar.
    pub(crate) fn drop_stale_detail_progress(&mut self) {
        let video_id = self.detail.video.as_ref().map(|(id, _)| *id).or_else(|| {
            match self.detail.video_state {
                VideoState::Opening { id, .. } => Some(id),
                _ => None,
            }
        });
        let current_request = self
            .current_detail_id()
            .filter(|id| self.detail.requests.contains_key(id));
        if let Some(model) = self.model().cloned() {
            let running = model.detail_download_running_ids();
            model.retain_detail_progress(|id| {
                Some(id) == current_request || Some(id) == video_id || running.contains(&id)
            });
        }
    }

    pub(crate) fn store_detail_image(&mut self, id: PostId, image: Image) {
        self.detail.images.insert(id, image);
        touch_order(&mut self.detail.image_order, id);
        self.retain_detail_media();
    }

    pub(crate) fn store_detail_path(&mut self, id: PostId, path: Result<PathBuf, String>) {
        self.detail.paths.insert(id, path);
        touch_order(&mut self.detail.path_order, id);
        self.retain_detail_paths();
    }

    pub(crate) fn store_video_path(&mut self, id: PostId, path: PathBuf) {
        self.detail.video_paths.insert(id, path);
        self.detail.paths.remove(&id);
        self.detail.path_order.retain(|queued| *queued != id);
        self.detail.images.remove(&id);
        self.detail.image_order.retain(|queued| *queued != id);
        self.detail.full_image = None;
        self.detail.full_ready_seen = false;
    }

    pub(crate) fn detail_post_animated(&self, id: PostId) -> bool {
        if let Some(animated) = self.tile_index_of(id)
            .and_then(|index| {
                self.grid
                    .tiles
                    .borrow()
                    .get(index)
                    .map(|tile| tile.animated)
            })
            .filter(|animated| *animated)
        {
            return animated;
        }
        // Extension evidence from the post itself (the tile is built from
        // the same post, so this only adds the model-side fallback when no
        // tile resolves).
        if let Some(index) = self.tile_index_of(id)
            && let Some(post) = self.model().and_then(|model| model.post_at(index))
            && post.is_animated_image()
        {
            return true;
        }
        // Bytes are the only APNG evidence: an APNG post reports `png`, so
        // it classifies still until the downloaded file is sniffed. Sniff
        // only before a decode exists — the tier is chosen at decode time,
        // and re-reading the prefix on every poll would be pure waste. A
        // stored animated decode also settles it truthfully.
        if let Some(image) = self.detail.images.get(&id) {
            return image.is_animated();
        }
        match self.detail.paths.get(&id) {
            Some(Ok(path)) => leafbooru_core::models::sniff_animated_image_file(path).is_some(),
            _ => false,
        }
    }

    fn drop_full_image(&mut self) -> bool {
        self.detail.full_ready_seen = false;
        self.detail.full_image.take().is_some()
    }

    /// The post's reported file dimensions, when it has any. Tier
    /// selection and the zoom ceiling both derive from these (they are
    /// the file's dims in both parsers — see `core::net_source`).
    pub(crate) fn detail_post_dims(post: &Post) -> Option<(u32, u32)> {
        (post.width > 0 && post.height > 0).then_some((post.width, post.height))
    }

    /// Static posts request the full-res pixels once when zoom becomes
    /// full-res; the handle drops when zoom returns to rest or the post
    /// changes. Animated posts already hold native pixels in the image
    /// map. Oversized stills take the Large tier (scaled to Rune's
    /// 8192 px output cap) in this slot instead of a Native decode that
    /// can only fail.
    pub(crate) fn sync_detail_tier(&mut self) -> bool {
        let Some(post) = self
            .model()
            .and_then(|model| model.post_at(self.detail.index))
        else {
            return self.drop_full_image();
        };
        if post.is_video() {
            return self.drop_full_image();
        }
        let animated = self.detail_post_animated(post.id);
        let tier = detail_tier(
            animated,
            self.detail.zoom.wants_full_res(),
            Self::detail_post_dims(&post),
        );
        if animated || tier == DetailTier::Display {
            return self.drop_full_image();
        }
        if self
            .detail
            .full_image
            .as_ref()
            .is_some_and(|(id, _)| *id == post.id)
        {
            return false;
        }
        let Some(Ok(path)) = self.detail.paths.get(&post.id).cloned() else {
            return false;
        };
        let Some(cache) = self.grid.cache.clone() else {
            return false;
        };
        let image = detail_image(&cache, &path, self.ui.scale.get(), animated, tier);
        self.detail.full_image = Some((post.id, image));
        self.detail.full_ready_seen = false;
        true
    }

    /// Whether this non-video post must wait for a tap before its full
    /// download starts: over the size gate, not approved this session,
    /// not already cached, and no download entry yet (a running or
    /// finished entry — preload, an earlier approval — proceeds).
    pub(crate) fn large_image_gated(&self, post: &Post) -> bool {
        if post.is_video() {
            return false;
        }
        let threshold = self.large_image_gate_bytes();
        if threshold == 0 {
            return false;
        }
        if !post.file_size.is_some_and(|size| size > threshold) {
            return false;
        }
        if self.detail.large_approved.contains(&post.id) {
            return false;
        }
        if matches!(self.detail.paths.get(&post.id), Some(Ok(_))) {
            return false;
        }
        if let Some(model) = self.model()
            && model.detail_download(post.id).is_some()
        {
            return false;
        }
        true
    }

    pub(crate) fn large_image_gated_current(&self) -> bool {
        self.model()
            .and_then(|model| model.post_at(self.detail.index))
            .is_some_and(|post| self.large_image_gated(&post))
    }

    pub(crate) fn approve_large_image(&mut self, id: PostId) {
        self.detail.large_approved.insert(id);
    }

    /// Explicit retry from the failed-media affordance: drop the failed
    /// path/decode and the registry entry so `ensure_detail_media` starts a
    /// fresh download (the registry itself replays a finished `Ok` entry,
    /// which is exactly what a decode retry must not reuse), then request
    /// again. Tapping retry on a gated-size post also approves it.
    pub(crate) fn retry_detail_media(&mut self) {
        let Some(post) = self
            .model()
            .and_then(|model| model.post_at(self.detail.index))
        else {
            return;
        };
        let id = post.id;
        if post.is_video() {
            self.retry_video();
            return;
        }
        self.detail.large_approved.insert(id);
        self.detail.paths.remove(&id);
        self.detail.path_order.retain(|queued| *queued != id);
        self.detail.images.remove(&id);
        self.detail.image_order.retain(|queued| *queued != id);
        if matches!(&self.detail.full_image, Some((full_id, _)) if *full_id == id) {
            self.detail.full_image = None;
            self.detail.full_ready_seen = false;
        }
        self.detail.image_ready_seen = false;
        self.detail.requests.remove(&id);
        if let Some(model) = self.model().cloned() {
            model.forget_detail_download(id);
            model.retain_detail_progress(|keep| keep != id);
        }
        self.ensure_detail_media();
    }

    /// Start (or join) the registry download for `id` on its own worker
    /// thread, without a `Latest` waiter. The worker always runs to
    /// completion into the registry entry; a later visit submits a cheap
    /// waiter that replays the finished path.
    pub(crate) fn start_detail_download(
        model: &Arc<AppModel>,
        id: PostId,
        is_video: bool,
    ) -> Arc<DetailDownload> {
        let (download, started) = model.begin_detail_download(id, model.search_gen());
        if started {
            let worker_model = Arc::clone(model);
            let worker_download = Arc::clone(&download);
            let spawned = std::thread::Builder::new()
                .name("leafbooru-detail-download".to_owned())
                .spawn(move || {
                    let _permit = worker_model.acquire_detail_download_slot();
                    let progress_model = Arc::clone(&worker_model);
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        worker_model.media_path_with_progress(
                            id,
                            MediaVariant::Full,
                            is_video,
                            &mut |done, total| {
                                progress_model.note_detail_progress(id, done, total);
                            },
                        )
                    }))
                    .unwrap_or_else(|_| Err("detail download worker panicked".to_owned()));
                    worker_download.finish(result);
                });
            if spawned.is_err() {
                download.finish(Err("detail download worker spawn failed".to_owned()));
            }
        }
        download
    }

    /// Warm full-media downloads for neighbours within the configured
    /// radius, so swiping lands on ready media. No `Latest` waiter is
    /// submitted (the single slot belongs to the current post); becoming
    /// current joins the registry entry instead. Gated large images are
    /// skipped — preloading them would defeat the gate.
    fn request_neighbor_preload(&mut self) {
        let radius = self.preload_neighbors();
        if radius == 0 {
            return;
        }
        let Some(model) = self.model().cloned() else {
            return;
        };
        let count = model.post_count();
        if count == 0 {
            return;
        }
        let current = self.detail.index.min(count - 1);
        let low = current.saturating_sub(radius);
        let high = (current + radius).min(count - 1);
        for index in low..=high {
            if index == current {
                continue;
            }
            let Some(post) = model.post_at(index) else {
                continue;
            };
            let id = post.id;
            if matches!(self.detail.paths.get(&id), Some(Ok(_)) | Some(Err(_))) {
                continue;
            }
            if post.is_video() && self.detail.video_paths.contains_key(&id) {
                continue;
            }
            if model.detail_download(id).is_some() {
                continue;
            }
            if self.large_image_gated(&post) {
                continue;
            }
            if detail_log() {
                eprintln!("detail preload post {id}");
            }
            Self::start_detail_download(&model, id, post.is_video());
        }
    }

    pub(crate) fn ensure_detail_media(&mut self) {
        let Some(model) = self.model().cloned() else {
            return;
        };
        let Some(post) = model.post_at(self.detail.index) else {
            return;
        };
        let id = post.id;
        // Video never touches the image path: a downloaded file opens from
        // `video_paths`, otherwise the source stream (or a download request).
        if post.is_video() {
            #[cfg(target_os = "android")]
            if self.detail.width < 2.0 || self.detail.height < 2.0 {
                return;
            }
            if self.video_is_current(id) {
                return;
            }
            if self.detail.requests.contains_key(&id) {
                return;
            }
            let location = model.media_location(id, MediaVariant::Full);
            if let Some(source) = video_source_for(&post, &self.detail.video_paths, location) {
                self.open_video(id, source);
                return;
            }
            self.request_detail_media(model, id, true);
            return;
        }
        if let Some(Ok(path)) = self.detail.paths.get(&id).cloned() {
            if !path.as_os_str().is_empty()
                && let Some(cache) = self.grid.cache.clone()
            {
                let animated = self.detail_post_animated(id);
                let tier = detail_tier(
                    animated,
                    self.detail.zoom.wants_full_res(),
                    Self::detail_post_dims(&post),
                );
                // A full-res decode that settled with an error (source
                // over Rune's native output caps — the deterministic
                // "Image size exceeds limit" loop) falls back to a
                // scaled first frame instead of a permanently blank
                // quad; the Display tier already is that decode, so it
                // never swaps. Known-oversized sources never reach this
                // (the tier is Large); it is the safety net for unknown
                // dims. The swap is deduped by handle id: when the
                // stored image already *is* the fallback decode, asking
                // again would swap in the same settled error every poll.
                let native_failed = tier != DetailTier::Display
                    && self
                        .detail
                        .images
                        .get(&id)
                        .is_some_and(|image| image.error().is_some());
                if !self.detail.images.contains_key(&id) || native_failed {
                    let image = if native_failed {
                        crate::detail::media::detail_scaled_fallback(
                            &cache,
                            &path,
                            self.ui.scale.get(),
                        )
                    } else {
                        detail_image(&cache, &path, self.ui.scale.get(), animated, tier)
                    };
                    let already = self
                        .detail
                        .images
                        .get(&id)
                        .is_some_and(|current| current.id() == image.id());
                    if !already {
                        self.store_detail_image(id, image);
                        self.update_zoom_bounds();
                    }
                }
            }
            return;
        }
        if self.large_image_gated(&post) {
            return;
        }
        if self.detail.requests.contains_key(&id) {
            return;
        }
        self.request_detail_media(model, id, false);
    }

    fn request_detail_media(&mut self, model: Arc<AppModel>, id: PostId, is_video: bool) {
        // The download itself lives in the model, keyed by post id, and runs
        // on its own worker thread: swiping to another post supersedes the
        // `Latest` waiter below but cannot orphan or duplicate the download,
        // and swiping back re-attaches to the same entry (or replays its
        // finished path) instead of starting a second download from byte 0.
        let download = Self::start_detail_download(&model, id, is_video);
        // `Latest` has one answer slot; every new waiter supersedes the old
        // one, so only the newest id may stay in the map or a revisit could
        // wait forever on an answer that will never arrive. Superseding a
        // waiter costs nothing: the download keeps running in the model and
        // the next visit submits a fresh waiter for the same entry.
        self.detail.requests.clear();
        self.detail.requests.insert(id, self.detail.next_request);
        let request = self.detail.next_request;
        self.detail.next_request = self.detail.next_request.wrapping_add(1);
        if detail_log() {
            eprintln!("detail request {request} for post {id}");
        }
        self.tasks
            .detail_latest
            .request((request, id), move |(request, id)| {
                let result = download.wait();
                DetailAnswer {
                    request,
                    id,
                    video: is_video,
                    result,
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use leafbooru_core::models::PostId;

    use crate::grid::thumbs::ThumbPool;
    use crate::model::DownloadProgress;
    use crate::tests::TestEnv;

    use super::*;

    fn image_posts(shell: &Shell) -> [(usize, PostId); 2] {
        let model = shell.model().expect("fixture model");
        let tiles = shell.grid.tiles.borrow();
        let mut found = Vec::new();
        for (index, tile) in tiles.iter().enumerate() {
            if !tile.video {
                let post = model.post_at(index).expect("post");
                found.push((index, post.id));
            }
            if found.len() == 2 {
                break;
            }
        }
        [found[0], found[1]]
    }

    /// Swiping away mid-download and back must re-attach to the same download:
    /// one worker ever started for the post, the same registry entry, and its
    /// progress retained instead of restarting at zero.
    #[test]
    fn swipe_away_and_back_keeps_one_download() {
        let env = TestEnv::new("detail-download-dedupe");
        let mut shell = env.shell_with_posts(20);
        let [(index_a, id_a), (index_b, id_b)] = image_posts(&shell);
        let model = shell.model().expect("fixture model").clone();

        // A running entry with no worker behind it: deterministic still-loading
        // state (finish() at the end releases the blocked waiter).
        let (entry_a, started) = model.begin_detail_download(id_a, model.search_gen());
        assert!(started, "first visit starts the download");

        shell.open_detail(index_a);
        assert!(
            Arc::ptr_eq(&entry_a, &model.detail_download(id_a).expect("entry A")),
            "opening the post joins the running download"
        );
        assert_eq!(model.detail_download_starts(id_a), 1);
        model.note_detail_progress(id_a, 4096, Some(16 * 1024));

        shell.jump_detail(index_b);
        assert_eq!(
            model.detail_progress(id_a),
            Some(DownloadProgress {
                done: 4096,
                total: Some(16 * 1024)
            }),
            "progress survives swiping away while the download runs"
        );

        shell.jump_detail(index_a);
        assert_eq!(
            model.detail_download_starts(id_a),
            1,
            "returning must not start a second download"
        );
        assert!(
            Arc::ptr_eq(&entry_a, &model.detail_download(id_a).expect("entry A")),
            "returning re-attaches to the same download entry"
        );
        assert_eq!(
            shell.detail.requests.len(),
            1,
            "exactly one live waiter exists (for the current post)"
        );
        assert!(
            shell.detail.requests.contains_key(&id_a),
            "the live waiter is for post A again"
        );
        assert_eq!(model.detail_progress(id_a).map(|progress| progress.done), Some(4096));
        assert_eq!(
            model.detail_download_starts(id_b),
            1,
            "the post visited in between downloaded exactly once too"
        );

        entry_a.finish(Err("test done".to_owned()));
    }

    /// The neighbour preview is a thumbnail request only; previewing a post
    /// whose full media is downloading (or already downloaded) never spawns a
    /// second full download, and the current post spawns exactly one.
    #[test]
    fn neighbour_preview_never_spawns_a_second_full_download() {
        let env = TestEnv::new("detail-download-preview");
        let mut shell = env.shell_with_posts(20);
        let [(index_a, id_a), (index_b, id_b)] = image_posts(&shell);
        let model = shell.model().expect("fixture model").clone();
        shell.grid.thumbs = Some(ThumbPool::new(Arc::clone(&model)));
        shell
            .grid
            .thumbs
            .as_ref()
            .expect("thumbs")
            .set_waker(Arc::new(|| {}));

        shell.open_detail(index_a);
        shell.jump_detail(index_b);
        shell.jump_detail(index_a);

        assert_eq!(
            model.detail_download_starts(id_a),
            1,
            "previewing A while away and returning spawn no second Full download"
        );
        assert_eq!(
            model.detail_download_starts(id_b),
            1,
            "the current post spawns exactly one Full download"
        );
    }

    /// A finished download replays its path to a later waiter without any new
    /// download (the cache-hit path stays instant).
    #[test]
    fn finished_download_reattaches_without_new_download() {
        let env = TestEnv::new("detail-download-finished");
        let mut shell = env.shell_with_posts(20);
        let [(index_a, id_a), _] = image_posts(&shell);
        let model = shell.model().expect("fixture model").clone();

        let path = PathBuf::from("/cache/finished.jpg");
        let (entry, started) = model.begin_detail_download(id_a, model.search_gen());
        assert!(started);
        entry.finish(Ok(path.clone()));

        shell.open_detail(index_a);
        assert_eq!(
            model.detail_download_starts(id_a),
            1,
            "a finished download is reused, not restarted"
        );
        assert!(shell.detail.requests.contains_key(&id_a));

        let deadline = Instant::now() + Duration::from_secs(5);
        let answer = loop {
            if let Some(answer) = shell.tasks.detail_latest.take() {
                break answer;
            }
            assert!(Instant::now() < deadline, "the waiter answer lands");
            std::thread::sleep(Duration::from_millis(1));
        };
        assert_eq!(answer.id, id_a);
        assert_eq!(answer.result, Ok(path));
        assert_eq!(model.detail_download_starts(id_a), 1);
    }

    #[test]
    fn neighbor_preload_starts_downloads_within_radius() {
        let env = TestEnv::new("detail-preload");
        let mut shell = env.shell_with_posts(20);
        let model = shell.model().expect("fixture model").clone();
        model
            .settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .preload_neighbors = 2;

        shell.open_detail(5);

        for index in [3usize, 4, 6, 7] {
            let post = model.post_at(index).expect("post");
            assert!(
                model.detail_download_starts(post.id) >= 1,
                "index {index} is within the preload radius"
            );
        }
        for index in [2usize, 8] {
            let post = model.post_at(index).expect("post");
            assert_eq!(
                model.detail_download_starts(post.id),
                0,
                "index {index} is outside the preload radius"
            );
        }
        let current = model.post_at(5).expect("post");
        assert_eq!(
            shell.detail.requests.len(),
            1,
            "preload submits no Latest waiters"
        );
        assert!(
            shell.detail.requests.contains_key(&current.id),
            "the only waiter is the current post's"
        );
    }

    #[test]
    fn large_image_gate_blocks_until_approved_cached_or_running() {
        let env = TestEnv::new("detail-large-gate");
        let mut shell = env.shell_with_posts(20);
        let model = shell.model().expect("fixture model").clone();
        let mut large = model.post_at(0).expect("post");
        large.file_size = Some(30 * 1024 * 1024);
        assert!(shell.large_image_gated(&large), "30 MB over the 20 MB default gate");

        shell.approve_large_image(large.id);
        assert!(!shell.large_image_gated(&large), "approval lifts the gate");
        shell.detail.large_approved.clear();

        shell
            .detail
            .paths
            .insert(large.id, Ok(PathBuf::from("/cache/big.jpg")));
        assert!(!shell.large_image_gated(&large), "a cached path bypasses the gate");
        shell.detail.paths.clear();

        let (entry, started) = model.begin_detail_download(large.id, model.search_gen());
        assert!(started);
        assert!(!shell.large_image_gated(&large), "a running download bypasses the gate");
        entry.finish(Err("test done".to_owned()));

        let mut large2 = model.post_at(1).expect("post");
        large2.file_size = Some(30 * 1024 * 1024);
        model
            .settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .large_image_mb = 0;
        assert!(!shell.large_image_gated(&large2), "0 MB disables the gate");

        model
            .settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .large_image_mb = 20;
        let video = (0..20)
            .find_map(|index| model.post_at(index).filter(|post| post.is_video()))
            .expect("fixture video");
        let mut big_video = video;
        big_video.file_size = Some(500 * 1024 * 1024);
        assert!(!shell.large_image_gated(&big_video), "videos are never gated");
    }

    #[test]
    fn retry_after_download_failure_starts_a_fresh_registry_download() {
        let env = TestEnv::new("detail-retry-download");
        let mut shell = env.shell_with_posts(20);
        let [(index_a, id_a), _] = image_posts(&shell);
        let model = shell.model().expect("fixture model").clone();

        // A pre-begun entry pins the attempt without spawning its worker.
        let (entry, started) = model.begin_detail_download(id_a, model.search_gen());
        assert!(started);
        shell.open_detail(index_a);
        assert_eq!(model.detail_download_starts(id_a), 1, "open joins the entry");

        // The poll answer for a failed download, as `app::poll` applies it.
        entry.finish(Err("network down".to_owned()));
        shell.detail.requests.remove(&id_a);
        shell.store_detail_path(id_a, Err("network down".to_owned()));
        assert!(matches!(shell.detail.paths.get(&id_a), Some(Err(_))));

        shell.retry_detail_media();
        assert!(
            !matches!(shell.detail.paths.get(&id_a), Some(Err(_))),
            "retry drops the failed path so the loading slot can show"
        );
        assert!(
            shell.detail.requests.contains_key(&id_a),
            "retry submits a fresh waiter"
        );
        assert_eq!(
            model.detail_download_starts(id_a),
            2,
            "retry forgets the failed registry entry and starts over"
        );
        assert!(
            !Arc::ptr_eq(&entry, &model.detail_download(id_a).expect("new entry")),
            "the retry entry is a new registry entry, not the failed one"
        );
    }

    /// 16x12, 3-frame APNG generated with PIL (100 ms frames). Its post
    /// reports a plain `png` extension, so only the byte sniff can route it
    /// to the motion-capable Native tier.
    const ANIMATED_APNG_HEX: &str = "89504e470d0a1a0a0000000d49484452000000100000000c08060000006be73d81000000086163544c0000000300000000ceedbac00000001a6663544c00000000000000100000000c00000000000000000001000a000062d1f98e0000002249444154789c63fccfc0f09f8102c04489e651032080898142c0346a0003c561000034e3021654ade42b0000001a6663544c00000001000000100000000c00000000000000000001000a0000f9a2135a000000266664415400000002789c6364f8cff09f8102c04489e651032080898142c0346a0003c561000033e40216ed146b5a0000001a6663544c00000003000000100000000c00000000000000000001000a00001434c0b3000000266664415400000004789c636460f8ff9f8102c04489e651032080898142c0346a0003c561000032e502164a4c51a20000000049454e44ae426082";

    #[test]
    fn apng_post_sniffs_animated_and_decodes_on_the_native_tier() {
        let env = TestEnv::new("detail-apng-sniff");
        let mut shell = env.shell_with_posts(20);
        let [(index, id), _] = image_posts(&shell);
        shell.open_detail(index);
        assert!(
            !shell.detail_post_animated(id),
            "fixture png post: no animation evidence before the download lands"
        );

        let bytes: Vec<u8> = (0..ANIMATED_APNG_HEX.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&ANIMATED_APNG_HEX[i..i + 2], 16).expect("hex"))
            .collect();
        let path =
            std::env::temp_dir().join(format!("leafbooru-detail-apng-{}.png", std::process::id()));
        std::fs::write(&path, &bytes).expect("apng fixture writes");
        let cleanup = path.clone();
        shell.store_detail_path(id, Ok(path));

        assert!(
            shell.detail_post_animated(id),
            "the downloaded APNG bytes sniff animated despite the png extension"
        );
        shell.ensure_detail_media();
        let image = shell
            .detail
            .images
            .get(&id)
            .expect("the APNG decoded for detail")
            .clone();
        image.wait().expect("apng decodes");
        assert!(image.is_animated(), "the Native tier keeps APNG motion");
        let _ = std::fs::remove_file(&cleanup);
    }

    #[test]
    fn retry_after_decode_failure_does_not_reuse_the_finished_download() {
        let env = TestEnv::new("detail-retry-decode");
        let mut shell = env.shell_with_posts(20);
        let [(index_a, id_a), _] = image_posts(&shell);
        let model = shell.model().expect("fixture model").clone();

        let (entry, started) = model.begin_detail_download(id_a, model.search_gen());
        assert!(started);
        entry.finish(Ok(PathBuf::from("/cache/broken.png")));
        shell.open_detail(index_a);
        shell.store_detail_path(id_a, Ok(PathBuf::from("/cache/broken.png")));
        let cache = shell.grid.cache.clone().expect("image cache");
        let broken = cache.load(b"definitely not an image".to_vec());
        assert!(broken.wait().is_err());
        shell.store_detail_image(id_a, broken);
        assert!(
            shell
                .detail
                .images
                .get(&id_a)
                .is_some_and(|image| image.error().is_some()),
            "the stored decode settled with an error"
        );

        shell.retry_detail_media();
        assert!(
            !shell.detail.images.contains_key(&id_a),
            "retry drops the failed decode handle"
        );
        assert!(
            !shell.detail.paths.contains_key(&id_a),
            "retry drops the downloaded path too"
        );
        assert_eq!(
            model.detail_download_starts(id_a),
            2,
            "the finished Ok entry is forgotten, not replayed"
        );
        assert!(shell.detail.requests.contains_key(&id_a));
    }
}
