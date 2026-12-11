//! Video backends: desktop software frames into a Rune `Pixels` handle;
//! Android MediaCodec frames through an `ImageReader` and `AHardwareBuffer`
//! into a Rune `NativeSurface`.
//!
//! Desktop: the render worker is the only thread that calls `render_sw` (mpv's
//! render API is single-threaded); the UI only takes the newest frame and hands
//! the old buffer back. `Pixels::replace` keeps one backing buffer allocated and
//! updates the element without a view commit.
//!
//! Android: mpv renders into the reader's Surface (`wid`); Kotlin hands each
//! `Image` to the JNI bridge, Rune imports the AHB on the GPU, and the detail
//! element samples it in-scene. There is no host SurfaceView in the layout.
//!
//! This module is the app-local backend boundary: `VideoSession` is the facade
//! and only the backend modules name `mpv_engine`. A shared `mpv-session` crate
//! is deferred until the Rune app is stable (Stage 8).

/// True on every packaged target: the app links libmpv on desktop and Android.
pub fn available() -> bool {
    true
}

#[derive(Clone, Debug)]
pub enum VideoSource {
    Path(std::path::PathBuf),
    Stream {
        url: String,
        headers: Vec<(String, String)>,
    },
}

mod size;
pub use size::{MAX_RENDER_HEIGHT, MAX_RENDER_WIDTH, fit_render_size};

use std::time::Instant;

/// Two-line debug-HUD video stats. Line 1 is what the stream/engine is;
/// line 2 is what the user actually got against what the stream should
/// be: the `{presented}/{source} fps` pair (app-measured presented rate
/// over mpv's source rate) plus mpv's own drop counters for this session.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VideoStats {
    pub line1: String,
    pub line2: String,
}

impl VideoStats {
    pub fn is_empty(&self) -> bool {
        self.line1.is_empty() && self.line2.is_empty()
    }

    pub fn clear(&mut self) {
        self.line1.clear();
        self.line2.clear();
    }
}

/// mpv reports codecs verbosely (`H.264 / AVC / MPEG-4 AVC / MPEG-4 part
/// 10`); the HUD shows the first segment only.
pub fn short_codec(codec: &str) -> String {
    let first = codec.split('/').next().unwrap_or(codec).trim();
    if first.is_empty() {
        "?".to_owned()
    } else {
        first.to_owned()
    }
}

/// Format the two HUD lines from one stats sample. Kept pure so the
/// no-truncation budget is unit-testable without mpv: at the HUD's 12 pt
/// font the lines must stay well under the video-mode overlay's inner
/// width (366 pt box − 16 pt padding) on a 390 pt phone. Line 2 leads
/// with the presented/source fps pair (`{presented:.1}/{source:.0} fps`):
/// the owner reads what the user actually got against what the stream
/// should be (a stall drops presented toward 0 while source stays), so
/// both rates show — dropping a field for width is not the fix, the
/// box widens / the font budget is re-measured instead.
pub fn format_stats_lines(
    codec: &str,
    hwdec: &str,
    source_size: (u32, u32),
    render_size: (u32, u32),
    presented_fps: f64,
    source_fps: Option<f64>,
    vo_drops: i64,
    decoder_drops: i64,
    pushes: u64,
) -> VideoStats {
    let hwdec = if hwdec.is_empty() || hwdec == "no" {
        "sw"
    } else {
        hwdec
    };
    let sizes = if source_size.0 == 0 || source_size == render_size {
        format!("{}x{}", render_size.0, render_size.1)
    } else {
        format!(
            "{}x{}→{}x{}",
            source_size.0, source_size.1, render_size.0, render_size.1
        )
    };
    let presented = if presented_fps.is_finite() {
        presented_fps.max(0.0)
    } else {
        0.0
    };
    let source = match source_fps {
        Some(v) if v.is_finite() && v > 0.0 => format!("{v:.0}"),
        _ => "?".to_owned(),
    };
    VideoStats {
        line1: format!("{} · {hwdec} · {sizes}", short_codec(codec)),
        line2: format!(
            "{presented:.1}/{source} fps · vo {} · dec {} · push {pushes}",
            vo_drops.max(0),
            decoder_drops.max(0),
        ),
    }
}

/// App-measured presented-frame rate: frames the session handed to the UI
/// (desktop mailbox takes, Android native-surface pushes) over wall time.
///
/// This is the fps the HUD shows, not mpv's `estimated-vf-fps`: the
/// estimate describes the decoded stream and keeps reading ~source rate
/// through a buffering stall, while this count is what the user saw move.
/// `display-fps` is no substitute either — empirically unavailable under
/// the libmpv/software renderer (`PropertyUnavailable` on the fixture
/// clip), and where a GPU output does expose it, it measures the display,
/// not presented video frames.
#[derive(Clone, Debug)]
pub struct PresentedRate {
    last_count: u64,
    last_at: Option<Instant>,
    fps: f64,
}

impl Default for PresentedRate {
    fn default() -> Self {
        Self {
            last_count: 0,
            last_at: None,
            fps: 0.0,
        }
    }
}

impl PresentedRate {
    /// Minimum window before a new reading replaces the last one; the
    /// HUD samples at 0.5 s, so readings land on (nearly) every sample
    /// without the 0.5 s quantization dominating.
    pub const MIN_WINDOW_SECS: f64 = 0.4;

    pub fn new(presented: u64, now: Instant) -> Self {
        Self {
            last_count: presented,
            last_at: Some(now),
            fps: 0.0,
        }
    }

    /// Fold one presented-frame counter reading; returns the rate to show.
    pub fn sample(&mut self, presented: u64, now: Instant) -> f64 {
        let Some(last_at) = self.last_at else {
            self.last_count = presented;
            self.last_at = Some(now);
            return self.fps;
        };
        let elapsed = now.duration_since(last_at).as_secs_f64();
        if elapsed >= Self::MIN_WINDOW_SECS {
            let frames = presented.wrapping_sub(self.last_count);
            self.fps = frames as f64 / elapsed;
            self.last_count = presented;
            self.last_at = Some(now);
        }
        self.fps
    }

    pub fn fps(&self) -> f64 {
        self.fps
    }
}

/// Pick the source rate from one sample's readings: mpv's
/// `estimated-vf-fps` (the decoded stream's rate, 24.0 on the fixture)
/// wins; the container's `container-fps` is the fallback (there is no
/// bare `fps` property in this libmpv — not in `--list-properties`, and
/// the pin test asserts the read fails). Zero/NaN/absurd readings count
/// as unavailable: `estimated-vf-fps` reads 0.0 before the filter graph
/// exists, and a stall can starve it — the caller keeps the last known
/// rate instead of flickering to `?`.
pub fn pick_source_fps(estimated: Option<f64>, container: Option<f64>) -> Option<f64> {
    [estimated, container]
        .into_iter()
        .flatten()
        .find(|v| v.is_finite() && *v > 0.0 && *v <= 1000.0)
}

/// Last-known source rate for the HUD's presented/source pair. Sampled
/// alongside `PresentedRate` at the HUD cadence; a sample where neither
/// mpv reading lands keeps the previous value, so a stall shows
/// presented → 0 against a steady source instead of `?`. Only a session
/// that never read a rate formats as `?`.
#[derive(Clone, Debug, Default)]
pub struct SourceRate {
    fps: Option<f64>,
}

impl SourceRate {
    pub fn new() -> Self {
        Self::default()
    }

    /// Fold one pair of mpv readings; returns the rate to show.
    pub fn sample(&mut self, estimated: Option<f64>, container: Option<f64>) -> Option<f64> {
        if let Some(v) = pick_source_fps(estimated, container) {
            self.fps = Some(v);
        }
        self.fps
    }

    pub fn fps(&self) -> Option<f64> {
        self.fps
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_codec_takes_the_first_segment() {
        assert_eq!(
            short_codec("H.264 / AVC / MPEG-4 AVC / MPEG-4 part 10"),
            "H.264"
        );
        assert_eq!(short_codec("vp9"), "vp9");
        assert_eq!(short_codec(""), "?");
        assert_eq!(short_codec("  HEVC "), "HEVC");
    }

    #[test]
    fn stats_lines_fit_the_phone_hud_budget() {
        // Worst realistic sample: longest hwdec name, 4K→1080p, a 120 fps
        // presented/source pair, five-digit drop counters and push counts.
        // The 7.0 pt/char bound is the measured one: this exact pair of
        // strings is drawn unelided at 390 pt in
        // `hud_video_lines_fit_a_phone_width_window` (PaintTextRun
        // `display` asserts), against the video-mode overlay inner width
        // (366 − 16 padding).
        let stats = format_stats_lines(
            "H.264 / AVC / MPEG-4 AVC / MPEG-4 part 10",
            "mediacodec-copy",
            (3840, 2160),
            (1920, 1080),
            120.0,
            Some(120.0),
            12345,
            6789,
            123456,
        );
        assert_eq!(stats.line1, "H.264 · mediacodec-copy · 3840x2160→1920x1080");
        assert_eq!(
            stats.line2,
            "120.0/120 fps · vo 12345 · dec 6789 · push 123456"
        );
        for line in [&stats.line1, &stats.line2] {
            assert!(
                line.chars().count() as f32 * 7.0 <= 366.0 - 16.0,
                "line overflows the video HUD at 390 pt: {line:?}"
            );
        }
    }

    #[test]
    fn stats_lines_collapse_equal_sizes_and_sw_hwdec() {
        let stats = format_stats_lines(
            "vp9",
            "no",
            (640, 360),
            (640, 360),
            0.0,
            Some(24.0),
            -3,
            0,
            7,
        );
        assert_eq!(stats.line1, "vp9 · sw · 640x360");
        assert_eq!(stats.line2, "0.0/24 fps · vo 0 · dec 0 · push 7");
        // A session that never read a source rate shows `?`, and a
        // stalled presented rate reads 0.0 against the steady source.
        let stats = format_stats_lines("vp9", "no", (640, 360), (640, 360), 0.0, None, 0, 0, 7);
        assert_eq!(stats.line2, "0.0/? fps · vo 0 · dec 0 · push 7");
        let stats = format_stats_lines(
            "vp9",
            "no",
            (640, 360),
            (640, 360),
            0.04,
            Some(23.976),
            1,
            2,
            7,
        );
        assert_eq!(stats.line2, "0.0/24 fps · vo 1 · dec 2 · push 7");
    }

    #[test]
    fn source_rate_prefers_estimated_holds_last_known() {
        // The decoded-stream estimate wins over the container rate.
        assert_eq!(pick_source_fps(Some(23.976), Some(24.0)), Some(23.976));
        // A 0.0 estimate (no filter graph yet) falls through to the
        // container rate instead of showing 0.
        assert_eq!(pick_source_fps(Some(0.0), Some(24.0)), Some(24.0));
        assert_eq!(pick_source_fps(None, Some(60.0)), Some(60.0));
        assert_eq!(pick_source_fps(Some(f64::NAN), Some(30.0)), Some(30.0));
        assert_eq!(pick_source_fps(Some(0.0), None), None);
        assert_eq!(pick_source_fps(None, None), None);
        assert_eq!(pick_source_fps(Some(5000.0), None), None);

        let mut rate = SourceRate::new();
        assert_eq!(rate.fps(), None);
        assert_eq!(rate.sample(None, None), None);
        assert_eq!(rate.sample(Some(24.0), Some(24.0)), Some(24.0));
        // A stall starves both readings: the last known rate stands, so
        // the HUD pair reads presented→0 against a steady source.
        assert_eq!(rate.sample(None, None), Some(24.0));
        assert_eq!(rate.sample(Some(0.0), None), Some(24.0));
        // A fresh reading replaces it.
        assert_eq!(rate.sample(Some(60.0), None), Some(60.0));
        assert_eq!(rate.fps(), Some(60.0));
    }

    #[test]
    fn presented_rate_measures_the_window_and_holds_short_windows() {
        let t0 = Instant::now();
        let mut rate = PresentedRate::new(100, t0);
        // Inside the minimum window the previous reading stands.
        assert_eq!(
            rate.sample(105, t0 + std::time::Duration::from_millis(100)),
            0.0
        );
        // 60 frames in 1.0 s of wall time reads 60 fps even though the
        // counter moved in bursts.
        let fps = rate.sample(160, t0 + std::time::Duration::from_secs(1));
        assert!((fps - 60.0).abs() < 0.5, "60 frames over 1 s: {fps}");
        // A stall (no new frames) reads ~0, not the stream's nominal rate.
        let fps = rate.sample(160, t0 + std::time::Duration::from_secs(2));
        assert!(fps.abs() < 0.5, "stalled window must read 0 fps: {fps}");
    }
}

#[cfg(not(target_os = "android"))]
mod worker;
#[cfg(not(target_os = "android"))]
pub use worker::VideoSession;

#[cfg(target_os = "android")]
mod surface;
#[cfg(target_os = "android")]
pub use surface::VideoSession;

/// Hide or show the system bars (immersive detail view). No-op on desktop.
pub fn set_system_immersive(immersive: bool) {
    #[cfg(target_os = "android")]
    leafbooru_video_android::set_immersive(immersive);
    #[cfg(not(target_os = "android"))]
    let _ = immersive;
}

/// Lock the Android activity orientation (`mode` is an ActivityInfo value;
/// -1 = unspecified). No-op on desktop, where the fullscreen toggle drives
/// the window instead.
pub fn set_video_orientation(mode: i32) {
    #[cfg(target_os = "android")]
    leafbooru_video_android::set_orientation(mode);
    #[cfg(not(target_os = "android"))]
    let _ = mode;
}

/// Create the Android video reader at the render size and return its
/// generation. Returns `0` on desktop or when the host is not ready.
pub fn prepare_native_surface(width: u32, height: u32) -> u64 {
    #[cfg(target_os = "android")]
    {
        leafbooru_video_android::prepare(width, height).unwrap_or(0)
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (width, height);
        0
    }
}
