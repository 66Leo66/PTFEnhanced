package io.unom.punktfunk.custom

import android.content.Context
import android.graphics.PixelFormat
import android.opengl.GLES30
import android.opengl.GLSurfaceView
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.text.InputType
import android.view.Choreographer
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.WindowInsets
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputMethodManager
import io.unom.punktfunk.kit.NativeBridge
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.concurrent.atomic.AtomicBoolean
import javax.microedition.khronos.egl.EGLConfig
import javax.microedition.khronos.opengles.GL10
import kotlin.math.roundToInt

/**
 * Hardware-accelerated OpenGL ES 3.0 view rendering shared Rust `custom/client-ui` (`egui`).
 *
 * Uses `RENDERMODE_WHEN_DIRTY` and VSync-paced `Choreographer` callbacks so animations, touch
 * scrolling, and popups run at 60-120 FPS on the GL thread while idle frames cost 0% GPU/CPU.
 */
class EguiGlView(
    context: Context,
    private val onActions: (String) -> Unit,
    private val onStreamTouch: (MotionEvent) -> Unit = {},
    private val onStreamMouse: (MotionEvent) -> Unit = {},
    private val onStreamMouseTouch: (MotionEvent) -> Unit = {},
    private val onStreamCapturedMouse: (MotionEvent) -> Unit = {},
    private val shouldRouteKeysToStream: () -> Boolean = { false },
    private val onStreamText: (String) -> Unit = {},
    private val onStreamKey: (KeyEvent) -> Boolean = { false },
    private val onOverlayFlagsChanged: (inStream: Boolean, sidebarOpen: Boolean) -> Unit = { _, _ -> }
) : GLSurfaceView(context) {

    private val mainHandler = Handler(Looper.getMainLooper())
    private val vsyncPending = AtomicBoolean(false)
    private var primaryPointerId = -1
    @Volatile
    private var lastWantsKeyboard = false
    @Volatile
    private var streamImeRequested = false
    @Volatile
    private var lastInStream = false
    @Volatile
    private var lastSidebarOpen = false
    private var overlayOwnsGesture = true

    private val vsyncCallback = Choreographer.FrameCallback {
        vsyncPending.set(false)
        requestRender()
    }

    private val delayedRenderRunnable = Runnable {
        requestRender()
    }

    init {
        isFocusable = true
        isFocusableInTouchMode = true
        setEGLContextClientVersion(3)
        setEGLConfigChooser(8, 8, 8, 8, 0, 0)
        holder.setFormat(PixelFormat.TRANSLUCENT)
        setZOrderMediaOverlay(true)
        setRenderer(RendererImpl())
        renderMode = RENDERMODE_WHEN_DIRTY
    }

    fun requestRedraw() {
        requestRender()
    }

    fun setStreamingUnbuffered(active: Boolean) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            requestUnbufferedDispatch(if (active) STREAM_UNBUFFERED_SOURCES else 0)
        }
        streamImeRequested = false
        if (active) {
            lastWantsKeyboard = false
            mainHandler.post { hideSoftKeyboard() }
        }
    }

    fun isStreamImeOpen(): Boolean = streamImeRequested

    fun isOverlaySidebarOpen(): Boolean = lastSidebarOpen

    fun showSoftKeyboard(forStream: Boolean = false) {
        if (forStream) {
            streamImeRequested = true
        }
        requestFocus()
        val imm = context.getSystemService(Context.INPUT_METHOD_SERVICE) as InputMethodManager
        imm.restartInput(this)
        imm.showSoftInput(this, InputMethodManager.SHOW_IMPLICIT)
    }

    fun hideSoftKeyboard() {
        streamImeRequested = false
        val imm = context.getSystemService(Context.INPUT_METHOD_SERVICE) as InputMethodManager
        imm.hideSoftInputFromWindow(windowToken, 0)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            windowInsetsController?.hide(WindowInsets.Type.ime())
        }
        imm.restartInput(this)
    }

    override fun onWindowFocusChanged(hasWindowFocus: Boolean) {
        super.onWindowFocusChanged(hasWindowFocus)
        if (hasWindowFocus && shouldRouteKeysToStream() && !streamImeRequested && !lastWantsKeyboard) {
            hideSoftKeyboard()
        }
    }

    override fun onPause() {
        mainHandler.removeCallbacks(delayedRenderRunnable)
        vsyncPending.set(false)
        super.onPause()
    }

    // Only claim text-editor status when an egui input or explicit sidebar soft keyboard is active;
    // returning true unconditionally causes GBoard to attach its hardware-keyboard toolbar pill.
    override fun onCheckIsTextEditor(): Boolean = streamImeRequested || lastWantsKeyboard

    private fun routeToStream(): Boolean = shouldRouteKeysToStream() && !lastWantsKeyboard

    override fun onCreateInputConnection(outAttrs: EditorInfo): InputConnection? {
        if (!streamImeRequested && !lastWantsKeyboard) {
            return null
        }
        outAttrs.inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
        outAttrs.imeOptions = EditorInfo.IME_FLAG_NO_FULLSCREEN or EditorInfo.IME_ACTION_DONE
        return object : BaseInputConnection(this, false) {
            override fun commitText(text: CharSequence?, newCursorPosition: Int): Boolean {
                val str = text?.toString().orEmpty()
                if (str.isNotEmpty()) {
                    if (routeToStream()) {
                        onStreamText(str)
                    } else {
                        CustomUiBridge.nativeTextInput(str)
                        requestRender()
                    }
                }
                return true
            }

            override fun deleteSurroundingText(beforeLength: Int, afterLength: Int): Boolean {
                if (beforeLength > 0) {
                    repeat(beforeLength) {
                        if (routeToStream()) {
                            onStreamKey(KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DEL))
                            onStreamKey(KeyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_DEL))
                        } else {
                            CustomUiBridge.nativeKeyEvent(KeyEvent.KEYCODE_DEL, true)
                            CustomUiBridge.nativeKeyEvent(KeyEvent.KEYCODE_DEL, false)
                        }
                    }
                    if (!routeToStream()) requestRender()
                }
                if (afterLength > 0) {
                    repeat(afterLength) {
                        if (routeToStream()) {
                            onStreamKey(KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_FORWARD_DEL))
                            onStreamKey(KeyEvent(KeyEvent.ACTION_UP, KeyEvent.KEYCODE_FORWARD_DEL))
                        } else {
                            CustomUiBridge.nativeKeyEvent(KeyEvent.KEYCODE_FORWARD_DEL, true)
                            CustomUiBridge.nativeKeyEvent(KeyEvent.KEYCODE_FORWARD_DEL, false)
                        }
                    }
                    if (!routeToStream()) requestRender()
                }
                return true
            }

            override fun sendKeyEvent(event: KeyEvent): Boolean {
                if (handleSoftKey(event)) {
                    return true
                }
                return super.sendKeyEvent(event)
            }
        }
    }

    override fun onKeyPreIme(keyCode: Int, event: KeyEvent): Boolean {
        if (routeToStream() && !streamImeRequested && onStreamKey(event)) {
            return true
        }
        if (keyCode == KeyEvent.KEYCODE_BACK && streamImeRequested && event.action == KeyEvent.ACTION_UP) {
            streamImeRequested = false
            val imm = context.getSystemService(Context.INPUT_METHOD_SERVICE) as? InputMethodManager
            imm?.restartInput(this)
        }
        return super.onKeyPreIme(keyCode, event)
    }

    override fun onKeyDown(keyCode: Int, event: KeyEvent): Boolean {
        if (handleSoftKey(event)) return true
        return super.onKeyDown(keyCode, event)
    }

    override fun onKeyUp(keyCode: Int, event: KeyEvent): Boolean {
        if (handleSoftKey(event)) return true
        return super.onKeyUp(keyCode, event)
    }

    private fun handleSoftKey(event: KeyEvent): Boolean {
        if (routeToStream()) {
            if (onStreamKey(event)) return true
            if (event.action == KeyEvent.ACTION_DOWN) {
                val ch = event.unicodeChar
                if (ch != 0 && !Character.isISOControl(ch)) {
                    onStreamText(String(Character.toChars(ch)))
                    return true
                }
            }
            return false
        }

        val pressed = event.action == KeyEvent.ACTION_DOWN
        val released = event.action == KeyEvent.ACTION_UP
        if (!pressed && !released) return false

        when (event.keyCode) {
            KeyEvent.KEYCODE_DEL,
            KeyEvent.KEYCODE_FORWARD_DEL,
            KeyEvent.KEYCODE_ENTER,
            KeyEvent.KEYCODE_NUMPAD_ENTER,
            KeyEvent.KEYCODE_TAB,
            KeyEvent.KEYCODE_ESCAPE,
            KeyEvent.KEYCODE_DPAD_UP,
            KeyEvent.KEYCODE_DPAD_DOWN,
            KeyEvent.KEYCODE_DPAD_LEFT,
            KeyEvent.KEYCODE_DPAD_RIGHT,
            KeyEvent.KEYCODE_MOVE_HOME,
            KeyEvent.KEYCODE_MOVE_END -> {
                CustomUiBridge.nativeKeyEvent(event.keyCode, pressed)
                requestRender()
                return true
            }
        }
        if (pressed) {
            val ch = event.unicodeChar
            if (ch != 0 && !Character.isISOControl(ch)) {
                CustomUiBridge.nativeTextInput(String(Character.toChars(ch)))
                requestRender()
                return true
            }
        }
        return false
    }

    override fun onCapturedPointerEvent(event: MotionEvent): Boolean {
        // Captured physical mouse always controls the session even while the sidebar menu is open.
        onStreamCapturedMouse(event)
        return true
    }

    override fun onGenericMotionEvent(event: MotionEvent): Boolean {
        if (isPhysicalMouseEvent(event)) {
            if (lastInStream && !lastSidebarOpen) {
                onStreamMouse(event)
                return true
            }
            val density = resources.displayMetrics.density.coerceAtLeast(1f)
            val consumed = CustomUiBridge.nativeOverlayConsumesPointer(
                event.x / density,
                event.y / density,
                true
            )
            if (!consumed) {
                onStreamMouse(event)
                return true
            }
        }
        return super.onGenericMotionEvent(event)
    }

    override fun onTouchEvent(event: MotionEvent): Boolean {
        val density = resources.displayMetrics.density.coerceAtLeast(1f)
        val action = event.actionMasked
        val isMouse = isPhysicalMouseEvent(event)

        if (action == MotionEvent.ACTION_DOWN) {
            overlayOwnsGesture = if (isMouse && lastInStream && !lastSidebarOpen) {
                false
            } else {
                CustomUiBridge.nativeOverlayConsumesPointer(
                    event.x / density,
                    event.y / density,
                    isMouse
                )
            }
        }

        if (!overlayOwnsGesture) {
            if (isMouse) {
                onStreamMouseTouch(event)
            } else {
                onStreamTouch(event)
            }
            if (action == MotionEvent.ACTION_UP || action == MotionEvent.ACTION_CANCEL) {
                overlayOwnsGesture = true
            }
            return true
        }

        when (action) {
            MotionEvent.ACTION_DOWN -> {
                val pid = event.getPointerId(0)
                primaryPointerId = pid
                CustomUiBridge.nativeTouch(pid, action, true, event.x / density, event.y / density)
            }
            MotionEvent.ACTION_POINTER_DOWN -> {
                val idx = event.actionIndex
                val pid = event.getPointerId(idx)
                CustomUiBridge.nativeTouch(
                    pid,
                    action,
                    false,
                    event.getX(idx) / density,
                    event.getY(idx) / density
                )
            }
            MotionEvent.ACTION_MOVE -> {
                for (i in 0 until event.pointerCount) {
                    val pid = event.getPointerId(i)
                    CustomUiBridge.nativeTouch(
                        pid,
                        action,
                        pid == primaryPointerId,
                        event.getX(i) / density,
                        event.getY(i) / density
                    )
                }
            }
            MotionEvent.ACTION_POINTER_UP -> {
                val idx = event.actionIndex
                val pid = event.getPointerId(idx)
                val isPrimary = pid == primaryPointerId
                if (isPrimary) {
                    primaryPointerId = -1
                }
                CustomUiBridge.nativeTouch(
                    pid,
                    action,
                    isPrimary,
                    event.getX(idx) / density,
                    event.getY(idx) / density
                )
            }
            MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                val idx = event.actionIndex
                val pid = event.getPointerId(idx)
                val isPrimary = pid == primaryPointerId || event.pointerCount <= 1
                primaryPointerId = -1
                CustomUiBridge.nativeTouch(
                    pid,
                    action,
                    isPrimary,
                    event.getX(idx) / density,
                    event.getY(idx) / density
                )
            }
        }
        requestRender()
        return true
    }

    private fun scheduleRepaint(delayMs: Int) {
        if (delayMs < 0) return
        if (delayMs == 0) {
            if (vsyncPending.compareAndSet(false, true)) {
                mainHandler.post {
                    Choreographer.getInstance().postFrameCallback(vsyncCallback)
                }
            }
        } else {
            mainHandler.removeCallbacks(delayedRenderRunnable)
            mainHandler.postDelayed(delayedRenderRunnable, delayMs.toLong())
        }
    }

    private fun syncKeyboardState(wantsKeyboard: Boolean) {
        if (wantsKeyboard == lastWantsKeyboard) return
        lastWantsKeyboard = wantsKeyboard
        mainHandler.post {
            if (wantsKeyboard) {
                showSoftKeyboard()
            } else {
                hideSoftKeyboard()
            }
        }
    }

    private inner class RendererImpl : Renderer {
        private var peak = 0f
        private var fbWidth = 1
        private var fbHeight = 1
        private var maxTexSize = 4096

        private var program = 0
        private var uScreenSizeLoc = -1
        private var uSamplerLoc = -1
        private var vao = 0
        private var vbo = 0
        private var ebo = 0

        private val glTextures = HashMap<Long, Int>()
        private var vtxScratch: ByteBuffer = ByteBuffer.allocateDirect(64 * 1024)
        private var idxScratch: ByteBuffer = ByteBuffer.allocateDirect(32 * 1024)
        private var texScratch: ByteBuffer = ByteBuffer.allocateDirect(64 * 1024)

        override fun onSurfaceCreated(gl: GL10?, config: EGLConfig?) {
            glTextures.clear()

            val maxArr = IntArray(1)
            GLES30.glGetIntegerv(GLES30.GL_MAX_TEXTURE_SIZE, maxArr, 0)
            maxTexSize = maxArr[0].coerceIn(2048, 8192)

            GLES30.glPixelStorei(GLES30.GL_UNPACK_ALIGNMENT, 1)
            program = buildProgram(VERTEX_SHADER, FRAGMENT_SHADER)
            uScreenSizeLoc = GLES30.glGetUniformLocation(program, "u_screen_size")
            uSamplerLoc = GLES30.glGetUniformLocation(program, "u_sampler")

            val vaos = IntArray(1)
            GLES30.glGenVertexArrays(1, vaos, 0)
            vao = vaos[0]

            val bufs = IntArray(2)
            GLES30.glGenBuffers(2, bufs, 0)
            vbo = bufs[0]
            ebo = bufs[1]

            GLES30.glBindVertexArray(vao)
            GLES30.glBindBuffer(GLES30.GL_ARRAY_BUFFER, vbo)
            GLES30.glBindBuffer(GLES30.GL_ELEMENT_ARRAY_BUFFER, ebo)

            // Interleaved 20-byte vertex: pos(2f) @ 0, uv(2f) @ 8, sRGBA(4ub norm) @ 16.
            GLES30.glEnableVertexAttribArray(0)
            GLES30.glVertexAttribPointer(0, 2, GLES30.GL_FLOAT, false, VERTEX_STRIDE, 0)
            GLES30.glEnableVertexAttribArray(1)
            GLES30.glVertexAttribPointer(1, 2, GLES30.GL_FLOAT, false, VERTEX_STRIDE, 8)
            GLES30.glEnableVertexAttribArray(2)
            GLES30.glVertexAttribPointer(2, 4, GLES30.GL_UNSIGNED_BYTE, true, VERTEX_STRIDE, 16)

            GLES30.glBindVertexArray(0)

            CustomUiBridge.nativeOnSurfaceCreated()
        }

        override fun onSurfaceChanged(gl: GL10?, width: Int, height: Int) {
            fbWidth = width.coerceAtLeast(1)
            fbHeight = height.coerceAtLeast(1)
            GLES30.glViewport(0, 0, fbWidth, fbHeight)
            requestRender()
        }

        override fun onDrawFrame(gl: GL10?) {
            val density = resources.displayMetrics.density.coerceAtLeast(1f)
            val pkt = CustomUiBridge.nativeRenderGlFrame(fbWidth, fbHeight, density, maxTexSize, peak)
            if (pkt.size < HEADER_BYTES) return

            val buf = ByteBuffer.wrap(pkt).order(ByteOrder.LITTLE_ENDIAN)
            val magic = buf.int
            if (magic != PACKET_MAGIC) return

            val repaintDelayMs = buf.int
            val flags = buf.int
            if (lastInStream || (flags and FLAG_IN_STREAM) != 0) {
                peak = NativeBridge.nativeSyncPlayback((flags ushr PLAYBACK_SHIFT) and 0xff)
            }
            val ppp = buf.float.coerceAtLeast(0.5f)
            val texSetCount = buf.int
            val texFreeCount = buf.int
            val meshCount = buf.int

            // 1. Apply incremental texture uploads (full or sub-region).
            for (i in 0 until texSetCount) {
                val texId = buf.long
                val isSub = buf.int != 0
                val posX = buf.int
                val posY = buf.int
                val w = buf.int
                val h = buf.int
                val byteLen = w * h * 4
                val offset = buf.position()
                buf.position(offset + byteLen)
                uploadTexture(texId, isSub, posX, posY, w, h, pkt, offset, byteLen)
            }

            // 2. Delete freed textures.
            for (i in 0 until texFreeCount) {
                val texId = buf.long
                glTextures.remove(texId)?.let { glId ->
                    GLES30.glDeleteTextures(1, intArrayOf(glId), 0)
                }
            }

            // 3. Draw clipped egui meshes with premultiplied alpha blending.
            GLES30.glViewport(0, 0, fbWidth, fbHeight)
            GLES30.glDisable(GLES30.GL_SCISSOR_TEST)
            GLES30.glClearColor(0f, 0f, 0f, 0f)
            GLES30.glClear(GLES30.GL_COLOR_BUFFER_BIT)

            GLES30.glDisable(GLES30.GL_DEPTH_TEST)
            GLES30.glDisable(GLES30.GL_CULL_FACE)
            GLES30.glEnable(GLES30.GL_BLEND)
            GLES30.glBlendEquationSeparate(GLES30.GL_FUNC_ADD, GLES30.GL_FUNC_ADD)
            GLES30.glBlendFuncSeparate(
                GLES30.GL_ONE,
                GLES30.GL_ONE_MINUS_SRC_ALPHA,
                GLES30.GL_ONE_MINUS_DST_ALPHA,
                GLES30.GL_ONE
            )
            GLES30.glEnable(GLES30.GL_SCISSOR_TEST)

            GLES30.glUseProgram(program)
            GLES30.glUniform2f(uScreenSizeLoc, fbWidth.toFloat() / ppp, fbHeight.toFloat() / ppp)
            GLES30.glUniform1i(uSamplerLoc, 0)
            GLES30.glActiveTexture(GLES30.GL_TEXTURE0)
            GLES30.glBindVertexArray(vao)

            for (i in 0 until meshCount) {
                val texId = buf.long
                val clipMinX = buf.float
                val clipMinY = buf.float
                val clipMaxX = buf.float
                val clipMaxY = buf.float
                val vtxCount = buf.int
                val idxCount = buf.int

                val vtxBytes = vtxCount * VERTEX_STRIDE
                val vtxOffset = buf.position()
                buf.position(vtxOffset + vtxBytes)

                val idxBytes = idxCount * 4
                val idxOffset = buf.position()
                buf.position(idxOffset + idxBytes)

                val glTex = glTextures[texId] ?: continue

                val sx0 = (clipMinX * ppp).coerceIn(0f, fbWidth.toFloat()).roundToInt()
                val sy0 = (clipMinY * ppp).coerceIn(0f, fbHeight.toFloat()).roundToInt()
                val sx1 = (clipMaxX * ppp).coerceIn(0f, fbWidth.toFloat()).roundToInt()
                val sy1 = (clipMaxY * ppp).coerceIn(0f, fbHeight.toFloat()).roundToInt()
                val sw = sx1 - sx0
                val sh = sy1 - sy0
                if (sw <= 0 || sh <= 0) continue

                GLES30.glScissor(sx0, fbHeight - sy1, sw, sh)
                GLES30.glBindTexture(GLES30.GL_TEXTURE_2D, glTex)

                vtxScratch = ensureDirect(vtxScratch, vtxBytes)
                vtxScratch.clear()
                vtxScratch.put(pkt, vtxOffset, vtxBytes)
                vtxScratch.flip()
                GLES30.glBindBuffer(GLES30.GL_ARRAY_BUFFER, vbo)
                GLES30.glBufferData(
                    GLES30.GL_ARRAY_BUFFER,
                    vtxBytes,
                    vtxScratch,
                    GLES30.GL_STREAM_DRAW
                )

                idxScratch = ensureDirect(idxScratch, idxBytes)
                idxScratch.clear()
                idxScratch.put(pkt, idxOffset, idxBytes)
                idxScratch.flip()
                GLES30.glBindBuffer(GLES30.GL_ELEMENT_ARRAY_BUFFER, ebo)
                GLES30.glBufferData(
                    GLES30.GL_ELEMENT_ARRAY_BUFFER,
                    idxBytes,
                    idxScratch,
                    GLES30.GL_STREAM_DRAW
                )

                GLES30.glDrawElements(GLES30.GL_TRIANGLES, idxCount, GLES30.GL_UNSIGNED_INT, 0)
            }

            GLES30.glBindVertexArray(0)
            GLES30.glDisable(GLES30.GL_SCISSOR_TEST)

            // 4. Parse trailing JSON actions and dispatch on main thread.
            if (buf.remaining() >= 4) {
                val jsonLen = buf.int
                if (jsonLen > 2 && buf.remaining() >= jsonLen) {
                    val json = String(pkt, buf.position(), jsonLen, Charsets.UTF_8)
                    if (json != "[]") {
                        mainHandler.post { onActions(json) }
                    }
                }
            }

            val inStream = (flags and FLAG_IN_STREAM) != 0
            val sidebarOpen = (flags and FLAG_SIDEBAR_OPEN) != 0
            if (inStream != lastInStream || sidebarOpen != lastSidebarOpen) {
                lastInStream = inStream
                lastSidebarOpen = sidebarOpen
                mainHandler.post { onOverlayFlagsChanged(inStream, sidebarOpen) }
            }
            syncKeyboardState((flags and FLAG_WANTS_KEYBOARD) != 0)
            scheduleRepaint(repaintDelayMs)
        }

        private fun uploadTexture(
            texId: Long,
            isSub: Boolean,
            posX: Int,
            posY: Int,
            w: Int,
            h: Int,
            src: ByteArray,
            offset: Int,
            byteLen: Int
        ) {
            texScratch = ensureDirect(texScratch, byteLen)
            texScratch.clear()
            texScratch.put(src, offset, byteLen)
            texScratch.flip()

            var glTex = glTextures[texId]
            val created = glTex == null
            if (glTex == null) {
                val ids = IntArray(1)
                GLES30.glGenTextures(1, ids, 0)
                glTex = ids[0]
                glTextures[texId] = glTex
            }

            GLES30.glBindTexture(GLES30.GL_TEXTURE_2D, glTex)
            if (created) {
                GLES30.glTexParameteri(
                    GLES30.GL_TEXTURE_2D,
                    GLES30.GL_TEXTURE_MIN_FILTER,
                    GLES30.GL_LINEAR
                )
                GLES30.glTexParameteri(
                    GLES30.GL_TEXTURE_2D,
                    GLES30.GL_TEXTURE_MAG_FILTER,
                    GLES30.GL_LINEAR
                )
                GLES30.glTexParameteri(
                    GLES30.GL_TEXTURE_2D,
                    GLES30.GL_TEXTURE_WRAP_S,
                    GLES30.GL_CLAMP_TO_EDGE
                )
                GLES30.glTexParameteri(
                    GLES30.GL_TEXTURE_2D,
                    GLES30.GL_TEXTURE_WRAP_T,
                    GLES30.GL_CLAMP_TO_EDGE
                )
            }

            if (isSub && !created) {
                GLES30.glTexSubImage2D(
                    GLES30.GL_TEXTURE_2D,
                    0,
                    posX,
                    posY,
                    w,
                    h,
                    GLES30.GL_RGBA,
                    GLES30.GL_UNSIGNED_BYTE,
                    texScratch
                )
            } else {
                GLES30.glTexImage2D(
                    GLES30.GL_TEXTURE_2D,
                    0,
                    GLES30.GL_RGBA8,
                    w,
                    h,
                    0,
                    GLES30.GL_RGBA,
                    GLES30.GL_UNSIGNED_BYTE,
                    texScratch
                )
            }
        }
    }

    companion object {
        private const val PACKET_MAGIC = 0x31474650
        private const val HEADER_BYTES = 28
        private const val VERTEX_STRIDE = 20
        private const val PLAYBACK_SHIFT = 8
        private const val FLAG_WANTS_KEYBOARD = 1 shl 0
        private const val FLAG_IN_STREAM = 1 shl 1
        private const val FLAG_SIDEBAR_OPEN = 1 shl 2

        private const val VERTEX_SHADER = """#version 300 es
precision highp float;
uniform vec2 u_screen_size;
layout(location = 0) in vec2 a_pos;
layout(location = 1) in vec2 a_uv;
layout(location = 2) in vec4 a_color;
out highp vec2 v_uv;
out mediump vec4 v_color;
void main() {
    vec2 ndc = vec2(
        2.0 * a_pos.x / u_screen_size.x - 1.0,
        1.0 - 2.0 * a_pos.y / u_screen_size.y
    );
    gl_Position = vec4(ndc, 0.0, 1.0);
    v_uv = a_uv;
    v_color = a_color;
}
"""

        // High-precision UVs prevent texel quantization blur on 2048-8192px HiDPI font atlases.
        private const val FRAGMENT_SHADER = """#version 300 es
precision highp float;
uniform sampler2D u_sampler;
in highp vec2 v_uv;
in mediump vec4 v_color;
out mediump vec4 o_color;
void main() {
    o_color = v_color * texture(u_sampler, v_uv);
}
"""

        private fun ensureDirect(existing: ByteBuffer, needBytes: Int): ByteBuffer {
            if (existing.capacity() >= needBytes) return existing
            val next = (needBytes * 3 / 2).coerceAtLeast(64 * 1024)
            return ByteBuffer.allocateDirect(next)
        }

        private fun compileShader(type: Int, src: String): Int {
            val shader = GLES30.glCreateShader(type)
            GLES30.glShaderSource(shader, src)
            GLES30.glCompileShader(shader)
            val status = IntArray(1)
            GLES30.glGetShaderiv(shader, GLES30.GL_COMPILE_STATUS, status, 0)
            if (status[0] == 0) {
                val log = GLES30.glGetShaderInfoLog(shader)
                GLES30.glDeleteShader(shader)
                throw IllegalStateException("GLES30 shader compile failed: $log")
            }
            return shader
        }

        private fun buildProgram(vsSrc: String, fsSrc: String): Int {
            val vs = compileShader(GLES30.GL_VERTEX_SHADER, vsSrc)
            val fs = compileShader(GLES30.GL_FRAGMENT_SHADER, fsSrc)
            val prog = GLES30.glCreateProgram()
            GLES30.glAttachShader(prog, vs)
            GLES30.glAttachShader(prog, fs)
            GLES30.glLinkProgram(prog)
            val status = IntArray(1)
            GLES30.glGetProgramiv(prog, GLES30.GL_LINK_STATUS, status, 0)
            GLES30.glDeleteShader(vs)
            GLES30.glDeleteShader(fs)
            if (status[0] == 0) {
                val log = GLES30.glGetProgramInfoLog(prog)
                GLES30.glDeleteProgram(prog)
                throw IllegalStateException("GLES30 program link failed: $log")
            }
            return prog
        }
    }
}
