# Marspot Remote for iOS

The `MarspotRemote` Swift package provides the native device key, the relay
connection, the authenticated information-sync session, pairing and reconnect
logic, and SwiftUI views. It targets iOS 17 or later.

## Build

Install the Rust targets `aarch64-apple-ios` and `aarch64-apple-ios-sim` and select
an Xcode installation with both iOS SDKs. From the repository root, build the
static core and then the Swift package:

```sh
apps/ios/bin/build-core.sh
cd apps/ios
xcodebuild -scheme MarspotRemote -destination 'generic/platform=iOS' \
  -derivedDataPath Artifacts/xcode-device CODE_SIGNING_ALLOWED=NO build
xcodebuild -scheme MarspotRemote -destination 'generic/platform=iOS Simulator' \
  -derivedDataPath Artifacts/xcode-simulator ARCHS=arm64 CODE_SIGNING_ALLOWED=NO build
```

Add the local Swift package to the host app and include `NSFaceIDUsageDescription`
in the app's Info.plist. A physical device with enrolled Face ID or Touch ID is
required to use the device key.

## Connect

The simplest host keeps one `RemoteController` at the process root and shows
`RemoteRootView`:

```swift
let controller = RemoteController(access: SessionAccess(), store: DefaultsStudioStore())
RemoteRootView(controller: controller) { /* connected content */ }
```

- Pairing: the view takes a pairing code from Studio (typed or pasted). The
  controller creates a Secure Enclave device key, connects to the relay named in
  the code, pairs, and keeps the studio's relay, route, identity and the device
  key's ID in user defaults. A failed pairing keeps nothing.
- Cold start: with a paired studio the view connects once on its own; Face ID
  or Touch ID approves the device proof.
- Reconnect: when the relay connection drops, the controller resumes the
  session with the launch's in-memory ticket, without a new biometric approval,
  waiting between attempts with the core's bounded backoff. Refusals and
  untrusted certificates are not retried.
- Forget: the view offers "Forget this Mac" in every phase of a paired studio.
  It calls `stopAndForget()`, which ends a running connection or reconnect
  before dropping the pairing; custom views start work with `startUnlock()` and
  `startPairing(code:)` so that it can.
- Trust: the relay's certificate chain is checked with `SecTrust` and an SSL
  policy for the relay's host name. Verification cannot be turned off.

Lower-level pieces stay available: `RelayLink.open(_:)` is the relay
connection, `RemoteSession.pair(code:device:openLink:)`,
`RemoteSession.connect(over:studioIdentity:device:)` and `resume(over:)` the
session, and `ColdStartView` a locked root for custom flows.

## Test

The unit tests run on an iOS Simulator:

```sh
cd apps/ios
xcodebuild -scheme MarspotRemote -destination 'platform=iOS Simulator,name=<device>' \
  -derivedDataPath Artifacts/xcode-simulator ARCHS=arm64 CODE_SIGNING_ALLOWED=NO test
```

`bin/test-mobile-ios.sh` runs the whole client in a simulator it creates and
deletes: a relay and `marspot-remote` on the same Mac, a relay certificate
from a throwaway root that only that simulator trusts, and Face ID answered
through the simulator. It covers pairing, cold start, resuming after the relay
restarts or the network drops packets, and Face ID approved, refused,
cancelled and dismissed by the app. The simulator does not make keys that
need biometrics, so there the host app (`E2E/`) signs with a key that is not
in the Secure Enclave after asking for Face ID itself; a physical device is
still needed to check the Secure Enclave key.

