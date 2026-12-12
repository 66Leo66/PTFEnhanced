package io.unom.punktfunk.custom

import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class StreamSessionsTest {
    @Test
    fun destructionDrainsCleanupBehindBusyWork() {
        for (disconnectFirst in listOf(false, true)) {
            val worker = Executors.newSingleThreadExecutor()
            val released = mutableListOf<Long>()
            val sessions = StreamSessions(worker) { released.add(it) }
            val latch = CountDownLatch(1)
            worker.execute { latch.await(5, TimeUnit.SECONDS) }
            try {
                assertTrue(sessions.adopt(sessions.reset(), 17))
                if (disconnectFirst) sessions.reset()
                sessions.shutdown()
                assertEquals(0L, sessions.handle)
                assertFalse(worker.isTerminated)
            } finally {
                latch.countDown()
                worker.shutdown()
            }
            assertTrue(worker.awaitTermination(5, TimeUnit.SECONDS))
            assertEquals(listOf(17L), released)
        }
    }

    @Test
    fun connectFinishingAfterDestructionClosesItsOwnHandle() {
        val worker = Executors.newSingleThreadExecutor()
        val released = mutableListOf<Long>()
        val sessions = StreamSessions(worker) { released.add(it) }
        val attempt = sessions.reset()
        val latch = CountDownLatch(1)
        val adopted = worker.submit<Boolean> {
            latch.await(5, TimeUnit.SECONDS)
            sessions.adopt(attempt, 23)
        }
        sessions.shutdown()
        latch.countDown()
        assertFalse(adopted.get(5, TimeUnit.SECONDS))
        assertEquals(listOf(23L), released)
        assertEquals(0L, sessions.handle)
    }
}
