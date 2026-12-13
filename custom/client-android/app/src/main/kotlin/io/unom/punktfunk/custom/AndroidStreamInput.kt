package io.unom.punktfunk.custom

import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.view.InputDevice
import android.view.KeyEvent
import android.view.MotionEvent
import io.unom.punktfunk.kit.NativeBridge
import kotlin.math.abs
import kotlin.math.hypot
import kotlin.math.roundToInt

/** Sources unbuffered during an active stream (matches upstream `StreamWindow.kt`). */
internal const val STREAM_UNBUFFERED_SOURCES =
    InputDevice.SOURCE_CLASS_POINTER or
        InputDevice.SOURCE_CLASS_JOYSTICK or
        InputDevice.SOURCE_CLASS_TRACKBALL or
        InputDevice.SOURCE_CLASS_POSITION

private const val BACK_ECHO_MS = 300L
private const val ENGAGE_PRESS_MS = 100L

private const val TAP_SLOP_DP = 10f
private const val TAP_MAX_MS = 260L
private const val TAP_DRAG_MS = 250L
private const val LONG_PRESS_MS = 500L
private const val POINTER_SENS = 1.3f
private const val ACCEL_GAIN = 0.6f
private const val ACCEL_SPEED_FLOOR = 0.3f
private const val ACCEL_MAX = 3.0f

internal fun hasPhysicalMouse(): Boolean = InputDevice.getDeviceIds().any { id ->
    InputDevice.getDevice(id)?.supportsSource(InputDevice.SOURCE_MOUSE) == true
}

internal fun isPhysicalMouseEvent(event: MotionEvent): Boolean {
    if (event.isFromSource(InputDevice.SOURCE_MOUSE) ||
        event.isFromSource(InputDevice.SOURCE_MOUSE_RELATIVE)
    ) {
        return true
    }
    return event.pointerCount > 0 && event.getToolType(0) == MotionEvent.TOOL_TYPE_MOUSE
}

/** GameStream / Punktfunk wire button IDs: 1=left, 2=middle, 3=right, 4=X1, 5=X2. */
internal fun androidButtonToWire(actionButton: Int): Int = when (actionButton) {
    MotionEvent.BUTTON_PRIMARY -> 1
    MotionEvent.BUTTON_TERTIARY -> 2
    MotionEvent.BUTTON_SECONDARY -> 3
    MotionEvent.BUTTON_BACK -> 4
    MotionEvent.BUTTON_FORWARD -> 5
    else -> 0
}

/**
 * Consumer-page Bluetooth mouse Back/Forward key detection (matches upstream `MouseInput.kt`).
 * Returns `true` for Back (X1), `false` for Forward (X2), or `null` when the key belongs to
 * Android navigation or a keyboard/gamepad.
 */
internal fun mouseSideKeyDirection(event: KeyEvent): Boolean? {
    val back = when (event.keyCode) {
        KeyEvent.KEYCODE_BACK -> true
        KeyEvent.KEYCODE_FORWARD -> false
        else -> return null
    }
    if (event.scanCode == 1) return null // Physical Esc key remapped to BACK by some ROMs.
    if ((event.flags and KeyEvent.FLAG_FALLBACK) != 0) return null
    val dev = event.device ?: return null
    if (dev.isVirtual) return null
    val isPad = event.isFromSource(InputDevice.SOURCE_GAMEPAD) ||
        dev.supportsSource(InputDevice.SOURCE_GAMEPAD)
    if (isPad) return null
    val isExternal = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
        dev.isExternal
    } else {
        dev.id > 0
    }
    if (!isExternal) {
        return if (Build.VERSION.SDK_INT >= 36 && hasPhysicalMouse()) back else null
    }
    val isMouse = dev.supportsSource(InputDevice.SOURCE_MOUSE) ||
        dev.supportsSource(InputDevice.SOURCE_MOUSE_RELATIVE)
    return if (isMouse) back else null
}

private fun isTouchpadScrollDown(ev: MotionEvent): Boolean =
    ev.actionMasked == MotionEvent.ACTION_DOWN &&
        ev.getToolType(0) == MotionEvent.TOOL_TYPE_MOUSE &&
        ev.buttonState == 0

/**
 * Physical mouse & hardware touchpad forwarder for active Android streams.
 *
 * Uses Android Pointer Capture (`requestPointerCapture`) when fullscreen so the Android OS pointer
 * stays hidden, never reaches the top edge to trigger the system status bar, and glides underneath
 * the floating Menu pill and even an open sidebar without interfering with touch navigation.
 */
internal class StreamMouseController(
    private val handleProvider: () -> Long,
    private val isViewOnly: () -> Boolean,
    private val isGameCapture: () -> Boolean,
    private val isInMultiWindow: () -> Boolean,
    private val scrollFactorV: Float,
    private val scrollFactorH: Float,
    private val density: Float,
    private val mapVideoCoords: (Float, Float) -> IntArray?,
    private val onRequestCapture: () -> Unit,
    private val onReleaseCapture: () -> Unit,
    private val onCaptureStateUpdated: (Boolean) -> Unit,
) {
    @Volatile
    var captured: Boolean = false
        private set

    @Volatile
    private var userReleased: Boolean = false

    @Volatile
    private var lastBackAt: Long = 0L

    private var engageClickAt: Long = 0L
    private val heldButtons = mutableSetOf<Int>()
    private val scrollNorm = AndroidScrollNormalizer()
    private val moveX = CapturedAxis(100f)
    private val moveY = CapturedAxis(60f)
    private var padDevice: InputDevice? = null
    private var padSource: Int? = null
    private var dragScroll = false
    private var dragX = 0f
    private var dragY = 0f

    /** True when fullscreen streaming should hold OS pointer capture for physical mice. */
    fun wantsAutoCapture(): Boolean {
        if (handleProvider() == 0L || isViewOnly() || userReleased) return false
        return isGameCapture() || !isInMultiWindow()
    }

    /** Each session starts with fresh motion ranges and button state. */
    fun resetForNewSession() {
        userReleased = false
        engageClickAt = 0L
        moveX.reset()
        moveY.reset()
        padDevice = null
        padSource = null
        dragScroll = false
        scrollNorm.reset()
        heldButtons.clear()
    }

    fun engageIfWanted() {
        if (wantsAutoCapture() && !captured && hasPhysicalMouse()) {
            onRequestCapture()
        }
    }

    fun toggleCapture() {
        if (captured) {
            userReleased = true
            onReleaseCapture()
        } else if (!isViewOnly() && handleProvider() != 0L) {
            userReleased = false
            onRequestCapture()
        }
    }

    fun onCaptureChanged(hasCapture: Boolean) {
        captured = hasCapture
        if (!hasCapture) {
            flushButtons()
        }
        onCaptureStateUpdated(hasCapture)
    }

    fun onViewOnlyChanged(viewOnly: Boolean) {
        if (viewOnly) {
            flushButtons()
            if (captured) onReleaseCapture()
        } else {
            engageIfWanted()
        }
    }

    fun onMouseModeChanged() {
        if (wantsAutoCapture()) {
            engageIfWanted()
        } else if (captured) {
            onReleaseCapture()
        }
    }

    /** Release held buttons before giving capture back to Android. */
    fun teardown() {
        flushButtons()
        scrollNorm.reset()
        moveX.reset()
        moveY.reset()
        padDevice = null
        padSource = null
        userReleased = false
        if (captured) {
            onReleaseCapture()
        }
    }

    fun backIsMouseEcho(): Boolean = SystemClock.uptimeMillis() - lastBackAt < BACK_ECHO_MS

    fun sideButtonKey(back: Boolean, down: Boolean) {
        if (isViewOnly() || handleProvider() == 0L) return
        press(if (back) 4 else 5, down)
    }

    /** Only contact events use relative axes. Relative mice and pads carry deltas in X and Y. */
    fun onCapturedPointer(ev: MotionEvent): Boolean {
        val h = handleProvider()
        if (h == 0L || isViewOnly()) return true

        if (ev.isFromSource(InputDevice.SOURCE_TOUCHPAD)) {
            when (ev.actionMasked) {
                MotionEvent.ACTION_SCROLL -> wheel(h, ev)
                MotionEvent.ACTION_MOVE -> if (ev.pointerCount == 1) {
                    moveBy(h, ev, MotionEvent.AXIS_RELATIVE_X, MotionEvent.AXIS_RELATIVE_Y)
                }
                MotionEvent.ACTION_BUTTON_PRESS -> button(ev.actionButton, true)
                MotionEvent.ACTION_BUTTON_RELEASE -> button(ev.actionButton, false)
            }
            return true
        }

        when (ev.actionMasked) {
            MotionEvent.ACTION_MOVE -> {
                moveBy(h, ev, MotionEvent.AXIS_X, MotionEvent.AXIS_Y)
            }
            MotionEvent.ACTION_DOWN, MotionEvent.ACTION_UP -> {
                moveBy(h, ev, MotionEvent.AXIS_X, MotionEvent.AXIS_Y)
                syncButtonState(ev.buttonState)
            }
            MotionEvent.ACTION_BUTTON_PRESS -> button(ev.actionButton, true)
            MotionEvent.ACTION_BUTTON_RELEASE -> button(ev.actionButton, false)
            MotionEvent.ACTION_SCROLL -> wheel(h, ev)
        }
        return true
    }

    /** Uncaptured mouse events arriving on the touch stream (clicks, drags, touchpad gestures). */
    fun onUncapturedTouch(ev: MotionEvent): Boolean {
        val h = handleProvider()
        if (h == 0L || isViewOnly()) return true

        if (Build.VERSION.SDK_INT >= 34) {
            when (ev.classification) {
                MotionEvent.CLASSIFICATION_TWO_FINGER_SWIPE -> {
                    gestureScroll(h, ev)
                    return true
                }
                MotionEvent.CLASSIFICATION_PINCH -> return true
            }
        }

        if (ev.actionMasked == MotionEvent.ACTION_DOWN) {
            dragScroll = isTouchpadScrollDown(ev)
        }
        if (dragScroll) {
            when (ev.actionMasked) {
                MotionEvent.ACTION_MOVE -> {
                    scrollNorm.travel(ev.x - dragX, ev.y - dragY, density).forEach { sendScroll(h, it) }
                }
                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> dragScroll = false
            }
            dragX = ev.x
            dragY = ev.y
            return true
        }

        when (ev.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                if (wantsAutoCapture() && !captured) {
                    engageClickAt = SystemClock.uptimeMillis()
                    onRequestCapture()
                    return true
                }
                sendAbs(h, ev)
                syncButtonState(ev.buttonState)
            }
            MotionEvent.ACTION_MOVE -> {
                sendAbs(h, ev)
                syncButtonState(ev.buttonState)
            }
            MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                sendAbs(h, ev)
                syncButtonState(ev.buttonState)
            }
            MotionEvent.ACTION_BUTTON_PRESS -> button(ev.actionButton, true)
            MotionEvent.ACTION_BUTTON_RELEASE -> button(ev.actionButton, false)
        }
        return true
    }

    /** Uncaptured mouse events arriving on the generic motion stream (hover, wheel, buttons). */
    fun onUncapturedGenericMotion(ev: MotionEvent): Boolean {
        val h = handleProvider()
        if (h == 0L || isViewOnly()) return true

        when (ev.actionMasked) {
            MotionEvent.ACTION_HOVER_MOVE -> {
                if (wantsAutoCapture() && !captured) {
                    onRequestCapture()
                }
                sendAbs(h, ev)
            }
            MotionEvent.ACTION_SCROLL -> wheel(h, ev)
            MotionEvent.ACTION_BUTTON_PRESS -> button(ev.actionButton, true)
            MotionEvent.ACTION_BUTTON_RELEASE -> button(ev.actionButton, false)
            MotionEvent.ACTION_HOVER_ENTER, MotionEvent.ACTION_HOVER_EXIT -> {}
            else -> return false
        }
        return true
    }

    private fun sendAbs(h: Long, ev: MotionEvent) {
        val mapped = mapVideoCoords(ev.x, ev.y) ?: return
        NativeBridge.nativeSendPointerAbs(h, mapped[0], mapped[1], mapped[2], mapped[3])
    }

    /** Android replaces the device when capture changes its ranges, even if its ID stays the same. */
    private fun calibratePad(device: InputDevice?, source: Int) {
        if (padDevice === device && padSource == source) return
        val relative = source == InputDevice.SOURCE_MOUSE_RELATIVE
        val x = device?.getMotionRange(MotionEvent.AXIS_X, source)
        val y = device?.getMotionRange(MotionEvent.AXIS_Y, source)
        moveX.calibrate(x?.range ?: 0f, x?.resolution ?: 0f, relative)
        moveY.calibrate(y?.range ?: 0f, y?.resolution ?: 0f, relative)
        padDevice = device
        padSource = source
    }

    /** Scale the whole batch once. Only a mouse sends timestamped raw counts. */
    private fun moveBy(h: Long, ev: MotionEvent, axisX: Int, axisY: Int) {
        var dx = ev.getAxisValue(axisX)
        var dy = ev.getAxisValue(axisY)
        for (i in 0 until ev.historySize) {
            dx += ev.getHistoricalAxisValue(axisX, i)
            dy += ev.getHistoricalAxisValue(axisY, i)
        }
        val device = ev.device
        val source = capturedPadSource(ev.source, device?.sources ?: 0)
        if (source != null) calibratePad(device, source)
        val counts = source == null
        val ox = moveX.take(dx, counts)
        val oy = moveY.take(dy, counts)
        if (ox != 0 || oy != 0) {
            if (counts) {
                val us = if (Build.VERSION.SDK_INT >= 34) ev.eventTimeNanos / 1000L else ev.eventTime * 1000L
                NativeBridge.nativeSendMouseCounts(h, ox, oy, us)
            } else {
                NativeBridge.nativeSendPointerMove(h, ox, oy)
            }
        }
    }

    private fun wheel(h: Long, ev: MotionEvent) {
        var v = ev.getAxisValue(MotionEvent.AXIS_VSCROLL).toDouble()
        var horiz = ev.getAxisValue(MotionEvent.AXIS_HSCROLL).toDouble()
        for (i in 0 until ev.historySize) {
            v += ev.getHistoricalAxisValue(MotionEvent.AXIS_VSCROLL, i).toDouble()
            horiz += ev.getHistoricalAxisValue(MotionEvent.AXIS_HSCROLL, i).toDouble()
        }
        scrollNorm.wheel(
            rawV = v,
            rawH = horiz,
            source = ScrollWire.fromMotionSource(ev.source),
            scrollFactorV = scrollFactorV.toDouble(),
            scrollFactorH = scrollFactorH.toDouble(),
            density = density.toDouble(),
        ).forEach { sendScroll(h, it) }
    }

    private fun gestureScroll(h: Long, ev: MotionEvent) {
        if (ev.actionMasked != MotionEvent.ACTION_MOVE || Build.VERSION.SDK_INT < 34) return
        var dx = ev.getAxisValue(MotionEvent.AXIS_GESTURE_SCROLL_X_DISTANCE)
        var dy = ev.getAxisValue(MotionEvent.AXIS_GESTURE_SCROLL_Y_DISTANCE)
        for (i in 0 until ev.historySize) {
            dx += ev.getHistoricalAxisValue(MotionEvent.AXIS_GESTURE_SCROLL_X_DISTANCE, i)
            dy += ev.getHistoricalAxisValue(MotionEvent.AXIS_GESTURE_SCROLL_Y_DISTANCE, i)
        }
        scrollNorm.travel(-dx, -dy, density).forEach { sendScroll(h, it) }
    }

    private fun sendScroll(h: Long, s: NormalizedScroll) {
        NativeBridge.nativeSendNormalizedScroll(h, s.axis, s.delta, s.source, s.phase)
    }

    private fun button(actionButton: Int, down: Boolean) {
        val wire = androidButtonToWire(actionButton)
        if (wire != 0) press(wire, down)
    }

    private fun syncButtonState(buttonState: Int) {
        val maskToWire = intArrayOf(
            MotionEvent.BUTTON_PRIMARY, 1,
            MotionEvent.BUTTON_TERTIARY, 2,
            MotionEvent.BUTTON_SECONDARY, 3,
            MotionEvent.BUTTON_BACK, 4,
            MotionEvent.BUTTON_FORWARD, 5,
        )
        var i = 0
        while (i < maskToWire.size) {
            val down = (buttonState and maskToWire[i]) != 0
            val wire = maskToWire[i + 1]
            if (down != (wire in heldButtons)) {
                press(wire, down)
            }
            i += 2
        }
    }

    private fun press(wireButton: Int, down: Boolean) {
        val h = handleProvider()
        if (h == 0L) return
        if (wireButton == 1 && down && SystemClock.uptimeMillis() - engageClickAt < ENGAGE_PRESS_MS) {
            engageClickAt = 0L
            return
        }
        if (wireButton == 4) {
            lastBackAt = SystemClock.uptimeMillis()
        }
        if (down) {
            if (heldButtons.add(wireButton)) {
                NativeBridge.nativeSendPointerButton(h, wireButton, true)
            }
        } else if (heldButtons.remove(wireButton)) {
            NativeBridge.nativeSendPointerButton(h, wireButton, false)
        }
    }

    fun flushButtons() {
        val h = handleProvider()
        if (h != 0L && heldButtons.isNotEmpty()) {
            heldButtons.forEach { NativeBridge.nativeSendPointerButton(h, it, false) }
        }
        heldButtons.clear()
    }
}

/**
 * Independent touchscreen input controller supporting upstream Punktfunk's three touch models:
 *  - `touchscreen`: multi-touch passthrough (falls back to `trackpad` when host lacks touch)
 *  - `trackpad`: relative 1-finger move + tap/drag/2-finger RMB & scroll
 *  - `direct_pointer`: absolute jump-to-finger mouse + tap/drag/2-finger RMB & scroll
 */
internal class StreamTouchController(
    private val handleProvider: () -> Long,
    private val isViewOnly: () -> Boolean,
    private val hostSupportsTouch: () -> Boolean,
    private val touchMode: () -> String,
    private val density: Float,
    private val mapVideoCoords: (Float, Float) -> IntArray?,
) {
    private val handler = Handler(Looper.getMainLooper())
    private val scrollNorm = AndroidScrollNormalizer()
    private val activePassthroughIds = mutableSetOf<Int>()

    private var gestureDownAt = 0L
    private var downX = 0f
    private var downY = 0f
    private var lastX = 0f
    private var lastY = 0f
    private var lastMoveAt = 0L
    private var moveAccX = 0f
    private var moveAccY = 0f
    private var moved = false
    private var maxPointers = 0
    private var dragButtonHeld = false
    private var lastTapUpAt = 0L
    private var lastTapX = 0f
    private var lastTapY = 0f
    private var twoFingerCentroidX = 0f
    private var twoFingerCentroidY = 0f
    private var twoFingerMoved = false

    private val tapSlopPx = TAP_SLOP_DP * density.coerceAtLeast(1f)

    private val longPressRunnable = Runnable {
        val h = handleProvider()
        if (h == 0L || isViewOnly() || moved || maxPointers != 1 || dragButtonHeld) return@Runnable
        dragButtonHeld = true
        NativeBridge.nativeSendPointerButton(h, 1, true)
    }

    fun reset() {
        handler.removeCallbacks(longPressRunnable)
        val h = handleProvider()
        if (h != 0L) {
            if (dragButtonHeld) {
                NativeBridge.nativeSendPointerButton(h, 1, false)
            }
            if (activePassthroughIds.isNotEmpty()) {
                activePassthroughIds.forEach { id ->
                    NativeBridge.nativeSendTouch(h, id, 2, 0, 0, 1, 1)
                }
            }
        }
        activePassthroughIds.clear()
        dragButtonHeld = false
        moved = false
        maxPointers = 0
        moveAccX = 0f
        moveAccY = 0f
        scrollNorm.reset()
    }

    fun onTouchEvent(ev: MotionEvent) {
        val h = handleProvider()
        if (h == 0L || isViewOnly()) return

        val effectiveMode = when (touchMode()) {
            "touchscreen" -> if (hostSupportsTouch()) "touchscreen" else "trackpad"
            "direct_pointer" -> "direct_pointer"
            else -> "trackpad"
        }

        if (effectiveMode == "touchscreen") {
            forwardPassthrough(h, ev)
        } else {
            forwardPointerTouch(h, ev, trackpad = effectiveMode == "trackpad")
        }
    }

    private fun forwardPassthrough(h: Long, ev: MotionEvent) {
        when (ev.actionMasked) {
            MotionEvent.ACTION_DOWN, MotionEvent.ACTION_POINTER_DOWN -> {
                val idx = ev.actionIndex
                val id = ev.getPointerId(idx)
                val mapped = mapVideoCoords(ev.getX(idx), ev.getY(idx)) ?: return
                activePassthroughIds.add(id)
                NativeBridge.nativeSendTouch(h, id, 0, mapped[0], mapped[1], mapped[2], mapped[3])
            }
            MotionEvent.ACTION_MOVE -> {
                for (hist in 0 until ev.historySize) {
                    for (i in 0 until ev.pointerCount) {
                        val id = ev.getPointerId(i)
                        val mapped = mapVideoCoords(ev.getHistoricalX(i, hist), ev.getHistoricalY(i, hist))
                            ?: continue
                        NativeBridge.nativeSendTouch(h, id, 1, mapped[0], mapped[1], mapped[2], mapped[3])
                    }
                }
                for (i in 0 until ev.pointerCount) {
                    val id = ev.getPointerId(i)
                    val mapped = mapVideoCoords(ev.getX(i), ev.getY(i)) ?: continue
                    NativeBridge.nativeSendTouch(h, id, 1, mapped[0], mapped[1], mapped[2], mapped[3])
                }
            }
            MotionEvent.ACTION_UP, MotionEvent.ACTION_POINTER_UP -> {
                val idx = ev.actionIndex
                val id = ev.getPointerId(idx)
                activePassthroughIds.remove(id)
                val mapped = mapVideoCoords(ev.getX(idx), ev.getY(idx)) ?: intArrayOf(0, 0, 1, 1)
                NativeBridge.nativeSendTouch(h, id, 2, mapped[0], mapped[1], mapped[2], mapped[3])
            }
            MotionEvent.ACTION_CANCEL -> {
                activePassthroughIds.forEach { id ->
                    NativeBridge.nativeSendTouch(h, id, 2, 0, 0, 1, 1)
                }
                activePassthroughIds.clear()
            }
        }
    }

    private fun forwardPointerTouch(h: Long, ev: MotionEvent, trackpad: Boolean) {
        when (ev.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                handler.removeCallbacks(longPressRunnable)
                gestureDownAt = ev.eventTime
                lastMoveAt = ev.eventTime
                downX = ev.x
                downY = ev.y
                lastX = ev.x
                lastY = ev.y
                moveAccX = 0f
                moveAccY = 0f
                moved = false
                twoFingerMoved = false
                maxPointers = 1

                if (!trackpad) {
                    sendAbs(h, ev.x, ev.y)
                }

                // Tap-then-drag (within 250ms and tap slop) holds Left button for the drag.
                val tapDrag = ev.eventTime - lastTapUpAt < TAP_DRAG_MS &&
                    abs(ev.x - lastTapX) < tapSlopPx &&
                    abs(ev.y - lastTapY) < tapSlopPx
                lastTapUpAt = 0L
                if (tapDrag) {
                    dragButtonHeld = true
                    NativeBridge.nativeSendPointerButton(h, 1, true)
                } else {
                    handler.postDelayed(longPressRunnable, LONG_PRESS_MS)
                }
            }

            MotionEvent.ACTION_POINTER_DOWN -> {
                handler.removeCallbacks(longPressRunnable)
                maxPointers = maxOf(maxPointers, ev.pointerCount)
                if (dragButtonHeld) {
                    dragButtonHeld = false
                    NativeBridge.nativeSendPointerButton(h, 1, false)
                }
                if (ev.pointerCount >= 2) {
                    twoFingerCentroidX = (ev.getX(0) + ev.getX(1)) * 0.5f
                    twoFingerCentroidY = (ev.getY(0) + ev.getY(1)) * 0.5f
                }
            }

            MotionEvent.ACTION_MOVE -> {
                if (ev.pointerCount >= 2) {
                    handler.removeCallbacks(longPressRunnable)
                    val cx = (ev.getX(0) + ev.getX(1)) * 0.5f
                    val cy = (ev.getY(0) + ev.getY(1)) * 0.5f
                    val dx = cx - twoFingerCentroidX
                    val dy = cy - twoFingerCentroidY
                    if (hypot(dx, dy) > tapSlopPx * 0.4f) {
                        twoFingerMoved = true
                        moved = true
                    }
                    if (twoFingerMoved) {
                        scrollNorm.travel(dx, dy, density).forEach { s ->
                            NativeBridge.nativeSendNormalizedScroll(h, s.axis, s.delta, s.source, s.phase)
                        }
                    }
                    twoFingerCentroidX = cx
                    twoFingerCentroidY = cy
                    return
                }

                if (maxPointers > 1) return

                if (!moved && hypot(ev.x - downX, ev.y - downY) > tapSlopPx) {
                    moved = true
                    handler.removeCallbacks(longPressRunnable)
                    if (!trackpad && !dragButtonHeld) {
                        dragButtonHeld = true
                        NativeBridge.nativeSendPointerButton(h, 1, true)
                    }
                }

                if (trackpad) {
                    var totalDx = 0f
                    var totalDy = 0f
                    var prevX = lastX
                    var prevY = lastY
                    var prevT = lastMoveAt
                    for (hist in 0 until ev.historySize) {
                        val hx = ev.getHistoricalX(0, hist)
                        val hy = ev.getHistoricalY(0, hist)
                        val ht = ev.getHistoricalEventTime(hist)
                        val stepDx = hx - prevX
                        val stepDy = hy - prevY
                        val dt = (ht - prevT).coerceAtLeast(1L).toFloat()
                        val gain = POINTER_SENS * pointerAccel(hypot(stepDx, stepDy) / dt)
                        totalDx += stepDx * gain
                        totalDy += stepDy * gain
                        prevX = hx
                        prevY = hy
                        prevT = ht
                    }
                    val stepDx = ev.x - prevX
                    val stepDy = ev.y - prevY
                    val dt = (ev.eventTime - prevT).coerceAtLeast(1L).toFloat()
                    val gain = POINTER_SENS * pointerAccel(hypot(stepDx, stepDy) / dt)
                    totalDx += stepDx * gain
                    totalDy += stepDy * gain

                    lastX = ev.x
                    lastY = ev.y
                    lastMoveAt = ev.eventTime

                    moveAccX += totalDx
                    moveAccY += totalDy
                    val ox = moveAccX.toInt()
                    val oy = moveAccY.toInt()
                    if (ox != 0 || oy != 0) {
                        NativeBridge.nativeSendPointerMove(h, ox, oy)
                        moveAccX -= ox
                        moveAccY -= oy
                    }
                } else {
                    sendAbs(h, ev.x, ev.y)
                    lastX = ev.x
                    lastY = ev.y
                    lastMoveAt = ev.eventTime
                }
            }

            MotionEvent.ACTION_UP -> {
                handler.removeCallbacks(longPressRunnable)
                val duration = ev.eventTime - gestureDownAt
                if (dragButtonHeld) {
                    dragButtonHeld = false
                    NativeBridge.nativeSendPointerButton(h, 1, false)
                } else if (!moved && duration <= TAP_MAX_MS) {
                    if (maxPointers == 1) {
                        if (!trackpad) sendAbs(h, ev.x, ev.y)
                        NativeBridge.nativeSendPointerButton(h, 1, true)
                        NativeBridge.nativeSendPointerButton(h, 1, false)
                        lastTapUpAt = ev.eventTime
                        lastTapX = ev.x
                        lastTapY = ev.y
                    } else if (maxPointers == 2 && !twoFingerMoved) {
                        NativeBridge.nativeSendPointerButton(h, 3, true)
                        NativeBridge.nativeSendPointerButton(h, 3, false)
                    }
                }
                maxPointers = 0
                moved = false
                twoFingerMoved = false
            }

            MotionEvent.ACTION_CANCEL -> {
                handler.removeCallbacks(longPressRunnable)
                if (dragButtonHeld) {
                    dragButtonHeld = false
                    NativeBridge.nativeSendPointerButton(h, 1, false)
                }
                maxPointers = 0
                moved = false
                twoFingerMoved = false
            }
        }
    }

    private fun sendAbs(h: Long, x: Float, y: Float) {
        val mapped = mapVideoCoords(x, y) ?: return
        NativeBridge.nativeSendPointerAbs(h, mapped[0], mapped[1], mapped[2], mapped[3])
    }

    private fun pointerAccel(speedPxPerMs: Float): Float =
        (1f + ACCEL_GAIN * (speedPxPerMs - ACCEL_SPEED_FLOOR).coerceAtLeast(0f)).coerceAtMost(ACCEL_MAX)
}
