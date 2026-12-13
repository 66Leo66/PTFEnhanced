package io.unom.punktfunk.custom

import io.unom.punktfunk.kit.NativeBridge
import kotlin.math.roundToInt

internal data class VideoWindow(
    val rttMs: Float,
    val mbps: Float,
    val fps: Int,
    val decodeMs: Float,
    val lossPct: Float,
    val fecRepaired: Int,
    val scalePct: Int,
    val targetKbps: Int,
    val rateCut: Int,
    val noOutput: Boolean,
)

/** A negative counter is unavailable. Only a measured zero can indicate a stall. */
internal fun FloatArray.toVideoWindow(decodedWidth: Int, modeWidth: Int): VideoWindow? {
    if (size <= NativeBridge.STAT_RTT_MS || this[NativeBridge.STAT_WINDOW_MS] <= 0f) return null
    val receivedFps = this[NativeBridge.STAT_RECEIVED_FPS].coerceAtLeast(0f)
    val output = this[NativeBridge.STAT_PRESENTED_FPS].takeIf { it >= 0f }
        ?: this[NativeBridge.STAT_DECODED_FPS].takeIf { it >= 0f }
    val received = receivedFps * this[NativeBridge.STAT_WINDOW_MS] / 1000f
    val lost = this[NativeBridge.STAT_LOST].coerceAtLeast(0f)
    val total = received + lost
    val width = getOrNull(NativeBridge.STAT_WIDTH)?.toInt()?.takeIf { it > 0 } ?: modeWidth
    val scale = if (decodedWidth > 0 && width > 0) {
        ((decodedWidth * 100L + width / 2) / width).coerceIn(50L, 100L).toInt()
    } else {
        0
    }
    return VideoWindow(
        rttMs = this[NativeBridge.STAT_RTT_MS].coerceAtLeast(0f),
        mbps = this[NativeBridge.STAT_MBPS].coerceAtLeast(0f),
        fps = (output ?: receivedFps).roundToInt(),
        decodeMs = this[NativeBridge.STAT_DECODE_MS].coerceAtLeast(0f),
        lossPct = if (total > 0f) lost * 100f / total else 0f,
        fecRepaired = this[NativeBridge.STAT_FEC].coerceAtLeast(0f).roundToInt(),
        scalePct = scale,
        targetKbps = (this[NativeBridge.STAT_TARGET_MBPS].coerceAtLeast(0f) * 1000).roundToInt(),
        rateCut = getOrNull(NativeBridge.STAT_RATE_CUT)?.toInt() ?: 0,
        noOutput = received > 0f && output == 0f,
    )
}
