import CoreImage
import Vision

/// One owner-approved stream, one frame. The caller supplies the expected
/// display area in Vision coordinates (normalized, origin at bottom left).
@MainActor
final class FrameCheck {
    enum Result: Equatable {
        case sevenInRegion, noMatch, unavailable, cancelled, stopFailed
    }

    private enum Phase { case waiting, starting, streaming, stopping, recognizing, finished }
    private var phase = Phase.waiting
    private var finish: Result?
    private var timeout: Task<Void, Never>?
    private let report: (Result) -> Void
    private let endStream: @MainActor () async throws -> Void

    init(endStream: @escaping @MainActor () async throws -> Void, report: @escaping (Result) -> Void) {
        self.endStream = endStream
        self.report = report
    }

    func selected(start: @MainActor () async throws -> Void) async {
        guard phase == .waiting else { return }
        phase = .starting
        timeout = Task { [weak self] in
            do { try await Task.sleep(for: .seconds(10)) } catch { return }
            await self?.stop(.unavailable)
        }
        do {
            try await start()
        } catch {
            complete(finish ?? .unavailable)
            return
        }
        phase = .streaming
        if let finish { await stop(finish) }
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
        if phase == .streaming || phase == .starting { await stop(.unavailable) }
    }

    func stop(_ result: Result = .cancelled) async {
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
        if let finish {
            complete(finish)
            return false
        }
        return true
    }

    private func complete(_ result: Result) {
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

        let request = VNRecognizeTextRequest()
        request.recognitionLevel = .accurate
        request.revision = VNRecognizeTextRequestRevision2
        request.recognitionLanguages = ["en-US"]
        request.regionOfInterest = region
        request.usesLanguageCorrection = false
        try VNImageRequestHandler(ciImage: image).perform([request])
        guard let lines = request.results, lines.count == 1,
              let best = lines[0].topCandidates(1).first,
              best.confidence >= 0.9 else { return .inconclusive }
        return best.string == "7" ? .seven : .other
    }
}
