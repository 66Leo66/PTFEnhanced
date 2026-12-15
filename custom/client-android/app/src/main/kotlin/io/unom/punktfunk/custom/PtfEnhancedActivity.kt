package io.unom.punktfunk.custom

import android.Manifest
import android.content.Intent
import android.content.pm.ActivityInfo
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.graphics.Color
import android.hardware.display.DisplayManager
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.provider.OpenableColumns
import android.provider.Settings
import android.util.Log
import android.view.Display
import android.view.Gravity
import android.view.InputDevice
import android.view.KeyCharacterMap
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.PointerIcon
import android.view.Surface
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.View
import android.view.ViewConfiguration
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
import kotlin.math.abs
import kotlin.math.max
import kotlin.math.min
import kotlin.math.round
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
    private lateinit var mouseController: StreamMouseController
    private lateinit var touchController: StreamTouchController

    private val streamExecutor = Executors.newSingleThreadExecutor()
    private val mainHandler = Handler(Looper.getMainLooper())
    private val keyRepeatHandler = Handler(Looper.getMainLooper())
    private var repeatVk = 0
    private var resumed = false
    private lateinit var keyboardAccess: KeyboardAccess
    private val sessions = StreamSessions(streamExecutor) { handle ->
        try {
            NativeBridge.nativeDisconnectQuit(handle)
            NativeBridge.nativeVideoDrain(handle, false)
            NativeBridge.nativeStopVideo(handle)
            NativeBridge.nativeStopAudio(handle)
            NativeBridge.nativeStopMic(handle)
        } finally {
            NativeBridge.nativeClose(handle)
        }
    }

    @Volatile
    private var streamingForeground = false
    private val sessionHandle: Long get() = sessions.handle
    @Volatile
    private var videoStarted = false
    private val videoStartGeneration = AtomicLong(0L)
    @Volatile
    private var videoRunningGeneration = 0L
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
    private var touchModePref = "touchscreen"
    @Volatile
    private var viewOnlyMode = false
    @Volatile
    private var overlaySidebarOpen = false
    @Volatile
    private var statsHudTier = 0
    @Volatile
    private var streamModeWidth = 0
    @Volatile
    private var streamModeHeight = 0
    @Volatile
    private var currentStreamHz = 60
    @Volatile
    private var displayMaxHz = 60
    @Volatile
    private var lastHardwareEscAt = 0L
    @Volatile
    private var streamVideoWidth = 0
    @Volatile
    private var streamVideoHeight = 0

    private var highRefreshModeId = 0
    private var clipboardSync: CustomClipboardSync? = null
    private var clipboardRequested = false
    private var micRequested = false
    private var microphone: SessionMicrophone? = null
    private var permissionOwner: SessionMicrophone? = null
    private val recordPermission = registerForActivityResult(
        ActivityResultContracts.RequestPermission()
    ) { granted ->
        val owner = permissionOwner
        permissionOwner = null
        if (owner === microphone) owner?.permissionResult(granted)
    }

    private val telemetryGate = FirstFrameTelemetryGate()

    private val watchdogRunnable = object : Runnable {
        override fun run() {
            val h = sessionHandle
            if (!streamingForeground || h == 0L) return
            if (NativeBridge.nativeSessionEnded(h)) {
                teardownStream(deliberate = false, errorMsg = "Stream disconnected.")
                return
            }
            if (videoRunningCurrent() && NativeBridge.nativeVideoFailed(h)) {
                val codec = NativeBridge.nativeVideoCodecLabel(h).ifBlank { "video" }
                teardownStream(
                    deliberate = false,
                    errorMsg = "This device couldn't decode the $codec stream."
                )
                return
            }

            refreshSessionInputs(h)

            // Refresh aspect-fit layout and negotiated refresh rate if a live mode switch landed.
            val modeNow = NativeBridge.nativeVideoSize(h)
            if (modeNow != null && modeNow.size >= 3 && modeNow[0] > 0 && modeNow[1] > 0) {
                streamModeWidth = modeNow[0]
                streamModeHeight = modeNow[1]
                if (modeNow[2] > 0) {
                    displayMaxHz = modeNow[2]
                    if (!hostSupportsStreamPolicy && modeNow[2] != currentStreamHz) {
                        currentStreamHz = modeNow[2]
                        pinStreamDisplayRate(currentStreamHz.toFloat())
                    }
                }
            }
            val decoded = NativeBridge.nativeVideoDecodedSize(h)
                ?.takeIf { it.size >= 2 && it[0] > 0 && it[1] > 0 }
            if (decoded != null && (decoded[0] != streamVideoWidth || decoded[1] != streamVideoHeight)) {
                streamVideoWidth = decoded[0]
                streamVideoHeight = decoded[1]
                updateVideoSurfaceLayout()
            }

            val nowMs = SystemClock.uptimeMillis()
            if (telemetryGate.canDrain(awaitingFirstFrame, nowMs)) {
                // A stopped decoder retains its last sample. Only record freshly drained windows.
                val panelHz = activePanelModeRefreshHz()
                val queryTier = statsHudTier.coerceAtLeast(1)
                val lines = NativeBridge.nativeVideoStatsLines(h, queryTier, false, panelHz, panelHz, "")
                if (lines != null) telemetryGate.noteDrained(nowMs)
                val sample = lines?.let { NativeBridge.nativeVideoStatsSample(h) }
                val decodedWidth = decoded?.get(0) ?: 0
                sample?.toVideoWindow(decodedWidth, streamModeWidth)?.let { raw ->
                    val window = telemetryGate.stabilize(raw, awaitingFirstFrame, nowMs)
                    CustomUiBridge.nativeUpdateTelemetry(
                        window.rttMs, window.mbps, window.fps, window.decodeMs, window.lossPct,
                        window.fecRepaired, window.scalePct, window.targetKbps, window.rateCut,
                        window.noOutput, NativeBridge.nativeVideoCodecLabel(h)
                    )
                    overlayView.requestRedraw()
                }
            }
            if (awaitingFirstFrame && videoRunningCurrent() && NativeBridge.nativeVideoReady(h)) {
                awaitingFirstFrame = false
                telemetryGate.reset()
                CustomUiBridge.nativeSetStreamStage(0)
                updateStreamPointerIcon()
                mouseController.engageIfWanted()
                overlayView.requestRedraw()
            }
            mainHandler.postDelayed(this, if (awaitingFirstFrame) 150L else 1000L)
        }
    }

    private var exportSource: File? = null
    private val exportPicker = registerForActivityResult(
        ActivityResultContracts.CreateDocument("text/csv")
    ) { uri ->
        val source = exportSource
        if (uri == null || source == null) {
            finishExport(if (uri == null) 0 else 2)
        } else {
            Thread({
                val result = runCatching {
                    source.inputStream().use { input ->
                        checkNotNull(contentResolver.openOutputStream(uri, "wt")).use { input.copyTo(it) }
                    }
                }
                mainHandler.post { if (!isDestroyed) finishExport(if (result.isSuccess) 1 else 2) }
            }, "recap-export").start()
        }
    }

    private fun finishExport(result: Int) {
        exportSource = null
        CustomUiBridge.nativeRecapExported(result)
        overlayView.requestRedraw()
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

        resolveHighRefreshMode()
        setConsoleHighRefreshRate(true)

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

        val viewConfig = ViewConfiguration.get(this)
        val density = resources.displayMetrics.density.coerceAtLeast(1f)
        mouseController = StreamMouseController(
            handleProvider = { sessionHandle },
            isViewOnly = { viewOnlyMode },
            isGameCapture = { gameCaptureMode },
            isInMultiWindow = { isInMultiWindowMode },
            scrollFactorV = viewConfig.scaledVerticalScrollFactor,
            scrollFactorH = viewConfig.scaledHorizontalScrollFactor,
            density = density,
            mapVideoCoords = { x, y -> mapWindowToVideo(x, y) },
            onRequestCapture = {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && ::overlayView.isInitialized) {
                    overlayView.post {
                        if (streamingForeground && sessionHandle != 0L && hasWindowFocus()) {
                            overlayView.requestFocus()
                            overlayView.requestPointerCapture()
                        }
                    }
                }
            },
            onReleaseCapture = {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                    window.decorView.releasePointerCapture()
                }
            },
            onCaptureStateUpdated = {
                updateStreamPointerIcon()
            }
        )
        touchController = StreamTouchController(
            handleProvider = { sessionHandle },
            isViewOnly = { viewOnlyMode },
            hostSupportsTouch = { hostSupportsTouch },
            touchMode = { touchModePref },
            density = density,
            mapVideoCoords = { x, y -> mapWindowToVideo(x, y) }
        )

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
            onStreamTouch = { ev -> touchController.onTouchEvent(ev) },
            onStreamMouse = { ev -> mouseController.onUncapturedGenericMotion(ev) },
            onStreamMouseTouch = { ev -> mouseController.onUncapturedTouch(ev) },
            onStreamCapturedMouse = { ev -> mouseController.onCapturedPointer(ev) },
            shouldRouteKeysToStream = { streamingForeground && sessionHandle != 0L },
            onStreamText = { text -> forwardStreamText(text) },
            onStreamKey = { ev -> forwardStreamKey(ev) },
            onOverlayFlagsChanged = { _, sidebarOpen ->
                overlaySidebarOpen = sidebarOpen
                updateStreamPointerIcon()
            }
        )
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            overlayView.setOnCapturedPointerListener { _, ev ->
                mouseController.onCapturedPointer(ev)
            }
        }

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
                    if (streamingForeground &&
                        (mouseController.backIsMouseEcho() ||
                            android.os.SystemClock.uptimeMillis() - lastHardwareEscAt < 300L)
                    ) {
                        return
                    }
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
            val d = resources.displayMetrics.density.coerceAtLeast(1f)
            CustomUiBridge.nativeSetSafeInsets(
                insets.top / d,
                insets.bottom / d,
                insets.left / d,
                insets.right / d
            )
            overlayView.requestRedraw()
            windowInsets
        }

        keyboardAccess = KeyboardAccess(applicationContext) { active, automatic, status ->
            CustomUiBridge.nativeSetKeyboardAccess(active, automatic, status)
            overlayView.requestRedraw()
        }
        applyOrientationAndSystemBars()
    }

    private fun updateKeyFocus(hasFocus: Boolean) {
        val foreground = resumed && hasFocus
        if (!foreground || !streamingForeground || viewOnlyMode) cancelKeyRepeat()
        KeyCaptureService.capture.focus(this, foreground && streamingForeground && !viewOnlyMode)
        if (::keyboardAccess.isInitialized) keyboardAccess.focus(foreground)
    }

    override fun onResume() {
        super.onResume()
        overlayView.onResume()
        resumed = true
        KeyCaptureService.capture.resume(this, {
            cancelKeyRepeat()
            keyboardAccess.refresh()
        }, ::forwardStreamKey)
        updateKeyFocus(hasWindowFocus())
        applyOrientationAndSystemBars()
        updateStreamPointerIcon()
        if (streamingForeground && sessionHandle != 0L && hasWindowFocus()) {
            mouseController.engageIfWanted()
        }
        overlayView.requestRedraw()
    }

    override fun onPause() {
        resumed = false
        updateKeyFocus(false)
        KeyCaptureService.capture.pause(this)
        overlayView.onPause()
        super.onPause()
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        updateKeyFocus(hasFocus)
        if (hasFocus && streamingForeground && sessionHandle != 0L) {
            applyOrientationAndSystemBars()
            updateStreamPointerIcon()
            mouseController.engageIfWanted()
        }
    }

    override fun onPointerCaptureChanged(hasCapture: Boolean) {
        super.onPointerCaptureChanged(hasCapture)
        if (::mouseController.isInitialized) {
            mouseController.onCaptureChanged(hasCapture)
        }
    }

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        if (streamingForeground && sessionHandle != 0L && !overlayView.isStreamImeOpen()) {
            if (forwardStreamKey(event)) return true
        }
        return super.dispatchKeyEvent(event)
    }

    override fun dispatchTouchEvent(ev: MotionEvent): Boolean {
        if (streamingForeground &&
            Build.VERSION.SDK_INT < Build.VERSION_CODES.R &&
            ev.actionMasked == MotionEvent.ACTION_DOWN
        ) {
            window.decorView.requestUnbufferedDispatch(ev)
        }
        if (streamingForeground &&
            sessionHandle != 0L &&
            !awaitingFirstFrame &&
            !overlaySidebarOpen &&
            isPhysicalMouseEvent(ev)
        ) {
            return mouseController.onUncapturedTouch(ev)
        }
        return super.dispatchTouchEvent(ev)
    }

    override fun dispatchGenericMotionEvent(event: MotionEvent): Boolean {
        if (streamingForeground &&
            sessionHandle != 0L &&
            !awaitingFirstFrame &&
            !overlaySidebarOpen &&
            isPhysicalMouseEvent(event)
        ) {
            if (mouseController.onUncapturedGenericMotion(event)) return true
        }
        return super.dispatchGenericMotionEvent(event)
    }

    override fun onDestroy() {
        resumed = false
        KeyCaptureService.capture.pause(this)
        if (::keyboardAccess.isInitialized) keyboardAccess.close()
        cancelKeyRepeat()
        teardownStream(deliberate = false, errorMsg = "")
        if (::appUpdater.isInitialized) {
            appUpdater.shutdown()
        }
        sessions.shutdown()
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
        val wasStarted = videoStarted
        val generation = videoStartGeneration.incrementAndGet()
        videoRunningGeneration = 0L
        videoStarted = false
        if (h != 0L && wasStarted) {
            val keepDraining = streamingForeground
            streamExecutor.execute {
                NativeBridge.nativeStopVideo(h)
                if (videoStartGeneration.get() == generation) {
                    videoRunningGeneration = 0L
                }
                if (keepDraining && sessionHandle == h) {
                    NativeBridge.nativeVideoDrain(h, true)
                }
            }
        }
    }

    private fun videoRunningCurrent(): Boolean {
        val generation = videoStartGeneration.get()
        return generation != 0L && videoRunningGeneration == generation
    }

    /** True only when the active network reports Ethernet; Wi-Fi, cellular, and null fail closed. */
    private fun hasWiredEthernet(): Boolean = runCatching {
        val manager = getSystemService(ConnectivityManager::class.java) ?: return@runCatching false
        val network = manager.activeNetwork ?: return@runCatching false
        manager.getNetworkCapabilities(network)
            ?.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET) == true
    }.getOrDefault(false)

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

    private fun activePanelModeRefreshHz(): Float {
        val d = activeDisplay()
        return (d?.mode?.refreshRate ?: panelRefreshRateHz()).coerceIn(30f, 240f)
    }

    private fun resolveHighRefreshMode() {
        val d = activeDisplay() ?: return
        val cur = d.mode ?: return
        val best = d.supportedModes
            .filter { it.physicalWidth == cur.physicalWidth && it.physicalHeight == cur.physicalHeight }
            .maxByOrNull { it.refreshRate }
            ?: return
        highRefreshModeId = best.modeId
    }

    private fun setConsoleHighRefreshRate(high: Boolean) {
        if (highRefreshModeId == 0) return
        val want = if (high) highRefreshModeId else 0
        if (window.attributes.preferredDisplayModeId != want) {
            window.attributes = window.attributes.apply {
                preferredDisplayModeId = want
            }
        }
    }

    /** Pick exact match (within 1 Hz), smallest integer multiple, or highest refresh at current resolution. */
    private fun pickStreamDisplayMode(targetHz: Float): Display.Mode? {
        if (targetHz <= 0f) return null
        val d = activeDisplay() ?: return null
        val cur = d.mode ?: return null
        val sameRes = d.supportedModes.filter {
            it.physicalWidth == cur.physicalWidth && it.physicalHeight == cur.physicalHeight
        }
        fun off(rate: Float, k: Int) = abs(rate - targetHz * k)
        fun multiple(rate: Float): Int {
            val k = round(rate / targetHz).toInt()
            return if (k >= 2 && off(rate, k) < 1f) k else 0
        }
        return sameRes.minWithOrNull(
            compareBy(
                {
                    when {
                        off(it.refreshRate, 1) < 1f -> 0
                        multiple(it.refreshRate) > 0 -> 1
                        else -> 2
                    }
                },
                {
                    val k = multiple(it.refreshRate)
                    when {
                        off(it.refreshRate, 1) < 1f -> off(it.refreshRate, 1)
                        k > 0 -> k * 10f + off(it.refreshRate, k)
                        else -> -it.refreshRate
                    }
                }
            )
        )
    }

    private fun pinStreamDisplayRate(targetHz: Float) {
        val clamped = targetHz.coerceIn(30f, 240f)
        pickStreamDisplayMode(clamped)?.let { target ->
            if (window.attributes.preferredDisplayModeId != target.modeId) {
                window.attributes = window.attributes.apply {
                    preferredDisplayModeId = target.modeId
                }
            }
        }
        if (Build.VERSION.SDK_INT >= 35) {
            if (::overlayView.isInitialized) overlayView.requestedFrameRate = clamped
            if (::videoSurface.isInitialized) videoSurface.requestedFrameRate = clamped
        }
        val surf = activeSurface
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S && surf != null && surf.isValid) {
            runCatching {
                surf.setFrameRate(
                    clamped,
                    Surface.FRAME_RATE_COMPATIBILITY_DEFAULT,
                    Surface.CHANGE_FRAME_RATE_ALWAYS
                )
            }
        }
    }

    private fun restoreConsoleDisplayRate() {
        setConsoleHighRefreshRate(true)
        if (Build.VERSION.SDK_INT >= 35) {
            if (::overlayView.isInitialized) {
                overlayView.requestedFrameRate = View.REQUESTED_FRAME_RATE_CATEGORY_DEFAULT
            }
            if (::videoSurface.isInitialized) {
                videoSurface.requestedFrameRate = View.REQUESTED_FRAME_RATE_CATEGORY_DEFAULT
            }
        }
    }

    private fun mapWindowToVideo(rawX: Float, rawY: Float): IntArray? {
        if (!::videoSurface.isInitialized) return null
        val sw = videoSurface.width
        val sh = videoSurface.height
        if (sw <= 0 || sh <= 0) return null
        val mx = (rawX - videoSurface.left.toFloat()).roundToInt().coerceIn(0, sw - 1)
        val my = (rawY - videoSurface.top.toFloat()).roundToInt().coerceIn(0, sh - 1)
        return intArrayOf(mx, my, sw, sh)
    }

    private fun updateStreamPointerIcon() {
        if (!::rootLayout.isInitialized || !::overlayView.isInitialized || !::videoSurface.isInitialized) return
        val hideOsPointer = streamingForeground &&
            !awaitingFirstFrame &&
            (!overlaySidebarOpen || (::mouseController.isInitialized && mouseController.captured))
        val icon = if (hideOsPointer) {
            PointerIcon.getSystemIcon(this, PointerIcon.TYPE_NULL)
        } else {
            null
        }
        rootLayout.pointerIcon = icon
        videoSurface.pointerIcon = icon
        overlayView.pointerIcon = icon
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
        updateKeyFocus(hasWindowFocus())
        videoSurface.visibility = if (active) View.VISIBLE else View.GONE
        overlayView.setStreamingUnbuffered(active)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            rootLayout.requestUnbufferedDispatch(if (active) STREAM_UNBUFFERED_SOURCES else 0)
        }
        if (active) {
            window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
            window.setSoftInputMode(
                WindowManager.LayoutParams.SOFT_INPUT_STATE_ALWAYS_HIDDEN or
                    WindowManager.LayoutParams.SOFT_INPUT_ADJUST_NOTHING
            )
            pinStreamDisplayRate(currentStreamHz.toFloat())
            overlayView.requestFocus()
            overlayView.hideSoftKeyboard()
        } else {
            window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
            window.setSoftInputMode(
                WindowManager.LayoutParams.SOFT_INPUT_STATE_ALWAYS_HIDDEN or
                    WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE
            )
            restoreConsoleDisplayRate()
        }
        applyOrientationAndSystemBars()
        updateStreamPointerIcon()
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
            if (!overlayView.isStreamImeOpen()) {
                controller.hide(WindowInsetsCompat.Type.ime())
            }
        } else {
            controller.show(WindowInsetsCompat.Type.systemBars())
        }
    }

    private fun sessionMicrophone(handle: Long) = SessionMicrophone(
        stream = streamExecutor,
        ui = mainExecutor,
        hasPermission = {
            checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED
        },
        requestPermission = {
            if (permissionOwner == null) {
                permissionOwner = microphone
                recordPermission.launch(Manifest.permission.RECORD_AUDIO)
            } else {
                microphone?.permissionResult(false)
            }
        },
        hostAllows = { grants(handle) and 0x10 != 0 },
        mute = { NativeBridge.nativeSetMicMuted(handle, it) },
        start = {
            NativeBridge.nativeStartMic(handle, true)
            NativeBridge.nativeMicActive(handle)
        },
        stop = { NativeBridge.nativeStopMic(handle) },
        failed = { reason ->
            micRequested = false
            CustomUiBridge.nativeMicFailed(reason.code)
            overlayView.requestRedraw()
        },
    )

    private fun grants(handle: Long) = NativeBridge.nativeAccessState(handle)?.firstOrNull() ?: 0

    private fun refreshSessionInputs(handle: Long) {
        if (handle == 0L || microphone == null) return
        microphone?.update(micRequested, viewOnlyMode)
        val sync = clipboardRequested && !viewOnlyMode && hostSupportsClipboard && grants(handle) and 0x08 != 0
        if (sync != (clipboardSync != null)) setClipboardSyncEnabled(handle, sync)
    }

    private fun stopSessionInputs() {
        microphone?.update(false, true)
        microphone = null
        setClipboardSyncEnabled(0L, false)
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
        val touchMode = obj.optString("touch_mode", "touchscreen").ifBlank { "touchscreen" }
        val viewOnly = obj.optBoolean("view_only", false)
        val hostScreen = obj.optString("host_screen", "only").ifBlank { "only" }
        val reqWidthPref = obj.optInt("req_width", 0)
        val reqHeightPref = obj.optInt("req_height", 0)
        val clipboardEnabled = obj.optBoolean("clipboard_sync", true)
        val micEnabled = obj.optBoolean("mic_enabled", false)
        val statsHud = obj.optString("stats_hud", "off")
        val wireMtuCap = obj.optInt("wire_mtu_cap", 0)
        val directLan = obj.optBoolean("direct_lan", false)
        val wiredEthernet = hasWiredEthernet()

        stopSessionInputs()
        clipboardRequested = clipboardEnabled
        micRequested = micEnabled
        val gen = sessions.reset()
        videoStartGeneration.incrementAndGet()
        videoRunningGeneration = 0L
        videoStarted = false
        gameCaptureMode = gameCapture
        touchModePref = touchMode
        viewOnlyMode = viewOnly
        overlaySidebarOpen = false
        awaitingFirstFrame = true
        telemetryGate.reset()
        mouseController.resetForNewSession()
        touchController.reset()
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
        // Open the session display at panelHz so mid-session FPS switches (e.g. 60 <-> 120)
        // adjust encoder pacing via StreamPolicy without flashing or reinitializing the display.
        val desiredFps = if (maxFps > 0) min(maxFps, panelHz) else panelHz
        val reqFps = panelHz
        streamModeWidth = reqW
        streamModeHeight = reqH
        displayMaxHz = reqFps
        currentStreamHz = desiredFps
        streamVideoWidth = reqW
        streamVideoHeight = reqH

        CustomUiBridge.nativeSetStreamStage(2)
        setStreamingUiState(true)

        streamExecutor.execute {
            if (sessions.generation != gen || !streamingForeground) {
                return@execute
            }

            val offer = AndroidVideoDecoders.offer(
                DecodeNeed(reqW, reqH, desiredFps),
                hevc444,
                directLan = directLan,
                wiredEthernet = wiredEthernet,
                wireMtuCap = wireMtuCap,
                bitrateKbps = bitrateKbps,
                openMode = DecodeNeed(reqW, reqH, reqFps),
            )
            if (hevc444 && !offer.hevc444 && !offer.pyrowave) {
                Log.i(
                    "PtfEnhanced",
                    "HEVC 4:4:4 requested, but no hardware HEVC 4:4:4 decoder is listed; using 4:2:0"
                )
            }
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
                put("video_codecs", offer.codecBits)
                if (offer.preferredCodec != 0) {
                    put("preferred_codec", offer.preferredCodec)
                }
                put("hevc_444", offer.hevc444 || offer.pyrowave)
                if (offer.pyrowaveBppX100 > 0) {
                    put("pyrowave_bpp_x100", offer.pyrowaveBppX100)
                }
                put("ten_bit_sdr", offer.tenBitSdr)
                put("multi_slice_ok", offer.multiSliceOk)
                put("frame_parts_ok", offer.framePartsOk)
                put("studio_range", offer.studioRange)
                if (offer.maxH264Kbps > 0) {
                    put("decoder_max_h264_kbps", offer.maxH264Kbps)
                }
                if (offer.maxHevcKbps > 0) {
                    put("decoder_max_hevc_kbps", offer.maxHevcKbps)
                }
                if (offer.maxAv1Kbps > 0) {
                    put("decoder_max_av1_kbps", offer.maxAv1Kbps)
                }
                put("timeout_ms", if (wireMtuCap > 0) 15000L else 8000L)
                put("device_name", deviceName)
                put("client_cursor", false)
                put("video_fit", "fit")
                put("dialer", "PTFEnhanced-Android")
                if (wireMtuCap > 0) {
                    put("max_wire_mtu", wireMtuCap)
                }
            }.toString()

            val handle = NativeBridge.nativeConnect(reqJson)
            if (handle == 0L) {
                if (sessions.generation != gen) return@execute
                val token = NativeBridge.nativeTakeLastError()
                val said = NativeBridge.nativeTakeLastSaid()
                val detail = listOf(token, said).filter { it.isNotBlank() }.joinToString(": ")
                    .ifBlank { "Couldn't open video stream" }
                mainHandler.post {
                    if (sessions.generation == gen) {
                        teardownStream(deliberate = false, errorMsg = "Stream connect failed ($detail)")
                    }
                }
                return@execute
            }

            if (!sessions.adopt(gen, handle)) return@execute
            CustomUiBridge.nativeSetStreamStage(3)
            hostSupportsTouch = NativeBridge.nativeHostSupportsTouch(handle)
            hostSupportsClipboard = NativeBridge.nativeClipSupported(handle)
            val supportsPolicy = NativeBridge.nativeHostSupportsStreamPolicy(handle)
            hostSupportsStreamPolicy = supportsPolicy
            CustomUiBridge.nativeSetHostCapabilities(supportsPolicy)
            val mode = NativeBridge.nativeVideoSize(handle)
            if (mode != null && mode.size >= 2 && mode[0] > 0 && mode[1] > 0) {
                streamModeWidth = mode[0]
                streamModeHeight = mode[1]
                streamVideoWidth = mode[0]
                streamVideoHeight = mode[1]
                if (mode.size >= 3 && mode[2] > 0) {
                    displayMaxHz = mode[2]
                }
            }
            if (supportsPolicy) {
                currentStreamHz = if (maxFps > 0) min(maxFps, displayMaxHz) else displayMaxHz
                NativeBridge.nativeSetStreamPolicy(handle, maxFps, scalePct, bandwidthMode, targetKbps)
            } else {
                currentStreamHz = displayMaxHz
                if (desiredFps < displayMaxHz && streamModeWidth > 0 && streamModeHeight > 0) {
                    currentStreamHz = desiredFps
                    NativeBridge.nativeRequestMode(
                        handle,
                        streamModeWidth,
                        streamModeHeight,
                        desiredFps,
                        desiredFps * 1000,
                        -1,
                        -1
                    )
                }
            }
            NativeBridge.nativeSetVideoStatsEnabled(handle, true)
            NativeBridge.nativeStartAudio(handle, true, false)
            mainHandler.post {
                if (sessions.generation != gen || sessionHandle != handle) return@post
                pinStreamDisplayRate(currentStreamHz.toFloat())
                microphone = sessionMicrophone(handle)
                refreshSessionInputs(handle)
                updateVideoSurfaceLayout()
                tryStartVideoOnSurface()
                overlayView.requestRedraw()
                mainHandler.removeCallbacks(watchdogRunnable)
                mainHandler.postDelayed(watchdogRunnable, 150L)
                mainHandler.postDelayed({
                    if (sessions.generation == gen && streamingForeground && sessionHandle == handle) {
                        mouseController.engageIfWanted()
                    }
                }, 250L)
            }
        }
    }

    private fun tryStartVideoOnSurface() {
        val h = sessionHandle
        val surf = activeSurface
        if (!streamingForeground || h == 0L || surf == null || !surf.isValid || videoStarted) return
        val w = surfaceWidth.coerceAtLeast(videoSurface.width)
        val hPx = surfaceHeight.coerceAtLeast(videoSurface.height)
        val targetMode = pickStreamDisplayMode(currentStreamHz.toFloat())
        val panelFps = (targetMode?.refreshRate ?: panelRefreshRateHz()).roundToInt().coerceIn(30, 240)
        val display = activeDisplay()
        val appVsyncOffsetNs = display?.appVsyncOffsetNanos ?: 0L
        val presentationDeadlineNs = display?.presentationDeadlineNanos ?: 0L
        pinStreamDisplayRate(currentStreamHz.toFloat())
        val generation = videoStartGeneration.incrementAndGet()
        videoStarted = true
        streamExecutor.execute {
            if (sessionHandle != h || !surf.isValid || videoStartGeneration.get() != generation) {
                if (videoStartGeneration.get() == generation) {
                    videoStarted = false
                }
                return@execute
            }
            val mime = NativeBridge.nativeVideoMime(h)
            val picked = AndroidVideoDecoders.pickDecoder(mime)
            NativeBridge.nativeVideoDrain(h, false)
            NativeBridge.nativeStartVideo(
                handle = h,
                surface = surf,
                decoderName = picked?.name.orEmpty(),
                lowLatencyMode = true,
                lowLatencyFeature = picked?.lowLatencyFeature == true,
                decoderPixelRate = picked?.pixelRate ?: 0L,
                isTv = false,
                chromeOs = false,
                presentPriority = 0,
                smoothBuffer = 0,
                panelFps = panelFps,
                appVsyncOffsetNs = appVsyncOffsetNs,
                presentationDeadlineNs = presentationDeadlineNs,
                surfaceW = w,
                surfaceH = hPx
            )
            if (videoStartGeneration.get() == generation) {
                videoRunningGeneration = generation
            }
            mainHandler.post {
                if (awaitingFirstFrame && sessionHandle == h) {
                    CustomUiBridge.nativeSetStreamStage(4)
                    overlayView.requestRedraw()
                }
            }
        }
    }

    private fun teardownStream(deliberate: Boolean, errorMsg: String) {
        mainHandler.removeCallbacks(watchdogRunnable)
        cancelKeyRepeat()
        awaitingFirstFrame = false
        telemetryGate.reset()
        viewOnlyMode = false
        overlaySidebarOpen = false
        if (::mouseController.isInitialized) {
            mouseController.teardown()
        }
        if (::touchController.isInitialized) {
            touchController.reset()
        }
        stopSessionInputs()
        sessions.reset()
        videoStartGeneration.incrementAndGet()
        videoRunningGeneration = 0L
        videoStarted = false
        hostSupportsStreamPolicy = false
        hostSupportsClipboard = false
        streamModeWidth = 0
        streamModeHeight = 0
        streamVideoWidth = 0
        streamVideoHeight = 0
        CustomUiBridge.nativeStreamEnded(errorMsg)
        setStreamingUiState(false)
    }

    private fun armKeyRepeat(handle: Long, vk: Int) {
        cancelKeyRepeat()
        repeatVk = vk
        val delay = ViewConfiguration.getKeyRepeatDelay().toLong()
        val tick = object : Runnable {
            override fun run() {
                if (sessionHandle != handle || repeatVk != vk || !KeyCaptureService.capture.active) return
                NativeBridge.nativeSendKey(handle, vk, true, 0)
                keyRepeatHandler.postDelayed(this, delay)
            }
        }
        keyRepeatHandler.postDelayed(tick, ViewConfiguration.getKeyRepeatTimeout().toLong())
    }

    private fun cancelKeyRepeat() {
        repeatVk = 0
        keyRepeatHandler.removeCallbacksAndMessages(null)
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

        // Mouse side buttons arriving as consumer-page Back/Forward keys -> X1 / X2.
        mouseSideKeyDirection(event)?.let { back ->
            if (!down || event.repeatCount == 0) {
                mouseController.sideButtonKey(back, down)
            }
            return true
        }

        when (event.keyCode) {
            KeyEvent.KEYCODE_VOLUME_UP,
            KeyEvent.KEYCODE_VOLUME_DOWN,
            KeyEvent.KEYCODE_VOLUME_MUTE,
            KeyEvent.KEYCODE_POWER,
            KeyEvent.KEYCODE_HOME,
            KeyEvent.KEYCODE_APP_SWITCH -> return false
            KeyEvent.KEYCODE_ESCAPE -> {
                lastHardwareEscAt = android.os.SystemClock.uptimeMillis()
            }
            KeyEvent.KEYCODE_BACK -> {
                // Physical keyboards often map Esc to KEYCODE_BACK (with scancode 1, 158, 0, etc.);
                // forward that as VK_ESCAPE and stamp lastHardwareEscAt so OnBackPressed never pops.
                if (AndroidKeymap.isHardwareKeyboardBackAsEsc(event)) {
                    lastHardwareEscAt = android.os.SystemClock.uptimeMillis()
                } else {
                    if (event.isFromSource(InputDevice.SOURCE_MOUSE) ||
                        event.isFromSource(InputDevice.SOURCE_MOUSE_RELATIVE) ||
                        (event.flags and KeyEvent.FLAG_FALLBACK) != 0
                    ) {
                        return true
                    }
                    return false
                }
            }
            KeyEvent.KEYCODE_FORWARD -> {
                if (event.isFromSource(InputDevice.SOURCE_MOUSE) ||
                    event.isFromSource(InputDevice.SOURCE_MOUSE_RELATIVE) ||
                    (event.flags and KeyEvent.FLAG_FALLBACK) != 0
                ) {
                    return true
                }
            }
        }

        if (down && event.repeatCount == 0 &&
            event.isCtrlPressed && event.isAltPressed && event.isShiftPressed
        ) {
            when (event.keyCode) {
                KeyEvent.KEYCODE_O -> {
                    CustomUiBridge.nativeToggleSidebar()
                    overlayView.requestRedraw()
                    return true
                }
                KeyEvent.KEYCODE_Q -> {
                    mouseController.toggleCapture()
                    return true
                }
            }
        }

        val h = sessionHandle
        if (h == 0L) return false
        val vk = AndroidKeymap.toVk(event)
        if (vk != 0) {
            // Even in View-Only mode, consume hardware keys (including Esc) so they never trigger
            // Android back navigation or pop the sidebar unexpectedly.
            if (viewOnlyMode) return true
            val imeShift = event.deviceId == KeyCharacterMap.VIRTUAL_KEYBOARD &&
                event.isShiftPressed && vk != 0xA0 && vk != 0xA1
            if (down && imeShift) NativeBridge.nativeSendKey(h, 0xA0, true, 0)
            NativeBridge.nativeSendKey(h, vk, down, 0)
            if (!down && imeShift) NativeBridge.nativeSendKey(h, 0xA0, false, 0)
            val hardware = event.deviceId != KeyCharacterMap.VIRTUAL_KEYBOARD &&
                !event.isFromSource(InputDevice.SOURCE_GAMEPAD)
            if (KeyCaptureService.capture.active && hardware && !KeyEvent.isModifierKey(event.keyCode)) {
                if (down && event.repeatCount == 0) {
                    armKeyRepeat(h, vk)
                } else if (!down && vk == repeatVk) {
                    cancelKeyRepeat()
                }
            }
            return true
        }
        return false
    }

    private fun sendChord(keys: JSONArray?) {
        val h = sessionHandle
        if (!streamingForeground || h == 0L || viewOnlyMode || keys == null) return
        if (keys.length() !in 1..9) return
        val vks = IntArray(keys.length()) { keys.optInt(it) }
        if (vks.any { it !in 1..254 }) return
        for (vk in vks) NativeBridge.nativeSendKey(h, vk, true, 0)
        for (i in vks.indices.reversed()) NativeBridge.nativeSendKey(h, vks[i], false, 0)
    }

    private fun handleUiActions(actionsJson: String) {
        if (isDestroyed) return
        val arr = JSONArray(actionsJson)
        for (i in 0 until arr.length()) {
            val obj = arr.getJSONObject(i)
            when (obj.optString("type")) {
                "launch_stream" -> launchNativeStream(obj)
                "pick_toml_file" -> tomlPicker.launch(arrayOf("*/*"))
                "export_recap" -> {
                    val source = File(obj.optString("source"))
                    exportSource = source
                    runCatching { exportPicker.launch("PTFEnhanced.csv") }.onFailure { finishExport(2) }
                }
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
                "set_keyboard_access" -> keyboardAccess.choose(obj.optBoolean("enabled"))
                "toggle_soft_keyboard" -> overlayView.showSoftKeyboard(forStream = true)
                "hide_soft_keyboard" -> overlayView.hideSoftKeyboard()
                "send_chord" -> sendChord(obj.optJSONArray("vks"))
                "update_stream_policy" -> {
                    val h = sessionHandle
                    if (h != 0L) {
                        val maxFps = obj.optInt("max_fps", 0)
                        val scalePct = obj.optInt("scale_pct", 0)
                        val bandwidthMode = obj.optInt("bandwidth_mode", 0)
                        val targetKbps = obj.optInt("target_kbps", 0)
                        val panelHz = panelRefreshRateHz().roundToInt().coerceIn(30, 240)
                        val desiredHz = if (maxFps > 0) min(maxFps, panelHz) else panelHz
                        if (desiredHz != currentStreamHz) {
                            currentStreamHz = desiredHz
                            pinStreamDisplayRate(desiredHz.toFloat())
                        }
                        // Only trigger a display mode switch on legacy hosts or when raising
                        // above the display's current refresh rate; otherwise StreamPolicy
                        // updates encoder FPS in place with zero screen flash.
                        val needsModeSwitch = (!hostSupportsStreamPolicy || desiredHz > displayMaxHz) &&
                            streamModeWidth > 0 &&
                            streamModeHeight > 0 &&
                            desiredHz != displayMaxHz
                        if (needsModeSwitch) {
                            displayMaxHz = desiredHz
                            NativeBridge.nativeRequestMode(
                                h,
                                streamModeWidth,
                                streamModeHeight,
                                desiredHz,
                                desiredHz * 1000,
                                -1,
                                -1
                            )
                        }
                        if (hostSupportsStreamPolicy) {
                            NativeBridge.nativeSetStreamPolicy(
                                h,
                                maxFps,
                                scalePct,
                                bandwidthMode,
                                targetKbps
                            )
                        }
                    }
                }
                "set_mouse_mode" -> {
                    gameCaptureMode = obj.optBoolean("game_capture", false)
                    mouseController.onMouseModeChanged()
                }
                "set_touch_mode" -> {
                    touchModePref = obj.optString("touch_mode", "touchscreen").ifBlank { "touchscreen" }
                    touchController.reset()
                }
                "set_view_only" -> {
                    viewOnlyMode = obj.optBoolean("enabled", false)
                    updateKeyFocus(hasWindowFocus())
                    mouseController.onViewOnlyChanged(viewOnlyMode)
                    if (viewOnlyMode) touchController.reset()
                    refreshSessionInputs(sessionHandle)
                }
                "set_clipboard" -> {
                    clipboardRequested = obj.optBoolean("enabled", false)
                    refreshSessionInputs(sessionHandle)
                }
                "set_mic" -> {
                    micRequested = obj.optBoolean("enabled", false)
                    refreshSessionInputs(sessionHandle)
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
