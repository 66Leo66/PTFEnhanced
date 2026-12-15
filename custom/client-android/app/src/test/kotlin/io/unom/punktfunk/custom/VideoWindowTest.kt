package io.unom.punktfunk.custom

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class VideoWindowTest {
    // Match the numeric window produced by the native decoder, including missing output counters.
    private val sample = floatArrayOf(
        500f, 60f, -1f, -1f, 16f, 18.5f, 0f, 0f, 0f, 0f, 0f, 3.25f, 0f,
        2f, -1f, 132f, 14.25f, 0f, 0f, 0f, 60f, 1920f, 1080f, 0f, 0f, 5f,
    )

    @Test
    fun lossUsesWindowCountsAndRepairsCountIndividualShards() {
        val window = sample.toVideoWindow(1440, 2560)
        assertEquals(VideoWindow(14.25f, 16f, 60, 3.25f, 6.25f, 132, 75, 18500, 5, false), window)
        sample[13] = 0f
        assertEquals(0f, sample.toVideoWindow(1440, 1920)!!.lossPct, 0f)
    }

    @Test
    fun zeroPresentedFramesOverrideDecodeWhileMissingCountersFallBack() {
        fun read() = sample.toVideoWindow(0, 0)!!
        assertFalse(read().noOutput)
        sample[2] = 58f
        assertEquals(58, read().fps)
        sample[3] = 0f
        assertTrue(read().noOutput)
        sample[3] = 0.25f
        assertEquals(0, read().fps)
        assertFalse(read().noOutput)
        sample[3] = -1f
        sample[2] = 0f
        assertTrue(read().noOutput)
        sample[1] = 0f
        assertFalse(read().noOutput)
        assertEquals(100f, read().lossPct, 0f)
        sample[13] = 0f
        assertEquals(0f, read().lossPct, 0f)
    }

    @Test
    fun shorterWindowsUseOnlyAvailableMetrics() {
        val old = sample.copyOf(17)
        old[16] = -1f
        val window = old.toVideoWindow(1280, 1920)!!
        assertEquals(67, window.scalePct)
        assertEquals(0, window.rateCut)
        assertEquals(0f, window.rttMs, 0f)
        assertEquals(0, old.toVideoWindow(0, 1920)!!.scalePct)
        assertEquals(0, old.toVideoWindow(1280, 0)!!.scalePct)
        assertNull(old.copyOf(16).toVideoWindow(0, 0))
        old[0] = 0f
        assertNull(old.toVideoWindow(0, 0))
    }

    @Test
    fun firstFrameTelemetryGateThrottlesDrainsAndDebouncesReceivingDrops() {
        val gate = FirstFrameTelemetryGate(pollIntervalMs = 1_000L, receivingHoldMs = 2_000L)
        assertTrue(gate.canDrain(awaitingFirstFrame = true, nowMs = 1_000L))
        // A null stats drain does not consume the cooldown, so the same tick can retry.
        assertTrue(gate.canDrain(awaitingFirstFrame = true, nowMs = 1_000L))
        gate.noteDrained(nowMs = 1_000L)
        assertFalse(gate.canDrain(awaitingFirstFrame = true, nowMs = 1_150L))
        assertFalse(gate.canDrain(awaitingFirstFrame = true, nowMs = 1_999L))
        assertTrue(gate.canDrain(awaitingFirstFrame = true, nowMs = 2_000L))
        gate.noteDrained(nowMs = 2_000L)

        val active = VideoWindow(10f, 12f, 0, 0f, 0f, 0, 0, 20_000, 0, true)
        val idle = active.copy(mbps = 0f, noOutput = false)
        assertEquals(12f, gate.stabilize(active, awaitingFirstFrame = true, nowMs = 1_000L).mbps, 0f)
        // Brief zero-byte windows within receivingHoldMs keep the receiving state steady.
        assertEquals(12f, gate.stabilize(idle, awaitingFirstFrame = true, nowMs = 2_000L).mbps, 0f)
        // Sustained silence past receivingHoldMs clears the held rate.
        assertEquals(0f, gate.stabilize(idle, awaitingFirstFrame = true, nowMs = 3_000L).mbps, 0f)
        // Once streaming begins, every tick drains and passes raw zero-byte windows through.
        assertTrue(gate.canDrain(awaitingFirstFrame = false, nowMs = 3_150L))
        gate.noteDrained(nowMs = 3_150L)
        assertEquals(0f, gate.stabilize(idle, awaitingFirstFrame = false, nowMs = 3_150L).mbps, 0f)
    }
}
