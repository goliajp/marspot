import Foundation
import XCTest
@testable import MarspotRemote

@MainActor
final class RemoteControllerTests: XCTestCase {
    private var waits: [Int64] = []

    private func controller(
        _ access: ScriptedAccess,
        _ store: MemoryStore,
        attempts: Int = 3,
        clock: Clock = Clock()
    ) -> RemoteController<ScriptedAccess> {
        RemoteController(
            access: access,
            store: store,
            delayFor: { $0 < attempts ? Int64(100 << $0) : nil },
            sleep: { [unowned self] in
                waits.append($0)
                clock.ms += $0
            },
            describe: RemoteDefaults.describe,
            now: { clock.ms },
            stableMs: 30_000
        )
    }

    func testColdStartShowsThePairingFormOrTheLockForAKeptStudio() {
        XCTAssertEqual(controller(ScriptedAccess(), MemoryStore()).phase, .unpaired)
        XCTAssertEqual(controller(ScriptedAccess(), MemoryStore(kept)).phase, .locked)
    }

    func testPairingKeepsTheStudioAndServesTheConnection() async {
        let store = MemoryStore()
        let connection = FakeConnection("a", ["hello", "panes"], end: refused())
        let access = ScriptedAccess()
        access.pairs = [.connection(connection)]
        let remote = controller(access, store)
        await remote.pair(code: "  mp1.code \n")
        XCTAssertEqual(access.calls, ["pair mp1.code"])
        XCTAssertEqual(store.saved, kept)
        XCTAssertEqual(remote.studio, kept)
        XCTAssertEqual(remote.messages, 2)
        XCTAssertTrue(connection.closed)
        XCTAssertEqual(remote.phase, .failed(refused().errorDescription!))
    }

    func testAFailedPairingKeepsNothingAndSaysWhy() async {
        let store = MemoryStore()
        let access = ScriptedAccess()
        access.pairs = [.failure(Plain(text: "bad code"))]
        let remote = controller(access, store)
        await remote.pair(code: "x")
        XCTAssertNil(store.saved)
        XCTAssertNil(remote.studio)
        XCTAssertEqual(remote.phase, .failed("bad code"))
    }

    func testAnOfflineStudioIsRetriedWithBackoffUntilItAnswers() async {
        let access = ScriptedAccess()
        access.opens = [.failure(offline()), .failure(offline()), .connection(FakeConnection("a", [], end: refused()))]
        await controller(access, MemoryStore(kept)).unlock()
        XCTAssertEqual(access.calls, ["open", "open", "open"])
        XCTAssertEqual(waits, [100, 200])
    }

    func testRetriesStopAtTheBoundAndShowTheLastFailure() async {
        let access = ScriptedAccess()
        access.opens = Array(repeating: .failure(offline()), count: 4)
        let remote = controller(access, MemoryStore(kept))
        await remote.unlock()
        XCTAssertEqual(access.calls.count, 4)
        XCTAssertEqual(waits, [100, 200, 400])
        XCTAssertEqual(remote.phase, .failed("Your Mac is offline"))
    }

    func testARefusalIsNotRetried() async {
        let access = ScriptedAccess()
        access.opens = [.failure(refused())]
        let remote = controller(access, MemoryStore(kept))
        await remote.unlock()
        XCTAssertEqual(access.calls, ["open"])
        XCTAssertTrue(waits.isEmpty)
    }

    func testADroppedLinkResumesTheSameConnectionWithoutAFreshProof() async {
        let clock = Clock()
        let first = FakeConnection("first", ["one"], end: lost(), clock: clock, upMs: 60_000)
        let second = FakeConnection("second", ["two"], end: refused())
        let access = ScriptedAccess()
        access.opens = [.connection(first)]
        access.resumes = [.failure(offline()), .connection(second)]
        let remote = controller(access, MemoryStore(kept), clock: clock)
        await remote.unlock()
        XCTAssertEqual(access.calls, ["open", "resume first", "resume first"])
        XCTAssertEqual(remote.messages, 2)
        XCTAssertEqual(waits, [100])
        XCTAssertTrue(second.closed)
    }

    func testALinkThatDropsAsSoonAsItResumesBacksOffAndStops() async {
        let clock = Clock()
        let first = FakeConnection("first", ["one"], end: lost(), clock: clock, upMs: 10)
        let flaps = (0..<3).map { FakeConnection("r\($0)", ["again"], end: lost(), clock: clock, upMs: 10) }
        let access = ScriptedAccess()
        access.opens = [.connection(first)]
        access.resumes = flaps.map(Outcome.connection)
        let remote = controller(access, MemoryStore(kept), attempts: 3, clock: clock)
        await remote.unlock()
        XCTAssertEqual(access.calls, ["open", "resume first", "resume r0", "resume r1"])
        XCTAssertEqual(waits, [100, 200, 400])
        XCTAssertEqual(remote.phase, .failed(lost().errorDescription!))
        XCTAssertTrue(flaps[2].closed)
    }

    func testAConnectionThatStayedUpStartsTheCountAgain() async {
        let clock = Clock()
        let first = FakeConnection("first", [], end: lost(), clock: clock, upMs: 10)
        let steady = FakeConnection("steady", [], end: lost(), clock: clock, upMs: 60_000)
        let access = ScriptedAccess()
        access.opens = [.connection(first)]
        access.resumes = [.connection(steady), .connection(FakeConnection("last", [], end: refused()))]
        await controller(access, MemoryStore(kept), clock: clock).unlock()
        XCTAssertEqual(access.calls, ["open", "resume first", "resume steady"])
        XCTAssertEqual(waits, [100])
    }

    func testAResumeWhoseLinkFailsAtOnceIsTheSourceOfTheNextResume() async {
        let clock = Clock()
        let first = FakeConnection("first", [], end: lost(), clock: clock, upMs: 60_000)
        let second = FakeConnection("second", [], end: lost())
        let third = FakeConnection("third", ["panes"], end: refused())
        let access = ScriptedAccess()
        access.opens = [.connection(first)]
        access.resumes = [.resumedThenFailed(second, lost()), .connection(third)]
        let remote = controller(access, MemoryStore(kept), clock: clock)
        await remote.unlock()
        XCTAssertEqual(access.calls, ["open", "resume first", "resume second"])
        XCTAssertEqual(waits, [100])
        XCTAssertEqual(remote.messages, 1)
        XCTAssertTrue(first.closed && third.closed)
        XCTAssertEqual(remote.phase, .failed(refused().errorDescription!))
    }

    func testAResumeThatCannotMendClosesTheOldConnection() async {
        let first = FakeConnection("first", [], end: lost())
        let access = ScriptedAccess()
        access.opens = [.connection(first)]
        access.resumes = [.failure(Plain(text: "ticket refused"))]
        let remote = controller(access, MemoryStore(kept))
        await remote.unlock()
        XCTAssertTrue(first.closed)
        XCTAssertEqual(remote.phase, .failed("ticket refused"))
    }

    func testForgettingDropsTheStudioAndItsKey() {
        let access = ScriptedAccess()
        let store = MemoryStore(kept)
        let remote = controller(access, store)
        remote.forget()
        XCTAssertNil(store.saved)
        XCTAssertEqual(access.forgotten, kept)
        XCTAssertEqual(remote.phase, .unpaired)
    }

    func testTheStudioIsKeptInUserDefaults() throws {
        let suite = "marspot.tests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let store = DefaultsStudioStore(defaults: defaults)
        XCTAssertNil(store.load())
        try store.save(kept)
        XCTAssertEqual(DefaultsStudioStore(defaults: defaults).load(), kept)
        defaults.set(Data("{}".utf8), forKey: "marspot.paired-studio")
        XCTAssertNil(store.load())
        store.clear()
        XCTAssertNil(store.load())
    }

    func testTheCoreBacksOffBoundedly() {
        XCTAssertEqual(reconnectDelay(attempt: 0, spread: 0), 250)
        XCTAssertEqual(reconnectDelay(attempt: 7, spread: 0), 15_000)
        XCTAssertEqual(reconnectDelay(attempt: 8, spread: 0), -1)
        XCTAssertEqual(reconnectDelay(attempt: -1, spread: 0), -1)
    }

    func testPlatformTrustRefusesAnUnreadableChain() {
        XCTAssertEqual(PlatformTrust().verify(chain: [Data([1, 2, 3])], host: "remote.marspot.com"),
                       "The relay sent a certificate iOS cannot read")
    }
}
