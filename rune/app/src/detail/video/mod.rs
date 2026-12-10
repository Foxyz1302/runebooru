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
