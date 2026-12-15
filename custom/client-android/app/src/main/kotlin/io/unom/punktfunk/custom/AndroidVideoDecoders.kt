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
private const val PYROWAVE_10BIT_SCALE = 1.15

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

    private val hevc444Profiles: Set<Int> by lazy {
        readProfileConstants("HEVCProfileMain444", "HEVCProfileMain44410")
    }
    private val hevc444TenBitProfiles: Set<Int> by lazy {
        readProfileConstants("HEVCProfileMain44410")
    }
    @Volatile
    private var offeredPicks: Map<String, DecoderChoice?>? = null

    /**
     * Probed codec bits, 10-bit SDR, 4:4:4 gate, multi-slice, partial-frame, and range flags.
     * A 4:4:4 ask without hardware HEVC 4:4:4 may enable PyroWave 4:4:4 on an eligible
     * wired direct-LAN automatic-bitrate route when the open mode fits the auto bitrate budget;
     * the native probe runs lazily off the main thread.
     */
    fun offer(
        need: DecodeNeed,
        askHevc444: Boolean,
        directLan: Boolean,
        wiredEthernet: Boolean,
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
        val resolved = resolveVideoOfferDetailed(
            facts = facts,
            askHevc444 = askHevc444,
            api = api,
            vendorApi = vendorApiLevel(),
            hevc444Profiles = hevc444Profiles,
            hevc444TenBitProfiles = hevc444TenBitProfiles,
            listed = infos != null,
            directLan = directLan,
            wiredEthernet = wiredEthernet,
            wireMtuCap = wireMtuCap,
            bitrateKbps = bitrateKbps,
            openMode = openMode,
            pyroCapable = { NativeBridge.nativePyrowaveCapable() },
        )
        offeredPicks = MIMES.associateWith { mime ->
            resolved.picks[mime]?.let { DecoderChoice(it.name, it.lowLatency, it.pixelRate) }
        }
        return resolved.offer
    }

    /** Decoder chosen for [mime] by the last offer, or the current best pick when none ran. */
    fun pickDecoder(mime: String): DecoderChoice? {
        if (mime.isEmpty()) return null
        offeredPicks?.let { return it[mime] }
        val infos = codecInfos() ?: return null
        val facts = decoders(infos, mime).map { (info, caps) -> facts(info, caps, mime, null, false) }
        val best = bestDecoder(facts, Build.VERSION.SDK_INT) ?: return null
        return DecoderChoice(best.name, best.lowLatency, best.pixelRate)
    }

    private fun readProfileConstants(vararg names: String): Set<Int> =
        names.mapNotNull { field ->
            runCatching { CodecProfileLevel::class.java.getField(field).getInt(null) }.getOrNull()
        }.toSet()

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

/** Winning decoder per MIME: fitting decoders when any hardware decoder fits, else every usable one. */
private fun selectDecoders(facts: List<DecoderFacts>, api: Int): Map<String, DecoderFacts> {
    val anyHardwareFits = facts.any { it.usable() && it.isHardware(api) && it.fits }
    return facts.groupBy { it.mime }.mapNotNull { (mime, candidates) ->
        val eligible = candidates.filter { it.usable() && (it.fits || !anyHardwareFits) }
        bestDecoder(eligible, api)?.let { mime to it }
    }.toMap()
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

/** Hardware offer together with the winning decoder per MIME. */
internal data class ResolvedVideoOffer(
    val offer: VideoOffer,
    val picks: Map<String, DecoderFacts>,
)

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
    hevc444TenBitProfiles: Set<Int> = emptySet(),
    listed: Boolean = true,
    directLan: Boolean = false,
    wiredEthernet: Boolean = false,
    wireMtuCap: Int = 0,
    bitrateKbps: Int = 0,
    openMode: DecodeNeed? = null,
    pyroCapable: () -> Boolean = { false },
): VideoOffer = resolveVideoOfferDetailed(
    facts = facts,
    askHevc444 = askHevc444,
    api = api,
    vendorApi = vendorApi,
    hevc444Profiles = hevc444Profiles,
    hevc444TenBitProfiles = hevc444TenBitProfiles,
    listed = listed,
    directLan = directLan,
    wiredEthernet = wiredEthernet,
    wireMtuCap = wireMtuCap,
    bitrateKbps = bitrateKbps,
    openMode = openMode,
    pyroCapable = pyroCapable,
).offer

internal fun resolveVideoOfferDetailed(
    facts: List<DecoderFacts>,
    askHevc444: Boolean,
    api: Int,
    vendorApi: Int,
    hevc444Profiles: Set<Int>,
    hevc444TenBitProfiles: Set<Int> = emptySet(),
    listed: Boolean = true,
    directLan: Boolean = false,
    wiredEthernet: Boolean = false,
    wireMtuCap: Int = 0,
    bitrateKbps: Int = 0,
    openMode: DecodeNeed? = null,
    pyroCapable: () -> Boolean = { false },
): ResolvedVideoOffer {
    val hardware = resolveHardwareOfferDetailed(
        facts = facts,
        askHevc444 = askHevc444,
        api = api,
        vendorApi = vendorApi,
        hevc444Profiles = hevc444Profiles,
        hevc444TenBitProfiles = hevc444TenBitProfiles,
        listed = listed,
    )
    return ResolvedVideoOffer(
        offer = applyPyrowaveFallback(
            offer = hardware.offer,
            askHevc444 = askHevc444,
            directLan = directLan,
            wiredEthernet = wiredEthernet,
            wireMtuCap = wireMtuCap,
            bitrateKbps = bitrateKbps,
            openMode = openMode,
            pyroCapable = pyroCapable,
        ),
        picks = hardware.picks,
    )
}

/** Hardware-only offer; HEVC 4:4:4 needs a usable hardware decoder with a 4:4:4 profile. */
internal fun resolveHardwareOffer(
    facts: List<DecoderFacts>,
    askHevc444: Boolean,
    api: Int,
    vendorApi: Int,
    hevc444Profiles: Set<Int>,
    hevc444TenBitProfiles: Set<Int> = emptySet(),
    listed: Boolean = true,
): VideoOffer = resolveHardwareOfferDetailed(
    facts = facts,
    askHevc444 = askHevc444,
    api = api,
    vendorApi = vendorApi,
    hevc444Profiles = hevc444Profiles,
    hevc444TenBitProfiles = hevc444TenBitProfiles,
    listed = listed,
).offer

internal fun resolveHardwareOfferDetailed(
    facts: List<DecoderFacts>,
    askHevc444: Boolean,
    api: Int,
    vendorApi: Int,
    hevc444Profiles: Set<Int>,
    hevc444TenBitProfiles: Set<Int> = emptySet(),
    listed: Boolean = true,
): ResolvedVideoOffer {
    if (!listed) {
        return ResolvedVideoOffer(
            offer = VideoOffer(
                codecBits = CODEC_H264 or CODEC_HEVC,
                preferredCodec = 0,
                hevc444 = false,
                tenBitSdr = false,
                multiSliceOk = false,
                framePartsOk = false,
                studioRange = false,
                hevc444Hardware = false,
            ),
            picks = emptyMap(),
        )
    }
    val picks = selectDecoders(facts, api)
    val h264 = picks["video/avc"]
    val hevc = picks["video/hevc"]?.takeIf { it.isHardware(api) }
    val av1 = picks["video/av01"]?.takeIf { it.isHardware(api) }
    val hevcOk = hevc != null
    val av1Ok = av1 != null
    val codecBits = CODEC_H264 or
        (if (hevcOk) CODEC_HEVC else 0) or
        (if (av1Ok) CODEC_AV1 else 0)

    val hevc10 = hevc?.profiles?.any { it in TEN_BIT_PROFILES } == true
    val av110 = av1?.profiles?.any { it in TEN_BIT_PROFILES } == true

    val hevc444Hardware = hevc != null && hevc444Profiles.isNotEmpty() &&
        hevc.profiles.any { it in hevc444Profiles }
    val effectiveHevc444 = askHevc444 && hevc444Hardware
    val hevc444TenBit = effectiveHevc444 && hevc444TenBitProfiles.isNotEmpty() &&
        hevc?.profiles?.any { it in hevc444TenBitProfiles } == true
    val tenBitSdr = (hevcOk || av1Ok) &&
        (!hevcOk || hevc10 || hevc444TenBit) &&
        (!av1Ok || av110) &&
        (!effectiveHevc444 || hevc444TenBit)
    val preferredCodec = if (effectiveHevc444) CODEC_HEVC else 0

    val advertisedMimes = listOfNotNull(
        "video/avc",
        "video/hevc".takeIf { hevcOk },
        "video/av01".takeIf { av1Ok },
    )
    val advertisedPicks = advertisedMimes.map { mime -> mime to picks[mime] }
    val multiSliceOk = advertisedPicks.all { (_, pick) ->
        val name = pick?.name?.lowercase() ?: return@all false
        !name.startsWith("omx.amlogic") && !name.startsWith("c2.amlogic")
    }
    val framePartsOk = advertisedPicks.all { (_, pick) -> pick?.partialFrame == true }
    val studioRange = advertisedPicks.any { (_, pick) ->
        pick != null && limitedOnlyBt709Hal(pick.name, vendorApi)
    }

    return ResolvedVideoOffer(
        offer = VideoOffer(
            codecBits = codecBits,
            preferredCodec = preferredCodec,
            hevc444 = effectiveHevc444,
            tenBitSdr = tenBitSdr,
            multiSliceOk = multiSliceOk,
            framePartsOk = framePartsOk,
            studioRange = studioRange,
            hevc444Hardware = hevc444Hardware,
            maxH264Kbps = h264?.maxBitrateKbps ?: 0,
            maxHevcKbps = hevc?.maxBitrateKbps ?: 0,
            maxAv1Kbps = av1?.maxBitrateKbps ?: 0,
        ),
        picks = picks,
    )
}

/**
 * PyroWave 4:4:4 fallback for a 4:4:4 ask without hardware HEVC 4:4:4: a wired direct LAN,
 * no MTU cap, automatic bitrate, a fitting open mode, and a successful cached GPU probe.
 * Keeps 10-bit SDR with a 10-bit-fitting bitrate when offered; otherwise budgets 8-bit SDR.
 */
internal fun applyPyrowaveFallback(
    offer: VideoOffer,
    askHevc444: Boolean,
    directLan: Boolean,
    wiredEthernet: Boolean,
    wireMtuCap: Int,
    bitrateKbps: Int,
    openMode: DecodeNeed?,
    pyroCapable: () -> Boolean,
): VideoOffer {
    if (!askHevc444 || offer.hevc444Hardware || !directLan || !wiredEthernet ||
        wireMtuCap != 0 || bitrateKbps != 0
    ) return offer
    val mode = openMode ?: return offer
    val tenBitBppX100 = if (offer.tenBitSdr) pyrowaveBppX100For(mode, tenBit = true) else null
    val bppX100 = tenBitBppX100 ?: pyrowaveBppX100For(mode) ?: return offer
    val capable = runCatching(pyroCapable).getOrDefault(false)
    if (!capable) return offer
    return offer.copy(
        codecBits = offer.codecBits or CODEC_PYROWAVE,
        preferredCodec = CODEC_PYROWAVE,
        pyrowaveBppX100 = bppX100,
        tenBitSdr = tenBitBppX100 != null,
    )
}

private fun pyrowaveFitsBudget(mode: DecodeNeed, bppX100: Int, tenBit: Boolean): Boolean {
    val pixelsPerSecond =
        mode.width.toDouble() * mode.height.toDouble() * mode.fps.toDouble()
    val scale = PYROWAVE_444_8BIT_SCALE * if (tenBit) PYROWAVE_10BIT_SCALE else 1.0
    val bitsPerSecond = pixelsPerSecond * scale * (bppX100 / 100.0)
    return bitsPerSecond <= PYROWAVE_AUTO_BUDGET_BPS
}

/**
 * Highest hundredths of a bit per pixel in `[50, 100]` whose 4:4:4 rate fits 90% of a 1 GbE
 * link at the requested depth. Returns null when the mode is invalid or even 0.5 bpp exceeds it.
 */
internal fun pyrowaveBppX100For(mode: DecodeNeed?, tenBit: Boolean = false): Int? {
    if (mode == null || mode.width <= 0 || mode.height <= 0 || mode.fps <= 0) return null
    for (hundredths in PYROWAVE_AUTO_BPP_MAX downTo PYROWAVE_AUTO_BPP_MIN) {
        if (pyrowaveFitsBudget(mode, hundredths, tenBit)) return hundredths
    }
    return null
}
