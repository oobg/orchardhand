import SwiftUI

// Both a finger and the local session use the button's primary action.
// Read the label back from UIKit, independently of the requested change.
private final class Counter: UIStackView, CounterControl {
    private let label = UILabel()
    private let button = UIButton(type: .system)

    init() {
        super.init(frame: .zero)
        axis = .vertical
        spacing = 8
        label.font = .preferredFont(forTextStyle: .largeTitle)
        label.adjustsFontForContentSizeCategory = true
        label.textAlignment = .center
        label.text = "0"
        label.accessibilityLabel = "Count"
        label.accessibilityValue = label.text
        button.configuration = .tinted()
        button.configuration?.title = "Add one"
        button.addAction(UIAction { [weak self] _ in
            guard let self, let count = displayedCount, count < Int.max else { return }
            label.text = String(count + 1)
            label.accessibilityValue = label.text
        }, for: .primaryActionTriggered)
        addArrangedSubview(label)
        addArrangedSubview(button)
    }

    required init(coder: NSCoder) { fatalError("Use init()") }

    var displayedCount: Int? {
        guard let window, window.windowScene?.activationState == .foregroundActive,
              !isHidden, button.isEnabled, let text = label.text,
              window.bounds.contains(label.convert(label.bounds, to: window)),
              window.bounds.contains(button.convert(button.bounds, to: window)) else { return nil }
        return Int(text)
    }

    func press() {
        button.sendActions(for: .primaryActionTriggered)
    }
}

private struct CounterView: UIViewRepresentable {
    let counter: Counter
    func makeUIView(context: Context) -> Counter { counter }
    func updateUIView(_ uiView: Counter, context: Context) {}
}

struct LocalTrial: View {
    @Environment(\.scenePhase) private var phase
    @State private var counter = Counter()
    @State private var control = LocalControl()

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 20) {
                Text("Only this app’s counter can change. No computer, network, pairing or screen capture is needed.")
                CounterView(counter: counter)
                    .fixedSize(horizontal: false, vertical: true)
                Text(control.result.message)
                Text("Allow this app to press Add one in three seconds and read the count again. Stop cancels a pending press. It can’t undo a press.")
                Button("Allow one press") { control.allowOnce(counter) }
                    .buttonStyle(.borderedProminent)
                    .disabled(control.active || phase != .active)
                Text(control.active ? "Local session open. Stop to close it."
                                    : "No local session. No other apps are connected here.")
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding()
        }
        .navigationTitle("Try one button")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            Button("Stop") { control.stop() }
                .disabled(!control.active)
                .accessibilityLabel("Stop this app’s local session")
        }
        .onChange(of: control.result) { _, result in
            UIAccessibility.post(notification: .announcement, argument: result.message)
        }
        .onChange(of: phase) { _, state in
            if state != .active { control.stop() }
        }
        .onDisappear { control.stop() }
    }
}
