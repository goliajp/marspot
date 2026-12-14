import XCTest
@testable import MarspotRemote

/// The app's own access, except that the first session is given: opening one
/// takes a Secure Enclave key and biometrics.
@MainActor
private final class GivenFirstSession: StudioAccess {
    private let first: RemoteSession
    private let real: SessionAccess

    init(_ first: RemoteSession, _ real: SessionAccess) {
        self.first = first
        self.real = real
    }

    func pair(code: String) async throws -> (PairedStudio, RemoteSession) { try await real.pair(code: code) }
    func open(_ studio: PairedStudio) async throws -> RemoteSession { first }
    func resume(
        _ previous: RemoteSession,
        _ studio: PairedStudio,
        resumed: (RemoteSession) -> Void
    ) async throws -> RemoteSession {
        try await real.resume(previous, studio, resumed: resumed)
    }
    func receive(_ connection: RemoteSession) async throws -> Data? { try await real.receive(connection) }
    func close(_ connection: RemoteSession) { real.close(connection) }
    func forget(_ studio: PairedStudio) { real.forget(studio) }
}

@MainActor
final class SessionAccessTests: XCTestCase {
    func testAResumeWhoseSubscribeFailsOnTheLinkIsResumedFrom() async throws {
        let studio = TestStudio()
        let opening = StudioLink(studio, end: lost())
        // two handshake messages and the protocol hello go out, then the pane subscription fails
        let flap = StudioLink(studio, failingSend: 4, end: lost())
        let last = StudioLink(studio, end: refused())
        var links = [flap, last]

        let first = try await RemoteSession.connect(over: opening, studioIdentity: studio.identity, signer: MemorySigner())
        var waits: [Int64] = []
        let remote = RemoteController(
            access: GivenFirstSession(first, SessionAccess { _ in links.removeFirst() }),
            store: MemoryStore(kept),
            delayFor: { $0 < 5 ? Int64(100 << $0) : nil },
            sleep: { waits.append($0) },
            now: { 0 }
        )
        await remote.unlock()

        XCTAssertEqual(remote.phase, .failed(refused().errorDescription!))
        XCTAssertEqual(flap.sends, 4)
        XCTAssertEqual(last.sends, 4)
        XCTAssertEqual(waits, [100, 200])
        XCTAssertTrue(opening.closed && flap.closed && last.closed)
        XCTAssertEqual(studio.proofs.count, 3)
        guard studio.proofs.count == 3, case .ticket(let ticket) = studio.proofs[1] else {
            return XCTFail("the first reconnect was not a resume: \(studio.proofs)")
        }
        XCTAssertEqual(studio.proofs, [.device, .ticket(ticket), .ticket(ticket)])
    }
}
