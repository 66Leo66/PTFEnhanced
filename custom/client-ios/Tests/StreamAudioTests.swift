import Foundation

final class PunktfunkConnection { var canUseMic = true }

@MainActor
final class SessionAudio {
    static var current: SessionAudio?
    var enabled = false
    var complete: (@Sendable (Bool) -> Void)?

    init(connection: PunktfunkConnection) {
        precondition(Self.current == nil)
        Self.current = self
    }

    func start(
        speakerUID: String, micUID: String, micChannel: Int, micEnabled: Bool, echoCancel: Bool,
        onMicStart: @escaping @Sendable (Bool) -> Void
    ) {
        enabled = micEnabled
        complete = onMicStart
    }

    func stop() {
        precondition(Self.current === self)
        Self.current = nil
    }
}

@main
struct StreamAudioTests {
    @MainActor
    static func main() async {
        let connection = PunktfunkConnection()
        var failure: StreamAudio.Failure?
        var prompt: (@MainActor @Sendable (Bool) -> Void)?
        let audio = StreamAudio(connection: connection, permission: { prompt = $0 }, failed: { failure = $0 })
        audio.update(enabled: false, viewOnly: false)
        audio.update(enabled: true, viewOnly: true)
        precondition(prompt == nil && SessionAudio.current?.enabled == false)
        audio.update(enabled: true, viewOnly: false)
        prompt!(false)
        precondition(failure == .permission && SessionAudio.current?.enabled == false)

        audio.update(enabled: true, viewOnly: false)
        prompt!(true)
        let first = SessionAudio.current!
        precondition(first.enabled)
        audio.update(enabled: false, viewOnly: false)
        precondition(SessionAudio.current?.enabled == false)
        audio.update(enabled: true, viewOnly: false)
        prompt!(true)
        first.complete!(false)
        await Task.yield()
        precondition(SessionAudio.current?.enabled == true)

        SessionAudio.current!.complete!(false)
        for _ in 0..<200 where failure != .start { await Task.yield() }
        precondition(failure == .start && SessionAudio.current?.enabled == false)
        audio.update(enabled: true, viewOnly: false)
        connection.canUseMic = false
        prompt!(true)
        precondition(failure == .host && SessionAudio.current?.enabled == false)
        connection.canUseMic = true
        audio.update(enabled: true, viewOnly: false)
        audio.update(enabled: true, viewOnly: true)
        prompt!(true)
        precondition(SessionAudio.current?.enabled == false)
        audio.update(enabled: true, viewOnly: false)
        audio.stop()
        prompt!(true)
        precondition(SessionAudio.current == nil)
    }
}
