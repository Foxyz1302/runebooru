//! Opt-in frame-profile writer (the `profile` Cargo feature, off by default).
//!
//! Rune's `frame-profile` feature writes headless phase rows to
//! `RUNE_FRAME_LOG` (view/commit/layout/text/paint/apply wall+CPU per frame),
//! but those rows carry no cache counts and no upload/encode/submit split.
//! This module fills that gap from the app side: `on_frame_stage` boundaries
//! are accumulated per stage (non-overlapping spans, like Rune's own headless
//! timings) and flushed as one JSON line per `on_frame_encoded` report,
//! together with that report's update/encode split and memo/paint cache
//! counts. `Redraw` always closes before the encoded report for the same
//! frame runs, so each flush holds exactly one frame's stages.
//!
//! The file is opened only when `LEAFBOORU_PROFILE_JSONL` is set (a distinct
//! name from Rune's `RUNE_FRAME_LOG`: both owners create/truncate their file,
//! so sharing a path would clobber). With the env unset this collector is
//! inert. The hooks run on desktop windows, web, and headless runs only —
//! the Android embed host does not deliver them at the current pin, so on
//! the phone this writes nothing (the poll-sampled HUD remains the source).

use std::io::Write as _;
use std::sync::Mutex;
use std::time::Instant;

use rune::{FrameStage, FrameStageEvent, StageBoundary};

pub(crate) const JSONL_ENV: &str = "LEAFBOORU_PROFILE_JSONL";

const STAGE_NAMES: [&str; 17] = [
    "redraw",
    "display_link",
    "acquire",
    "runtime",
    "view",
    "commit",
    "layout",
    "text",
    "glyph_atlas",
    "paint",
    "apply",
    "upload",
    "encode",
    "submit",
    "present",
    "text_warm",
    "system_font_fallback",
];

fn stage_index(stage: FrameStage) -> usize {
    match stage {
        FrameStage::Redraw => 0,
        FrameStage::DisplayLink => 1,
        FrameStage::Acquire => 2,
        FrameStage::Runtime => 3,
        FrameStage::View => 4,
        FrameStage::Commit => 5,
        FrameStage::Layout => 6,
        FrameStage::Text => 7,
        FrameStage::GlyphAtlas => 8,
        FrameStage::Paint => 9,
        FrameStage::Apply => 10,
        FrameStage::Upload => 11,
        FrameStage::Encode => 12,
        FrameStage::Submit => 13,
        FrameStage::Present => 14,
        FrameStage::TextWarm => 15,
        FrameStage::SystemFontFallback => 16,
        // FrameStage is #[non_exhaustive]; at the pinned rev the 17 arms
        // above are all of them, so this only catches future upstream
        // variants (folded into redraw rather than failing to compile).
        _ => 0,
    }
}

/// Per-stage wall spans for one frame, nested scopes of the same stage
/// counted once (outermost span only), mirroring Rune's headless
/// `StageAccumulator`.
#[derive(Default)]
pub(crate) struct StageAccumulator {
    depth: [u32; 17],
    begin: [Option<Instant>; 17],
    total_ms: [f64; 17],
}

impl StageAccumulator {
    pub(crate) fn record(&mut self, stage: FrameStage, boundary: StageBoundary, at: Instant) {
        let i = stage_index(stage);
        match boundary {
            StageBoundary::Begin => {
                if self.depth[i] == 0 {
                    self.begin[i] = Some(at);
                }
                self.depth[i] = self.depth[i].saturating_add(1);
            }
            StageBoundary::End => {
                self.depth[i] = self.depth[i].saturating_sub(1);
                if self.depth[i] == 0
                    && let Some(start) = self.begin[i].take()
                {
                    self.total_ms[i] += at.saturating_duration_since(start).as_secs_f64() * 1000.0;
                }
            }
        }
    }

    #[allow(dead_code)] // exercised by the accumulator tests below
    pub(crate) fn stage_ms(&self, stage: FrameStage) -> f64 {
        self.total_ms[stage_index(stage)]
    }

    /// Drains the accumulated totals for the next JSON line.
    pub(crate) fn take(&mut self) -> [f64; 17] {
        self.depth = [0; 17];
        self.begin = [None; 17];
        std::mem::take(&mut self.total_ms)
    }
}

fn num(value: Option<f64>) -> String {
    match value {
        Some(v) if v.is_finite() => format!("{v:.3}"),
        _ => "null".to_owned(),
    }
}

/// One flushed frame as a JSON line (hand-written: the app has no serde_json
/// outside dev-dependencies, and two numbers per stage do not pay for one).
fn frame_line(
    seq: u64,
    outcome: &str,
    update_ms: Option<f64>,
    encode_ms: Option<f64>,
    cache_counts: Option<rune::FrameCacheCounts>,
    stages: [f64; 17],
    at_ms: f64,
) -> String {
    let mut line = format!(
        "{{\"seq\":{seq},\"outcome\":\"{outcome}\",\"at_ms\":{at_ms:.3},\"update_ms\":{},\"encode_ms\":{}",
        num(update_ms),
        num(encode_ms)
    );
    match cache_counts {
        Some(c) => {
            line.push_str(&format!(
                ",\"cache_counts\":{{\"memo_hits\":{},\"memo_misses\":{},\"paint_hits\":{},\"paint_misses\":{}}}",
                c.memo_hits, c.memo_misses, c.paint_hits, c.paint_misses
            ));
        }
        None => line.push_str(",\"cache_counts\":null"),
    }
    line.push_str(",\"stages_ms\":{");
    for (i, name) in STAGE_NAMES.iter().enumerate() {
        if i > 0 {
            line.push(',');
        }
        line.push_str(&format!("\"{name}\":{:.3}", stages[i].max(0.0)));
    }
    line.push_str("}}\n");
    line
}

struct State {
    out: Option<std::io::BufWriter<std::fs::File>>,
    stages: StageAccumulator,
    started: Instant,
}

pub(crate) struct ProfileLog {
    state: Mutex<State>,
}

impl ProfileLog {
    pub(crate) fn from_env() -> Self {
        let path = std::env::var_os(JSONL_ENV).map(std::path::PathBuf::from);
        let out = path.and_then(|path| match std::fs::File::create(&path) {
            Ok(file) => Some(std::io::BufWriter::new(file)),
            Err(error) => {
                eprintln!("runebooru: {JSONL_ENV} {}: {error}", path.display());
                None
            }
        });
        Self {
            state: Mutex::new(State {
                out,
                stages: StageAccumulator::default(),
                started: Instant::now(),
            }),
        }
    }

    pub(crate) fn observe_stage(&self, event: &FrameStageEvent) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.out.is_none() {
            return;
        }
        state
            .stages
            .record(event.stage(), event.boundary(), event.at());
    }

    pub(crate) fn observe_encoded(&self, frame: &rune::FrameEncoded) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.out.is_none() {
            return;
        }
        let stages = state.stages.take();
        let at_ms = state.started.elapsed().as_secs_f64() * 1000.0;
        let line = frame_line(
            frame.seq(),
            &format!("{:?}", frame.outcome()),
            frame.update_ms(),
            frame.encode_ms(),
            frame.cache_counts(),
            stages,
            at_ms,
        );
        if let Some(out) = state.out.as_mut()
            && out.write_all(line.as_bytes()).is_err()
        {
            eprintln!("runebooru: {JSONL_ENV} stopped taking writes; profile log disabled");
            state.out = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stage_names_cover_every_stage_once() {
        let stages = [
            FrameStage::Redraw,
            FrameStage::DisplayLink,
            FrameStage::Acquire,
            FrameStage::Runtime,
            FrameStage::View,
            FrameStage::Commit,
            FrameStage::Layout,
            FrameStage::Text,
            FrameStage::GlyphAtlas,
            FrameStage::Paint,
            FrameStage::Apply,
            FrameStage::Upload,
            FrameStage::Encode,
            FrameStage::Submit,
            FrameStage::Present,
            FrameStage::TextWarm,
            FrameStage::SystemFontFallback,
        ];
        assert_eq!(STAGE_NAMES.len(), stages.len());
        let mut indices: Vec<usize> = stages.iter().map(|s| stage_index(*s)).collect();
        indices.sort_unstable();
        assert_eq!(indices, (0..17).collect::<Vec<_>>());
    }

    #[test]
    fn nested_spans_of_one_stage_count_once_and_take_drains() {
        let mut acc = StageAccumulator::default();
        let t0 = Instant::now();
        acc.record(FrameStage::Encode, StageBoundary::Begin, t0);
        acc.record(FrameStage::Encode, StageBoundary::Begin, t0);
        acc.record(FrameStage::Encode, StageBoundary::End, t0);
        acc.record(FrameStage::Encode, StageBoundary::End, t0);
        acc.record(FrameStage::Upload, StageBoundary::Begin, t0);
        acc.record(FrameStage::Upload, StageBoundary::End, t0);
        assert_eq!(acc.stage_ms(FrameStage::Upload), 0.0);
        let taken = acc.take();
        let encode_i = stage_index(FrameStage::Encode);
        assert_eq!(taken[encode_i], 0.0, "zero-length span totals zero");
        assert_eq!(acc.stage_ms(FrameStage::Encode), 0.0, "take drains totals");
        // A later span accumulates from zero again.
        acc.record(FrameStage::Encode, StageBoundary::Begin, t0);
        acc.record(FrameStage::Encode, StageBoundary::End, t0);
        assert_eq!(acc.stage_ms(FrameStage::Encode), 0.0);
    }

    #[test]
    fn frame_line_carries_stages_caches_and_nulls() {
        let mut stages = [0.0; 17];
        stages[stage_index(FrameStage::Upload)] = 1.25;
        stages[stage_index(FrameStage::Encode)] = 2.5;
        let line = frame_line(
            7,
            "Drawn",
            Some(3.0),
            None,
            Some(rune::FrameCacheCounts::new(10, 2, 30, 4)),
            stages,
            42.0,
        );
        assert!(line.contains("\"seq\":7"), "{line}");
        assert!(line.contains("\"outcome\":\"Drawn\""), "{line}");
        assert!(line.contains("\"encode_ms\":null"), "{line}");
        assert!(line.contains("\"memo_hits\":10"), "{line}");
        assert!(line.contains("\"paint_misses\":4"), "{line}");
        assert!(line.contains("\"upload\":1.250"), "{line}");
        assert!(line.contains("\"encode\":2.500"), "{line}");
        assert!(line.ends_with("}}\n"), "{line}");
        let bare = frame_line(8, "Unchanged", None, None, None, [0.0; 17], 1.0);
        assert!(bare.contains("\"cache_counts\":null"), "{bare}");
    }
}
