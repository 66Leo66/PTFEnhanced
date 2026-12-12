package io.unom.punktfunk.custom

import java.util.concurrent.Executor

/** UI-thread decisions. The stream executor serializes opens, stops and session teardown. */
internal class SessionMicrophone(
    private val stream: Executor,
    private val ui: Executor,
    private val hasPermission: () -> Boolean,
    private val requestPermission: () -> Unit,
    private val hostAllows: () -> Boolean,
    private val mute: (Boolean) -> Unit,
    private val start: () -> Boolean,
    private val stop: () -> Unit,
    private val failed: (Failure) -> Unit,
) {
    enum class Failure(val code: Int) { START(1), PERMISSION(2), HOST(3) }

    private var prompt = false
    private var wanted = false
    private var runningOrOpening = false
    @Volatile private var generation = 0L

    fun update(enabled: Boolean, viewOnly: Boolean) {
        wanted = enabled && !viewOnly
        if (!wanted) {
            stopCapture()
            return
        }
        if (!hostAllows()) return fail(Failure.HOST)
        if (!hasPermission()) {
            stopCapture()
            if (!prompt) {
                prompt = true
                requestPermission()
            }
            return
        }
        if (runningOrOpening) return
        runningOrOpening = true
        val attempt = ++generation
        // The native mute latch also covers samples captured before start returns.
        mute(true)
        stream.execute {
            if (attempt != generation) return@execute
            val opened = runCatching { start() }.getOrDefault(false)
            ui.execute complete@{
                if (attempt != generation) return@complete
                when {
                    !hostAllows() -> fail(Failure.HOST)
                    !hasPermission() -> fail(Failure.PERMISSION)
                    !opened -> fail(Failure.START)
                    else -> mute(false)
                }
            }
        }
    }

    fun permissionResult(granted: Boolean) {
        if (!prompt) return
        prompt = false
        if (!wanted) return
        if (granted && hasPermission()) update(true, false) else fail(Failure.PERMISSION)
    }

    private fun fail(reason: Failure) {
        wanted = false
        stopCapture()
        failed(reason)
    }

    private fun stopCapture() {
        if (!runningOrOpening) return
        generation++
        runningOrOpening = false
        mute(true)
        stream.execute { stop() }
    }
}
