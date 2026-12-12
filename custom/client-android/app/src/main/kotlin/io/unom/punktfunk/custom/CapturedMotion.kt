package io.unom.punktfunk.custom

/** Keep the two device types' fractional movement in their own units. */
internal class CapturedAxis(private val typicalSizeMm: Float) {
    private var mouseCarry = 0f
    private var padCarry = 0f
    private var scale = 1f

    fun reset() {
        mouseCarry = 0f
        padCarry = 0f
    }

    fun calibrate(span: Float, resolution: Float) {
        padCarry = 0f
        // A 100 mm swipe moves about 1,200 pixels. Don't amplify low-resolution pads.
        val unitsPerMm = when {
            resolution.isFinite() && resolution > 0f -> resolution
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
