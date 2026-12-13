import CryptoKit
import Foundation
import Security

/// One routed relay call whose messages are delivered in order. The carrier
/// handles grpcx framing, relay control messages, and network cancellation.
@MainActor
public protocol RemoteLink: AnyObject {
    func send(_ message: Data) async throws
    func next() async throws -> Data
    func close()
}

public enum RemoteFeed: Sendable {
    case panes
    case conversation(sessionID: String)

    func wireSession() throws -> String {
        switch self {
        case .panes:
            return ""
        case .conversation(let sessionID):
            guard !sessionID.isEmpty else { throw RemoteError.emptySessionID }
            return sessionID
        }
    }
}

public struct RemoteCursor: Sendable {
    public let epoch: UInt64
    public let revision: UInt64

    public init(epoch: UInt64, revision: UInt64) {
        self.epoch = epoch
        self.revision = revision
    }
}

/// An authenticated information-sync connection. The caller owns one
/// receive loop and serializes outgoing subscription changes.
@MainActor
public final class RemoteSession {
    private let core: NativeCore
    private let link: any RemoteLink
    private var isClosed = false
    var onClose: ((Error?) -> Void)?

    private init(core: NativeCore, link: any RemoteLink) {
        self.core = core
        self.link = link
    }

    /// Verify the studio before asking Secure Enclave to sign. Return after
    /// the studio has accepted the proof and sent its encrypted protocol hello.
    /// The session takes ownership of the link, including on handshake failure.
    public static func connect(
        over link: any RemoteLink,
        studioIdentity: Data,
        device: DeviceKey,
        pairingKey: Data? = nil
    ) async throws -> RemoteSession {
        var ownedSession: RemoteSession?
        do {
            let core = try NativeCore()
            let challenge = try await authenticatedChallenge(
                core, over: link, studioIdentity: studioIdentity, device: device, pairingKey: pairingKey
            )
            let signature = try await device.sign(challenge)
            try Task.checkCancellation()
            try await link.send(core.finish(signature))
            let session = RemoteSession(core: core, link: link)
            ownedSession = session
            try await session.sendFrames(core.sayHello())
            let hello = try await session.nextMessage()
            guard let hello, try JSONDecoder().decode(MessageKind.self, from: hello).t == "hello" else {
                throw RemoteError.malformedStudioHello
            }
            return session
        } catch {
            if let ownedSession { ownedSession.close() } else { link.close() }
            throw error
        }
    }

    public func follow(_ feed: RemoteFeed, from cursor: RemoteCursor? = nil) async throws {
        try await sendFrames(core.follow(feed, cursor: cursor))
    }

    public func unfollow(_ feed: RemoteFeed) async throws {
        try await sendFrames(core.unfollow(feed))
    }

    /// The next decrypted JSON message, or nil for an end-of-stream record.
    public func nextMessage() async throws -> Data? {
        do {
            return try core.receive(await link.next())
        } catch {
            if !(error is CancellationError) { end(error) }
            throw error
        }
    }

    public func close() {
        end(nil)
    }

    private func end(_ error: Error?) {
        guard !isClosed else { return }
        isClosed = true
        link.close()
        onClose?(error)
    }

    private func sendFrames(_ output: Data) async throws {
        var frames = output[...]
        while !frames.isEmpty {
            guard frames.count >= 4 else { throw RemoteError.malformedCoreOutput }
            let count = frames.prefix(4).reduce(0) { ($0 << 8) | Int($1) }
            frames = frames.dropFirst(4)
            guard count > 0, count <= frames.count else { throw RemoteError.malformedCoreOutput }
            do {
                try await link.send(Data(frames.prefix(count)))
            } catch {
                if !(error is CancellationError) { end(error) }
                throw error
            }
            frames = frames.dropFirst(count)
        }
    }

    private static func authenticatedChallenge(
        _ core: NativeCore,
        over link: any RemoteLink,
        studioIdentity: Data,
        device: DeviceKey,
        pairingKey: Data?
    ) async throws -> Data {
        let ephemeral = Curve25519.KeyAgreement.PrivateKey()
        let message: Data
        do {
            var input = try handshakeInput(studioIdentity, ephemeral, device, pairingKey)
            defer { input.resetBytes(in: input.indices) }
            message = try core.begin(input)
        }
        try await link.send(message)
        let reply = try await link.next()
        var input = try agreementInput(ephemeral, reply: reply)
        defer { input.resetBytes(in: input.indices) }
        return try core.challenge(input)
    }

    private static func handshakeInput(
        _ studio: Data,
        _ ephemeral: Curve25519.KeyAgreement.PrivateKey,
        _ device: DeviceKey,
        _ pairingKey: Data?
    ) throws -> Data {
        guard studio.count == 32 else { throw RemoteError.invalidStudioIdentity }
        var input = studio
        input.append(ephemeral.publicKey.rawRepresentation)
        input.append(try nonce())
        if let pairingKey {
            guard pairingKey.count == 32 else { throw RemoteError.invalidPairingKey }
            input.append(1)
            input.append(pairingKey)
            input.append(device.publicKey)
        } else {
            input.append(0)
        }
        let id = device.id.uuid
        input.append(withUnsafeBytes(of: id) { Data($0) })
        return input
    }

    private static func agreementInput(
        _ ephemeral: Curve25519.KeyAgreement.PrivateKey,
        reply: Data
    ) throws -> Data {
        // the studio's ephemeral public key follows the version range in message 2
        guard reply.count >= 39 else { throw RemoteError.malformedStudioHello }
        let peer = try Curve25519.KeyAgreement.PublicKey(rawRepresentation: reply.dropFirst(7).prefix(32))
        let secret = try ephemeral.sharedSecretFromKeyAgreement(with: peer)
        var input = secret.withUnsafeBytes { Data($0) }
        input.append(reply)
        return input
    }

    private static func nonce() throws -> Data {
        var bytes = [UInt8](repeating: 0, count: 32)
        let status = SecRandomCopyBytes(kSecRandomDefault, bytes.count, &bytes)
        guard status == errSecSuccess else { throw RemoteError.randomness(status) }
        return Data(bytes)
    }

    private struct MessageKind: Decodable {
        let t: String
    }
}
