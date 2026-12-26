import Foundation

@MainActor
private final class FakeCounter: CounterControl {
    var displayedCount: Int?
    var changes = true
    var presses = 0

    func press() {
        presses += 1
        if changes, let count = displayedCount { displayedCount = count + 1 }
    }
}

@MainActor
func checkLocalControl() async {
    let counter = FakeCounter()
    let control = LocalControl()
    precondition(!control.active && control.result == .idle)
    control.stop()
    precondition(control.result == .idle)
    precondition(control.allowOnce(counter) == nil)
    precondition(!control.active && control.result == .unavailable)
    counter.displayedCount = 3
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
    counter.displayedCount = 6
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
    print("In-app control checks passed.")
}
