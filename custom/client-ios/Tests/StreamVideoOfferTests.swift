import Foundation

@main
struct StreamVideoOfferTests {
    static func main() {
        testRefreshPlan()
        testVideoPolicy()
        testSessionEndAttribution()
    }

    private static func testRefreshPlan() {
        // 60 Hz panel never asks the host for 120 Hz, even when the preset wants 120.
        let panel60 = StreamRefreshPlan.resolve(maxFps: 120, panelMaxFps: 60)
        precondition(panel60 == StreamRefreshPlan(openHz: 60, desiredHz: 60, policyMaxFps: 60))
        precondition(!panel60.needsModeSwitch(currentDisplayHz: 60, supportsStreamPolicy: true))
        precondition(!panel60.needsModeSwitch(currentDisplayHz: 60, supportsStreamPolicy: false))

        // 120 Hz ProMotion iPad opens at 120 Hz and switches 60 <-> 120 via StreamPolicy without mode flashes.
        let pro60 = StreamRefreshPlan.resolve(maxFps: 60, panelMaxFps: 120)
        precondition(pro60 == StreamRefreshPlan(openHz: 120, desiredHz: 60, policyMaxFps: 60))
        precondition(!pro60.needsModeSwitch(currentDisplayHz: 120, supportsStreamPolicy: true))
        precondition(pro60.needsModeSwitch(currentDisplayHz: 120, supportsStreamPolicy: false))

        let pro120 = StreamRefreshPlan.resolve(maxFps: 120, panelMaxFps: 120)
        precondition(pro120 == StreamRefreshPlan(openHz: 120, desiredHz: 120, policyMaxFps: 120))
        precondition(!pro120.needsModeSwitch(currentDisplayHz: 120, supportsStreamPolicy: true))
        precondition(pro120.needsModeSwitch(currentDisplayHz: 60, supportsStreamPolicy: true))
        precondition(pro120.needsModeSwitch(currentDisplayHz: 60, supportsStreamPolicy: false))

        // Uncapped preset (maxFps == 0) keeps StreamPolicy uncapped (0) while opening at panel ceiling.
        let auto = StreamRefreshPlan.resolve(maxFps: 0, panelMaxFps: 120)
        precondition(auto == StreamRefreshPlan(openHz: 120, desiredHz: 120, policyMaxFps: 0))

        // Low/unknown panel refresh still enforces a 60 Hz floor.
        let fallback = StreamRefreshPlan.resolve(maxFps: 30, panelMaxFps: 0)
        precondition(fallback == StreamRefreshPlan(openHz: 60, desiredHz: 30, policyMaxFps: 30))
    }

    private static func resolve(
        ask: Bool = true,
        hdr: Bool = false,
        directLan: Bool = true,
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

    private static func testSessionEndAttribution() {
        // Local 3 s hardware decode backstop fires while the connection is still open (endReasonRaw == 0).
        let hevc444Fail = StreamSessionEnd.message(
            endReasonRaw: 0,
            hostRejectionMessage: nil,
            firstFrameSeen: false,
            codecWire: 0x02,
            isChroma444: true
        )
        precondition(hevc444Fail.contains("HEVC 4:4:4"))
        precondition(hevc444Fail.contains("couldn't decode"))

        let av1Fail = StreamSessionEnd.message(
            endReasonRaw: 0,
            hostRejectionMessage: nil,
            firstFrameSeen: false,
            codecWire: 0x04,
            isChroma444: false
        )
        precondition(av1Fail.contains("AV1"))
        precondition(!av1Fail.contains("4:4:4"))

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
        precondition(remoteClosed == "Session ended by remote host")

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
