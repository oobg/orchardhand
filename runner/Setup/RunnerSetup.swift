import Network
import SwiftUI

@main
struct RunnerSetup: App {
    var body: some Scene {
        WindowGroup { SetupView() }
    }
}

private struct SetupView: View {
    @Environment(\.scenePhase) private var phase
    @State private var wifi: Bool?
    @State private var monitor: NWPathMonitor?
    @State private var check = ScreenCheck()

    private var supported: Bool {
        #if targetEnvironment(simulator)
        false
        #else
        UIDevice.current.userInterfaceIdiom == .phone
            && ProcessInfo.processInfo.operatingSystemVersion.majorVersion >= 27
        #endif
    }

    var body: some View {
        NavigationStack {
            Form {
                Section("On this iPhone alone") {
                    NavigationLink("Try one button in this app") { LocalTrial() }
                    Text("You can run a local action here. Controlling other apps needs a computer.")
                }

                Section("Computer setup") {
                    Text(supported ? "This iPhone meets the iOS 27 minimum."
                                   : "Use an iPhone running iOS 27 or later.")
                    Text("First pairing needs a computer. This app can’t start a runner by itself.")
                    Text("Model support is unknown. The iPhone 18 family isn’t supported yet.")
                }

                Section("Before pairing") {
                    switch wifi {
                    case nil: Text("Wi-Fi availability unknown.")
                    case true: Text("Wi-Fi is available. Network trust is unknown.")
                    case false: Text("No Wi-Fi path detected. Network trust is unknown.")
                    }
                    Text("Join the same Wi-Fi as your computer only if you trust the network.")
                    Text("Lock state unknown. Unlock your iPhone and keep it awake.")
                    Text("Developer Mode unknown. Check Settings → Privacy & Security → Developer Mode. If missing, start pairing from your computer. Enabling it reduces security and requires a restart and confirmation.")
                    Text("VPN status unknown. Switching VPNs can interrupt your current connection. This app never switches them. Stop here if you need to keep your VPN.")
                }

                Section("Pair with a computer") {
                    Text("Pairing unknown. Run ohand setup on a trusted computer. Approve only your own request. Enter your passcode and the computer’s code only on the iPhone.")
                    Text("Without a computer, stop here unless a local runner is already running.")
                }

                Section("Check an existing local runner") {
                    status
                    Text("Allow one local check of runner status and the visible screen text, including any private content. This app keeps no copy. Cancel to stop further checks. A request already sent can’t be recalled.")
                    Button("Allow one screen check") {
                        check.allowOnce(supported: supported && phase == .active)
                    }
                    .disabled(!supported || phase != .active || check.attempt != nil)
                }
            }
            .navigationTitle("iPhone setup")
            .sheet(item: Binding(get: { check.attempt }, set: { _ in check.dismiss() })) { current in
                NavigationStack {
                    Form {
                        Section("This screen’s marker") {
                            Text(current.marker).font(.headline.monospaced())
                        }
                        status
                    }
                    .navigationTitle("Local check")
                    .navigationBarTitleDisplayMode(.inline)
                    .toolbar {
                        Button(check.busy ? "Cancel" : "Done") {
                            check.dismiss()
                        }
                    }
                    .onAppear { check.appeared(current) }
                    .onChange(of: check.result) { _, end in
                        guard !check.busy, check.attempt?.id == current.id else { return }
                        UIAccessibility.post(notification: .announcement,
                                             argument: "\(end.connection). \(end.reading). \(end.next)")
                    }
                }
            }
            .onChange(of: phase, initial: true) { _, state in
                monitor?.cancel()
                monitor = nil
                wifi = nil
                guard state == .active else {
                    check.leave()
                    return
                }
                let pathMonitor = NWPathMonitor()
                pathMonitor.pathUpdateHandler = { [weak pathMonitor] path in
                    Task { @MainActor in
                        guard let pathMonitor, monitor === pathMonitor else { return }
                        wifi = path.status == .satisfied && path.usesInterfaceType(.wifi)
                    }
                }
                monitor = pathMonitor
                pathMonitor.start(queue: .main)
            }
        }
    }

    @ViewBuilder private var status: some View {
        Text("Connection: \(check.result.connection)")
        Text("Screen reading: \(check.result.reading)")
        Text(check.result.next)
    }
}
