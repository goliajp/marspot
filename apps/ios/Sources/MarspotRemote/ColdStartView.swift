import Observation
import SwiftUI

/// Keep one instance at the process root so changing scenes does not reauthenticate.
@MainActor
@Observable
public final class ColdStartClient {
    fileprivate enum State {
        case locked
        case connecting
        case failed(String)
        case open(RemoteSession)
    }

    fileprivate private(set) var state = State.locked
    private let connect: @MainActor () async throws -> RemoteSession

    /// Supply the integration that opens the routed relay call and authenticates it.
    public init(connect: @escaping @MainActor () async throws -> RemoteSession) {
        self.connect = connect
    }

    fileprivate func unlock() async {
        switch state {
        case .open, .connecting:
            return
        case .locked, .failed:
            state = .connecting
        }
        do {
            let session = try await connect()
            session.onClose = { [weak self, weak session] error in
                guard let self, let session, case .open(let current) = self.state, current === session else { return }
                self.state = error.map { .failed($0.localizedDescription) } ?? .locked
            }
            state = .open(session)
        } catch {
            state = .failed(error.localizedDescription)
        }
    }
}

/// A locked root presents no remote content before the studio accepts the device.
@MainActor
public struct ColdStartView<Content: View>: View {
    @Environment(\.scenePhase) private var scenePhase
    private let client: ColdStartClient
    private let content: (RemoteSession) -> Content

    public init(client: ColdStartClient, @ViewBuilder content: @escaping (RemoteSession) -> Content) {
        self.client = client
        self.content = content
    }

    public var body: some View {
        let inactive = scenePhase != .active
        Group {
            switch client.state {
            case .open(let session):
                content(session)
            case .locked, .connecting, .failed:
                locked
            }
        }
        .opacity(inactive ? 0 : 1)
        .accessibilityHidden(inactive)
        .overlay {
            if inactive {
                Color(uiColor: .systemBackground)
                    .ignoresSafeArea()
                    .accessibilityHidden(true)
            }
        }
    }

    private var locked: some View {
        VStack(spacing: 16) {
            Text("Marspot")
                .font(.title)
            switch client.state {
            case .connecting:
                ProgressView("Connecting")
            case .failed(let reason):
                Text(reason)
            case .locked, .open:
                EmptyView()
            }
            Button("Unlock") {
                Task { await client.unlock() }
            }
            .disabled(isConnecting)
        }
        .padding()
    }

    private var isConnecting: Bool {
        if case .connecting = client.state { return true }
        return false
    }
}
