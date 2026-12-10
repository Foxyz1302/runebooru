//! Frame-time HUD: a 4 Hz sampler over `App::on_frame_encoded`.
//!
//! The hook runs every frame on the UI thread. While the HUD is off it only
//! loads the enabled gate; while on, it records the frame's CPU cost and
//! publishes at most every [`CADENCE_MS`]. Publishing goes through
//! `AppHandle::update_if`, so the view commits only when the numbers changed.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use rune::{FrameEncoded, time};

/// Sampling cadence, matching the 4 Hz HUD in the plan.
pub(crate) const CADENCE_MS: f64 = 250.0;

/// How many recent drawn frames the percentiles cover.
const SAMPLE_CAP: usize = 240;

/// The last published HUD numbers. `enabled` says the sample was taken while
/// the HUD was on; a disabled HUD never overwrites it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct FrameStats {
    pub(crate) p50_ms: f64,
    pub(crate) p95_ms: f64,
    pub(crate) refresh_hz: f64,
    pub(crate) drops: u64,
    pub(crate) frames: u64,
    pub(crate) enabled: bool,
    /// Recent frame intervals (ms), oldest first, for the HUD graph.
    /// Fed by `on_frame_encoded` on desktop and by poll timing on Android
    /// (whose host never fires the hook).
    pub(crate) samples: std::collections::VecDeque<f64>,
    pub(crate) last_poll_now: f64,
    pub(crate) last_publish_now: f64,
}

impl FrameStats {
    /// One line for the top bar: `frame 1.23/4.56 ms · 60 Hz · 3 drops`.
    pub(crate) fn line(&self) -> String {
        if !self.enabled {
            return "frame waiting…".to_owned();
        }
        let hz = if self.refresh_hz > 0.0 {
            format!("{:.0} Hz", self.refresh_hz)
        } else {
            "— Hz".to_owned()
        };
        if self.frames == 0 {
            return format!("frame — · {hz} · {} drops", self.drops);
        }
        format!(
            "frame {:.2}/{:.2} ms · {hz} · {} drops",
            self.p50_ms, self.p95_ms, self.drops
        )
    }
}

/// Per-frame collector. CPU cost is `update_ms + encode_ms` from
/// `FrameEncoded`; drops are frames reported as `Skipped`.
pub(crate) struct HudAccumulator {
    origin: time::Instant,
    samples: VecDeque<f64>,
    last_publish_ms: Option<f64>,
    refresh_hz: f64,
    drops: u64,
    frames: u64,
}

impl Default for HudAccumulator {
    fn default() -> Self {
        Self {
            origin: time::now(),
            samples: VecDeque::with_capacity(SAMPLE_CAP),
            last_publish_ms: None,
            refresh_hz: 0.0,
            drops: 0,
            frames: 0,
        }
    }
}

impl HudAccumulator {
    /// Drops the counters for a fresh enable; the gate going off->on calls it.
    pub(crate) fn reset(&mut self) {
        self.samples.clear();
        self.last_publish_ms = None;
        self.refresh_hz = 0.0;
        self.drops = 0;
        self.frames = 0;
    }

    /// Counts one frame and returns the new stats when the cadence boundary is
    /// due. `now_ms` is monotonic milliseconds since the accumulator started.
    pub(crate) fn observe(
        &mut self,
        cpu_ms: Option<f64>,
        refresh_hz: Option<f64>,
        skipped: bool,
        now_ms: f64,
    ) -> Option<FrameStats> {
        if let Some(hz) = refresh_hz.filter(|hz| hz.is_finite() && *hz > 0.0) {
            self.refresh_hz = hz;
        }
        if skipped {
            self.drops += 1;
        } else if let Some(cpu_ms) = cpu_ms.filter(|ms| ms.is_finite() && *ms >= 0.0) {
            self.frames += 1;
            if self.samples.len() == SAMPLE_CAP {
                self.samples.pop_front();
            }
            self.samples.push_back(cpu_ms);
        }

        let due = match self.last_publish_ms {
            None => now_ms >= CADENCE_MS,
            Some(last) => now_ms - last >= CADENCE_MS,
        };
        if !due {
            return None;
        }
        self.last_publish_ms = Some(now_ms);
        let (p50_ms, p95_ms) = self.percentiles();
        Some(FrameStats {
            p50_ms,
            p95_ms,
            refresh_hz: self.refresh_hz,
            drops: self.drops,
            frames: self.frames,
            enabled: true,
            samples: self.samples.iter().rev().take(90).rev().copied().collect(),
            last_poll_now: 0.0,
            last_publish_now: 0.0,
        })
    }

    /// The `on_frame_encoded` adapter: only `Drawn` frames carry CPU timings.
    pub(crate) fn record(&mut self, frame: &FrameEncoded) -> Option<FrameStats> {
        let now_ms = frame
            .at()
            .saturating_duration_since(self.origin)
            .as_secs_f64()
            * 1000.0;
        let cpu_ms = match (frame.update_ms(), frame.encode_ms()) {
            (Some(update), Some(encode)) => Some(update + encode),
            (Some(update), None) => Some(update),
            (None, Some(encode)) => Some(encode),
            (None, None) => None,
        };
        self.observe(
            cpu_ms,
            frame.refresh_hz(),
            frame.skipped().is_some(),
            now_ms,
        )
    }

    fn percentiles(&self) -> (f64, f64) {
        if self.samples.is_empty() {
            return (0.0, 0.0);
        }
        let mut sorted: Vec<f64> = self.samples.iter().copied().collect();
        sorted.sort_by(f64::total_cmp);
        let at = |p: f64| sorted[((sorted.len() - 1) as f64 * p).round() as usize];
        (at(0.5), at(0.95))
    }
}

/// The process-wide HUD handle shared by `app` (hook + publish) and `view`
/// (enable gate). One app per process, as Rune runs it.
#[derive(Clone)]
pub(crate) struct Hud {
    enabled: Arc<AtomicBool>,
    accumulator: Arc<Mutex<HudAccumulator>>,
}

impl Hud {
    pub(crate) fn new() -> Self {
        Self {
            enabled: Arc::new(AtomicBool::new(false)),
            accumulator: Arc::new(Mutex::new(HudAccumulator::default())),
        }
    }

    pub(crate) fn enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    fn set_enabled(&self, enabled: bool) {
        let was = self.enabled.swap(enabled, Ordering::Relaxed);
        if enabled && !was {
            self.accumulator
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .reset();
        }
    }

    pub(crate) fn observe(&self, frame: &FrameEncoded) -> Option<FrameStats> {
        if !self.enabled() {
            return None;
        }
        self.accumulator
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .record(frame)
    }

    /// The gate and cadence without a `FrameEncoded`, for unit tests.
    #[cfg(test)]
    pub(crate) fn observe_sample(
        &self,
        cpu_ms: Option<f64>,
        refresh_hz: Option<f64>,
        skipped: bool,
        now_ms: f64,
    ) -> Option<FrameStats> {
        if !self.enabled() {
            return None;
        }
        self.accumulator
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .observe(cpu_ms, refresh_hz, skipped, now_ms)
    }
}

static HUD: OnceLock<Hud> = OnceLock::new();

/// Gets (or creates) the HUD handle for `app`.
pub(crate) fn install() -> Hud {
    HUD.get_or_init(Hud::new).clone()
}

/// Called by `view` with the live `perf_hud` setting. No-op in tests that
/// never call `app`, because no hook is attached there.
pub(crate) fn set_enabled(enabled: bool) {
    if let Some(hud) = HUD.get() {
        hud.set_enabled(enabled);
    }
}

/// Poll-timing sampler for hosts without `on_frame_encoded` (Android):
/// records inter-poll intervals into `stats` so the HUD graph/percentiles
/// work there too. Call once per poll with the runtime clock (`now`, seconds).
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) fn note_poll_frame(stats: &mut FrameStats, now: f64) -> bool {
    let mut recorded = false;
    if stats.last_poll_now > 0.0 {
        let dt_ms = (now - stats.last_poll_now) * 1000.0;
        // Ignore idle gaps (screen-off, long wake timers): they are not frames.
        if (1.0..100.0).contains(&dt_ms) {
            recorded = true;
            if stats.samples.len() >= 90 {
                stats.samples.pop_front();
            }
            stats.samples.push_back(dt_ms);
            stats.frames += 1;
            stats.enabled = true;
            let mut sorted: Vec<f64> = stats.samples.iter().copied().collect();
            sorted.sort_by(f64::total_cmp);
            let at = |p: f64| sorted[((sorted.len() - 1) as f64 * p).round() as usize];
            stats.p50_ms = at(0.5);
            stats.p95_ms = at(0.95);
            stats.refresh_hz = if stats.p50_ms > 0.0 {
                1000.0 / stats.p50_ms
            } else {
                0.0
            };
        }
    }
    stats.last_poll_now = now;
    recorded
}

/// Frames are pumped only for content that is actually changing (spinner,
/// animated image). The HUD is deliberately not a reason: like GPUI's
/// `on_frame_encoded`, it samples frames the app draws anyway and freezes
/// when idle, instead of manufacturing vsync ticks that burn battery and
/// measure poll intervals rather than presented frames.
/// Poll-publish cadence (seconds). Publishing on every recorded sample made
/// `poll` report changed at vsync forever while the HUD was on — a
/// self-sustaining redraw loop on an idle screen. 100 ms keeps the graph
/// lively during real activity without manufacturing frames when static.
pub(crate) const POLL_PUBLISH_SECS: f64 = 0.1;

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) fn take_poll_publish(stats: &mut FrameStats, now: f64) -> bool {
    if now - stats.last_publish_now >= POLL_PUBLISH_SECS {
        stats.last_publish_now = now;
        true
    } else {
        false
    }
}

pub(crate) fn wants_frame_pump(loading_spinner_visible: bool, animated_image_visible: bool) -> bool {
    loading_spinner_visible || animated_image_visible
}

/// `AppHandle::update_if` body: publishes only when the HUD is on and the
/// numbers actually changed.
pub(crate) fn commit(shell: &mut super::Shell, stats: FrameStats) -> bool {
    let enabled = shell.model().is_some_and(|model| {
        model
            .settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .perf_hud
    });
    if !enabled || shell.ui.frame_stats == stats {
        return false;
    }
    shell.ui.frame_stats = stats;
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_pump_only_for_spinner_or_animation() {
        assert!(!wants_frame_pump(false, false));
        assert!(wants_frame_pump(true, false));
        assert!(wants_frame_pump(false, true));
        assert!(wants_frame_pump(true, true));
    }

    #[test]
    fn poll_sampler_records_display_rate_frames() {
        let mut stats = FrameStats::default();
        assert!(!note_poll_frame(&mut stats, 1.0), "the first poll only primes");
        assert!(note_poll_frame(&mut stats, 1.0 + 1.0 / 120.0));
        assert_eq!(stats.frames, 1);
        assert!(stats.enabled);
        assert!(!note_poll_frame(&mut stats, 11.0), "an idle gap is not a frame");
        assert_eq!(stats.frames, 1);
        assert!(note_poll_frame(&mut stats, 11.0 + 1.0 / 120.0));
        assert_eq!(stats.frames, 2);

        // Publishing is throttled: committing per sample would keep the
        // host redrawing at vsync on an idle screen.
        let mut stats = FrameStats::default();
        assert!(!take_poll_publish(&mut stats, 0.05));
        assert!(take_poll_publish(&mut stats, 0.1));
        assert!(!take_poll_publish(&mut stats, 0.15));
        assert!(take_poll_publish(&mut stats, 0.2));
    }
}
