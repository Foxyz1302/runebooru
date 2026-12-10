//! Debounced settings writer: one worker, quiet period, coalesced values.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use leafbooru_core::config::{StoredSettings, save_settings_to};

/// Quiet period between the last queued settings value and its write. Slider
/// drags sample faster than this, so only the settling value reaches the disk.
const SETTINGS_DEBOUNCE: Duration = Duration::from_millis(350);

/// Debounced settings writer. `queue` replaces the pending value and returns
/// immediately; a single worker thread waits for a quiet period and writes only
/// the latest value, so a slider drag never fsyncs on the UI thread. `flush`
/// stops the worker and writes whatever is still pending; `Drop` calls it, so
/// the last value survives shutdown even without the close hooks.
pub(super) struct SettingsSaver {
    settings_path: PathBuf,
    pending: Arc<Mutex<Option<StoredSettings>>>,
    signal: Arc<Condvar>,
    stopped: Arc<AtomicBool>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl SettingsSaver {
    pub(super) fn new(settings_path: PathBuf) -> Self {
        let saver = Self {
            settings_path,
            pending: Arc::new(Mutex::new(None)),
            signal: Arc::new(Condvar::new()),
            stopped: Arc::new(AtomicBool::new(false)),
            worker: Mutex::new(None),
        };
        saver.ensure_worker();
        saver
    }

    /// Replace the pending value. A newer queue always wins, and every queue
    /// restarts the worker's quiet period.
    pub(super) fn queue(&self, settings: StoredSettings) {
        *self.pending.lock().unwrap_or_else(|e| e.into_inner()) = Some(settings);
        // A value queued after a flush starts a fresh writer.
        if self.stopped.load(Ordering::Acquire) {
            self.stopped.store(false, Ordering::Release);
        }
        self.ensure_worker();
        self.signal.notify_all();
    }

    fn ensure_worker(&self) {
        let mut worker = self.worker.lock().unwrap_or_else(|e| e.into_inner());
        if worker.as_ref().is_some_and(|handle| !handle.is_finished()) {
            return;
        }
        *worker = None;
        let settings_path = self.settings_path.clone();
        let pending = Arc::clone(&self.pending);
        let signal = Arc::clone(&self.signal);
        let stopped = Arc::clone(&self.stopped);
        *worker = thread::Builder::new()
            .name("leafbooru-settings".to_owned())
            .spawn(move || settings_worker(settings_path, pending, signal, stopped))
            .ok();
    }

    /// Stop the writer, let an in-flight write finish, then write the last
    /// pending value on this thread. Joining before the final write keeps the
    /// worker from overwriting the newest value with an older one.
    pub(super) fn flush(&self) {
        self.stopped.store(true, Ordering::Release);
        self.signal.notify_all();
        let worker = self.worker.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(worker) = worker {
            let _ = worker.join();
        }
        let pending = self
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(settings) = pending {
            let _ = save_settings_to(&self.settings_path, &settings);
        }
    }
}

impl Drop for SettingsSaver {
    fn drop(&mut self) {
        self.flush();
    }
}

fn settings_worker(
    settings_path: PathBuf,
    pending_state: Arc<Mutex<Option<StoredSettings>>>,
    signal: Arc<Condvar>,
    stopped: Arc<AtomicBool>,
) {
    let mut pending = pending_state.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        while pending.is_none() && !stopped.load(Ordering::Acquire) {
            pending = signal.wait(pending).unwrap_or_else(|e| e.into_inner());
        }
        if stopped.load(Ordering::Acquire) {
            return;
        }
        let mut deadline = Instant::now() + SETTINGS_DEBOUNCE;
        loop {
            if stopped.load(Ordering::Acquire) {
                return;
            }
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            let (next, result) = signal
                .wait_timeout(pending, deadline - now)
                .unwrap_or_else(|e| e.into_inner());
            pending = next;
            if result.timed_out() {
                break;
            }
            // Another value arrived: restart the quiet period.
            deadline = Instant::now() + SETTINGS_DEBOUNCE;
        }
        if stopped.load(Ordering::Acquire) {
            return;
        }
        let Some(settings) = pending.take() else {
            continue;
        };
        drop(pending);
        let _ = save_settings_to(&settings_path, &settings);
        pending = pending_state.lock().unwrap_or_else(|e| e.into_inner());
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::fs;
    use std::path::PathBuf;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    use leafbooru_core::config::{SOURCE_FIXTURE, StoredSettings, load_settings_from};

    use crate::model::AppModel;

    struct TempModel {
        root: PathBuf,
    }

    impl TempModel {
        fn new(name: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let root = std::env::temp_dir().join(format!("leafbooru-rune-settings-{name}-{nanos}"));
            fs::create_dir_all(root.join("cache")).unwrap();
            Self { root }
        }

        fn config_path(&self) -> PathBuf {
            self.root.join("config.json")
        }

        fn model(&self) -> AppModel {
            let mut settings = StoredSettings::default();
            settings.source = SOURCE_FIXTURE.to_owned();
            AppModel::with_paths(settings, self.config_path(), self.root.join("cache"))
                .expect("fixture model")
        }
    }

    impl Drop for TempModel {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn wait_for_settings(path: &PathBuf, query: &str) -> StoredSettings {
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            let saved = load_settings_from(path);
            if saved.query == query {
                return saved;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!(
            "settings with query {query:?} never reached {}",
            path.display()
        );
    }

    #[test]
    fn settings_writes_are_debounced() {
        let env = TempModel::new("debounce");
        let model = env.model();
        for i in 0..20 {
            model.remember_query(&format!("query-{i}"));
        }
        std::thread::sleep(Duration::from_millis(100));
        assert!(
            !env.config_path().exists(),
            "a queued value reached the disk before the quiet period"
        );

        let saved = wait_for_settings(&env.config_path(), "query-19");
        assert_eq!(saved.source, SOURCE_FIXTURE);
    }

    #[test]
    fn settings_flush_on_close() {
        let env = TempModel::new("flush");
        let model = env.model();
        model.remember_query("rating:s");
        assert!(
            !env.config_path().exists(),
            "the queue must not write immediately"
        );

        model.flush_settings();
        assert!(
            env.config_path().exists(),
            "flush writes the pending value immediately"
        );
        assert_eq!(load_settings_from(&env.config_path()).query, "rating:s");

        // A second flush (close then quit) stays safe.
        model.flush_settings();
        assert_eq!(load_settings_from(&env.config_path()).query, "rating:s");
    }

    #[test]
    fn settings_saver_coalesces() {
        let env = TempModel::new("coalesce");
        let model = env.model();
        let path = env.config_path();
        // A burst longer than the quiet period: a writer that does not restart
        // the quiet period would publish an intermediate value mid-burst.
        for i in 0..12 {
            model.remember_query(&format!("burst-{i}"));
            std::thread::sleep(Duration::from_millis(60));
        }

        let mut mtimes = BTreeSet::new();
        let mut settled_at = None;
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if let Ok(metadata) = fs::metadata(&path) {
                mtimes.insert(metadata.modified().unwrap());
            }
            if settled_at.is_none() && load_settings_from(&path).query == "burst-11" {
                settled_at = Some(Instant::now());
            }
            if settled_at.is_some_and(|seen| seen.elapsed() >= Duration::from_millis(400)) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }

        assert!(
            settled_at.is_some(),
            "the settled settings never reached {}",
            path.display()
        );
        assert_eq!(mtimes.len(), 1, "expected one write, saw {mtimes:?}");
        assert_eq!(load_settings_from(&path).query, "burst-11");
    }
}
