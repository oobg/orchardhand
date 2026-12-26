import CoreImage
import Vision

/// One owner-approved stream, one frame. The caller supplies the expected
/// display area in Vision coordinates (normalized, origin at bottom left).
@MainActor
final class FrameCheck {
    enum Result: Equatable {
        case sevenInRegion, noMatch, unavailable, cancelled, stopFailed, stopUnconfirmed
    }

    private enum Phase { case waiting, starting, streaming, stopping, recognizing, finished }
    private var phase = Phase.waiting
    private var finish: Result?
    private var timeout: Task<Void, Never>?
    private let limit: Duration
    private let report: (Result) -> Void
    private let endStream: @MainActor () async throws -> Void

    init(limit: Duration = .seconds(10),
         endStream: @escaping @MainActor () async throws -> Void, report: @escaping (Result) -> Void) {
        self.limit = limit
        self.endStream = endStream
        self.report = report
    }

    func selected(start: @MainActor () async throws -> Void) async {
        guard phase == .waiting else { return }
        phase = .starting
        timeout = Task { [weak self, limit] in
            do { try await Task.sleep(for: limit) } catch { return }
            self?.expired()
        }
        do {
            try await start()
        } catch {
            complete(finish ?? .unavailable)
            return
        }
        guard phase != .finished else {
            // A late start may have outlived the first stop request.
            try? await endStream()
            return
        }
        phase = .streaming
        if finish != nil { _ = await close() }
    }

    private func expired() {
        switch phase {
        case .starting, .streaming:
            // Reporting must never wait for either system callback.
            let stop = endStream
            Task { try? await stop() }
            complete(.stopUnconfirmed)
        case .stopping: complete(.stopUnconfirmed)
        case .recognizing: complete(.unavailable)
        case .waiting, .finished: break
        }
    }

    func frame(_ read: @MainActor () async throws -> Digit.Reading) async {
        guard phase == .streaming, await close() else { return }
        phase = .recognizing
        let result = try? await read()
        guard phase == .recognizing else { return }
        switch result {
        case .seven: complete(.sevenInRegion)
        case .other: complete(.noMatch)
        case .inconclusive, nil: complete(.unavailable)
        }
    }

    // A final stopped frame can be part of our own close.
    func interrupted() async {
        if phase == .streaming || phase == .starting { await fail() }
    }

    func stop() async { await end(.cancelled) }
    func fail() async { await end(.unavailable) }

    private func end(_ result: Result) async {
        switch phase {
        case .waiting, .recognizing: complete(result)
        case .starting, .stopping: finish = finish ?? result
        case .streaming:
            finish = result
            _ = await close()
        case .finished: break
        }
    }

    private func close() async -> Bool {
        phase = .stopping
        do {
            try await endStream()
        } catch {
            complete(.stopFailed)
            return false
        }
        guard phase != .finished else { return false }
        if let finish {
            complete(finish)
            return false
        }
        return true
    }

    private func complete(_ result: Result) {
        guard phase != .finished else { return }
        phase = .finished
        timeout?.cancel()
        report(result)
    }
}

enum Digit {
    enum Reading { case seven, other, inconclusive }

    static func read(_ image: CIImage, region: CGRect) async throws -> Reading {
        guard !region.isEmpty, CGRect(x: 0, y: 0, width: 1, height: 1).contains(region)
        else { throw CocoaError(.coderInvalidValue) }

        // Vision can skip isolated glyphs. Repeat the same crop in memory
        // to make a line. These are not independent observations.
        let extent = image.extent
        let x = ceil(extent.minX + region.minX * extent.width)
        let y = ceil(extent.minY + region.minY * extent.height)
        let width = floor(extent.minX + region.maxX * extent.width) - x
        let height = floor(extent.minY + region.maxY * extent.height) - y
        guard width > 0, height > 0 else { return .inconclusive }
        let first = image.cropped(to: CGRect(x: x, y: y, width: width, height: height))
        let second = first.transformed(by: .init(translationX: width, y: 0))
        let third = second.transformed(by: .init(translationX: width, y: 0))
        let row = third.composited(over: second.composited(over: first))

        let request = VNRecognizeTextRequest()
        request.recognitionLevel = .accurate
        request.revision = VNRecognizeTextRequestRevision2
        request.recognitionLanguages = ["en-US"]
        request.usesLanguageCorrection = false
        try VNImageRequestHandler(ciImage: row).perform([request])
        guard let lines = request.results, lines.count == 1,
              let best = lines[0].topCandidates(1).first,
              best.confidence >= 0.9 else { return .inconclusive }
        return best.string == "777" ? .seven : .other
    }
}
