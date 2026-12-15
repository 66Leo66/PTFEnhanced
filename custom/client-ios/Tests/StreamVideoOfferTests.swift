import Foundation
#if canImport(PunktfunkKit)
import PunktfunkKit
#endif

@main
struct StreamVideoOfferTests {
    static func main() {
        testRefreshPlan()
        testVideoPolicy()
        testSessionEndAttribution()
#if canImport(PunktfunkKit)
        testVideoOfferBuild()
#endif
    }

    private static func testRefreshPlan() {
        // 60 Hz panel never asks the host for 120 Hz, even when the preset wants 120.
        let panel60 = StreamRefreshPlan.resolve(maxFps: 120, panelMaxFps: 60)
        precondition(panel60 == StreamRefreshPlan(openHz: 60, desiredHz: 60, policyMaxFps: 60))
        precondition(!panel60.needsModeSwitch(lastRequestedHz: 60, supportsStreamPolicy: true))
        precondition(!panel60.needsModeSwitch(lastRequestedHz: 60, supportsStreamPolicy: false))

        // 120 Hz ProMotion iPad opens at 120 Hz and switches 60 <-> 120 via StreamPolicy without mode flashes.
        let pro60 = StreamRefreshPlan.resolve(maxFps: 60, panelMaxFps: 120)
        precondition(pro60 == StreamRefreshPlan(openHz: 120, desiredHz: 60, policyMaxFps: 60))
        precondition(!pro60.needsModeSwitch(lastRequestedHz: 120, supportsStreamPolicy: true))
        precondition(pro60.needsModeSwitch(lastRequestedHz: 120, supportsStreamPolicy: false))

        let pro120 = StreamRefreshPlan.resolve(maxFps: 120, panelMaxFps: 120)
        precondition(pro120 == StreamRefreshPlan(openHz: 120, desiredHz: 120, policyMaxFps: 120))
        precondition(!pro120.needsModeSwitch(lastRequestedHz: 120, supportsStreamPolicy: true))
        precondition(pro120.needsModeSwitch(lastRequestedHz: 60, supportsStreamPolicy: true))
        precondition(pro120.needsModeSwitch(lastRequestedHz: 60, supportsStreamPolicy: false))

        // A host that capped the mode at 60 Hz does not trigger a mode request up to the 120 Hz already asked.
        let cappedHost = StreamRefreshPlan.resolve(maxFps: 0, panelMaxFps: 120)
        precondition(!cappedHost.needsModeSwitch(lastRequestedHz: 120, supportsStreamPolicy: true))
        precondition(!cappedHost.needsModeSwitch(lastRequestedHz: 120, supportsStreamPolicy: false))

        // Uncapped preset (maxFps == 0) keeps StreamPolicy uncapped (0) while opening at panel ceiling.
        let auto = StreamRefreshPlan.resolve(maxFps: 0, panelMaxFps: 120)
        precondition(auto == StreamRefreshPlan(openHz: 120, desiredHz: 120, policyMaxFps: 0))

        // Low/unknown panel refresh still enforces a 60 Hz floor.
        let fallback = StreamRefreshPlan.resolve(maxFps: 30, panelMaxFps: 0)
        precondition(fallback == StreamRefreshPlan(openHz: 60, desiredHz: 30, policyMaxFps: 30))
        precondition(!fallback.needsModeSwitch(lastRequestedHz: 60, supportsStreamPolicy: true))
        precondition(fallback.needsModeSwitch(lastRequestedHz: 60, supportsStreamPolicy: false))
    }

    private static func resolve(
        ask: Bool = true,
        hdr: Bool = false,
        directLan: Bool = true,
        wiredEthernet: Bool = true,
        mtu: UInt16 = 0,
        kbps: UInt32 = 0,
        width: UInt32 = 2560,
        height: UInt32 = 1440,
        hz: UInt32 = 60,
        hw8: Bool,
        hw10: Bool,
        metal: Bool = true,
        probed: ((String) -> Void)? = nil
    ) -> StreamVideoPolicy {
        func probe(_ name: String, _ answer: Bool) -> Bool {
            probed?(name)
            return answer
        }
        return StreamVideoPolicy.resolve(
            askHevc444: ask,
            displayHDR: hdr,
            directLan: directLan,
            wiredEthernet: wiredEthernet,
            wireMtuCap: mtu,
            bitrateKbps: kbps,
            width: width,
            height: height,
            openHz: hz,
            hw444EightBit: probe("8", hw8),
            hw444TenBit: probe("10", hw10),
            pyroWave: probe("metal", metal)
        )
    }

    private static func testVideoPolicy() {
        // When 4:4:4 is off, no probe runs.
        var probed: [String] = []
        let off = resolve(
            ask: false, hdr: true, hw8: true, hw10: true, metal: true,
            probed: { probed.append($0) })
        precondition(probed.isEmpty)
        precondition(off == StreamVideoPolicy(
            codec: "auto", tenBitSdr: true, enable444: false,
            hw444EightBit: false, hw444TenBit: false, pyrowaveBpp: nil))

        // WAN, unknown, and EasyTier routes arrive as directLan false; no HW 8-bit skips 10.
        probed = []
        let wan = resolve(
            hdr: true, directLan: false, hw8: false, hw10: true,
            probed: { probed.append($0) })
        precondition(probed == ["8"])
        precondition(wan == StreamVideoPolicy(
            codec: "auto", tenBitSdr: true, enable444: false,
            hw444EightBit: false, hw444TenBit: false, pyrowaveBpp: nil))

        // Both HW depths on HDR prefer HEVC 4:4:4 without probing Metal.
        probed = []
        let hdrHw = resolve(
            hdr: true, hw8: true, hw10: true,
            probed: { probed.append($0) })
        precondition(probed == ["8", "10"])
        precondition(hdrHw == StreamVideoPolicy(
            codec: "hevc", tenBitSdr: true, enable444: true,
            hw444EightBit: true, hw444TenBit: true, pyrowaveBpp: nil))

        // 8-bit-only HW on SDR negotiates 8-bit so ConnectOffer allows 4:4:4.
        probed = []
        let sdrHw = resolve(
            hdr: false, hw8: true, hw10: false,
            probed: { probed.append($0) })
        precondition(probed == ["8", "10"])
        precondition(sdrHw == StreamVideoPolicy(
            codec: "hevc", tenBitSdr: false, enable444: true,
            hw444EightBit: true, hw444TenBit: false, pyrowaveBpp: nil))

        // A Wi-Fi direct LAN keeps 4:2:0 and skips the Metal probe.
        probed = []
        let wifiLan = resolve(
            hdr: false, directLan: true, wiredEthernet: false, hw8: false, hw10: true,
            probed: { probed.append($0) })
        precondition(probed == ["8"])
        precondition(wifiLan == StreamVideoPolicy(
            codec: "auto", tenBitSdr: true, enable444: false,
            hw444EightBit: false, hw444TenBit: false, pyrowaveBpp: nil))

        // 8-bit-only HW on HDR stays 10-bit HDR 4:2:0 on WAN.
        probed = []
        let hdrWan = resolve(
            hdr: true, directLan: false, hw8: true, hw10: false,
            probed: { probed.append($0) })
        precondition(probed == ["8", "10"])
        precondition(hdrWan == StreamVideoPolicy(
            codec: "auto", tenBitSdr: true, enable444: false,
            hw444EightBit: true, hw444TenBit: false, pyrowaveBpp: nil))

        // Automatic direct-LAN PyroWave 4:4:4 on 1 GbE picks the capped budget bpp.
        let budgets: [(String, UInt32, UInt32, UInt32, Double?)] = [
            ("1440p60", 2560, 1440, 60, 1.0),
            ("3052x2160@120", 3052, 2160, 120, 0.6),
            ("4K120 10-bit", 3840, 2160, 120, nil),
        ]
        for (name, width, height, hz, bpp) in budgets {
            probed = []
            let p = resolve(
                hdr: true, width: width, height: height, hz: hz,
                hw8: true, hw10: false,
                probed: { probed.append($0) })
            if let bpp {
                precondition(probed == ["8", "10", "metal"], name)
                precondition(p == StreamVideoPolicy(
                    codec: "pyrowave", tenBitSdr: true, enable444: true,
                    hw444EightBit: true, hw444TenBit: false, pyrowaveBpp: bpp), name)
            } else {
                precondition(probed == ["8", "10"], name)
                precondition(p == StreamVideoPolicy(
                    codec: "auto", tenBitSdr: true, enable444: false,
                    hw444EightBit: true, hw444TenBit: false, pyrowaveBpp: nil), name)
            }
        }

        // No HW 8-bit skips the 10-bit probe; SDR keeps 10-bit SDR through PyroWave.
        probed = []
        let sdrPyro = resolve(
            hdr: false, hw8: false, hw10: true,
            probed: { probed.append($0) })
        precondition(probed == ["8", "metal"])
        precondition(sdrPyro == StreamVideoPolicy(
            codec: "pyrowave", tenBitSdr: true, enable444: true,
            hw444EightBit: false, hw444TenBit: false, pyrowaveBpp: 1.0))

        // SDR prefers the 10-bit budget, then falls back to 8-bit SDR when it does not fit.
        precondition(StreamVideoPolicy.pyrowaveBudgetBpp(
            width: 3052, height: 2160, openHz: 120, isTenBit: false) == 0.70)
        precondition(StreamVideoPolicy.pyrowaveBudgetBpp(
            width: 3052, height: 2160, openHz: 120, isTenBit: true) == 0.60)
        precondition(StreamVideoPolicy.pyrowaveBudgetBpp(
            width: 3840, height: 2160, openHz: 120, isTenBit: false) == 0.55)
        precondition(StreamVideoPolicy.pyrowaveBudgetBpp(
            width: 3840, height: 2160, openHz: 120, isTenBit: true) == nil)
        probed = []
        let sdr3052 = resolve(
            hdr: false, width: 3052, height: 2160, hz: 120, hw8: false, hw10: true,
            probed: { probed.append($0) })
        precondition(probed == ["8", "metal"])
        precondition(sdr3052 == StreamVideoPolicy(
            codec: "pyrowave", tenBitSdr: true, enable444: true,
            hw444EightBit: false, hw444TenBit: false, pyrowaveBpp: 0.60))
        probed = []
        let sdr4k120 = resolve(
            hdr: false, width: 3840, height: 2160, hz: 120, hw8: false, hw10: true,
            probed: { probed.append($0) })
        precondition(probed == ["8", "metal"])
        precondition(sdr4k120 == StreamVideoPolicy(
            codec: "pyrowave", tenBitSdr: false, enable444: true,
            hw444EightBit: false, hw444TenBit: false, pyrowaveBpp: 0.55))
        probed = []
        let sdr4kHevc = resolve(
            hdr: false, width: 3840, height: 2160, hz: 120, hw8: false, hw10: true,
            metal: false, probed: { probed.append($0) })
        precondition(probed == ["8", "metal"])
        precondition(sdr4kHevc == StreamVideoPolicy(
            codec: "auto", tenBitSdr: true, enable444: false,
            hw444EightBit: false, hw444TenBit: false, pyrowaveBpp: nil))

        // Invalid dimensions skip PyroWave without probing Metal.
        let invalidModes: [(UInt32, UInt32, UInt32)] = [
            (0, 2160, 120),
            (3840, 0, 120),
            (3840, 2160, 0),
        ]
        for (width, height, hz) in invalidModes {
            probed = []
            let p = resolve(
                hdr: true, width: width, height: height, hz: hz,
                hw8: true, hw10: false,
                probed: { probed.append($0) })
            precondition(probed == ["8", "10"])
            precondition(p == StreamVideoPolicy(
                codec: "auto", tenBitSdr: true, enable444: false,
                hw444EightBit: true, hw444TenBit: false, pyrowaveBpp: nil))
        }

        // Fixed rate, MTU cap, and missing Metal keep safe 4:2:0 behavior.
        let gated: [(String, UInt16, UInt32, Bool, [String])] = [
            ("fixed rate", 0, 20_000, true, ["8", "10"]),
            ("MTU cap", 1200, 0, true, ["8", "10"]),
            ("no Metal", 0, 0, false, ["8", "10", "metal"]),
        ]
        for (name, mtu, kbps, metal, expectedProbes) in gated {
            probed = []
            let p = resolve(
                hdr: true, mtu: mtu, kbps: kbps, hw8: true, hw10: false,
                metal: metal, probed: { probed.append($0) })
            precondition(probed == expectedProbes, name)
            precondition(p == StreamVideoPolicy(
                codec: "auto", tenBitSdr: true, enable444: false,
                hw444EightBit: true, hw444TenBit: false, pyrowaveBpp: nil), name)
        }
    }

#if canImport(PunktfunkKit)
    private static func testVideoOfferBuild() {
        var base = EffectiveSettings()
        base.bitrateKbps = 0
        let mode4k: (width: UInt32, height: UInt32, hz: UInt32) = (3840, 2160, 120)
        let mode: (width: UInt32, height: UInt32, hz: UInt32) = (3052, 2160, 120)
        let pyro4k = StreamVideoOffer.build(
            base: base, mode: mode4k, displayHDR: false, askHevc444: true,
            directLan: true, wiredEthernet: true, wireMtuCap: 0,
            hw444EightBit: false, hw444TenBit: false, pyroWave: true, av1: true)
        precondition(pyro4k.settings.codec == "pyrowave")
        precondition(pyro4k.settings.enable444)
        precondition(pyro4k.settings.pyrowaveBpp == 0.55)
        precondition(!pyro4k.settings.tenBitSdr)
        precondition(pyro4k.settings.hdrEnabled)
        precondition(pyro4k.offer.preferredCodec == PunktfunkConnection.codecPyroWave)
        precondition(pyro4k.offer.videoCodecs & PunktfunkConnection.codecPyroWave != 0)
        precondition(pyro4k.offer.videoCodecs & PunktfunkConnection.codecAV1 != 0)
        precondition(pyro4k.offer.videoCaps & PunktfunkConnection.videoCap444 != 0)
        precondition(pyro4k.offer.videoCaps & PunktfunkConnection.videoCap10Bit == 0)
        precondition(!pyro4k.offer.tenBit)
        precondition(!pyro4k.offer.hdr)
        precondition(pyro4k.offer.width == 3840 && pyro4k.offer.height == 2160 && pyro4k.offer.hz == 120)

        let pyro10 = StreamVideoOffer.build(
            base: base, mode: mode, displayHDR: false, askHevc444: true,
            directLan: true, wiredEthernet: true, wireMtuCap: 0,
            hw444EightBit: false, hw444TenBit: false, pyroWave: true, av1: true)
        precondition(pyro10.settings.codec == "pyrowave")
        precondition(pyro10.settings.pyrowaveBpp == 0.60)
        precondition(pyro10.settings.tenBitSdr)
        precondition(pyro10.offer.tenBit)
        precondition(pyro10.offer.videoCaps & PunktfunkConnection.videoCap10Bit != 0)
        precondition(!pyro10.offer.hdr)

        let wifi = StreamVideoOffer.build(
            base: base, mode: mode, displayHDR: false, askHevc444: true,
            directLan: true, wiredEthernet: false, wireMtuCap: 0,
            hw444EightBit: false, hw444TenBit: false, pyroWave: true, av1: true)
        precondition(wifi.settings.codec == "auto")
        precondition(!wifi.settings.enable444)
        precondition(wifi.offer.videoCodecs & PunktfunkConnection.codecPyroWave == 0)
        precondition(wifi.offer.videoCaps & PunktfunkConnection.videoCap444 == 0)

        let hdrHevc = StreamVideoOffer.build(
            base: base, mode: mode, displayHDR: true, askHevc444: true,
            directLan: false, wiredEthernet: false, wireMtuCap: 0,
            hw444EightBit: true, hw444TenBit: true, pyroWave: false, av1: false)
        precondition(hdrHevc.settings.codec == "hevc")
        precondition(hdrHevc.settings.enable444)
        precondition(hdrHevc.offer.want444)
        precondition(hdrHevc.offer.hdr)
        precondition(hdrHevc.offer.tenBit)
        precondition(hdrHevc.offer.videoCodecs & PunktfunkConnection.codecAV1 == 0)
        precondition(hdrHevc.offer.videoCaps & PunktfunkConnection.videoCap444 != 0)
        precondition(hdrHevc.offer.videoCaps & PunktfunkConnection.videoCapHDR != 0)

        let closed = StreamSessionEnd.message(
            endReasonRaw: 3, hostRejectionMessage: nil, firstFrameSeen: true,
            codecWire: 0x02, isChroma444: false)
        precondition(closed == String(localized: L10n.endedClosed))
    }
#endif

    private static func testSessionEndAttribution() {
        // Local 3 s hardware decode backstop fires while the connection is still open (endReasonRaw == 0).
        let hevc444Fail = StreamSessionEnd.message(
            endReasonRaw: 0,
            hostRejectionMessage: nil,
            firstFrameSeen: false,
            codecWire: 0x02,
            isChroma444: true
        )
        precondition(hevc444Fail.contains("4:4:4"))
        precondition(hevc444Fail.contains("Couldn't decode"))

        let av1Fail = StreamSessionEnd.message(
            endReasonRaw: 0,
            hostRejectionMessage: nil,
            firstFrameSeen: false,
            codecWire: 0x04,
            isChroma444: false
        )
        precondition(av1Fail.contains("AV1"))
        precondition(!av1Fail.contains("4:4:4"))

        // An untyped close after the first frame is not a local decoder failure.
        let unknownAfterFrame = StreamSessionEnd.message(
            endReasonRaw: 0,
            hostRejectionMessage: nil,
            firstFrameSeen: true,
            codecWire: 0x02,
            isChroma444: true
        )
        precondition(unknownAfterFrame == "The stream stopped unexpectedly")
        precondition(!unknownAfterFrame.contains("decode"))

        // Explicit host rejection reason overrides generic end reasons.
        let hostSaid = StreamSessionEnd.message(
            endReasonRaw: 4,
            hostRejectionMessage: "Display unplugged",
            firstFrameSeen: true,
            codecWire: 0x02,
            isChroma444: false
        )
        precondition(hostSaid == "Display unplugged")

        // Network drop and normal remote close stay distinct.
        let lost = StreamSessionEnd.message(
            endReasonRaw: 5,
            hostRejectionMessage: nil,
            firstFrameSeen: true,
            codecWire: 0x02,
            isChroma444: false
        )
        precondition(lost.contains("lost"))

        let remoteClosed = StreamSessionEnd.message(
            endReasonRaw: 3,
            hostRejectionMessage: nil,
            firstFrameSeen: true,
            codecWire: 0x02,
            isChroma444: false
        )
        precondition(remoteClosed == "The host closed the connection.")

        let localClosed = StreamSessionEnd.message(
            endReasonRaw: 1,
            hostRejectionMessage: nil,
            firstFrameSeen: true,
            codecWire: 0x02,
            isChroma444: false
        )
        precondition(localClosed.isEmpty)
    }
}
