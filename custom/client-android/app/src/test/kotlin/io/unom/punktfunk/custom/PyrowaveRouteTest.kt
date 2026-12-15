package io.unom.punktfunk.custom

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class PyrowaveRouteTest {
    private val noHardware444 = listOf(
        DecoderFacts(
            name = "c2.qti.avc.decoder",
            mime = "video/avc",
            hardware = true,
            profiles = listOf(0x01, 0x08),
            lowLatency = true,
            partialFrame = true,
        ),
        DecoderFacts(
            name = "c2.qti.hevc.decoder",
            mime = "video/hevc",
            hardware = true,
            profiles = listOf(0x01, 0x02, 0x1000),
            lowLatency = true,
            partialFrame = true,
        ),
        DecoderFacts(
            name = "c2.qti.av1.decoder",
            mime = "video/av01",
            hardware = true,
            profiles = listOf(0x01, 0x02),
            lowLatency = true,
            partialFrame = true,
        ),
    )

    private val withHardware444 = noHardware444.map {
        if (it.name == "c2.qti.hevc.decoder") it.copy(profiles = it.profiles + 0x10) else it
    }

    private val hevc444Profiles = setOf(0x10)
    private val allHardwareCodecs = CODEC_H264 or CODEC_HEVC or CODEC_AV1

    private fun resolve(
        facts: List<DecoderFacts> = noHardware444,
        profiles: Set<Int> = emptySet(),
        askHevc444: Boolean = true,
        directLan: Boolean = true,
        wiredEthernet: Boolean = true,
        wireMtuCap: Int = 0,
        bitrateKbps: Int = 0,
        openMode: DecodeNeed? = DecodeNeed(2560, 1440, 60),
        probe: () -> Boolean = { error("PyroWave probe ran on an ineligible route") },
    ): VideoOffer = resolveVideoOffer(
        facts = facts,
        askHevc444 = askHevc444,
        api = 35,
        vendorApi = 202404,
        hevc444Profiles = profiles,
        directLan = directLan,
        wiredEthernet = wiredEthernet,
        wireMtuCap = wireMtuCap,
        bitrateKbps = bitrateKbps,
        openMode = openMode,
        pyroCapable = probe,
    )

    @Test
    fun hardwareHevc444WinsEvenOnEasyTierAndFixedBitrate() {
        var calls = 0
        val offer = resolve(
            facts = withHardware444,
            profiles = hevc444Profiles,
            directLan = false,
            wireMtuCap = 1200,
            bitrateKbps = 20_000,
            probe = { calls++; true },
        )
        assertEquals(0, calls)
        assertTrue(offer.hevc444Hardware)
        assertTrue(offer.hevc444)
        assertFalse(offer.pyrowave)
        assertEquals(CODEC_HEVC, offer.preferredCodec)
        assertEquals(allHardwareCodecs, offer.codecBits)
        assertFalse(offer.tenBitSdr)
        assertEquals(0, offer.pyrowaveBppX100)
    }

    @Test
    fun requestOffNeverEnablesPyrowaveAndKeepsHardwareTenBit() {
        var calls = 0
        val offer = resolve(
            facts = withHardware444,
            profiles = hevc444Profiles,
            askHevc444 = false,
            probe = { calls++; true },
        )
        assertEquals(0, calls)
        assertFalse(offer.hevc444)
        assertFalse(offer.pyrowave)
        assertEquals(0, offer.preferredCodec)
        assertEquals(0, offer.pyrowaveBppX100)
        assertTrue(offer.tenBitSdr)
    }

    @Test
    fun eligibleDirectLanAutoRouteEnablesPyrowave444AndKeepsFallbackCodecs() {
        var calls = 0
        val offer = resolve(wiredEthernet = true, probe = { calls++; true })
        assertEquals(1, calls)
        assertFalse(offer.hevc444Hardware)
        assertFalse(offer.hevc444)
        assertTrue(offer.pyrowave)
        assertEquals(CODEC_PYROWAVE, offer.preferredCodec)
        assertEquals(allHardwareCodecs or CODEC_PYROWAVE, offer.codecBits)
        assertEquals(100, offer.pyrowaveBppX100)
        assertTrue(offer.tenBitSdr)
        assertTrue(offer.multiSliceOk)
        assertTrue(offer.framePartsOk)
        assertFalse(offer.studioRange)
    }

    @Test
    fun wifiDirectLanRejectsPyrowaveWithoutProbing() {
        var calls = 0
        val offer = resolve(directLan = true, wiredEthernet = false, probe = { calls++; true })
        assertEquals(0, calls)
        assertFalse(offer.pyrowave)
        assertFalse(offer.hevc444)
        assertFalse(offer.hevc444Hardware)
        assertEquals(0, offer.preferredCodec)
        assertEquals(allHardwareCodecs, offer.codecBits)
        assertEquals(0, offer.pyrowaveBppX100)
        assertTrue(offer.tenBitSdr)
    }

    @Test
    fun routeAndRateGatesNeverRunProbeAndKeepHardwareFlags() {
        data class Case(val name: String, val directLan: Boolean, val wireMtuCap: Int, val bitrateKbps: Int)
        val cases = listOf(
            Case("public, WAN, or unknown route", directLan = false, wireMtuCap = 0, bitrateKbps = 0),
            Case("EasyTier MTU cap", directLan = true, wireMtuCap = 1200, bitrateKbps = 0),
            Case("fixed bitrate", directLan = true, wireMtuCap = 0, bitrateKbps = 20_000),
            Case("fixed bitrate with MTU cap", directLan = true, wireMtuCap = 1200, bitrateKbps = 20_000),
        )
        for (case in cases) {
            var calls = 0
            val offer = resolve(
                directLan = case.directLan,
                wireMtuCap = case.wireMtuCap,
                bitrateKbps = case.bitrateKbps,
                probe = { calls++; true },
            )
            assertEquals(case.name, 0, calls)
            assertFalse(case.name, offer.pyrowave)
            assertFalse(case.name, offer.hevc444)
            assertFalse(case.name, offer.hevc444Hardware)
            assertEquals(case.name, 0, offer.preferredCodec)
            assertEquals(case.name, allHardwareCodecs, offer.codecBits)
            assertEquals(case.name, 0, offer.pyrowaveBppX100)
            assertTrue(case.name, offer.tenBitSdr)
        }
    }

    @Test
    fun failedProbeFailsClosedToRegularHardwareRoute() {
        val probes = listOf<() -> Boolean>(
            { false },
            { throw UnsatisfiedLinkError("native probe unavailable") },
        )
        for (probe in probes) {
            var calls = 0
            val offer = resolve(probe = { calls++; probe() })
            assertEquals(1, calls)
            assertFalse(offer.pyrowave)
            assertFalse(offer.hevc444)
            assertFalse(offer.hevc444Hardware)
            assertEquals(0, offer.preferredCodec)
            assertEquals(allHardwareCodecs, offer.codecBits)
            assertEquals(0, offer.pyrowaveBppX100)
            assertTrue(offer.tenBitSdr)
        }
    }

    @Test
    fun autoPyrowaveBudgetMatchesPc() {
        assertEquals(100, pyrowaveBppX100For(DecodeNeed(2560, 1440, 60)))
        assertEquals(100, pyrowaveBppX100For(DecodeNeed(2560, 1440, 120)))
        assertEquals(62, pyrowaveBppX100For(DecodeNeed(2560, 1440, 240)))
        val high = pyrowaveBppX100For(DecodeNeed(3052, 2160, 120))
        assertEquals(70, high)
        assertTrue(high != null && high < 100)
        assertNull(pyrowaveBppX100For(DecodeNeed(3840, 2160, 240)))
        assertNull(pyrowaveBppX100For(DecodeNeed(0, 1440, 60)))
        assertNull(pyrowaveBppX100For(DecodeNeed(2560, 1440, 0)))
    }

    @Test
    fun highModeUsesReducedPyrowaveBpp() {
        val mode = DecodeNeed(3052, 2160, 120)
        val offer = resolve(
            openMode = mode,
            probe = { true },
        )
        assertTrue(offer.pyrowave)
        assertEquals(CODEC_PYROWAVE, offer.preferredCodec)
        assertEquals(60, offer.pyrowaveBppX100)
        assertEquals(70, pyrowaveBppX100For(mode))
        assertFalse(offer.hevc444)
        assertTrue(offer.tenBitSdr)
    }

    @Test
    fun tenBitSdrStaysWhenTenBitPyrowaveFitsBudget() {
        val offer = resolve(
            openMode = DecodeNeed(2560, 1440, 120),
            probe = { true },
        )
        assertTrue(offer.pyrowave)
        assertEquals(100, offer.pyrowaveBppX100)
        assertTrue(offer.tenBitSdr)
    }

    @Test
    fun tenBitSdrDropsWhenTenBitPyrowaveExceedsBudget() {
        val mode = DecodeNeed(3840, 2160, 120)
        val offer = resolve(
            openMode = mode,
            probe = { true },
        )
        assertTrue(offer.pyrowave)
        assertEquals(55, offer.pyrowaveBppX100)
        assertNull(pyrowaveBppX100For(mode, tenBit = true))
        assertFalse(offer.tenBitSdr)
    }

    @Test
    fun eightBitOfferStaysEightBitWhenPyrowaveFits() {
        val eightBitOnly = noHardware444.map {
            if (it.name == "c2.qti.hevc.decoder") it.copy(profiles = listOf(0x01)) else it
        }.map {
            if (it.name == "c2.qti.av1.decoder") it.copy(profiles = listOf(0x01)) else it
        }
        val offer = resolve(facts = eightBitOnly, probe = { true })
        assertTrue(offer.pyrowave)
        assertFalse(offer.tenBitSdr)
    }

    @Test
    fun noBudgetOrInvalidModeRetains420WithoutProbe() {
        val modes = listOf<DecodeNeed?>(
            DecodeNeed(3840, 2160, 240),
            DecodeNeed(0, 1440, 60),
            DecodeNeed(2560, 1440, 0),
            null,
        )
        for (mode in modes) {
            var calls = 0
            val offer = resolve(
                openMode = mode,
                probe = { calls++; true },
            )
            assertEquals(mode.toString(), 0, calls)
            assertFalse(mode.toString(), offer.pyrowave)
            assertEquals(mode.toString(), 0, offer.preferredCodec)
            assertEquals(mode.toString(), allHardwareCodecs, offer.codecBits)
            assertEquals(mode.toString(), 0, offer.pyrowaveBppX100)
            assertFalse(mode.toString(), offer.hevc444)
            assertTrue(mode.toString(), offer.tenBitSdr)
        }
    }
}
