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

@MainActor
final class RelayLinkTests: XCTestCase {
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
