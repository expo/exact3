# Recipe: phone release builds

Run `exact build` in the app directory (`exact help build` lists every flag).
Pass `--json` for the structured result envelope (target, flavor, profile,
`build_mode`, artifact paths, and diagnostics). Progress events print on stderr.

**Check readiness first:**

```sh
exact setup --check
```

`exact setup --check` checks the host triple and readiness for Web, iOS, macOS,
and Android builds.

**Inspect iOS stampability and release requirements without building or downloading hosts:**

```sh
exact build ios --plan --json
exact build ios --release --plan --json
```

**iOS Simulator development build** (stamps onto a prebuilt `ios-sim-host`):

```sh
exact build ios --sdk simulator --json
```

Add `--out <dir>` to choose the output directory, or `--host-pack <dir>` to
supply a local unpacked host pack.

**iOS Device development build** (stamps onto a prebuilt `ios-dev-host`):

```sh
exact build ios --sdk device --json
```

On macOS, `codesign` signs the stamped bundle; on hosts without Apple codesign
(or to produce an unsigned `.app` and `entitlements.plist`), pass `--unsigned`:

```sh
exact build ios --sdk device --unsigned --json
```

Override bundle metadata without mutating `app.json` via `--bundle-id`,
`--version`, and `--build-number`.

**iOS release builds** cannot stamp prebuilt development hosts: `--release`
requires per-app dead-stripped catalogue linking on macOS with Xcode (or a
configured `EXACT_REMOTE_IOS_HOST`), and produces the privacy manifest and
sidecar symbol archive (`exact symbolicate <fault.json> --symbols <archive.json>`).

**Android builds:**

```sh
exact build android --profile play --release --json
```

`--profile` selects the distribution profile (`app-store`, `play`, `enterprise`,
`app-drop`, or `direct`).

With [Play App Signing](https://support.google.com/googleplay/android-developer/answer/9842756),
you supply the upload key and Google holds the app signing key for APKs
delivered to users. `exact build` produces local build outputs and uploads
nothing to Play.

**Signed OTA updates:** publish with `exact push --profile <profile>` (pass
`--recovery` and `--candidate` evolution manifests to verify rollback safety
before publishing).
