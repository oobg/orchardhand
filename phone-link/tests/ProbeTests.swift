import CoreImage
import CoreText

@main
enum ProbeTests {
    private enum Failure: Error { case expected }

    // Render invented digits in memory. No picker, screen, account or phone.
    static func fixture(_ digits: String) -> CIImage {
        let context = CGContext(data: nil, width: 600, height: 300, bitsPerComponent: 8,
                                bytesPerRow: 0, space: CGColorSpaceCreateDeviceRGB(),
                                bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)!
        context.setFillColor(gray: 1, alpha: 1)
        context.fill(CGRect(x: 0, y: 0, width: 600, height: 300))
        let font = CTFontCreateWithName("Helvetica" as CFString, 120, nil)
        let string = NSAttributedString(string: digits, attributes: [
            NSAttributedString.Key(kCTFontAttributeName as String): font
        ])
        context.textPosition = CGPoint(x: 240, y: 100)
        CTLineDraw(CTLineCreateWithAttributedString(string), context)
        return CIImage(cgImage: context.makeImage()!)
    }

    @MainActor
    static func main() async throws {
        checkPairingAdvertisement()
        compareFrames()
        await delayedCallbacks()
        // The test knows the bounds of a single glyph. A real caller
        // would need its own evidence of what the rectangle contains.
        for width: CGFloat in [76, 84, 90, 96, 100, 110] {
            let region = CGRect(x: (273 - width / 2) / 600, y: 0.25,
                                width: width / 600, height: 0.45)
            for digit in 0...9 {
                let result = try await Digit.read(fixture(String(digit)), region: region)
                precondition((result == .seven) == (digit == 7))
            }
        }
        let area = CGRect(x: 0, y: 0, width: 1, height: 1)
        for digits in ["17", "77", "777", ""] {
            let result = try await Digit.read(fixture(digits), region: area)
            precondition(result != .seven)
        }
        let outside = CGRect(x: 0, y: 0, width: 0.2, height: 1)
        let absent = try await Digit.read(fixture("7"), region: outside)
        precondition(absent != .seven)
        print("Synthetic digit checks passed.")

        var stops = 0
        var reports: [FrameCheck.Result] = []
        func makeCheck() -> FrameCheck {
            FrameCheck(endStream: { stops += 1 }, report: { reports.append($0) })
        }

        let denied = makeCheck()
        await denied.frame { fatalError("Read before selection") }
        await denied.stop()
        await denied.selected { fatalError("Started after cancellation") }
        precondition(stops == 0 && reports == [.cancelled])

        let failed = makeCheck()
        await failed.selected { throw Failure.expected }
        await failed.frame { fatalError("Read after start failed") }
        precondition(stops == 0 && reports.last == .unavailable)

        let early = makeCheck()
        await early.selected { await early.stop() }
        await early.frame { fatalError("Read after stop") }
        precondition(stops == 1 && reports.last == .cancelled)

        let reading = makeCheck()
        await reading.selected {}
        await reading.frame {
            precondition(stops == 2)
            await reading.stop()
            return .seven
        }
        precondition(stops == 2 && reports.last == .cancelled)

        let approved = makeCheck()
        await approved.selected {}
        await approved.selected { fatalError("Started twice") }
        await approved.frame { .seven }
        await approved.frame { fatalError("Read twice") }
        await approved.stop()
        precondition(stops == 3 && reports.last == .sevenInRegion)

        let badStop = FrameCheck(endStream: { throw Failure.expected }, report: { reports.append($0) })
        await badStop.selected {}
        await badStop.frame { .seven }
        precondition(reports.count == 6 && reports.last == .stopFailed)
        let blank = makeCheck()
        await blank.selected {}
        await blank.interrupted()
        await blank.frame { fatalError("Read after interruption") }
        precondition(stops == 4 && reports.last == .unavailable)

        let timeout = makeCheck()
        await timeout.selected {}
        await timeout.fail()
        await timeout.frame { fatalError("Read after timeout") }
        precondition(stops == 5 && reports.last == .unavailable)

        let noMatch = makeCheck()
        await noMatch.selected {}
        await noMatch.frame { .other }
        precondition(stops == 6 && reports.count == 9 && reports.last == .noMatch)
        print("Stream and frame scheduling checks passed.")
    }
}

@MainActor
private func delayedCallbacks() async {
    // Hold each system callback past the deadline. Release it only after
    // the caller has received the result.
    for stallStart in [true, false] {
        var reports: [FrameCheck.Result] = []
        var stops = 0
        var resume: CheckedContinuation<Void, Never>?
        let check = FrameCheck(limit: .milliseconds(30), endStream: {
            stops += 1
            if !stallStart { await withCheckedContinuation { resume = $0 } }
        }, report: { reports.append($0) })
        let work = Task {
            await check.selected {
                if stallStart { await withCheckedContinuation { resume = $0 } }
            }
            await check.frame { fatalError("Read after deadline") }
        }
        for _ in 0..<200 where reports.isEmpty {
            try? await Task.sleep(for: .milliseconds(5))
        }
        precondition(reports == [.stopUnconfirmed] && resume != nil)
        resume?.resume()
        await work.value
        await check.stop()
        precondition(stops == (stallStart ? 2 : 1))
        precondition(reports == [.stopUnconfirmed])
    }
}
