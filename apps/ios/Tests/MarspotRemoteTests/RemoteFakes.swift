import Foundation
@testable import MarspotRemote

struct Plain: LocalizedError {
    let text: String
    var errorDescription: String? { text }
}

func offline() -> RemoteLinkError {
    RemoteLinkError(status: RemoteLinkError.offline, reason: "studio offline; last seen 17", retryable: true)
}

func refused() -> RemoteLinkError {
    RemoteLinkError(status: RemoteLinkError.refused, reason: "studio refused: pairing-closed", retryable: false)
}

func lost() -> RemoteLinkError {
    RemoteLinkError(status: 24, reason: "wt: connection lost", retryable: true)
}

let kept = PairedStudio(relay: "relay.example:4433", route: Data(repeating: 1, count: 16),
                                identity: Data(repeating: 2, count: 32), deviceID: UUID())

/// The controller's clock in a test: sleeps and connections move it on.
@MainActor
final class Clock {
    var ms: Int64 = 0
}

/// A connection that hands out its messages, then fails with `end` after
/// staying up `upMs` on `clock`.
@MainActor
final class FakeConnection {
    let name: String
    var messages: [String]
    let end: Error
    let clock: Clock?
    let upMs: Int64
    var closed = false

    init(_ name: String, _ messages: [String], end: Error, clock: Clock? = nil, upMs: Int64 = 0) {
        self.name = name
        self.messages = messages
        self.end = end
        self.clock = clock
        self.upMs = upMs
    }
}

enum Outcome {
    case connection(FakeConnection)
    case failure(Error)
    /// a resume the studio accepted whose link then failed before it was used
    case resumedThenFailed(FakeConnection, Error)
}

/// Each call takes the next scripted outcome.
@MainActor
final class ScriptedAccess: StudioAccess {
    var opens: [Outcome] = []
    var resumes: [Outcome] = []
    var pairs: [Outcome] = []
    var calls: [String] = []
    var forgotten: PairedStudio?

    func pair(code: String) async throws -> (PairedStudio, FakeConnection) {
        calls.append("pair \(code)")
        return (kept, try take(&pairs))
    }

    func open(_ studio: PairedStudio) async throws -> FakeConnection {
        calls.append("open")
        return try take(&opens)
    }

    func resume(
        _ previous: FakeConnection,
        _ studio: PairedStudio,
        resumed: (FakeConnection) -> Void
    ) async throws -> FakeConnection {
        calls.append("resume \(previous.name)")
        if case .resumedThenFailed(let connection, let error) = resumes.first {
            resumes.removeFirst()
            resumed(connection)
            throw error
        }
        return try take(&resumes)
    }

    func receive(_ connection: FakeConnection) async throws -> Data? {
        guard !connection.messages.isEmpty else {
            connection.clock?.ms += connection.upMs
            throw connection.end
        }
        return Data(connection.messages.removeFirst().utf8)
    }

    func close(_ connection: FakeConnection) {
        connection.closed = true
    }

    func forget(_ studio: PairedStudio) {
        forgotten = studio
    }

    private func take(_ script: inout [Outcome]) throws -> FakeConnection {
        switch script.removeFirst() {
        case .connection(let connection): return connection
        case .failure(let error), .resumedThenFailed(_, let error): throw error
        }
    }
}

@MainActor
final class MemoryStore: StudioStore {
    var saved: PairedStudio?

    init(_ saved: PairedStudio? = nil) {
        self.saved = saved
    }

    func load() -> PairedStudio? { saved }
    func save(_ studio: PairedStudio) throws { saved = studio }
    func clear() { saved = nil }
}
