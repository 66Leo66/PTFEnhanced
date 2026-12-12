import Foundation
#if canImport(PunktfunkKit)
import PunktfunkKit
#endif

/// One connection owns the input workers. A retired clipboard drain must finish before
/// its replacement enables the host or starts polling the same connection.
@MainActor
final class SessionInputs {
    private let connection: PunktfunkConnection
    private let joins = DispatchQueue(label: "io.unom.punktfunk.enhanced.inputs")
    private var capture: GamepadCapture?
    private var feedback: GamepadFeedback?
    private var clipboard: ClipboardSync?
    private var joiningClipboard = false
    private var wantsClipboard = false
    private var closed = false

    init(connection: PunktfunkConnection) {
        self.connection = connection
    }

    func update(viewOnly: Bool, clipboardEnabled: Bool) {
        guard !closed else { return }
        wantsClipboard = !viewOnly && clipboardEnabled
        updateClipboard()

        if !viewOnly && connection.canSendGamepad {
            guard capture == nil else { return }
            let capture = GamepadCapture(connection: connection, manager: .shared, forwarding: true)
            capture.start()
            self.capture = capture
            if let feedback {
                feedback.setSilenced(false)
            } else {
                let feedback = GamepadFeedback(connection: connection, manager: .shared)
                feedback.start()
                self.feedback = feedback
            }
        } else if let capture {
            feedback?.setSilenced(true)
            capture.stop()
            self.capture = nil
        }
    }

    private func updateClipboard() {
        guard !closed, !joiningClipboard else { return }
        if wantsClipboard && connection.hostSupportsClipboard && connection.canUseClipboard {
            guard clipboard == nil else { return }
            let sync = ClipboardSync(connection: connection)
            clipboard = sync
            sync.start()
        } else if let sync = clipboard {
            clipboard = nil
            sync.cancel()
            joiningClipboard = true
            joins.async { [weak self] in
                sync.stop()
                DispatchQueue.main.async { [weak self] in
                    self?.joiningClipboard = false
                    self?.updateClipboard()
                }
            }
        }
    }

    func stop(then close: @escaping () -> Void) {
        guard !closed else { return }
        closed = true
        capture?.stop()
        capture = nil
        feedback?.setSilenced(true)
        joins.async { [clipboard, feedback] in
            feedback?.stop()
            clipboard?.stop()
            close()
        }
        clipboard = nil
        feedback = nil
    }
}
