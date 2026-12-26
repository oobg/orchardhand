import CoreGraphics
import Foundation

@MainActor
private final class FakeCounter: CounterControl {
    var value: Int?
    var foreground = true
    var viewport = CGRect(x: 0, y: 0, width: 200, height: 300)
    var cover = CGRect.null
    let label = CGRect(x: 10, y: 40, width: 180, height: 45)
    let button = CGRect(x: 10, y: 100, width: 180, height: 45)

    var displayedCount: Int? {
        guard foreground, [label, button].allSatisfy({ frame in
            exposed(frame, within: viewport) { !cover.contains($0) }
        }) else { return nil }
        return value
    }
    var changes = true
    var presses = 0

    func press() {
        presses += 1
        if changes, let count = displayedCount { value = count + 1 }
    }
}

@MainActor
func checkLocalControl() async {
    let counter = FakeCounter()
    for device in [
        PhoneSupport(iPhone: true, majorVersion: 26, simulator: false),
        PhoneSupport(iPhone: false, majorVersion: 27, simulator: false),
        PhoneSupport(iPhone: true, majorVersion: 27, simulator: true)
    ] {
        counter.value = 0
        let blocked = LocalControl(supported: device.supported)
        precondition(blocked.allowOnce(counter, wait: {}) == nil)
        let check = ScreenCheck()
        check.allowOnce(supported: device.supported)
        precondition(check.attempt == nil && counter.presses == 0 && !blocked.active)
    }

    let phone = PhoneSupport(iPhone: true, majorVersion: 27, simulator: false)
    let control = LocalControl(supported: phone.supported)
    counter.value = nil
    precondition(!control.active && control.result == .idle)
    control.stop()
    precondition(control.result == .idle)
    precondition(control.allowOnce(counter) == nil)
    precondition(!control.active && control.result == .unavailable)
    counter.value = 3
    let first = control.allowOnce(counter, wait: {})!
    precondition(control.active && control.result == .pending(3))
    precondition(control.allowOnce(counter, wait: {}) == nil)
    await first.value
    precondition(control.result == .verified(3, 4) && counter.presses == 1)
    precondition(control.allowOnce(counter, wait: {}) == nil)
    control.stop()
    precondition(!control.active && control.result == .verified(3, 4))

    counter.changes = false
    await control.allowOnce(counter, wait: {})!.value
    precondition(control.result == .unconfirmed && counter.presses == 2)
    control.stop()

    let changed = control.allowOnce(counter, wait: {})!
    counter.value = 6
    await changed.value
    precondition(control.result == .changed && counter.presses == 2)
    control.stop()

    // Simulate a timer that fires after Stop, even though it was cancelled.
    counter.changes = true
    let old = control.allowOnce(counter, wait: {})!
    control.stop()
    precondition(!control.active && control.result == .cancelled)
    let fresh = control.allowOnce(counter, wait: {})!
    await old.value
    await fresh.value
    precondition(counter.presses == 3 && control.result == .verified(6, 7))
    control.stop()
    func interrupted(_ change: @escaping @MainActor (FakeCounter) -> Void) async {
        let target = FakeCounter()
        target.value = 0
        let task = control.allowOnce(target) { change(target) }!
        await task.value
        precondition(target.presses == 0 && control.result == .changed)
        control.stop()
    }
    await interrupted { $0.cover = CGRect(x: 0, y: 0, width: 200, height: 50) }
    await interrupted { $0.cover = $0.button }
    await interrupted { $0.viewport.size.height = $0.button.maxY - 1 }
    await interrupted { $0.viewport.origin.y = $0.label.minY + 1 }
    await interrupted { $0.foreground = false }
    let background = control.allowOnce(counter) { control.stop() }!
    await background.value
    precondition(!control.active && control.result == .cancelled && counter.presses == 3)
    print("In-app control checks passed.")
}
