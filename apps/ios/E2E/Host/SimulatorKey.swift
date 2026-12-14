#if targetEnvironment(simulator)
import CryptoKit
import Foundation
import LocalAuthentication
@testable import MarspotRemote

/// Stands in for `DeviceKey`, as the simulator refuses to make a key that
/// needs biometrics. Face ID is asked for by policy before an unprotected
/// key signs, through the same `DeviceKey.approved`, so the prompt and its
/// cancellation are the app's; that the key itself demands it is not shown.
struct SimulatorKey: DeviceSigner {
    let id: UUID
    private let key: P256.Signing.PrivateKey

    var publicKey: Data { key.publicKey.x963Representation }

    func sign(_ challenge: Data) async throws -> Data {
        let context = LAContext()
        context.localizedFallbackTitle = ""
        return try await DeviceKey.approved(by: context) { context in
            let answered = DispatchSemaphore(value: 0)
            nonisolated(unsafe) var refusal: Error?
            context.evaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, localizedReason: "Unlock Marspot") {
                refusal = $1
                answered.signal()
            }
            answered.wait()
            if let refusal { throw refusal }
            return try key.signature(for: challenge).rawRepresentation
        }
    }

    fileprivate static func create() -> Self {
        let made = Self(id: UUID(), key: P256.Signing.PrivateKey())
        UserDefaults.standard.set(made.key.rawRepresentation, forKey: made.id.uuidString)
        return made
    }

    fileprivate static func load(_ id: UUID) throws -> Self {
        guard let kept = UserDefaults.standard.data(forKey: id.uuidString) else { throw CocoaError(.fileNoSuchFile) }
        return Self(id: id, key: try P256.Signing.PrivateKey(rawRepresentation: kept))
    }
}

extension DeviceKeys {
    static let simulator = DeviceKeys(
        create: { SimulatorKey.create() },
        load: { try SimulatorKey.load($0) },
        remove: { UserDefaults.standard.removeObject(forKey: $0.uuidString) }
    )
}
#endif
