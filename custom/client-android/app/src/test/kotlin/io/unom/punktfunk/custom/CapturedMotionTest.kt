package io.unom.punktfunk.custom

import android.view.InputDevice
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class CapturedMotionTest {
    @Test
    fun relativeCaptureUsesTheReportingDevicesRanges() {
        val relative = InputDevice.SOURCE_MOUSE_RELATIVE
        val pad = InputDevice.SOURCE_TOUCHPAD
        val device = InputDevice.SOURCE_MOUSE or pad
        assertEquals(pad, capturedPadSource(pad, 0))
        assertEquals(relative, capturedPadSource(relative, device))
        assertNull(capturedPadSource(relative, InputDevice.SOURCE_MOUSE or relative))
        assertNull(capturedPadSource(relative, 0))

        val axis = CapturedAxis(100f)
        axis.calibrate(2f, 50f, relative = true)
        assertEquals(120, axis.take(500f, false))
        assertEquals(500, axis.take(500f, true))
        axis.calibrate(2f, 0f, relative = true)
        assertEquals(-120, axis.take(-500f, false))
        axis.calibrate(2f, 80f, relative = true)
        assertEquals(120, axis.take(800f, false))
    }

    @Test
    fun sameTravelOnDifferentPads() {
        val axis = CapturedAxis(100f)
        for (resolution in listOf(16f, 32f, 80f)) {
            axis.calibrate(0f, resolution)
            assertEquals(120, axis.take(10 * resolution, false))
            assertEquals(-120, axis.take(-10 * resolution, false))
            assertEquals(800, axis.take(800f, true))
        }
    }

    @Test
    fun missingResolutionUsesAxisSpanWithoutSpeedingUpCoarseDevices() {
        val axis = CapturedAxis(60f)
        axis.calibrate(3600f, 0f)
        assertEquals(120, axis.take(600f, false))
        axis.calibrate(600f, Float.NaN)
        assertEquals(100, axis.take(100f, false))
        axis.calibrate(0f, 0f)
        assertEquals(-50, axis.take(-100f, false))
    }

    @Test
    fun fractionsStayWithTheirSourceAcrossBatches() {
        val axis = CapturedAxis(100f)
        axis.calibrate(0f, 48f)
        assertEquals(0, axis.take(-3f, false))
        assertEquals(1, axis.take(1f, true))
        assertEquals(-1, axis.take(-1f, false))
        assertEquals(3, (1..12).sumOf { axis.take(1f, false) })
        assertEquals(0, axis.take(3f, false))
        axis.reset()
        assertEquals(0, axis.take(1f, false))
    }
}
