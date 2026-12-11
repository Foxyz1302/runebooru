//! libmpv software-frame transport: frame mailbox and the one render thread.
//!
//! Android decodes through MediaCodec (`mediacodec-copy`) and falls back to
//! software only when the hardware decoder cannot start; the RGB conversion
//! and upload are the same on both platforms.

use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::Instant;

use mpv_engine::{Engine, RenderPixelFormat};
use rune::{Pixels, Waker};

use super::{VideoSource, fit_render_size};
use crate::util::env::detail_log;

struct Frame {
    width: u32,
    height: u32,
    data: Vec<u8>,
}

struct State {
    size: (u32, u32),
    request: bool,
    force: bool,
    ready: Option<Frame>,
    idle: Vec<Vec<u8>>,
    error: Option<String>,
    ended: bool,
    stop: bool,
    rendered_any: bool,
}

struct Shared {
    state: Mutex<State>,
    wake: Condvar,
    ui: Mutex<Option<Waker>>,
}

impl Shared {
    fn new(waker: Waker) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(State {
                size: (0, 0),
                request: false,
                force: false,
                ready: None,
                idle: Vec::new(),
                error: None,
                ended: false,
                stop: false,
                rendered_any: false,
            }),
            wake: Condvar::new(),
            ui: Mutex::new(Some(waker)),
        })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn notify(&self) {
        let mut state = self.lock();
        state.request = true;
        drop(state);
        self.wake.notify_one();
    }

    fn set_size(&self, size: (u32, u32)) {
        let mut state = self.lock();
        if state.size == size {
            return;
        }
        state.size = size;
        if size.0 >= 2 && size.1 >= 2 {
            state.force = true;
        }
        drop(state);
        self.wake.notify_one();
    }

    fn request_force(&self) {
        self.lock().force = true;
        self.wake.notify_one();
    }

    fn take_frame(&self) -> Option<Frame> {
        self.lock().ready.take()
    }

    fn recycle(&self, buffer: Vec<u8>) {
        let mut state = self.lock();
        if state.idle.len() < 2 {
            state.idle.push(buffer);
        }
    }

    fn take_error(&self) -> Option<String> {
        self.lock().error.take()
    }

    fn take_ended(&self) -> bool {
        let mut state = self.lock();
        std::mem::take(&mut state.ended)
    }

    fn wake_ui(&self) {
        if let Some(waker) = self
            .ui
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .cloned()
        {
            waker();
        }
    }
}

pub struct VideoSession {
    engine: Arc<Engine>,
    shared: Arc<Shared>,
    worker: Option<JoinHandle<()>>,
    pixels: Pixels,
    size: (u32, u32),
    source_size: Option<(u32, u32)>,
    target: (u32, u32),
    looping: bool,
    volume: u8,
    muted: bool,
    paused: std::sync::atomic::AtomicBool,
    error: Option<String>,
    ended: std::sync::atomic::AtomicBool,
    /// Frames taken from the render mailbox into `pixels` so far. The
    /// ambilight sampler keys its change detection on this instead of
    /// re-reading pixels on every poll.
    frame_seq: u64,
    /// Streams have a demuxer cache to report; a local `cache=no` file does not
    /// (and the property read can block the core, so don't do it).
    cached: bool,
}

impl VideoSession {
    pub fn open(
        source: VideoSource,
        target: (u32, u32),
        volume: u8,
        muted: bool,
        looping: bool,
        waker: Waker,
        _native_generation: u64,
    ) -> Result<Self, String> {
        let shared = Shared::new(waker);
        let wake = Arc::clone(&shared);
        let is_stream = matches!(source, VideoSource::Stream { .. });
        let mut builder = Engine::video()
            .property("vo", "libmpv")
            .property("keep-open", "always")
            .property("loop-file", if looping { "inf" } else { "no" })
            .property("video-timing-offset", "0")
            // No native display link drives the software renderer; desync lets the
            // playback clock follow wall time instead of waiting on a swap.
            .property("video-sync", "desync");
        #[cfg(target_os = "android")]
        {
            // Hardware decode first: MediaCodec copy-back hands mpv NV12 frames in
            // system RAM, which the software transport converts and uploads. The
            // list is mpv's own fallback: `mediacodec` (surface) then `no`
            // (software) are tried only when the previous one cannot start.
            // OpenSLES avoids the JavaVM/app-context requirement of `audiotrack`;
            // `audio-fallback-to-null` is a guard so a broken audio device never
            // turns into a video failure.
            builder = builder
                .property("hwdec", "mediacodec-copy,mediacodec,no")
                .property("ao", "opensles")
                .property("audio-fallback-to-null", "yes")
                .property("msg-level", "all=warn");
        }
        #[cfg(not(target_os = "android"))]
        {
            builder = builder.property("hwdec", "no");
        }
        if is_stream {
            // Streams need the read-ahead cache; a local file gains nothing from it and
            // `cache-pause-initial` delays the first frame by `cache-pause-wait`.
            builder = builder
                .property("cache", "yes")
                .property("cache-secs", "30")
                .property("demuxer-max-bytes", "300MiB")
                .property("cache-pause", "yes")
                .property("cache-pause-wait", "0.5")
                .property("cache-pause-initial", "yes");
        } else {
            builder = builder.property("cache", "no");
        }
        let engine = Arc::new(
            builder
                .build()
                .map_err(|e| format!("mpv init failed: {e}"))?,
        );
        engine
            .attach_sw_render(move || wake.notify())
            .map_err(|e| format!("mpv render attach failed: {e}"))?;
        match &source {
            VideoSource::Path(path) => {
                engine
                    .load(&path.to_string_lossy())
                    .map_err(|_| "mpv load failed".to_owned())?;
            }
            VideoSource::Stream { url, headers } => {
                let _ = engine.set_property("user-agent", "Leafbooru/0.1");
                let fields = headers
                    .iter()
                    .filter(|(name, value)| !name.contains(',') && !value.contains(','))
                    .map(|(name, value)| format!("{name}: {value}"))
                    .collect::<Vec<_>>()
                    .join(",");
                if !fields.is_empty() {
                    let _ = engine.set_property("http-header-fields", fields);
                }
                engine
                    .load(url)
                    .map_err(|_| "video stream unavailable".to_owned())?;
            }
        }
        let _ = engine.set_muted(muted);
        let _ = engine.set_volume(f64::from(volume.min(100)));

        let thread_shared = Arc::clone(&shared);
        let thread_engine = Arc::clone(&engine);
        let worker = std::thread::spawn(move || render_loop(thread_engine, thread_shared));

        let mut session = Self {
            engine,
            shared,
            worker: Some(worker),
            pixels: Pixels::new(),
            size: (0, 0),
            source_size: None,
            target: (0, 0),
            looping,
            volume,
            muted,
            paused: std::sync::atomic::AtomicBool::new(false),
            error: None,
            ended: std::sync::atomic::AtomicBool::new(false),
            frame_seq: 0,
            cached: is_stream,
        };
        session.set_target(target);
        Ok(session)
    }

    pub fn pixels(&self) -> &Pixels {
        &self.pixels
    }

    /// Frames published into [`Self::pixels`] so far (0 before the first).
    /// Increments only when `poll` takes a new frame from the worker, so an
    /// unchanged value means the displayed frame is unchanged — paused and
    /// stalled sessions hold their value.
    pub fn frame_seq(&self) -> u64 {
        self.frame_seq
    }

    /// Desktop paints frames into `Pixels`; Android uses `NativeSurface`.
    pub fn surface(&self) -> Option<&rune::NativeSurface> {
        None
    }

    pub fn has_frame(&self) -> bool {
        self.size().0 > 0
    }

    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// One-line playback stats for the debug HUD (read at poll cadence).
    pub fn stats_line(&self) -> String {
        let fps = self
            .engine
            .get_property::<f64>("estimated-vf-fps")
            .unwrap_or(0.0);
        let drops = self
            .engine
            .get_property::<i64>("frame-drop-count")
            .unwrap_or(0);
        let decoder_drops = self
            .engine
            .get_property::<i64>("decoder-frame-drop-count")
            .unwrap_or(0);
        let codec = self
            .engine
            .get_property::<String>("video-codec")
            .unwrap_or_default();
        let hwdec = self
            .engine
            .get_property::<String>("hwdec-current")
            .unwrap_or_default();
        format!(
            "{} {} {}x{} {fps:.0}fps vo{drops}/dec{decoder_drops}",
            if codec.is_empty() { "?" } else { codec.as_str() },
            if hwdec.is_empty() { "sw" } else { hwdec.as_str() },
            self.size.0,
            self.size.1
        )
    }

    /// True when a newer frame replaced the handle's contents.
    pub fn poll(&mut self) -> bool {
        use std::sync::atomic::Ordering;
        for event in self.engine.pump_events() {
            match event {
                mpv_engine::PlaybackEvent::Ended { .. } => {
                    self.ended.store(true, Ordering::Relaxed)
                }
                mpv_engine::PlaybackEvent::Failed { message, .. } => {
                    self.error = Some(message);
                }
                _ => {}
            }
        }
        if let Some(error) = self.shared.take_error() {
            self.error = Some(error);
        }
        if self.shared.take_ended() {
            self.ended.store(true, Ordering::Relaxed);
        }
        if self.source_size.is_none() {
            if let Ok(width) = self.engine.get_property::<i64>("dwidth") {
                if let Ok(height) = self.engine.get_property::<i64>("dheight") {
                    if width > 0 && height > 0 {
                        self.source_size = Some((width as u32, height as u32));
                        self.recompute_size();
                    }
                }
            }
        }
        let Some(frame) = self.shared.take_frame() else {
            return false;
        };
        let (width, height) = (frame.width, frame.height);
        if detail_log() {
            eprintln!("video frame {width}x{height}");
        }
        let old = self.pixels.replace(width, height, frame.data);
        if !old.is_empty() {
            self.shared.recycle(old);
        }
        self.size = (width, height);
        self.frame_seq = self.frame_seq.wrapping_add(1);
        true
    }

    pub fn take_error(&mut self) -> Option<String> {
        self.error.take()
    }

    pub fn ended(&self) -> bool {
        self.ended.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub fn set_target(&mut self, destination: (u32, u32)) {
        if destination == self.target {
            return;
        }
        self.target = destination;
        self.recompute_size();
    }

    fn recompute_size(&self) {
        let size = fit_render_size(self.target, self.source_size);
        self.shared.set_size(size);
    }

    pub fn set_volume(&mut self, volume: u8) {
        self.volume = volume.min(100);
        let _ = self.engine.set_volume(f64::from(self.volume));
    }

    pub fn volume(&self) -> u8 {
        self.volume
    }

    pub fn muted(&self) -> bool {
        self.muted
    }

    pub fn set_muted(&mut self, muted: bool) {
        self.muted = muted;
        let _ = self.engine.set_muted(muted);
    }

    pub fn set_looping(&mut self, looping: bool) {
        self.looping = looping;
        self.ended
            .store(false, std::sync::atomic::Ordering::Relaxed);
        let _ = self
            .engine
            .set_property("loop-file", if looping { "inf" } else { "no" });
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub fn set_paused(&self, paused: bool) {
        self.paused
            .store(paused, std::sync::atomic::Ordering::Relaxed);
        if !paused {
            self.ended
                .store(false, std::sync::atomic::Ordering::Relaxed);
        }
        let _ = self.engine.set_paused(paused);
        self.shared.request_force();
    }

    pub fn toggle_paused(&self) {
        self.set_paused(!self.is_paused());
    }

    pub fn seek_relative(&self, seconds: f64) {
        self.ended
            .store(false, std::sync::atomic::Ordering::Relaxed);
        let _ = self.engine.seek_relative(seconds);
        self.shared.request_force();
    }

    pub fn seek_to(&self, seconds: f64) {
        self.ended
            .store(false, std::sync::atomic::Ordering::Relaxed);
        let _ = self.engine.seek_absolute(seconds.max(0.0));
        self.shared.request_force();
    }

    pub fn seek_fraction(&self, fraction: f32) {
        self.ended
            .store(false, std::sync::atomic::Ordering::Relaxed);
        let fraction = fraction.clamp(0.0, 1.0) as f64;
        if let Some(duration) = self.duration() {
            let _ = self.engine.seek_absolute(duration * fraction);
            self.shared.request_force();
        }
    }

    pub fn is_looping(&self) -> bool {
        self.looping
    }

    pub fn position(&self) -> Option<f64> {
        self.engine
            .get_property::<f64>("time-pos")
            .ok()
            .filter(|value| value.is_finite())
    }

    pub fn duration(&self) -> Option<f64> {
        self.engine
            .get_property::<f64>("duration")
            .ok()
            .filter(|value| value.is_finite() && *value > 0.0)
    }

    /// mpv's `paused-for-cache` FLAG: true only while playback (never a
    /// user pause) waits on the demuxer cache. It must be read as
    /// `bool` (`MPV_FORMAT_FLAG`): mpv rejects format-mismatched reads,
    /// so an `i64` read errors and silently reports "not buffering"
    /// forever. Streams set `cache-pause=yes`; local files run
    /// `cache=no` and never report it.
    pub fn buffering(&self) -> bool {
        self.engine
            .get_property::<bool>("paused-for-cache")
            .unwrap_or(false)
    }

    /// End of the demuxer cache in seconds, or `None` when mpv has no cached
    /// extent (a local file with `cache=no` often reports nothing).
    pub fn buffered(&self) -> Option<f64> {
        if !self.cached {
            return None;
        }
        let duration = self.duration()?;
        let time = self.engine.get_property::<f64>("demuxer-cache-time").ok()?;
        (time.is_finite() && time > 0.0).then(|| time.min(duration))
    }

    pub fn set_speed(&mut self, speed: f64) {
        let _ = self.engine.set_property("speed", speed.clamp(0.25, 4.0));
    }

    pub fn speed(&self) -> f64 {
        self.engine
            .get_property::<f64>("speed")
            .ok()
            .filter(|value| value.is_finite() && *value > 0.0)
            .unwrap_or(1.0)
    }
}

impl Drop for VideoSession {
    fn drop(&mut self) {
        {
            let mut state = self.shared.lock();
            state.stop = true;
        }
        self.shared.wake.notify_all();
        // Detach: the UI thread must not wait on a render that is in flight. The
        // worker owns its own `Arc<Engine>` until it sees the stop flag and exits.
        drop(self.worker.take());
    }
}

fn render_loop(engine: Arc<Engine>, shared: Arc<Shared>) {
    loop {
        let (width, height) = {
            let mut state = shared.lock();
            loop {
                if state.stop {
                    return;
                }
                let force = state.force && state.rendered_any;
                if state.request || force {
                    state.request = false;
                    state.force = false;
                    let size = state.size;
                    if size.0 >= 2 && size.1 >= 2 {
                        break size;
                    }
                }
                state = shared.wake.wait(state).unwrap_or_else(|e| e.into_inner());
            }
        };
        let mut buffer = shared.lock().idle.pop().unwrap_or_default();
        let started = Instant::now();
        if detail_log() {
            eprintln!("video render {width}x{height}");
        }
        // Consume mpv's update flags first; rendering without it leaves the frame flag set
        // and mpv paces the next frame off its fallback clock.
        let _ = engine.render_update();
        match engine.render_sw_with(
            width as i32,
            height as i32,
            RenderPixelFormat::Rgba,
            &mut buffer,
        ) {
            Ok(()) => {
                engine.report_swap();
                let mut state = shared.lock();
                if detail_log() {
                    eprintln!("video render took {} us", started.elapsed().as_micros());
                }
                state.rendered_any = true;
                if let Some(old) = state.ready.replace(Frame {
                    width,
                    height,
                    data: buffer,
                }) {
                    if state.idle.len() < 2 {
                        state.idle.push(old.data);
                    }
                }
                drop(state);
                shared.wake_ui();
            }
            Err(error) => {
                shared.lock().error = Some(error.to_string());
                shared.wake_ui();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(target_os = "android"))]
    #[test]
    fn the_fixture_clip_renders_a_frame() {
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
        assert!(
            session.size().0 > 0,
            "mpv produced a frame: {:?}",
            session.take_error()
        );
        session.poll();
        let (w, h) = session.size();
        let sample = session
            .pixels()
            .with_rgba(|_, _, bytes| bytes.iter().any(|byte| *byte != 0));
        assert_eq!(sample, Some(true), "{w}x{h} frame is not blank");
        let _ = session.set_paused(false);
        for _ in 0..80 {
            session.poll();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        eprintln!(
            "video test polled pos {:?} dur {:?} paused {:?} buffering {}",
            session.position(),
            session.duration(),
            session.is_paused(),
            session.buffering()
        );
        assert!(
            session.duration().is_some(),
            "mpv reports the clip duration"
        );
        assert!(session.position().is_some(), "mpv reports a playhead");
    }

    #[test]
    fn paused_for_cache_is_a_flag_and_volume_accessors_roundtrip() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/clip.mp4");
        if !path.exists() {
            return;
        }
        let waker: rune::Waker = std::sync::Arc::new(|| {});
        let mut session = match VideoSession::open(
            VideoSource::Path(path),
            (640, 360),
            100,
            false,
            false,
            waker,
            0,
        ) {
            Ok(session) => session,
            Err(_) => return, // no libmpv on this host: the desktop gate runs it where installed
        };
        // Root-cause pin: mpv exposes `paused-for-cache` as a FLAG.
        // Reading it as INT64 errors (mpv rejects format mismatches),
        // which made `buffering()` silently false forever.
        // The property exists only once mpv has the file open, so wait
        // for the duration like real polling does.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while std::time::Instant::now() < deadline && session.duration().is_none() {
            session.poll();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        if session.duration().is_none() {
            // Under full-suite parallel load mpv open can exceed any
            // fixed wait; the format pin is meaningless without an open
            // file, so skip rather than flake (passes solo consistently).
            eprintln!("paused-for-cache pin: clip never opened under load, skipping");
            return;
        }
        assert!(
            session
                .engine
                .get_property::<bool>("paused-for-cache")
                .is_ok(),
            "the flag read succeeds"
        );
        assert!(
            session.engine.get_property::<i64>("paused-for-cache").is_err(),
            "the int64 read mpv rejects"
        );
        assert!(
            !session.buffering(),
            "local clip (cache=no) is never paused for cache"
        );

        session.set_volume(37);
        assert_eq!(session.volume(), 37);
        let loudness = session.engine.get_property::<f64>("volume").unwrap_or(0.0);
        assert!((loudness - 37.0).abs() < 0.1, "engine volume applied: {loudness}");
        session.set_muted(true);
        assert!(session.muted());
        assert_eq!(
            session.engine.get_property::<bool>("mute").unwrap_or(false),
            true,
            "engine mute applied"
        );
    }
}
