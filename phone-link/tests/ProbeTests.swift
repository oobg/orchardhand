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
        compareFrames()
        let area = CGRect(x: 0, y: 0, width: 1, height: 1)
        let positive = try await Digit.read(fixture("7"), region: area)
        print("Isolated digit matched in synthetic trial:", positive == .seven)
        let other = try await Digit.read(fixture("17"), region: area)
        precondition(other == .other)
        for digits in ["8", ""] {
            let result = try await Digit.read(fixture(digits), region: area)
            precondition(result != .seven)
        }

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
        await timeout.stop(.unavailable)
        await timeout.frame { fatalError("Read after timeout") }
        precondition(stops == 5 && reports.last == .unavailable)

        let noMatch = makeCheck()
        await noMatch.selected {}
        await noMatch.frame { .other }
        precondition(stops == 6 && reports.count == 9 && reports.last == .noMatch)
        print("Stream and frame scheduling checks passed.")
    }
}
