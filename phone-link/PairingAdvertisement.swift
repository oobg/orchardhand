import Foundation

/// Only the public JSON from pair::on_phone::Offer::advertisement().
struct PairingAdvertisement: Decodable {
    let instance: String
    let service: String
    let port: UInt16
    let txt: [String: String]

    /// DNS-SD uses length-prefixed byte strings, not JSON or a C string.
    func record() -> Data? {
        guard port != 0, service == "_remotepairing-pairable-host._tcp",
              UUID(uuidString: instance) != nil, txt["identifier"] == instance,
              txt.count == 7, txt["name"] == "orchardhand", txt["model"] == "Mac17,7",
              txt["flags"] == "1", txt["ver"] == "26", txt["minVer"] == "17",
              let tag = txt["authTag"], Data(base64Encoded: tag)?.count == 6 else { return nil }
        var data = Data()
        for key in txt.keys.sorted() {
            let bytes = "\(key)=\(txt[key]!)".utf8
            guard let size = UInt8(exactly: bytes.count) else { return nil }
            data.append(size)
            data.append(contentsOf: bytes)
        }
        return data
    }
}

#if os(iOS)
import Network
import UIKit
import dnssd

/// One explicit, time-limited attempt. Retain independently of the active view.
/// The owner cancels the Rust future (or drops the unused offer) in didStop.
@MainActor
final class PairingPublisher {
    enum Scope {
        case localOnly
        case wifi(NWPath)

        var index: UInt32? {
            switch self {
            case .localOnly: return kDNSServiceInterfaceIndexLocalOnly
            case .wifi(let path):
                let wifi = path.availableInterfaces.filter { $0.type == .wifi }
                guard path.status == .satisfied, path.usesInterfaceType(.wifi),
                      wifi.count == 1, let first = wifi.first, first.index > 0 else { return nil }
                return UInt32(exactly: first.index)
            }
        }
    }

    enum End {
        case unavailable, registrationFailed(Int32), withdrawn, expired, stopped
    }

    private var service: DNSServiceRef?
    private var background = UIBackgroundTaskIdentifier.invalid
    private var deadline: Task<Void, Never>?
    private var registered: (() -> Void)?
    private var ended: ((End) -> Void)?
    private var started = false

    func start(_ ad: PairingAdvertisement, on scope: Scope,
               ready: @escaping () -> Void, didStop: @escaping (End) -> Void) {
        guard !started else { didStop(.unavailable); return }
        started = true
        registered = ready
        ended = didStop
        guard UIApplication.shared.applicationState == .active,
              let index = scope.index, let data = ad.record() else { finish(.unavailable); return }

        // Retain the callback target until the main queue deallocates the service.
        deadline = Task { [self] in
            do { try await Task.sleep(for: .seconds(120)) } catch { return }
            finish(.expired)
        }
        let context = Unmanaged.passUnretained(self).toOpaque()
        var ref: DNSServiceRef?
        let error = data.withUnsafeBytes { bytes in
            DNSServiceRegister(&ref, kDNSServiceFlagsNoAutoRename, index, ad.instance,
                               ad.service, "local.", nil, ad.port.bigEndian,
                               UInt16(bytes.count), bytes.baseAddress, { _, flags, result, _, _, _, raw in
                guard let raw else { return }
                let owner = Unmanaged<PairingPublisher>.fromOpaque(raw).takeUnretainedValue()
                MainActor.assumeIsolated { owner.changed(flags, result) }
            }, context)
        }
        guard error == 0, let ref else { finish(.registrationFailed(error)); return }
        service = ref
        let scheduled = DNSServiceSetDispatchQueue(ref, .main)
        if scheduled != 0 { finish(.registrationFailed(scheduled)) }
    }

    private func changed(_ flags: DNSServiceFlags, _ result: DNSServiceErrorType) {
        guard service != nil else { return }
        guard result == 0 else { finish(.registrationFailed(result)); return }
        guard flags & kDNSServiceFlagsAdd != 0 else { finish(.withdrawn); return }
        guard let ready = registered else { return }
        registered = nil
        background = UIApplication.shared.beginBackgroundTask(withName: "Finish pairing") { [weak self] in
            self?.finish(.expired)
        }
        guard background != .invalid else { finish(.unavailable); return }
        ready()
    }

    func stop() { finish(.stopped) }

    private func finish(_ reason: End) {
        guard let didStop = ended else { return }
        ended = nil
        registered = nil
        if let service { DNSServiceRefDeallocate(service) }
        service = nil
        deadline?.cancel()
        deadline = nil
        didStop(reason)
        if background != .invalid {
            UIApplication.shared.endBackgroundTask(background)
            background = .invalid
        }
    }
}
#endif
