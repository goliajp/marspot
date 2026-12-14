import Darwin
import Foundation
import MarspotRemoteCore
import Security

/// Reuse the Rust connection's byte buffers only within this wrapper.
final class NativeCore {
    private let handle: OpaquePointer

    init() throws {
        guard let handle = mr_native_new() else { throw RemoteError.coreUnavailable }
        self.handle = handle
    }

    deinit {
        mr_native_free(handle)
    }

    func begin(_ input: Data) throws -> Data {
        try handshake(.begin, input)
    }

    func pairingOffer(_ code: String) throws -> RemoteStudio {
        var input = Data(code.utf8)
        defer { input.resetBytes(in: input.indices) }
        let status = withBytes(input) {
            mr_native_pairing_offer(handle, Date().timeIntervalSince1970 * 1_000, $0, $1)
        }
        if status == 1 { throw RemoteError.invalidPairingCode }
        if status == 14 { throw RemoteError.pairingExpired }
        let bytes = try output(status: status)
        return RemoteStudio(
            relay: String(decoding: bytes.dropFirst(48), as: UTF8.self),
            route: Data(bytes.prefix(16)),
            identity: Data(bytes.dropFirst(16).prefix(32))
        )
    }

    func beginPairing(_ input: Data) throws -> Data {
        try handshake(.beginPairing, input)
    }

    func challenge(_ input: Data) throws -> Data {
        try handshake(.challenge, input)
    }

    func finish(_ signature: Data) throws -> Data {
        try handshake(.finish, signature)
    }

    func beginResume(_ input: Data) throws -> Data {
        try handshake(.beginResume, input)
    }

    func finishResume(_ input: Data) throws -> Data {
        try handshake(.finishResume, input)
    }

    func sayHello() throws -> Data {
        try output(status: mr_native_say_hello(handle, Self.now))
    }

    func follow(_ feed: RemoteFeed, cursor: RemoteCursor?) throws -> Data {
        try output(status: subscription(feed, action: .follow, cursor: cursor))
    }

    func unfollow(_ feed: RemoteFeed) throws -> Data {
        try output(status: subscription(feed, action: .unfollow, cursor: nil))
    }

    func receive(_ frame: Data) throws -> Data? {
        let status = withBytes(frame) { mr_native_receive(handle, Self.now, $0, $1) }
        let json = try output(status: status)
        return json.isEmpty ? nil : json
    }

    private func handshake(_ step: Step, _ input: Data) throws -> Data {
        let status = withBytes(input) { mr_native_handshake(handle, step.rawValue, $0, $1) }
        return try output(status: status)
    }

    private func subscription(_ feed: RemoteFeed, action: Action, cursor: RemoteCursor?) throws -> UInt32 {
        try withBytes(Data(feed.wireSession().utf8)) { bytes, count in
            mr_native_follow(
                handle, Self.now, action.rawValue, bytes, count,
                cursor == nil ? 0 : 1, cursor?.epoch ?? 0, cursor?.revision ?? 0
            )
        }
    }

    private func output(status: UInt32) throws -> Data {
        guard status == 0 else { throw RemoteError.core(status) }
        var count = 0
        guard let bytes = mr_native_output(handle, &count) else { return Data() }
        return Data(bytes: bytes, count: count)
    }

    private func withBytes<T>(_ input: Data, _ call: (UnsafePointer<UInt8>?, Int) -> T) -> T {
        input.withUnsafeBytes { bytes in
            call(bytes.bindMemory(to: UInt8.self).baseAddress, bytes.count)
        }
    }

    private static var now: Double {
        Double(clock_gettime_nsec_np(CLOCK_MONOTONIC_RAW)) / 1_000_000
    }

    private enum Step: UInt32 {
        case begin = 1
        case challenge = 2
        case finish = 3
        case beginResume = 4
        case finishResume = 5
        case beginPairing = 6
    }

    private enum Action: UInt8 {
        case unfollow = 0
        case follow = 1
    }
}

/// The core's reconnect backoff in milliseconds; negative once the attempts are used up.
func reconnectDelay(attempt: Int, spread: Double) -> Int64 {
    guard attempt >= 0, attempt <= Int(UInt32.max) else { return -1 }
    return mr_reconnect_delay_ms(UInt32(attempt), spread)
}

enum RemoteError: LocalizedError {
    case invalidStudioIdentity
    case invalidPairingKey
    case invalidPairingCode
    case pairingExpired
    case malformedStudioHello
    case emptySessionID
    case malformedCoreOutput
    case coreUnavailable
    case core(UInt32)
    case randomness(OSStatus)
    case sessionClosed
    case cannotResume

    var errorDescription: String? {
        switch self {
        case .invalidStudioIdentity:
            "The studio identity must be 32 bytes"
        case .invalidPairingKey:
            "The pairing key must be 32 bytes"
        case .invalidPairingCode:
            "The pairing code is invalid"
        case .pairingExpired:
            "The pairing code has expired"
        case .malformedStudioHello:
            "The studio sent an invalid handshake reply"
        case .emptySessionID:
            "A conversation subscription requires a session ID"
        case .malformedCoreOutput:
            "The Marspot client core returned an invalid frame"
        case .coreUnavailable:
            "The Marspot client core could not start"
        case .core(let status):
            "The Marspot client core rejected the message (\(status))"
        case .randomness(let status):
            "The system could not generate a handshake nonce (\(status))"
        case .sessionClosed:
            "This Marspot connection is closed"
        case .cannotResume:
            "This Marspot connection is active or already resumed"
        }
    }
}
