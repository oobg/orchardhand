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
        label.isUserInteractionEnabled = true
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

    private func visible(_ view: UIView, in window: UIWindow) -> Bool {
        let frame = view.convert(view.bounds, to: window)
        var area = window.safeAreaLayoutGuide.layoutFrame
        var ancestor: UIView? = view
        while let current = ancestor {
            guard !current.isHidden, current.alpha == 1 else { return false }
            if let scroll = current as? UIScrollView {
                guard !scroll.isDragging, !scroll.isDecelerating else { return false }
                let viewport = scroll.bounds.inset(by: scroll.adjustedContentInset)
                area = area.intersection(scroll.convert(viewport, to: window))
            } else if current.clipsToBounds {
                area = area.intersection(current.convert(current.bounds, to: window))
            }
            ancestor = current.superview
        }
        return exposed(frame, within: area) { point in
            guard let target = window.hitTest(point, with: nil) else { return false }
            return target === view || target.isDescendant(of: view)
        }
    }

    var displayedCount: Int? {
        guard PhoneSupport.current.supported, let window, window.isKeyWindow,
              window.windowScene?.activationState == .foregroundActive,
              button.isEnabled, let text = label.text,
              visible(label, in: window), visible(button, in: window) else { return nil }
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
    @State private var control = LocalControl(supported: PhoneSupport.current.supported)

    var body: some View {
        VStack {
            // Keep both the number and the button out of the scrolling instructions.
            CounterView(counter: counter)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.horizontal)
            ScrollView {
                VStack(alignment: .leading, spacing: 20) {
                    Text(control.result.message)
                    Text("Only this app’s counter can change. No computer, network, pairing or screen capture is needed.")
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
