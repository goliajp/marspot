import XCTest

private struct Unmet: Error, CustomStringConvertible {
    let description: String
}

/// The whole client against a relay and a marspot-remote on this machine
/// (`apps/e2e/studio.py`), with Face ID answered through the simulator.
/// `log` is the Mac's record of how each connection was proved.
@MainActor
final class RemoteFlowTests: XCTestCase {
    private let app = XCUIApplication()
    private let springboard = XCUIApplication(bundleIdentifier: "com.apple.springboard")
    private let faceID = XCUIApplication(bundleIdentifier: "com.apple.LocalAuthenticationUIService")

    private let unpaired = "Make a pairing code in Marspot on your Mac, then paste it here"
    private let connected = "Connected to your Mac, "

    override func setUp() async throws {
        app.launchEnvironment["MARSPOT_E2E_FORGET_AFTER"] = "0"
        app.launch()
        try await phase(unpaired)
        app.launchEnvironment = [:]
        app.launch()
        try await phase(unpaired)
    }

    override func tearDown() async throws {
        app.terminate()
        _ = try await studio("up")
        _ = try await studio("unmute")
    }

    func testPairingThenResumingWithoutFaceIDThenAColdStartWithIt() async throws {
        let before = try await log()
        try await pair()
        try await expect("the pairing in the log") { try await log() == before + ["pair"] }

        _ = try await studio("down")
        try await leaves(connected)
        _ = try await studio("up")
        try await phase(connected, within: 60, asking: false)
        try await expect("one resume") { try await log() == before + ["pair", "resume"] }

        _ = try await studio("mute")
        try await leaves(connected)
        _ = try await studio("unmute")
        try await phase(connected, within: 60, asking: false)
        try await expect("a second resume") { try await log() == before + ["pair", "resume", "resume"] }

        XCUIDevice.shared.press(.home)
        // with a debugger attached the simulator may keep the app running in the background
        try await expect("the app in the background") { [.runningBackground, .runningBackgroundSuspended].contains(app.state) }
        print("the app's state in the background: \(app.state.rawValue)")
        _ = try await studio("down")
        try await Task.sleep(for: .seconds(3))
        _ = try await studio("up")
        app.activate()
        try await expect("a resume after the app was suspended", within: 90) {
            if isAsking { throw Unmet(description: "Face ID was asked for") }
            return try await log() == before + ["pair", "resume", "resume", "resume"]
        }
        try await phase(connected, asking: false)

        app.terminate()
        app.launch()
        try await asks()
        _ = try await studio("finger/match")
        try await phase(connected)
        try await expect("a device proof") { try await log() == before + ["pair", "resume", "resume", "resume", "full"] }
    }

    func testARefusedFaceCanBeTriedAgainOrGivenUp() async throws {
        let before = try await log()
        let code = try await studio("pair")
        enter(code)
        try await asks()
        try await refuse(thenTap: "cancel")
        try await phase(unpaired)
        try await gone()

        // the code was not spent
        app.buttons["Pair"].tap()
        try await asks()
        try await refuse(thenTap: "try-again")
        try await asks()
        _ = try await studio("finger/match")
        try await phase(connected)
        try await expect("one pairing") { try await log() == before + ["pair"] }
    }

    func testAColdStartRefusedStaysLockedUntilUnlocked() async throws {
        let before = try await log()
        try await pair()
        app.terminate()
        app.launch()
        try await asks()
        try await refuse(thenTap: "cancel")
        try await phase("Locked")
        app.buttons["Unlock"].tap()
        try await asks()
        _ = try await studio("finger/match")
        try await phase(connected)
        try await expect("a pairing and a device proof") { try await log() == before + ["pair", "full"] }
    }

    func testForgettingTheMacDismissesThePrompt() async throws {
        let before = try await log()
        try await pair()
        app.terminate()
        app.launchEnvironment["MARSPOT_E2E_FORGET_AFTER"] = "6"
        app.launch()
        try await asks()
        try await gone()
        try await phase(unpaired)
        // a face shown after that approves nothing
        _ = try await studio("finger/match")
        try await Task.sleep(for: .seconds(3))
        try await phase(unpaired)
        let after = try await log()
        XCTAssertEqual(after, before + ["pair"])
    }

    func testAnApprovalAfterTheMacGaveUpAsksOnceMore() async throws {
        let before = try await log()
        try await pair()
        app.terminate()
        app.launch()
        try await asks()
        // marspot-remote waits ten seconds for a handshake
        try await Task.sleep(for: .seconds(13))
        _ = try await studio("finger/match")
        try await Task.sleep(for: .seconds(3))
        try await asks()
        _ = try await studio("finger/match")
        try await phase(connected)
        try await expect("a pairing and a device proof") { try await log() == before + ["pair", "full"] }
    }

    private var refused: XCUIElement {
        springboard.alerts["com.apple.localauthentication.ax.authentication.alert"]
    }

    private var isAsking: Bool {
        refused.exists || (faceID.state != .notRunning && faceID.otherElements["authentication_ui"].exists)
    }

    private func enter(_ code: String) {
        let field = app.textFields["pairing-code"]
        field.tap()
        field.typeText(code)
        app.buttons["Pair"].tap()
    }

    private func pair() async throws {
        enter(try await studio("pair"))
        try await asks()
        _ = try await studio("finger/match")
        try await phase(connected)
        try await gone()
    }

    private func asks() async throws {
        try await expect("a Face ID prompt") { isAsking }
        // the sensor starts shortly after the prompt is up
        try await Task.sleep(for: .seconds(1))
    }

    private func refuse(thenTap button: String) async throws {
        _ = try await studio("finger/fail")
        try await expect("the refusal") { refused.exists }
        // a tap while the alert is still coming in is lost
        try await Task.sleep(for: .seconds(1))
        refused.buttons["com.apple.localauthentication.ax.authentication.button.\(button)"].firstMatch.tap()
    }

    private func gone() async throws {
        try await expect("no Face ID prompt") { !isAsking }
    }

    /// Wait for the app's phase text to start with `text`; with `asking`
    /// false, fail if Face ID is asked for on the way.
    private func phase(_ text: String, within seconds: Double = 20, asking: Bool = true) async throws {
        try await expect("the phase \"\(text)\"", within: seconds) {
            if !asking && isAsking { throw Unmet(description: "Face ID was asked for") }
            return shown.hasPrefix(text)
        }
    }

    private func leaves(_ text: String) async throws {
        try await expect("the link to be given up", within: 60) { !shown.hasPrefix(text) }
    }

    private var shown: String {
        let text = app.staticTexts["phase"]
        return text.exists ? text.label : ""
    }

    private func expect(_ what: String, within seconds: Double = 20, _ met: () async throws -> Bool) async throws {
        let end = ContinuousClock.now + .seconds(seconds)
        while ContinuousClock.now < end {
            if try await met() { return }
            try await Task.sleep(for: .milliseconds(200))
        }
        throw Unmet(description: "waited \(Int(seconds)) s for \(what); the app shows \"\(shown)\"")
    }

    private func log() async throws -> [String] {
        try await studio("log").split(separator: "\n").map(String.init)
    }

    private func studio(_ command: String) async throws -> String {
        let port = try XCTUnwrap(ProcessInfo.processInfo.environment["MARSPOT_E2E_CONTROL"], "run by bin/test-mobile-ios.sh")
        let (data, response) = try await URLSession.shared.data(from: XCTUnwrap(URL(string: "http://localhost:\(port)/\(command)")))
        XCTAssertEqual((response as? HTTPURLResponse)?.statusCode, 200, command)
        return String(decoding: data, as: UTF8.self)
    }
}
