import Foundation
#if canImport(PunktfunkKit)
import PunktfunkKit
#endif

/// Refresh negotiation between a display's top rate and the player's FPS cap.
/// Opens the host display at the panel ceiling so `StreamPolicy` switches FPS without mode flashes.
struct StreamRefreshPlan: Equatable, Sendable {
    let openHz: UInt32
    let desiredHz: UInt32
    let policyMaxFps: UInt32

    static func resolve(maxFps: UInt32, panelMaxFps: UInt32) -> StreamRefreshPlan {
        let panel = max(panelMaxFps, 60)
        let desired = maxFps > 0 ? min(maxFps, panel) : panel
        let policy = maxFps > 0 ? desired : 0
        return StreamRefreshPlan(openHz: panel, desiredHz: desired, policyMaxFps: policy)
    }

    /// True when the display mode must change: a host with `StreamPolicy` only when the cap rises
    /// above what this session already requested, a legacy host whenever the cap differs.
    func needsModeSwitch(lastRequestedHz: UInt32, supportsStreamPolicy: Bool) -> Bool {
        guard desiredHz != lastRequestedHz else { return false }
        return !supportsStreamPolicy || desiredHz > lastRequestedHz
    }
}

/// Video codec, depth, and chroma handed to `ConnectOffer.resolve` off the main actor.
/// Hardware HEVC 4:4:4 wins; wired direct-LAN PyroWave 4:4:4 covers devices without it.
struct StreamVideoPolicy: Equatable, Sendable {
    let codec: String
    let tenBitSdr: Bool
    let enable444: Bool
    let hw444EightBit: Bool
    let hw444TenBit: Bool
    let pyrowaveBpp: Double?

    /// Gates 4:4:4 on hardware HEVC probes first, then wired direct-LAN automatic-rate PyroWave.
    /// The Metal probe runs only after the cheap fallback gates and 1 GbE budget pass.
    static func resolve(
        askHevc444: Bool,
        displayHDR: Bool,
        directLan: Bool,
        wiredEthernet: Bool,
        wireMtuCap: UInt16,
        bitrateKbps: UInt32,
        width: UInt32,
        height: UInt32,
        openHz: UInt32,
        hw444EightBit: @autoclosure () -> Bool,
        hw444TenBit: @autoclosure () -> Bool,
        pyroWave: @autoclosure () -> Bool
    ) -> StreamVideoPolicy {
        let can8 = askHevc444 ? hw444EightBit() : false
        let can10 = can8 && hw444TenBit()
        if can8 && (!displayHDR || can10) {
            return StreamVideoPolicy(
                codec: "hevc",
                tenBitSdr: can10,
                enable444: true,
                hw444EightBit: true,
                hw444TenBit: can10,
                pyrowaveBpp: nil
            )
        }
        let pyroEligible = askHevc444 && directLan && wiredEthernet
            && wireMtuCap == 0 && bitrateKbps == 0
        var bpp: Double?
        var tenBitSdr = true
        if pyroEligible {
            if displayHDR {
                bpp = pyrowaveBudgetBpp(width: width, height: height, openHz: openHz, isTenBit: true)
            } else if let tenBit = pyrowaveBudgetBpp(
                width: width, height: height, openHz: openHz, isTenBit: true
            ) {
                bpp = tenBit
            } else if let eightBit = pyrowaveBudgetBpp(
                width: width, height: height, openHz: openHz, isTenBit: false
            ) {
                // An 8-bit SDR PyroWave budget clears VIDEO_CAP_10BIT; codec fallback keeps 10-bit SDR.
                bpp = eightBit
                tenBitSdr = false
            }
        }
        let usePyroWave = bpp != nil && pyroWave()
        return StreamVideoPolicy(
            codec: usePyroWave ? "pyrowave" : "auto",
            tenBitSdr: usePyroWave ? tenBitSdr : true,
            enable444: usePyroWave,
            hw444EightBit: can8,
            hw444TenBit: can10,
            pyrowaveBpp: usePyroWave ? bpp : nil
        )
    }

    /// Highest automatic PyroWave bpp in [0.5, 1.0] that fits 900 Mbit/s at 4:4:4 in the
    /// negotiated depth; 10-bit adds 15%.
    static func pyrowaveBudgetBpp(
        width: UInt32,
        height: UInt32,
        openHz: UInt32,
        isTenBit: Bool
    ) -> Double? {
        guard width > 0, height > 0, openHz > 0 else { return nil }
        let depthFactor = isTenBit ? 1.15 : 1.0
        let bitsPerHundredth = Double(width) * Double(height) * Double(openHz)
            * 1.625 * depthFactor / 100.0
        for hundredths in stride(from: 100, through: 50, by: -1) {
            if bitsPerHundredth * Double(hundredths) <= 900_000_000.0 {
                return Double(hundredths) / 100.0
            }
        }
        return nil
    }
}

#if canImport(PunktfunkKit)
enum StreamVideoOffer {
    /// Builds the `ConnectOffer` and aligned `EffectiveSettings` with the hardware 4:4:4 probes,
    /// wired-LAN PyroWave Metal check, and AV1 check. Call off the main actor.
    static func build(
        base: EffectiveSettings,
        mode: (width: UInt32, height: UInt32, hz: UInt32),
        displayHDR: Bool,
        askHevc444: Bool,
        directLan: Bool,
        wiredEthernet: Bool,
        wireMtuCap: UInt16,
        hw444EightBit: @autoclosure () -> Bool = Stage444Probe.hwDecode444_8bit,
        hw444TenBit: @autoclosure () -> Bool = Stage444Probe.hwDecode444_10bit,
        pyroWave: @autoclosure () -> Bool = MetalWaveletDecoder.supported,
        av1: @autoclosure () -> Bool = AV1.hardwareDecodeSupported
    ) -> (settings: EffectiveSettings, offer: ConnectOffer) {
        let policy = StreamVideoPolicy.resolve(
            askHevc444: askHevc444,
            displayHDR: displayHDR,
            directLan: directLan,
            wiredEthernet: wiredEthernet,
            wireMtuCap: wireMtuCap,
            bitrateKbps: UInt32(clamping: base.bitrateKbps),
            width: mode.width,
            height: mode.height,
            openHz: mode.hz,
            hw444EightBit: hw444EightBit(),
            hw444TenBit: hw444TenBit(),
            pyroWave: pyroWave()
        )
        var settings = base
        settings.codec = policy.codec
        settings.hdrEnabled = true
        settings.tenBitSdr = policy.tenBitSdr
        settings.enable444 = policy.enable444
        if let pyrowaveBpp = policy.pyrowaveBpp {
            settings.pyrowaveBpp = pyrowaveBpp
        }
        let offer = ConnectOffer.resolve(
            settings,
            mode: mode,
            displayHDR: displayHDR,
            pyroWave: policy.codec == "pyrowave",
            av1: av1(),
            hw444EightBit: policy.hw444EightBit,
            hw444TenBit: policy.hw444TenBit
        )
        return (settings, offer)
    }
}
#endif

/// User-facing cause when a live session ends unexpectedly.
enum StreamSessionEnd {
    static func codecLabel(_ codecWire: UInt8) -> String {
        switch codecWire {
        case 0x01: return "H.264"
        case 0x04: return "AV1"
        case 0x08: return "PyroWave"
        default: return "HEVC"
        }
    }

    /// Names why a live session ended. Reason zero is a local decoder backstop only before the
    /// first frame; after one it is an unknown close.
    static func message(
        endReasonRaw: UInt8,
        hostRejectionMessage: String?,
        firstFrameSeen: Bool,
        codecWire: UInt8,
        isChroma444: Bool
    ) -> String {
        if let said = hostRejectionMessage?.trimmingCharacters(in: .whitespacesAndNewlines),
           !said.isEmpty
        {
            return said
        }
        switch endReasonRaw {
        case 0:
            if firstFrameSeen {
                return unexpectedEnded()
            }
            return decodeFailure(codecWire: codecWire, isChroma444: isChroma444)
        case 1:
            return ""
        case 2, 3:
            return hostClosed()
        case 4:
            return hostError()
        case 5:
            return lost()
        default:
            return unexpectedEnded()
        }
    }

    private static func decodeFailure(codecWire: UInt8, isChroma444: Bool) -> String {
        let codec = codecLabel(codecWire)
#if canImport(PunktfunkKit)
        if isChroma444 {
            return String(localized: L10n.endedDecodeFailed444)
        }
        return L10n.endedDecodeFailed(codec: codec)
#else
        if isChroma444 {
            return "Couldn't decode the 4:4:4 video. Turn off 4:4:4 or lower the resolution."
        }
        return "Couldn't start decoding the \(codec) video on this device"
#endif
    }

    private static func hostClosed() -> String {
#if canImport(PunktfunkKit)
        return String(localized: L10n.endedClosed)
#else
        return "The host closed the connection."
#endif
    }

    private static func hostError() -> String {
#if canImport(PunktfunkKit)
        return String(localized: L10n.endedHostError)
#else
        return "The host ended the stream because of an error"
#endif
    }

    private static func lost() -> String {
#if canImport(PunktfunkKit)
        return String(localized: L10n.endedLost)
#else
        return "Connection lost"
#endif
    }

    private static func unexpectedEnded() -> String {
#if canImport(PunktfunkKit)
        return String(localized: L10n.endedUnexpected)
#else
        return "The stream stopped unexpectedly"
#endif
    }
}
