import SwiftUI
import UIKit

/// The app's root: the pairing form until a studio is paired, then the
/// connection's state, unlock and forget. A cold start with a paired studio
/// connects once on its own. Remote content is hidden while the scene is
/// inactive.
@MainActor
public struct RemoteRootView<Access: StudioAccess, Content: View>: View {
    @Environment(\.scenePhase) private var scenePhase
    @State private var code = ""
    @State private var coldStarted = false
    private let controller: RemoteController<Access>
    private let content: () -> Content

    public init(controller: RemoteController<Access>, @ViewBuilder content: @escaping () -> Content) {
        self.controller = controller
        self.content = content
    }

    public var body: some View {
        let inactive = scenePhase != .active
        VStack(spacing: 16) {
            Text("Marspot").font(.title)
            if isWorking { ProgressView() }
            Text(phaseText)
                .multilineTextAlignment(.center)
                .accessibilityIdentifier("phase")
            if controller.studio == nil {
                pairingForm
            } else {
                switch controller.phase {
                case .locked, .failed:
                    Button("Unlock") { Task { await controller.unlock() } }
                    Button("Forget this Mac", role: .destructive) { controller.forget() }
                case .connected:
                    content()
                default:
                    EmptyView()
                }
            }
        }
        .padding()
        .opacity(inactive ? 0 : 1)
        .accessibilityHidden(inactive)
        .task {
            guard !coldStarted else { return }
            coldStarted = true
            if controller.phase == .locked { await controller.unlock() }
        }
    }

    private var pairingForm: some View {
        VStack(spacing: 12) {
            TextField("Pairing code", text: $code)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .textFieldStyle(.roundedBorder)
                .accessibilityIdentifier("pairing-code")
            HStack {
                Button("Paste") { code = UIPasteboard.general.string ?? code }
                Button("Pair") { Task { await controller.pair(code: code) } }
                    .disabled(isWorking || code.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
        }
    }

    private var isWorking: Bool {
        switch controller.phase {
        case .pairing, .connecting, .reconnecting, .waiting: true
        default: false
        }
    }

    private var phaseText: String {
        switch controller.phase {
        case .unpaired: "Make a pairing code in Marspot on your Mac, then paste it here"
        case .pairing: "Pairing with your Mac…"
        case .locked: "Locked"
        case .connecting: "Connecting to your Mac…"
        case .connected: "Connected to your Mac, \(controller.messages) messages received"
        case .reconnecting: "Reconnecting to your Mac…"
        case .waiting(_, let delay, let reason): "\(reason). Trying again in \((delay + 999) / 1000) s"
        case .failed(let reason): reason
        }
    }
}
