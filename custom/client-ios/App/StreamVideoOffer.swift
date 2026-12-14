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

/// Hardware-gated video settings handed to `ConnectOffer.resolve` off the main actor.
struct StreamVideoPolicy: Equatable, Sendable {
    let codec: String
    let tenBitSdr: Bool
    let enable444: Bool
    let hw444EightBit: Bool
    let hw444TenBit: Bool

    /// Gates HEVC 4:4:4 on the device's hardware decoder probes. Short-circuits both probes when
    /// 4:4:4 is off, and keeps 8-bit 4:4:4 available on SDR displays when only 8-bit 4:4:4 decodes.
    static func resolve(
        askHevc444: Bool,
        displayHDR: Bool,
        hw444EightBit: @autoclosure () -> Bool,
        hw444TenBit: @autoclosure () -> Bool
    ) -> StreamVideoPolicy {
        guard askHevc444 else {
            return StreamVideoPolicy(
                codec: "auto",
                tenBitSdr: true,
                enable444: false,
                hw444EightBit: false,
                hw444TenBit: false
            )
        }
        let can8 = hw444EightBit()
        guard can8 else {
            return StreamVideoPolicy(
                codec: "auto",
                tenBitSdr: true,
                enable444: false,
                hw444EightBit: false,
                hw444TenBit: false
            )
        }
        let can10 = hw444TenBit()
        if displayHDR && !can10 {
            return StreamVideoPolicy(
                codec: "auto",
                tenBitSdr: true,
                enable444: false,
                hw444EightBit: true,
                hw444TenBit: false
            )
        }
        return StreamVideoPolicy(
            codec: "hevc",
            tenBitSdr: can10,
            enable444: true,
            hw444EightBit: true,
            hw444TenBit: can10
        )
    }
}

#if canImport(PunktfunkKit)
enum StreamVideoOffer {
    /// Builds the `ConnectOffer` and aligned `EffectiveSettings` using real `Stage444Probe` and
    /// `AV1` hardware checks. Call off the main actor.
    static func build(
        base: EffectiveSettings,
        mode: (width: UInt32, height: UInt32, hz: UInt32),
        displayHDR: Bool,
        askHevc444: Bool
    ) -> (settings: EffectiveSettings, offer: ConnectOffer) {
        let policy = StreamVideoPolicy.resolve(
            askHevc444: askHevc444,
            displayHDR: displayHDR,
            hw444EightBit: Stage444Probe.hwDecode444_8bit,
            hw444TenBit: Stage444Probe.hwDecode444_10bit
        )
        var settings = base
        settings.codec = policy.codec
        settings.hdrEnabled = true
        settings.tenBitSdr = policy.tenBitSdr
        settings.enable444 = policy.enable444
        let offer = ConnectOffer.resolve(
            settings,
            mode: mode,
            displayHDR: displayHDR,
            pyroWave: MetalWaveletDecoder.supported,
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
