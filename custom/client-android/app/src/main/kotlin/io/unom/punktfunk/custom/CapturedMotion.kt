package io.unom.punktfunk.custom

import android.view.InputDevice

/** Android can report a captured pad as a relative mouse while the device still advertises a pad. */
internal fun capturedPadSource(eventSource: Int, deviceSources: Int): Int? {
    val pad = InputDevice.SOURCE_TOUCHPAD
    val relative = InputDevice.SOURCE_MOUSE_RELATIVE
    return when {
        eventSource and pad == pad -> pad
        eventSource and relative == relative && deviceSources and pad == pad -> relative
        else -> null
    }
}

/** Keep the two device types' fractional movement in their own units. */
internal class CapturedAxis(private val typicalSizeMm: Float) {
    private var mouseCarry = 0f
    private var padCarry = 0f
    private var scale = 1f

    fun reset() {
        mouseCarry = 0f
        padCarry = 0f
    }

    /** Relative ranges run from -1 to 1. Only a contact range measures the pad's size. */
    fun calibrate(span: Float, resolution: Float, relative: Boolean = false) {
        padCarry = 0f
        // A 100 mm swipe moves about 1,200 pixels. Don't amplify low-resolution pads.
        val unitsPerMm = when {
            resolution.isFinite() && resolution > 0f -> resolution
            relative -> 50f // Android TouchpadInputMapper's relative movement per mm.
            span.isFinite() && span > 0f -> span / typicalSizeMm
            else -> 0f
        }
        scale = if (unitsPerMm > 0f) (12f / unitsPerMm).coerceAtMost(1f) else 0.5f
    }

    fun take(delta: Float, counts: Boolean): Int {
        if (!delta.isFinite()) return 0
        val total = if (counts) mouseCarry + delta else padCarry + delta * scale
        val whole = total.toInt()
        if (counts) mouseCarry = total - whole else padCarry = total - whole
        return whole
    }
}
