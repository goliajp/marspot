# Marspot Remote for iOS

The `MarspotRemote` Swift package provides the native device key, authenticated
information-sync session, and SwiftUI cold-start view. It targets iOS 17 or
later. The host app supplies the routed grpcx relay call and its paired studio
configuration.

## Build

Install the Rust targets `aarch64-apple-ios` and `aarch64-apple-ios-sim` and select
an Xcode installation with both iOS SDKs. From the repository root, build the
static core and then the Swift package:

```sh
studio-build apps/ios/bin/build-core.sh
cd apps/ios
studio-build xcodebuild -scheme MarspotRemote -destination 'generic/platform=iOS' \
  -derivedDataPath Artifacts/xcode-device CODE_SIGNING_ALLOWED=NO build
studio-build xcodebuild -scheme MarspotRemote -destination 'generic/platform=iOS Simulator' \
  -derivedDataPath Artifacts/xcode-simulator ARCHS=arm64 CODE_SIGNING_ALLOWED=NO build
```

Add the local Swift package to the host app and include `NSFaceIDUsageDescription`
in the app's Info.plist. A physical device with enrolled Face ID or Touch ID is
required to use the device key.

## Connect

- During pairing, create a `DeviceKey` and pass it with the code from Studio to
  `RemoteSession.pair(code:device:openLink:)`. Open the relay call using the
  supplied relay address and route. Once pairing succeeds, keep the returned
  studio configuration and the device ID for future launches. Call
  `DeviceKey.remove` if enrollment is abandoned or the device is unpaired.
- On a paired cold start, load the key by ID and open the relay call for the
  stored route. Pass the pinned studio identity and device key to
  `RemoteSession.connect`. The link carries one complete Marspot message per
  send or receive, without relay control messages or outer frame lengths.
- Keep a single `ColdStartClient` at the process root. Its connection closure
  returns only after the studio accepts the hardware-backed proof. Use
  `ColdStartView` to present the connected content and hide it while the scene is
  inactive. The connected content can follow panes and conversations and read
  the core's decoded JSON messages.
- After a disconnect in the same app process, keep the closed `RemoteSession`
  and call `resume(over:)` with a fresh relay call for the same studio. The
  method authenticates with the process's launch ticket and returns a new session.
  Reopen the desired subscriptions on that session.

The host app supplies the relay transport and decides when to reconnect.
