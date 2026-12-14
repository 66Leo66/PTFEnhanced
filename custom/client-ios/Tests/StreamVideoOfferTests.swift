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

    private static func testVideoPolicy() {
        // When 4:4:4 is off, neither 4:4:4 probe runs.
        var eightBitProbed = false
        var tenBitProbed = false
        let off = StreamVideoPolicy.resolve(
            askHevc444: false,
            displayHDR: true,
            hw444EightBit: { eightBitProbed = true; return true }(),
            hw444TenBit: { tenBitProbed = true; return true }()
        )
        precondition(!eightBitProbed && !tenBitProbed)
        precondition(off == StreamVideoPolicy(
            codec: "auto",
            tenBitSdr: true,
            enable444: false,
            hw444EightBit: false,
            hw444TenBit: false
        ))

        // A-series iPhone/iPad (no HW 4:4:4): skips 10-bit probe and cleanly falls back to auto 4:2:0.
        eightBitProbed = false
        tenBitProbed = false
        let aSeries = StreamVideoPolicy.resolve(
            askHevc444: true,
            displayHDR: true,
            hw444EightBit: { eightBitProbed = true; return false }(),
            hw444TenBit: { tenBitProbed = true; return false }()
        )
        precondition(eightBitProbed && !tenBitProbed)
        precondition(aSeries == StreamVideoPolicy(
            codec: "auto",
            tenBitSdr: true,
            enable444: false,
            hw444EightBit: false,
            hw444TenBit: false
        ))

        // M-series iPad Pro (8-bit + 10-bit HW 4:4:4, HDR panel): prefers HEVC 4:4:4 with 10-bit enabled.
        let mSeriesHdr = StreamVideoPolicy.resolve(
            askHevc444: true,
            displayHDR: true,
            hw444EightBit: true,
            hw444TenBit: true
        )
        precondition(mSeriesHdr == StreamVideoPolicy(
            codec: "hevc",
            tenBitSdr: true,
            enable444: true,
            hw444EightBit: true,
            hw444TenBit: true
        ))

        // 8-bit-only HW 4:4:4 on an SDR display drops tenBitSdr so ConnectOffer still allows 8-bit 4:4:4.
        let eightOnlySdr = StreamVideoPolicy.resolve(
            askHevc444: true,
            displayHDR: false,
            hw444EightBit: true,
            hw444TenBit: false
        )
        precondition(eightOnlySdr == StreamVideoPolicy(
            codec: "hevc",
            tenBitSdr: false,
            enable444: true,
            hw444EightBit: true,
            hw444TenBit: false
        ))

        // 8-bit-only HW 4:4:4 on an HDR display keeps 10-bit HDR 4:2:0 instead of mis-advertising 4:4:4.
        let eightOnlyHdr = StreamVideoPolicy.resolve(
            askHevc444: true,
            displayHDR: true,
            hw444EightBit: true,
            hw444TenBit: false
        )
        precondition(eightOnlyHdr == StreamVideoPolicy(
            codec: "auto",
            tenBitSdr: true,
            enable444: false,
            hw444EightBit: true,
            hw444TenBit: false
        ))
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
