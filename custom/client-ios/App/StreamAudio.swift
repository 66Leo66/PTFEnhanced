import Foundation
#if canImport(PunktfunkKit)
import PunktfunkKit
#endif

@MainActor
final class StreamAudio {
    enum Failure: UInt8 { case start = 1, permission, host }
    typealias Permission = (@escaping @MainActor @Sendable (Bool) -> Void) -> Void
    private let connection: PunktfunkConnection
    private let permission: Permission
    private let failed: (Failure) -> Void
    private var engine: SessionAudio?
    private var waiting = false
    private var capturing = false
    private var wanted = false
    private var closed = false

    init(connection: PunktfunkConnection, permission: @escaping Permission, failed: @escaping (Failure) -> Void) {
        self.connection = connection
        self.permission = permission
        self.failed = failed
        replaceEngine(capture: false)
    }

    func update(enabled: Bool, viewOnly: Bool) {
        guard !closed else { return }
        wanted = enabled && !viewOnly
        guard wanted else {
            if capturing { replaceEngine(capture: false) }
            return
        }
        guard connection.canUseMic else { return fail(.host) }
        guard !waiting, !capturing else { return }
        waiting = true
        permission { [weak self] granted in
            guard let self, !self.closed else { return }
            self.waiting = false
            guard self.wanted else { return }
            guard granted else { return self.fail(.permission) }
            guard self.connection.canUseMic else { return self.fail(.host) }
            self.replaceEngine(capture: true)
        }
    }

    private func replaceEngine(capture: Bool) {
        engine?.stop()
        let audio = SessionAudio(connection: connection)
        engine = audio
        capturing = capture
        audio.start(
            speakerUID: "", micUID: "", micChannel: 0, micEnabled: capture, echoCancel: true
        ) { [weak self, weak audio] running in
            guard capture && !running else { return }
            DispatchQueue.main.async { [weak self, weak audio] in
                guard let self, let audio, self.engine === audio else { return }
                self.fail(.start)
            }
        }
    }

    private func fail(_ reason: Failure) {
        wanted = false
        if capturing { replaceEngine(capture: false) }
        failed(reason)
    }

    func stop() {
        closed = true
        engine?.stop()
        engine = nil
    }
}
