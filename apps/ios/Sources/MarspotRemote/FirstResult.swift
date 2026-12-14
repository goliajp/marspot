import os

/// Resumes a continuation with the first result it is given, drops the rest.
final class FirstResult<T: Sendable>: Sendable {
    typealias Waiting = CheckedContinuation<Result<T, Error>, Never>

    private enum State {
        case idle
        case waiting(Waiting)
        case settled
    }

    private let state = OSAllocatedUnfairLock(initialState: State.idle)

    /// False when a cancel came first: `continuation` has been resumed.
    func wait(_ continuation: Waiting) -> Bool {
        let waits = state.withLock { state in
            guard case .idle = state else { return false }
            state = .waiting(continuation)
            return true
        }
        if !waits { continuation.resume(returning: .failure(CancellationError())) }
        return waits
    }

    func settle(_ result: Result<T, Error>) {
        let before = state.withLock { state in
            defer { state = .settled }
            return state
        }
        if case .waiting(let continuation) = before { continuation.resume(returning: result) }
    }
}
