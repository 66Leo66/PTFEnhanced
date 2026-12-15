package io.unom.punktfunk.custom

import android.media.MediaCodecInfo
import android.media.MediaCodecInfo.CodecCapabilities
import android.media.MediaCodecInfo.CodecProfileLevel
import android.media.MediaCodecInfo.VideoCapabilities
import android.media.MediaCodecInfo.VideoCapabilities.PerformancePoint
import android.media.MediaCodecList
import android.os.Build
import io.unom.punktfunk.kit.NativeBridge

internal const val CODEC_H264 = 0x01
internal const val CODEC_HEVC = 0x02
internal const val CODEC_AV1 = 0x04
internal const val CODEC_PYROWAVE = 0x08
internal const val PYROWAVE_AUTO_BPP_MIN = 50
internal const val PYROWAVE_AUTO_BPP_MAX = 100
private const val PYROWAVE_AUTO_BUDGET_BPS = 900_000_000.0
private const val PYROWAVE_444_8BIT_SCALE = 1.625

/** Ranked decoder pick for one MIME, handed to `NativeBridge.nativeStartVideo`. */
data class DecoderChoice(
    val name: String,
    val lowLatencyFeature: Boolean,
    val pixelRate: Long = 0L,
)

/** Requested stream geometry and rate for capability fitting. */
data class DecodeNeed(val width: Int, val height: Int, val fps: Int)

/** Probed hardware video offer and any PyroWave 4:4:4 fallback sent in `NativeBridge.nativeConnect`. */
data class VideoOffer(
    val codecBits: Int,
    val preferredCodec: Int,
    val hevc444: Boolean,
    val tenBitSdr: Boolean,
    val multiSliceOk: Boolean,
    val framePartsOk: Boolean,
    val studioRange: Boolean,
    val hevc444Hardware: Boolean,
    val pyrowaveBppX100: Int = 0,
    val maxH264Kbps: Int = 0,
    val maxHevcKbps: Int = 0,
    val maxAv1Kbps: Int = 0,
) {
    val pyrowave: Boolean get() = preferredCodec == CODEC_PYROWAVE
}

/** One decoder's facts for one MIME, extracted from `MediaCodecList`. */
internal data class DecoderFacts(
    val name: String,
    val mime: String,
    val hardware: Boolean,
    val profiles: List<Int> = emptyList(),
    val fits: Boolean = true,
    val lowLatency: Boolean = false,
    val secureRequired: Boolean = false,
    val partialFrame: Boolean? = false,
    val pixelRate: Long = 0L,
    val maxBitrateKbps: Int = 0,
)

/**
 * Probes `MediaCodecList` for real hardware capabilities and ranks decoders per MIME.
 * Call off the main thread before connecting and before starting video.
 */
object AndroidVideoDecoders {
    private val MIMES = listOf("video/avc", "video/hevc", "video/av01")

    private val hevc444Profiles: Set<Int> by lazy { readHevc444ProfileConstants() }

    /**
     * Probed codec bits, 10-bit SDR, 4:4:4 gate, multi-slice, partial-frame, and range flags.
     * A 4:4:4 ask without hardware HEVC 4:4:4 may enable PyroWave 4:4:4 on an eligible
     * direct-LAN automatic-bitrate route when the open mode fits the auto bitrate budget;
     * the native probe runs lazily off the main thread.
     */
    fun offer(
        need: DecodeNeed,
        askHevc444: Boolean,
        directLan: Boolean,
        wireMtuCap: Int,
        bitrateKbps: Int,
        openMode: DecodeNeed,
    ): VideoOffer {
        val api = Build.VERSION.SDK_INT
        val infos = codecInfos()
        val trust = infos != null && pointsTrusted(infos)
        val facts = MIMES.flatMap { mime ->
            infos?.let { decoders(it, mime) }.orEmpty().map { (info, caps) ->
                facts(info, caps, mime, need, trust)
            }
        }
        return resolveVideoOffer(
            facts = facts,
            askHevc444 = askHevc444,
            api = api,
            vendorApi = vendorApiLevel(),
            hevc444Profiles = hevc444Profiles,
            listed = infos != null,
            directLan = directLan,
            wireMtuCap = wireMtuCap,
            bitrateKbps = bitrateKbps,
            openMode = openMode,
            pyroCapable = { NativeBridge.nativePyrowaveCapable() },
        )
    }

    /** Best hardware decoder for [mime], or null to let the platform resolve its default. */
    fun pickDecoder(mime: String): DecoderChoice? {
        if (mime.isEmpty()) return null
        val infos = codecInfos() ?: return null
        val facts = decoders(infos, mime).map { (info, caps) -> facts(info, caps, mime, null, false) }
        val best = bestDecoder(facts, Build.VERSION.SDK_INT) ?: return null
        return DecoderChoice(best.name, best.lowLatency, best.pixelRate)
    }

    private fun readHevc444ProfileConstants(): Set<Int> {
        val names = listOf("HEVCProfileMain444", "HEVCProfileMain44410")
        return names.mapNotNull { field ->
            runCatching { CodecProfileLevel::class.java.getField(field).getInt(null) }.getOrNull()
        }.toSet()
    }

    private fun vendorApiLevel(): Int = runCatching {
        Class.forName("android.os.SystemProperties")
            .getMethod("getInt", String::class.java, Int::class.javaPrimitiveType)
            .invoke(null, "ro.vendor.api_level", 0) as Int
    }.getOrDefault(0)

    private fun codecInfos(): Array<MediaCodecInfo>? =
        runCatching { MediaCodecList(MediaCodecList.REGULAR_CODECS).codecInfos }.getOrNull()

    private fun decoders(
        infos: Array<MediaCodecInfo>,
        mime: String,
    ): List<Pair<MediaCodecInfo, CodecCapabilities>> =
        infos.filter { !it.isEncoder && mime in it.supportedTypes }.mapNotNull { info ->
            runCatching { info.getCapabilitiesForType(mime) }.getOrNull()?.let { info to it }
        }

    private fun facts(
        info: MediaCodecInfo,
        caps: CodecCapabilities,
        mime: String,
        need: DecodeNeed?,
        trustPoints: Boolean,
    ) = DecoderFacts(
        name = info.name,
        mime = mime,
        hardware = Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q && info.isHardwareAccelerated,
        profiles = caps.profileLevels.orEmpty().map { it.profile },
        fits = need == null || fits(caps, need, trustPoints),
        lowLatency = Build.VERSION.SDK_INT >= Build.VERSION_CODES.R &&
            runCatching { caps.isFeatureSupported(CodecCapabilities.FEATURE_LowLatency) }
                .getOrDefault(false),
        secureRequired = runCatching {
            caps.isFeatureRequired(CodecCapabilities.FEATURE_SecurePlayback)
        }.getOrDefault(false),
        partialFrame = runCatching {
            caps.isFeatureSupported(CodecCapabilities.FEATURE_PartialFrame)
        }.getOrNull(),
        pixelRate = caps.videoCapabilities?.let(::pixelRate) ?: 0L,
        maxBitrateKbps = normalizeDecoderMaxKbps(caps.videoCapabilities?.bitrateRange?.upper),
    )

    private fun pixelRate(video: VideoCapabilities): Long = runCatching {
        val w = video.supportedWidths.upper
        val h = video.getSupportedHeightsFor(w).upper
        (w.toLong() * h * video.getSupportedFrameRatesFor(w, h).upper).toLong()
    }.getOrDefault(0L)

    private fun fits(caps: CodecCapabilities, need: DecodeNeed, trustPoints: Boolean): Boolean {
        val video = caps.videoCapabilities ?: return false
        val (w, h, fps) = need
        if (fps <= 0) return video.isSizeSupported(w, h) || video.isSizeSupported(h, w)
        if (trustPoints && Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            val points = video.supportedPerformancePoints
            if (!points.isNullOrEmpty()) return points.any { it.covers(PerformancePoint(w, h, fps)) }
        }
        return video.areSizeAndRateSupported(w, h, fps.toDouble()) ||
            video.areSizeAndRateSupported(h, w, fps.toDouble())
    }

    private fun pointsTrusted(infos: Array<MediaCodecInfo>): Boolean {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.VANILLA_ICE_CREAM) return true
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) return false
        val avc = infos.filter { !it.isEncoder && "video/avc" in it.supportedTypes }
        val listed = avc.firstNotNullOfOrNull { info ->
            runCatching {
                info.getCapabilitiesForType("video/avc").videoCapabilities?.supportedPerformancePoints
            }.getOrNull()?.takeIf { it.isNotEmpty() }
        } ?: return false
        return listed.any { it.covers(PerformancePoint(1280, 720, 60)) }
    }
}

private val BLOCKED_PREFIXES = listOf("omx.google.", "c2.android.", "avcdecoder", "omx.ffmpeg.")
private val BLOCKED_EXACT = listOf("omx.qcom.video.decoder.hevcswvdec", "omx.sec.hevc.sw.dec")
private val VENDOR_PREFIXES = listOf(
    "omx.qcom", "c2.qti",
    "omx.mtk", "c2.mtk",
    "omx.exynos", "c2.exynos",
    "omx.nvidia", "c2.nvidia",
    "omx.amlogic", "c2.amlogic",
    "omx.rk", "c2.rk",
    "omx.realtek", "c2.realtek",
    "omx.hisi", "c2.hisi",
)

// Main10, Main10 HDR10, and Main10 HDR10+ share these numeric values across HEVC and AV1.
private val TEN_BIT_PROFILES = setOf(0x2, 0x1000, 0x2000)

internal fun softwareByName(name: String): Boolean {
    val n = name.lowercase()
    if (n.startsWith("arc.")) return false
    return n.startsWith("omx.google.") || n.startsWith("omx.ffmpeg.") || n.startsWith("c2.android.") ||
        ".sw." in n || n.endsWith("swvdec") || !(n.startsWith("omx.") || n.startsWith("c2."))
}

private fun DecoderFacts.isHardware(api: Int): Boolean =
    if (api >= Build.VERSION_CODES.Q) hardware else !softwareByName(name)

private fun DecoderFacts.usable(): Boolean {
    val n = name.lowercase()
    return BLOCKED_PREFIXES.none { n.startsWith(it) } && n !in BLOCKED_EXACT &&
        !n.endsWith(".secure") && !secureRequired
}

/** Ranks usable decoders: hardware > SoC vendor > `FEATURE_LowLatency`, preserving list order on ties. */
internal fun bestDecoder(decoders: List<DecoderFacts>, api: Int): DecoderFacts? =
    decoders.filter { it.usable() }.maxByOrNull { f ->
        val vendor = VENDOR_PREFIXES.any { f.name.lowercase().startsWith(it) }
        (if (f.isHardware(api)) 100 else 0) + (if (vendor) 40 else 0) + (if (f.lowLatency) 20 else 0)
    }

/** Qualcomm HALs below vendor API 33 ignore full-range BT.709 tags and clip studio range. */
internal fun limitedOnlyBt709Hal(decoder: String, vendorApi: Int): Boolean {
    val name = decoder.lowercase()
    val qualcomm = name.startsWith("c2.qti") || name.startsWith("omx.qcom")
    return qualcomm && vendorApi < Build.VERSION_CODES.TIRAMISU
}

/**
 * Converts `VideoCapabilities.bitrateRange.upper` (bps) into kbps for ABR ceiling gating.
 * Ignores implausibly tiny XML entries (< 10 Mbps) and unbounded `Int.MAX_VALUE` sentinels (>= 1 Gbps).
 */
internal fun normalizeDecoderMaxKbps(upperBps: Int?): Int {
    if (upperBps == null || upperBps <= 0) return 0
    val kbps = upperBps / 1_000
    if (kbps < 10_000 || kbps >= 1_000_000) return 0
    return kbps
}

/**
 * Resolves honest wire capabilities from probed decoder facts plus any PyroWave fallback.
 * Hardware HEVC 4:4:4 wins even on EasyTier; PyroWave 4:4:4 only fills an eligible 4:4:4 ask.
 */
internal fun resolveVideoOffer(
    facts: List<DecoderFacts>,
    askHevc444: Boolean,
    api: Int,
    vendorApi: Int,
    hevc444Profiles: Set<Int>,
    listed: Boolean = true,
    directLan: Boolean = false,
    wireMtuCap: Int = 0,
    bitrateKbps: Int = 0,
    openMode: DecodeNeed? = null,
    pyroCapable: () -> Boolean = { false },
): VideoOffer {
    val offer = resolveHardwareOffer(
        facts = facts,
        askHevc444 = askHevc444,
        api = api,
        vendorApi = vendorApi,
        hevc444Profiles = hevc444Profiles,
        listed = listed,
    )
    return applyPyrowaveFallback(
        offer = offer,
        askHevc444 = askHevc444,
        directLan = directLan,
        wireMtuCap = wireMtuCap,
        bitrateKbps = bitrateKbps,
        openMode = openMode,
        pyroCapable = pyroCapable,
    )
}

/** Hardware-only offer; HEVC 4:4:4 needs a usable hardware decoder with a 4:4:4 profile. */
internal fun resolveHardwareOffer(
    facts: List<DecoderFacts>,
    askHevc444: Boolean,
    api: Int,
    vendorApi: Int,
    hevc444Profiles: Set<Int>,
    listed: Boolean = true,
): VideoOffer {
    if (!listed) {
        return VideoOffer(
            codecBits = CODEC_H264 or CODEC_HEVC,
            preferredCodec = 0,
            hevc444 = false,
            tenBitSdr = false,
            multiSliceOk = false,
            framePartsOk = false,
            studioRange = false,
            hevc444Hardware = false,
        )
    }
    val sized = facts.any { it.usable() && it.isHardware(api) && it.fits }
    fun hwMatches(mime: String, predicate: (DecoderFacts) -> Boolean = { true }): Boolean =
        facts.any { f ->
            f.mime == mime && f.usable() && f.isHardware(api) && (f.fits || !sized) && predicate(f)
        }

    val hevcOk = hwMatches("video/hevc")
    val av1Ok = hwMatches("video/av01")
    val codecBits = CODEC_H264 or
        (if (hevcOk) CODEC_HEVC else 0) or
        (if (av1Ok) CODEC_AV1 else 0)

    val hevc10 = hevcOk && hwMatches("video/hevc") { f -> f.profiles.any { it in TEN_BIT_PROFILES } }
    val av110 = av1Ok && hwMatches("video/av01") { f -> f.profiles.any { it in TEN_BIT_PROFILES } }
    val tenBitSdr = (hevcOk || av1Ok) && (!hevcOk || hevc10) && (!av1Ok || av110)

    val hevc444Hardware = hevcOk && hevc444Profiles.isNotEmpty() &&
        hwMatches("video/hevc") { f -> f.profiles.any { it in hevc444Profiles } }
    val effectiveHevc444 = askHevc444 && hevc444Hardware
    val preferredCodec = if (effectiveHevc444) CODEC_HEVC else 0

    val allFacts = facts.map { it.copy(fits = true) }
    val advertisedMimes = listOfNotNull(
        "video/avc",
        "video/hevc".takeIf { hevcOk },
        "video/av01".takeIf { av1Ok },
    )
    val picks = advertisedMimes.map { mime ->
        mime to bestDecoder(allFacts.filter { it.mime == mime }, api)
    }
    val multiSliceOk = picks.all { (_, pick) ->
        val name = pick?.name?.lowercase() ?: return@all false
        !name.startsWith("omx.amlogic") && !name.startsWith("c2.amlogic")
    }
    val framePartsOk = picks.all { (_, pick) -> pick?.partialFrame == true }
    val studioRange = picks.any { (_, pick) ->
        pick != null && limitedOnlyBt709Hal(pick.name, vendorApi)
    }

    val picksByMime = picks.toMap()

    return VideoOffer(
        codecBits = codecBits,
        preferredCodec = preferredCodec,
        hevc444 = effectiveHevc444,
        tenBitSdr = tenBitSdr,
        multiSliceOk = multiSliceOk,
        framePartsOk = framePartsOk,
        studioRange = studioRange,
        hevc444Hardware = hevc444Hardware,
        maxH264Kbps = picksByMime["video/avc"]?.maxBitrateKbps ?: 0,
        maxHevcKbps = picksByMime["video/hevc"]?.maxBitrateKbps ?: 0,
        maxAv1Kbps = picksByMime["video/av01"]?.maxBitrateKbps ?: 0,
    )
}

/**
 * PyroWave 4:4:4 fallback for a 4:4:4 ask without hardware HEVC 4:4:4: direct LAN, no MTU cap,
 * automatic bitrate, a fitting open mode, and a successful cached GPU probe. Failures keep 4:2:0.
 */
internal fun applyPyrowaveFallback(
    offer: VideoOffer,
    askHevc444: Boolean,
    directLan: Boolean,
    wireMtuCap: Int,
    bitrateKbps: Int,
    openMode: DecodeNeed?,
    pyroCapable: () -> Boolean,
): VideoOffer {
    if (!askHevc444 || offer.hevc444Hardware || !directLan ||
        wireMtuCap != 0 || bitrateKbps != 0
    ) return offer
    val bppX100 = pyrowaveBppX100For(openMode) ?: return offer
    val capable = runCatching(pyroCapable).getOrDefault(false)
    if (!capable) return offer
    return offer.copy(
        codecBits = offer.codecBits or CODEC_PYROWAVE,
        preferredCodec = CODEC_PYROWAVE,
        pyrowaveBppX100 = bppX100,
        tenBitSdr = false,
    )
}

/**
 * Highest hundredths of a bit per pixel in `[50, 100]` whose 4:4:4 8-bit rate fits 90% of a 1 GbE link.
 * Returns null when the mode is invalid or even 0.5 bpp exceeds the budget.
 */
internal fun pyrowaveBppX100For(mode: DecodeNeed?): Int? {
    if (mode == null || mode.width <= 0 || mode.height <= 0 || mode.fps <= 0) return null
    val pixelsPerSecond =
        mode.width.toDouble() * mode.height.toDouble() * mode.fps.toDouble()
    for (hundredths in PYROWAVE_AUTO_BPP_MAX downTo PYROWAVE_AUTO_BPP_MIN) {
        val bitsPerSecond =
            pixelsPerSecond * PYROWAVE_444_8BIT_SCALE * (hundredths.toDouble() / 100.0)
        if (bitsPerSecond <= PYROWAVE_AUTO_BUDGET_BPS) return hundredths
    }
    return null
}
