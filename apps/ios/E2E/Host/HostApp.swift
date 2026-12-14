import SwiftUI
#if targetEnvironment(simulator)
@testable import MarspotRemote
#else
import MarspotRemote
#endif

/// The smallest app around the package, as its README describes one. In a
/// simulator the device key is a `SimulatorKey`; nothing else differs.
/// With `MARSPOT_E2E_FORGET_AFTER` set it forgets the Mac that many seconds
/// after launch, as something other than the person ending the prompt.
@main
struct HostApp: App {
    @State private var controller = RemoteController(access: access(), store: DefaultsStudioStore())

    var body: some Scene {
        WindowGroup {
            RemoteRootView(controller: controller) { Text("Content") }
                .task {
                    let after = ProcessInfo.processInfo.environment["MARSPOT_E2E_FORGET_AFTER"]
                    guard let seconds = after.flatMap(Double.init) else { return }
                    try? await Task.sleep(for: .seconds(seconds))
                    await controller.stopAndForget()
                }
        }
    }

    @MainActor
    private static func access() -> SessionAccess {
        #if targetEnvironment(simulator)
        SessionAccess(keys: .simulator) { try await RelayLink.open($0) }
        #else
        SessionAccess()
        #endif
    }
}
