// Exercise the phone screen with in-memory runner replies. No listener or device.
import Foundation

@main
struct CheckTests {
    static func main() async {
        let ready = #"{"value":{"ready":true}}"#
        let marker = #"{"value":{"children":[{"label":"Check 01234567","isVisible":"1"}]}}"#
        func expect(_ expected: Check, status: String? = ready, screen: String? = nil) async {
            var requests = [LocalRunner.Request]()
            var reportedReady = false
            let result = await LocalRunner.check(marker: "Check 01234567") { request in
                requests.append(request)
                let reply = request == .status ? status : screen
                guard let reply else { throw URLError(.timedOut) }
                return Data(reply.utf8)
            } ready: {
                reportedReady = true
            }
            precondition(result == expected)
            let canRead = expected == .unreadable || expected == .readMarker
            precondition(requests == (canRead ? [.status, .screen] : [.status]))
            precondition(reportedReady == canRead)
        }

        precondition(LocalRunner.Request.status.url.absoluteString == "http://127.0.0.1:8100/status")
        precondition(LocalRunner.Request.screen.url.absoluteString == "http://127.0.0.1:8100/source?format=json")
        await expect(.noReply, status: nil)
        await expect(.noReply, status: "bad JSON")
        await expect(.noReply, status: #"{"value":{"ready":1}}"#)
        await expect(.noReply, status: #"{"value":{"ready":true,"error":"failed"}}"#)
        await expect(.notReady, status: #"{"value":{"ready":false}}"#)
        await expect(.unreadable)
        await expect(.unreadable, screen: "{}")
        await expect(.unreadable, screen: #"{"value":{"label":"Check 01234567","isVisible":false}}"#)
        await expect(.unreadable, screen: #"{"value":{"label":"Check old","isVisible":true}}"#)
        await expect(.unreadable, screen: #"{"value":{"label":"Check 01234567","isVisible":true,"error":"failed"}}"#)
        await expect(.readMarker, screen: marker)
        await expect(.readMarker, screen: #"{"value":{"label":"Check 01234567","isVisible":true}}"#)
        let check = ScreenCheck()
        check.allowOnce(supported: false)
        precondition(check.attempt == nil && check.result == .idle)
        precondition(check.appeared(.init(), get: { _ in fatalError() }) == nil)
        check.allowOnce(supported: true)
        let first = check.attempt!
        let firstTask = check.appeared(first) { request in
            precondition(request == .status)
            check.dismiss()
            return Data(ready.utf8)
        }!
        precondition(check.appeared(first, get: { _ in fatalError() }) == nil)
        await firstTask.value
        precondition(check.attempt == nil && check.result == .cancelled)
        check.allowOnce(supported: true)
        let second = check.attempt!
        precondition(check.appeared(first, get: { _ in fatalError() }) == nil)
        await check.appeared(second) { request in
            if request == .status { return Data(ready.utf8) }
            precondition(check.result == .reading)
            check.leave()
            check.allowOnce(supported: true)
            return Data(marker.replacingOccurrences(of: "Check 01234567", with: second.marker).utf8)
        }!.value
        precondition(check.attempt?.id != second.id && check.result == .connecting)
        check.leave()
        precondition(check.attempt == nil && check.result == .idle)
        print("Local runner checks passed.")
        await checkLocalControl()
    }
}
