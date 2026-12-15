# Export a mobile package

Use a trusted worker to compile the app. Use `exact build` in a second
step to check and sign the prepared files. No Expo account is needed.
Nothing here uploads a package, changes store records or provisions a key.

## Prepare on a trusted checkout

Run with Python 3.9 or newer. Give the worker a fresh output location
outside the app. Build from a known revision. Use the Android hybrid
builder's prerequisites, a JDK, an installed stable platform and
`ANDROID_HOME`. Supply a launcher PNG for your own app. The initial
Android product is an arm64 core app without a world renderer.

```sh
python3 -B toolchain/mobile_worker.py android apps/shop \
  --version 1.0.1 --build-number 1 --rehearsal --out /tmp/shop-module
```

Shop uses an example ID. For a real app choose a registered ID in app.json,
replace `--rehearsal` with `--icon /path/to/icon.png` and review the app's
network endpoints and requested permissions. A rehearsal cannot enter the
Submit recipe. Keep source files unchanged until export. The worker
prints JSON with `expect`, the SHA-256 of its input manifest. Save this
value with the approved job. Verify the requested app, source, compiler
revision, plan, version, build and symbol identity before approving.

Pass the directory separately from that approval. For operator-controlled
CI, sign the exact `input.json` with `openssl dgst -sha256 -sign` and
deliver a detached signature. Set `EXACT_WORKER_PUBLIC_KEY` to a previously
trusted PEM public key and `EXACT_WORKER_SIGNATURE` to the signature file.
The publisher verifies both when either is configured. A local approval
alone is recorded as `local-unattested`. Never approve an untrusted transfer
using a digest supplied alongside it.

## Run in CI

In [the CI example](ci-release.yml), bind `IOS_STORE_INPUT` and
`ANDROID_STORE_INPUT` to the prepared directories. For each prefix set
`APPROVAL` from the independent approval record, `OUT` to a fresh path and
`CERT_SHA256` to the approved certificate digest. For example,
`IOS_STORE_CERT_SHA256` identifies the distribution certificate.
Run the export steps only in protected jobs with the matching tools and
signing environment described below. The plan step checks both inputs
before either export. It needs no signing keys. For a worker that signs
its inputs, set `EXACT_WORKER_PUBLIC_KEY` to the trusted key and supply
`IOS_WORKER_SIGNATURE` and `ANDROID_WORKER_SIGNATURE` separately.
Each platform uses the same signature in planning and export.

## Check an approved input

Run the same export command with `--plan` first. It reads the input,
checks its approval and matches the app, source and plan digest. With
`--out` it also rejects an occupied path or one inside the app or worker
directory. It creates no output. A plan without `--store-input` only
describes the build route.

In JSON, `result.store.checked` names the checks that passed.
`result.store.pending` names work that still requires the publisher or
the store. Android checks the base module, 16 KiB alignment and matching
native symbols. The linked manifest and bundle validation wait for export.
iOS checks the archive path, bundle metadata, plan, launch data, icon,
privacy manifest and presence of the executable, signing files and dSYM.
The Mac publisher verifies the device platform, UUIDs, profile and signer.
Both exports check the approved files again before signing. A successful
plan leaves `signed` and `store_qualified` false.

## Export for Play

Use a JDK with `java`, `jarsigner` and `keytool` on PATH. Set
`EXACT_BUNDLETOOL` to [bundletool-all-1.18.3.jar](https://github.com/google/bundletool/releases/tag/1.18.3).
Its SHA-256 is `a099cfa1543f55593bc2ed16a70a7c67fe54b1747bb7301f37fdfd6d91028e29`.
The publisher checks the pin. Set `EXACT_STORE_KEYSTORE`, `EXACT_STORE_ALIAS`
and `EXACT_STORE_PASSWORD` through your release environment. Set
`EXACT_KEY_PASSWORD` only for a separate key password. Set
`EXACT_STORE_CERT_SHA256` to the approved DER upload certificate's hex
digest without separators. Keep private material outside the checkout.

In the matching app directory set `approval` to the independently recorded
digest and run the following commands. Supply `--version` and
`--build-number` to require an exact match.

```sh
exact build android --release --profile play --store-input /tmp/shop-module \
  --expect "$approval" --version 1.0.1 --build-number 1 --out /tmp/shop-play --plan --json
exact build android --release --profile play --store-input /tmp/shop-module \
  --expect "$approval" --version 1.0.1 --build-number 1 --out /tmp/shop-play --json
```

Keep `app.aab`, `symbols.zip`, the R8 mapping when present, and
`receipt.json` together. Save `result.store.receipt_sha256` separately.
Native symbols and mappings can reveal implementation details. Give them
only to the intended diagnostics service. Test the actual splits from
[bundletool](https://developer.android.com/tools/bundletool) on a device.
A local export cannot prove acceptance by Play.

## Prepare on a Mac

```sh
python3 -B toolchain/mobile_worker.py ios-payload apps/shop \
  --version 1.0.1 --build-number 1 --out /tmp/shop-payload
```

This produces an unsigned arm64 device IPA for later signing. The payload
is unsuitable for installation or store submission as it stands. Account
Notes needs host support before it can use this route.

For distribution supply an existing device `.xcarchive` from your trusted
build. Include one signed application, its Exact `hello.plan` and
`launch.exls`, a compiled app icon, a reviewed privacy manifest and its
matching dSYM. Check the compiled plan against the known source revision.
The importer records your approval of the archive. It cannot infer the
source of an arbitrary binary.

Use the same distribution certificate and provisioning profile on the
worker and publisher. Set `EXACT_APPLE_TEAM`, `EXACT_APPLE_PROFILE`
(profile name or UUID) and `EXACT_STORE_CERT_SHA256` (DER certificate).
Use an Apple Distribution identity and a non-debug App Store profile.
The simple product requires a team-based app ID prefix.

```sh
python3 -B toolchain/mobile_worker.py ios-archive "$app" \
  --archive "$archive" --compiler "$revision" --plan-sha256 "$plan_sha" \
  --version 1.0.1 --build-number 1 --out /tmp/device-input
cd "$app"
exact build ios --release --profile app-store --store-input /tmp/device-input \
  --expect "$approval" --out /tmp/ios-store --plan --json
exact build ios --release --profile app-store --store-input /tmp/device-input \
  --expect "$approval" --out /tmp/ios-store --json
```

Use the archive compiler commit and plan digest from the approved build.
Use the new archive approval. Xcode exports locally with manual signing.
Keep the IPA, symbols and receipt. This path still needs a distribution
export and an installation through a test channel to qualify.

## Choose a service

Run these optional recipes from the checkout. They print JSON and never
invoke a provider. Check each listed file, project UUID, slug, app ID and
track before running a printed command from the new directory. Save its
`expect` value and recheck the entire directory with
`python3 -B toolchain/expo_handoff.py verify DIR --expect "$recipe_sha"`.
Review
provider access and costs separately. Any change requires a fresh handoff.

```sh
python3 -B toolchain/expo_handoff.py submit "$release" --expect "$receipt_sha" \
  --project-id "$project" --slug "$slug" --app-id "$id" --out /tmp/submit
python3 -B toolchain/expo_handoff.py appdrop /tmp/shop-payload \
  --expect "$payload_approval" --out /tmp/drop
python3 -B toolchain/expo_handoff.py observe "$release" --expect "$receipt_sha"
python3 -B toolchain/expo_handoff.py inventory "$static"
python3 -B toolchain/expo_handoff.py hosting "$static" --expect "$inventory_sha" \
  --project-id "$project" --slug "$slug" --out /tmp/hosting
```

For Submit on iOS add `--asc-id` with the numeric App Store Connect ID.
Android prepares a draft on the internal track. AppDrop takes the unsigned payload
approval. Observe returns a local correlation record. Hosting uses the
digest from a reviewed static inventory and prepares a preview. Inspect
JSON and text files for content appropriate to publish.

`launch` prints the onboarding URL. `build APP` and `exact-build APP`
report the selected Contract and manifest files and how many files were
excluded. They remain blocked on worker compatibility. No source leaves
the computer. See LLP 1265 for the qualification matrix.

## Rehearse an optional build job

Review `python3 -B toolchain/expo_handoff.py build apps/shop`. Approve
the `source` digest only after checking the selected files and exclusions.
The initial archive includes app.json and visible Contract files. Review
assets and imports separately. Use the full worker for apps with additional
inputs. A project login grants no authority to send source.

```sh
python3 -B toolchain/expo_handoff.py exact-build apps/shop \
  --expect "$source" --out /tmp/exact-build
python3 -B toolchain/expo_handoff.py build apps/shop --expect "$source" \
  --platform android --version 1.0.1 --build-number 1 \
  --project-id "$project" --slug "$slug" --out /tmp/build-job \
  --sdk-url "$public_sdk_url" --sdk-sha256 "$sdk_sha"
```

The first command writes app.tar.gz. The second also writes a credentials-free
EAS Build project. Choose `ios` for an unsigned device payload. The SDK tarball
must supply `bin/exact-mobile-worker` implementing the worker interface above
and its dependencies for the chosen build image. Use a public HTTPS location
without credentials and a separately approved SHA-256. There is no default
hosted SDK. In a disposable copy, place the approved file at `sdk.tar.gz`
and run the generated YAML command locally. Compare the output with a direct
build. Both helpers deliberately keep the hosted operation blocked until the
SDK, worker identity and project are qualified. Treat the compressed output
and approval in the same transfer as untrusted.

## Prepare static update files

After [staging a signed generation](app.md), use the artifact revision
for `stage/candidate.json` as `head_sha`. Preserve the independent trust
checks in the Exact client.

```sh
python3 -B toolchain/expo_handoff.py update stage --expect "$head_sha" \
  --out /tmp/update-root
```

Inspect `update.json` and `blobs/` locally. This prepares a directory
without moving a live channel or connecting a store binary to updates.
