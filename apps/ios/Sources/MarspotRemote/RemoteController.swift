import Foundation
import LocalAuthentication
import Observation

/// What the app shows about its studio connection.
public enum RemotePhase: Equatable, Sendable {
    /// No studio is paired: the pairing form.
    case unpaired
    case pairing
    /// Paired and not connected; unlocking asks for a fresh device proof.
    case locked
    /// A fresh authenticated open; the value counts retries.
    case connecting(attempt: Int)
    case connected
    /// The link dropped; resuming with this launch's ticket, no proof needed.
    case reconnecting(attempt: Int)
    /// Waiting before retry `attempt`, after `reason`.
    case waiting(attempt: Int, delayMs: Int64, reason: String)
    /// Stopped on `reason`; the person decides what next.
    case failed(String)
}

/// How the controller reaches the studio; the app supplies the real calls.
@MainActor
public protocol StudioAccess: AnyObject {
    associatedtype Connection: AnyObject

    func pair(code: String) async throws -> (PairedStudio, Connection)
    func open(_ studio: PairedStudio) async throws -> Connection
    /// Resume `previous` after its link ended, calling `resumed` with the new
    /// connection as soon as the studio accepted it, before anything else is
    /// sent on it. A failure that waiting can mend leaves the last connection
    /// handed out resumable: `previous`, or the one given to `resumed`.
    func resume(
        _ previous: Connection,
        _ studio: PairedStudio,
        resumed: (Connection) -> Void
    ) async throws -> Connection
    /// The next message; throws once the link ends.
    func receive(_ connection: Connection) async throws -> Data?
    func close(_ connection: Connection)
    func forget(_ studio: PairedStudio)
}

/// The connection's state machine. Cold start shows `.locked` for a paired
/// studio; `unlock` opens it, retrying what a wait can mend with a bounded
/// backoff (`delayFor` gives nil once the attempts are used up). A link that
/// drops is resumed the same way; one that cannot be goes back to `.locked`
/// or `.failed`. The attempt count runs on across resumes and starts over
/// only once a connection stayed up `stableMs` by `now`, so a link that
/// connects and drops at once still backs off and stops.
@MainActor
@Observable
public final class RemoteController<Access: StudioAccess> {
    public private(set) var phase: RemotePhase
    public private(set) var studio: PairedStudio?
    public private(set) var messages = 0

    @ObservationIgnored private let access: Access
    @ObservationIgnored private let store: StudioStore
    @ObservationIgnored private let delayFor: (Int) -> Int64?
    @ObservationIgnored private let sleep: (Int64) async throws -> Void
    @ObservationIgnored private let describe: (Error) -> String?
    @ObservationIgnored private let onMessage: (Data) -> Void
    @ObservationIgnored private let now: () -> Int64
    @ObservationIgnored private let stableMs: Int64
    @ObservationIgnored private var busy = false
    @ObservationIgnored private var running: Task<Void, Never>?

    public init(
        access: Access,
        store: StudioStore,
        delayFor: @escaping (Int) -> Int64? = RemoteDefaults.coreDelay,
        sleep: @escaping (Int64) async throws -> Void = { try await Task.sleep(for: .milliseconds($0)) },
        describe: @escaping (Error) -> String? = RemoteDefaults.describe,
        onMessage: @escaping (Data) -> Void = { _ in },
        now: @escaping () -> Int64 = { Int64(ProcessInfo.processInfo.systemUptime * 1000) },
        stableMs: Int64 = RemoteDefaults.stableMs
    ) {
        self.access = access
        self.store = store
        self.delayFor = delayFor
        self.sleep = sleep
        self.describe = describe
        self.onMessage = onMessage
        self.now = now
        self.stableMs = stableMs
        let kept = store.load()
        studio = kept
        phase = kept == nil ? .unpaired : .locked
    }

    /// Run `unlock` in a task that `stopAndForget` can end.
    public func startUnlock() {
        start { await $0.unlock() }
    }

    /// Run `pair` in a task that `stopAndForget` can end.
    public func startPairing(code: String) {
        start { await $0.pair(code: code) }
    }

    /// End a running connection or reconnect, wait until it has closed, then
    /// drop the pairing.
    public func stopAndForget() async {
        while let task = running {
            task.cancel()
            await task.value
        }
        forget()
    }

    private func start(_ action: @escaping @MainActor (RemoteController) async -> Void) {
        guard running == nil else { return }
        running = Task {
            await action(self)
            running = nil
        }
    }

    /// Pair with a code from Studio, then stay connected.
    public func pair(code: String) async {
        guard !busy, studio == nil else { return }
        busy = true
        defer { busy = false }
        phase = .pairing
        let result: (PairedStudio, Access.Connection)
        do {
            result = try await access.pair(code: code.trimmingCharacters(in: .whitespacesAndNewlines))
        } catch {
            phase = describe(error).map(RemotePhase.failed) ?? .unpaired
            return
        }
        do {
            try store.save(result.0)
        } catch {
            access.close(result.1)
            phase = failure(error)
            return
        }
        studio = result.0
        await serve(result.0, result.1)
    }

    /// Open the paired studio with a fresh device proof, then stay connected.
    public func unlock() async {
        guard let paired = studio, !busy else { return }
        busy = true
        defer { busy = false }
        guard let opened = await retrying(RemotePhase.connecting, { try await self.access.open(paired) }) else { return }
        await serve(paired, opened.0)
    }

    /// Drop the pairing; the next start shows the pairing form. Nothing
    /// happens while a connection runs: `stopAndForget` ends it first.
    public func forget() {
        guard let paired = studio, !busy else { return }
        store.clear()
        access.forget(paired)
        studio = nil
        messages = 0
        phase = .unpaired
    }

    private func serve(_ paired: PairedStudio, _ first: Access.Connection) async {
        var connection = first
        // failed attempts and short-lived connections since one last stayed up
        var retry = 0
        while true {
            phase = .connected
            let upSince = now()
            let ended: Error
            do {
                while true {
                    if let message = try await access.receive(connection) {
                        messages += 1
                        onMessage(message)
                    }
                }
            } catch {
                ended = error
            }
            if ended is CancellationError || !Self.canMend(ended) {
                access.close(connection)
                phase = ended is CancellationError ? .locked : failure(ended)
                return
            }
            let previous = connection
            if now() - upSince >= stableMs {
                retry = 0
            } else {
                guard let wait = delayFor(retry) else {
                    access.close(previous)
                    phase = failure(ended)
                    return
                }
                retry += 1
                phase = .waiting(attempt: retry, delayMs: wait, reason: describe(ended) ?? "\(ended)")
                do {
                    try await sleep(wait)
                } catch {
                    access.close(previous)
                    phase = .locked
                    return
                }
            }
            // a resume the studio accepted is the source of the next one, even if its link failed at once
            var source = previous
            guard let resumed = await retrying(RemotePhase.reconnecting, from: retry, {
                try await self.access.resume(source, paired) { next in
                    self.access.close(source)
                    source = next
                }
            }) else {
                access.close(source)
                return
            }
            (connection, retry) = resumed
        }
    }

    /// Run `attempt` until it succeeds, waiting between tries while the
    /// failure can mend, counting retries from `first`. The result and the
    /// count it reached, or nil after a failure that cannot mend, or once
    /// the retries are used up, with the phase saying why.
    private func retrying<T>(
        _ trying: (Int) -> RemotePhase,
        from first: Int = 0,
        _ attempt: () async throws -> T
    ) async -> (T, Int)? {
        var retry = first
        while true {
            phase = trying(retry)
            do {
                return (try await attempt(), retry)
            } catch is CancellationError {
                phase = .locked
                return nil
            } catch {
                guard Self.canMend(error), let wait = delayFor(retry) else {
                    phase = failure(error)
                    return nil
                }
                retry += 1
                phase = .waiting(attempt: retry, delayMs: wait, reason: describe(error) ?? "\(error)")
                do {
                    try await sleep(wait)
                } catch {
                    phase = .locked
                    return nil
                }
            }
        }
    }

    private func failure(_ error: Error) -> RemotePhase {
        describe(error).map(RemotePhase.failed) ?? .locked
    }

    private static func canMend(_ error: Error) -> Bool {
        (error as? RemoteLinkError)?.retryable == true
    }
}

/// The defaults the app's controller uses.
public enum RemoteDefaults {
    /// How long a connection must stay up before reconnects count from zero again.
    public static let stableMs: Int64 = 30_000

    /// The core's bounded backoff, spread at random.
    public static func coreDelay(_ attempt: Int) -> Int64? {
        let wait = reconnectDelay(attempt: attempt, spread: Double.random(in: 0..<1))
        return wait < 0 ? nil : wait
    }

    /// A failure as the app shows it; nil when the person cancelled.
    public static func describe(_ error: Error) -> String? {
        if let error = error as? LAError, [.userCancel, .appCancel, .systemCancel].contains(error.code) {
            return nil
        }
        if let error = error as? LocalizedError, let description = error.errorDescription {
            return description
        }
        return error.localizedDescription
    }
}
