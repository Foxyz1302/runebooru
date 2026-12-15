package dev.foxyz.leafbooru.rune

import android.graphics.Color
import android.graphics.PixelFormat
import android.hardware.HardwareBuffer
import android.hardware.SyncFence
import android.media.ImageReader
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.HandlerThread
import android.os.Parcel
import android.os.ParcelFileDescriptor
import android.system.Os
import android.view.Choreographer
import android.view.Surface
import android.view.WindowInsets
import android.view.WindowInsetsController
import android.view.SurfaceControl
import android.view.SurfaceHolder
import android.view.View
import android.widget.FrameLayout
import dev.rune.RuneActivity
import java.io.File
import java.io.FileOutputStream
import java.io.IOException

class LeafbooruActivity : RuneActivity() {
    @Volatile private var videoReader: ImageReader? = null
    private var videoThread: HandlerThread? = null
    @Volatile private var videoFrameGeneration = 0L
    @Volatile private var videoFenceLogged = false

    private fun setFlag(extra: String, env: String) {
        if (intent.hasExtra(extra)) {
            Os.setenv(env, if (intent.getBooleanExtra(extra, false)) "1" else "0", true)
        }
    }

    private fun setString(extra: String, env: String) {
        intent.getStringExtra(extra)?.let { Os.setenv(env, it, true) }
    }

    private fun setInt(extra: String, env: String) {
        val v = intent.getIntExtra(extra, -1)
        if (v >= 0) Os.setenv(env, v.toString(), true)
    }

    /**
     * The synthetic video fixture is packaged as an APK asset. Rune's fixture
     * source reads `LEAFBOORU_FIXTURES/clip.mp4`, so copy it into app storage
     * once and point the environment there before the runtime builds.
     */
    private fun installFixtureClip() {
        val dir = File(filesDir, "fixtures")
        dir.mkdirs()
        val clip = File(dir, "clip.mp4")
        if (!clip.exists()) {
            try {
                assets.open("fixtures/clip.mp4").use { input ->
                    FileOutputStream(clip).use { output -> input.copyTo(output) }
                }
            } catch (error: IOException) {
                android.util.Log.w("Leafbooru", "fixture clip copy failed", error)
            }
        }
        Os.setenv("LEAFBOORU_FIXTURES", dir.absolutePath, true)
    }

    override fun setContentView(view: View) {
        nativeHost()
        val root = FrameLayout(this)
        root.setBackgroundColor(Color.BLACK)
        root.addView(view, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT))
        super.setContentView(root)
    }

    private fun ensureVideoThread(): HandlerThread {
        videoThread?.let { return it }
        return HandlerThread("leafbooru-video").also {
            it.start()
            videoThread = it
        }
    }

    private fun syncFenceFd(fence: SyncFence?): Int {
        if (fence == null) return -1
        val parcel = Parcel.obtain()
        return try {
            fence.writeToParcel(parcel, 0)
            parcel.setDataPosition(0)
            if (!parcel.readBoolean()) return -1
            val descriptor = parcel.readFileDescriptor() ?: return -1
            descriptor.detachFd()
        } catch (error: Exception) {
            android.util.Log.w("Leafbooru", "video fence read failed", error)
            -1
        } finally {
            parcel.recycle()
            fence.close()
        }
    }

    /**
     * Create the `ImageReader` mpv renders into and return the generation that
     * future frames must carry. Called by Rust on the UI thread before a video
     * session opens.
     */
    @Synchronized
    fun prepareVideoSurface(width: Int, height: Int): Long {
        val w = width.coerceAtLeast(2)
        val h = height.coerceAtLeast(2)
        videoReader?.close()
        val reader = if (Build.VERSION.SDK_INT >= 29) {
            ImageReader.newInstance(
                w,
                h,
                PixelFormat.RGBX_8888,
                6,
                HardwareBuffer.USAGE_GPU_SAMPLED_IMAGE or HardwareBuffer.USAGE_GPU_COLOR_OUTPUT,
            )
        } else {
            ImageReader.newInstance(w, h, PixelFormat.RGBX_8888, 6)
        }
        videoReader = reader
        val generation = nativeVideoSurface(reader.surface, w, h)
        videoFrameGeneration = generation
        android.util.Log.i("Leafbooru", "video reader ${w}x${h} gen=$generation")
        reader.setOnImageAvailableListener({ source ->
            val image = try {
                source.acquireLatestImage()
            } catch (error: Throwable) {
                android.util.Log.w("Leafbooru", "video image acquire failed", error)
                null
            } ?: return@setOnImageAvailableListener
            val buffer = image.hardwareBuffer
            if (buffer == null) {
                image.close()
                return@setOnImageAvailableListener
            }
            var fd = -1
            if (intent.getBooleanExtra("ahb_fence", true)) {
                try {
                    val fence = image.fence
                    if (!videoFenceLogged) {
                        videoFenceLogged = true
                        android.util.Log.i(
                            "Leafbooru",
                            "video fence valid=${fence?.isValid} signal=${fence?.signalTime}",
                        )
                    }
                    fd = syncFenceFd(fence)
                } catch (error: Exception) {
                    android.util.Log.w("Leafbooru", "video fence unavailable", error)
                }
            }
            try {
                nativeVideoFrame(generation, image, buffer, fd)
            } catch (error: Throwable) {
                if (fd >= 0) {
                    try {
                        ParcelFileDescriptor.adoptFd(fd).close()
                    } catch (ignored: Throwable) {
                    }
                }
                image.close()
            }
        }, Handler(ensureVideoThread().looper))
        return generation
    }

    /** Called by Rust when the session ends; only the matching reader closes. */
    @Synchronized
    fun releaseVideoSurface(generation: Long) {
        if (generation != videoFrameGeneration) return
        videoFrameGeneration = nativeVideoSurface(null, 0, 0)
        videoReader?.close()
        videoReader = null
    }

    /** Immersive detail view: hide system bars (transient on swipe), or restore them. */
    fun setVideoImmersive(immersive: Boolean) {
        runOnUiThread {
            if (Build.VERSION.SDK_INT >= 30) {
                val controller = window.decorView.windowInsetsController ?: return@runOnUiThread
                if (immersive) {
                    controller.systemBarsBehavior =
                        WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
                    controller.hide(WindowInsets.Type.systemBars())
                } else {
                    controller.show(WindowInsets.Type.systemBars())
                }
            } else {
                @Suppress("DEPRECATION")
                window.decorView.systemUiVisibility = if (immersive) {
                    View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY or
                        View.SYSTEM_UI_FLAG_FULLSCREEN or
                        View.SYSTEM_UI_FLAG_HIDE_NAVIGATION or
                        View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN or
                        View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION or
                        View.SYSTEM_UI_FLAG_LAYOUT_STABLE
                } else {
                    View.SYSTEM_UI_FLAG_LAYOUT_STABLE
                }
            }
        }
    }

    /** Lock orientation for fullscreen video (-1 = unspecified). */
    fun setVideoOrientation(mode: Int) {
        runOnUiThread { requestedOrientation = mode }
    }

    external fun nativeHost()
    external fun nativeVideoSurface(surface: Surface?, width: Int, height: Int): Long
    external fun nativeVideoFrame(
        generation: Long,
        image: android.media.Image,
        buffer: HardwareBuffer,
        fenceFd: Int,
    )

    companion object {
        private const val MATCH_PARENT = FrameLayout.LayoutParams.MATCH_PARENT
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        Os.setenv("LEAFBOORU_CONFIG_DIR", filesDir.absolutePath, true)
        Os.setenv("LEAFBOORU_CACHE_DIR", File(cacheDir, "media").absolutePath, true)
        installFixtureClip()
        Os.setenv(
            "LEAFBOORU_FRAME_LOG",
            if (intent.getBooleanExtra("frame_log", true)) "1" else "0",
            true,
        )
        setFlag("no_images", "LEAFBOORU_NO_IMAGES")
        setFlag("no_overlays", "LEAFBOORU_NO_OVERLAYS")
        setFlag("empty_tiles", "LEAFBOORU_EMPTY_TILES")
        setFlag("tile_clip", "LEAFBOORU_TILE_CLIP")
        setFlag("no_chip_clip", "LEAFBOORU_NO_CHIP_CLIP")
        setFlag("no_chip_truncate", "LEAFBOORU_NO_CHIP_TRUNCATE")
        setFlag("detail_log", "LEAFBOORU_DETAIL_LOG")
        setFlag("state_log", "LEAFBOORU_STATE_LOG")
        setFlag("sheet_opaque", "LEAFBOORU_SHEET_OPAQUE")
        setFlag("no_scrim", "LEAFBOORU_NO_SCRIM")
        setFlag("empty_settings", "LEAFBOORU_EMPTY_SETTINGS")
        setString("commit_budget", "RUNE_COMMIT_BUDGET_MS")
        // Startup-intent hooks (parity with desktop --open/--search/
        // --settings/--sheet/--profile-dir; see util/cli.rs).
        setInt("open", "LEAFBOORU_OPEN")
        setString("source", "LEAFBOORU_SOURCE")
        setString("search", "LEAFBOORU_SEARCH")
        setFlag("settings", "LEAFBOORU_SETTINGS")
        setFlag("frosted_glass", "LEAFBOORU_FROSTED_GLASS")
        setFlag("detail_background", "LEAFBOORU_DETAIL_BACKGROUND")
        setFlag("sheet", "LEAFBOORU_OPEN_SHEET")
        intent.getStringExtra("profile_dir")?.let { raw ->
            val f = File(raw)
            val p = if (f.isAbsolute) f else File(filesDir, raw)
            Os.setenv("LEAFBOORU_PROFILE_DIR", p.absolutePath, true)
        }
        setString("fixtures", "LEAFBOORU_FIXTURES")
        setString("cache", "LEAFBOORU_CACHE_DIR")
        getExternalFilesDir(null)?.let { File(it, "fixtures").mkdirs() }
        android.util.Log.i(
            "Leafbooru",
            "present=${intent.getStringExtra("present")} latency=${intent.getStringExtra("latency")} " +
                "env=${android.system.Os.getenv("RUNE_ANDROID_PRESENT")}/${android.system.Os.getenv("RUNE_FRAME_LATENCY")} " +
                "fixtures=${android.system.Os.getenv("LEAFBOORU_FIXTURES")}",
        )
        super.onCreate(savedInstanceState)
        if (intent.getBooleanExtra("probe", false)) {
            android.os.Handler(android.os.Looper.getMainLooper()).postDelayed(
                { probeChoreographer() },
                7000,
            )
        }
        if (Build.VERSION.SDK_INT >= 30) {
            runeView.holder.addCallback(object : SurfaceHolder.Callback {
                override fun surfaceCreated(holder: SurfaceHolder) {
                    requestHighFrameRate(holder.surface)
                }

                override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) {
                    requestHighFrameRate(holder.surface)
                }

                override fun surfaceDestroyed(holder: SurfaceHolder) {}
            })
            if (runeView.holder.surface.isValid) {
                requestHighFrameRate(runeView.holder.surface)
            }
        }
    }

    override fun onDestroy() {
        videoReader?.close()
        videoReader = null
        videoThread?.quitSafely()
        videoThread = null
        super.onDestroy()
    }

    private fun requestHighFrameRate(surface: Surface) {
        try {
            if (Build.VERSION.SDK_INT >= 31) {
                val control = runeView.surfaceControl
                if (control != null) {
                    SurfaceControl.Transaction()
                        .setFrameRate(
                            control,
                            120.0f,
                            Surface.FRAME_RATE_COMPATIBILITY_FIXED_SOURCE,
                        )
                        .apply()
                }
                surface.setFrameRate(120.0f, Surface.FRAME_RATE_COMPATIBILITY_FIXED_SOURCE)
            } else {
                surface.setFrameRate(120.0f, Surface.FRAME_RATE_COMPATIBILITY_DEFAULT)
            }
        } catch (error: RuntimeException) {
            android.util.Log.w("Leafbooru", "setFrameRate failed", error)
        }
    }

    private fun probeChoreographer() {
        val choreographer = Choreographer.getInstance()
        var last = 0L
        var frames = 0
        choreographer.postFrameCallback(object : Choreographer.FrameCallback {
            override fun doFrame(frameTimeNanos: Long) {
                if (last != 0L) {
                    android.util.Log.i(
                        "Leafbooru",
                        "choreo dt ${(frameTimeNanos - last) / 1e6} ms",
                    )
                }
                last = frameTimeNanos
                if (++frames < 120) {
                    choreographer.postFrameCallback(this)
                }
            }
        })
    }
}
