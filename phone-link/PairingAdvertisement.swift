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

/// NWPath lists interfaces in preference order. Stay on the Wi-Fi interface
/// chosen for this attempt, even if the path later offers another one.
struct PairingWiFi {
    enum Action: Equatable {
        case register(UInt32), keep, unavailable, lost
    }

    private var index: UInt32?

    mutating func update(usable: Bool, indices: [Int]) -> Action {
        if let index {
            return usable && indices.contains(Int(index)) ? .keep : .lost
        }
        // DNS-SD uses zero for all interfaces and negative values cast to
        // UInt32 for special scopes such as LocalOnly.
        guard usable, let first = indices.first(where: { $0 > 0 && $0 <= Int(Int32.max) }) else {
            return .unavailable
        }
        index = UInt32(first)
        return .register(UInt32(first))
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
    enum End {
        case unavailable, wifiLost, registrationFailed(Int32), withdrawn, expired, stopped
    }

    private let monitor = NWPathMonitor(requiredInterfaceType: .wifi)
    private var wifi = PairingWiFi()
    private var service: DNSServiceRef?
    private var background = UIBackgroundTaskIdentifier.invalid
    private var deadline: Task<Void, Never>?
    private var registered: (() -> Void)?
    private var ended: ((End) -> Void)?
    private var started = false

    func start(_ ad: PairingAdvertisement,
               ready: @escaping () -> Void, didStop: @escaping (End) -> Void) {
        guard !started else { didStop(.unavailable); return }
        started = true
        registered = ready
        ended = didStop
        guard UIApplication.shared.applicationState == .active,
              let data = ad.record() else { finish(.unavailable); return }

        // Request time in the foreground, before directing the owner to Settings.
        // The system can expire this assertion before our own deadline.
        background = UIApplication.shared.beginBackgroundTask(withName: "Finish pairing") { [weak self] in
            self?.finish(.expired)
        }
        guard background != .invalid else { finish(.unavailable); return }

        // Retain the callback target until the main queue deallocates the service.
        deadline = Task { [self] in
            do { try await Task.sleep(for: .seconds(120)) } catch { return }
            finish(.expired)
        }
        monitor.pathUpdateHandler = { [weak self] path in
            let usable = path.status == .satisfied && path.usesInterfaceType(.wifi)
            let indices = path.availableInterfaces.filter { $0.type == .wifi }.map(\.index)
            MainActor.assumeIsolated {
                guard let self, self.ended != nil else { return }
                switch self.wifi.update(usable: usable, indices: indices) {
                case .register(let index): self.register(ad, data: data, index: index)
                case .keep: break
                case .unavailable: self.finish(.unavailable)
                case .lost: self.finish(.wifiLost)
                }
            }
        }
        monitor.start(queue: .main)
    }

    private func register(_ ad: PairingAdvertisement, data: Data, index: UInt32) {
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
        ready()
    }

    func stop() { finish(.stopped) }

    private func finish(_ reason: End) {
        guard let didStop = ended else { return }
        ended = nil
        registered = nil
        monitor.cancel()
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
