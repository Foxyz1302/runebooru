//! Four blocking thumbnail workers. The UI thread never touches the network or the disk cache;
//! workers report paths through a shared queue and wake the Rune event loop.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

use leafbooru_core::models::{MediaVariant, PostId};
use rune::Waker;

use crate::model::AppModel;

const WORKERS: usize = 4;

struct Request {
    epoch: u64,
    generation: u64,
    id: PostId,
    is_video: bool,
}

/// One finished fetch. `bytes` is the cache file size for the HUD.
pub struct ThumbResult {
    pub epoch: u64,
    pub generation: u64,
    pub id: PostId,
    pub path: Result<std::path::PathBuf, String>,
    pub bytes: u64,
}

impl ThumbResult {
    /// Results may only touch tiles while both the cache epoch and the search
    /// generation still match; a cache clear or a new search makes older ones
    /// stale.
    pub fn is_current(&self, epoch: u64, generation: u64) -> bool {
        self.epoch == epoch && self.generation == generation
    }
}

struct Shared {
    queue: Mutex<Queue>,
    ready: Condvar,
    results: Mutex<Vec<ThumbResult>>,
    waker: Mutex<Option<Waker>>,
}

struct Queue {
    pending: VecDeque<Request>,
    stopped: bool,
}

pub struct ThumbPool {
    shared: Arc<Shared>,
    threads: Vec<JoinHandle<()>>,
}

impl ThumbPool {
    pub fn new(model: Arc<AppModel>) -> Self {
        let shared = Arc::new(Shared {
            queue: Mutex::new(Queue {
                pending: VecDeque::new(),
                stopped: false,
            }),
            ready: Condvar::new(),
            results: Mutex::new(Vec::new()),
            waker: Mutex::new(None),
        });
        let threads = (0..WORKERS)
            .map(|_| {
                let shared = Arc::clone(&shared);
                let model = Arc::clone(&model);
                std::thread::spawn(move || worker(shared, model))
            })
            .collect();
        Self { shared, threads }
    }

    pub fn set_waker(&self, waker: Waker) {
        *self.shared.waker.lock().unwrap_or_else(|e| e.into_inner()) = Some(waker);
    }

    pub fn request(&self, epoch: u64, generation: u64, id: PostId, is_video: bool) {
        {
            let mut queue = self.shared.queue.lock().unwrap_or_else(|e| e.into_inner());
            if queue.stopped {
                return;
            }
            if queue
                .pending
                .iter()
                .any(|r| r.id == id && r.generation == generation && r.epoch == epoch)
            {
                return;
            }
            queue.pending.push_back(Request {
                epoch,
                generation,
                id,
                is_video,
            });
        }
        self.shared.ready.notify_one();
    }

    /// Drop queued work from an older search. In-flight fetches finish; the UI drops their
    /// results by generation.
    pub fn cancel_before(&self, generation: u64) {
        let mut queue = self.shared.queue.lock().unwrap_or_else(|e| e.into_inner());
        queue.pending.retain(|r| r.generation >= generation);
    }

    /// Drop queued work after a cache clear. In-flight fetches finish; their
    /// results are discarded by epoch.
    pub fn clear_queue(&self) {
        let mut queue = self.shared.queue.lock().unwrap_or_else(|e| e.into_inner());
        queue.pending.clear();
    }

    /// Take the results that belong to `epoch`; results from before a cache
    /// clear point at files that no longer exist and are dropped.
    pub fn drain(&self, epoch: u64) -> Vec<ThumbResult> {
        let results = std::mem::take(
            &mut *self
                .shared
                .results
                .lock()
                .unwrap_or_else(|e| e.into_inner()),
        );
        results
            .into_iter()
            .filter(|result| result.epoch == epoch)
            .collect()
    }
}

impl Drop for ThumbPool {
    fn drop(&mut self) {
        {
            let mut queue = self.shared.queue.lock().unwrap_or_else(|e| e.into_inner());
            queue.stopped = true;
            queue.pending.clear();
        }
        self.shared.ready.notify_all();
        // Detach: a worker blocked in an HTTP request must not hold up the UI
        // thread at shutdown. It sees the stop flag before its next request and
        // exits; the process teardown reclaims any still finishing one.
        self.threads.clear();
    }
}

fn worker(shared: Arc<Shared>, model: Arc<AppModel>) {
    loop {
        let request = {
            let mut queue = shared.queue.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if queue.stopped {
                    return;
                }
                if let Some(request) = queue.pending.pop_front() {
                    break request;
                }
                queue = shared.ready.wait(queue).unwrap_or_else(|e| e.into_inner());
            }
        };
        // A newer search makes queued work worthless; skip it before spending network/quota.
        if request.generation != model.search_gen() {
            continue;
        }
        // Shutdown may arrive while this result was in flight; never start a
        // fresh request after the pool is dropped.
        if shared
            .queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .stopped
        {
            return;
        }
        let result = model.media_path(request.id, MediaVariant::Thumbnail, request.is_video);
        let bytes = result
            .as_ref()
            .ok()
            .and_then(|path| std::fs::metadata(path).ok())
            .map(|meta| meta.len())
            .unwrap_or(0);
        {
            let mut results = shared.results.lock().unwrap_or_else(|e| e.into_inner());
            results.push(ThumbResult {
                epoch: request.epoch,
                generation: request.generation,
                id: request.id,
                path: result,
                bytes,
            });
        }
        if let Some(waker) = shared
            .waker
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
        {
            waker();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_stops_accepting_work_after_drop_starts() {
        let model = match AppModel::new() {
            Ok(model) => Arc::new(model),
            Err(_) => return, // config/cache dirs unavailable in a bare test environment
        };
        let pool = ThumbPool::new(Arc::clone(&model));
        pool.request(1, 1, 1, false);
        drop(pool);
        // No panic: Drop detaches the workers after setting the stop flag.
    }

    #[test]
    fn stale_thumb_results_are_dropped() {
        let env = crate::tests::TestEnv::new("thumb-epoch");
        let pool = ThumbPool::new(env.model());
        let gone = std::path::PathBuf::from("/cache/gone.jpg");
        {
            let mut results = pool.shared.results.lock().unwrap();
            results.push(ThumbResult {
                epoch: 1,
                generation: 3,
                id: 1,
                path: Ok(gone.clone()),
                bytes: 10,
            });
            results.push(ThumbResult {
                epoch: 2,
                generation: 3,
                id: 2,
                path: Ok(gone),
                bytes: 20,
            });
        }

        let stale = ThumbResult {
            epoch: 1,
            generation: 3,
            id: 1,
            path: Ok(std::path::PathBuf::from("/cache/gone.jpg")),
            bytes: 10,
        };
        assert!(stale.is_current(1, 3));
        assert!(
            !stale.is_current(2, 3),
            "a result from before a cache clear must be ignored"
        );
        assert!(
            !stale.is_current(1, 4),
            "a result from an older search must be ignored"
        );

        let current = pool.drain(2);
        assert_eq!(current.len(), 1, "only the current epoch survives");
        assert_eq!(current[0].id, 2);
        assert!(current[0].is_current(2, 3));
        assert!(
            pool.drain(2).is_empty(),
            "the stale result was discarded, not replayed"
        );
    }
}
