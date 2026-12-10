//! Android host bridge for the zero-copy video path.
//!
//! The host creates an `ImageReader` at the video render size and hands its
//! `Surface` to mpv as `wid`. Kotlin delivers each `Image` here; Rust retains
//! the `AHardwareBuffer`, attaches the producer `sync_file`, and pushes it into
//! Rune's `NativeSurface`. The image is closed only after Rune's GPU copy
//! completes, so the reader pool recycles without a CPU readback.

#![cfg(target_os = "android")]

use std::ffi::c_void;
use std::os::fd::{FromRawFd, OwnedFd};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use jni::objects::{GlobalRef, JObject, JValueGen};
use jni::sys::{jint, jlong, jobject};
use jni::{JNIEnv, JavaVM};
use rune::NativeSurface;
use rune::native_surface::android::HardwareBuffer;

unsafe extern "C" {
    fn av_jni_set_java_vm(vm: *mut c_void, log_ctx: *mut c_void) -> i32;
}

type AhbFromHardwareBuffer = unsafe extern "C" fn(*mut jni::sys::JNIEnv, jobject) -> *mut c_void;

static AHB_FROM: OnceLock<Option<AhbFromHardwareBuffer>> = OnceLock::new();
static NEXT_FRAME: AtomicU64 = AtomicU64::new(1);
static FRAME_LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn ahb_loader() -> Option<AhbFromHardwareBuffer> {
    *AHB_FROM.get_or_init(|| {
        // SAFETY: libandroid.so is a platform library; the handle is kept for
        // the process lifetime so the function pointer stays valid.
        let handle = unsafe {
            libc::dlopen(
                c"libandroid.so".as_ptr(),
                libc::RTLD_NOW | libc::RTLD_LOCAL,
            )
        };
        if handle.is_null() {
            return None;
        }
        // SAFETY: the symbol name is NUL-terminated and present on API 26+.
        let symbol = unsafe {
            libc::dlsym(
                handle,
                c"AHardwareBuffer_fromHardwareBuffer".as_ptr(),
            )
        };
        if symbol.is_null() {
            return None;
        }
        // SAFETY: the NDK signature is `AHardwareBuffer*(JNIEnv*, jobject)`.
        Some(unsafe {
            std::mem::transmute::<*mut c_void, AhbFromHardwareBuffer>(symbol)
        })
    })
}

pub struct SurfaceInfo {
    /// `(intptr_t) global_ref`; mpv's `--wid`.
    pub wid: i64,
    /// Requested buffer size in physical pixels.
    pub width: u32,
    pub height: u32,
    /// Changes whenever the host replaces or drops the Surface.
    pub generation: u64,
}

struct Host {
    vm: Option<Arc<JavaVM>>,
    activity: Option<GlobalRef>,
    surface: Option<HostSurface>,
    /// Global refs mpv may still hold after a reader replacement.
    retired: Vec<GlobalRef>,
    generation: u64,
    sink: Option<Sink>,
}

struct Sink {
    generation: u64,
    surface: NativeSurface,
}

struct HostSurface {
    global: GlobalRef,
    width: u32,
    height: u32,
}

// JNI global references are valid from any attached thread. The wrapper is
// only moved into Rune's release callback, which attaches before closing.
struct SendGlobalRef(GlobalRef);
unsafe impl Send for SendGlobalRef {}

static HOST: Mutex<Option<Host>> = Mutex::new(None);

fn host() -> MutexGuard<'static, Option<Host>> {
    HOST.lock().unwrap_or_else(|e| e.into_inner())
}

fn host_mut() -> MutexGuard<'static, Option<Host>> {
    let mut slot = host();
    if slot.is_none() {
        *slot = Some(Host {
            vm: None,
            activity: None,
            surface: None,
            retired: Vec::new(),
            generation: 0,
            sink: None,
        });
    }
    slot
}

fn install_host(env: &mut JNIEnv, activity: &JObject) {
    let vm = env.get_java_vm().ok().map(Arc::new);
    let activity_ref = env.new_global_ref(activity).ok();
    let mut slot = host_mut();
    let Some(host) = slot.as_mut() else {
        return;
    };
    if host.vm.is_none() {
        host.vm = vm;
        if let Some(vm) = &host.vm {
            // SAFETY: FFmpeg's Android window/MediaCodec paths need the JVM;
            // libmpv re-exports this symbol for embedders.
            unsafe {
                av_jni_set_java_vm(vm.get_java_vm_pointer().cast(), std::ptr::null_mut());
            }
        }
    }
    if host.activity.is_none() {
        host.activity = activity_ref;
    }
}

/// The current Surface and the size mpv should render at.
pub fn surface() -> Option<SurfaceInfo> {
    let host = host();
    let host = host.as_ref()?;
    let surface = host.surface.as_ref()?;
    Some(SurfaceInfo {
        wid: surface.global.as_obj().as_raw() as i64,
        width: surface.width,
        height: surface.height,
        generation: host.generation,
    })
}

/// The Surface for a specific host generation.
pub fn surface_for(generation: u64) -> Option<SurfaceInfo> {
    let host = host();
    if host.as_ref()?.generation != generation {
        return None;
    }
    let surface = host.as_ref()?.surface.as_ref()?;
    Some(SurfaceInfo {
        wid: surface.global.as_obj().as_raw() as i64,
        width: surface.width,
        height: surface.height,
        generation,
    })
}

/// Create an `ImageReader` at `width × height` and publish its Surface.
pub fn prepare(width: u32, height: u32) -> Option<u64> {
    let (vm, activity) = {
        let host = host();
        let host = host.as_ref()?;
        (host.vm.clone()?, host.activity.clone()?)
    };
    let width = width.max(2);
    let height = height.max(2);
    let mut env = vm.attach_current_thread().ok()?;
    let answer = env.call_method(
        &activity,
        "prepareVideoSurface",
        "(II)J",
        &[
            jint::from(width.min(i32::MAX as u32) as i32).into(),
            jint::from(height.min(i32::MAX as u32) as i32).into(),
        ],
    );
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
        return None;
    }
    let generation = answer.ok()?.j().ok()?;
    (generation > 0).then_some(generation as u64)
}

/// Register the Rune surface that receives frames for `generation`.
pub fn attach(generation: u64, surface: NativeSurface) {
    let mut host = host_mut();
    if let Some(host) = host.as_mut()
        && host.generation == generation
    {
        host.sink = Some(Sink {
            generation,
            surface,
        });
    }
}

/// Total frames pushed into Rune surfaces since process start (diagnostics).
pub fn pushed_frames() -> u64 {
    NEXT_FRAME.load(Ordering::Relaxed)
}

fn call_activity_void(name: &str, sig: &str, args: &[JValueGen<&JObject>]) {
    let (vm, activity) = {
        let host = host();
        let Some(host) = host.as_ref() else {
            return;
        };
        (host.vm.clone(), host.activity.clone())
    };
    let (Some(vm), Some(activity)) = (vm, activity) else {
        return;
    };
    let Ok(mut env) = vm.attach_current_thread() else {
        return;
    };
    let _ = env.call_method(&activity, name, sig, args);
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
}

/// Hide or show the system bars (immersive detail view).
pub fn set_immersive(immersive: bool) {
    call_activity_void("setVideoImmersive", "(Z)V", &[immersive.into()]);
}

/// Lock activity orientation (`mode` is an `ActivityInfo` orientation value;
/// -1 = unspecified).
pub fn set_orientation(mode: i32) {
    call_activity_void(
        "setVideoOrientation",
        "(I)V",
        &[jint::from(mode).into()],
    );
}

/// Stop delivering frames for `generation`.
pub fn detach(generation: u64) {
    let mut host = host_mut();
    if let Some(host) = host.as_mut()
        && host.sink.as_ref().is_some_and(|sink| sink.generation == generation)
    {
        host.sink = None;
    }
}

/// Close the reader and retire the Surface if it is still current.
pub fn release(generation: u64) {
    let (vm, activity) = {
        let mut host = host_mut();
        let Some(host) = host.as_mut() else {
            return;
        };
        if host.sink.as_ref().is_some_and(|sink| sink.generation == generation) {
            host.sink = None;
        }
        (host.vm.clone(), host.activity.clone())
    };
    let (Some(vm), Some(activity)) = (vm, activity) else {
        return;
    };
    let Ok(mut env) = vm.attach_current_thread() else {
        return;
    };
    let _ = env.call_method(
        &activity,
        "releaseVideoSurface",
        "(J)V",
        &[jlong::from(generation as i64).into()],
    );
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
}

fn close_image(env: &mut JNIEnv, image: &JObject) {
    let _ = env.call_method(image, "close", "()V", &[]);
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
}

fn close_fd(fd: jint) {
    if fd >= 0 {
        // SAFETY: the descriptor is owned by this call and not used again.
        drop(unsafe { OwnedFd::from_raw_fd(fd) });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_foxyz_leafbooru_rune_LeafbooruActivity_nativeHost(
    mut env: JNIEnv,
    activity: JObject,
) {
    install_host(&mut env, &activity);
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_foxyz_leafbooru_rune_LeafbooruActivity_nativeVideoSurface(
    mut env: JNIEnv,
    activity: JObject,
    surface: JObject,
    width: jint,
    height: jint,
) -> jlong {
    install_host(&mut env, &activity);
    let mut slot = host_mut();
    let Some(host) = slot.as_mut() else {
        return 0;
    };
    let generation = host.generation.wrapping_add(1);
    host.generation = generation;
    if surface.as_raw().is_null() {
        if let Some(old) = host.surface.take() {
            host.retired.push(old.global);
        }
        return generation as jlong;
    }
    let Ok(global) = env.new_global_ref(&surface) else {
        return generation as jlong;
    };
    // mpv may still hold the previous jobject while it tears the old VO down;
    // retain it instead of deleting a JNI ref under the VO thread.
    if let Some(old) = host.surface.replace(HostSurface {
        global,
        width: width.max(1) as u32,
        height: height.max(1) as u32,
    }) {
        host.retired.push(old.global);
    }
    generation as jlong
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_foxyz_leafbooru_rune_LeafbooruActivity_nativeVideoFrame(
    mut env: JNIEnv,
    _activity: JObject,
    generation: jlong,
    image: JObject,
    buffer: JObject,
    fence_fd: jint,
) {
    let generation = generation.max(0) as u64;
    let sink = {
        let host = host();
        let Some(host) = host.as_ref() else {
            close_fd(fence_fd);
            close_image(&mut env, &image);
            return;
        };
        if host.generation != generation {
            close_fd(fence_fd);
            close_image(&mut env, &image);
            return;
        }
        host.sink
            .as_ref()
            .filter(|sink| sink.generation == generation)
            .map(|sink| sink.surface.clone())
    };
    let Some(sink) = sink else {
        close_fd(fence_fd);
        close_image(&mut env, &image);
        return;
    };
    let Some(load) = ahb_loader() else {
        close_fd(fence_fd);
        close_image(&mut env, &image);
        return;
    };
    // SAFETY: `buffer` is the live HardwareBuffer owned by `image`; the
    // returned pointer stays valid while the image is open.
    let raw = unsafe { load(env.get_raw(), buffer.as_raw()) };
    if raw.is_null() {
        close_fd(fence_fd);
        close_image(&mut env, &image);
        return;
    }
    // SAFETY: `raw` is live for the duration of `image`, and `from_raw`
    // retains its own reference before this call returns.
    let mut frame = match unsafe { HardwareBuffer::from_raw(raw) } {
        Ok(frame) => frame,
        Err(error) => {
            eprintln!("video AHB import failed: {error}");
            close_fd(fence_fd);
            close_image(&mut env, &image);
            return;
        }
    };
    if !FRAME_LOGGED.swap(true, Ordering::Relaxed) {
        eprintln!(
            "video AHB {:?} format {} usage {} caps {:?}",
            frame.size(),
            frame.ahb_format(),
            frame.desc().usage,
            rune::native_surface::android::import_capabilities()
        );
    }
    let vm = env.get_java_vm().ok().map(Arc::new);
    let global = env.new_global_ref(&image).ok();
    let (Some(vm), Some(image)) = (vm, global) else {
        close_fd(fence_fd);
        close_image(&mut env, &image);
        return;
    };
    let image = SendGlobalRef(image);
    frame = frame.on_release(move || {
        if let Ok(mut env) = vm.attach_current_thread() {
            close_image(&mut env, &image.0);
            drop(image);
        }
    });
    if fence_fd >= 0 {
        // SAFETY: Kotlin detaches the sync_file fd and transfers ownership.
        frame = frame.acquire_fence(unsafe { OwnedFd::from_raw_fd(fence_fd) });
    }
    let id = NEXT_FRAME.fetch_add(1, Ordering::Relaxed);
    if let Err(error) = sink.push_hardware_buffer(frame, id) {
        eprintln!("video AHB push failed: {error}");
    }
}

#[used]
static KEEP_HOST: extern "system" fn(JNIEnv, JObject) =
    Java_dev_foxyz_leafbooru_rune_LeafbooruActivity_nativeHost;

#[used]
static KEEP_SURFACE: extern "system" fn(JNIEnv, JObject, JObject, jint, jint) -> jlong =
    Java_dev_foxyz_leafbooru_rune_LeafbooruActivity_nativeVideoSurface;

#[used]
static KEEP_FRAME: extern "system" fn(JNIEnv, JObject, jlong, JObject, JObject, jint) =
    Java_dev_foxyz_leafbooru_rune_LeafbooruActivity_nativeVideoFrame;
