package io.unom.punktfunk.custom

import android.content.Intent
import android.content.pm.ActivityInfo
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.graphics.Color
import android.hardware.display.DisplayManager
import android.media.MediaCodecList
import android.media.MediaFormat
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.provider.OpenableColumns
import android.provider.Settings
import android.view.Display
import android.view.Gravity
import android.view.KeyCharacterMap
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.Surface
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.View
import android.view.WindowManager
import android.widget.FrameLayout
import androidx.activity.ComponentActivity
import androidx.activity.OnBackPressedCallback
import androidx.activity.result.contract.ActivityResultContracts
import androidx.core.content.FileProvider
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import io.unom.punktfunk.kit.NativeBridge
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.util.Locale
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicLong
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt

/**
 * Thin Android Activity hosting:
 * 1. Native zero-copy `SurfaceView` driven by `AMediaCodec` + `AAudio` (`NativeBridge` / `libpunktfunk_android.so`).
 * 2. Hardware-accelerated OpenGL ES 3.0 `EguiGlView` running shared Rust `custom/client-ui`
 *    (0% GPU cost when idle, full 60-120 FPS during UI interaction).
 * 3. Adaptive orientation: portrait on phones in launcher, free sensor on tablets in launcher,
 *    and sensor-landscape on both phones and tablets while streaming.
 * 4. System back gesture navigation, native `.toml` picker, IME bridge, and AccessibilityService.
 */
class PtfEnhancedActivity : ComponentActivity(), SurfaceHolder.Callback {

    private lateinit var rootLayout: FrameLayout
    private lateinit var videoSurface: SurfaceView
    private lateinit var overlayView: EguiGlView

    private val streamExecutor = Executors.newSingleThreadExecutor()
    private val mainHandler = Handler(Looper.getMainLooper())
    private val connectGen = AtomicLong(0L)

    @Volatile
    private var streamingForeground = false
    @Volatile
    private var sessionHandle: Long = 0L
    @Volatile
    private var videoStarted = false
    @Volatile
    private var awaitingFirstFrame = false
    @Volatile
    private var activeSurface: Surface? = null
    @Volatile
    private var surfaceWidth = 0
    @Volatile
    private var surfaceHeight = 0
    @Volatile
    private var hostSupportsTouch = false
    @Volatile
    private var hostSupportsStreamPolicy = false
    @Volatile
    private var hostSupportsClipboard = false
    @Volatile
    private var gameCaptureMode = false
    @Volatile
    private var viewOnlyMode = false
    @Volatile
    private var statsHudTier = 0
    @Volatile
    private var streamModeWidth = 0
    @Volatile
    private var streamModeHeight = 0
    @Volatile
    private var streamVideoWidth = 0
    @Volatile
    private var streamVideoHeight = 0

    private var clipboardSync: CustomClipboardSync? = null
    private var lastTouchX = 0f
    private var lastTouchY = 0f
    private var lastMouseButtons = 0

    private val watchdogRunnable = object : Runnable {
        override fun run() {
            val h = sessionHandle
            if (!streamingForeground || h == 0L) return
            if (NativeBridge.nativeSessionEnded(h)) {
                teardownStream(deliberate = false, errorMsg = "Stream disconnected.")
                return
            }

            // Refresh aspect-fit layout if decoded picture dimensions changed (e.g., mode switch).
            val decoded = NativeBridge.nativeVideoDecodedSize(h)
            val hasDecodedSize = decoded != null && decoded.size >= 2 && decoded[0] > 0 && decoded[1] > 0
            if (hasDecodedSize) {
                if (decoded!![0] != streamVideoWidth || decoded[1] != streamVideoHeight) {
                    streamVideoWidth = decoded[0]
                    streamVideoHeight = decoded[1]
                    updateVideoSurfaceLayout()
                }
            }

            // Always sample telemetry so both the sidebar header and optional HUD stay live.
            val panelHz = panelRefreshRateHz()
            val queryTier = statsHudTier.coerceAtLeast(1)
            NativeBridge.nativeVideoStatsLines(h, queryTier, false, panelHz, panelHz, "")
            val sample = NativeBridge.nativeVideoStatsSample(h)
            var fps = 0
            if (sample != null && sample.size > NativeBridge.STAT_RTT_MS) {
                val rawFps = when {
                    sample[NativeBridge.STAT_PRESENTED_FPS] >= 0f -> sample[NativeBridge.STAT_PRESENTED_FPS]
                    sample[NativeBridge.STAT_DECODED_FPS] >= 0f -> sample[NativeBridge.STAT_DECODED_FPS]
                    else -> sample[NativeBridge.STAT_RECEIVED_FPS]
                }
                fps = rawFps.coerceAtLeast(0f).roundToInt()
                val mbps = sample[NativeBridge.STAT_MBPS].coerceAtLeast(0f)
                val decodeMs = sample[NativeBridge.STAT_DECODE_MS].coerceAtLeast(0f)
                val windowSecs = (sample[NativeBridge.STAT_WINDOW_MS].coerceAtLeast(1f)) / 1000f
                val receivedFrames = sample[NativeBridge.STAT_RECEIVED_FPS].coerceAtLeast(0f) * windowSecs
                val lostFrames = sample[NativeBridge.STAT_LOST].coerceAtLeast(0f)
                val fecFrames = sample[NativeBridge.STAT_FEC].coerceAtLeast(0f)
                val totalFrames = receivedFrames + lostFrames
                val lossPct = if (totalFrames > 0f) {
                    (lostFrames * 100f / totalFrames).coerceIn(0f, 100f)
                } else {
                    0f
                }
                val fecPct = if (totalFrames > 0f) {
                    (fecFrames * 100f / totalFrames).roundToInt().coerceIn(0, 100)
                } else {
                    0
                }
                val rtt = sample[NativeBridge.STAT_RTT_MS].coerceAtLeast(0f).roundToInt()
                val drsScalePct = if (hostSupportsStreamPolicy &&
                    hasDecodedSize && streamModeWidth > 0
                ) {
                    ((decoded!![0] * 100L) / streamModeWidth.toLong()).toInt().coerceIn(50, 100)
                } else {
                    100
                }
                val codec = NativeBridge.nativeVideoCodecLabel(h)
                CustomUiBridge.nativeUpdateTelemetry(
                    rtt,
                    mbps,
                    fps,
                    decodeMs,
                    lossPct,
                    fecPct,
                    drsScalePct,
                    codec
                )
                overlayView.requestRedraw()
            }
            if (awaitingFirstFrame && (hasDecodedSize || fps > 0)) {
                awaitingFirstFrame = false
                CustomUiBridge.nativeSetStreamStage(0)
                overlayView.requestRedraw()
            }
            mainHandler.postDelayed(this, if (awaitingFirstFrame) 150L else 1000L)
        }
    }

    private val tomlPicker = registerForActivityResult(
        ActivityResultContracts.OpenDocument()
    ) { uri: Uri? ->
        if (uri != null) {
            importTomlFromUri(uri)
        }
    }

    private lateinit var appUpdater: AndroidAppUpdater

    private val unknownSourcesLauncher = registerForActivityResult(
        ActivityResultContracts.StartActivityForResult()
    ) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O &&
            packageManager.canRequestPackageInstalls()
        ) {
            startAppUpdateDownloadAndInstall()
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        WindowCompat.setDecorFitsSystemWindows(window, false)
        @Suppress("DEPRECATION")
        window.statusBarColor = Color.TRANSPARENT
        @Suppress("DEPRECATION")
        window.navigationBarColor = Color.TRANSPARENT

        CustomUiBridge.nativeInit(
            filesDir.absolutePath,
            resolveDefaultDeviceName(),
            Locale.getDefault().toLanguageTag()
        )
        val appVer = installedVersionName()
        CustomUiBridge.nativeSetAppVersion(appVer)
        appUpdater = AndroidAppUpdater(this, appVer) { phase, latest, notesUrl, pct, detail ->
            CustomUiBridge.nativeSetUpdateState(phase, latest, notesUrl, pct, detail)
            mainHandler.post {
                if (::overlayView.isInitialized) {
                    overlayView.requestRedraw()
                }
            }
        }

        rootLayout = FrameLayout(this).apply {
            setBackgroundColor(Color.parseColor("#0F1115"))
        }
        videoSurface = SurfaceView(this).apply {
            holder.addCallback(this@PtfEnhancedActivity)
            visibility = View.GONE
        }
        overlayView = EguiGlView(
            context = this,
            onActions = { actionsJson -> handleUiActions(actionsJson) },
            onStreamTouch = { ev -> forwardStreamTouch(ev) },
            onStreamMouse = { ev -> forwardStreamMouse(ev) },
            onStreamCapturedMouse = { ev -> forwardStreamCapturedMouse(ev) },
            shouldRouteKeysToStream = { streamingForeground && sessionHandle != 0L },
            onStreamText = { text -> forwardStreamText(text) },
            onStreamKey = { ev -> forwardStreamKey(ev) }
        )

        rootLayout.addView(
            videoSurface,
            FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.MATCH_PARENT,
                Gravity.CENTER
            )
        )
        rootLayout.addView(
            overlayView,
            FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.MATCH_PARENT
            )
        )
        rootLayout.addOnLayoutChangeListener { _, l, t, r, b, ol, ot, or, ob ->
            if (r - l != or - ol || b - t != ob - ot) {
                updateVideoSurfaceLayout()
            }
        }
        setContentView(rootLayout)

        onBackPressedDispatcher.addCallback(
            this,
            object : OnBackPressedCallback(true) {
                override fun handleOnBackPressed() {
                    if (CustomUiBridge.nativeHandleBack()) {
                        overlayView.requestRedraw()
                    } else {
                        isEnabled = false
                        onBackPressedDispatcher.onBackPressed()
                        isEnabled = true
                    }
                }
            }
        )

        ViewCompat.setOnApplyWindowInsetsListener(rootLayout) { _, windowInsets ->
            val mask = WindowInsetsCompat.Type.systemBars() or
                WindowInsetsCompat.Type.displayCutout() or
                WindowInsetsCompat.Type.ime()
            val insets = windowInsets.getInsets(mask)
            val density = resources.displayMetrics.density.coerceAtLeast(1f)
            CustomUiBridge.nativeSetSafeInsets(
                insets.top / density,
                insets.bottom / density,
                insets.left / density,
                insets.right / density
            )
            overlayView.requestRedraw()
            windowInsets
        }

        applyOrientationAndSystemBars()
    }

    override fun onResume() {
        super.onResume()
        overlayView.onResume()
        CustomUiBridge.nativeSetAccessibilityActive(KeyCaptureService.isConnected())
        KeyCaptureService.onStreamKeyEvent = { ev -> forwardStreamKey(ev) }
        KeyCaptureService.setStreamingFocus(streamingForeground)
        applyOrientationAndSystemBars()
        overlayView.requestRedraw()
    }

    override fun onPause() {
        KeyCaptureService.setStreamingFocus(false)
        KeyCaptureService.onStreamKeyEvent = null
        overlayView.onPause()
        super.onPause()
    }

    override fun onDestroy() {
        teardownStream(deliberate = false, errorMsg = "")
        if (::appUpdater.isInitialized) {
            appUpdater.shutdown()
        }
        streamExecutor.shutdownNow()
        super.onDestroy()
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        applyOrientationAndSystemBars()
        ViewCompat.requestApplyInsets(rootLayout)
        overlayView.requestRedraw()
    }

    override fun surfaceCreated(holder: SurfaceHolder) {
        activeSurface = holder.surface
        surfaceWidth = videoSurface.width
        surfaceHeight = videoSurface.height
        tryStartVideoOnSurface()
    }

    override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) {
        activeSurface = holder.surface
        surfaceWidth = width
        surfaceHeight = height
        val h = sessionHandle
        if (h != 0L && videoStarted && width > 0 && height > 0) {
            NativeBridge.nativeVideoSurfaceSize(h, width, height)
        } else {
            tryStartVideoOnSurface()
        }
    }

    override fun surfaceDestroyed(holder: SurfaceHolder) {
        activeSurface = null
        val h = sessionHandle
        if (h != 0L && videoStarted) {
            videoStarted = false
            val keepDraining = streamingForeground
            streamExecutor.execute {
                NativeBridge.nativeStopVideo(h)
                if (keepDraining && sessionHandle == h) {
                    NativeBridge.nativeVideoDrain(h, true)
                }
            }
        }
    }

    private fun resolveDefaultDeviceName(): String {
        val sysName = runCatching {
            Settings.Global.getString(contentResolver, Settings.Global.DEVICE_NAME)
        }.getOrNull()?.trim().orEmpty()
        if (sysName.isNotEmpty() && !sysName.equals("unknown", ignoreCase = true)) {
            return sysName
        }
        val mfg = Build.MANUFACTURER.orEmpty().trim()
        val model = Build.MODEL.orEmpty().trim()
        return when {
            model.isEmpty() -> "Android Device"
            mfg.isEmpty() || model.startsWith(mfg, ignoreCase = true) -> model
            else -> "$mfg $model"
        }
    }

    private fun isTablet(): Boolean = resources.configuration.smallestScreenWidthDp >= 600

    private fun activeDisplay(): Display? {
        val attached = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            display
        } else {
            @Suppress("DEPRECATION")
            windowManager.defaultDisplay
        }
        return attached ?: getSystemService(DisplayManager::class.java)
            ?.getDisplay(Display.DEFAULT_DISPLAY)
    }

    private fun panelRefreshRateHz(): Float {
        val d = activeDisplay()
        val mode = d?.mode
        val hz = if (d != null && mode != null) {
            d.supportedModes
                .filter { it.physicalWidth == mode.physicalWidth && it.physicalHeight == mode.physicalHeight }
                .maxOfOrNull { it.refreshRate }
                ?: d.refreshRate
        } else {
            d?.refreshRate
        }
        return (hz ?: 60f).coerceIn(30f, 240f)
    }

    private fun resolveNativeDisplayMode(): Triple<Int, Int, Int> {
        val d = activeDisplay()
        val rawW: Int
        val rawH: Int
        if (d != null) {
            val m = d.mode
            rawW = m.physicalWidth
            rawH = m.physicalHeight
        } else {
            val dm = resources.displayMetrics
            rawW = dm.widthPixels
            rawH = dm.heightPixels
        }
        var longEdge = max(rawW, rawH).coerceAtLeast(1280)
        var shortEdge = min(rawW, rawH).coerceAtLeast(720)
        // Cap proportionally above 4K so the aspect ratio never distorts.
        if (longEdge > 3840 || shortEdge > 2160) {
            val scale = min(3840f / longEdge.toFloat(), 2160f / shortEdge.toFloat())
            longEdge = (longEdge * scale).roundToInt()
            shortEdge = (shortEdge * scale).roundToInt()
        }
        val reqW = (longEdge and 1.inv()).coerceAtLeast(640)
        val reqH = (shortEdge and 1.inv()).coerceAtLeast(360)
        val hz = panelRefreshRateHz().roundToInt().coerceIn(30, 240)
        return Triple(reqW, reqH, hz)
    }

    private fun updateVideoSurfaceLayout() {
        if (!streamingForeground) return
        val vw = streamVideoWidth
        val vh = streamVideoHeight
        val containerW = rootLayout.width
        val containerH = rootLayout.height
        if (vw <= 0 || vh <= 0 || containerW <= 0 || containerH <= 0) return

        val scale = min(containerW.toFloat() / vw.toFloat(), containerH.toFloat() / vh.toFloat())
        val dstW = (vw * scale).roundToInt().coerceIn(1, containerW)
        val dstH = (vh * scale).roundToInt().coerceIn(1, containerH)
        val cur = videoSurface.layoutParams as? FrameLayout.LayoutParams
        if (cur == null || cur.width != dstW || cur.height != dstH || cur.gravity != Gravity.CENTER) {
            videoSurface.layoutParams = FrameLayout.LayoutParams(dstW, dstH, Gravity.CENTER)
        }
        val h = sessionHandle
        if (h != 0L) {
            NativeBridge.nativeVideoSourceCrop(h, 0f, 0f, 1f, 1f)
        }
    }

    private fun setStreamingUiState(active: Boolean) {
        streamingForeground = active
        KeyCaptureService.setStreamingFocus(active)
        videoSurface.visibility = if (active) View.VISIBLE else View.GONE
        if (active) {
            window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        } else {
            window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        }
        applyOrientationAndSystemBars()
        if (active) {
            updateVideoSurfaceLayout()
        }
        overlayView.requestRedraw()
    }

    private fun applyOrientationAndSystemBars() {
        val targetOrientation = if (streamingForeground) {
            ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
        } else if (isTablet()) {
            ActivityInfo.SCREEN_ORIENTATION_FULL_SENSOR
        } else {
            ActivityInfo.SCREEN_ORIENTATION_PORTRAIT
        }
        if (requestedOrientation != targetOrientation) {
            requestedOrientation = targetOrientation
        }

        val controller = WindowCompat.getInsetsController(window, window.decorView)
        controller.isAppearanceLightStatusBars = false
        controller.isAppearanceLightNavigationBars = false
        if (streamingForeground) {
            controller.systemBarsBehavior =
                WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
            controller.hide(WindowInsetsCompat.Type.systemBars())
        } else {
            controller.show(WindowInsetsCompat.Type.systemBars())
        }
    }

    private fun decodableVideoCodecs(): Int {
        var bits = 0x01 or 0x02 // H.264 | HEVC
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            val hasHwAv1 = runCatching {
                MediaCodecList(MediaCodecList.REGULAR_CODECS).codecInfos.any { info ->
                    !info.isEncoder &&
                        info.isHardwareAccelerated &&
                        info.supportedTypes.any { it.equals(MediaFormat.MIMETYPE_VIDEO_AV1, ignoreCase = true) }
                }
            }.getOrDefault(false)
            if (hasHwAv1) {
                bits = bits or 0x04 // AV1
            }
        }
        return bits
    }

    private fun setClipboardSyncEnabled(handle: Long, enabled: Boolean) {
        val allow = enabled && !viewOnlyMode && hostSupportsClipboard && handle != 0L
        if (allow) {
            if (clipboardSync == null) {
                clipboardSync = CustomClipboardSync(this, handle).also { it.start() }
            }
        } else {
            clipboardSync?.stop()
            clipboardSync = null
            if (handle != 0L && hostSupportsClipboard) {
                NativeBridge.nativeClipControl(handle, false)
            }
        }
    }

    private fun launchNativeStream(obj: JSONObject) {
        val dialHost = obj.optString("dial_host")
        val dialPort = obj.optInt("dial_port", 9777)
        val fpHex = obj.optString("fp_hex")
        val certPem = obj.optString("cert_pem")
        val keyPem = obj.optString("key_pem")
        val deviceName = obj.optString("device_name", resolveDefaultDeviceName())
        val bitrateKbps = obj.optInt("bitrate_kbps", 0)
        val maxFps = obj.optInt("max_fps", 60)
        val scalePct = obj.optInt("scale_pct", 0)
        val bandwidthMode = obj.optInt("bandwidth_mode", 0)
        val targetKbps = obj.optInt("target_kbps", 0)
        val hevc444 = obj.optBoolean("hevc_444", false)
        val gameCapture = obj.optBoolean("game_capture", false)
        val viewOnly = obj.optBoolean("view_only", false)
        val hostScreen = obj.optString("host_screen", "only").ifBlank { "only" }
        val reqWidthPref = obj.optInt("req_width", 0)
        val reqHeightPref = obj.optInt("req_height", 0)
        val clipboardEnabled = obj.optBoolean("clipboard_sync", true)
        val micEnabled = obj.optBoolean("mic_enabled", false)
        val statsHud = obj.optString("stats_hud", "off")
        val wireMtuCap = obj.optInt("wire_mtu_cap", 0)

        val gen = connectGen.incrementAndGet()
        gameCaptureMode = gameCapture
        viewOnlyMode = viewOnly
        lastMouseButtons = 0
        awaitingFirstFrame = true
        statsHudTier = when (statsHud) {
            "compact" -> 1
            "detailed" -> 3
            else -> 0
        }

        val (nativeW, nativeH, panelHz) = resolveNativeDisplayMode()
        val reqW = if (reqWidthPref >= 640 && reqHeightPref >= 360) {
            (reqWidthPref and 1.inv())
        } else {
            nativeW
        }
        val reqH = if (reqWidthPref >= 640 && reqHeightPref >= 360) {
            (reqHeightPref and 1.inv())
        } else {
            nativeH
        }
        val reqFps = if (maxFps > 0) min(maxFps, panelHz) else panelHz
        streamModeWidth = reqW
        streamModeHeight = reqH
        streamVideoWidth = reqW
        streamVideoHeight = reqH

        CustomUiBridge.nativeSetStreamStage(2)
        setStreamingUiState(true)

        val codecs = decodableVideoCodecs()
        val preferredCodec = if (hevc444) 0x02 else 0

        val reqJson = JSONObject().apply {
            put("host", dialHost)
            put("port", dialPort)
            put("width", reqW)
            put("height", reqH)
            put("refresh_hz", reqFps)
            put("host_screen", hostScreen)
            put("cert_pem", certPem)
            put("key_pem", keyPem)
            put("pin_hex", fpHex)
            put("bitrate_kbps", bitrateKbps)
            put("video_codecs", codecs)
            if (preferredCodec != 0) {
                put("preferred_codec", preferredCodec)
            }
            put("hevc_444", hevc444)
            put("timeout_ms", if (wireMtuCap > 0) 15000L else 8000L)
            put("device_name", deviceName)
            put("client_cursor", false)
            put("video_fit", "fit")
            put("dialer", "PTFEnhanced-Android")
            if (wireMtuCap > 0) {
                put("max_wire_mtu", wireMtuCap)
            }
        }.toString()

        streamExecutor.execute {
            // Clean up any stale session handle before opening a new one, and tell the host to
            // restore physical displays immediately.
            val prev = sessionHandle
            if (prev != 0L) {
                sessionHandle = 0L
                videoStarted = false
                mainHandler.post { setClipboardSyncEnabled(0L, false) }
                NativeBridge.nativeDisconnectQuit(prev)
                NativeBridge.nativeVideoDrain(prev, false)
                NativeBridge.nativeStopVideo(prev)
                NativeBridge.nativeStopAudio(prev)
                NativeBridge.nativeStopMic(prev)
                NativeBridge.nativeClose(prev)
            }

            if (connectGen.get() != gen || !streamingForeground) {
                return@execute
            }

            val handle = NativeBridge.nativeConnect(reqJson)
            if (handle != 0L && (connectGen.get() != gen || !streamingForeground)) {
                // Teardown raced with nativeConnect; close immediately so host displays turn back on.
                NativeBridge.nativeDisconnectQuit(handle)
                NativeBridge.nativeClose(handle)
                return@execute
            }
            if (handle == 0L) {
                if (connectGen.get() != gen) return@execute
                val token = NativeBridge.nativeTakeLastError()
                val said = NativeBridge.nativeTakeLastSaid()
                val detail = listOf(token, said).filter { it.isNotBlank() }.joinToString(": ")
                    .ifBlank { "Couldn't open video stream" }
                mainHandler.post {
                    if (connectGen.get() == gen) {
                        teardownStream(deliberate = false, errorMsg = "Stream connect failed ($detail)")
                    }
                }
                return@execute
            }

            sessionHandle = handle
            CustomUiBridge.nativeSetStreamStage(3)
            hostSupportsTouch = NativeBridge.nativeHostSupportsTouch(handle)
            hostSupportsClipboard = NativeBridge.nativeClipSupported(handle)
            val supportsPolicy = NativeBridge.nativeHostSupportsStreamPolicy(handle)
            hostSupportsStreamPolicy = supportsPolicy
            CustomUiBridge.nativeSetHostCapabilities(supportsPolicy)
            if (supportsPolicy) {
                NativeBridge.nativeSetStreamPolicy(handle, maxFps, scalePct, bandwidthMode, targetKbps)
            }
            val mode = NativeBridge.nativeVideoSize(handle)
            if (mode != null && mode.size >= 2 && mode[0] > 0 && mode[1] > 0) {
                streamModeWidth = mode[0]
                streamModeHeight = mode[1]
                streamVideoWidth = mode[0]
                streamVideoHeight = mode[1]
            }
            NativeBridge.nativeSetVideoStatsEnabled(handle, true)
            NativeBridge.nativeStartAudio(handle, true, false)
            if (micEnabled && !viewOnlyMode) {
                NativeBridge.nativeStartMic(handle, true)
            }
            mainHandler.post {
                if (connectGen.get() != gen || sessionHandle != handle) return@post
                setClipboardSyncEnabled(handle, clipboardEnabled && !viewOnlyMode)
                updateVideoSurfaceLayout()
                tryStartVideoOnSurface()
                overlayView.requestRedraw()
                mainHandler.removeCallbacks(watchdogRunnable)
                mainHandler.postDelayed(watchdogRunnable, 150L)
            }
        }
    }

    private fun tryStartVideoOnSurface() {
        val h = sessionHandle
        val surf = activeSurface
        if (!streamingForeground || h == 0L || surf == null || !surf.isValid || videoStarted) return
        val w = surfaceWidth.coerceAtLeast(videoSurface.width)
        val hPx = surfaceHeight.coerceAtLeast(videoSurface.height)
        val panelFps = panelRefreshRateHz().roundToInt().coerceIn(30, 120)
        videoStarted = true
        streamExecutor.execute {
            if (sessionHandle != h || !surf.isValid) {
                videoStarted = false
                return@execute
            }
            NativeBridge.nativeVideoDrain(h, false)
            NativeBridge.nativeStartVideo(
                handle = h,
                surface = surf,
                decoderName = "",
                lowLatencyMode = true,
                lowLatencyFeature = false,
                decoderPixelRate = 0L,
                isTv = false,
                chromeOs = false,
                presentPriority = 0,
                smoothBuffer = 0,
                panelFps = panelFps,
                appVsyncOffsetNs = 0L,
                presentationDeadlineNs = 0L,
                surfaceW = w,
                surfaceH = hPx
            )
            if (awaitingFirstFrame && sessionHandle == h) {
                CustomUiBridge.nativeSetStreamStage(4)
                mainHandler.post { overlayView.requestRedraw() }
            }
        }
    }

    private fun teardownStream(deliberate: Boolean, errorMsg: String) {
        connectGen.incrementAndGet()
        mainHandler.removeCallbacks(watchdogRunnable)
        awaitingFirstFrame = false
        viewOnlyMode = false
        lastMouseButtons = 0
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && overlayView.hasPointerCapture()) {
            overlayView.releasePointerCapture()
        }
        val h = sessionHandle
        setClipboardSyncEnabled(0L, false)
        sessionHandle = 0L
        videoStarted = false
        hostSupportsStreamPolicy = false
        hostSupportsClipboard = false
        streamModeWidth = 0
        streamModeHeight = 0
        streamVideoWidth = 0
        streamVideoHeight = 0
        if (h != 0L) {
            streamExecutor.execute {
                // Always send explicit quit so the host restores physical displays without linger.
                NativeBridge.nativeDisconnectQuit(h)
                NativeBridge.nativeVideoDrain(h, false)
                NativeBridge.nativeStopVideo(h)
                NativeBridge.nativeStopAudio(h)
                NativeBridge.nativeStopMic(h)
                NativeBridge.nativeClose(h)
            }
        }
        CustomUiBridge.nativeStreamEnded(errorMsg)
        setStreamingUiState(false)
    }

    private fun syncMouseButtons(handle: Long, buttonState: Int) {
        val diff = buttonState xor lastMouseButtons
        if (diff == 0) return
        lastMouseButtons = buttonState
        val pairs = intArrayOf(
            MotionEvent.BUTTON_PRIMARY, 1,
            MotionEvent.BUTTON_SECONDARY, 2,
            MotionEvent.BUTTON_TERTIARY, 3,
            MotionEvent.BUTTON_BACK, 4,
            MotionEvent.BUTTON_FORWARD, 5
        )
        var i = 0
        while (i < pairs.size) {
            val mask = pairs[i]
            val btn = pairs[i + 1]
            if ((diff and mask) != 0) {
                NativeBridge.nativeSendPointerButton(handle, btn, (buttonState and mask) != 0)
            }
            i += 2
        }
    }

    private fun forwardMouseScroll(handle: Long, event: MotionEvent) {
        val v = event.getAxisValue(MotionEvent.AXIS_VSCROLL)
        if (v != 0f) {
            val q248 = (v * 120f * 256f).roundToInt()
            if (q248 != 0) {
                NativeBridge.nativeSendNormalizedScroll(handle, 0, q248, 0, 0)
            }
        }
        val hAxis = event.getAxisValue(MotionEvent.AXIS_HSCROLL)
        if (hAxis != 0f) {
            val q248 = (hAxis * 120f * 256f).roundToInt()
            if (q248 != 0) {
                NativeBridge.nativeSendNormalizedScroll(handle, 1, q248, 0, 0)
            }
        }
    }

    private fun forwardStreamMouse(event: MotionEvent) {
        val h = sessionHandle
        if (h == 0L || viewOnlyMode) return
        val sw = videoSurface.width.coerceAtLeast(1)
        val sh = videoSurface.height.coerceAtLeast(1)
        val left = videoSurface.left.toFloat()
        val top = videoSurface.top.toFloat()
        val mx = (event.x - left).roundToInt().coerceIn(0, sw)
        val my = (event.y - top).roundToInt().coerceIn(0, sh)
        when (event.actionMasked) {
            MotionEvent.ACTION_HOVER_MOVE,
            MotionEvent.ACTION_MOVE,
            MotionEvent.ACTION_DOWN,
            MotionEvent.ACTION_UP,
            MotionEvent.ACTION_BUTTON_PRESS,
            MotionEvent.ACTION_BUTTON_RELEASE -> {
                NativeBridge.nativeSendPointerAbs(h, mx, my, sw, sh)
            }
            MotionEvent.ACTION_SCROLL -> {
                forwardMouseScroll(h, event)
            }
        }
        syncMouseButtons(h, event.buttonState)
        if (gameCaptureMode &&
            event.actionMasked == MotionEvent.ACTION_DOWN &&
            Build.VERSION.SDK_INT >= Build.VERSION_CODES.O &&
            !overlayView.hasPointerCapture()
        ) {
            overlayView.requestPointerCapture()
        }
    }

    private fun forwardStreamCapturedMouse(event: MotionEvent) {
        val h = sessionHandle
        if (h == 0L || viewOnlyMode) return
        val relX = event.getAxisValue(MotionEvent.AXIS_RELATIVE_X)
        val relY = event.getAxisValue(MotionEvent.AXIS_RELATIVE_Y)
        val dx = (if (relX != 0f || relY != 0f) relX else event.x).roundToInt()
        val dy = (if (relX != 0f || relY != 0f) relY else event.y).roundToInt()
        if (dx != 0 || dy != 0) {
            NativeBridge.nativeSendPointerMove(h, dx, dy)
        }
        syncMouseButtons(h, event.buttonState)
        if (event.actionMasked == MotionEvent.ACTION_SCROLL) {
            forwardMouseScroll(h, event)
        }
    }

    private fun forwardStreamTouch(event: MotionEvent) {
        val h = sessionHandle
        if (h == 0L || viewOnlyMode) return
        val sw = videoSurface.width.coerceAtLeast(1)
        val sh = videoSurface.height.coerceAtLeast(1)
        val left = videoSurface.left.toFloat()
        val top = videoSurface.top.toFloat()
        fun mapX(rawX: Float): Int = (rawX - left).roundToInt().coerceIn(0, sw)
        fun mapY(rawY: Float): Int = (rawY - top).roundToInt().coerceIn(0, sh)
        val action = event.actionMasked

        if (hostSupportsTouch && !gameCaptureMode) {
            when (action) {
                MotionEvent.ACTION_DOWN, MotionEvent.ACTION_POINTER_DOWN -> {
                    val idx = event.actionIndex
                    NativeBridge.nativeSendTouch(
                        h,
                        event.getPointerId(idx),
                        0,
                        mapX(event.getX(idx)),
                        mapY(event.getY(idx)),
                        sw,
                        sh
                    )
                }
                MotionEvent.ACTION_MOVE -> {
                    for (i in 0 until event.pointerCount) {
                        NativeBridge.nativeSendTouch(
                            h,
                            event.getPointerId(i),
                            1,
                            mapX(event.getX(i)),
                            mapY(event.getY(i)),
                            sw,
                            sh
                        )
                    }
                }
                MotionEvent.ACTION_UP, MotionEvent.ACTION_POINTER_UP, MotionEvent.ACTION_CANCEL -> {
                    val idx = event.actionIndex
                    NativeBridge.nativeSendTouch(
                        h,
                        event.getPointerId(idx),
                        2,
                        mapX(event.getX(idx)),
                        mapY(event.getY(idx)),
                        sw,
                        sh
                    )
                }
            }
            return
        }

        // Trackpad / absolute mouse fallback when host doesn't advertise touch injection or GameCapture is on.
        when (action) {
            MotionEvent.ACTION_DOWN -> {
                lastTouchX = event.x
                lastTouchY = event.y
                if (!gameCaptureMode) {
                    NativeBridge.nativeSendPointerAbs(
                        h,
                        mapX(event.x),
                        mapY(event.y),
                        sw,
                        sh
                    )
                    NativeBridge.nativeSendPointerButton(h, 1, true)
                }
            }
            MotionEvent.ACTION_MOVE -> {
                if (gameCaptureMode) {
                    val dx = (event.x - lastTouchX).roundToInt()
                    val dy = (event.y - lastTouchY).roundToInt()
                    lastTouchX = event.x
                    lastTouchY = event.y
                    if (dx != 0 || dy != 0) {
                        NativeBridge.nativeSendPointerMove(h, dx, dy)
                    }
                } else {
                    NativeBridge.nativeSendPointerAbs(
                        h,
                        mapX(event.x),
                        mapY(event.y),
                        sw,
                        sh
                    )
                }
            }
            MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                if (!gameCaptureMode) {
                    NativeBridge.nativeSendPointerButton(h, 1, false)
                }
            }
        }
    }

    private fun forwardStreamText(text: String) {
        val h = sessionHandle
        if (!streamingForeground || h == 0L || viewOnlyMode || text.isEmpty()) return
        NativeBridge.nativeSendText(h, text)
    }

    private fun forwardStreamKey(event: KeyEvent): Boolean {
        if (!streamingForeground) return false
        val down = when (event.action) {
            KeyEvent.ACTION_DOWN -> true
            KeyEvent.ACTION_UP -> false
            else -> return false
        }
        when (event.keyCode) {
            KeyEvent.KEYCODE_VOLUME_UP,
            KeyEvent.KEYCODE_VOLUME_DOWN,
            KeyEvent.KEYCODE_VOLUME_MUTE,
            KeyEvent.KEYCODE_POWER,
            KeyEvent.KEYCODE_HOME,
            KeyEvent.KEYCODE_APP_SWITCH,
            KeyEvent.KEYCODE_BACK -> return false
        }
        if (down &&
            event.keyCode == KeyEvent.KEYCODE_O &&
            event.isCtrlPressed && event.isAltPressed && event.isShiftPressed
        ) {
            CustomUiBridge.nativeToggleSidebar()
            overlayView.requestRedraw()
            return true
        }
        if (viewOnlyMode) return false
        val h = sessionHandle
        if (h == 0L) return false
        val vk = AndroidKeymap.toVk(event)
        if (vk != 0) {
            // Virtual keyboard events carry Shift only in metaState, not as discrete Shift keys.
            val imeShift = event.deviceId == KeyCharacterMap.VIRTUAL_KEYBOARD &&
                event.isShiftPressed && vk != 0xA0 && vk != 0xA1
            if (down && imeShift) NativeBridge.nativeSendKey(h, 0xA0, true, 0)
            NativeBridge.nativeSendKey(h, vk, down, 0)
            if (!down && imeShift) NativeBridge.nativeSendKey(h, 0xA0, false, 0)
            return true
        }
        return false
    }

    private fun sendSpecialCombo(combo: String) {
        val h = sessionHandle
        if (h == 0L || viewOnlyMode) return
        when (combo) {
            "esc" -> {
                NativeBridge.nativeSendKey(h, 0x1B, true, 0)
                NativeBridge.nativeSendKey(h, 0x1B, false, 0)
            }
            "win" -> {
                NativeBridge.nativeSendKey(h, 0x5B, true, 0)
                NativeBridge.nativeSendKey(h, 0x5B, false, 0)
            }
            "alt_tab" -> {
                NativeBridge.nativeSendKey(h, 0x12, true, 0)
                NativeBridge.nativeSendKey(h, 0x09, true, 0)
                NativeBridge.nativeSendKey(h, 0x09, false, 0)
                NativeBridge.nativeSendKey(h, 0x12, false, 0)
            }
            "ctrl_alt_del" -> {
                NativeBridge.nativeSendKey(h, 0x11, true, 0)
                NativeBridge.nativeSendKey(h, 0x12, true, 0)
                NativeBridge.nativeSendKey(h, 0x2E, true, 0)
                NativeBridge.nativeSendKey(h, 0x2E, false, 0)
                NativeBridge.nativeSendKey(h, 0x12, false, 0)
                NativeBridge.nativeSendKey(h, 0x11, false, 0)
            }
        }
    }

    private fun handleUiActions(actionsJson: String) {
        val arr = JSONArray(actionsJson)
        for (i in 0 until arr.length()) {
            val obj = arr.getJSONObject(i)
            when (obj.optString("type")) {
                "launch_stream" -> launchNativeStream(obj)
                "pick_toml_file" -> tomlPicker.launch(arrayOf("*/*"))
                "check_app_update" -> appUpdater.checkForUpdate()
                "install_app_update" -> startAppUpdateDownloadAndInstall()
                "open_url" -> {
                    val url = obj.optString("url", "").trim()
                    if (url.startsWith("https://")) {
                        runCatching {
                            startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)))
                        }
                    }
                }
                "open_app_info" -> {
                    val intent = Intent(
                        Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                        Uri.fromParts("package", packageName, null)
                    )
                    startActivity(intent)
                }
                "open_accessibility_settings" -> {
                    startActivity(Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS))
                }
                "toggle_soft_keyboard" -> overlayView.showSoftKeyboard()
                "send_special_key" -> sendSpecialCombo(obj.optString("combo"))
                "update_stream_policy" -> {
                    val h = sessionHandle
                    if (h != 0L && hostSupportsStreamPolicy) {
                        NativeBridge.nativeSetStreamPolicy(
                            h,
                            obj.optInt("max_fps", 0),
                            obj.optInt("scale_pct", 0),
                            obj.optInt("bandwidth_mode", 0),
                            obj.optInt("target_kbps", 0)
                        )
                    }
                }
                "set_mouse_mode" -> {
                    gameCaptureMode = obj.optBoolean("game_capture", false)
                    if (!gameCaptureMode &&
                        Build.VERSION.SDK_INT >= Build.VERSION_CODES.O &&
                        overlayView.hasPointerCapture()
                    ) {
                        overlayView.releasePointerCapture()
                    }
                }
                "set_view_only" -> {
                    viewOnlyMode = obj.optBoolean("enabled", false)
                    if (viewOnlyMode) {
                        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O &&
                            overlayView.hasPointerCapture()
                        ) {
                            overlayView.releasePointerCapture()
                        }
                        setClipboardSyncEnabled(sessionHandle, false)
                    }
                }
                "set_clipboard" -> {
                    setClipboardSyncEnabled(sessionHandle, obj.optBoolean("enabled", false))
                }
                "set_mic" -> {
                    val h = sessionHandle
                    val enabled = obj.optBoolean("enabled", false)
                    if (h != 0L) {
                        streamExecutor.execute {
                            if (enabled && !viewOnlyMode) {
                                NativeBridge.nativeStartMic(h, true)
                            } else {
                                NativeBridge.nativeStopMic(h)
                            }
                        }
                    }
                }
                "set_stats_hud" -> {
                    val tier = when (obj.optString("tier")) {
                        "compact" -> 1
                        "detailed" -> 3
                        else -> 0
                    }
                    statsHudTier = tier
                    val h = sessionHandle
                    if (h != 0L) {
                        NativeBridge.nativeSetVideoStatsEnabled(h, true)
                    }
                }
                "disconnect" -> teardownStream(deliberate = true, errorMsg = "")
            }
        }
    }

    private fun importTomlFromUri(uri: Uri) {
        val content = contentResolver.openInputStream(uri)?.bufferedReader()?.use { it.readText() }
            ?: return
        var stem = "EasyTierNet"
        contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
            if (c.moveToFirst()) {
                val raw = c.getString(0) ?: ""
                stem = raw.removeSuffix(".toml").ifBlank { stem }
            }
        }
        CustomUiBridge.nativeImportToml(stem, content)
        overlayView.requestRedraw()
    }

    private fun installedVersionName(): String {
        return runCatching {
            val info = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                packageManager.getPackageInfo(packageName, PackageManager.PackageInfoFlags.of(0))
            } else {
                @Suppress("DEPRECATION")
                packageManager.getPackageInfo(packageName, 0)
            }
            info.versionName.orEmpty()
        }.getOrDefault("")
    }

    private fun startAppUpdateDownloadAndInstall() {
        appUpdater.downloadAndInstall(
            requestUnknownSourcesPermission = {
                mainHandler.post {
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                        val intent = Intent(
                            Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                            Uri.parse("package:$packageName")
                        )
                        unknownSourcesLauncher.launch(intent)
                    }
                }
            },
            launchInstaller = { apkFile ->
                mainHandler.post { installApkFile(apkFile) }
            }
        )
    }

    private fun installApkFile(apkFile: File) {
        val uri = FileProvider.getUriForFile(this, "$packageName.fileprovider", apkFile)
        val intent = Intent(Intent.ACTION_VIEW).apply {
            setDataAndType(uri, "application/vnd.android.package-archive")
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        startActivity(intent)
    }
}
