package io.unom.punktfunk.custom

import java.util.concurrent.ExecutorService

/** The UI detaches handles immediately. Native teardown follows earlier work on the stream thread. */
internal class StreamSessions(
    private val executor: ExecutorService,
    private val close: (Long) -> Unit,
) {
    @Volatile
    var generation = 0L
        private set

    @Volatile
    var handle = 0L
        private set

    // A connect that finishes during teardown either publishes before reset or closes itself.
    fun adopt(attempt: Long, connected: Long): Boolean {
        synchronized(this) {
            if (generation == attempt && !executor.isShutdown && handle == 0L) {
                handle = connected
                return true
            }
        }
        close(connected)
        return false
    }

    @Synchronized
    fun reset(): Long {
        generation++
        val previous = handle
        handle = 0L
        if (previous != 0L) executor.execute { close(previous) }
        return generation
    }

    fun shutdown() {
        reset()
        executor.shutdown()
    }
}
