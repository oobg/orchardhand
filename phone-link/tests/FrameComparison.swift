// Synthetic events only. The one-frame capture never supplies this model.
// Every event has a sequence number, including permission and stop changes.
private struct Reader {
    enum Event {
        case visible(regionVersion: Int, clockVersion: Int)
        case rotated, covered, revoked, stopped, missingAuthority
    }

    let skipUnchanged: Bool
    let keepNewest: Bool
    var observed = 0
    var reads = 0
    private var next = 1
    private var stopped = false
    private var version: Int?
    private var pending: [Int] = []
    private var reading: Int?
    private(set) var accepted: [Int] = []

    init(skipUnchanged: Bool, keepNewest: Bool) {
        self.skipUnchanged = skipUnchanged
        self.keepNewest = keepNewest
    }

    mutating func receive(_ sequence: Int, _ event: Event) {
        guard !stopped else { return }
        guard sequence == next, case let .visible(region, _) = event else {
            // No evidence survives a gap or change of context. Never restart.
            stopped = true
            pending.removeAll()
            reading = nil
            return
        }
        observed += 1
        next += 1
        if skipUnchanged && version == region { return }
        version = region
        if keepNewest { pending.removeAll() }
        pending.append(sequence)
        begin()
    }

    private mutating func begin() {
        guard reading == nil, !pending.isEmpty else { return }
        reading = pending.removeFirst()
        reads += 1
    }

    mutating func finish(_ sequence: Int) {
        guard sequence == reading else { return }
        reading = nil
        if pending.isEmpty { accepted.append(sequence) }
        begin()
    }
}

func compareFrames() {
    for skip in [false, true] {
        for newest in [false, true] {
            func reader() -> Reader { Reader(skipUnchanged: skip, keepNewest: newest) }
            var still = reader()
            for n in 1...4 {
                still.receive(n, .visible(regionVersion: n == 4 ? 2 : 1, clockVersion: n / 3))
                still.finish(n)
            }
            precondition(still.observed == 4 && still.reads == (skip ? 2 : 4))
            precondition(still.accepted.last == 4)

            var delayed = reader()
            for n in 1...4 { delayed.receive(n, .visible(regionVersion: n, clockVersion: 1)) }
            for n in 1...4 { delayed.finish(n) }
            precondition(delayed.observed == 4 && delayed.reads == (newest ? 2 : 4))
            precondition(delayed.accepted == [4])

            for event in [Reader.Event.rotated, .covered, .revoked, .stopped, .missingAuthority] {
                var blocked = reader()
                blocked.receive(1, .visible(regionVersion: 1, clockVersion: 1))
                blocked.receive(2, .visible(regionVersion: 2, clockVersion: 1))
                blocked.receive(3, event)
                blocked.receive(4, .visible(regionVersion: 2, clockVersion: 1))
                blocked.receive(2, .visible(regionVersion: 1, clockVersion: 1))
                for n in 1...4 { blocked.finish(n) }
                precondition(blocked.reads == 1 && blocked.accepted.isEmpty)
            }

            // Missing stop or permission update, then an older frame arrives.
            var gap = reader()
            for n in [1, 3, 2] { gap.receive(n, .visible(regionVersion: 1, clockVersion: 1)) }
            gap.finish(1)
            precondition(gap.reads == 1 && gap.accepted.isEmpty)
        }
    }
}
