import Darwin
import Foundation
import os
import XCTest
@testable import MarspotRemote

/// A UDP port on the loopback address that reads nothing and answers
/// nothing, so a relay call to it stays waiting.
private final class SilentPeer {
    let descriptor: Int32
    let port: UInt16

    init() throws {
        let fd = socket(AF_INET, SOCK_DGRAM, 0)
        guard fd >= 0 else { throw POSIXError(.EBADF) }
        var address = sockaddr_in()
        address.sin_family = sa_family_t(AF_INET)
        address.sin_addr.s_addr = inet_addr("127.0.0.1")
        var length = socklen_t(MemoryLayout<sockaddr_in>.size)
        let bound = withUnsafeMutablePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { at in
                Darwin.bind(fd, at, length) == 0 && getsockname(fd, at, &length) == 0
            }
        }
        guard bound else {
            Darwin.close(fd)
            throw POSIXError(.EADDRNOTAVAIL)
        }
        descriptor = fd
        port = UInt16(bigEndian: address.sin_port)
    }

    deinit {
        Darwin.close(descriptor)
    }
}

// a P-256 test root and a leaf it issued for relay.marspot.test, valid
// from 2026-12-13 for a year (DER, base64)
private let testRoot = Data(base64Encoded:
    "MIIBezCCASKgAwIBAgIUZtkWLXHgqOxD0mqoJAfbxpcdoVAwCgYIKoZIzj0EAwIwHDEaMBgGA1UEAwwRTWFyc3BvdCBUZXN0" +
    "IFJvb3QwHhcNMjYxMjEzMjM1MDA2WhcNMzYxMjEwMjM1MDA2WjAcMRowGAYDVQQDDBFNYXJzcG90IFRlc3QgUm9vdDBZMBMG" +
    "ByqGSM49AgEGCCqGSM49AwEHA0IABJY/vz/rNLwvEeDNo112NiveJeDSVd42tmDyd9PVDb/bRQp+BP2ZhWaquH4wdBS5WcD8" +
    "vc5tnXo4gF+a1lwB9h6jQjBAMB0GA1UdDgQWBBSpovSxALw9mxZ5jnrUE9UlIEcFODAPBgNVHRMBAf8EBTADAQH/MA4GA1Ud" +
    "DwEB/wQEAwIBBjAKBggqhkjOPQQDAgNHADBEAiBMHBw0Cb6kxQZ3I15uhsJ32iaKcuXC0e/lZBUAtgwKoAIgKZ36XmcXzDH0" +
    "TeHKhTrYeFs+DjbNy3FAc6uGvGnCH9s="
)!
private let testLeaf = Data(base64Encoded:
    "MIIBkDCCATWgAwIBAgIUa9ge2jFRaoL0BT8J+WAJhm1ehMcwCgYIKoZIzj0EAwIwHDEaMBgGA1UEAwwRTWFyc3BvdCBUZXN0" +
    "IFJvb3QwHhcNMjYxMjEzMjM1MDA2WhcNMjcxMjEzMjM1MDA2WjAdMRswGQYDVQQDDBJyZWxheS5tYXJzcG90LnRlc3QwWTAT" +
    "BgcqhkjOPQIBBggqhkjOPQMBBwNCAARSoZ9doO0WsOgP1af6tll0+ncZHDxvhwsjBQemQwI8nRhOrkEjt7zR6/8btzRXVKO+" +
    "UBYhEqQes+3iiXy55Px8o1QwUjAdBgNVHREEFjAUghJyZWxheS5tYXJzcG90LnRlc3QwEwYDVR0lBAwwCgYIKwYBBQUHAwEw" +
    "DgYDVR0PAQH/BAQDAgeAMAwGA1UdEwEB/wQCMAAwCgYIKoZIzj0EAwIDSQAwRgIhAI4m6dqFJnp5AjsLCSPqGCCrnfcm1F7n" +
    "1Gej+pIuBostAiEAilN20hn8mQejBt6faxxen7jCar5tJVcZ25C8tctNH6I="
)!

@MainActor
final class RelayLinkTests: XCTestCase {
    func testPlatformTrustChecksTheHostNameOnAChainItTrusts() {
        let trust = PlatformTrust(anchors: [testRoot], at: Date(timeIntervalSince1970: 1_812_000_000))
        XCTAssertNil(trust.verify(chain: [testLeaf], host: "relay.marspot.test"))
        let other = trust.verify(chain: [testLeaf], host: "other.marspot.test")
        XCTAssertTrue(other?.hasPrefix("iOS does not trust the relay's certificate") == true, other ?? "trusted")
        let system = PlatformTrust().verify(chain: [testLeaf], host: "relay.marspot.test")
        XCTAssertTrue(system?.hasPrefix("iOS does not trust the relay's certificate") == true, system ?? "trusted")
    }

    func testCancellingAReceiveClosesTheLinkInsteadOfWaitingForIt() async throws {
        let silent = try SilentPeer()
        let studio = RemoteStudio(relay: "127.0.0.1:\(silent.port)", route: Data(repeating: 1, count: 16),
                                  identity: Data(repeating: 2, count: 32))
        let link = try await RelayLink.open(studio)
        let receiving = Task { try await link.next() }
        try await Task.sleep(for: .milliseconds(300))
        receiving.cancel()
        let cancelled = ContinuousClock.now
        do {
            _ = try await receiving.value
            XCTFail("a cancelled receive returned a message")
        } catch {
            XCTAssertTrue(error is CancellationError, "\(error)")
        }
        XCTAssertLessThan(ContinuousClock.now - cancelled, .seconds(5))
        withExtendedLifetime(silent) {}
    }

    func testForgettingEndsWhileAConnectIsStillBlockedAndTheLateLinkIsFreed() async throws {
        let blocked = BlockedConnect()
        let store = MemoryStore(kept)
        let remote = RemoteController(access: LinkOnlyAccess(native: blocked.native), store: store)
        remote.startUnlock()
        try await blocked.reach("connect")

        let forgetting = ContinuousClock.now
        await remote.stopAndForget()
        XCTAssertLessThan(ContinuousClock.now - forgetting, .seconds(5))
        XCTAssertEqual(remote.phase, .unpaired)
        XCTAssertNil(store.saved)
        XCTAssertEqual(blocked.calls, ["connect", "close"])

        blocked.release()
        try await blocked.reach("free")
        XCTAssertEqual(blocked.calls, ["connect", "close", "connected", "free"])
    }

    func testACancelledTaskDoesNotStartAConnect() async throws {
        let blocked = BlockedConnect()
        blocked.release()
        let opening = Task {
            withUnsafeCurrentTask { $0?.cancel() }
            _ = try await RelayLink.open(kept.studio, trust: PlatformTrust(), native: blocked.native)
        }
        do {
            try await opening.value
            XCTFail("a cancelled open returned a link")
        } catch {
            XCTAssertTrue(error is CancellationError, "\(error)")
        }
        try await blocked.reach("free")
        XCTAssertEqual(blocked.calls, ["close", "free"])
    }
}

/// Stands in for a connect whose name lookup lasts until `release`, or 20
/// seconds, and then succeeds; records the calls that decide the link's life.
private final class BlockedConnect: Sendable {
    private let recorded = OSAllocatedUnfairLock(initialState: [String]())
    private let resolved = DispatchSemaphore(value: 0)

    var calls: [String] { recorded.withLock { $0 } }

    var native: NativeLink {
        NativeLink(
            connect: { [self] _, _, _, _, _ in
                record("connect")
                _ = resolved.wait(timeout: .now() + 20)
                record("connected")
                return 0
            },
            close: { [self] in
                record("close")
                NativeLink.core.close($0)
            },
            free: { [self] in
                record("free")
                NativeLink.core.free($0)
            }
        )
    }

    func release() {
        resolved.signal()
    }

    func reach(_ call: String) async throws {
        for _ in 0..<500 where !calls.contains(call) {
            try await Task.sleep(for: .milliseconds(10))
        }
        XCTAssertTrue(calls.contains(call), "no \(call) in \(calls)")
    }

    private func record(_ call: String) {
        recorded.withLock { $0.append(call) }
    }
}

/// Opens only the relay link, as the app does before it asks for a signature.
@MainActor
private final class LinkOnlyAccess: StudioAccess {
    private let native: NativeLink

    init(native: NativeLink) {
        self.native = native
    }

    func pair(code: String) async throws -> (PairedStudio, RelayLink) { throw refused() }
    func open(_ studio: PairedStudio) async throws -> RelayLink {
        try await RelayLink.open(studio.studio, trust: PlatformTrust(), native: native)
    }
    func resume(
        _ previous: RelayLink,
        _ studio: PairedStudio,
        resumed: (RelayLink) -> Void
    ) async throws -> RelayLink { throw refused() }
    func receive(_ connection: RelayLink) async throws -> Data? { try await connection.next() }
    func close(_ connection: RelayLink) { connection.close() }
    func forget(_ studio: PairedStudio) {}
}
