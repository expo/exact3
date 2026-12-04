# Local toolchain interface

`exact-toolchain-api` fixes `Pack -> Packed`, `Fetch -> Installed`,
`Manifest { version, commit, target, files, component, parts }`,
`Part { sha256, archive_bytes }`, `Component { Core, Javascript, Browser }`,
`Use { Hostless, WebBuild, Browser }` and `Refusal { code, reason, remedy }`
(`remedy` is what clears it, where the refusal knows; `Refusal::new` makes one with none).
`pack_component` packs prepared regular files; `install_parts` admits the entire
requested set against its use and core pins before fetching any of it.
The archive is `<sha256>.tar.gz`; its manifest cannot contain its own hash.
`app.json` pins the core, whose manifest pins each optional part.

`Target` declares `x86_64-unknown-linux-gnu` and `aarch64-apple-darwin`.
`exact-bootstrap target` prints the compiled-in pack target. The static Linux
bootstrap uses the GNU core's tag.
`exact-bootstrap pack DIRECTORY COMMIT TARGET ORIGIN COMPONENT PARTS_JSON`
packs prepared files with the declared target.
`exact-bootstrap APP ORIGIN CACHE [--verify] -- ARGS...` selects the app's pin
and supplies the installed environment. Each core and part manifest requires a
known target matching the bootstrap. Warm admission reads the manifest and
compares the completion marker with file metadata without reading payloads or
the archive. An entry whose metadata disagrees is compared byte for byte with
its retained archive before launch. `--verify` hashes the core and installed
parts. Contributor commands ignore the pin.
`exact --static-web build APP --out DIRECTORY` preserves the existing builder's
arguments and output; `exact --session APP DIRECTORY` starts the separate
resident. Session launches and release child walks select that explicit mode.

`ReleaseTarget` and `ReleaseReceipt` define the TUF `targets` stream descriptor
and the app's persisted receipt (`sequence`, `targets_sha256`, `root_version`,
`channel`; LLP 1210.007 D1). `exact-toolchain-publish` advances `trust/targets.txt`
conditionally using `exact-trust`. The first qualified commit record selects a
declared target for the stream. Later records, archive manifests and ledger
entries must agree with that target, and the signer can run on either host.
`update(app, origin, check)` runs the same TUF-only admission for the bootstrap
and CLI from the pinned root envelope or `.exact/trust-state.json`.
An origin is a directory or a configured HTTPS URL. The publisher verifies
the full hourly record bound to the pack, and requires a durable backup of
the last signed row before it signs again.

Source ceilings are recorded in `pieces.toml` and LLP 1172.025.001.
Acceptance: `cargo test -p exact-toolchain`; retained mutations are in
`tests/archive.rs`, and for the publisher and updater in `tests/seeds/`,
one patch per closing check, run by `tests/seeds.py`. Manifest, part and cache
checks block. `pack.py` builds a clean commit for its host and writes to a
directory origin under the home directory for one target.
`reading.py DIRECTORY HASH` runs the fifteen-repeat development measurement
through loopback HTTPS. A full Hello reading fails if it misses the web bar.
On macOS the hash must select the current pack. The pack's commit record and
`pack.json` carry `bootstrap_sha256`, which the macOS reading checks against
each cold copy before running it. The browser endpoint is `show web` on both
hosts. `--probe` runs three repeats with the host's usual isolation.
The directory publication check runs
from `loop/tables/units/toolchain-publish.toml`.
