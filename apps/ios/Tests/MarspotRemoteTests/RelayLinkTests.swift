import Darwin
import Foundation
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
}
