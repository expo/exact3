# LLP 1265: Optional Expo services for Exact

**Type:** Research
**Status:** Draft, 2026-12-14
**Systems:** Release engineering, mobile hosts, previews, web deployment, diagnostics
**Related:** LLP 1207 D5, LLP 1209.002 D2, LLP 1209.002.000, LLP 1209.004, LLP 1242

## Question

Can the same Shop release go to a store from a laptop, a private build worker
or Expo, with the same runtime and the same evidence? Can a Notes developer
use only the preview service? The release lane owns the experiments for Shop
and Notes on 2026-12-14. A developer who opts out pays zero new app bytes,
needs no Expo login and can still export locally.

## Findings

| Boundary | Evidence | Decision |
|---|---|---|
| Native build | A development APK and a stripped Apple device bundle lack the inputs publishers need. | Cut a worker handoff before development signing. Finalize under the publisher's control (LLP 1265.000). |
| Expo Build and Workflows | [Custom jobs](https://docs.expo.dev/custom-builds/schema/) take explicit steps. A build profile can name a file in the [EAS configuration](https://docs.expo.dev/eas/json/). | Evaluate a custom job as the worker itself, with a pinned SDK (LLP 1265.001). |
| Expo Submit | [Submission](https://docs.expo.dev/submit/introduction/) accepts a local binary. The CLI exposes a path, platform and profile. | This is the smallest useful integration. Keep the exact signed bytes through submission (LLP 1265.002). |
| Expo Launch | [Launch](https://expo.dev/services/launch) starts from a repository and guides Apple setup. A prebuilt Exact archive import is unconfirmed. | Offer onboarding and a compatibility decision (LLP 1265.003). |
| AppDrop | The distribution client accepts an IPA and Android packages. An AAB may become a new APK. | Keep preview identity separate (LLP 1265.004). |
| Exact Build | The service builds an unsigned iOS preview from a source archive. Server SDK compatibility with this checkout remains unproved. | Negotiate the SDK and source format before sending anything (LLP 1265.005). |
| Expo Update | [Runtime versions](https://docs.expo.dev/eas-update/runtime-versions/) and [code signing](https://docs.expo.dev/eas-update/code-signing/) solve related problems. An Exact generation also binds a binary envelope, grants and durable state. | Keep the Exact verifier and prototype a separate origin (LLP 1265.006). |
| Expo Observe | [Observe](https://docs.expo.dev/eas/observe/introduction/) describes an SDK and root component. No general ingestion contract for these hosts is established. | Export release correlation locally and agree on an ingest contract before adding a runtime hook (LLP 1265.007). |
| Hosting, simulators and other services | [Hosting](https://docs.expo.dev/eas/hosting/introduction/) takes a web export. A simulator build has a different ABI from a device app. | Test static hosting first. Treat cloud devices, metadata, notifications and environment management separately (LLP 1265.008). |

## Release path

1. A pinned worker compiles the admitted app. Keep the compiled plan and
   matching symbol files. The author never needs Cargo.
2. The publisher approves the requested identity and version, checks the input and
   signs in an explicit environment. Keep the binary, symbol archive and
   receipt together. The digest identifies bytes. Provenance needs a trusted
   worker or independently approved digest.
3. The operator can stop there, hand the binary to Submit or use platform
   tooling. A provider job ID, store acceptance, installation and recovery
   are distinct observations. A returned URL proves none of the later steps.

## Which paths work?

A local worker can prepare Shop for Play signing. The iOS worker can
prepare an unsigned Shop device payload or a device archive. There is no evidence of a store
install or of a cloud service compiling the same product. Notes needs
support for account completions and collections in the device host.
Keep those requirements visible even when the client accepts the file.

| Operation | Input and transformation | Authority or cost | Evidence available here | Status |
|---|---|---|---|---|
| Play | App to base module to signed AAB | SDK worker, upload key | Rehearsal signature, splits, two cold launches and an in-place upgrade | Local rehearsal |
| App Store | Source or imported archive to IPA | Mac, distribution team, profile and certificate | Unsigned device archive with matching symbols. Distribution export awaits a real identity | Blocked |
| EAS Build test APK | Approved rehearsal module to universal APK | Linked project and one hosted job | Downloaded APK launched on hardware. DEX, arm64 library and assets matched the local module | Hosted rehearsal |
| EAS Build and Workflows | Selected sources to a compiled module | Project, hosted SDK, build time and a trustworthy job record | Local job definition and compilation, hosted SDK and attestation missing | Blocked |
| EAS Submit | Approved package copied byte for byte | Linked project, store role, upload and processing | Isolated configurations and explicit path | Recipe |
| Expo Launch | Project onboarding | Apple and project setup | Public entry point, archive import unknown | Recipe |
| AppDrop | Unsigned device IPA to a shared, potentially re-signed app | Upload permission, audience and device pairing | Local payload verification and upload command | Recipe |
| Exact Build | Selected Contract files to an unsigned IPA | Separate service access, SDK and worker time | Approved source archive, SDK version unverified | Blocked |
| EAS Update | Transport Exact metadata and blobs without changing them | Channel configuration, bandwidth and runtime selection | No qualified transport or rollback chain | Blocked |
| Exact Updates | One static generation or a coordinated local release set | Independent signers and storage | Web and native delivery clients open signed content (LLP 1265.006) | Local |
| Expo Observe | Release receipt to a correlation record | Local hashing, provider ingest needs separate consent and retention policy | Local record only | Local |
| EAS Hosting | Static files copied byte for byte | Project, preview deployment and bandwidth | Local file inventory and command | Recipe |

Local means a result can be inspected without an account. Recipe means
a human must check the destination and run a provider command. Blocked
means the helper will not produce an upload command. The interface is one
receipt and a set of offline recipes. The helper never runs provider jobs.
Use the [operator guide](../toolchain/guides/store.md) for commands.

## Device evidence

For Shop on one arm64 Android 16 phone, install builds 1 and 2 using
bundletool, keeping the same rehearsal key. The second build retained
the first install time and per-app language preference. Its base and
arm64 split hashes matched the extracted APKs. Search and Cart rendered.
Shop requests products from an example host. The empty cart does not
establish that business data survives. The device used 4 KiB pages.
A separate Shop fixture with the native item entry module persists a
search term across two same-signer rehearsal APKs on arm64 hardware.
The second build displays the saved value. A controlled throw in a third
build retraces to the correct provider method and source line. The Kotlin
filename in the mapping is the staged name. These checks cover a fixture.
Keep a 16 KiB hardware run and a store-delivered upgrade outstanding.

## Confidence and limits

Qualify each store independently by installing the processed build,
checking cold launch and a retained write, then upgrading through the
store without losing the write. Track app ID, version, build number,
embedded plan digest and ELF build ID or Mach-O UUID. A store may sign
or split a package. Keep its install evidence separate from upload bytes.
Qualify updates and recovery separately. Success with one service confers
no availability on another. The next hosted experiment is submission to
a designated test track after the app and credentials are approved.
