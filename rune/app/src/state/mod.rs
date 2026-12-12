//! Shell root: page router, grouped state structs and the shared constructors.

mod detail;
mod grid;
mod grid_keys;
pub(crate) mod hud;
mod search_stack;
mod settings;
pub(crate) mod shortcuts;
mod tag_menu;
pub(crate) mod tasks;
mod toast;

pub(crate) use grid::{
    BAND_ANIM_PAUSE_PT, BAND_ANIM_SETTLE_SECS, RETURN_HIGHLIGHT_ENTER_SECS,
    RETURN_HIGHLIGHT_EXIT_SECS,
};
pub(crate) use search_stack::{ContentAnim, SearchFrame};
pub(crate) use shortcuts::{CopyMenuItem, DetailShortcut, GridShortcut, grid_shortcut};
pub(crate) use leaf_ui::ToastState;

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use rune::{TextEdit, Waker};

use crate::grid::layout::{self, GridMode, GridSpec};
use crate::model::AppModel;
use crate::util::cli::PendingIntent;
use hud::FrameStats;

use detail::DetailState;
pub(crate) use detail::{
    CopyMenuState, DetailFeedback, DigitRoll, TagMenuState, TimeLabelFormat, VideoState,
    format_time_pair, time_label_format,
};
use grid::GridState;
pub(crate) use settings::AuthPhase;
use settings::SettingsState;
pub(crate) use tag_menu::{TagMenuAction, TagMenuItem};
use tasks::Tasks;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Page {
    Grid,
    Detail,
}

pub(crate) struct UiState {
    pub(crate) waker: Option<Waker>,
    pub(crate) scale: Rc<Cell<f32>>,
    /// Set by `view` from the host preference or the explicit env override.
    pub(crate) reduced_motion: Cell<bool>,
    /// Own-frame window controls reserved at the top of the detail page.
    pub(crate) chrome_leading: Cell<f32>,
    pub(crate) chrome_trailing: Cell<f32>,
    /// Titlebar band height from `ChromeInsets.height`; 0 where no custom frame draws.
    pub(crate) chrome_height: Cell<f32>,
    /// Top system inset; the grid viewport starts at the window top, so this
    /// joins `BAR_SPACE` in the tile layout instead of padding the root.
    pub(crate) safe_top: Cell<f32>,
    /// Bottom system inset kept as scrollable content padding while the grid
    /// draws under the navigation bar.
    pub(crate) safe_bottom: Cell<f32>,
    /// The one transient toast (leaf-ui `ToastState`, adapted in
    /// `toast.rs`): text toasts for copy feedback, kind-coded toasts for
    /// video double-tap feedback. The sequence counter lives in the
    /// state and persists across toasts.
    pub(crate) toast: ToastState<DetailFeedback>,
    /// Last 4 Hz frame sample; drawn only while `settings.perf_hud` is on.
    pub(crate) frame_stats: FrameStats,
    pub(crate) now: f64,
    pub(crate) last_now: f64,
    /// Set by the first `on_ready`; startup work runs once, after frame 1.
    pub(crate) started: bool,
}

impl Default for UiState {
    fn default() -> Self {
        Self {
            waker: None,
            scale: Rc::new(Cell::new(1.0)),
            reduced_motion: Cell::new(false),
            chrome_leading: Cell::new(0.0),
            chrome_trailing: Cell::new(0.0),
            chrome_height: Cell::new(0.0),
            safe_top: Cell::new(0.0),
            safe_bottom: Cell::new(0.0),
            toast: ToastState::new(),
            frame_stats: FrameStats::default(),
            now: 0.0,
            last_now: 0.0,
            started: false,
        }
    }
}

pub struct Shell {
    pub(crate) model: Result<Arc<AppModel>, String>,
    /// Open-at-spot startup intent still owed (`--search`, `--open`,
    /// `--settings`): seeded from the CLI install, consumed by
    /// `on_ready` and by the first successful search page in `poll`.
    pub(crate) startup: PendingIntent,
    pub(crate) page: Page,
    pub(crate) query: TextEdit,
    /// Searches pushed below the live one (tag taps), oldest at the
    /// bottom; the live model's state is always the top frame. See
    /// `search_stack`.
    pub(crate) search_stack: Vec<SearchFrame>,
    pub(crate) grid: GridState,
    pub(crate) detail: DetailState,
    pub(crate) settings: SettingsState,
    pub(crate) tasks: Tasks,
    /// Clipboard copies with honest sizes (leaf-pasteboard); its worker
    /// settles from `poll_pasteboard` in `shortcuts.rs`.
    pub(crate) pasteboard: leaf_pasteboard::Pasteboard<Shell>,
    /// A copy-menu file row the user chose before the file was downloaded:
    /// `poll_pending_copy` (in `shortcuts.rs`) watches the joined
    /// registry entry and dispatches the pasteboard copy when it lands.
    /// Lives on the shell (not detail state) so closing detail, paging
    /// away or reopening the same post never drops it; the download itself
    /// lives in the model registry either way.
    pub(crate) pending_copy: Option<shortcuts::PendingCopy>,
    /// Last quantized state-log key emitted by `poll` (see
    /// `util::env::state_log`); 0 = nothing emitted yet.
    pub(crate) state_log_key: u64,
    pub(crate) ui: UiState,
}

impl Shell {
    pub fn new() -> Self {
        Self::with_model(AppModel::new().map(Arc::new))
    }

    pub(crate) fn with_model(model: Result<Arc<AppModel>, String>) -> Self {
        Self::with_model_and_startup(
            model,
            PendingIntent::from(&crate::util::cli::startup_intent()),
        )
    }

    pub(crate) fn with_model_and_startup(
        model: Result<Arc<AppModel>, String>,
        startup: PendingIntent,
    ) -> Self {
        let (query, mode, spec) = match &model {
            Ok(model) => {
                let settings = model
                    .settings
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                let mode = if settings.grid_layout == "justified" {
                    GridMode::Justified
                } else {
                    GridMode::Waterfall
                };
                let mut spec = GridSpec::from_settings(
                    settings.waterfall_tile_width as f32,
                    settings.justified_row_height as f32,
                    0.0,
                );
                // The grid scrolls under a floating, centred search capsule; the first row
                // starts below it. `on_layout` adds the top safe inset once it is known.
                spec.top_inset = layout::BAR_SPACE + layout::TOP_MARGIN;
                (settings.query, mode, spec)
            }
            Err(_) => (String::new(), GridMode::Waterfall, GridSpec::default()),
        };
        let drag_scroll = settings::settings_drag_scroll(&model);
        let thumb_fade = settings::settings_thumb_fade(&model);
        let animate_thumbs = settings::settings_animate_thumbs(&model);
        let prefetch_thumbs = settings::settings_prefetch_thumbs(&model);
        let tile_overlays = settings::settings_tile_overlays(&model);
        let rounded_tiles = settings::settings_rounded_tiles(&model);
        let query_edit = TextEdit::new(&query);
        Self {
            model,
            startup,
            page: Page::Grid,
            query: query_edit,
            search_stack: Vec::new(),
            grid: GridState::new(
                spec,
                mode,
                query,
                drag_scroll,
                thumb_fade,
                animate_thumbs,
                prefetch_thumbs,
                tile_overlays,
                rounded_tiles,
            ),
            detail: DetailState::default(),
            settings: SettingsState::default(),
            tasks: Tasks::default(),
            pasteboard: leaf_pasteboard::Pasteboard::default(),
            pending_copy: None,
            state_log_key: 0,
            ui: UiState::default(),
        }
    }

    pub(crate) fn model(&self) -> Option<&Arc<AppModel>> {
        self.model.as_ref().ok()
    }

    pub(crate) fn post_count(&self) -> usize {
        self.model().map(|model| model.post_count()).unwrap_or(0)
    }
}
