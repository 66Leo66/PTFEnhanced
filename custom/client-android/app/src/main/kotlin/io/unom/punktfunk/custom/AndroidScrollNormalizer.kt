package io.unom.punktfunk.custom

import android.view.InputDevice

/**
 * Normalized-scroll wire vocabulary (`punktfunk_core::input::scroll`) matching upstream
 * `clients/android/.../ScrollNormalizer.kt`.
 */
internal object ScrollWire {
    const val AXIS_VERTICAL = 0
    const val AXIS_HORIZONTAL = 1

    const val SOURCE_UNKNOWN = 0
    const val SOURCE_WHEEL = 1
    const val SOURCE_FINGER = 2
    const val SOURCE_CONTINUOUS = 3
    const val SOURCE_TOUCH = 4
    const val SOURCE_CONTROLLER = 5

    const val PHASE_NONE = 0
    const val PHASE_BEGIN = 1
    const val PHASE_UPDATE = 2
    const val PHASE_END = 3
    const val PHASE_CANCEL = 4
    const val PHASE_MOMENTUM_BEGIN = 5
    const val PHASE_MOMENTUM = 6
    const val PHASE_MOMENTUM_END = 7

    const val SCALE = 256.0

    fun isWheel(source: Int): Boolean = source == SOURCE_UNKNOWN || source == SOURCE_WHEEL

    fun isStop(phase: Int): Boolean =
        phase == PHASE_END || phase == PHASE_CANCEL || phase == PHASE_MOMENTUM_END

    fun isMomentum(phase: Int): Boolean =
        phase == PHASE_MOMENTUM_BEGIN || phase == PHASE_MOMENTUM || phase == PHASE_MOMENTUM_END

    fun validCombo(source: Int, phase: Int): Boolean = when {
        source !in SOURCE_UNKNOWN..SOURCE_CONTROLLER -> false
        phase !in PHASE_NONE..PHASE_MOMENTUM_END -> false
        isWheel(source) && phase != PHASE_NONE -> false
        isMomentum(phase) &&
            source != SOURCE_FINGER && source != SOURCE_CONTINUOUS && source != SOURCE_TOUCH -> false
        else -> true
    }

    fun fromMotionSource(motionSource: Int): Int = when {
        motionSource and InputDevice.SOURCE_TOUCHPAD == InputDevice.SOURCE_TOUCHPAD ->
            SOURCE_FINGER
        motionSource and InputDevice.SOURCE_MOUSE == InputDevice.SOURCE_MOUSE ||
            motionSource and InputDevice.SOURCE_MOUSE_RELATIVE == InputDevice.SOURCE_MOUSE_RELATIVE ->
            SOURCE_WHEEL
        else -> SOURCE_UNKNOWN
    }
}

internal data class NormalizedScroll(
    val axis: Int,
    val delta: Int,
    val source: Int,
    val phase: Int,
)

/**
 * Floating-point scroll deltas -> Q24.8 wire events with per-axis fractional residue so
 * high-resolution wheels and rapid up/down scrolling never lose sub-detent travel.
 */
internal class AndroidScrollNormalizer {
    private val rem = doubleArrayOf(0.0, 0.0)
    private val last = intArrayOf(-1, -1)

    fun reset() {
        rem[0] = 0.0
        rem[1] = 0.0
        last[0] = -1
        last[1] = -1
    }

    fun event(source: Int, phase: Int, axis: Int, delta: Double): NormalizedScroll? {
        if (axis !in 0..1 || !delta.isFinite()) return null
        val stop = ScrollWire.isStop(phase)
        if (stop && delta != 0.0) return null
        if (!ScrollWire.validCombo(source, phase)) return null
        val boundary = stop || phase == ScrollWire.PHASE_BEGIN || phase == ScrollWire.PHASE_MOMENTUM_BEGIN
        if (last[axis] != source || boundary) rem[axis] = 0.0
        last[axis] = source
        val q = if (stop) {
            0
        } else {
            val total = (delta * ScrollWire.SCALE + rem[axis])
                .coerceIn(Int.MIN_VALUE.toDouble(), Int.MAX_VALUE.toDouble())
            val out = total.toInt()
            rem[axis] = total - out
            out
        }
        if (q == 0 && !boundary) return null
        return NormalizedScroll(axis, q, source, phase)
    }

    fun wheel(
        rawV: Double,
        rawH: Double,
        source: Int,
        scrollFactorV: Double,
        scrollFactorH: Double,
        density: Double,
    ): List<NormalizedScroll> {
        val (v, h) = if (source == ScrollWire.SOURCE_FINGER) {
            (rawV * scrollFactorV / density) to (rawH * scrollFactorH / density)
        } else {
            (rawV * 120.0) to (rawH * 120.0)
        }
        return listOfNotNull(
            event(source, ScrollWire.PHASE_NONE, ScrollWire.AXIS_VERTICAL, v),
            event(source, ScrollWire.PHASE_NONE, ScrollWire.AXIS_HORIZONTAL, h),
        )
    }

    /** Touch / touchpad finger travel in pixels -> DIP deltas (content follows fingers). */
    fun travel(dx: Float, dy: Float, density: Float): List<NormalizedScroll> {
        val d = density.coerceAtLeast(1f).toDouble()
        return listOfNotNull(
            event(ScrollWire.SOURCE_FINGER, ScrollWire.PHASE_NONE, ScrollWire.AXIS_VERTICAL, dy / d),
            event(ScrollWire.SOURCE_FINGER, ScrollWire.PHASE_NONE, ScrollWire.AXIS_HORIZONTAL, -dx / d),
        )
    }
}
