import Foundation

/// The real calls behind `RemoteController`: a Secure Enclave device key, the
/// relay link from the native core, and the authenticated session over it.
/// Once connected the app follows the pane list.
@MainActor
public final class SessionAccess: StudioAccess {
    private let openLink: @MainActor (RemoteStudio) async throws -> any RemoteLink

    public convenience init(trust: PlatformTrust = PlatformTrust()) {
        self.init { try await RelayLink.open($0, trust: trust) }
    }

    /// Run the sessions over the calls `openLink` opens.
    init(openLink: @escaping @MainActor (RemoteStudio) async throws -> any RemoteLink) {
        self.openLink = openLink
    }

    public func pair(code: String) async throws -> (PairedStudio, RemoteSession) {
        let device = try DeviceKey.create()
        do {
            let (studio, session) = try await RemoteSession.pair(code: code, device: device, openLink: openLink)
            try await follow(session)
            return (PairedStudio(studio: studio, deviceID: device.id), session)
        } catch {
            try? DeviceKey.remove(id: device.id)
            throw error
        }
    }

    public func open(_ studio: PairedStudio) async throws -> RemoteSession {
        let device = try DeviceKey.load(id: studio.deviceID)
        let link = try await openLink(studio.studio)
        let session = try await RemoteSession.connect(over: link, studioIdentity: studio.identity, device: device)
        try await follow(session)
        return session
    }

    public func resume(
        _ previous: RemoteSession,
        _ studio: PairedStudio,
        resumed: (RemoteSession) -> Void
    ) async throws -> RemoteSession {
        let link = try await openLink(studio.studio)
        let session = try await previous.resume(over: link)
        resumed(session)
        // a link failure here leaves the session closed and resumable; the
        // controller resumes it next or closes it
        try await session.follow(.panes)
        return session
    }

    public func receive(_ connection: RemoteSession) async throws -> Data? {
        try await connection.nextMessage()
    }

    public func close(_ connection: RemoteSession) {
        connection.close()
    }

    public func forget(_ studio: PairedStudio) {
        try? DeviceKey.remove(id: studio.deviceID)
    }

    private func follow(_ session: RemoteSession) async throws {
        do {
            try await session.follow(.panes)
        } catch {
            session.close()
            throw error
        }
    }
}
