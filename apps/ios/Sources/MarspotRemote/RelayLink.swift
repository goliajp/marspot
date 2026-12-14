import Foundation
import MarspotRemoteCore
import Security

/// A relay call that failed. `retryable` says whether waiting can mend it:
/// the studio offline, the call ended, the network lost.
public struct RemoteLinkError: LocalizedError, Sendable {
    public let status: UInt32
    public let reason: String
    public let retryable: Bool

    public static let offline: UInt32 = 20
    public static let refused: UInt32 = 21
    public static let untrusted: UInt32 = 22

    public init(status: UInt32, reason: String, retryable: Bool) {
        self.status = status
        self.reason = reason
        self.retryable = retryable
    }

    public var errorDescription: String? {
        if reason.hasPrefix(Self.refusedPrefix) {
            let code = String(reason.dropFirst(Self.refusedPrefix.count))
            return "Your Mac refused: \(Self.refusals[code] ?? code)"
        }
        if reason.hasPrefix("studio offline") { return "Your Mac is offline" }
        if status == Self.untrusted { return "The relay's certificate is not trusted: \(reason)" }
        return "The connection to your Mac ended: \(reason)"
    }

    // the relay's texts name the role "studio"; the app says "your Mac"
    private static let refusedPrefix = "studio refused: "
    private static let refusals = [
        "pairing-closed": "the code has expired, was used already, or a newer one replaced it: make a new one on your Mac",
        "pairing-proof": "the code is not your Mac's open pairing: make a new one on your Mac",
        "device-other-key": "your Mac knows this device by another key: remove this device on your Mac, then pair again",
        "devices-full": "your Mac's device table is full: remove a device on your Mac, then pair again",
    ]
}

/// Judges the relay's certificate chain with the system trust store and an
/// SSL policy for the relay's host name, as any TLS connection on iOS is.
public struct PlatformTrust: Sendable {
    private let anchors: [Data]
    private let date: Date?

    public init() {
        anchors = []
        date = nil
    }

    /// Trusts only the roots in `anchors` (DER) and judges validity at `date`;
    /// the host name check is the same.
    init(anchors: [Data], at date: Date) {
        self.anchors = anchors
        self.date = date
    }

    /// Nil when `chain` (DER, leaf first) is trusted for `host`; otherwise why not.
    public func verify(chain: [Data], host: String) -> String? {
        var certificates: [SecCertificate] = []
        for der in chain {
            guard let certificate = SecCertificateCreateWithData(nil, der as CFData) else {
                return "The relay sent a certificate iOS cannot read"
            }
            certificates.append(certificate)
        }
        var trust: SecTrust?
        let policy = SecPolicyCreateSSL(true, host as CFString)
        let status = SecTrustCreateWithCertificates(certificates as CFArray, policy, &trust)
        guard status == errSecSuccess, let trust else {
            return "iOS could not check the relay's certificate (\(status))"
        }
        if !anchors.isEmpty {
            let roots = anchors.compactMap { SecCertificateCreateWithData(nil, $0 as CFData) }
            SecTrustSetAnchorCertificates(trust, roots as CFArray)
            SecTrustSetAnchorCertificatesOnly(trust, true)
        }
        if let date {
            SecTrustSetVerifyDate(trust, date as CFDate)
        }
        var error: CFError?
        if SecTrustEvaluateWithError(trust, &error) { return nil }
        let why = error.map { CFErrorCopyDescription($0) as String } ?? "no reason given"
        return "iOS does not trust the relay's certificate: \(why)"
    }
}

/// The native calls that decide a link's life; tests put their own in place.
struct NativeLink: Sendable {
    var connect: @Sendable (OpaquePointer?, UnsafePointer<UInt8>?, Int, UnsafePointer<UInt8>?, Int) -> UInt32
    var close: @Sendable (OpaquePointer?) -> Void
    var free: @Sendable (OpaquePointer?) -> Void

    static let core = NativeLink(
        connect: { mr_link_connect($0, $1, $2, $3, $4) },
        close: { mr_link_close($0) },
        free: { mr_link_free($0) }
    )
}

/// Owns the native link; freed once no call holds it any more.
private final class LinkHandle: @unchecked Sendable {
    // a cancelled call can outlast the task that made it, and each
    // direction has one native output buffer, so calls queue per direction
    let sending = DispatchQueue(label: "com.marspot.relay-link.send", qos: .userInitiated)
    let receiving = DispatchQueue(label: "com.marspot.relay-link.receive", qos: .userInitiated)
    private let pointer: OpaquePointer
    private let native: NativeLink
    private let trust: Unmanaged<TrustBox>

    init(trust: PlatformTrust, native: NativeLink) throws {
        let box = Unmanaged.passRetained(TrustBox(trust))
        guard let pointer = mr_link_new(checkChain, box.toOpaque()) else {
            box.release()
            throw RemoteError.coreUnavailable
        }
        self.pointer = pointer
        self.native = native
        self.trust = box
    }

    deinit {
        native.free(pointer)
        trust.release()
    }

    func close() {
        native.close(pointer)
    }

    func connect(_ relay: String, route: Data) throws {
        let relay = Data(relay.utf8)
        let status = relay.withUnsafeBytes { r in
            route.withUnsafeBytes { p in
                native.connect(pointer, r.bindMemory(to: UInt8.self).baseAddress, r.count,
                               p.bindMemory(to: UInt8.self).baseAddress, p.count)
            }
        }
        try check(status, mr_link_failure)
    }

    func send(_ message: Data) throws {
        let status = message.withUnsafeBytes {
            mr_link_send(pointer, $0.bindMemory(to: UInt8.self).baseAddress, $0.count)
        }
        try check(status, mr_link_failure)
    }

    func receive() throws -> Data {
        let status = mr_link_receive(pointer)
        try check(status, mr_link_received)
        return output(mr_link_received)
    }

    private func check(
        _ status: UInt32,
        _ read: (OpaquePointer?, UnsafeMutablePointer<Int>?) -> UnsafePointer<UInt8>?
    ) throws {
        guard status != 0 else { return }
        let reason = String(decoding: output(read), as: UTF8.self)
        throw RemoteLinkError(status: status, reason: reason, retryable: mr_link_retryable(status) != 0)
    }

    private func output(_ read: (OpaquePointer?, UnsafeMutablePointer<Int>?) -> UnsafePointer<UInt8>?) -> Data {
        var count = 0
        guard let bytes = read(pointer, &count) else { return Data() }
        return Data(bytes: bytes, count: count)
    }
}

private final class TrustBox {
    let trust: PlatformTrust

    init(_ trust: PlatformTrust) {
        self.trust = trust
    }
}

// called on grpcx's connection thread
private func checkChain(
    _ context: UnsafeMutableRawPointer?,
    _ der: UnsafePointer<UnsafePointer<UInt8>?>?,
    _ derLen: UnsafePointer<Int>?,
    _ count: Int,
    _ name: UnsafePointer<UInt8>?,
    _ nameLen: Int,
    _ reason: UnsafeMutablePointer<UInt8>?,
    _ reasonCap: Int,
    _ reasonLen: UnsafeMutablePointer<Int>?
) -> UInt32 {
    guard let context, let der, let derLen, let name, let reason, let reasonLen else { return 1 }
    let trust = Unmanaged<TrustBox>.fromOpaque(context).takeUnretainedValue().trust
    var chain: [Data] = []
    for index in 0..<count {
        guard let certificate = der[index] else { return 1 }
        chain.append(Data(bytes: certificate, count: derLen[index]))
    }
    let host = String(decoding: UnsafeBufferPointer(start: name, count: nameLen), as: UTF8.self)
    guard let why = trust.verify(chain: chain, host: host) else { return 0 }
    let bytes = Array(why.utf8.prefix(reasonCap))
    bytes.withUnsafeBufferPointer { written in
        if let base = written.baseAddress { reason.update(from: base, count: written.count) }
    }
    reasonLen.pointee = bytes.count
    return 1
}

/// The relay call from the native core: WebTransport to the relay in the
/// pairing code, one Device call for the studio's route, the relay's
/// certificate judged by `PlatformTrust`.
@MainActor
public final class RelayLink: RemoteLink {
    private let handle: LinkHandle

    private init(handle: LinkHandle) {
        self.handle = handle
    }

    /// Connect to the relay and open the call for the studio's route.
    public static func open(_ studio: RemoteStudio, trust: PlatformTrust = PlatformTrust()) async throws -> RelayLink {
        try await open(studio, trust: trust, native: .core)
    }

    static func open(_ studio: RemoteStudio, trust: PlatformTrust, native: NativeLink) async throws -> RelayLink {
        let handle = try LinkHandle(trust: trust, native: native)
        let (relay, route) = (studio.relay, studio.route)
        try await blocking(handle, on: handle.sending) { try handle.connect(relay, route: route) }
        return RelayLink(handle: handle)
    }

    public func send(_ message: Data) async throws {
        let handle = handle
        try await Self.blocking(handle, on: handle.sending) { try handle.send(message) }
    }

    public func next() async throws -> Data {
        let handle = handle
        return try await Self.blocking(handle, on: handle.receiving) { try handle.receive() }
    }

    /// Ends the call; a send or receive waiting on another thread fails.
    public func close() {
        handle.close()
    }

    /// Run a blocking native call off the main actor. Cancelling closes the
    /// link and throws `CancellationError` at once. The native call may stay
    /// blocked after that, as a name lookup cannot be interrupted: `work`
    /// keeps the handle until the call has returned.
    private static func blocking<T: Sendable>(
        _ handle: LinkHandle,
        on queue: DispatchQueue,
        _ work: @escaping @Sendable () throws -> T
    ) async throws -> T {
        let first = FirstResult<T>()
        let result = await withTaskCancellationHandler {
            await withCheckedContinuation { continuation in
                guard first.wait(continuation) else { return }
                queue.async {
                    first.settle(Result { try work() })
                }
            }
        } onCancel: {
            first.settle(.failure(CancellationError()))
            handle.close()
        }
        try Task.checkCancellation()
        return try result.get()
    }
}
