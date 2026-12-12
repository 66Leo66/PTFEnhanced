import Foundation

// The production clipboard drain talks to an in-memory peer and a pasteboard whose
// read can block while the user switches to View-Only.
public final class PunktfunkConnection {
    struct ClipKind { let mime: String; let sizeHint: UInt64 = 0 }
    enum ClipEvent {
        case state(Bool, UInt8, UInt8), remoteOffer(UInt32, [ClipKind])
        case fetchRequest(UInt32, UInt32, UInt32, String)
        case data(UInt32, Data, Bool), cancelled(UInt32), error(UInt32, Int32)
    }
    var canSendGamepad = true
    var canUseClipboard = true
    var hostSupportsClipboard = true
    private let lock = NSLock()
    private var events = [ClipEvent]()
    private var changes = [Bool]()
    var controls: [Bool] { lock.withLock { changes } }
    let cancelled = DispatchSemaphore(value: 0)
    let served = DispatchSemaphore(value: 0)
    func clipControl(enabled: Bool, flags: UInt8 = 0) {
        lock.withLock { changes.append(enabled) }
    }
    func clipOffer(seq: UInt32, kinds: [ClipKind]) {
        lock.withLock { events.append(.fetchRequest(1, seq, 0, kinds[0].mime)) }
    }
    func clipCancel(id: UInt32) { cancelled.signal() }
    func clipServe(reqId: UInt32, data: Data, last: Bool) { served.signal() }
    func clipFetch(seq: UInt32, mime: String) -> UInt32? { nil }
    func nextClipboard(timeoutMs: UInt32) throws -> ClipEvent? {
        if timeoutMs > 0 { Thread.sleep(forTimeInterval: 0.001) }
        return lock.withLock { events.isEmpty ? nil : events.removeFirst() }
    }
}

final class SystemPasteboard: ClipboardPasteboard {
    static let reading = DispatchSemaphore(value: 0)
    static let resume = DispatchSemaphore(value: 0)
    let resolvesPendingOfferOnTeardown = true
    let changeCount = 1
    let typeIdentifiers = ["public.utf8-plain-text"]
    func read(wire: String) -> Data? {
        Self.reading.signal()
        precondition(Self.resume.wait(timeout: .now() + 5) == .success)
        return Data([42])
    }
    func installLazy(utis: [String], fetch: @escaping ClipboardFetch) -> Int { 0 }
    func installResolved(_ items: [(uti: String, data: Data)]) -> Int { 0 }
    func clear() -> Int { 0 }
    func startObserving(onActivate: @escaping () -> Void) {}
    func stopObserving() {}
}

enum GamepadManager { case shared }

@MainActor
final class GamepadCapture {
    static var active = false
    init(connection: PunktfunkConnection, manager: GamepadManager, forwarding: Bool) {
        precondition(forwarding)
    }
    func start() { precondition(!Self.active); Self.active = true }
    func stop() { precondition(Self.active); Self.active = false }
}

final class GamepadFeedback {
    static var active = false
    init(connection: PunktfunkConnection, manager: GamepadManager) {}
    func start() { precondition(!Self.active); Self.active = true }
    func setSilenced(_ silent: Bool) { Self.active = !silent }
    func stop() { Self.active = false }
}

@main
struct SessionInputsTests {
    @MainActor static func main() async throws {
        let conn = PunktfunkConnection()
        let inputs = SessionInputs(connection: conn)
        func update(_ peek: Bool, _ clipboard: Bool) {
            inputs.update(viewOnly: peek, clipboardEnabled: clipboard)
            precondition(GamepadCapture.active == (!peek && conn.canSendGamepad))
            precondition(GamepadFeedback.active == GamepadCapture.active)
        }
        update(true, true)
        update(true, false)
        update(true, true)
        conn.hostSupportsClipboard = false
        update(false, true)
        conn.hostSupportsClipboard = true
        update(true, true)
        precondition(conn.controls.isEmpty)
        update(false, true)
        update(false, true)
        precondition(conn.controls == [true])
        precondition(SystemPasteboard.reading.wait(timeout: .now() + 5) == .success)
        update(true, true)
        SystemPasteboard.resume.signal()
        precondition(conn.cancelled.wait(timeout: .now() + 5) == .success)
        precondition(conn.served.wait(timeout: .now()) == .timedOut)
        for attempt in 1...3 {
            update(false, true)
            for _ in 0..<500 where conn.controls.count < 2 * attempt + 1 {
                try await Task.sleep(nanoseconds: 2_000_000)
            }
            precondition(conn.controls == Array(repeating: [true, false], count: attempt).flatMap { $0 } + [true])
            precondition(SystemPasteboard.reading.wait(timeout: .now() + 5) == .success)
            SystemPasteboard.resume.signal()
            precondition(conn.served.wait(timeout: .now() + 5) == .success)
            update(attempt != 2, false)
        }
        conn.canSendGamepad = false
        conn.canUseClipboard = false
        update(false, true)
        conn.canSendGamepad = true
        update(false, false)
        await withCheckedContinuation { done in inputs.stop { done.resume() } }
        precondition(!GamepadCapture.active && !GamepadFeedback.active)
        precondition(conn.controls == Array(repeating: [true, false], count: 4).flatMap { $0 })
    }
}
