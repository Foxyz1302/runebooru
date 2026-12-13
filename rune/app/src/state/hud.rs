//! Frame-time HUD: a 4 Hz sampler over `App::on_frame_encoded`.
//!
//! The hook runs every frame on the UI thread. While the HUD is off it only
//! loads the enabled gate; while on, it records a per-frame sample and
//! publishes at most every [`CADENCE_MS`]. Publishing goes through
//! `AppHandle::update_if`, so the view commits only when the numbers changed.
//! Desktop samples are CPU cost (`update_ms + encode_ms`); Android samples
//! are intervals between successive `Drawn` commits, from the encoded
//! report's `at` stamp (the host stamps it right after the Submit stage, so
//! it stays per-frame even when present is offloaded to a worker). Android
//! keeps the interval display its old poll sampler had; only the source
//! changed — poll ticks also fire for unchanged/timer steps that commit
//! nothing, which aliased into sub-vsync readings.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use rune::{FrameEncoded, FrameOutcome, time};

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
    /// Recent per-frame samples (ms), oldest first, for the HUD graph:
    /// CPU cost on desktop, Drawn-commit intervals on Android.
    pub(crate) samples: std::collections::VecDeque<f64>,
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
    /// Last `Drawn` commit stamp (ms since `origin`), Android intervals.
    last_commit_ms: Option<f64>,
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
            last_commit_ms: None,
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
        self.last_commit_ms = None;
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

    /// One commit-stamp sample for Android: the interval since the previous
    /// `Drawn` commit, in the same 1-100 ms acceptance window the retired
    /// poll sampler used (sub-ms same-tick redraws and idle gaps are not
    /// frames). Only `Drawn` stamps advance the chain; `Unchanged` reports
    /// commit nothing, so the next interval still spans commit to commit.
    pub(crate) fn observe_commit(
        &mut self,
        at_ms: f64,
        refresh_hz: Option<f64>,
        drawn: bool,
        skipped: bool,
        now_ms: f64,
    ) -> Option<FrameStats> {
        let sample = if drawn && !skipped {
            let dt_ms = self.last_commit_ms.map(|last| at_ms - last);
            self.last_commit_ms = Some(at_ms);
            dt_ms.filter(|dt| (1.0..100.0).contains(dt))
        } else {
            None
        };
        self.observe(sample, refresh_hz, skipped, now_ms)
    }

    /// The `on_frame_encoded` interval adapter (Android): `at` is the
    /// commit stamp the host takes right after the Submit stage (on
    /// handoff when a PresentWorker takes the present), once per `Drawn`
    /// frame. It is a commit time, not a scanout time — Android has no
    /// scanout clock — so the HUD keeps showing inter-frame intervals.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub(crate) fn record_interval(&mut self, frame: &FrameEncoded) -> Option<FrameStats> {
        let now_ms = frame
            .at()
            .saturating_duration_since(self.origin)
            .as_secs_f64()
            * 1000.0;
        self.observe_commit(
            now_ms,
            frame.refresh_hz(),
            frame.outcome() == FrameOutcome::Drawn,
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

    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub(crate) fn observe_interval(&self, frame: &FrameEncoded) -> Option<FrameStats> {
        if !self.enabled() {
            return None;
        }
        self.accumulator
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .record_interval(frame)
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

    /// The gate and interval chain without a `FrameEncoded`, for unit tests.
    #[cfg(test)]
    pub(crate) fn observe_interval_sample(
        &self,
        at_ms: f64,
        refresh_hz: Option<f64>,
        drawn: bool,
        skipped: bool,
        now_ms: f64,
    ) -> Option<FrameStats> {
        if !self.enabled() {
            return None;
        }
        self.accumulator
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .observe_commit(at_ms, refresh_hz, drawn, skipped, now_ms)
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

/// Frames are pumped only for content that is actually changing (spinner,
/// animated image). The HUD is deliberately not a reason: like GPUI's
/// `on_frame_encoded`, it samples frames the app draws anyway and freezes
/// when idle, instead of manufacturing vsync ticks that burn battery and
/// measure poll intervals rather than presented frames. Publishing stays on
/// the accumulator's 250 ms cadence on every platform, so a per-frame hook
/// never commits per frame.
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
    fn commit_intervals_record_display_rate_frames() {
        // Synthetic Drawn commit stamps at 120 Hz: the first only primes,
        // each later one records one interval, and publishing stays on the
        // 250 ms cadence (no per-frame commit).
        let mut acc = HudAccumulator::default();
        let step = 1000.0 / 120.0;
        for i in 0..30u64 {
            let at = i as f64 * step;
            let stats = acc.observe_commit(at, Some(120.0), true, false, at);
            if at < 250.0 {
                assert_eq!(stats, None, "no publish before the cadence at {at}");
            }
        }
        let stats = acc
            .observe_commit(30.0 * step, Some(120.0), true, false, 30.0 * step)
            .expect("the 250 ms boundary publishes");
        assert_eq!(stats.frames, 30);
        assert_eq!(stats.drops, 0);
        assert_eq!(stats.refresh_hz, 120.0);
        assert!(stats.enabled);
        assert!((stats.p50_ms - step).abs() < 1e-9, "p50 {}", stats.p50_ms);
        assert!((stats.p95_ms - step).abs() < 1e-9, "p95 {}", stats.p95_ms);
        assert_eq!(stats.samples.len(), 30);
        assert!(
            stats.samples.iter().all(|v| (v - step).abs() < 1e-9),
            "graph samples are the commit intervals: {:?}",
            stats.samples
        );
        assert_eq!(
            stats.line(),
            "frame 8.33/8.33 ms · 120 Hz · 0 drops",
            "text keeps the poll-era interval format, with the host rate"
        );
    }

    #[test]
    fn commit_intervals_reject_bursts_gaps_and_non_drawn() {
        let mut acc = HudAccumulator::default();
        // Prime, then a sub-ms same-tick redraw is not a frame.
        assert_eq!(acc.observe_commit(0.0, Some(120.0), true, false, 0.0), None);
        assert_eq!(acc.observe_commit(0.5, Some(120.0), true, false, 0.5), None);
        // An Unchanged report commits nothing and must not move the chain:
        // the next Drawn interval still spans from the last commit.
        assert_eq!(acc.observe_commit(4.0, Some(120.0), false, false, 4.0), None);
        assert_eq!(
            acc.observe_commit(0.5 + 1000.0 / 120.0, Some(120.0), true, false, 9.0),
            None
        );
        // A Skipped report counts a drop and records no interval.
        assert_eq!(
            acc.observe_commit(20.0, Some(120.0), false, true, 20.0),
            None
        );
        // Life after a 500 ms idle gap: the gap itself records nothing, and
        // the cadence publishes the one interval recorded so far.
        let stats = acc
            .observe_commit(520.0, Some(120.0), true, false, 520.0)
            .expect("cadence publishes after the gap");
        assert_eq!(stats.frames, 1, "the burst and the gap recorded nothing");
        assert_eq!(stats.drops, 1);
        assert!((stats.p50_ms - 1000.0 / 120.0).abs() < 1e-9);
        assert_eq!(
            acc.observe_commit(520.0 + 1000.0 / 60.0, Some(120.0), true, false, 540.0),
            None,
            "next publish waits for the cadence"
        );
        assert_eq!(
            acc.observe_commit(520.0 + 1000.0 / 60.0 + 1000.0 / 120.0, Some(120.0), true, false, 545.0),
            None
        );
        let stats = acc
            .observe_commit(560.0, Some(120.0), false, false, 780.0)
            .expect("the next boundary publishes the 60 Hz interval too");
        assert_eq!(stats.frames, 3);
        assert_eq!(stats.drops, 1);
        assert!((stats.p50_ms - 1000.0 / 120.0).abs() < 1e-9);
        assert!((stats.p95_ms - 1000.0 / 60.0).abs() < 1e-9);

        // Reset (HUD re-enable) drops the chain: the first commit only
        // primes, so the publish it triggers carries no interval yet.
        acc.reset();
        let stats = acc
            .observe_commit(600.0, Some(120.0), true, false, 600.0)
            .expect("first cadence after reset publishes");
        assert_eq!(stats.frames, 0);
        assert_eq!(
            acc.observe_commit(605.0, Some(120.0), true, false, 605.0),
            None,
            "inside the post-reset cadence"
        );
        assert_eq!(
            acc.observe_commit(610.0, Some(120.0), true, false, 610.0),
            None
        );
        let stats = acc
            .observe_commit(615.0, Some(120.0), false, false, 855.0)
            .expect("cadence publishes the post-reset intervals");
        assert_eq!(stats.frames, 2);
        assert_eq!(stats.p50_ms, 5.0);
    }

    #[test]
    fn interval_gate_drops_samples_while_disabled() {
        let hud = Hud::new();
        assert_eq!(
            hud.observe_interval_sample(0.0, Some(120.0), true, false, 0.0),
            None
        );
        hud.set_enabled(true);
        assert_eq!(
            hud.observe_interval_sample(0.0, Some(120.0), true, false, 0.0),
            None,
            "the priming commit records no interval"
        );
        let stats = hud
            .observe_interval_sample(250.0, Some(120.0), true, false, 250.0)
            .expect("the cadence publishes once enabled");
        assert_eq!(stats.frames, 0, "a 250 ms gap is outside the window");
        assert_eq!(stats.refresh_hz, 120.0);
    }
}
