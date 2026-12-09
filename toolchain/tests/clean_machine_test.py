"""A machine without Rust installs the signed pack, checks and builds Notes and Shop for the web, and
delivers their builds as signed updates that the host controller and the published `delivery.js`
stage, refuse and roll back.

The pack is published at sequence 1 into an origin served over HTTPS on loopback, with a fixture
CA the clean environment trusts through `SSL_CERT_FILE`, and installed from it under a PATH and
HOME from which no Rust tool can be found. No command executes a compiler or Rust tool, and each
build fetches nothing. On Linux every command runs under `strace`, and each build executes the
release bootstrap and the installed core and nothing else. On macOS, which has no unprivileged
exec trace, every command runs in a `sandbox-exec` profile that ends it with SIGKILL at any fork
or `posix_spawn`, at any exec outside the launcher, the installed core, the read-only PATH
sentinels and the shell that runs them, and at any read of the checkout (an unreadable path under
the real home fails with EPERM first). Each command is one process, and each of its images is an
allowed exec. The clean PATH begins with a read-only sentinel directory outside the writable test
root holding one sentinel per compiler and Rust tool (`/usr/bin` holds Xcode's `cc`, `clang` and
`ld` shims), each of which writes a tagged line to stderr and exits 99; a tagged line or exit 99
refuses the command. `setup --check` and the `build android` and `build ios` host-matrix checks run
the same way. `exact check` runs the Contract compiler through lowering on each app. Each app is
built twice (the builds must agree) and once by the checkout's development CLI (the bytes must
agree).

Each app's opted-in build carries a `delivery.json` naming `/<app>/update.json` on a loopback HTTP
origin. Its own build is the embedded release (sequence 1); sequence 2 is the build of a copy
whose `app.contract` changes text the first page shows; sequence 3 is sequence 1's site whose
first page runs a script cut to half its length (the first module its loader imports, with the
import map's integrity rewritten to match, or its first inline script), which no host can boot;
sequence 2 signed at sequence 4 has one targets signature digit changed; `ts-rollback` is
sequence 2 with a validly signed timestamp at sequence 1; and `targets-rollback` is sequence 1
with a validly signed timestamp at sequence 3, above the timestamp floor. The same signed bytes then drive
`delivery/tests/clean_machine.rs` (the host controller) and `clean_machine_web.test.mjs` (the
published `delivery.js` under Bun's WebCrypto), each of which publishes one release at a time as
the origin's `update.json` and fetches it and its blobs from there.

Run it on Linux x86-64 or arm64 macOS after packing, as `toolchain/README.md` describes:
`python3 toolchain/tests/publish_test.py target/debug CleanMachine`.
"""
import base64
import ctypes
import hashlib
import json
import os
import re
from pathlib import Path
import shlex
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from types import SimpleNamespace
import unittest

from https_test import hosted
from prebuilt_test import (
    CHECKOUT, HAS_STRACE, IS_MACOS, PACK, SignedOrigin, assert_execs, clean_build, clean_env,
    mac_sandbox_canaries, mac_sandbox_ignore, mac_sandbox_profile, timed,
)
from publish_test import BINS, FIXTURE_CRYPTO, command, passed, sha, snapshot, write

APPS = ("notes", "shop")
# Each app's update changes, in `app.contract`, text its first page's scripts render: the anchor,
# its replacement, and what sequence 2's first page then shows. The anchor must occur once.
EDITS = {
    "notes": ('text n.title color="note.ink"', 'text `${n.title} (updated)` color="note.ink"', " (updated)"),
    "shop": ('text("Best sellers", role="heading"', 'text("Best sellers, updated", role="heading"',
             "Best sellers, updated"),
}
# What a booted first page shows in every release of the app.
MARKERS = {"notes": 'data-testid="list"', "shop": "Alder &amp; Spindle"}
COMPILERS = ("cargo", "rustc", "rustup", "rustdoc", "cc", "gcc", "clang", "ld")
# What a macOS PATH sentinel exits with and prefixes on stderr. `/bin/sh` runs each sentinel, and
# re-executes `/bin/bash`.
SENTINEL_EXIT = 99
SENTINEL_TAG = "EXACT_CLEAN_SENTINEL:"
SHELLS = ("/bin/sh", "/bin/bash")
# One Bun signs every release, runs the web leg and, through `prebuilt_test`, the trust fixtures.
BUN = shutil.which("bun")


def compiler_execs(trace):
    """Every exec, successful or not, of a compiler or a Rust tool in a command's trace."""
    programs = (re.search(r'\bexecve(?:at)?\((?:[^"]*)"([^"]*)"', line) for line in trace)
    return [found[1] for found in programs if found and Path(found[1]).name in COMPILERS]


def assert_rust_free(trace, *programs):
    """The build executed exactly `programs` and tried no compiler or Rust tool."""
    tried = compiler_execs(trace)
    assert not tried, f"a clean-machine build tried to execute {sorted(set(tried))}"
    assert_execs(trace, *programs)


def assert_fetched_nothing(label, stderr):
    """Every `fetched_bytes=` counter a command reported is zero, and it reported at least one."""
    counters = [int(n) for n in re.findall(r"\bfetched_bytes=(\d+)", stderr)]
    assert counters and sum(counters) == 0, f"{label}: fetched_bytes {counters}: {stderr}"


def sentinel_env(root, sentinels, env):
    """macOS: `env` under an empty HOME of its own, with `sentinels` (a read-only directory outside
    `root`) first on PATH holding one sentinel per compiler and Rust tool. A sentinel writes its
    tagged command line to stderr (the parent pipe) and exits 99; because fork is denied, a
    sandboxed command cannot run a sentinel in a child and swallow its stderr."""
    home = root / "home"
    home.mkdir()
    for name in COMPILERS:
        script = sentinels / name
        script.write_text(f"#!/bin/sh\nprintf '{SENTINEL_TAG}%s\\n' \"$0 $*\" >&2\nexit {SENTINEL_EXIT}\n")
        script.chmod(0o555)
    sentinels.chmod(0o555)
    assert not {"CARGO_HOME", "RUSTUP_HOME"} & env.keys(), sorted(env)
    env = dict(env, PATH=f"{sentinels}:{env['PATH']}", HOME=str(home))
    for name in COMPILERS:
        found = shutil.which(name, path=env["PATH"])
        assert found == str(sentinels / name), f"{name} resolves to {found}, not its sentinel"
    return env


def mac_python_executable():
    """The real Mach-O binary of this Python process (bypassing Xcode's trampoline wrapper)."""
    libc = ctypes.CDLL(None)
    buf = ctypes.create_string_buffer(4096)
    size = ctypes.c_uint32(len(buf))
    assert libc._NSGetExecutablePath(buf, ctypes.byref(size)) == 0
    return str(Path(buf.value.decode()).resolve())


def mac_execs(sentinels, *programs):
    """The execs a macOS clean command may make: `programs`, the read-only sentinels and shells."""
    return (*programs, *SHELLS, *(sentinels / name for name in COMPILERS))


def assert_confined(label, result):
    """macOS: no sentinel ran and the sandbox did not end the command."""
    tried = [line[len(SENTINEL_TAG):] for line in result.stderr.splitlines()
             if line.startswith(SENTINEL_TAG)]
    assert not tried, f"{label} tried to execute {tried}"
    assert result.returncode != SENTINEL_EXIT, f"{label} exited with sentinel status {SENTINEL_EXIT}"
    assert result.returncode != -signal.SIGKILL, (
        f"{label} was ended by the sandbox: it forked, spawned or executed an unlisted program, "
        f"or read the checkout (stderr={result.stderr!r})")


def clean_run(c, label, argv, env, *, allow_archive_links=False, extra_execs=()):
    """Runs a clean-machine command and refuses any compiler or Rust tool it executes: under
    `strace` on Linux, and on macOS in the sandbox `assert_confined` reads. Only `update` passes
    `allow_archive_links=True` so its hard link from `.update-*.stage` into `cache` succeeds."""
    if not IS_MACOS:
        log = c.root / "strace-exec"
        result = timed(label, ["/usr/bin/strace", "-f", "-qq", "-o", log, "-e", "trace=execve,execveat", *argv],
                       cwd=c.root, env=env)
        tried = compiler_execs(log.read_text().splitlines())
        assert not tried, f"{label} tried to execute {sorted(set(tried))}"
        return result
    archives = ([row["hash"] for row in [c.o.record, *c.o.record["parts"].values()]]
                if allow_archive_links else ())
    prefix = mac_sandbox_profile(c.root, mac_execs(c.sentinels, c.o.release, c.core, *extra_execs),
                                 deny_fork=True, archive_links=archives,
                                 read_only_dirs=(c.sentinels,))
    result = timed(label, [*prefix, *argv], cwd=c.root, env=env)
    assert_confined(label, result)
    return result


def confined_build(c, label, launcher, app, out, *, env=None, extra_execs=()):
    """Runs one clean build under the real policy used by both Notes/Shop builds and W1 seeds."""
    use_env = c.env if env is None else env
    if not IS_MACOS:
        return clean_build(c.root, launcher, use_env, app, c.url, c.root / "cache", out, trace=True)
    result, trace = clean_build(
        c.root, launcher, use_env, app, c.url, c.root / "cache", out, trace=True,
        allow_execs=mac_execs(c.sentinels, launcher, c.o.release, c.core, *extra_execs),
        deny_fork=True, read_only_dirs=(c.sentinels,),
    )
    return result, trace


def files(root):
    return {p.relative_to(root).as_posix(): p.read_bytes() for p in sorted(root.rglob("*")) if p.is_file()}


def differing(left, right):
    a, b = files(left), files(right)
    return sorted(name for name in a.keys() | b.keys() if a.get(name) != b.get(name))


def integrity(data):
    """`sha256-` and the unpadded URL-safe Base64 of the digest, as the build names integrity."""
    return "sha256-" + base64.urlsafe_b64encode(hashlib.sha256(data).digest()).decode().rstrip("=")


def unparsable(site, out):
    """A copy of `site` whose first page runs a script cut to half its length: the first module
    its loader imports, with each page's import map integrity rewritten to the cut bytes, or else
    the page's first inline script. Every page stays whole; the script does not parse."""
    shutil.copytree(site, out)
    routes = json.loads((out / "routes.json").read_bytes())
    document = out / next(row["document"] for row in routes if row["pattern"] == "/")
    page = document.read_text()
    imported = re.findall(r'import\("regions/([^"]+)"\)', page)
    if imported:
        module = out / "regions" / imported[0]
        whole = module.read_bytes()
        module.write_bytes(whole[: len(whole) // 2])
        old, new = integrity(whole), integrity(whole[: len(whole) // 2])
        pages = [path for path in out.rglob("*.html") if old in path.read_text()]
        assert document in pages, f"{document} names no integrity {old}"
        for path in pages:
            text = path.read_text()
            assert text.count(old) == 1, f"{path}: integrity {old} must occur once"
            path.write_text(text.replace(old, new))
        return f"regions/{imported[0]}"
    body = re.search(r"<script>(.*?)</script>", page, re.S)[1]
    assert page.count(body) == 1 and len(body) > 1_000, f"{document}: its first inline script"
    document.write_text(page.replace(body, body[: len(body) // 2]))
    return f"the first inline script of {document.name}"


class Signer:
    """exact-trust-v1 envelopes signed with Ed25519 fixture keys, through the publisher tests' Bun crypto."""

    def __init__(self, root):
        self.root = root
        self.keys = {}
        for role in ("root", "targets", "timestamp"):
            key = root / f"delivery-{role}.der"
            passed(command(BUN, "-e", FIXTURE_CRYPTO, "generate", key))
            public = passed(command(BUN, "-e", FIXTURE_CRYPTO, "public", key))
            self.keys[role] = (key, sha(bytes.fromhex(public)), public)

    def envelope(self, payload, role):
        key, key_id, _ = self.keys[role]
        message = self.root / "delivery-message"
        message.write_text(payload)
        signature = passed(command(BUN, "-e", FIXTURE_CRYPTO, "sign", key, message))
        return f"{payload}\n---\nsig {key_id} {signature}\n"

    def root_text(self, domain, channel, issued_at):
        lines = ["exact-trust-v1:root", f"domain {domain}", f"channel {channel}", "version 1",
                 f"issued_at {issued_at}", f"expires_at {issued_at + 90 * 86_400}",
                 "freshness automated:86400", "max_targets_validity 86400"]
        for role in ("root", "targets", "timestamp"):
            _, key_id, public = self.keys[role]
            lines += [f"{role}_threshold 1", f"{role}_keys 1", f"{key_id} {public}"]
        return self.envelope("\n".join(lines), "root")

    def timestamp(self, bootstrap, timestamp_seq, targets_seq, targets, issued_at):
        """A timestamp at `timestamp_seq` that binds the signed `targets` at `targets_seq`."""
        return self.envelope("\n".join([
            "exact-trust-v1:timestamp", f"domain {bootstrap['domain']}", f"channel {bootstrap['channel']}",
            f"timestamp_seq {timestamp_seq}", f"issued_at {issued_at}", f"expires_at {issued_at + 3_600}",
            f"targets_sequence {targets_seq}", f"targets_sha256 {sha(targets.encode())}"]), "timestamp")

    def release(self, bootstrap, commit, sequence, issued_at, site, forge=False):
        """The metadata of `site` signed at `sequence`, with its blobs by digest."""
        blobs = {}
        assets = {}
        for name, data in files(site).items():
            digest = sha(data)
            blobs[digest] = data
            assets[name] = {"sha256": list(bytes.fromhex(digest)), "bytes": len(data)}
        manifest = json.dumps({
            "target": bootstrap["target"], "runtime_abi": bootstrap["runtime_abi"],
            "plan_format": bootstrap["plan_format"], "grants": [], "linked_capabilities": [],
            "schema": {"min_read": 1, "max_read": 1, "writes": 1}, "assets": assets,
        }, separators=(",", ":"))
        domain, channel = bootstrap["domain"], bootstrap["channel"]
        targets = self.envelope("\n".join([
            "exact-trust-v1:targets", f"domain {domain}", f"channel {channel}", f"sequence {sequence}",
            f"issued_at {issued_at}", f"expires_at {issued_at + 3_600}", f"target {bootstrap['target']}",
            f"commit {commit}", f"manifest_sha256 {sha(manifest.encode())}",
            f"manifest_bytes {len(manifest.encode())}"]), "targets")
        if forge:
            # One hex digit of the signature changes; the key id and the timestamp's binding stay valid.
            body, _, line = targets.rstrip("\n").rpartition("\n")
            tag, key_id, signature = line.split(" ")
            signature = signature[:-1] + ("0" if signature[-1] != "0" else "1")
            targets = f"{body}\n{tag} {key_id} {signature}\n"
        timestamp = self.timestamp(bootstrap, sequence, sequence, targets, issued_at)
        metadata = {"root_chain": [], "timestamp": timestamp, "targets": targets, "manifest": manifest}
        return metadata, sha(manifest.encode()), blobs


class CleanMachine(unittest.TestCase):
    def test_notes_and_shop_build_and_deliver_without_rust(self):
        if not HAS_STRACE and not IS_MACOS:
            if sys.platform.startswith("linux"):
                self.fail("install strace: on Linux the clean-machine acceptance traces every command with it")
            raise unittest.SkipTest("the clean-machine acceptance runs on Linux under strace and on macOS")
        assert PACK, "set EXACT_TOOLCHAIN_TEST_PACK to a pack of the current committed revision"
        assert os.environ.get("EXACT_TOOLCHAIN_TEST_SIGNING_KEY"), "use the fixture signing key pinned by the pack"
        assert BUN, "put Bun on PATH"
        print(f"bun {passed(command(BUN, '--version')).strip()} at {BUN}")
        reference_cli = BINS / "exact"
        assert reference_cli.is_file(), "build the reference CLI: cargo build --locked -p exact-cli --bins"
        with tempfile.TemporaryDirectory(prefix="exact-clean-machine-") as folder, \
                tempfile.TemporaryDirectory(prefix="exact-clean-sentinels-") as sentinel_folder:
            root = Path(folder).resolve()
            sentinels = Path(sentinel_folder).resolve()
            try:
                o = SignedOrigin(root, Path(PACK).resolve())
                core = root / "cache" / o.record["hash"] / "bin/exact"
                env = clean_env(root)
                if IS_MACOS:
                    env = sentinel_env(root, sentinels, env)
                    mac_sandbox_canaries(root, env)
                delivery_origin = root / "delivery-origin"
                delivery_origin.mkdir()
                with hosted(o.s, tls=True) as toolchain, \
                        hosted(SimpleNamespace(origin=delivery_origin, env={}), tls=False) as server:
                    tls_env = dict(env, SSL_CERT_FILE=str(root / "tls-ca.pem"))
                    c = SimpleNamespace(root=root, sentinels=sentinels, o=o, env=tls_env,
                                        url=toolchain.url, toolchain=toolchain, core=core,
                                        reference_cli=reference_cli, signer=Signer(root),
                                        now=int(time.time()), delivery_url=server.url)
                    vectors = {"commit": o.record["commit"], "now": c.now, "apps": {}}
                    for index, name in enumerate(APPS):
                        vectors["apps"][name] = self.app(c, name, cold=index == 0)
                    self.seeded_compiler_exec(c)
                    self.host_matrix(c)
                    clean_env(root)
                    assert not any((Path(env["HOME"]) / name).exists() for name in (".cargo", ".rustup"))
                    print("clean environment at the end: no rustc, cargo or rustup on PATH, "
                          "and no .cargo or .rustup in HOME")
                    path = root / "vectors.json"
                    write(path, vectors)
                    self.host_leg(path, server)
                    self.web_leg(path, server)
            finally:
                if IS_MACOS and sentinels.exists():
                    sentinels.chmod(0o755)
                    for item in sentinels.iterdir():
                        item.chmod(0o755)

    def install(self, c, name, app, cold):
        """Installs the pinned pack over HTTPS: an `update` and a `--verify` from the loopback
        origin, with the fixture CA the only one the clean environment trusts."""
        record, cache, toolchain = c.o.record, c.root / "cache", c.toolchain
        if cold:
            untrusted = {key: value for key, value in c.env.items() if key != "SSL_CERT_FILE"}
            refused = clean_run(c, f"{name}: bootstrap update without the fixture CA",
                                [c.o.release, app, c.url, cache, "--", "update"], untrusted)
            said = refused.stdout + refused.stderr
            assert refused.returncode != 0 and "toolchain.origin-tls" in said, said
            assert not cache.exists(), "a refused install wrote the cache"
        toolchain.requests.clear()
        passed(clean_run(c, f"{name}: bootstrap update over HTTPS",
                         [c.o.release, app, c.url, cache, "--", "update"], c.env,
                         allow_archive_links=True))
        passed(clean_run(c, f"{name}: bootstrap --verify over HTTPS",
                         [c.o.release, app, c.url, cache, "--verify", "--", "version"], c.env))
        archives = [f"/stream/{row['hash']}.tar.gz" for row in [record, *record["parts"].values()]]
        fetched = toolchain.requests
        assert "/stream/head.json" in fetched and "/stream/trust/targets.txt" in fetched, fetched
        assert "/stream/trust/timestamp.txt" in fetched, fetched
        if cold:
            assert f"/stream/commits/{record['commit']}.json" in fetched, fetched
            assert sorted(path for path in fetched if path.endswith(".tar.gz")) == sorted(archives), fetched
        else:
            assert set(path for path in fetched if path.endswith(".tar.gz")) <= set(archives), fetched
        for row in [record, *record["parts"].values()]:
            assert (cache / row["hash"] / ".complete.json").is_file(), row["hash"]
            archive = f"{row['hash']}.tar.gz"
            cached = cache / archive
            assert cached.read_bytes() == (c.o.s.origin / archive).read_bytes(), archive
            assert (cached.stat().st_mode & 0o111) == 0, f"{archive} has execute bits"
        print(f"{name}: installed over HTTPS from {c.url}: {len(fetched)} requests, "
              f"{len([p for p in fetched if p.endswith('.tar.gz')])} archives")

    def check(self, c, app):
        """`exact check` runs the Contract compiler through lowering on the app's `app.contract`."""
        result = clean_run(c, f"{app.name}: exact check", [c.o.release, app, c.url, c.root / "cache", "--",
                                                           "check", app / "app.contract", "--json"], c.env)
        report = json.loads(passed(result))
        refusals = [f for f in report["findings"] if f["severity"] != "warning"]
        assert report["verdict"] == "pass" and report["result"]["ok"] and not refusals, report
        return {"verdict": report["verdict"], "errors": report["result"]["errors"],
                "warnings": sorted({f["id"] for f in report["findings"]})}

    def app(self, c, name, cold):
        root, o, signer, now = c.root, c.o, c.signer, c.now
        release, cache, pin = o.release, root / "cache", f"sha256:{o.record['hash']}"
        domain, channel = f"{name}.clean.exact", "beta"
        bootstrap = {
            "domain": domain, "channel": channel, "origin": f"{c.delivery_url}/{name}/update.json",
            "root_version": 1, "root_text": signer.root_text(domain, channel, now - 300),
            "time_floor": now - 300, "target": "web-static", "runtime_abi": 1, "plan_format": 1,
            "schema_version": 1,
        }

        def copy(suffix):
            app = root / f"{name}-{suffix}"
            shutil.copytree(CHECKOUT / "apps" / name, app)
            config = app / "app.json"
            write(config, dict(json.loads(config.read_bytes()), toolchain=pin))
            write(app / "delivery.json", bootstrap)
            if IS_MACOS:
                mac_sandbox_ignore(app)
            return app

        def build(app, out):
            result, trace = confined_build(c, f"{name}: build {out.name}", release, app, out)
            if IS_MACOS:
                assert_confined(f"{name}: build {out.name}", result)
            report = json.loads(passed(result))
            refusals = [f for f in report["findings"] if f["severity"] != "warning"]
            assert report["exit_code"] == 0 and not refusals, refusals
            warnings.update(f["id"] for f in report["findings"])
            if not IS_MACOS:
                assert_rust_free(trace, release, c.core)
            assert_fetched_nothing(f"{name}: build {out.name}", result.stderr)
            return out

        warnings = set()
        embedded = copy("v1")
        passed(clean_run(c, f"{name}: bootstrap trust-root", [release, "trust-root", embedded, o.root1], c.env))
        self.install(c, name, embedded, cold)
        updated = copy("v2")
        anchor, replacement, shown = EDITS[name]
        text = (updated / "app.contract").read_text()
        assert text.count(anchor) == 1, f"{name}: the edit's anchor must occur once in app.contract: {anchor!r}"
        (updated / "app.contract").write_text(text.replace(anchor, replacement))
        checks = {label: self.check(c, app) for label, app in (("v1", embedded), ("v2", updated))}
        print(f"{name}: exact check, {'confined' if IS_MACOS else 'under strace'}: {checks}")

        site, again, site2 = (build(app, root / f"{name}-{out}") for app, out in (
            (embedded, "site"), (embedded, "site-again"), (updated, "site-v2")))
        assert not differing(site, again), f"{name}: two clean builds differ in {differing(site, again)}"
        reference = root / f"{name}-reference"
        argv = [c.reference_cli, "--static-web", "build", embedded, "--out", reference, "--json"]
        passed(subprocess.run(argv, cwd=root, capture_output=True, text=True, timeout=300))
        assert not differing(site, reference), (
            f"{name}: the clean build and the checkout's build differ in {differing(site, reference)}")
        published = files(site)
        assert {"index.html", "routes.json", "delivery.json", "delivery.js"} <= published.keys(), sorted(published)
        served = json.loads(published["delivery.json"])
        assert {key: served[key] for key in bootstrap} == bootstrap, served
        changed = differing(site, site2)
        assert "index.html" in changed or any(path.startswith("regions/") for path in changed), changed
        both = [b"".join(data for path, data in files(tree).items() if path.endswith((".html", ".js")))
                for tree in (site, site2)]
        assert shown.encode() not in both[0] and shown.encode() in both[1], f"{name}: the edit's text"
        assert 'src="./delivery.js" data-exact-delivery="./delivery.json"' in published["index.html"].decode()
        assert MARKERS[name] in published["index.html"].decode() and MARKERS[name] in (site2 / "index.html").read_text()
        print(f"{name}: {len(published)} files, {sum(map(len, published.values()))} bytes; two clean builds and "
              f"the checkout's build agree byte for byte; sequence 2 changes {changed}; warnings {sorted(warnings)}")

        broken = root / f"{name}-site-v3"
        cut = unparsable(site, broken)
        print(f"{name}: sequence 3 cuts {cut} to half its length")

        objects = c.root / "delivery-origin" / name
        (objects / "blobs").mkdir(parents=True)
        metadata_dir = root / "releases" / name
        metadata_dir.mkdir(parents=True)
        releases = {}
        signed = {}
        for label, sequence, tree, forge in (("v1", 1, site, False), ("v2", 2, site2, False),
                                             ("v3", 3, broken, False), ("forged", 4, site2, True)):
            metadata, manifest, blobs = signer.release(bootstrap, o.record["commit"], sequence,
                                                       now - 200 + sequence, tree, forge=forge)
            signed[label] = metadata
            for blob_digest, data in blobs.items():
                (objects / "blobs" / blob_digest).write_bytes(data)
            releases[label] = {"sequence": sequence, "manifest_sha256": manifest}
        # Sequence 2's own targets, bound by a validly signed timestamp at sequence 1.
        signed["ts-rollback"] = dict(signed["v2"], timestamp=signer.timestamp(
            bootstrap, 1, 2, signed["v2"]["targets"], now - 199))
        releases["ts-rollback"] = dict(releases["v2"])
        # Sequence 1's own targets, bound by a validly signed timestamp at sequence 3: only the
        # targets floor refuses it.
        signed["targets-rollback"] = dict(signed["v1"], timestamp=signer.timestamp(
            bootstrap, 3, 1, signed["v1"]["targets"], now - 198))
        releases["targets-rollback"] = dict(releases["v1"])
        for label, metadata in signed.items():
            write(metadata_dir / f"{label}.json", metadata)
            releases[label]["metadata"] = str(metadata_dir / f"{label}.json")
        return {
            "bootstrap": str(site / "delivery.json"), "module": str(site / "delivery.js"),
            "embedded": str(site), "updated": str(site2), "origin": str(objects),
            "marker": MARKERS[name], "shown": shown, "releases": releases,
        }

    def seeded_compiler_exec(self, c):
        """W1: a launcher that shells out to Cargo and rustc before the real build is refused. It
        runs under a HOME of its own, as a Rust tool it reaches writes its state there."""
        cargo = shutil.which("cargo") or "/usr/bin/cargo"
        if IS_MACOS:
            return self.mac_seeds(c, cargo)
        launcher = c.root / "seeded-launcher"
        launcher.write_text(f"#!/bin/sh\ncargo --version\nrustc --version\n"
                            f"{shlex.quote(cargo)} --version\n"
                            f'exec {shlex.quote(str(c.o.release))} "$@"\n')
        launcher.chmod(0o755)
        home = c.root / "seeded-home"
        home.mkdir()
        result, trace = confined_build(c, "seed compiler", launcher, c.root / "notes-v1",
                                       c.root / "seeded-site", env=dict(c.env, HOME=str(home)))
        with self.assertRaisesRegex(AssertionError, "tried to execute .*cargo"):
            assert_rust_free(trace, launcher, c.o.release, c.core)
        print(f"seed: a launcher that executes Cargo and rustc is refused ({sorted(set(compiler_execs(trace)))})")

    def mac_seeds(self, c, cargo):
        """W1 on macOS: every seed runs through `confined_build` or `clean_run` (the exact policy
        selection real commands use, with no seed-only `deny_fork`), distinguishing fork denial,
        `posix_spawn` denial, read-only PATH sentinel refusal, absolute/relative unlisted exec
        denial, and `clean_run` policy refusal. A control launcher builds Notes byte for byte."""
        quoted_release = shlex.quote(str(c.o.release))
        python = mac_python_executable()
        sentinel_cargo = str(c.sentinels / "cargo")
        spawn_script = c.root / "seeded-posix-spawn.py"
        spawn_script.write_text(
            "import os, sys\n"
            "sys.stderr.write('SEED_BEFORE_SPAWN\\n'); sys.stderr.flush()\n"
            f"pid = os.posix_spawn({sentinel_cargo!r}, [{sentinel_cargo!r}, '--version'], os.environ)\n"
            "os.waitpid(pid, 0)\n"
            "sys.stderr.write('SEED_AFTER_SPAWN\\n'); sys.stderr.flush()\n"
            f"os.execv({str(c.o.release)!r}, [{str(c.o.release)!r}, *sys.argv[1:]])\n"
        )
        expected_sentinel = f"{c.sentinels / 'cargo'} --version"
        seeds = (
            ("control", f'exec {quoted_release} "$@"\n', (), None, None, None),
            ("fork in child",
             f"printf 'SEED_BEFORE_FORK\\n' >&2\ncargo --version\n"
             f"printf 'SEED_AFTER_FORK\\n' >&2\nexec {quoted_release} \"$@\"\n",
             (), "ended by the sandbox", "SEED_BEFORE_FORK", ("SEED_AFTER_FORK", SENTINEL_TAG)),
            ("posix_spawn in child",
             f'exec {shlex.quote(python)} {shlex.quote(str(spawn_script))} "$@"\n',
             (python,), "ended by the sandbox", "SEED_BEFORE_SPAWN", ("SEED_AFTER_SPAWN", SENTINEL_TAG)),
            ("cargo through PATH, in place",
             f'exec cargo --version\n',
             (), re.escape(f"tried to execute [{expected_sentinel!r}]"), SENTINEL_TAG, ()),
            ("/usr/bin/clang by absolute path, in place",
             f"printf 'SEED_BEFORE_ABS\\n' >&2\nexec /usr/bin/clang --version\n",
             (), "ended by the sandbox", "SEED_BEFORE_ABS", ("Apple clang", "clang version")),
            ("./clang by relative path, in place",
             f"cd /usr/bin && printf 'SEED_BEFORE_REL\\n' >&2 && exec ./clang --version\n",
             (), "ended by the sandbox", "SEED_BEFORE_REL", ("Apple clang", "clang version")),
        )
        for index, (label, body, extra_execs, refusal, before_mark, forbidden) in enumerate(seeds):
            launcher = c.root / f"seeded-launcher-{index}"
            launcher.write_text(f"#!/bin/sh\n{body}")
            launcher.chmod(0o755)
            out = c.root / f"seeded-site-{index}"
            result, _ = confined_build(c, f"seed {label}", launcher, c.root / "notes-v1", out,
                                       extra_execs=extra_execs)
            if refusal is None:
                assert_confined(f"seed {label}", result)
                passed(result)
                assert_fetched_nothing(f"seed {label}", result.stderr)
                assert not differing(c.root / "notes-site", out), differing(c.root / "notes-site", out)
                print(f"seed {label}: a launcher that runs nothing else is admitted and builds notes' site")
                continue
            with self.assertRaisesRegex(AssertionError, refusal) as refused:
                assert_confined(f"seed {label}", result)
            combined = result.stdout + result.stderr
            assert before_mark in combined, f"seed {label}: missing marker {before_mark!r}: {combined!r}"
            for mark in forbidden:
                assert mark not in combined, f"seed {label}: forbidden marker {mark!r} seen: {combined!r}"
            assert not out.exists(), f"seed {label}: a refused launcher built {out}"
            print(f"seed {label}: refused (exit {result.returncode}): {refused.exception}")
        # Also verify `clean_run` itself enforces confinement (not just `confined_build`).
        run_seed = c.root / "seeded-clean-run"
        run_seed.write_text("#!/bin/sh\nprintf 'SEED_RUN_EXEC\\n' >&2\nexec /usr/bin/clang --version\n")
        run_seed.chmod(0o755)
        with self.assertRaisesRegex(AssertionError, r"ended by the sandbox.*SEED_RUN_EXEC") as refused:
            clean_run(c, "seed clean_run", [run_seed], c.env, extra_execs=(run_seed,))
        assert "Apple clang" not in str(refused.exception), str(refused.exception)
        print(f"seed clean_run: refused: {refused.exception}")

    def host_matrix(self, c):
        """What the prebuilt CLI can say about native targets here: readiness, and the host-matrix
        checks of `build android` and `build ios`. None compiles a plan; packaging an APK or an iOS
        app is not in the pack. Readiness reads the host: an Android SDK under ANDROID_HOME,
        ANDROID_SDK_ROOT or HOME, which the clean environment has not, and on macOS
        `/Applications/Xcode.app`."""
        cache = c.root / "cache"
        setup = clean_run(c, "setup --check", [c.o.release, c.root / "notes-v1", c.url, cache, "--",
                                               "setup", "--check", "--json"], c.env)
        report = json.loads(passed(setup))["result"]
        targets = report["targets"]
        assert targets["web"] == {"ready": True, "mode": "local-no-platform-sdk", "remedy": None}, targets
        android = targets["android"]
        assert android["ready"] is False and android["mode"] is None and "ANDROID_HOME" in (android["remedy"] or ""), (
            android)
        for name in APPS:
            built = clean_run(c, f"{name}: build android", [c.o.release, c.root / f"{name}-v1", c.url, cache,
                                                            "--", "build", "android", "--json"], c.env)
            envelope = json.loads(built.stdout)
            assert built.returncode != 0 and envelope["verdict"] != "pass", envelope
            assert "ANDROID_HOME" in json.dumps(envelope["findings"]), envelope
        print("android: setup reports no SDK; the `build android` host-matrix check refuses naming "
              "ANDROID_HOME for notes and shop")
        self.ios(c, report)

    def ios(self, c, report):
        """On macOS, iOS is ready exactly when `/Applications/Xcode.app` exists, and `build ios`
        then reports `local-xcode` without writing to the app; without Xcode both refuse naming
        Xcode. On Linux, iOS requires a remote prebuilt host (`setup.remote-ios-required`)."""
        ios = report["targets"]["ios"]
        if IS_MACOS:
            xcode = Path("/Applications/Xcode.app").exists()
            assert report["host"] == "aarch64-apple-darwin", report
            if xcode:
                assert ios == {"ready": True, "mode": "local-xcode", "remedy": None}, ios
            else:
                assert ios["ready"] is False and ios["mode"] is None and "Xcode" in (ios["remedy"] or ""), ios
        else:
            xcode = False
            assert report["host"] == "x86_64-unknown-linux-gnu", report
            assert (ios["ready"] is False and ios["mode"] is None
                    and "remote" in (ios["remedy"] or "").lower()), ios
        for name in APPS:
            app = c.root / f"{name}-v1"
            before = snapshot(app)
            built = clean_run(c, f"{name}: build ios", [c.o.release, app, c.url, c.root / "cache", "--",
                                                        "build", "ios", "--json"], c.env)
            envelope = json.loads(built.stdout)
            if IS_MACOS and xcode:
                result = json.loads(passed(built))["result"]
                assert envelope["verdict"] == "pass", envelope
                assert (result["target"], result["build_mode"]) == ("ios", "local-xcode"), result
            else:
                assert built.returncode != 0 and envelope["verdict"] != "pass", envelope
                needle = "Xcode" if IS_MACOS else "remote prebuilt host"
                assert needle in json.dumps(envelope["findings"]), envelope
            assert snapshot(app) == before, f"{name}: build ios wrote to the app"
        if IS_MACOS:
            print(f"ios: Xcode.app {'present' if xcode else 'absent'}; setup reports {ios}; `build ios` "
                  f"{'plans local-xcode' if xcode else 'refuses naming Xcode'} for notes and shop, "
                  "running no Xcode tool")
        else:
            print(f"ios: setup reports {ios}; `build ios` refuses naming remote prebuilt host "
                  "for notes and shop")

    def assert_served(self, label, fetched):
        for name in APPS:
            assert f"/stream/{name}/update.json" in fetched, f"{label}: {fetched}"
            assert any(path.startswith(f"/stream/{name}/blobs/") for path in fetched), f"{label}: {fetched}"
        assert all(path.endswith("/update.json") or "/blobs/" in path for path in fetched), fetched
        print(f"{label}: {len(fetched)} requests to the loopback delivery origin "
              f"({sum(path.endswith('/update.json') for path in fetched)} for update.json)")

    def host_leg(self, vectors, server):
        """The host controller runs as the test harness, outside the clean environment: it is the
        device's side of delivery, and it reads only the clean builds and the releases signed from them."""
        before = len(server.requests)
        argv = ["cargo", "test", "--locked", "-p", "exact-delivery", "--test", "clean_machine", "--",
                "--nocapture", "--test-threads=1"]
        result = subprocess.run(argv, cwd=CHECKOUT, capture_output=True, text=True, timeout=1800,
                                env=dict(os.environ, EXACT_CLEAN_MACHINE_VECTORS=str(vectors)))
        print(result.stdout[-4000:])
        assert result.returncode == 0, result.stdout[-8000:] + result.stderr[-4000:]
        assert "test result: ok. 3 passed" in result.stdout, result.stdout[-2000:]
        for name in APPS:
            for line in ("journey passed", "seed refused: tampered blob", "seed refused: uncounted failure"):
                assert f"{name}: {line}" in result.stdout, f"{name}: {line}"
        self.assert_served("host", server.requests[before:])

    def web_leg(self, vectors, server):
        before = len(server.requests)
        argv = [BUN, "test", "toolchain/tests/clean_machine_web.test.mjs"]
        result = subprocess.run(argv, cwd=CHECKOUT, capture_output=True, text=True, timeout=600,
                                env=dict(os.environ, EXACT_CLEAN_MACHINE_VECTORS=str(vectors)))
        print(result.stdout[-4000:], result.stderr[-4000:])
        assert result.returncode == 0, result.stdout[-8000:] + result.stderr[-8000:]
        assert re.search(r"^ 5 pass$", result.stderr, re.M) and re.search(r"^ 0 fail$", result.stderr, re.M), (
            result.stderr[-2000:])
        assert not re.search(r"^ \d+ skip$", result.stderr, re.M), result.stderr[-2000:]
        self.assert_served("web", server.requests[before:])


if __name__ == "__main__":
    sys.exit("Run through publish_test.py: python3 toolchain/tests/publish_test.py target/debug CleanMachine")
