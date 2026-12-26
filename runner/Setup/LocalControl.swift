import Foundation
import Observation

// A session can address only this app's own counter. No socket, test
// host, input coordinates or global accessibility permission.
@MainActor
protocol CounterControl: AnyObject {
    var displayedCount: Int? { get }
    func press()
}

@MainActor @Observable
final class LocalControl {
    enum Result: Equatable {
        case idle, unavailable, pending(Int), changed, unconfirmed, verified(Int, Int), cancelled

        var message: String {
            switch self {
            case .idle: "Waiting for permission."
            case .unavailable: "Can’t read the counter. Keep it in view and try again."
            case .pending(let count): "Read \(count). One press is pending."
            case .changed: "The counter changed or disappeared. No press sent."
            case .unconfirmed: "Sent one press. Couldn’t verify the new count. Check it before trying again."
            case .verified(let before, let after): "Read \(before), pressed Add one, then read \(after)."
            case .cancelled: "Cancelled the pending press in this app."
            }
        }
    }

    private(set) var result = Result.idle
    private var session: UUID?
    private var task: Task<Void, Never>?
    var active: Bool { session != nil }

    @discardableResult
    func allowOnce(
        _ counter: CounterControl,
        wait: @escaping @MainActor () async throws -> Void = { try await Task.sleep(for: .seconds(3)) }
    ) -> Task<Void, Never>? {
        guard !active else { return nil }
        guard let before = counter.displayedCount, before < Int.max else {
            result = .unavailable
            return nil
        }
        let id = UUID()
        session = id
        result = .pending(before)
        task = Task { [weak self, weak counter] in
            do { try await wait() } catch {
                if self?.session == id { self?.stop() }
                return
            }
            guard let self, session == id, !Task.isCancelled else { return }
            guard let counter, counter.displayedCount == before else {
                result = .changed
                return
            }
            // The press and both guards run on the main actor, without
            // suspending between the last permission check and the action.
            counter.press()
            guard session == id else { return }
            if let after = counter.displayedCount, after == before + 1 {
                result = .verified(before, after)
            } else {
                result = .unconfirmed
            }
        }
        return task
    }

    func stop() {
        guard active else { return }
        session = nil
        task?.cancel()
        task = nil
        if case .pending = result { result = .cancelled }
    }
}
