package io.unom.punktfunk.custom

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class AndroidVideoDecodersTest {
    private val qti8Elite = listOf(
        DecoderFacts(
            name = "c2.qti.avc.decoder",
            mime = "video/avc",
            hardware = true,
            profiles = listOf(0x01, 0x08),
            lowLatency = true,
            partialFrame = true,
            pixelRate = 1_990_656_000L,
        ),
        DecoderFacts(
            name = "c2.qti.hevc.decoder",
            mime = "video/hevc",
            hardware = true,
            profiles = listOf(0x01, 0x02, 0x1000),
            lowLatency = true,
            partialFrame = true,
            pixelRate = 1_990_656_000L,
        ),
        DecoderFacts(
            name = "c2.qti.av1.decoder",
            mime = "video/av01",
            hardware = true,
            profiles = listOf(0x01, 0x02),
            lowLatency = true,
            partialFrame = true,
            pixelRate = 1_990_656_000L,
        ),
        DecoderFacts(
            name = "c2.android.hevc.decoder",
            mime = "video/hevc",
            hardware = false,
            profiles = listOf(0x01, 0x02, 0x10),
        ),
    )

    @Test
    fun snapdragon8EliteDropsUnsupportedHevc444AndKeeps10BitAndMultiSlice() {
        val offer = resolveVideoOffer(
            facts = qti8Elite,
            askHevc444 = true,
            api = 35,
            vendorApi = 202404,
            hevc444Profiles = emptySet(),
        )
        assertEquals(CODEC_H264 or CODEC_HEVC or CODEC_AV1, offer.codecBits)
        assertEquals(0, offer.preferredCodec)
        assertFalse(offer.hevc444)
        assertFalse(offer.hevc444Hardware)
        assertTrue(offer.tenBitSdr)
        assertTrue(offer.multiSliceOk)
        assertTrue(offer.framePartsOk)
        assertFalse(offer.studioRange)
    }

    @Test
    fun softwareHevc444NeverUnlocksHardwareHevc444Gate() {
        val offer = resolveVideoOffer(
            facts = qti8Elite,
            askHevc444 = true,
            api = 37,
            vendorApi = 202604,
            hevc444Profiles = setOf(0x10),
        )
        assertFalse(offer.hevc444Hardware)
        assertFalse(offer.hevc444)
        assertEquals(0, offer.preferredCodec)
    }

    @Test
    fun hardwareHevc444ProfileEnables444AndPrefersHevc() {
        val withHw444 = qti8Elite.map {
            if (it.name == "c2.qti.hevc.decoder") it.copy(profiles = it.profiles + 0x10) else it
        }
        val asked = resolveVideoOffer(
            facts = withHw444,
            askHevc444 = true,
            api = 37,
            vendorApi = 202604,
            hevc444Profiles = setOf(0x10),
        )
        assertTrue(asked.hevc444Hardware)
        assertTrue(asked.hevc444)
        assertEquals(CODEC_HEVC, asked.preferredCodec)

        val unasked = resolveVideoOffer(
            facts = withHw444,
            askHevc444 = false,
            api = 37,
            vendorApi = 202604,
            hevc444Profiles = setOf(0x10),
        )
        assertTrue(unasked.hevc444Hardware)
        assertFalse(unasked.hevc444)
        assertEquals(0, unasked.preferredCodec)
    }

    @Test
    fun amlogicDisablesMultiSliceAndOldQualcommRequestsStudioRange() {
        val amlogic = listOf(
            DecoderFacts("c2.amlogic.avc.decoder", "video/avc", hardware = true),
            DecoderFacts("c2.amlogic.hevc.decoder", "video/hevc", hardware = true, profiles = listOf(0x01)),
        )
        val amlOffer = resolveVideoOffer(amlogic, askHevc444 = false, api = 33, vendorApi = 33, hevc444Profiles = emptySet())
        assertFalse(amlOffer.multiSliceOk)
        assertFalse(amlOffer.tenBitSdr)

        val oldQcom = listOf(
            DecoderFacts("c2.qti.avc.decoder", "video/avc", hardware = true),
            DecoderFacts("c2.qti.hevc.decoder", "video/hevc", hardware = true, profiles = listOf(0x01, 0x02)),
        )
        val oldOffer = resolveVideoOffer(oldQcom, askHevc444 = false, api = 31, vendorApi = 31, hevc444Profiles = emptySet())
        assertTrue(oldOffer.studioRange)
        assertTrue(oldOffer.tenBitSdr)
    }

    @Test
    fun highModeBeyondEveryPerformancePointKeepsHardwareCodecs() {
        val oversize = qti8Elite.map { it.copy(fits = false) }
        val offer = resolveVideoOffer(oversize, askHevc444 = false, api = 35, vendorApi = 202404, hevc444Profiles = emptySet())
        assertEquals(CODEC_H264 or CODEC_HEVC or CODEC_AV1, offer.codecBits)
    }

    @Test
    fun mixed8BitAv1And10BitHevcDropsTenBitSdrWithoutDroppingAv1() {
        val mixed = qti8Elite.map {
            if (it.name == "c2.qti.av1.decoder") it.copy(profiles = listOf(0x01)) else it
        }
        val offer = resolveVideoOffer(mixed, askHevc444 = false, api = 35, vendorApi = 202404, hevc444Profiles = emptySet())
        assertEquals(CODEC_H264 or CODEC_HEVC or CODEC_AV1, offer.codecBits)
        assertFalse(offer.tenBitSdr)
    }

    @Test
    fun bestDecoderPrefersHardwareVendorLowLatencyAndSkipsSecureOrBlocked() {
        val list = listOf(
            DecoderFacts("c2.android.hevc.decoder", "video/hevc", hardware = false, lowLatency = true),
            DecoderFacts("c2.qti.hevc.decoder.secure", "video/hevc", hardware = true, lowLatency = true),
            DecoderFacts("c2.vendor.hevc.decoder", "video/hevc", hardware = true, lowLatency = true),
            DecoderFacts("c2.qti.hevc.decoder", "video/hevc", hardware = true, lowLatency = true, pixelRate = 999L),
        )
        val picked = bestDecoder(list, api = 35)
        assertEquals("c2.qti.hevc.decoder", picked?.name)
        assertEquals(999L, picked?.pixelRate)
        assertNull(bestDecoder(listOf(DecoderFacts("omx.google.hevc.decoder", "video/hevc", hardware = false)), api = 35))
    }

    @Test
    fun unreadableCodecListFallsBackSafely() {
        val offer = resolveVideoOffer(
            facts = emptyList(),
            askHevc444 = true,
            api = 35,
            vendorApi = 0,
            hevc444Profiles = emptySet(),
            listed = false,
        )
        assertEquals(CODEC_H264 or CODEC_HEVC, offer.codecBits)
        assertFalse(offer.hevc444)
        assertFalse(offer.tenBitSdr)
        assertFalse(offer.multiSliceOk)
    }

    @Test
    fun normalizesAndPropagatesHardwareDecoderMaxBitratePerCodec() {
        assertEquals(0, normalizeDecoderMaxKbps(null))
        assertEquals(0, normalizeDecoderMaxKbps(0))
        assertEquals(0, normalizeDecoderMaxKbps(5_000_000))
        assertEquals(160_000, normalizeDecoderMaxKbps(160_000_000))
        assertEquals(240_000, normalizeDecoderMaxKbps(240_000_000))
        assertEquals(0, normalizeDecoderMaxKbps(Int.MAX_VALUE))

        val withCaps = qti8Elite.map {
            when (it.name) {
                "c2.qti.avc.decoder" -> it.copy(maxBitrateKbps = 120_000)
                "c2.qti.hevc.decoder" -> it.copy(maxBitrateKbps = 160_000)
                "c2.qti.av1.decoder" -> it.copy(maxBitrateKbps = 200_000)
                else -> it.copy(maxBitrateKbps = 50_000)
            }
        }
        val offer = resolveVideoOffer(
            facts = withCaps,
            askHevc444 = false,
            api = 35,
            vendorApi = 202404,
            hevc444Profiles = emptySet(),
        )
        assertEquals(120_000, offer.maxH264Kbps)
        assertEquals(160_000, offer.maxHevcKbps)
        assertEquals(200_000, offer.maxAv1Kbps)
    }
}
