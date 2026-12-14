# Local toolchain

`python3 toolchain/pack.py DIRECTORY` builds a clean commit with the pinned Rust
and prepares three archives in a directory origin under the home directory.
The packer builds for its host on Linux x86-64 or ARM64, Apple Silicon, and
Windows x64. On macOS it verifies that `exact-bootstrap`, `bin/exact`, and
`bin/bun` each include an ARM64 Mach-O slice, link only
`/usr/lib/` and `/System/Library/Frameworks/`, and pass `codesign --verify --strict`.

On Linux the core uses GNU libc and the static bootstrap uses musl for the
same architecture. Install the matching Rust musl target and set
`CC_aarch64_unknown_linux_musl` or `CC_x86_64_unknown_linux_musl` to a C
compiler for that target, such as the host's `musl-gcc`. With Zig, use a
wrapper that drops the Rust target argument and passes the matching
`-target aarch64-linux-musl` or `-target x86_64-linux-musl` to `zig cc`.

Entries, ownership,
timestamps, modes and gzip metadata are fixed. Two packs of the same
prepared artifacts have identical bytes.
`pack.json` records raw tar, compressed and per-file sizes. Individual gzip
sizes do not sum to the archive's size.

Install the release builder target with `rustup target add wasm32-unknown-unknown`.
The packer builds the web gesture runtime for that target and
pins it as `web-motion`. The first static build with a gesture installs
this part. A plain Hello build downloads only core. Release builders need the
WebAssembly Rust target from `rust-toolchain.toml`.

To publish the managed compiler, pass `--managed-rust DIRECTORY` or set
`EXACT_TOOLCHAIN_MANAGED_RUST` for an hourly pack. Prepare the archive tree
under `DIRECTORY/rust`, with the release compiler at `bin/rustc` (Windows
uses `bin/rustc.exe`), its runtime libraries and the standard libraries for
the app targets. Include Cargo in the same `bin` directory for Cargo builds.
The packer checks the host commands and pins the compiler archive's digest
and compressed size in both core and the release record. A core-only install
downloads zero compiler bytes.

Include Cargo, the host's `rust-lld` and the
`wasm32-unknown-unknown` standard library to publish the optional `web-bake`
part. The packer uses the staged compiler to build the target plan libraries
and packages them with the native evaluator. Hello and TypeScript-only apps
fetch neither part.

The core contains one Exact executable, `bin/exact`, the generated reference and
unchanged hello and notes examples. `exact --static-web build APP --out DIRECTORY`
runs the existing static builder. `exact --session APP DIRECTORY` starts the
resident as a separate process. The launcher and release verifier select that mode
explicitly on the running executable, including when it has been renamed.
The archive never accepts another Exact executable or a supplied link.

The core manifest pins two optional parts by their own SHA-256 and compressed
size. `javascript` contains Bun, used by the browser session driver. `browser`
contains the session helper, its relative module imports, app schema and wire-format table.
`exact open web` requires both parts. Static building measures Brotli inside
Exact and fetches no parts; hostless hello also needs neither.
A part absent from the core manifest, or not required by the requested use, is
refused before fetching. A wrong hash, size, component or revision is refused
before its code runs. Fetches are printed as stages on stderr. A browser is not
bundled. The platform's `ps` command supplies process lease identity. Set `CHROME` to an installed Chrome or Chromium executable. A missing
browser is refused with that fix before either part is fetched.

`app.json` selects `"toolchain": "sha256:<64 lowercase hex digits>"`.
Run `exact-bootstrap APP ORIGIN CACHE -- ARGS...` for every command.
Set `ORIGIN` to an HTTPS URL. A release bootstrap accepts a directory origin
with `--airgapped-origin` before `--`.
The bootstrap is a static musl executable on Linux and a native executable on
macOS. `exact-bootstrap target` reports the pack target it accepts.
It verifies the archive and each manifest file before atomically installing it.
It refuses a missing, unknown or foreign target before the core runs.
It supplies PATH entries for the core and all pinned
parts, including parts not installed yet, so an existing session can use a part
fetched later. A part directory that is present and incomplete is left off.
The Rust compiler and Exact runtime sources are absent. The source contributor
command, `cargo run -p exact-cli --bin exact -- ARGS...`, uses its checkout and
ignores the pin.

Cache entries are published by a rename after their payload, manifest and
completion marker have been written. A partial or changed entry is refused.
Each attempt stages in a directory only it holds; when two installs of one pin
race, both succeed, and the one whose rename loses checks and uses the winner's
entry. A stage left by a crash is removed by the next fetching install once it
is an hour old.
Warm reuse reads the completion marker and manifest and compares the file set,
sizes, executable status, modification and change timestamps at filesystem
resolution, devices and inodes. A matching entry launches without reading
payloads or the archive. A copied or restored entry whose metadata differs is
compared with the retained archive. Without that archive, a marker that records
the installed manifest's `manifest_sha256` settles the entry: the digest
authenticates the manifest, and every file is compared with it. An older marker
without the digest, and `--verify`, still need the retained archive. An entry
that matches gets a new marker.
A refusal names the first file that differs. A missing or extra file and a
partial install are refused without hashing. The fast path trusts the cache
writer and detects changes visible in metadata.
`--verify` before `--` explicitly rehashes the core and any already-installed
parts, fetching no unused parts. Obtain the bootstrap, initial pin and initial
trust root from the distributor over an authenticated channel. URL reads use
embedded HTTP/TLS. Development bootstraps can use literal loopback HTTP.
Release bootstraps use HTTPS for URLs.

For a signed static build, enroll that local root before applying the signed
head with an empty cache. Enrollment requires a pinned `app.json` within 1 MiB
and a root path without symlinks. A repeat with the same root keeps the
verification floors. Later roots enter through the signed rotation chain.

```sh
exact-bootstrap trust-root APP ROOT_FILE
exact-bootstrap APP DIRECTORY CACHE --airgapped-origin -- update --core-only
exact-bootstrap APP DIRECTORY CACHE --airgapped-origin -- --static-web build . --out SITE
```

`--core-only` downloads the verified core and records the signed release in
`app.json`. Browser commands fetch their optional parts when used. To install
all archives while applying a new head, run `update` without `--core-only`.

`python3 toolchain/reading.py DIRECTORY HASH` measures fifteen cold and fifteen
warm starts for each of the hostless and browser legs over loopback HTTPS. The
warm app reuses its pair's bootstrap and pin cache. Linux denies checkout reads
with Landlock and traces descendant executions with `strace`. Pass `--probe`
after the hash to run three rows per mode on either host.

On macOS each row has a fresh app, session, HOME and TMPDIR. Each browser
open starts its own Chrome process and profile. The cold row starts with an
empty pin cache. The host OS, filesystem cache, installed Chrome and loopback
server are shared. A `sandbox-exec` profile denies checkout and host HOME access
and limits execution to the pinned binaries and the platform tools the probe
uses. The profile gives the platform's setuid `/bin/ps` a scoped exception for
process lease identity. Every row checks that the checkout is denied and
scratch is readable. The exec allowlist denies the host compilers, and each
row counts the compiler canaries attempted and refused. Compiler execution
is untraced on macOS. The executable search path has no native compiler or
Rust. Pass `packed` or the current archive hash to use the matching bootstrap.
Before timing begins, each macOS row waits up to ten minutes for one-minute
load to reach 18 or below.

The macOS record includes the claims, text shown, transfer and stage times per
row, with p50 and range. On both hosts the browser bar ends at `show web` and
close has its own stage. A full Hello reading fails if its cold browser median
exceeds 60 s.
The 20 Mbps estimate adds bytes × 8 / 20,000,000 to the loopback time.
The installed browser helper is resolved from the browser hash beside the core.
Contributor builds resolve it from their checkout.

Unchanged hello opens through its development surface. `show web` without a
target reads the screen's text from the platform tree; the app needs no test ids.
The installed reading in `readings/wait2.json` completes fifteen of fifteen cold
and warm browser rows: 3.606 s cold and 2.545 s warm at the median, with 23.778 s
cold at the 20 Mbps equivalent. Verification runs, checkout reads are denied and
no compiler executes. The release publication retains every byte.

`reading.py DIRECTORY HASH notes-control` separately runs the unchanged routed
notes publication at `/missing` and shows `not-found-title`. That control proves
relocation and real browser operation and cannot qualify the browser hello bar.

The hourly pack runs `python3 toolchain/pack.py --hourly`. Set
`EXACT_TOOLCHAIN_PACK_ORIGIN` to a local origin under the home directory; only a
clean HEAD equal to `main` is admitted. `EXACT_TOOLCHAIN_KEEP` defaults to 3
and must be positive. A lock serializes packs. Use one directory origin per
target. Each successful pack gets a
monotonic sequence, independent of wall-clock or commit dates. Retention keeps
the last N distinct commit records and every core/part archive they reference;
it deletes only unreferenced `.tar.gz` files and expired records. A broken record
or missing referenced archive refuses retention before deletion.

`commits/<commit>.json` records the core hash, part hashes, target, tool versions,
sizes and packing sequence. `pack.json` selects the latest complete record.
The publisher verifies the hourly lane's qualification, the record and each
archive before it moves the directory origin's signed head (LLP 1172.025.001).

```text
exact-toolchain-publish PACK HOURLY_RECORDS ORIGIN COMMIT HEAD_SHA256_OR_ABSENT PRIVATE_KEY_DER
exact-toolchain-publish --withdraw HOURLY_RECORDS ORIGIN COMMIT HEAD_SHA256 PRIVATE_KEY_DER
exact-toolchain-publish --repair-head ORIGIN PRIVATE_KEY_DER [PACK]
exact update --check
exact update
```

Create the directory origin before publishing. Pass the SHA-256 of its current
`head.json`, or `absent` for the first publication. Keep the PKCS#8 signing
key in a directory of its own on the hourly signing machine. Initialize an
empty ledger beside it only for a new key and origin. The publisher keeps a
copy of each signed commit record beside the ledger, and backs up both before
making the next head visible. The origin, pack, qualification and signer directories must be
separate, none inside another; so must the origin, the cache and the app,
except a cache under its app. Build the bootstrap, CLI and publisher with
`EXACT_TOOLCHAIN_PUBLIC_KEY_HEX` set to the 32-byte Ed25519 public key in hex.
A debug build without a compiled pin can use `EXACT_TOOLCHAIN_DEV_PUBLIC_KEY_HEX`
for a development origin. Set `EXACT_TOOLCHAIN_ORIGIN` to an HTTPS URL for
`exact update`. For a directory update, pass the path as the bootstrap's
`ORIGIN` argument with `--airgapped-origin -- update [--check]`. The bootstrap
can update packs that predate the verb. A check fetches only the head. Both update modes warn
with the head's age when it exceeds three days. The total deadline for URL
reads is 60 seconds. Set `EXACT_TOOLCHAIN_FETCH_TIMEOUT_MS` to shorten it.
The CLI uses `EXACT_TOOLCHAIN_CACHE` if set, or `.exact/toolchain` under the app.

An exact repeat reports current. A signed move to an older pack at a higher
sequence is applied as a withdrawal. To republish a retained release, use
`--withdraw` with its original qualification; it restores a missing or
changed commit record from the signer's copy. Use `--repair-head` to
restore the last ledger entry after an interrupted publication. Both verify
each archive first and name one that is missing or changed; pass the pack
again to restore it. An origin object this run saw holding something else
is printed as `Replaced <name>: the origin held other bytes`, or `held
something else` for a link, a special file or a file it did not read.
Repair replaces other bytes in a regular file at `head.json`. A link, a
special file, a directory or a file not read whole there is refused as
`toolchain.io` until an operator removes it. When the origin serves a
head this key signed past the ledger's last row, or one at a sequence
the ledger holds with another message than that row, publication,
withdrawal and repair refuse `toolchain.ledger-behind`: restore the
ledger that signed it, or retire the key. A pin that is complete in the cache launches
without its origin. The hourly unit `toolchain-seeds` runs
`python3 toolchain/tests/seeds.py SCRATCH`, which applies
each patch in `tests/seeds/` to a copy of the source, builds it and
requires the attack test it names to fail. An
app staying on its existing pin can
still run the verified cache, and the bootstrap names the cached pin.

## Hourly publication

Set `COMMIT` to the integrated revision and `PACK_DIR` to its packing directory.
Pack with the public pin on the target developer host and give each target
its own pack directory and release stream. Make the complete pack available
to the hourly machine. The private key stays in
`SIGNING_KEY` on the hourly machine. Set `PUBLISHER` to its pinned
`exact-toolchain-publish` executable. `STATIC_DIR` is the existing directory
the HTTPS host serves. `EXPECTED_HEAD` is the SHA-256 of the head currently
served there, or `absent` on the first publication. Set `HOURLY_CACHE` to the
hourly run's cache directory and `EXACT_TOOLCHAIN_BACKUP_COMMAND` to the absolute
path of the trusted backup executable.

```sh
test -f "$PACK_DIR/commits/$COMMIT.json" || EXACT_TOOLCHAIN_PACK_ORIGIN="$PACK_DIR" python3 toolchain/pack.py --hourly
scripts/hourly --cache "$HOURLY_CACHE"
"$PUBLISHER" "$PACK_DIR" "$HOURLY_CACHE/hourly" "$STATIC_DIR" "$COMMIT" "$EXPECTED_HEAD" "$SIGNING_KEY"
"$PUBLISHER" --backup "$SIGNING_KEY"
```

Pack once per commit. The hourly run needs to record the packed commit record's
`record_sha256` in its own revision record for the same tree. Keep the record
as the hourly lane wrote it. Current hourly records omit that field, and
publication refuses them. The publication command signs, appends and syncs
the ledger, runs its configured backup and then updates the directory head.
Run the last command to retry a failed or interrupted backup. The backup
executable receives the ledger path followed by the signed records directory.
It preserves the previous complete backup until the new ledger and its record
copies are durable.

A local test uses a generated signing key, a completed hourly record fixture
with the pack's hash, and a loopback TLS server. It runs the publication and
backup commands and installs and launches the published pin.

```sh
python3 toolchain/tests/publish_test.py target/debug HourlyPublication
```

## Linux prebuilt acceptance

Use Bun, the GNU and musl Rust targets, a musl C compiler, OpenSSL, `xxd`,
`readelf` and `strace`. Keep the test signing key until the acceptance run finishes.
The native debug binaries provide the publisher and the literal loopback HTTP
control. The pack provides the static musl bootstrap for directory and HTTPS
installs.

```sh
test_signer=$(mktemp -d)
(umask 077; openssl genpkey -algorithm ED25519 -outform DER -out "$test_signer/signing.der")
test_public=$(openssl pkey -inform DER -in "$test_signer/signing.der" -pubout -outform DER | tail -c 32 | xxd -p -c 32)
test_pack=$(mktemp -d "$HOME/exact-prebuilt.XXXXXXXX")
CARGO_INCREMENTAL=0 EXACT_TOOLCHAIN_PUBLIC_KEY_HEX="$test_public" python3 toolchain/pack.py "$test_pack"
CARGO_INCREMENTAL=0 cargo build --locked -p exact-toolchain --bins
EXACT_TOOLCHAIN_TEST_PACK="$test_pack" EXACT_TOOLCHAIN_TEST_SIGNING_KEY="$test_signer/signing.der" \
  python3 toolchain/tests/publish_test.py target/debug Prebuilt
```

The clean-machine acceptance installs the same pack over HTTPS from a loopback origin,
checks and builds Notes and Shop under `strace` with no Rust tool reachable, and delivers
their builds as signed updates to the host controller and the published `delivery.js`. It
fails on Linux without `strace`, and runs on arm64 macOS as the next section describes.
It needs the checkout's development CLI and publisher, and runs the `exact-delivery`
tests and the Bun test it names:

```sh
CARGO_INCREMENTAL=0 cargo build --locked -p exact-cli -p exact-toolchain --bins
EXACT_TOOLCHAIN_TEST_PACK="$test_pack" EXACT_TOOLCHAIN_TEST_SIGNING_KEY="$test_signer/signing.der" \
  python3 toolchain/tests/publish_test.py target/debug CleanMachine
```

## macOS prebuilt acceptance

On arm64 macOS, use arm64 Bun, OpenSSL and `xxd`. `/usr/bin/codesign`,
`/usr/bin/sandbox-exec` and `/usr/bin/nc` ship with macOS;
`/usr/bin/lipo`, `/usr/bin/otool`, `/usr/bin/install_name_tool` and
`/usr/bin/xcrun -f clang` need the Xcode Command Line Tools. The pack
provides the native `aarch64-apple-darwin` bootstrap and core, each Mach-O
slice verified to link only system libraries, and each binary to pass
`codesign --verify --strict`. The acceptance run isolates clean builds with
`sandbox-exec`: a read of the checkout or an exec outside the allowed
launcher and core ends the process with `SIGKILL`, and the host home is
unreadable. A warm launch is also killed by any read of the origin, a cached
archive or an installed file other than `manifest.json` and `bin/exact`, and
a warm build from a URL origin by any outbound connection; a canary shows
each denial. It runs live signed Mach-O and TLS acceptance; `strace`
durability fault injection runs on Linux. On macOS, `SSL_CERT_FILE`
replaces the Keychain trust store for that run (`SSL_CERT_DIR` is
Linux-only).

```sh
test_signer=$(mktemp -d)
(umask 077; openssl genpkey -algorithm ED25519 -outform DER -out "$test_signer/signing.der")
test_public=$(openssl pkey -inform DER -in "$test_signer/signing.der" -pubout -outform DER | tail -c 32 | xxd -p -c 32)
test_pack=$(mktemp -d "$HOME/exact-prebuilt-mac.XXXXXXXX")
CARGO_INCREMENTAL=0 EXACT_TOOLCHAIN_PUBLIC_KEY_HEX="$test_public" python3 toolchain/pack.py "$test_pack"
CARGO_INCREMENTAL=0 cargo build --locked -p exact-cli -p exact-toolchain --bins
EXACT_TOOLCHAIN_TEST_PACK="$test_pack" EXACT_TOOLCHAIN_TEST_SIGNING_KEY="$test_signer/signing.der" \
  python3 toolchain/tests/publish_test.py target/debug Prebuilt HourlyPublication
```

The clean-machine acceptance runs on arm64 macOS with the Linux section's
commands; the pack directory is under the home directory, as `pack.py`
requires. macOS has no unprivileged exec trace, so every clean command runs in
a `sandbox-exec` profile that ends it with `SIGKILL` at any fork or
`posix_spawn`, at any exec outside the launcher, the installed core, the
read-only PATH sentinels and the shell that runs them, and at any read of the
checkout (an unreadable path under the real home fails with `EPERM` first).
Only `update` allows `process-exec` on the pinned archive names under `cache`
and its `.update-*.stage` directory (macOS Seatbelt checks `process-exec` on
both names of `link(2)`), and the test verifies each cached archive is
non-executable and byte-identical to the signed origin; `check`, `build`,
`setup`, `build android`/`ios` and all seeds carry no archive exception. Each command is one
process, and each of its images is an allowed exec. The clean PATH begins with
a read-only sentinel directory outside the writable test root holding one
sentinel per `cargo`, `rustc`, `rustup`, `rustdoc`, `cc`, `gcc`, `clang` and
`ld` (`/usr/bin` holds Xcode's `cc`, `clang` and `ld` shims), each of which
writes a tagged line to stderr and exits 99, and HOME is an empty directory of
the run's own. Seeded launchers covering `fork`, `posix_spawn`, in-place PATH
sentinels, absolute and relative `/usr/bin/clang` execs, and `clean_run`
confinement are refused; a control launcher that runs nothing else builds
Notes' site byte for byte with `fetched_bytes=0`. `setup --check` reports web
ready, Android not ready without an SDK, and iOS ready in `local-xcode` mode
exactly when `/Applications/Xcode.app` exists; `build ios` then reports that
mode, leaves the app directory unchanged, and runs no Xcode tool. Packaging an
iOS app is not in the pack.

```sh
CARGO_INCREMENTAL=0 cargo build --locked -p exact-cli -p exact-toolchain --bins
EXACT_TOOLCHAIN_TEST_PACK="$test_pack" EXACT_TOOLCHAIN_TEST_SIGNING_KEY="$test_signer/signing.der" \
  python3 toolchain/tests/publish_test.py target/debug CleanMachine
```

On an Apple M5 Ultra with macOS 27.2.1 and Xcode 27.2 the run takes about
150 s, most of it the delivery legs. The bootstrap is 2,529,248 bytes, and the
core, `javascript` and `browser` archives about 25.52 MB, 25.30 MB and 226 kB
(each manifest names the commit, so each gzip size moves by a few bytes from
commit to commit). Notes builds to 10 files of 148,154 bytes and Shop to 9 files of
5,241,221 bytes; each app's two clean builds and the checkout's build agree
byte for byte, and each build reports `fetched_bytes=0`.
