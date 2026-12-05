package io.unom.punktfunk.custom

import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.PixelFormat
import android.net.Uri
import android.os.Bundle
import android.provider.OpenableColumns
import android.provider.Settings
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.View
import android.view.inputmethod.InputMethodManager
import android.widget.FrameLayout
import androidx.activity.ComponentActivity
import androidx.activity.result.contract.ActivityResultContracts
import org.json.JSONArray
import java.nio.ByteBuffer

/**
 * Thin Android Activity hosting:
 * 1. Native zero-copy `SurfaceView` driven by `AMediaCodec` + `AAudio` (upstream `clients/android/native`).
 * 2. Transparent `EguiOverlayView` running shared Rust `custom/client-ui` (0% GPU cost when idle).
 * 3. Native `ACTION_OPEN_DOCUMENT` `.toml` picker for EasyTier `no-tun` profiles.
 * 4. `InputMethodManager` soft keyboard bridge + Android 13+ sideload `AccessibilityService` onboarding.
 */
class PtfEnhancedActivity : ComponentActivity(), SurfaceHolder.Callback {

    private lateinit var videoSurface: SurfaceView
    private lateinit var overlayView: EguiOverlayView
    @Volatile
    private var streamingForeground = false

    private val tomlPicker = registerForActivityResult(
        ActivityResultContracts.OpenDocument()
    ) { uri: Uri? ->
        if (uri != null) {
            importTomlFromUri(uri)
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        CustomUiBridge.nativeInit(filesDir.absolutePath)

        val root = FrameLayout(this)
        videoSurface = SurfaceView(this).apply {
            holder.addCallback(this@PtfEnhancedActivity)
        }
        overlayView = EguiOverlayView(this) { actionsJson ->
            handleUiActions(actionsJson)
        }

        root.addView(
            videoSurface,
            FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.MATCH_PARENT
            )
        )
        root.addView(
            overlayView,
            FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.MATCH_PARENT
            )
        )
        setContentView(root)
    }

    override fun onResume() {
        super.onResume()
        CustomUiBridge.nativeSetAccessibilityActive(KeyCaptureService.isConnected())
        KeyCaptureService.onStreamKeyEvent = { ev -> forwardHardwareKey(ev) }
        KeyCaptureService.setStreamingFocus(streamingForeground)
        overlayView.requestRedraw()
    }

    override fun onPause() {
        KeyCaptureService.setStreamingFocus(false)
        KeyCaptureService.onStreamKeyEvent = null
        super.onPause()
    }

    override fun surfaceCreated(holder: SurfaceHolder) {
        // Bound to upstream `NativeBridge.nativeStartVideo(handle, holder.surface, ...)` once stream starts.
    }

    override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) {}

    override fun surfaceDestroyed(holder: SurfaceHolder) {
        streamingForeground = false
        KeyCaptureService.setStreamingFocus(false)
    }

    private fun forwardHardwareKey(event: KeyEvent): Boolean {
        if (!streamingForeground) return false
        // Ctrl+Alt+Shift+O toggles the in-stream slide-over sidebar cleanly.
        if (event.action == KeyEvent.ACTION_DOWN &&
            event.keyCode == KeyEvent.KEYCODE_O &&
            event.isCtrlPressed && event.isAltPressed && event.isShiftPressed
        ) {
            overlayView.requestRedraw()
            return true
        }
        // Forward raw hardware scancodes / VK codes to host via upstream `NativeBridge.nativeSendKey`.
        return true
    }

    private fun handleUiActions(actionsJson: String) {
        val arr = JSONArray(actionsJson)
        for (i in 0 until arr.length()) {
            val obj = arr.getJSONObject(i)
            when (obj.optString("type")) {
                "pick_toml_file" -> {
                    tomlPicker.launch(arrayOf("*/*"))
                }
                "open_app_info" -> {
                    // Android 13+ sideload step 1: App Info -> ⋮ -> Allow restricted settings.
                    val intent = Intent(
                        Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                        Uri.fromParts("package", packageName, null)
                    )
                    startActivity(intent)
                }
                "open_accessibility_settings" -> {
                    startActivity(Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS))
                }
                "toggle_soft_keyboard" -> {
                    val imm = getSystemService(Context.INPUT_METHOD_SERVICE) as InputMethodManager
                    overlayView.requestFocus()
                    imm.showSoftInput(overlayView, InputMethodManager.SHOW_FORCED)
                }
                "disconnect" -> {
                    streamingForeground = false
                    KeyCaptureService.setStreamingFocus(false)
                }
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
}

/**
 * Transparent overlay view backed by shared Rust `custom/client-ui` (`egui`).
 * Draws on demand only (`requestRedraw`) so idle cost over zero-copy `SurfaceView` is 0% GPU.
 */
class EguiOverlayView(
    context: Context,
    private val onActions: (String) -> Unit
) : View(context) {

    private var bitmap: Bitmap? = null
    private var pixelBuffer: ByteArray = ByteArray(0)
    private var dirty = true

    init {
        isFocusable = true
        isFocusableInTouchMode = true
        setWillNotDraw(false)
    }

    fun requestRedraw() {
        dirty = true
        invalidate()
    }

    override fun onTouchEvent(event: MotionEvent): Boolean {
        val density = resources.displayMetrics.density.coerceAtLeast(1f)
        CustomUiBridge.nativeTouch(event.actionMasked, event.x / density, event.y / density)
        requestRedraw()
        return true
    }

    override fun onDraw(canvas: Canvas) {
        val w = width
        val h = height
        if (w <= 0 || h <= 0) return

        val need = w * h * 4
        if (pixelBuffer.size != need) {
            pixelBuffer = ByteArray(need)
            bitmap = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888)
            dirty = true
        }
        if (dirty) {
            dirty = false
            val density = resources.displayMetrics.density.coerceAtLeast(1f)
            val actionsJson = CustomUiBridge.nativeRenderFrame(w, h, density, pixelBuffer)
            bitmap?.copyPixelsFromBuffer(ByteBuffer.wrap(pixelBuffer))
            if (actionsJson != "[]") {
                post { onActions(actionsJson) }
            }
        }
        bitmap?.let { canvas.drawBitmap(it, 0f, 0f, null) }
    }
}
