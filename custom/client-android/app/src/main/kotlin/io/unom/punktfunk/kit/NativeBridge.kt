package io.unom.punktfunk.kit

import android.view.Surface

/**
 * JNI declarations for upstream `libpunktfunk_android.so` (hardware AMediaCodec video decode,
 * AAudio playback & mic uplink, live stream policy, stats sampling, and input forwarding).
 */
object NativeBridge {
    init {
        System.loadLibrary("punktfunk_android")
    }

    external fun nativeConnect(requestJson: String): Long
    external fun nativeTakeLastError(): String
    external fun nativeTakeLastSaid(): String
    external fun nativeSessionEnded(handle: Long): Boolean
    external fun nativeDisconnectQuit(handle: Long)
    external fun nativeClose(handle: Long)

    external fun nativeHostSupportsStreamPolicy(handle: Long): Boolean
    external fun nativeSetStreamPolicy(
        handle: Long,
        maxFps: Int,
        scalePct: Int,
        bandwidthMode: Int,
        targetKbps: Int
    ): Boolean

    external fun nativeStartVideo(
        handle: Long,
        surface: Surface,
        decoderName: String,
        lowLatencyMode: Boolean,
        lowLatencyFeature: Boolean,
        decoderPixelRate: Long,
        isTv: Boolean,
        chromeOs: Boolean,
        presentPriority: Int,
        smoothBuffer: Int,
        panelFps: Int,
        appVsyncOffsetNs: Long,
        presentationDeadlineNs: Long,
        surfaceW: Int,
        surfaceH: Int
    )

    external fun nativeVideoReady(handle: Long): Boolean
    external fun nativeVideoFailed(handle: Long): Boolean
    external fun nativeVideoSize(handle: Long): IntArray?
    external fun nativeVideoDecodedSize(handle: Long): IntArray?
    external fun nativeVideoMime(handle: Long): String
    external fun nativeVideoCodecLabel(handle: Long): String
    external fun nativePyrowaveCapable(): Boolean
    external fun nativeVideoSourceCrop(handle: Long, left: Float, top: Float, right: Float, bottom: Float)
    external fun nativeVideoSurfaceSize(handle: Long, width: Int, height: Int)
    external fun nativeVideoDrain(handle: Long, on: Boolean)
    external fun nativeStopVideo(handle: Long)
    external fun nativeRequestMode(
        handle: Long,
        width: Int,
        height: Int,
        refreshHz: Int,
        refreshMhz: Int,
        viewWidth: Int,
        viewHeight: Int
    ): Boolean

    external fun nativeSetVideoStatsEnabled(handle: Long, enabled: Boolean)
    external fun nativeVideoStatsLines(
        handle: Long,
        tier: Int,
        advanced: Boolean,
        panelHz: Float,
        panelModeHz: Float,
        preset: String?
    ): String?
    external fun nativeVideoStatsSample(handle: Long): FloatArray?

    external fun nativeSyncPlayback(level: Int): Float
    external fun nativeStartAudio(handle: Long, lowLatencyMode: Boolean, isTv: Boolean)
    external fun nativeStopAudio(handle: Long)

    external fun nativeAccessState(handle: Long): IntArray?
    external fun nativeMicActive(handle: Long): Boolean
    external fun nativeSetMicMuted(handle: Long, muted: Boolean)
    external fun nativeStartMic(handle: Long, echoCancel: Boolean): Int
    external fun nativeStopMic(handle: Long)

    external fun nativeHostSupportsTouch(handle: Long): Boolean
    external fun nativeCursorChannel(handle: Long): Boolean
    external fun nativeNextCursorState(handle: Long): IntArray?
    external fun nativeNextCursorShape(handle: Long): IntArray?
    external fun nativeSetCursorRender(handle: Long, clientDraws: Boolean)
    external fun nativeSendTouch(
        handle: Long,
        id: Int,
        kind: Int,
        x: Int,
        y: Int,
        surfaceWidth: Int,
        surfaceHeight: Int
    )
    external fun nativeSendPointerAbs(
        handle: Long,
        x: Int,
        y: Int,
        surfaceWidth: Int,
        surfaceHeight: Int
    )
    external fun nativeSendPointerMove(handle: Long, dx: Int, dy: Int)
    external fun nativeSendMouseCounts(handle: Long, dx: Int, dy: Int, timeUs: Long)
    external fun nativeSendPointerButton(handle: Long, button: Int, down: Boolean)
    external fun nativeSendNormalizedScroll(
        handle: Long,
        axis: Int,
        delta: Int,
        source: Int,
        phase: Int
    )
    external fun nativeSendKey(handle: Long, vk: Int, down: Boolean, mods: Int)
    external fun nativeSendText(handle: Long, text: String)

    external fun nativeClipSupported(handle: Long): Boolean
    external fun nativeClipControl(handle: Long, enabled: Boolean)
    external fun nativeClipOfferText(handle: Long, seq: Int)
    external fun nativeClipFetchText(handle: Long, seq: Int): Int
    external fun nativeClipServeText(handle: Long, reqId: Int, text: String)
    external fun nativeClipCancel(handle: Long, id: Int)
    external fun nativeNextClip(handle: Long): String?

    const val STAT_WINDOW_MS = 0
    const val STAT_RECEIVED_FPS = 1
    const val STAT_DECODED_FPS = 2
    const val STAT_PRESENTED_FPS = 3
    const val STAT_MBPS = 4
    const val STAT_TARGET_MBPS = 5
    const val STAT_DECODE_MS = 11
    const val STAT_LOST = 13
    const val STAT_FEC = 15
    const val STAT_RTT_MS = 16
    const val STAT_WIDTH = 21
    const val STAT_RATE_CUT = 25
}
