#if canImport(ScreenCaptureKit)
@preconcurrency import ScreenCaptureKit
import CoreImage

/// A single-use, exclusive client of the system picker. Retain until report.
@available(iOS 27, macOS 14, *)
@MainActor
final class DisplayProbe: NSObject, SCContentSharingPickerObserver, SCStreamDelegate, SCStreamOutput {
    private let region: CGRect
    private let report: (FrameCheck.Result) -> Void
    // Retain the stream for cleanup even if the caller releases the probe
    // on a timeout. A late start can still require a second stop.
    private final class Source {
        var stream: SCStream?
    }
    private let source = Source()
    private var presented = false
    private var ownsPicker = false
    private lazy var check = FrameCheck(endStream: { [source] in
        guard let stream = source.stream else { throw CocoaError(.coderInvalidValue) }
        try await stream.stopCapture()
    }, report: { [weak self] result in
        guard let self else { return }
        if ownsPicker {
            let picker = SCContentSharingPicker.shared
            picker.remove(self)
            picker.isActive = false
        }
        try? source.stream?.removeStreamOutput(self, type: .screen)
        if result != .stopUnconfirmed { source.stream = nil }
        report(result)
    })

    init(region: CGRect, report: @escaping (FrameCheck.Result) -> Void) {
        self.region = region
        self.report = report
    }

    func present() {
        guard !presented else { return }
        presented = true
        let picker = SCContentSharingPicker.shared
        guard !picker.isActive else {
            Task { await check.fail() }
            return
        }
        ownsPicker = true
        picker.add(self)
        picker.isActive = true
        picker.present()
    }

    func stop() async {
        guard presented else { return }
        await check.stop()
    }

    nonisolated func contentSharingPicker(_ picker: SCContentSharingPicker,
                                          didUpdateWith filter: SCContentFilter, for stream: SCStream?) {
        guard stream == nil else {
            Task { await check.fail() }
            return
        }
        // Hand a new stream to the main actor. No other code uses it here.
        let capture = SCStream(filter: filter, configuration: SCStreamConfiguration(), delegate: self)
        Task { @MainActor in
            await check.selected {
                self.source.stream = capture
                try capture.addStreamOutput(self, type: .screen, sampleHandlerQueue: .main)
                try await capture.startCapture()
            }
        }
    }

    nonisolated func contentSharingPicker(_ picker: SCContentSharingPicker, didCancelFor stream: SCStream?) {
        Task { await stop() }
    }

    nonisolated func contentSharingPickerStartDidFailWithError(_ error: Error) {
        Task { await check.fail() }
    }

    nonisolated func stream(_ stream: SCStream, didStopWithError error: Error) {
        Task { await check.fail() }
    }

    nonisolated func stream(_ stream: SCStream, didOutputSampleBuffer sample: CMSampleBuffer,
                            of type: SCStreamOutputType) {
        guard type == .screen else { return }
        guard let info = CMSampleBufferGetSampleAttachmentsArray(sample, createIfNecessary: false)
                as? [[SCStreamFrameInfo: Any]],
              let status = info.first?[.status] as? Int,
              let state = SCFrameStatus(rawValue: status) else {
            Task { await check.fail() }
            return
        }
        if state == .started || state == .idle { return }
        guard state == .complete, sample.isValid, sample.dataReadiness == .ready,
              let buffer = sample.imageBuffer else {
            Task { await check.interrupted() }
            return
        }
        let image = CIImage(cvPixelBuffer: buffer)
        Task { @MainActor in
            await check.frame { try await Digit.read(image, region: region) }
        }
    }
}
#endif
