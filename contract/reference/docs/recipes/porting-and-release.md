# Recipe: porting an app, a release build, splitting the work

**Name the app in `app.json` before the first build:** set `app.id` and `app.name`
to the target bundle identifier and display name. Changing the bundle id makes the
next native build cold and leaves the old app installed on simulators or devices.
Check target admission for each platform you ship with `exact check web`,
`exact check ios`, `exact check macos`, and `exact check android`.

**Driving and comparing on iOS.** Use `exact dev ios` for live reload on an iOS
Simulator, or drive a deterministic iOS session with `exact open ios /`,
`exact press ios <test-id>`, `exact type ios <test-id> --text <value>`, and
`exact show ios` ([driving iOS](ios-driving.md)).

**What ships.** `exact build ios --release --plan --json` inspects release build
requirements and native blockers without downloading hosts; release iOS builds
use per-app dead-stripped catalogue linking on macOS with Xcode (or a configured
`EXACT_REMOTE_IOS_HOST`), and emit `PrivacyInfo.xcprivacy` and a sidecar symbol
archive (`exact symbolicate <fault.json> --symbols <archive.json>`). For
development-flavor simulator or device bundles, `exact build ios --sdk simulator`
or `exact build ios --sdk device` stamps a prebuilt host (`--unsigned` when
codesigning is unavailable; [mobile builds](mobile-build.md)). On macOS,
`exact build macos --release [--dmg] [--sign-identity <id>]` produces a native
AppKit `.app` bundle (and optional `.dmg`). On the web, `exact build web --release`
or `exact --static-web build . --out dist` publishes the static bundle.

Add app-specific required-reason disclosures in `PrivacyInfo.xcprivacy` beside
`app.json`. If a simulator launch is unexpectedly slow because UIKit's
accessibility runtime was left enabled, clear those defaults:

```sh
for k in AutomationEnabled AccessibilityEnabled ApplicationAccessibilityEnabled; do xcrun simctl spawn <udid> defaults delete com.apple.Accessibility $k; done
```

Time the installed bundle directly with `xcrun simctl launch --console-pty <udid> <bundle id>`
after building with `exact build ios --sdk simulator`.

**Contract's sampler, MIDI and transport** ([guide](../contract-for-agents.md#sound-midi-and-media)):
do not replace them in a native module. Continuous or synthesized sound Contract lacks may use
a GPU/audio crate on the native game track, with session and lifecycle handling and no
Contract sound journal.

**Splitting a port among helpers:** commit the seam between the halves first (the shared types,
the package or source interface), then run helpers in parallel from that commit,
owning their half and stubbing none of another's. Keep test screens off branches you merge.
