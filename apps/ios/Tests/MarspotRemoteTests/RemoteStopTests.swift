import XCTest
@testable import MarspotRemote

/// Forgetting the studio while the controller is still at work.
@MainActor
final class RemoteStopTests: XCTestCase {
    private var waits = 0

    /// A controller whose wait number `blocked` lasts until it is cancelled.
    private func controller(
        _ access: ScriptedAccess,
        _ store: MemoryStore,
        blockedWait blocked: Int
    ) -> RemoteController<ScriptedAccess> {
        RemoteController(
            access: access,
            store: store,
            delayFor: { Int64(100 << $0) },
            sleep: { [unowned self] _ in
                waits += 1
                if waits == blocked { try await Task.sleep(for: .seconds(600)) }
            },
            now: { 0 }
        )
    }

    private func reachWait(_ count: Int) async throws {
        for _ in 0..<500 where waits < count {
            try await Task.sleep(for: .milliseconds(10))
        }
        XCTAssertEqual(waits, count)
    }

    func testForgettingStopsARunningReconnectAndClosesItsConnection() async throws {
        let first = FakeConnection("first", [], end: lost())
        let access = ScriptedAccess()
        access.opens = [.connection(first)]
        access.resumes = [.failure(offline())]
        let store = MemoryStore(kept)
        let remote = controller(access, store, blockedWait: 2)
        remote.startUnlock()
        try await reachWait(2)
        XCTAssertEqual(remote.phase, .waiting(attempt: 2, delayMs: 200, reason: "Your Mac is offline"))
        XCTAssertFalse(first.closed)

        await remote.stopAndForget()
        XCTAssertTrue(first.closed)
        XCTAssertNil(store.saved)
        XCTAssertEqual(access.forgotten, kept)
        XCTAssertEqual(remote.phase, .unpaired)
    }

    func testForgettingStopsAnUnlockThatIsStillRetrying() async throws {
        let access = ScriptedAccess()
        access.opens = [.failure(offline())]
        let store = MemoryStore(kept)
        let remote = controller(access, store, blockedWait: 1)
        remote.startUnlock()
        try await reachWait(1)
        await remote.stopAndForget()
        XCTAssertEqual(access.calls, ["open"])
        XCTAssertNil(store.saved)
        XCTAssertEqual(remote.phase, .unpaired)
    }

    func testAnUnlockCanStartAgainAfterOneEnded() async throws {
        let access = ScriptedAccess()
        access.opens = [.failure(refused()), .failure(offline())]
        let remote = controller(access, MemoryStore(kept), blockedWait: 1)
        remote.startUnlock()
        remote.startUnlock()
        while access.calls.isEmpty { await Task.yield() }
        await Task.yield()
        XCTAssertEqual(remote.phase, .failed(refused().errorDescription!))
        remote.startUnlock()
        try await reachWait(1)
        XCTAssertEqual(access.calls, ["open", "open"])
        await remote.stopAndForget()
    }
}
