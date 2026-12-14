import CryptoKit
import Foundation
@testable import MarspotRemote

/// A device key held in memory, in place of the Secure Enclave's.
struct MemorySigner: DeviceSigner {
    let id = UUID()
    private let key = P256.Signing.PrivateKey()

    var publicKey: Data { key.publicKey.x963Representation }

    func sign(_ challenge: Data) async throws -> Data {
        try key.signature(for: challenge).rawRepresentation
    }
}

/// The studio's side of the encrypted handshake, up to its protocol hello.
/// It accepts every device and records how each one proved itself.
@MainActor
final class TestStudio {
    enum Proof: Equatable {
        case device
        case ticket(Data)
    }

    private let key = Curve25519.Signing.PrivateKey()
    private(set) var proofs: [Proof] = []

    var identity: Data { key.publicKey.rawRepresentation }

    struct Handshake {
        let secret: SymmetricKey
        let hello: Data
        let transcript: Data
    }

    /// Message 2 for the device's message 1.
    func answer(_ message1: Data) throws -> (Data, Handshake) {
        let ephemeral = Curve25519.KeyAgreement.PrivateKey()
        let device = try Curve25519.KeyAgreement.PublicKey(rawRepresentation: message1.dropFirst(6).prefix(32))
        let shared = try ephemeral.sharedSecretFromKeyAgreement(with: device).withUnsafeBytes { SymmetricKey(data: $0) }
        let extracted = HKDF<SHA256>.extract(inputKeyMaterial: shared, salt: Data(count: 32))
        let secret = HKDF<SHA256>.expand(
            pseudoRandomKey: extracted, info: labelled("handshake"), outputByteCount: 32
        )
        // version 1 chosen from the range 1...1, then the ephemeral key and a nonce
        let header = Data([2, 0, 1, 0, 1, 0, 1]) + ephemeral.publicKey.rawRepresentation + Data(count: 32)
        let hello = hash(message1 + header)
        var body = identity
        body += try key.signature(for: labelled("responder signature", hash(message1 + header + body)))
        body += mac(expand(secret, "finished r", hello), "finished", hash(message1 + header + body))
        let sealed = try seal(body, expand(secret, "hs r2i", hello), nonce: Data(count: 12), header)
        return (header + sealed, Handshake(secret: secret, hello: hello, transcript: message1 + header + body))
    }

    /// The studio's first record, its protocol hello, for the device's message 3.
    func accept(_ message3: Data, _ handshake: Handshake) throws -> Data {
        let box = try ChaChaPoly.SealedBox(combined: Data(count: 12) + message3.dropFirst())
        let proof = try ChaChaPoly.open(
            box, using: expand(handshake.secret, "hs i2r", handshake.hello), authenticating: Data([3])
        )
        proofs.append(proof.first == 1 ? .ticket(Data(proof.dropFirst().prefix(16))) : .device)
        let master = expand(handshake.secret, "master", hash(handshake.transcript + proof))
        let stream = Data(count: 4)
        let counter = Data(count: 8)
        // the hello frame, speaking protocol version 1 only
        let hello = Data([1, 0, 6, 1, 1, 1, 2, 1, 1])
        let record = try seal(
            hello, expand(expand(master, "traffic r2i"), "stream", stream),
            nonce: stream + counter, counter + Data(repeating: 0xff, count: 8)
        )
        return stream + counter + record
    }

    private func labelled(_ label: String, _ context: Data = Data()) -> Data {
        Data("grpcx-e2e/1 \(label)".utf8) + [0] + context
    }

    private func hash(_ data: Data) -> Data {
        Data(SHA256.hash(data: data))
    }

    private func expand(_ key: SymmetricKey, _ label: String, _ context: Data = Data()) -> SymmetricKey {
        HKDF<SHA256>.expand(pseudoRandomKey: key, info: labelled(label, context), outputByteCount: 32)
    }

    private func mac(_ key: SymmetricKey, _ label: String, _ data: Data) -> Data {
        Data(HMAC<SHA256>.authenticationCode(for: labelled(label, data), using: key))
    }

    private func seal(_ plain: Data, _ key: SymmetricKey, nonce: Data, _ authenticated: Data) throws -> Data {
        let box = try ChaChaPoly.seal(plain, using: key, nonce: .init(data: nonce), authenticating: authenticated)
        return box.ciphertext + box.tag
    }
}

/// A link in memory to a `TestStudio`. Send number `failingSend` (1 first)
/// fails as a lost link; once the studio's hello is read the link ends with `end`.
@MainActor
final class StudioLink: RemoteLink {
    private let studio: TestStudio
    private let failingSend: Int?
    private let end: Error
    private var handshake: TestStudio.Handshake?
    private var replies: [Data] = []
    private(set) var sends = 0
    private(set) var closed = false

    init(_ studio: TestStudio, failingSend: Int? = nil, end: Error) {
        self.studio = studio
        self.failingSend = failingSend
        self.end = end
    }

    func send(_ message: Data) async throws {
        sends += 1
        if sends == failingSend { throw lost() }
        if sends == 1 {
            let (reply, handshake) = try studio.answer(message)
            self.handshake = handshake
            replies.append(reply)
        } else if sends == 2, let handshake {
            replies.append(try studio.accept(message, handshake))
        }
    }

    func next() async throws -> Data {
        guard !replies.isEmpty else { throw end }
        return replies.removeFirst()
    }

    func close() {
        closed = true
    }
}
