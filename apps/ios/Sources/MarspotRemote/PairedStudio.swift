import Foundation

/// The studio this device paired with and the device key's ID: what a cold
/// start needs to reach it again. None of it is secret; the pairing key is
/// never kept.
public struct PairedStudio: Codable, Equatable, Sendable {
    public let relay: String
    public let route: Data
    public let identity: Data
    public let deviceID: UUID

    public init(studio: RemoteStudio, deviceID: UUID) {
        self.init(relay: studio.relay, route: studio.route, identity: studio.identity, deviceID: deviceID)
    }

    init(relay: String, route: Data, identity: Data, deviceID: UUID) {
        self.relay = relay
        self.route = route
        self.identity = identity
        self.deviceID = deviceID
    }

    public var studio: RemoteStudio {
        RemoteStudio(relay: relay, route: route, identity: identity)
    }

    var isWellFormed: Bool {
        !relay.isEmpty && route.count == 16 && identity.count == 32
    }
}

/// Where the paired studio is kept across launches.
@MainActor
public protocol StudioStore: AnyObject {
    func load() -> PairedStudio?
    func save(_ studio: PairedStudio) throws
    func clear()
}

/// Keeps the paired studio in the app's user defaults.
@MainActor
public final class DefaultsStudioStore: StudioStore {
    private let defaults: UserDefaults
    private let key: String

    public init(defaults: UserDefaults = .standard, key: String = "marspot.paired-studio") {
        self.defaults = defaults
        self.key = key
    }

    public func load() -> PairedStudio? {
        guard let data = defaults.data(forKey: key),
              let studio = try? JSONDecoder().decode(PairedStudio.self, from: data),
              studio.isWellFormed
        else { return nil }
        return studio
    }

    public func save(_ studio: PairedStudio) throws {
        defaults.set(try JSONEncoder().encode(studio), forKey: key)
    }

    public func clear() {
        defaults.removeObject(forKey: key)
    }
}
