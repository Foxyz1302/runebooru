//! Android video: mpv renders into an `ImageReader`; Kotlin forwards each
//! `Image` to the JNI bridge, and Rune imports the `AHardwareBuffer` into a
//! `NativeSurface`. The video is a normal Rune element, so the pager, zoom,
//! dismiss and clip all see it.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use mpv_engine::Engine;
use rune::{NativeSurface, Pixels, Waker};

use super::{PresentedRate, SourceRate, VideoSource, VideoStats, format_stats_lines};
use crate::util::env::detail_log;

pub struct VideoSession {
    engine: Arc<Engine>,
    pixels: Pixels,
    native: NativeSurface,
    native_generation: u64,
    initial_revision: u64,
    size: (u32, u32),
    surface_size: (u32, u32),
    looping: bool,
    volume: u8,
    muted: bool,
    paused: AtomicBool,
    ended: AtomicBool,
    error: Option<String>,
    /// Streams have a demuxer cache to report; a local `cache=no` file does not
    /// (and the property read can block the core, so don't do it).
    cached: bool,
    first_frame_logged: bool,
    codec: String,
    hwdec: String,
    native_error: Option<String>,
    sampled_at: Instant,
    /// `pushed_frames()` at open: the bridge counter is process-global,
    /// so this session's presented/push counts are deltas from here.
    push_baseline: u64,
    /// App-measured presented rate for the HUD (see `PresentedRate`).
    presented_rate: PresentedRate,
    /// Last-known source rate for the HUD's presented/source pair
    /// (see `SourceRate`).
    source_rate: SourceRate,
}

impl VideoSession {
    pub fn open(
        source: VideoSource,
        _target: (u32, u32),
        volume: u8,
        muted: bool,
        looping: bool,
        waker: Waker,
        native_generation: u64,
    ) -> Result<Self, String> {
        let surface = leafbooru_video_android::surface_for(native_generation)
            .ok_or_else(|| "video surface unavailable".to_owned())?;
        // The host rect is already the on-screen video size in physical pixels;
        // mpv decodes at the source resolution and scales to this surface. Do
        // not fit the source here: a portrait window would shrink it twice.
        let render_width = surface.width.max(2);
        let render_height = surface.height.max(2);

        let is_stream = matches!(source, VideoSource::Stream { .. });
        let mut builder = Engine::builder()
            // Attach the Surface before the video output exists. `wid` is set
            // below, after `android-surface-size`; `vo=gpu` last re-creates the
            // output on the new Surface (the fork's ordering).
            .property("vo", "null")
            .property("gpu-context", "android")
            .property("opengl-es", "yes")
            .property("force-window", "yes")
            .property("hwdec", "mediacodec")
            .property("hwdec-codecs", "h264,hevc,mpeg4,mpeg2video,vp8,vp9,av1")
            .property("scale", "bilinear")
            .property("dscale", "bilinear")
            .property("cscale", "bilinear")
            .property("scale-antiring", "0")
            .property("correct-downscaling", "no")
            .property("linear-downscaling", "no")
            .property("ao", "opensles")
            // Guard only: an audio device failure must not turn into a video
            // failure. OpenSLES does not need the JavaVM/app context.
            .property("audio-fallback-to-null", "yes")
            .property("keep-open", "always")
            .property("loop-file", if looping { "inf" } else { "no" })
            .property("msg-level", "all=warn");
        if is_stream {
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
            .set_property(
                "android-surface-size",
                format!("{render_width}x{render_height}"),
            )
            .map_err(|e| format!("mpv surface size failed: {e}"))?;
        engine
            .set_property("wid", surface.wid)
            .map_err(|e| format!("mpv surface attach failed: {e}"))?;
        engine
            .set_property("vo", "gpu")
            .map_err(|e| format!("mpv gpu output failed: {e}"))?;
        let native = NativeSurface::new();
        let initial_revision = native.revision();
        native.set_waker(waker);
        leafbooru_video_android::attach(native_generation, native.clone());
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

        Ok(Self {
            engine,
            pixels: Pixels::new(),
            native,
            native_generation,
            initial_revision,
            size: (0, 0),
            surface_size: (render_width, render_height),
            looping,
            volume: volume.min(100),
            muted,
            paused: AtomicBool::new(false),
            ended: AtomicBool::new(false),
            error: None,
            cached: is_stream,
            first_frame_logged: false,
            codec: String::new(),
            hwdec: String::new(),
            native_error: None,
            sampled_at: Instant::now(),
            push_baseline: leafbooru_video_android::pushed_frames(),
            presented_rate: PresentedRate::new(
                leafbooru_video_android::pushed_frames(),
                Instant::now(),
            ),
            source_rate: SourceRate::new(),
        })
    }

    /// The Android backend paints into Rune's scene, not `Pixels`.
    pub fn surface(&self) -> Option<&NativeSurface> {
        Some(&self.native)
    }

    /// Whether at least one frame has been pushed to the native surface.
    pub fn has_frame(&self) -> bool {
        self.native.revision() != self.initial_revision
    }

    pub fn pixels(&self) -> &Pixels {
        &self.pixels
    }

    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    pub fn poll(&mut self) -> bool {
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
        if let Some(error) = self.native.last_error()
            && self.native_error.as_deref() != Some(error.as_str())
        {
            eprintln!("video surface error: {error}");
            self.native_error = Some(error);
        }
        let mut changed = false;
        if self.size == (0, 0) {
            if let Ok(width) = self.engine.get_property::<i64>("dwidth")
                && let Ok(height) = self.engine.get_property::<i64>("dheight")
                && width > 0
                && height > 0
            {
                self.size = (width as u32, height as u32);
                changed = true;
            }
        }
        if !self.first_frame_logged
            && self
                .engine
                .get_property::<i64>("video-params/w")
                .is_ok_and(|width| width > 0)
        {
            let hwdec = self
                .engine
                .get_property::<String>("hwdec-current")
                .unwrap_or_default();
            let codec = self
                .engine
                .get_property::<String>("video-codec")
                .unwrap_or_default();
            eprintln!(
                "video hwdec {hwdec} codec {codec} surface {}x{}",
                self.surface_size.0, self.surface_size.1
            );
            self.codec = codec;
            self.hwdec = hwdec;
            self.first_frame_logged = true;
        }
        if detail_log() && self.sampled_at.elapsed().as_secs() >= 1 {
            self.sampled_at = Instant::now();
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
            eprintln!(
                "video {:.1} fps speed {:.2} vo-drops {drops} decoder-drops {decoder_drops} pushes {}",
                fps,
                self.speed(),
                leafbooru_video_android::pushed_frames()
            );
        }
        changed
    }

    /// Two-line playback stats for the debug HUD (read at poll cadence).
    /// Line 2 leads with the presented/source fps pair: the presented
    /// side is the app-measured rate (native-surface pushes over wall
    /// time), which falls toward 0 through a stall, and the source side
    /// is mpv's `estimated-vf-fps` (decoded-stream rate, kept last-known
    /// via `SourceRate` when a stall starves it) with `container-fps` as
    /// the fallback. Drop counters are mpv's per-session INT64
    /// `frame-drop-count` (vo) and `decoder-frame-drop-count` (decoder).
    /// Pushes are this session's delta of the process-global bridge
    /// counter.
    pub fn stats_lines(&mut self) -> VideoStats {
        let presented = leafbooru_video_android::pushed_frames();
        let presented_fps = self.presented_rate.sample(presented, Instant::now());
        let estimated = self.engine.get_property::<f64>("estimated-vf-fps").ok();
        let container = self.engine.get_property::<f64>("container-fps").ok();
        let source_fps = self.source_rate.sample(estimated, container);
        let vo_drops = self
            .engine
            .get_property::<i64>("frame-drop-count")
            .unwrap_or(0);
        let decoder_drops = self
            .engine
            .get_property::<i64>("decoder-frame-drop-count")
            .unwrap_or(0);
        if self.codec.is_empty() {
            self.codec = self
                .engine
                .get_property::<String>("video-codec")
                .unwrap_or_default();
        }
        if self.hwdec.is_empty() {
            self.hwdec = self
                .engine
                .get_property::<String>("hwdec-current")
                .unwrap_or_default();
        }
        format_stats_lines(
            &self.codec,
            &self.hwdec,
            self.size,
            self.surface_size,
            presented_fps,
            source_fps,
            vo_drops,
            decoder_drops,
            presented.wrapping_sub(self.push_baseline),
        )
    }

    pub fn take_error(&mut self) -> Option<String> {
        self.error.take()
    }

    pub fn ended(&self) -> bool {
        self.ended.load(Ordering::Relaxed)
    }

    pub fn set_target(&mut self, _destination: (u32, u32)) {}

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
        self.ended.store(false, Ordering::Relaxed);
        let _ = self
            .engine
            .set_property("loop-file", if looping { "inf" } else { "no" });
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Relaxed)
    }

    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Relaxed);
        if !paused {
            self.ended.store(false, Ordering::Relaxed);
        }
        let _ = self.engine.set_paused(paused);
    }

    pub fn toggle_paused(&self) {
        self.set_paused(!self.is_paused());
    }

    pub fn seek_relative(&self, seconds: f64) {
        self.ended.store(false, Ordering::Relaxed);
        let _ = self.engine.seek_relative(seconds);
    }

    pub fn seek_to(&self, seconds: f64) {
        self.ended.store(false, Ordering::Relaxed);
        let _ = self.engine.seek_absolute(seconds.max(0.0));
    }

    pub fn seek_fraction(&self, fraction: f32) {
        self.ended.store(false, Ordering::Relaxed);
        let fraction = fraction.clamp(0.0, 1.0) as f64;
        if let Some(duration) = self.duration() {
            let _ = self.engine.seek_absolute(duration * fraction);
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
        // Tear the video output down before the engine; the bridge then closes
        // the reader and retires the Surface only if this session still owns it.
        let _ = self.engine.command("stop", &[]);
        let _ = self.engine.set_property("vo", "null");
        leafbooru_video_android::detach(self.native_generation);
        leafbooru_video_android::release(self.native_generation);
    }
}
