import LocalAuthentication
import XCTest
@testable import MarspotRemote

/// Tells when it is invalidated, which is what dismisses a biometric prompt.
private final class WatchedContext: LAContext, @unchecked Sendable {
    let invalidated = DispatchSemaphore(value: 0)

    override func invalidate() {
        super.invalidate()
        invalidated.signal()
    }
}

final class DeviceKeyTests: XCTestCase {
    func testCancellingASignatureInvalidatesTheContextItsPromptBelongsTo() async throws {
        let context = WatchedContext()
        let prompting = expectation(description: "the signing waits for approval")
        let dismissed = expectation(description: "the prompt was dismissed")
        let signing = Task {
            try await DeviceKey.approved(by: context) { _ in
                prompting.fulfill()
                if context.invalidated.wait(timeout: .now() + 5) == .success { dismissed.fulfill() }
                throw LAError(.appCancel)
            }
        }
        await fulfillment(of: [prompting], timeout: 5)
        signing.cancel()
        await fulfillment(of: [dismissed], timeout: 3)
        do {
            _ = try await signing.value
            XCTFail("a cancelled signing returned a signature")
        } catch {
            XCTAssertTrue(error is CancellationError, "\(error)")
        }
    }
}
