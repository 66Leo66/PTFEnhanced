import AVFoundation
import Foundation
import PunktfunkKit
import UIKit
import UniformTypeIdentifiers
import VideoToolbox

/// Coordinates active streaming sessions (`PunktfunkKit`) in response to JSON actions emitted by
/// the shared Rust `egui` UI (`pf_custom_ios_*`).
@MainActor
final class StreamSessionCoordinator: NSObject, UIDocumentPickerDelegate {
    private weak var hostVC: RootContainerViewController?
    private weak var eguiView: EguiMetalView?

    private var connection: PunktfunkConnection?
    private var streamVC: StreamViewController?
    private var sessionAudio: SessionAudio?
    private var gamepadCapture: GamepadCapture?
    private var gamepadFeedback: GamepadFeedback?
    private var clipboardSync: ClipboardSync?

    private var statsTimer: Timer?
    private var connectGeneration: UInt64 = 0
    private var currentHostName = ""
    private var currentRouteLabel = ""
    private var currentDrsScalePct: UInt8 = 100
    private var currentStreamWidth: UInt32 = 0
    private var currentStreamHeight: UInt32 = 0
    private var currentStreamHz: UInt32 = 60
    private var currentStatsTier = "off"
    private var currentViewOnly = false
    private var currentMicEnabled = false
    private var currentClipboardEnabled = true
    private var firstFrameSeen = false

    init(hostVC: RootContainerViewController, eguiView: EguiMetalView) {
        self.hostVC = hostVC
        self.eguiView = eguiView
        super.init()
        GamepadManager.shared.startDiscovery()
    }

    /// Active `StreamViewController` while streaming so `RootContainerViewController` can forward
    /// `childViewControllerForPointerLock` to it.
    var activeStreamController: StreamViewController? { streamVC }

    func handleActionsJson(_ json: String) {
        guard let data = json.data(using: .utf8),
              let arr = try? JSONSerialization.jsonObject(with: data) as? [[String: Any]]
        else { return }
        for obj in arr {
            guard let type = obj["type"] as? String else { continue }
            switch type {
            case "launch_stream":
                launchStream(obj)
            case "pick_toml_file":
                presentTomlPicker()
            case "toggle_soft_keyboard":
                streamVC?.toggleSoftKeyboard()
            case "sidebar_toggled":
                let open = obj["open"] as? Bool ?? false
                NotificationCenter.default.post(
                    name: .punktfunkRingOpen,
                    object: NSNumber(value: open)
                )
            case "send_special_key":
                sendSpecialCombo(obj["combo"] as? String ?? "")
            case "update_stream_policy":
                let maxFps = UInt32(obj["max_fps"] as? Int ?? 0)
                let scalePct = UInt8(obj["scale_pct"] as? Int ?? 0)
                let bwMode = UInt8(obj["bandwidth_mode"] as? Int ?? 0)
                let targetKbps = UInt32(obj["target_kbps"] as? Int ?? 0)
                currentDrsScalePct = scalePct == 0 ? 100 : scalePct
                let panelMaxFps = UInt32(hostVC?.view.window?.screen.maximumFramesPerSecond ?? 60)
                let desiredHz = maxFps > 0 ? min(maxFps, max(panelMaxFps, 60)) : max(panelMaxFps, 60)
                if desiredHz > currentStreamHz && currentStreamWidth > 0 && currentStreamHeight > 0 {
                    currentStreamHz = desiredHz
                    connection?.requestMode(
                        width: currentStreamWidth,
                        height: currentStreamHeight,
                        refreshHz: desiredHz
                    )
                }
                _ = connection?.setStreamPolicy(
                    maxFps: maxFps,
                    scalePct: scalePct,
                    bandwidthMode: bwMode,
                    targetKbps: targetKbps
                )
            case "set_mouse_mode":
                let gameCapture = obj["game_capture"] as? Bool ?? false
                streamVC?.pointerCaptureOverride = gameCapture
            case "set_touch_mode":
                if let wire = obj["touch_mode"] as? String,
                   let mode = Self.touchInputMode(wire)
                {
                    TouchInputMode.sessionOverride = mode
                }
            case "set_view_only":
                let enabled = obj["enabled"] as? Bool ?? false
                applyViewOnly(enabled)
            case "set_clipboard":
                let enabled = obj["enabled"] as? Bool ?? false
                applyClipboard(enabled)
            case "set_mic":
                let enabled = obj["enabled"] as? Bool ?? false
                applyMic(enabled)
            case "set_stats_hud":
                currentStatsTier = obj["tier"] as? String ?? "off"
            case "disconnect":
                teardownStream(deliberate: true, errorMsg: "")
            default:
                break
            }
        }
    }

    // MARK: - Stream Lifecycle

    /// Maps the shared core's wire value onto the kit's touch model.
    private static func touchInputMode(_ wire: String) -> TouchInputMode? {
        switch wire {
        case "touchscreen": .touch
        case "direct_pointer": .pointer
        case "trackpad": .trackpad
        default: nil
        }
    }

    private func launchStream(_ obj: [String: Any]) {
        teardownStream(deliberate: true, errorMsg: "", notifyRust: false)

        connectGeneration &+= 1
        let gen = connectGeneration

        let hostName = obj["host_name"] as? String ?? ""
        let routeLabel = obj["route_label"] as? String ?? ""
        let dialHost = obj["dial_host"] as? String ?? ""
        let dialPort = UInt16(obj["dial_port"] as? Int ?? 9777)
        let fpHex = obj["fp_hex"] as? String ?? ""
        let certPem = obj["cert_pem"] as? String ?? ""
        let keyPem = obj["key_pem"] as? String ?? ""
        let deviceName = obj["device_name"] as? String ?? UIDevice.current.name
        let bitrateKbps = UInt32(obj["bitrate_kbps"] as? Int ?? 0)
        let maxFps = UInt32(obj["max_fps"] as? Int ?? 60)
        let scalePct = UInt8(obj["scale_pct"] as? Int ?? 0)
        let bwMode = UInt8(obj["bandwidth_mode"] as? Int ?? 0)
        let targetKbps = UInt32(obj["target_kbps"] as? Int ?? 0)
        let hevc444 = obj["hevc_444"] as? Bool ?? false
        let gameCapture = obj["game_capture"] as? Bool ?? false
        let touchMode = obj["touch_mode"] as? String ?? "trackpad"
        let viewOnly = obj["view_only"] as? Bool ?? false
        let hostScreen = obj["host_screen"] as? String ?? ""
        let reqWidth = UInt32(obj["req_width"] as? Int ?? 0)
        let reqHeight = UInt32(obj["req_height"] as? Int ?? 0)
        let clipboardSyncEnabled = obj["clipboard_sync"] as? Bool ?? true
        let micEnabled = obj["mic_enabled"] as? Bool ?? false
        let statsHud = obj["stats_hud"] as? String ?? "off"
        let wireMtuCap = UInt16(obj["wire_mtu_cap"] as? Int ?? 0)

        currentHostName = hostName
        currentRouteLabel = routeLabel
        currentDrsScalePct = scalePct == 0 ? 100 : scalePct
        currentStatsTier = statsHud
        currentViewOnly = viewOnly
        currentMicEnabled = micEnabled
        currentClipboardEnabled = clipboardSyncEnabled
        firstFrameSeen = false

        let screenBounds = hostVC?.view.window?.screen.nativeBounds ?? UIScreen.main.nativeBounds
        let nativeW = max(UInt32(screenBounds.width), UInt32(screenBounds.height)) & ~1
        let nativeH = min(UInt32(screenBounds.width), UInt32(screenBounds.height)) & ~1
        let width = reqWidth > 0 ? (reqWidth & ~1) : max(nativeW, 1280)
        let height = reqHeight > 0 ? (reqHeight & ~1) : max(nativeH, 720)
        let panelMaxFps = UInt32(hostVC?.view.window?.screen.maximumFramesPerSecond ?? 60)
        let refreshHz = maxFps > 0 ? maxFps : max(panelMaxFps, 60)
        currentStreamWidth = width
        currentStreamHeight = height
        currentStreamHz = refreshHz

        var effective = EffectiveSettings()
        effective.width = Int(width)
        effective.height = Int(height)
        effective.refreshHz = Int(refreshHz)
        effective.bitrateKbps = Int(bitrateKbps)
        effective.hostScreen = hostScreen
        effective.enable444 = hevc444
        effective.pointerCapture = gameCapture
        effective.touchMode = (Self.touchInputMode(touchMode) ?? .trackpad).rawValue
        effective.micEnabled = micEnabled
        effective.echoCancel = true
        effective.gamepadForwarding = !viewOnly

        var videoCodecs: UInt8 = PunktfunkConnection.codecH264 | PunktfunkConnection.codecHEVC
        if VTIsHardwareDecodeSupported(kCMVideoCodecType_AV1) {
            videoCodecs |= PunktfunkConnection.codecAV1
        }
        let videoCaps = PunktfunkConnection.videoCaps(
            tenBit: true,
            hdr: false,
            chroma444: hevc444
        )
        let preferredCodec: UInt8 = hevc444 ? PunktfunkConnection.codecHEVC : 0
        let pinData = Self.hexToData(fpHex)
        let identity: ClientIdentity? =
            (!certPem.isEmpty && !keyPem.isEmpty) ? ClientIdentity(certPEM: certPem, keyPEM: keyPem) : nil

        hostName.withCString { hostC in
            routeLabel.withCString { routeC in
                pf_custom_ios_set_in_stream(true, hostC, routeC)
            }
        }
        pf_custom_ios_set_stream_stage(1)
        eguiView?.requestRedraw()

        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let result = Result {
                try PunktfunkConnection(
                    host: dialHost,
                    port: dialPort,
                    width: width,
                    height: height,
                    refreshHz: refreshHz,
                    pinSHA256: pinData,
                    identity: identity,
                    bitrateKbps: bitrateKbps,
                    videoCaps: videoCaps,
                    videoCodecs: videoCodecs,
                    preferredCodec: preferredCodec,
                    deviceName: deviceName,
                    timeoutMs: 10_000,
                    settings: effective,
                    maxWireMtu: wireMtuCap
                )
            }
            DispatchQueue.main.async {
                guard let self, self.connectGeneration == gen else {
                    if case .success(let stale) = result {
                        stale.disconnectQuit()
                        stale.close()
                    }
                    return
                }
                switch result {
                case .success(let conn):
                    self.startActiveSession(
                        conn: conn,
                        maxFps: maxFps,
                        scalePct: scalePct,
                        bwMode: bwMode,
                        targetKbps: targetKbps,
                        gameCapture: gameCapture,
                        viewOnly: viewOnly,
                        clipboardEnabled: clipboardSyncEnabled,
                        micEnabled: micEnabled
                    )
                case .failure(let err):
                    self.teardownStream(deliberate: false, errorMsg: err.localizedDescription)
                }
            }
        }
    }

    private func startActiveSession(
        conn: PunktfunkConnection,
        maxFps: UInt32,
        scalePct: UInt8,
        bwMode: UInt8,
        targetKbps: UInt32,
        gameCapture: Bool,
        viewOnly: Bool,
        clipboardEnabled: Bool,
        micEnabled: Bool
    ) {
        connection = conn
        let supportsPolicy = conn.supportsStreamPolicy
        pf_custom_ios_set_host_supports_stream_policy(supportsPolicy)
        if supportsPolicy {
            _ = conn.setStreamPolicy(
                maxFps: maxFps,
                scalePct: scalePct,
                bandwidthMode: bwMode,
                targetKbps: targetKbps
            )
        }

        pf_custom_ios_set_stream_stage(3)
        eguiView?.requestRedraw()

        let svc = StreamViewController()
        svc.captureEnabled = !viewOnly
        svc.pointerCaptureOverride = gameCapture
        streamVC = svc
        hostVC?.mountStreamController(svc)

        let gen = connectGeneration
        svc.attach(
            connection: conn,
            onFrame: { [weak self] _ in
                DispatchQueue.main.async {
                    guard let self, self.connectGeneration == gen, !self.firstFrameSeen else { return }
                    self.firstFrameSeen = true
                    pf_custom_ios_set_stream_stage(0)
                    self.eguiView?.requestRedraw()
                }
            },
            onSessionEnd: { [weak self] in
                DispatchQueue.main.async {
                    guard let self, self.connectGeneration == gen else { return }
                    self.teardownStream(deliberate: false, errorMsg: "Session ended by remote host")
                }
            }
        )

        pf_custom_ios_set_stream_stage(4)
        eguiView?.requestRedraw()

        // Audio playback + optional microphone uplink.
        let audio = SessionAudio(connection: conn)
        audio.start(
            speakerUID: "",
            micUID: "",
            micChannel: 0,
            micEnabled: micEnabled,
            echoCancel: true
        )
        audio.setMicMuted(!micEnabled)
        sessionAudio = audio

        // Physical gamepads (MFi, Xbox, DualSense, DualShock 4, rumble/gyro/touchpad).
        let gpCapture = GamepadCapture(
            connection: conn,
            manager: GamepadManager.shared,
            forwarding: !viewOnly
        )
        let gpFeedback = GamepadFeedback(connection: conn, manager: GamepadManager.shared)
        if !viewOnly {
            gpCapture.start()
            gpCapture.claim()
            gpFeedback.start()
        }
        gamepadCapture = gpCapture
        gamepadFeedback = gpFeedback

        // Bidirectional clipboard sync.
        let clip = ClipboardSync(connection: conn)
        if clipboardEnabled {
            conn.clipControl(enabled: true)
            clip.start()
        } else {
            conn.clipControl(enabled: false)
        }
        clipboardSync = clip

        UIApplication.shared.isIdleTimerDisabled = true
        startStatsTimer()
    }

    func teardownStream(deliberate: Bool, errorMsg: String, notifyRust: Bool = true) {
        connectGeneration &+= 1
        statsTimer?.invalidate()
        statsTimer = nil
        // The ring's override outlives a failed launch that never mounted `streamVC`.
        TouchInputMode.sessionOverride = nil

        NotificationCenter.default.post(name: .punktfunkRingOpen, object: NSNumber(value: false))

        clipboardSync?.stop()
        clipboardSync = nil

        gamepadFeedback?.stop()
        gamepadFeedback = nil
        gamepadCapture?.stop()
        gamepadCapture = nil

        sessionAudio?.stop()
        sessionAudio = nil

        if let svc = streamVC {
            svc.detach()
            hostVC?.unmountStreamController(svc)
            streamVC = nil
        }

        if let conn = connection {
            connection = nil
            DispatchQueue.global(qos: .utility).async {
                if deliberate {
                    conn.disconnectQuit()
                }
                conn.close()
            }
        }

        UIApplication.shared.isIdleTimerDisabled = false

        if notifyRust {
            if deliberate {
                "".withCString { empty in
                    pf_custom_ios_set_in_stream(false, empty, empty)
                }
            } else {
                errorMsg.withCString { pf_custom_ios_on_stream_ended($0) }
            }
            eguiView?.requestRedraw()
        }
    }

    // MARK: - Live Mid-Stream Controls

    private func applyViewOnly(_ enabled: Bool) {
        currentViewOnly = enabled
        streamVC?.captureEnabled = !enabled
        if enabled {
            gamepadFeedback?.stop()
            gamepadCapture?.stop()
        } else {
            gamepadCapture?.start()
            gamepadCapture?.claim()
            gamepadFeedback?.start()
        }
    }

    private func applyClipboard(_ enabled: Bool) {
        currentClipboardEnabled = enabled
        connection?.clipControl(enabled: enabled)
        if enabled {
            clipboardSync?.start()
        } else {
            clipboardSync?.stop()
        }
    }

    private func applyMic(_ enabled: Bool) {
        currentMicEnabled = enabled
        if enabled {
            AVAudioApplication.requestRecordPermission { [weak self] granted in
                DispatchQueue.main.async {
                    guard let self else { return }
                    self.sessionAudio?.setMicMuted(!granted)
                }
            }
        } else {
            sessionAudio?.setMicMuted(true)
        }
    }

    private func sendSpecialCombo(_ combo: String) {
        guard let conn = connection, !currentViewOnly else { return }
        switch combo {
        case "esc":
            sendChord(conn, vks: [0x1B]) // VK_ESCAPE
        case "win":
            sendChord(conn, vks: [0x5B]) // VK_LWIN
        case "alt_tab":
            sendChord(conn, vks: [0x12, 0x09]) // VK_MENU + VK_TAB
        case "ctrl_alt_del":
            sendChord(conn, vks: [0x11, 0x12, 0x2E]) // VK_CONTROL + VK_MENU + VK_DELETE
        default:
            break
        }
    }

    private func sendChord(_ conn: PunktfunkConnection, vks: [UInt32]) {
        for vk in vks {
            conn.sendKey(vk: vk, down: true)
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(40)) {
            for vk in vks.reversed() {
                conn.sendKey(vk: vk, down: false)
            }
        }
    }

    // MARK: - 1 Hz Telemetry Relay

    private func startStatsTimer() {
        statsTimer?.invalidate()
        statsTimer = Timer.scheduledTimer(withTimeInterval: 1.0, repeats: true) { [weak self] _ in
            Task { @MainActor [weak self] in
                self?.pollTelemetry()
            }
        }
    }

    private func pollTelemetry() {
        guard let conn = connection else { return }
        conn.hudDrain()
        guard let s = conn.hudSample(), s.windowMs > 0 else { return }

        let fps = UInt32(max(0, (s.presentedFps > 0 ? s.presentedFps : s.receivedFps).rounded()))
        let rttMs = UInt32(max(0, s.rttMs.rounded()))
        let codecName: String = switch conn.videoCodec {
        case .h264: "H.264"
        case .hevc: "HEVC"
        case .av1: "AV1"
        case .pyrowave: "PyroWave"
        }

        currentHostName.withCString { hostC in
            currentRouteLabel.withCString { routeC in
                codecName.withCString { codecC in
                    pf_custom_ios_update_telemetry(
                        hostC,
                        routeC,
                        rttMs,
                        s.mbps,
                        fps,
                        currentDrsScalePct,
                        s.lossPct,
                        UInt8(min(s.fecPct, 100)),
                        s.decodeMs,
                        codecC
                    )
                }
            }
        }
        if currentStatsTier != "off" || !firstFrameSeen {
            eguiView?.requestRedraw()
        }
    }

    // MARK: - EasyTier TOML Document Picker

    private func presentTomlPicker() {
        guard let hostVC else { return }
        let types: [UTType] = [.plainText, .item]
        let picker = UIDocumentPickerViewController(forOpeningContentTypes: types, asCopy: true)
        picker.delegate = self
        picker.allowsMultipleSelection = false
        hostVC.present(picker, animated: true)
    }

    func documentPicker(_ controller: UIDocumentPickerViewController, didPickDocumentsAt urls: [URL]) {
        guard let url = urls.first else { return }
        let accessed = url.startAccessingSecurityScopedResource()
        defer {
            if accessed { url.stopAccessingSecurityScopedResource() }
        }
        guard let text = try? String(contentsOf: url, encoding: .utf8) else { return }
        let stem = url.deletingPathExtension().lastPathComponent
        stem.withCString { stemC in
            text.withCString { bodyC in
                pf_custom_ios_import_toml(stemC, bodyC)
            }
        }
        eguiView?.requestRedraw()
    }

    // MARK: - Helpers

    private static func hexToData(_ hex: String) -> Data? {
        let trimmed = hex.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.count == 64 else { return nil }
        var out = Data(capacity: 32)
        var idx = trimmed.startIndex
        while idx < trimmed.endIndex {
            let next = trimmed.index(idx, offsetBy: 2)
            guard let byte = UInt8(trimmed[idx..<next], radix: 16) else { return nil }
            out.append(byte)
            idx = next
        }
        return out
    }
}
