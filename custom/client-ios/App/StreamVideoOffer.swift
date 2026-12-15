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

    /// True when the host's display mode itself must change instead of pacing through `StreamPolicy`.
    func needsModeSwitch(currentDisplayHz: UInt32, supportsStreamPolicy: Bool) -> Bool {
        guard desiredHz != currentDisplayHz else { return false }
        return !supportsStreamPolicy || desiredHz > currentDisplayHz
    }
}

/// Video codec, depth, and chroma handed to `ConnectOffer.resolve` off the main actor.
/// Hardware HEVC 4:4:4 wins; allowed direct-LAN PyroWave 4:4:4 covers devices without it.
struct StreamVideoPolicy: Equatable, Sendable {
    let codec: String
    let tenBitSdr: Bool
    let enable444: Bool
    let hw444EightBit: Bool
    let hw444TenBit: Bool
    let pyrowaveBpp: Double?

    /// Gates 4:4:4 on hardware HEVC probes first, then the direct-LAN automatic-rate PyroWave
    /// fallback. The Metal probe runs only after the cheap fallback gates and 1 GbE budget pass.
    static func resolve(
        askHevc444: Bool,
        displayHDR: Bool,
        directLan: Bool,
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
        let bpp = askHevc444 && directLan && wireMtuCap == 0 && bitrateKbps == 0
            ? pyrowaveBudgetBpp(width: width, height: height, openHz: openHz)
            : nil
        let usePyroWave = bpp != nil && pyroWave()
        return StreamVideoPolicy(
            codec: usePyroWave ? "pyrowave" : "auto",
            tenBitSdr: true,
            enable444: usePyroWave,
            hw444EightBit: can8,
            hw444TenBit: can10,
            pyrowaveBpp: usePyroWave ? bpp : nil
        )
    }

    /// Highest automatic PyroWave bpp in [0.5, 1.0] that fits 900 Mbit/s at 4:4:4 10-bit.
    static func pyrowaveBudgetBpp(
        width: UInt32,
        height: UInt32,
        openHz: UInt32
    ) -> Double? {
        guard width > 0, height > 0, openHz > 0 else { return nil }
        let bitsPerHundredth = Double(width) * Double(height) * Double(openHz)
            * 1.625 * 1.15 / 100.0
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
    /// PyroWave Metal check, and AV1 check. Call off the main actor.
    static func build(
        base: EffectiveSettings,
        mode: (width: UInt32, height: UInt32, hz: UInt32),
        displayHDR: Bool,
        askHevc444: Bool,
        directLan: Bool,
        wireMtuCap: UInt16
    ) -> (settings: EffectiveSettings, offer: ConnectOffer) {
        let policy = StreamVideoPolicy.resolve(
            askHevc444: askHevc444,
            displayHDR: displayHDR,
            directLan: directLan,
            wireMtuCap: wireMtuCap,
            bitrateKbps: UInt32(clamping: base.bitrateKbps),
            width: mode.width,
            height: mode.height,
            openHz: mode.hz,
            hw444EightBit: Stage444Probe.hwDecode444_8bit,
            hw444TenBit: Stage444Probe.hwDecode444_10bit,
            pyroWave: MetalWaveletDecoder.supported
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
            av1: AV1.hardwareDecodeSupported,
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

    /// Distinguishes a local decoder backstop (`endReasonRaw == 0`, connection still open) from a
    /// host rejection, network drop, or deliberate remote close.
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
            let codec = codecLabel(codecWire)
            if isChroma444 {
                return "This device couldn't decode the \(codec) 4:4:4 stream. Try turning off 4:4:4 or lowering the resolution."
            }
            return "This device couldn't decode the \(codec) stream. Try lowering the resolution."
        case 1:
            return ""
        case 2, 3:
            return "Session ended by remote host"
        case 4:
            return "The host ended the session with an error."
        case 5:
            return "Connection to the host was lost."
        default:
            return firstFrameSeen
                ? "Session ended by remote host"
                : "The session ended before the first frame arrived."
        }
    }
}
