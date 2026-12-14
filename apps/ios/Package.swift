// swift-tools-version: 6.0
import PackageDescription

let package = Package(
    name: "MarspotRemote",
    platforms: [.iOS(.v17)],
    products: [.library(name: "MarspotRemote", targets: ["MarspotRemote"])],
    targets: [
        .binaryTarget(
            name: "MarspotRemoteCore",
            path: "Artifacts/MarspotRemoteCore.xcframework"
        ),
        .target(name: "MarspotRemote", dependencies: ["MarspotRemoteCore"]),
        .testTarget(name: "MarspotRemoteTests", dependencies: ["MarspotRemote"]),
    ]
)
