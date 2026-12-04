# Local toolchain

`python3 toolchain/pack.py DIRECTORY` builds a clean commit with the pinned Rust
and prepares three archives in a directory origin under the home directory.
The supported pack targets are `x86_64-unknown-linux-gnu` and
`aarch64-apple-darwin`. The command builds for its host and names an unsupported
host in its refusal. For the Linux bootstrap, set `CC_x86_64_unknown_linux_musl`
to a C compiler that targets x86-64 musl. With Zig, set it to a wrapper that
drops `--target=x86_64-unknown-linux-musl` and invokes
`zig cc -target x86_64-linux-musl` with the remaining arguments. Entries, ownership,
timestamps, modes and gzip metadata are fixed. Two packs of the same
prepared artifacts have identical bytes.
`pack.json` records raw tar, compressed and per-file sizes. Individual gzip
sizes do not sum to the archive's size.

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
Set `ORIGIN` to a directory or HTTPS URL.
The bootstrap is a static musl executable on Linux and a native executable on
macOS. `exact-bootstrap target` reports the pack target it accepts.
It verifies the archive and each manifest file before atomically installing it.
It refuses a missing, unknown or foreign target before the core runs.
It supplies PATH entries for the core and all pinned
parts, including parts not installed yet, so an existing session can use a part
fetched later; a part directory that is present and incomplete is left off. The compiler and Exact runtime sources are absent. The source
contributor command, `cargo run -p exact-cli --bin exact -- ARGS...`, uses its
checkout and ignores the pin.

Cache entries are published by a rename after their payload, manifest and
completion marker have been written. A partial or changed entry is refused.
Each attempt stages in a directory only it holds; when two installs of one pin
race, both succeed, and the one whose rename loses checks and uses the winner's
entry. A stage left by a crash is removed by the next fetching install once it
is an hour old.
Warm reuse reads the completion marker and manifest and compares the file set,
sizes, executable bits and modification times in whole seconds. A copied,
moved or restored cache with its attributes kept launches without reading or
hashing cached payloads or the archive. When
the comparison disagrees (a copy that reset its times), every file is compared
once with the archive kept beside the entry: an entry as pinned gets a marker of
its own files and launches, and anything else is refused by the first file's
name and what differed. A missing or extra file and a partial install are
refused without hashing. The fast path does not
authenticate the local cache against someone able to rewrite its marker or
preserve metadata, or detect storage corruption invisible to metadata.
`--verify` before `--` explicitly rehashes the core and any already-installed
parts, fetching no unused parts. Authentication of the bootstrap and initial pin
belongs to the eventual distributor. URL reads use a TLS-enabled `curl` on
PATH. Debug builds can use literal loopback HTTP. Release measurements
use a loopback TLS fixture.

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
exact-toolchain-publish PACK HOURLY_RECORDS ORIGIN COMMIT TARGETS_SHA256_OR_ABSENT ROOT TARGETS_KEY TIMESTAMP_KEY
exact-toolchain-publish --withdraw HOURLY_RECORDS ORIGIN COMMIT TARGETS_SHA256 ROOT TARGETS_KEY TIMESTAMP_KEY
exact-toolchain-publish --repair-head ORIGIN ROOT TARGETS_KEY TIMESTAMP_KEY [PACK]
exact update --check
exact update
```

Create the directory origin before publishing. Pass the SHA-256 of its current
`trust/targets.txt`, or `absent` for the first publication. Keep the PKCS#8 signing
keys in a directory of their own on the signing machine. Initialize an
empty ledger beside the targets key only for a new key and origin. The publisher keeps a
copy of each signed commit record beside the ledger, and backs up ledger, records, and
trust floor before exposing the next TUF targets envelope. The origin, pack, qualification
and signer directories must be separate, none inside another; so must the origin, the cache
and the app, except a cache under its app. Build the bootstrap and CLI with
`EXACT_TOOLCHAIN_ROOT_ENVELOPE` set to the pinned TUF `root.1` envelope.
An opt-in `dev-authority` build without a compiled root can use `EXACT_TOOLCHAIN_DEV_ROOT_PATH`
and `EXACT_TOOLCHAIN_CA_BUNDLE` for a development origin. Set `EXACT_TOOLCHAIN_ORIGIN` to a
directory or HTTPS URL for `exact update`. Pass the same setting as the bootstrap's
`ORIGIN` argument. Its `-- update [--check]` works even for a pack
predating the verb. A check fetches only TUF metadata. Both update modes warn
with the targets' age when it exceeds three days. The total deadline for URL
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
Pack in the Linux x86-64 build environment with the public pin and make the
complete pack available to the hourly machine. The private key stays in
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
