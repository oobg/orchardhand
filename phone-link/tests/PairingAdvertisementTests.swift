import Foundation

// Public, invented values. The Rust test verifies that the actual tag matches
// the responder. These checks cover the JSON boundary and DNS-SD encoding.
func checkPairingAdvertisement() {
    checkWiFiSelection()
    let id = "00000000-0000-3000-8000-000000000001"
    let service = "_remotepairing-pairable-host._tcp"
    let txt = ["identifier": id, "name": "orchardhand", "model": "Mac17,7",
               "flags": "1", "ver": "26", "minVer": "17", "authTag": "AQIDBAUG"]
    func record(_ values: [String: String], port: Int = 49153,
                type: String = "_remotepairing-pairable-host._tcp") -> Data? {
        let input: [String: Any] = ["instance": id, "service": type, "port": port, "txt": values]
        let json = try! JSONSerialization.data(withJSONObject: input)
        return try! JSONDecoder().decode(PairingAdvertisement.self, from: json).record()
    }
    precondition(record([:]) == nil)
    precondition(record(txt, port: 0) == nil)
    precondition(record(txt, type: service + ".local.") == nil)
    for key in txt.keys {
        var missing = txt
        missing[key] = nil
        precondition(record(missing) == nil)
    }
    var wrong = txt
    wrong["identifier"] = UUID().uuidString
    precondition(record(wrong) == nil)
    wrong = txt
    wrong["authTag"] = "AQI="
    precondition(record(wrong) == nil)

    var data = record(txt)![...]
    var entries: [String] = []
    while let length = data.popFirst() {
        precondition(length > 0 && data.count >= Int(length))
        entries.append(String(decoding: data.prefix(Int(length)), as: UTF8.self))
        data = data.dropFirst(Int(length))
    }
    precondition(entries.sorted() == txt.map { "\($0.key)=\($0.value)" }.sorted())
}

private func checkWiFiSelection() {
    var wifi = PairingWiFi()
    precondition(wifi.update(usable: false, indices: [4]) == .unavailable)
    precondition(wifi.update(usable: true, indices: []) == .unavailable)
    precondition(wifi.update(usable: true, indices: [0, -1, Int(UInt32.max)]) == .unavailable)

    // Follow system preference, not the lowest index or a hard-coded name.
    precondition(wifi.update(usable: true, indices: [0, 9, 4]) == .register(9))
    precondition(wifi.update(usable: true, indices: [4, 9]) == .keep)
    precondition(wifi.update(usable: true, indices: [4]) == .lost)

    var interrupted = PairingWiFi()
    precondition(interrupted.update(usable: true, indices: [4]) == .register(4))
    precondition(interrupted.update(usable: false, indices: [4]) == .lost)
}
