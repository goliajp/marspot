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

/// Public routing and identity information to retain after pairing succeeds.
public struct RemoteStudio: Sendable {
    public let relay: String
    public let route: Data
    public let identity: Data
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
    private var resuming = false
    private var resumed = false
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
        try await connect(over: link, studioIdentity: studioIdentity, signer: device, pairingKey: pairingKey)
    }

    static func connect(
        over link: any RemoteLink,
        studioIdentity: Data,
        signer device: any DeviceSigner,
        pairingKey: Data? = nil
    ) async throws -> RemoteSession {
        try await connect(over: link, device: device) { core, ephemeral in
            var input = try handshakeInput(studioIdentity, ephemeral, device, pairingKey)
            defer { input.resetBytes(in: input.indices) }
            return try core.begin(input)
        }
    }

    /// Pair using a code from Studio and a device key created for enrollment.
    /// The host opens the relay call using the supplied route and relay address.
    public static func pair(
        code: String,
        device: DeviceKey,
        openLink: (RemoteStudio) async throws -> any RemoteLink
    ) async throws -> (studio: RemoteStudio, session: RemoteSession) {
        try await pair(code: code, signer: device, openLink: openLink)
    }

    static func pair(
        code: String,
        signer device: any DeviceSigner,
        openLink: (RemoteStudio) async throws -> any RemoteLink
    ) async throws -> (studio: RemoteStudio, session: RemoteSession) {
        let core = try NativeCore()
        let studio = try core.pairingOffer(code)
        let link = try await openLink(studio)
        let session = try await connect(over: link, device: device, preparedCore: core) { core, ephemeral in
            var input = ephemeral.publicKey.rawRepresentation + (try nonce()) + device.publicKey
            input.append(deviceID(device))
            return try core.beginPairing(input)
        }
        return (studio, session)
    }

    private static func connect(
        over link: any RemoteLink,
        device: any DeviceSigner,
        preparedCore: NativeCore? = nil,
        begin: (NativeCore, Curve25519.KeyAgreement.PrivateKey) throws -> Data
    ) async throws -> RemoteSession {
        var ownedSession: RemoteSession?
        do {
            let core = try preparedCore ?? NativeCore()
            let ephemeral = Curve25519.KeyAgreement.PrivateKey()
            try await link.send(begin(core, ephemeral))
            let challenge: Data
            do {
                var input = try agreementInput(ephemeral, reply: await link.next())
                defer { input.resetBytes(in: input.indices) }
                challenge = try core.challenge(input)
            }
            let signature = try await device.sign(challenge)
            try Task.checkCancellation()
            try await link.send(core.finish(signature))
            let session = RemoteSession(core: core, link: link)
            ownedSession = session
            try await session.confirmStudio()
            return session
        } catch {
            if let ownedSession { ownedSession.close() } else { link.close() }
            throw error
        }
    }

    /// Reconnect a closed session over a new relay call within this app launch.
    /// The new session owns the link and starts with no active subscriptions.
    public func resume(over link: any RemoteLink) async throws -> RemoteSession {
        guard isClosed, !resuming, !resumed else {
            link.close()
            throw RemoteError.cannotResume
        }
        resuming = true
        defer { resuming = false }
        let session = RemoteSession(core: core, link: link)
        do {
            let ephemeral = Curve25519.KeyAgreement.PrivateKey()
            let start = ephemeral.publicKey.rawRepresentation + (try Self.nonce())
            try await link.send(core.beginResume(start))
            var input = try Self.agreementInput(ephemeral, reply: await link.next())
            do {
                defer { input.resetBytes(in: input.indices) }
                try await link.send(core.finishResume(input))
            }
            try await session.confirmStudio()
            try Task.checkCancellation()
            resumed = true
            return session
        } catch {
            session.close()
            throw error
        }
    }

    public func follow(_ feed: RemoteFeed, from cursor: RemoteCursor? = nil) async throws {
        guard !isClosed else { throw RemoteError.sessionClosed }
        try await sendFrames(core.follow(feed, cursor: cursor))
    }

    public func unfollow(_ feed: RemoteFeed) async throws {
        guard !isClosed else { throw RemoteError.sessionClosed }
        try await sendFrames(core.unfollow(feed))
    }

    /// The next decrypted JSON message, or nil for an end-of-stream record.
    public func nextMessage() async throws -> Data? {
        guard !isClosed else { throw RemoteError.sessionClosed }
        do {
            let frame = try await link.next()
            guard !isClosed else { throw RemoteError.sessionClosed }
            return try core.receive(frame)
        } catch {
            if !(error is CancellationError) { end(error) }
            throw error
        }
    }

    private func confirmStudio() async throws {
        try await sendFrames(core.sayHello())
        let hello = try await nextMessage()
        guard let hello, try JSONDecoder().decode(MessageKind.self, from: hello).t == "hello" else {
            throw RemoteError.malformedStudioHello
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
                end(error is CancellationError ? nil : error)
                throw error
            }
            frames = frames.dropFirst(count)
        }
    }

    private static func handshakeInput(
        _ studio: Data,
        _ ephemeral: Curve25519.KeyAgreement.PrivateKey,
        _ device: any DeviceSigner,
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
        input.append(deviceID(device))
        return input
    }

    private static func deviceID(_ device: any DeviceSigner) -> Data {
        withUnsafeBytes(of: device.id.uuid) { Data($0) }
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
