import AVFoundation
import Foundation
import Network
import PunktfunkKit
import UIKit
import UniformTypeIdentifiers

/// Coordinates active streaming sessions (`PunktfunkKit`) in response to JSON actions emitted by
/// the shared Rust `egui` UI (`pf_custom_ios_*`).
@MainActor
final class StreamSessionCoordinator: NSObject, UIDocumentPickerDelegate {
    private weak var hostVC: RootContainerViewController?
    private weak var eguiView: EguiMetalView?

    private var connection: PunktfunkConnection?
    private var streamVC: StreamViewController?
    private var sessionAudio: StreamAudio?
    private var sessionInputs: SessionInputs?
    private let ethernetStatus = WiredEthernetStatus()

    private var exportPicker: UIDocumentPickerViewController?
    private var statsTimer: Timer?
    private var connectGeneration: UInt64 = 0
    private var currentStreamWidth: UInt32 = 0
    private var currentStreamHeight: UInt32 = 0
    private var currentStreamHz: UInt32 = 60
    private var lastRequestedHz: UInt32 = 60
    private var currentStatsTier = "off"
    private var currentViewOnly = false
    private var currentMicEnabled = false
    private var currentClipboardEnabled = true
    private var firstFrameSeen = false
    private var lastLaunchPayload: [String: Any]?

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
            case "export_recap":
                presentExport(obj["source"] as? String)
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
            case "hide_soft_keyboard":
                if let connection {
                    NotificationCenter.default.post(
                        name: .punktfunkToggleSoftKeyboard, object: connection, userInfo: ["show": false]
                    )
                }
            case "send_chord":
                sendChord(obj["vks"] as? [UInt32] ?? [])
            case "update_stream_policy":
                let maxFps = UInt32(obj["max_fps"] as? Int ?? 0)
                let scalePct = UInt8(obj["scale_pct"] as? Int ?? 0)
                let bwMode = UInt8(obj["bandwidth_mode"] as? Int ?? 0)
                let targetKbps = UInt32(obj["target_kbps"] as? Int ?? 0)
                let screen = hostVC?.view.window?.screen ?? NativeDisplay.screen
                let panelMaxFps = UInt32(
                    clamping: ExternalDisplay.nativeMode?.hz ?? screen.maximumFramesPerSecond
                )
                let refresh = StreamRefreshPlan.resolve(maxFps: maxFps, panelMaxFps: panelMaxFps)
                let supportsPolicy = connection?.supportsStreamPolicy ?? false
                if refresh.needsModeSwitch(
                    lastRequestedHz: lastRequestedHz,
                    supportsStreamPolicy: supportsPolicy
                ), currentStreamWidth > 0, currentStreamHeight > 0 {
                    lastRequestedHz = refresh.desiredHz
                    connection?.requestMode(
                        width: currentStreamWidth,
                        height: currentStreamHeight,
                        refreshHz: refresh.desiredHz
                    )
                }
                if supportsPolicy {
                    _ = connection?.setStreamPolicy(
                        maxFps: refresh.policyMaxFps,
                        scalePct: scalePct,
                        bandwidthMode: bwMode,
                        targetKbps: targetKbps
                    )
                }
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

        lastLaunchPayload = obj
        connectGeneration &+= 1
        let gen = connectGeneration

        let hostName = obj["host_name"] as? String ?? ""
        let routeLabel = obj["route_label"] as? String ?? ""
        hostName.withCString { hostC in
            routeLabel.withCString { routeC in
                pf_custom_ios_set_in_stream(true, hostC, routeC)
            }
        }
        pf_custom_ios_set_stream_stage(1)
        eguiView?.requestRedraw()

        dialStream(obj, generation: gen, redialAttempt: nil, fallbackError: nil)
    }

    private func dialStream(
        _ obj: [String: Any],
        generation gen: UInt64,
        redialAttempt: UInt32?,
        fallbackError: String?
    ) {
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
        let hostScreen = obj["host_screen"] as? String ?? ""
        let reqWidth = UInt32(obj["req_width"] as? Int ?? 0)
        let reqHeight = UInt32(obj["req_height"] as? Int ?? 0)
        let wireMtuCap = UInt16(obj["wire_mtu_cap"] as? Int ?? 0)
        let directLan = obj["direct_lan"] as? Bool ?? false
        let wiredEthernet = ethernetStatus.isWiredEthernet

        if redialAttempt == nil {
            currentStatsTier = obj["stats_hud"] as? String ?? "off"
            currentViewOnly = obj["view_only"] as? Bool ?? false
            currentMicEnabled = obj["mic_enabled"] as? Bool ?? false
            currentClipboardEnabled = obj["clipboard_sync"] as? Bool ?? true
        }
        firstFrameSeen = false

        let screen = hostVC?.view.window?.screen ?? NativeDisplay.screen
        let screenBounds = screen.nativeBounds
        let nativeW = max(UInt32(screenBounds.width), UInt32(screenBounds.height)) & ~1
        let nativeH = min(UInt32(screenBounds.width), UInt32(screenBounds.height)) & ~1
        let externalMode = ExternalDisplay.nativeMode
        let baseW = externalMode.map { UInt32(max($0.width, 0)) & ~1 } ?? nativeW
        let baseH = externalMode.map { UInt32(max($0.height, 0)) & ~1 } ?? nativeH
        let width = reqWidth > 0 ? (reqWidth & ~1) : max(baseW, 1280)
        let height = reqHeight > 0 ? (reqHeight & ~1) : max(baseH, 720)
        let panelMaxFps = UInt32(
            clamping: externalMode?.hz ?? screen.maximumFramesPerSecond
        )
        let refresh = StreamRefreshPlan.resolve(maxFps: maxFps, panelMaxFps: panelMaxFps)
        currentStreamWidth = width
        currentStreamHeight = height
        currentStreamHz = refresh.openHz
        lastRequestedHz = refresh.openHz

        var effective = EffectiveSettings()
        effective.width = Int(width)
        effective.height = Int(height)
        effective.refreshHz = Int(refresh.openHz)
        effective.bitrateKbps = Int(bitrateKbps)
        effective.hostScreen = hostScreen
        effective.enable444 = hevc444
        effective.pointerCapture = gameCapture
        effective.touchMode = (Self.touchInputMode(touchMode) ?? .trackpad).rawValue
        effective.micEnabled = currentMicEnabled
        effective.echoCancel = true
        effective.gamepadForwarding = !currentViewOnly
        let baseEffective = effective

        let displayHDR = NativeDisplay.presentsHDR
        let displayMM = DevicePanel.pictureSizeMM(
            mode: (width, height),
            fit: VideoFit(name: baseEffective.videoFit),
            onExternal: externalMode != nil
        )
        let pinData = Self.hexToData(fpHex)
        let identity: ClientIdentity? =
            (!certPem.isEmpty && !keyPem.isEmpty) ? ClientIdentity(certPEM: certPem, keyPEM: keyPem) : nil
        let timeoutMs: UInt32 = redialAttempt == nil ? 10_000 : 5_000

        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let resolved = StreamVideoOffer.build(
                base: baseEffective,
                mode: (width, height, refresh.openHz),
                displayHDR: displayHDR,
                askHevc444: hevc444,
                directLan: directLan,
                wiredEthernet: wiredEthernet,
                wireMtuCap: wireMtuCap
            )
            let offer = resolved.offer
            let result = Result {
                try PunktfunkConnection(
                    host: dialHost,
                    port: dialPort,
                    width: offer.width,
                    height: offer.height,
                    refreshHz: offer.hz,
                    displayMM: displayMM,
                    pinSHA256: pinData,
                    identity: identity,
                    bitrateKbps: offer.bitrateKbps,
                    videoCaps: offer.videoCaps,
                    videoCodecs: offer.videoCodecs,
                    preferredCodec: offer.preferredCodec,
                    videoFit: offer.videoFit,
                    deviceName: deviceName,
                    timeoutMs: timeoutMs,
                    settings: resolved.settings,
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
                        refresh: refresh,
                        scalePct: scalePct,
                        bwMode: bwMode,
                        targetKbps: targetKbps,
                        gameCapture: gameCapture
                    )
                case .failure(let err):
                    if let attempt = redialAttempt,
                       Self.isRetryableRedialError(err),
                       let plan = self.lastLaunchPayload
                    {
                        self.scheduleLossRedial(
                            plan: plan,
                            attempt: attempt + 1,
                            fallbackError: fallbackError ?? err.localizedDescription
                        )
                    } else {
                        self.teardownStream(deliberate: false, errorMsg: err.localizedDescription)
                    }
                }
            }
        }
    }

    private func startActiveSession(
        conn: PunktfunkConnection,
        refresh: StreamRefreshPlan,
        scalePct: UInt8,
        bwMode: UInt8,
        targetKbps: UInt32,
        gameCapture: Bool
    ) {
        connection = conn
        if conn.width > 0 && conn.height > 0 {
            currentStreamWidth = conn.width
            currentStreamHeight = conn.height
        }
        if conn.refreshHz > 0 {
            currentStreamHz = conn.refreshHz
        }
        sessionInputs = SessionInputs(connection: conn)
        let supportsPolicy = conn.supportsStreamPolicy
        pf_custom_ios_set_host_supports_stream_policy(supportsPolicy)
        if supportsPolicy {
            _ = conn.setStreamPolicy(
                maxFps: refresh.policyMaxFps,
                scalePct: scalePct,
                bandwidthMode: bwMode,
                targetKbps: targetKbps
            )
        } else if refresh.needsModeSwitch(
            lastRequestedHz: lastRequestedHz,
            supportsStreamPolicy: false
        ), currentStreamWidth > 0, currentStreamHeight > 0 {
            lastRequestedHz = refresh.desiredHz
            conn.requestMode(
                width: currentStreamWidth,
                height: currentStreamHeight,
                refreshHz: refresh.desiredHz
            )
        }

        pf_custom_ios_set_stream_stage(3)
        eguiView?.requestRedraw()

        let svc = StreamViewController()
        svc.captureEnabled = !currentViewOnly
        svc.pointerCaptureOverride = gameCapture
        svc.hidesSystemPointerWhileCaptured = true
        streamVC = svc
        hostVC?.mountStreamController(svc)

        let gen = connectGeneration
        svc.attach(
            connection: conn,
            onSessionEnd: { [weak self] in
                DispatchQueue.main.async {
                    guard let self, self.connectGeneration == gen else { return }
                    let presented = self.firstFrameSeen || (self.streamVC?.hasPresentedVideo ?? false)
                    let active = self.connection
                    let endReason = active?.sessionEndReason ?? .none
                    let rejection = active?.endRejection
                    let message = StreamSessionEnd.message(
                        endReasonRaw: endReason.rawValue,
                        hostRejectionMessage: active?.endRejectionMessage ?? rejection?.userMessage,
                        firstFrameSeen: presented,
                        codecWire: active?.resolvedCodec ?? PunktfunkConnection.codecHEVC,
                        isChroma444: active?.isChroma444 ?? false
                    )
                    if presented, endReason == .lost, rejection == nil, let plan = self.lastLaunchPayload {
                        self.scheduleLossRedial(plan: plan, attempt: 0, fallbackError: message)
                        return
                    }
                    self.teardownStream(deliberate: false, errorMsg: message)
                }
            },
            onDecodedSize: { [weak self] width, _ in
                DispatchQueue.main.async {
                    guard let self, self.connectGeneration == gen else { return }
                    pf_custom_ios_decoded_width(UInt32(clamping: width))
                }
            }
        )

        pf_custom_ios_set_stream_stage(4)
        eguiView?.requestRedraw()

        waitForPicture(generation: gen)
        sessionAudio = StreamAudio(connection: conn, permission: { complete in
            AVAudioApplication.requestRecordPermission { granted in
                DispatchQueue.main.async { complete(granted) }
            }
        }, failed: { [weak self] reason in
            self?.currentMicEnabled = false
            pf_custom_ios_mic_failed(reason.rawValue)
            self?.eguiView?.requestRedraw()
        })
        refreshInputs()

        UIApplication.shared.isIdleTimerDisabled = true
        startStatsTimer()
    }

    /// The view is mounted before the decoder starts. A late check for a
    /// disconnected session must leave the next session's overlay alone.
    private func waitForPicture(generation: UInt64) {
        guard connectGeneration == generation, let streamVC, !firstFrameSeen else { return }
        if streamVC.hasPresentedVideo {
            firstFrameSeen = true
            pf_custom_ios_set_stream_stage(0)
            eguiView?.requestRedraw()
            streamVC.invalidatePointerStyle()
            return
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(100)) { [weak self] in
            self?.waitForPicture(generation: generation)
        }
    }

    /// Redial a lost stream on core's shared backoff schedule so host console-session restarts
    /// (such as unlocking Windows from the login screen) reconnect without kicking to the launcher.
    private func scheduleLossRedial(plan: [String: Any], attempt: UInt32, fallbackError: String) {
        guard let wait = PunktfunkConnection.SessionEndReason.lost.redialDelay(attempt: attempt) else {
            teardownStream(deliberate: false, errorMsg: fallbackError)
            return
        }
        connectGeneration &+= 1
        let gen = connectGeneration
        teardownActiveMedia(deliberate: false)
        pf_custom_ios_set_stream_stage(1)
        eguiView?.requestRedraw()
        let delayMs = max(
            0,
            wait.components.seconds * 1_000 + wait.components.attoseconds / 1_000_000_000_000_000
        )
        DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(Int(clamping: delayMs))) { [weak self] in
            guard let self, self.connectGeneration == gen else { return }
            self.dialStream(plan, generation: gen, redialAttempt: attempt, fallbackError: fallbackError)
        }
    }

    private static func isRetryableRedialError(_ error: Error) -> Bool {
        guard let clientError = error as? PunktfunkClientError else { return true }
        switch clientError {
        case .connectFailed, .closed, .status:
            return true
        case .rejected(let rejection, _):
            return rejection == .setupFailed
        case .invalidPin, .wrongPIN:
            return false
        }
    }

    private func teardownActiveMedia(deliberate: Bool) {
        statsTimer?.invalidate()
        statsTimer = nil
        firstFrameSeen = false
        // The ring's override outlives a failed launch that never mounted `streamVC`.
        TouchInputMode.sessionOverride = nil

        NotificationCenter.default.post(name: .punktfunkRingOpen, object: NSNumber(value: false))

        sessionAudio?.stop()
        sessionAudio = nil

        if let svc = streamVC {
            svc.detach()
            hostVC?.unmountStreamController(svc)
            streamVC = nil
        }

        if let conn = connection {
            connection = nil
            sessionInputs?.stop {
                if deliberate {
                    conn.disconnectQuit()
                }
                conn.close()
            }
            sessionInputs = nil
        }
    }

    func teardownStream(deliberate: Bool, errorMsg: String, notifyRust: Bool = true) {
        connectGeneration &+= 1
        lastLaunchPayload = nil
        teardownActiveMedia(deliberate: deliberate)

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
        refreshInputs()
    }

    private func applyClipboard(_ enabled: Bool) {
        currentClipboardEnabled = enabled
        refreshInputs()
    }

    private func refreshInputs() {
        sessionInputs?.update(viewOnly: currentViewOnly, clipboardEnabled: currentClipboardEnabled)
        sessionAudio?.update(enabled: currentMicEnabled, viewOnly: currentViewOnly)
    }

    private func applyMic(_ enabled: Bool) {
        currentMicEnabled = enabled
        refreshInputs()
    }

    private func sendChord(_ vks: [UInt32]) {
        guard let conn = connection, !currentViewOnly, (1...9).contains(vks.count),
              vks.allSatisfy({ (1...254).contains($0) }) else { return }
        for vk in vks { conn.sendKey(vk: vk, down: true) }
        for vk in vks.reversed() { conn.sendKey(vk: vk, down: false) }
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
        // Grants can change while streaming, even when the sidebar stays closed.
        refreshInputs()
        // The linked Rust overlay receives the same window as the HUD, including rate cuts.
        conn.hudDrain()
        if currentStatsTier != "off" || !firstFrameSeen || eguiView?.sidebarOpen == true {
            eguiView?.requestRedraw()
        }
    }

    // MARK: - Document pickers

    private func presentExport(_ path: String?) {
        guard let hostVC, hostVC.presentedViewController == nil, let path else {
            finishExport(2)
            return
        }
        let picker = UIDocumentPickerViewController(forExporting: [URL(fileURLWithPath: path)], asCopy: true)
        exportPicker = picker
        picker.delegate = self
        hostVC.present(picker, animated: true)
    }

    private func finishExport(_ result: Int32) {
        exportPicker = nil
        pf_custom_ios_recap_exported(result)
        eguiView?.requestRedraw()
    }

    func documentPickerWasCancelled(_ controller: UIDocumentPickerViewController) {
        if controller === exportPicker { finishExport(0) }
    }

    private func presentTomlPicker() {
        guard let hostVC else { return }
        let types: [UTType] = [.plainText, .item]
        let picker = UIDocumentPickerViewController(forOpeningContentTypes: types, asCopy: true)
        picker.delegate = self
        picker.allowsMultipleSelection = false
        hostVC.present(picker, animated: true)
    }

    func documentPicker(_ controller: UIDocumentPickerViewController, didPickDocumentsAt urls: [URL]) {
        if controller === exportPicker {
            finishExport(urls.isEmpty ? 0 : 1)
            return
        }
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

/// Keeps the latest wired-Ethernet path status; starts false until the monitor reports.
private final class WiredEthernetStatus {
    private let lock = NSLock()
    private let monitor = NWPathMonitor()
    private var wired = false

    init() {
        monitor.pathUpdateHandler = { [weak self] path in
            let wired = path.status == .satisfied && path.usesInterfaceType(.wiredEthernet)
            self?.lock.withLock { self?.wired = wired }
        }
        monitor.start(queue: DispatchQueue(label: "io.unom.punktfunk.ethernet", qos: .utility))
    }

    deinit { monitor.cancel() }

    var isWiredEthernet: Bool { lock.withLock { wired } }
}
