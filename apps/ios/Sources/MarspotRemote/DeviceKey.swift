import CryptoKit
import Foundation
import LocalAuthentication
import Security

/// What a handshake needs of the device: its ID and its P-256 signing key.
protocol DeviceSigner: Sendable {
    var id: UUID { get }
    var publicKey: Data { get }
    /// The fixed-width `r || s` signature over `challenge`.
    func sign(_ challenge: Data) async throws -> Data
}

/// Where device keys are made and kept. The simulator refuses keys that
/// need biometrics, so a test there supplies its own.
struct DeviceKeys: Sendable {
    var create: @Sendable () throws -> any DeviceSigner
    var load: @Sendable (UUID) throws -> any DeviceSigner
    var remove: @Sendable (UUID) throws -> Void

    static let secureEnclave = DeviceKeys(
        create: { try DeviceKey.create() },
        load: { try DeviceKey.load(id: $0) },
        remove: { try DeviceKey.remove(id: $0) }
    )
}

/// A paired device's stable ID and its Secure Enclave signing key.
public struct DeviceKey: DeviceSigner {
    public let id: UUID
    public let publicKey: Data
    private let sealedKey: Data

    /// Call during pairing. A new ID always gets its own Keychain entry.
    public static func create() throws -> Self {
        var error: Unmanaged<CFError>?
        guard let access = SecAccessControlCreateWithFlags(
            nil, kSecAttrAccessibleWhenPasscodeSetThisDeviceOnly,
            [.privateKeyUsage, .biometryCurrentSet], &error
        ) else {
            if let error { throw error.takeRetainedValue() }
            throw DeviceKeyError.accessControl
        }

        let key = try SecureEnclave.P256.Signing.PrivateKey(
            compactRepresentable: false, accessControl: access
        )
        let device = Self(id: UUID(), key: key)
        var item = query(id: device.id)
        item[kSecAttrAccessible as String] = kSecAttrAccessibleWhenPasscodeSetThisDeviceOnly
        item[kSecValueData as String] = device.sealedKey
        let status = SecItemAdd(item as CFDictionary, nil)
        guard status == errSecSuccess else { throw DeviceKeyError.keychain(status) }
        return device
    }

    /// Load the key previously registered with the studio under this ID.
    public static func load(id: UUID) throws -> Self {
        var item = query(id: id)
        item[kSecReturnData as String] = true
        var result: CFTypeRef?
        let status = SecItemCopyMatching(item as CFDictionary, &result)
        guard status == errSecSuccess else { throw DeviceKeyError.keychain(status) }
        guard let sealedKey = result as? Data else { throw DeviceKeyError.keychainData }

        let context = LAContext()
        context.interactionNotAllowed = true
        defer { context.invalidate() }
        let key = try SecureEnclave.P256.Signing.PrivateKey(
            dataRepresentation: sealedKey, authenticationContext: context
        )
        return Self(id: id, key: key)
    }

    /// Remove this key after unpairing or abandoning enrollment.
    public static func remove(id: UUID) throws {
        let status = SecItemDelete(query(id: id) as CFDictionary)
        guard status == errSecSuccess || status == errSecItemNotFound else {
            throw DeviceKeyError.keychain(status)
        }
    }

    func sign(_ challenge: Data) async throws -> Data {
        let context = LAContext()
        context.localizedReason = String(localized: "Unlock Marspot")
        context.localizedFallbackTitle = ""
        context.touchIDAuthenticationAllowableReuseDuration = 0
        return try await Self.approved(by: context) { context in
            let key = try SecureEnclave.P256.Signing.PrivateKey(
                dataRepresentation: sealedKey, authenticationContext: context
            )
            // the message overload hashes the challenge with SHA-256 and
            // rawRepresentation encodes the required fixed-width r || s
            return try key.signature(for: challenge).rawRepresentation
        }
    }

    /// Run `sign` off the caller's actor, as the Secure Enclave can block on
    /// the biometric prompt. Cancelling invalidates `context`, which
    /// dismisses the prompt.
    static func approved(
        by context: LAContext,
        _ sign: @escaping @Sendable (LAContext) throws -> Data
    ) async throws -> Data {
        // invalidating a context from another thread is how its prompt is ended
        nonisolated(unsafe) let context = context
        let signing = Task.detached {
            defer { context.invalidate() }
            try Task.checkCancellation()
            return try sign(context)
        }
        let signature = await withTaskCancellationHandler {
            await signing.result
        } onCancel: {
            signing.cancel()
            context.invalidate()
        }
        try Task.checkCancellation()
        return try signature.get()
    }

    private init(id: UUID, key: SecureEnclave.P256.Signing.PrivateKey) {
        self.id = id
        // the Secure Enclave wraps the key and binds it to this device
        sealedKey = key.dataRepresentation
        publicKey = key.publicKey.x963Representation
    }

    private static func query(id: UUID) -> [String: Any] {
        [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: "com.marspot.remote-device",
            kSecAttrAccount as String: id.uuidString,
        ]
    }
}

private enum DeviceKeyError: LocalizedError {
    case accessControl
    case keychain(OSStatus)
    case keychainData

    var errorDescription: String? {
        switch self {
        case .accessControl:
            "Marspot could not configure biometric access to the device key"
        case .keychain(let status):
            "Marspot could not access the device key in Keychain (\(status))"
        case .keychainData:
            "Keychain returned an invalid Marspot device key"
        }
    }
}
