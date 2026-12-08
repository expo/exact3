"""A machine without Rust installs the signed pack, checks and builds Notes and Shop for the web, and
delivers their builds as signed updates that the host controller and the published `delivery.js`
stage, refuse and roll back.

The pack is published at sequence 1 into an origin served over HTTPS on loopback, with a fixture
CA the clean environment trusts through `SSL_CERT_FILE`, and installed from it under a PATH and
HOME from which no Rust tool can be found. Every command runs under `strace` and executes no
compiler or Rust tool: each build executes the release bootstrap and the installed core and
nothing else, and fetches nothing. `exact check` runs the Contract compiler through lowering on
each app. Each app is built twice (the builds must agree) and once by the checkout's development
CLI (the bytes must agree).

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

Run it on Linux x86-64 after packing, as `toolchain/README.md` describes:
`python3 toolchain/tests/publish_test.py target/debug CleanMachine`.
"""
import base64
import hashlib
import json
import os
import re
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time
from types import SimpleNamespace
import unittest

from https_test import hosted
from prebuilt_test import (
    CHECKOUT, HAS_STRACE, PACK, SignedOrigin, assert_execs, clean_build, clean_env, timed,
)
from publish_test import FIXTURE_CRYPTO, command, passed, sha, write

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


def traced_run(label, argv, root, env):
    """Runs a clean-machine command under `strace` and refuses any compiler or Rust tool it executes."""
    log = root / "strace-exec"
    result = timed(label, ["/usr/bin/strace", "-f", "-qq", "-o", log, "-e", "trace=execve,execveat", *argv],
                   cwd=root, env=env)
    tried = compiler_execs(log.read_text().splitlines())
    assert not tried, f"{label} tried to execute {sorted(set(tried))}"
    return result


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
        if not HAS_STRACE:
            if sys.platform.startswith("linux"):
                self.fail("install strace: on Linux the clean-machine acceptance traces every command with it")
            raise unittest.SkipTest("the clean-machine acceptance traces each command with Linux strace")
        assert PACK, "set EXACT_TOOLCHAIN_TEST_PACK to a pack of the current committed revision"
        assert os.environ.get("EXACT_TOOLCHAIN_TEST_SIGNING_KEY"), "use the fixture signing key pinned by the pack"
        assert BUN, "put Bun on PATH"
        print(f"bun {passed(command(BUN, '--version')).strip()} at {BUN}")
        reference_cli = CHECKOUT / "target/debug/exact"
        assert reference_cli.is_file(), "build the reference CLI: cargo build --locked -p exact-cli --bins"
        with tempfile.TemporaryDirectory(prefix="exact-clean-machine-") as folder:
            root = Path(folder).resolve()
            o = SignedOrigin(root, Path(PACK).resolve())
            core = root / "cache" / o.record["hash"] / "bin/exact"
            env = clean_env(root)
            delivery_origin = root / "delivery-origin"
            delivery_origin.mkdir()
            with hosted(o.s, tls=True) as toolchain, \
                    hosted(SimpleNamespace(origin=delivery_origin, env={}), tls=False) as server:
                tls_env = dict(env, SSL_CERT_FILE=str(root / "tls-ca.pem"))
                c = SimpleNamespace(root=root, o=o, env=tls_env, url=toolchain.url, toolchain=toolchain,
                                    core=core, reference_cli=reference_cli, signer=Signer(root),
                                    now=int(time.time()), delivery_url=server.url)
                vectors = {"commit": o.record["commit"], "now": c.now, "apps": {}}
                for index, name in enumerate(APPS):
                    vectors["apps"][name] = self.app(c, name, cold=index == 0)
                self.seeded_compiler_exec(c)
                self.android(c)
                clean_env(root)
                print("clean environment at the end: no rustc, cargo or rustup on PATH, "
                      "and no .cargo or .rustup in HOME")
                path = root / "vectors.json"
                write(path, vectors)
                self.host_leg(path, server)
                self.web_leg(path, server)

    def install(self, c, name, app, cold):
        """Installs the pinned pack over HTTPS: an `update` and a `--verify` from the loopback
        origin, with the fixture CA the only one the clean environment trusts."""
        record, cache, toolchain = c.o.record, c.root / "cache", c.toolchain
        if cold:
            untrusted = {key: value for key, value in c.env.items() if key != "SSL_CERT_FILE"}
            refused = traced_run(f"{name}: bootstrap update without the fixture CA",
                                 [c.o.release, app, c.url, cache, "--", "update"], c.root, untrusted)
            said = refused.stdout + refused.stderr
            assert refused.returncode != 0 and "toolchain.origin-tls" in said, said
            assert not cache.exists(), "a refused install wrote the cache"
        toolchain.requests.clear()
        passed(traced_run(f"{name}: bootstrap update over HTTPS",
                          [c.o.release, app, c.url, cache, "--", "update"], c.root, c.env))
        passed(traced_run(f"{name}: bootstrap --verify over HTTPS",
                          [c.o.release, app, c.url, cache, "--verify", "--", "version"], c.root, c.env))
        archives = [f"/stream/{row['hash']}.tar.gz" for row in [record, *record["parts"].values()]]
        fetched = toolchain.requests
        assert "/stream/head.json" in fetched and "/stream/trust/targets.txt" in fetched, fetched
        assert "/stream/trust/timestamp.txt" in fetched, fetched
        if cold:
            assert f"/stream/commits/{record['commit']}.json" in fetched, fetched
            assert sorted(path for path in fetched if path.endswith(".tar.gz")) == sorted(archives), fetched
            for row in [record, *record["parts"].values()]:
                assert (cache / row["hash"] / ".complete.json").is_file(), row["hash"]
                archive = f"{row['hash']}.tar.gz"
                assert (cache / archive).read_bytes() == (c.o.s.origin / archive).read_bytes(), archive
        else:
            assert set(path for path in fetched if path.endswith(".tar.gz")) <= set(archives), fetched
        print(f"{name}: installed over HTTPS from {c.url}: {len(fetched)} requests, "
              f"{len([p for p in fetched if p.endswith('.tar.gz')])} archives")

    def check(self, c, app):
        """`exact check` runs the Contract compiler through lowering on the app's `app.contract`."""
        result = traced_run(f"{app.name}: exact check", [c.o.release, app, c.url, c.root / "cache", "--",
                                                         "check", app / "app.contract", "--json"], c.root, c.env)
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
            return app

        def build(app, out):
            result, trace = clean_build(root, release, c.env, app, c.url, cache, out, trace=True)
            report = json.loads(passed(result))
            refusals = [f for f in report["findings"] if f["severity"] != "warning"]
            assert report["exit_code"] == 0 and not refusals, refusals
            warnings.update(f["id"] for f in report["findings"])
            assert_rust_free(trace, release, c.core)
            assert_fetched_nothing(f"{name}: build {out.name}", result.stderr)
            return out

        warnings = set()
        embedded = copy("v1")
        passed(traced_run(f"{name}: bootstrap trust-root", [release, "trust-root", embedded, o.root1], root, c.env))
        self.install(c, name, embedded, cold)
        updated = copy("v2")
        anchor, replacement, shown = EDITS[name]
        text = (updated / "app.contract").read_text()
        assert text.count(anchor) == 1, f"{name}: the edit's anchor must occur once in app.contract: {anchor!r}"
        (updated / "app.contract").write_text(text.replace(anchor, replacement))
        checks = {label: self.check(c, app) for label, app in (("v1", embedded), ("v2", updated))}
        print(f"{name}: exact check under strace: {checks}")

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
        launcher = c.root / "seeded-launcher"
        launcher.write_text(f"#!/bin/sh\ncargo --version\nrustc --version\n{cargo} --version\n"
                            f'exec {c.o.release} "$@"\n')
        launcher.chmod(0o755)
        home = c.root / "seeded-home"
        home.mkdir()
        result, trace = clean_build(c.root, launcher, dict(c.env, HOME=str(home)), c.root / "notes-v1", c.url,
                                    c.root / "cache", c.root / "seeded-site", trace=True)
        with self.assertRaisesRegex(AssertionError, "tried to execute .*cargo"):
            assert_rust_free(trace, launcher, c.o.release, c.core)
        print(f"seed: a launcher that executes Cargo and rustc is refused ({sorted(set(compiler_execs(trace)))})")

    def android(self, c):
        """What the prebuilt CLI can say about Android here: readiness, and the host-matrix check's
        refusal without an SDK. Neither compiles a plan; packaging an APK is not in the pack."""
        cache = c.root / "cache"
        setup = traced_run("setup --check", [c.o.release, c.root / "notes-v1", c.url, cache, "--",
                                             "setup", "--check", "--json"], c.root, c.env)
        targets = json.loads(passed(setup))["result"]["targets"]
        assert targets["web"]["ready"], targets
        assert not targets["android"]["ready"] and "ANDROID_HOME" in targets["android"]["remedy"], targets
        for name in APPS:
            built = traced_run(f"{name}: build android", [c.o.release, c.root / f"{name}-v1", c.url, cache,
                                                          "--", "build", "android", "--json"], c.root, c.env)
            envelope = json.loads(built.stdout)
            assert built.returncode != 0 and envelope["verdict"] != "pass", envelope
            assert "ANDROID_HOME" in json.dumps(envelope["findings"]), envelope
        print("android: setup reports no SDK; the `build android` host-matrix check refuses naming "
              "ANDROID_HOME for notes and shop")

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
