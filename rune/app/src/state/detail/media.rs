//! Detail media: active-set retention, tier selection and the request path for
//! images and video downloads.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;

use leafbooru_core::models::{MediaVariant, PostId};
use rune::Image;

use crate::detail::media::{
    DETAIL_IMAGE_BYTES, DETAIL_IMAGE_LIMIT, DETAIL_PATH_LIMIT, DetailTier, detail_image,
    detail_tier, retain_detail_images, retain_detail_paths, video_source_for,
};
use crate::model::AppModel;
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
        self.retain_detail_media();
        self.drop_stale_detail_progress();
        self.request_detail_previews();
        // A page change re-arms the chrome auto-hide timer for the new post.
        self.note_video_activity();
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
        let mut candidates = Vec::new();
        if let Some(prev) = self.detail.index.checked_sub(1) {
            candidates.push(prev);
        }
        if self.detail.index + 1 < count {
            candidates.push(self.detail.index + 1);
        }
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
        let near = self.detail_ids(1);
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
        let keep = self.detail_ids(2);
        retain_detail_paths(
            &mut self.detail.paths,
            &mut self.detail.path_order,
            &keep,
            DETAIL_PATH_LIMIT,
        );
    }

    /// Keep progress only for the current post's live request or the current
    /// video; neighbours may be downloading but their progress never paints.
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
            model.retain_detail_progress(|id| Some(id) == current_request || Some(id) == video_id);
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

    fn detail_post_animated(&self, id: PostId) -> bool {
        self.tile_index_of(id)
            .and_then(|index| {
                self.grid
                    .tiles
                    .borrow()
                    .get(index)
                    .map(|tile| tile.animated)
            })
            .unwrap_or(false)
    }

    fn drop_full_image(&mut self) -> bool {
        self.detail.full_ready_seen = false;
        self.detail.full_image.take().is_some()
    }

    /// Static posts request the native pixels once when zoom becomes full-res;
    /// the handle drops when zoom returns to rest or the post changes.
    /// Animated posts already hold native pixels in the image map.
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
        let native = detail_tier(animated, self.detail.zoom.wants_full_res()) == DetailTier::Native;
        if animated || !native {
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
        let image = detail_image(
            &cache,
            &path,
            self.ui.scale.get(),
            animated,
            DetailTier::Native,
        );
        self.detail.full_image = Some((post.id, image));
        self.detail.full_ready_seen = false;
        true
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
                && !self.detail.images.contains_key(&id)
                && let Some(cache) = self.grid.cache.clone()
            {
                let animated = self.detail_post_animated(id);
                let tier = detail_tier(animated, self.detail.zoom.wants_full_res());
                let image = detail_image(&cache, &path, self.ui.scale.get(), animated, tier);
                self.store_detail_image(id, image);
                self.update_zoom_bounds();
            }
            return;
        }
        if self.detail.requests.contains_key(&id) {
            return;
        }
        self.request_detail_media(model, id, false);
    }

    fn request_detail_media(&mut self, model: Arc<AppModel>, id: PostId, is_video: bool) {
        // `Latest` has one answer slot; every new request supersedes the old
        // one, so only the newest id may stay in the map or a revisit could
        // wait forever on an answer that will never arrive.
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
                let progress_model = Arc::clone(&model);
                let result = model
                    .media_path_with_progress(
                        id,
                        MediaVariant::Full,
                        is_video,
                        &mut |done, total| {
                            progress_model.note_detail_progress(id, done, total);
                        },
                    )
                    .map_err(|error| error.to_string());
                DetailAnswer {
                    request,
                    id,
                    video: is_video,
                    result,
                }
            });
    }
}
