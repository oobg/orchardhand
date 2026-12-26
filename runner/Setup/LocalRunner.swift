import Foundation
import Observation

// The local runner has no authentication. A reply is evidence of this one
// exchange only. Never infer a pairing or access to other apps from it.
enum Check: Equatable {
    case idle, connecting, noReply, notReady, reading, unreadable, readMarker, cancelled

    var connection: String {
        switch self {
        case .idle, .cancelled: "Unknown"
        case .connecting: "Checking…"
        case .noReply: "No valid status reply"
        case .notReady: "Runner reports it isn’t ready"
        case .reading, .unreadable, .readMarker: "Runner reported ready"
        }
    }

    var reading: String {
        switch self {
        case .reading: "Checking…"
        case .unreadable: "Couldn’t verify this screen"
        case .readMarker: "Read this screen’s marker once"
        default: "Unknown"
        }
    }

    var next: String {
        switch self {
        case .idle: "Only check a runner you started yourself."
        case .connecting, .reading: "Keep this screen open."
        case .noReply, .notReady:
            "On your computer, check that ohand start is still running on the default address and port."
        case .unreadable:
            "Keep the iPhone unlocked and try again. A ready runner may still lack screen access."
        case .readMarker:
            "Other apps and future access are unverified. Stop the runner on the computer when finished."
        case .cancelled: "Local check cancelled. This doesn’t stop a runner or disconnect agents."
        }
    }
}

enum LocalRunner {
    enum Request: String {
        case status = "/status"
        case screen = "/source?format=json"

        var url: URL { URL(string: "http://127.0.0.1:8100" + rawValue)! }
    }

    private struct Reply<Value: Decodable>: Decodable {
        let value: Value

        enum Key: CodingKey { case value, error }

        init(from decoder: Decoder) throws {
            let reply = try decoder.container(keyedBy: Key.self)
            let body = try reply.nestedContainer(keyedBy: Key.self, forKey: .value)
            if body.contains(.error), try !body.decodeNil(forKey: .error) {
                throw URLError(.badServerResponse)
            }
            value = try reply.decode(Value.self, forKey: .value)
        }
    }

    private struct Status: Decodable {
        let ready: Bool
    }

    private struct Element: Decodable {
        let label: String?
        let children: [Element]?
        let isVisible: Visibility?

        func contains(_ marker: String) -> Bool {
            (isVisible?.visible == true && label == marker)
                || children?.contains { $0.contains(marker) } == true
        }
    }

    private struct Visibility: Decodable {
        let visible: Bool

        init(from decoder: Decoder) throws {
            let value = try decoder.singleValueContainer()
            if let flag = try? value.decode(Bool.self) {
                visible = flag
            } else {
                visible = ["true", "1"].contains(try value.decode(String.self))
            }
        }
    }

    private static func decode<T: Decodable>(_ type: T.Type, from data: Data) throws -> T {
        return try JSONDecoder().decode(Reply<T>.self, from: data).value
    }

    @MainActor
    static func check(
        marker: String,
        get: @MainActor (Request) async throws -> Data,
        ready: () -> Void
    ) async -> Check {
        do {
            try Task.checkCancellation()
            let status = try decode(Status.self, from: await get(.status))
            try Task.checkCancellation()
            guard status.ready else { return .notReady }
        } catch {
            return Task.isCancelled ? .cancelled : .noReply
        }

        ready()
        do {
            try Task.checkCancellation()
            let tree = try decode(Element.self, from: await get(.screen))
            try Task.checkCancellation()
            return tree.contains(marker) ? .readMarker : .unreadable
        } catch {
            return Task.isCancelled ? .cancelled : .unreadable
        }
    }

    private final class LocalOnly: NSObject, URLSessionTaskDelegate {
        func urlSession(
            _ session: URLSession, task: URLSessionTask,
            willPerformHTTPRedirection response: HTTPURLResponse,
            newRequest request: URLRequest, completionHandler: @escaping (URLRequest?) -> Void
        ) {
            completionHandler(nil)
        }

        func urlSession(
            _ session: URLSession, task: URLSessionTask,
            didReceive challenge: URLAuthenticationChallenge,
            completionHandler: @escaping (URLSession.AuthChallengeDisposition, URLCredential?) -> Void
        ) {
            completionHandler(.cancelAuthenticationChallenge, nil)
        }
    }

    static func fetch(_ request: Request) async throws -> Data {
        let config = URLSessionConfiguration.ephemeral
        config.connectionProxyDictionary = [:]
        config.urlCache = nil
        config.urlCredentialStorage = nil
        config.httpCookieStorage = nil
        config.timeoutIntervalForResource = 8
        let session = URLSession(configuration: config, delegate: LocalOnly(), delegateQueue: nil)
        defer { session.invalidateAndCancel() }

        let (bytes, response) = try await session.bytes(from: request.url)
        guard response.url == request.url, (response as? HTTPURLResponse)?.statusCode == 200 else {
            throw URLError(.badServerResponse)
        }
        var data = Data()
        for try await byte in bytes {
            guard data.count < 1_048_576 else { throw URLError(.dataLengthExceedsMaximum) }
            data.append(byte)
        }
        return data
    }
}

// The sheet is the consent boundary. Its first appearance spends the
// permission, and leaving the foreground invalidates even a late reply.
@MainActor @Observable
final class ScreenCheck {
    struct Attempt: Identifiable {
        let id = UUID()
        var marker: String { "Check " + id.uuidString.prefix(8) }
    }

    private(set) var attempt: Attempt?
    private(set) var result = Check.idle
    private var task: Task<Void, Never>?

    var busy: Bool { result == .connecting || result == .reading }

    func allowOnce(supported: Bool) {
        guard supported, attempt == nil else { return }
        result = .connecting
        attempt = Attempt()
    }

    @discardableResult
    func appeared(_ current: Attempt,
                  get: @escaping @MainActor (LocalRunner.Request) async throws -> Data = LocalRunner.fetch
    ) -> Task<Void, Never>? {
        guard current.id == attempt?.id, task == nil else { return nil }
        task = Task {
            let end = await LocalRunner.check(marker: current.marker, get: get) {
                if self.attempt?.id == current.id { self.result = .reading }
            }
            guard attempt?.id == current.id, !Task.isCancelled else { return }
            result = end
        }
        return task
    }

    func dismiss() {
        attempt = nil
        task?.cancel()
        task = nil
        if busy { result = .cancelled }
    }

    func leave() {
        dismiss()
        result = .idle
    }
}
