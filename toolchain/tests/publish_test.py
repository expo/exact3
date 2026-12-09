"""Exercise the built publisher, bootstrap and update verb against one directory."""
from concurrent.futures import ThreadPoolExecutor
import fcntl
import hashlib
import json
import os
from pathlib import Path
import random
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import unittest

sys.dont_write_bytecode = True

FIRST, SECOND, THIRD = "1" * 40, "2" * 40, "3" * 40
SIGNED_FIELDS = ("sequence", "signed_at", "target", "commit", "record_sha256", "core_sha256")
if len(sys.argv) < 2 or sys.argv[1].startswith("-"):
    raise SystemExit("Use publish_test.py BINS [--stream | TEST ...]")
BINS = Path(sys.argv[1]).resolve()
TARGET = subprocess.check_output([BINS / "exact-bootstrap", "target"], text=True).strip()
COUNTS = os.environ.get("EXACT_TOOLCHAIN_TEST_RELEASE") != "1"
# `--stream` runs the directory stream once with both optional parts and requires every refusal below.
STREAM = "--stream" in sys.argv[2:]
STREAM_REFUSALS = ("toolchain.head-signature", "toolchain.head-stale", "toolchain.directory-overlap",
                   "toolchain.archive-size", "toolchain.origin-unchecked")
REFUSED = []

FIXTURE_CRYPTO = """
import {createPrivateKey, createPublicKey, generateKeyPairSync, sign, verify} from "node:crypto";
import {readFileSync, writeFileSync} from "node:fs";
const [operation, path, message, signature] = process.argv.slice(1);
if (operation === "generate") {
    const {privateKey} = generateKeyPairSync("ed25519");
    writeFileSync(path, privateKey.export({type: "pkcs8", format: "der"}), {mode: 0o600});
}
const key = createPrivateKey({key: readFileSync(path), type: "pkcs8", format: "der"});
if (key.asymmetricKeyType !== "ed25519") throw new Error("Use an Ed25519 fixture key");
if (operation === "verify") {
    const good = verify(null, readFileSync(message), createPublicKey(key), Buffer.from(signature, "hex"));
    process.stdout.write(String(good));
    process.exit(0);
}
const bytes = operation === "sign"
    ? sign(null, readFileSync(message), key)
    : createPublicKey(key).export({type: "spki", format: "der"}).subarray(-32);
process.stdout.write(bytes.toString("hex"));
"""


def sha(data):
    return hashlib.sha256(data).hexdigest()


def signed_message(values):
    return "exact-toolchain-head-v2\n" + "".join(f"{values[k]}\n" for k in SIGNED_FIELDS)


def write(path, value):
    path.write_text(json.dumps(value) + "\n")


def command(*args, cwd=None, env=None):
    return subprocess.run(args, cwd=cwd, env=env, capture_output=True, text=True, timeout=10)


def passed(result):
    assert result.returncode == 0, (result.args, result.stdout, result.stderr)
    return result.stdout


def refused(result, code):
    assert result.returncode != 0, (code, result.stdout)
    if "--json" in result.args:
        envelope = json.loads(result.stdout)
        finding, = envelope["findings"]
        assert envelope["verdict"] != "pass" and envelope["exit_code"] == result.returncode
        observed = finding["actual"] or finding["id"]
        assert observed == code, (code, finding)
    else:
        diagnostic, = [line.strip() for line in result.stderr.splitlines() if line.strip().startswith("toolchain.")]
        assert diagnostic.partition(":")[0] == code, (code, diagnostic)
    REFUSED.append(code)
    print(f"refused {code}")


def snapshot(root):
    return {
        str(p.relative_to(root)): (p.stat().st_mode, p.read_bytes() if p.is_file() else None)
        for p in root.rglob("*")
    }


def update_schema():
    ops = json.loads(passed(command(BINS / "exact", "ops", "update", "--json")))
    row, = ops["result"]["operations"]
    return row["output_schema"]["properties"]["result"]["anyOf"][1]


def update_result(output, schema, old=False):
    envelope = json.loads(output.stdout if old else passed(output))
    assert envelope["verb"] == "update"
    assert envelope["verdict"] == ("findings" if old else "pass")
    assert output.returncode == envelope["exit_code"] == int(old)
    assert [row["id"] for row in envelope["findings"]] == (["toolchain.head-old"] if old else [])
    result = envelope["result"]
    assert set(result) == set(schema["required"]), result
    for name, property_ in schema["properties"].items():
        if "type" in property_:
            assert type(result[name]) is {"integer": int, "string": str, "boolean": bool}[property_["type"]], result
        else:
            assert result[name] in property_["enum"], result
    return result


def waits_for_lock(pending):
    """A release build prints no stage line: its wait is seen as x86-64 Linux's flock call."""
    if sys.platform != "linux":
        pending.kill(), pending.communicate()
        raise unittest.SkipTest("a release build's wait for a lock is read from /proc/<pid>/syscall, which only Linux has")
    syscall, deadline = Path(f"/proc/{pending.pid}/syscall"), time.monotonic() + 5
    while syscall.read_text().split()[0] != "73":
        assert pending.poll() is None and time.monotonic() < deadline, f"{pending.args[0]} did not wait for the lock"
        time.sleep(0.005)


def abort_waiting(argv, directory, env):
    lock = os.open(directory, os.O_RDONLY)
    try:
        fcntl.flock(lock, fcntl.LOCK_EX)
        pending = subprocess.Popen(argv, cwd=directory, env=env,
                                   stderr=subprocess.PIPE, text=True)
        try:
            if COUNTS:
                marker = ("toolchain-app-lock" if Path(argv[0]).name == "exact"
                          else "toolchain-read qualification ")
                lock_marker(pending, marker)
            else:
                waits_for_lock(pending)
        finally:
            pending.terminate()
            assert pending.wait(timeout=10) < 0
            pending.stderr.close()
    finally:
        os.close(lock)


class Slice:
    def __init__(self, root, schema):
        self.schema = schema
        self.app, self.origin, self.pack, self.qual, self.cache = (
            root / name for name in ("app", "origin", "pack", "qualifications", "cache")
        )
        self.signer = root / "signer"
        for directory in (self.app, self.origin, self.pack, self.qual, self.pack / "commits", self.signer):
            directory.mkdir()
        self.key = self.signer / "signing.der"
        self.ledger = self.signer / "signing.der.ledger"
        self.records = self.signer / "signing.der.records"
        self.ledger.touch(mode=0o600)
        if key := os.environ.get("EXACT_TOOLCHAIN_TEST_SIGNING_KEY"):
            self.key.write_bytes(Path(key).read_bytes())
            self.key.chmod(0o600)
        operation = "public" if self.key.exists() else "generate"
        pub = passed(command("bun", "-e", FIXTURE_CRYPTO, operation, self.key))
        self.env = dict(
            os.environ, EXACT_TOOLCHAIN_ORIGIN=str(self.origin),
            EXACT_TOOLCHAIN_CACHE=str(self.cache),
            **fixture_backup(root, self.signer),
            EXACT_TOOLCHAIN_DEV_PUBLIC_KEY_HEX=pub if COUNTS else "0" * 64,
            EXACT_TOOLCHAIN_WORK_COUNTS="1",
        )
        self.head = self.origin / "head.json"
        self.app_file = self.app / "app.json"
        self.script = "#!/bin/sh\nprintf 'pinned fixture ran\\n'\n"

    def build(self, commit, size, names, files=1, target=TARGET):
        parts = {}
        pins_path = self.pack / "pins.json"
        for name, entry in (*names, ("core", "bin/exact")):
            source = self.pack / (commit + name)
            path = source / entry
            path.parent.mkdir(parents=True)
            path.write_text(self.script)
            path.chmod(0o755)
            (source / "payload").write_bytes(random.Random(commit + name).randbytes(size))
            for extra in range(1, files):
                (source / "more" / str(extra)).parent.mkdir(exist_ok=True)
                (source / "more" / str(extra)).write_text(f"{commit} {extra}\n")
            pins = parts if name == "core" else {}
            write(pins_path, {n: {"sha256": p["hash"], "archive_bytes": p["archive_bytes"]} for n, p in pins.items()})
            packed = json.loads(passed(command(
                BINS / "exact-bootstrap", "pack", source, commit, target, self.pack, name, pins_path
            )))
            if name != "core":
                parts[name] = packed
        row = dict(packed, commit=commit, tree="a" * 40, target=target, parts=parts, packed_sequence=int(commit[0]))
        write(self.pack / "commits" / f"{commit}.json", row)
        return row

    def qualify(self, commit, green, **more):
        write(self.qual / f"{commit}.json", dict(fixture_qualification(self, commit, green), **more))

    def publisher(self, commit, expected, pack=None):
        return [BINS / "exact-toolchain-publish", pack or self.pack, self.qual, self.origin, commit, expected, self.key]

    def publish(self, commit, expected=None, pack=None):
        expected = expected or (sha(self.head.read_bytes()) if self.head.exists() else "absent")
        return command(*self.publisher(commit, expected, pack), env=self.env)

    def withdraw(self, commit):
        return self.publish(commit, pack="--withdraw")

    def repair_argv(self, *pack):
        return [BINS / "exact-toolchain-publish", "--repair-head", self.origin, self.key, *pack]

    def repair(self, *pack):
        return command(*self.repair_argv(*pack), env=self.env)

    def plant(self, shape):
        """What an origin writer can leave at head.json besides bytes."""
        self.outside = self.app.parent / "outside"
        self.outside.write_bytes(b"kept")
        self.head.unlink(missing_ok=True)
        if shape == "link":
            self.head.symlink_to(self.outside)
        elif shape == "special file":
            os.mkfifo(self.head)
        elif shape == "other bytes":
            self.head.write_bytes(b"{}")
        else:
            self.head.mkdir()
            if shape == "full directory":
                (self.head / "child").write_text("left\n")

    def repair_past(self, shape, first=None):
        """What is at the head's name and is no regular file stops the signer until the operator removes it."""
        result = first or self.repair()
        if first is None:
            refused(result, "toolchain.io")
            assert UNREAD in result.stderr, result.stderr
        elif "directory" in shape:
            refused(result, "toolchain.head-invalid")
            assert "remove the directory at head.json" in result.stderr, result.stderr
        if result.returncode:
            shutil.rmtree(self.head) if self.head.is_dir() and not self.head.is_symlink() else self.head.unlink()
            result = self.repair()
        passed(result)
        assert self.head.is_file() and not self.head.is_symlink() and self.outside.read_bytes() == b"kept"

    def update(self, *args, cwd=None, json=True):
        run = lambda: command(BINS / "exact", "update", *(["--json"] if json else []), *args,
                              cwd=cwd or self.app, env=self.env)
        if COUNTS or self.env.get("EXACT_TOOLCHAIN_ORIGIN") != str(self.origin):
            return run()
        # A release CLI reads no directory origin: the HTTPS fixture serves this one's files.
        from https_test import hosted

        before = self.env.copy()
        try:
            with hosted(self):
                return run()
        finally:
            self.env = before

    def updater(self, app=None, cache=None):
        """An update from this directory origin: the CLI in development, and in a release build
        the bootstrap, which reads a directory origin only when told to trust it."""
        if COUNTS:
            return [BINS / "exact", "update", "--json"]
        return [BINS / "exact-bootstrap", app or self.app, self.origin, cache or self.cache,
                "--airgapped-origin", "--", "update"]

    def updated(self, output):
        """Whether an updater's output says it moved the pin."""
        if "--json" in output.args:
            return update_result(output, self.schema)["status"] == "updated"
        return "Updated toolchain" in passed(output)

    def rows(self):
        return [json.loads(line) for line in self.ledger.read_bytes().splitlines()]

    def signed(self, data):
        """The head these bytes hold, if its signature verifies under the fixture key."""
        try:
            values = json.loads(data)
            message = self.pack / "message"
            message.write_text(signed_message(values))
            good = command("bun", "-e", FIXTURE_CRYPTO, "verify", self.key, message, values["signature"])
        except (ValueError, KeyError, TypeError):
            return None
        return values if good.stdout == "true" else None

    def pin(self):
        return json.loads(self.app_file.read_text())["toolchain"]

    def bootstrap_args(self, *args):
        return [BINS / "exact-bootstrap", self.app, self.origin, self.cache,
                "--airgapped-origin", "--", *args]

    def bootstrap(self, *args):
        return command(*self.bootstrap_args(*args), env=self.env)

    def directory_update(self, *args):
        return self.update(*args) if COUNTS else self.bootstrap("update", *args)

    def reads(self, result, expected):
        if COUNTS:
            assert_reads(result.stderr, expected)

    def check(self, pin):
        before = snapshot(self.app)
        start = time.monotonic()
        output = self.directory_update("--check")
        elapsed = (time.monotonic() - start) * 1000
        if COUNTS:
            result = update_result(output, self.schema)
            assert 0 <= result["head_age_seconds"] <= 30 and not result["head_age_warning"]
            assert result["head_future_seconds"] <= 30, result
        else:
            states = {f"Toolchain sha256:{pin} is current": "current",
                      f"Toolchain sha256:{pin} is available; retaining {self.pin()}": "available"}
            status, signed_time = passed(output).splitlines()
            assert status in states, status
            age = re.fullmatch(r"The head's signed time is (\d+) s (old|ahead of this clock)\.", signed_time)
            assert age and int(age[1]) <= 30, signed_time
            result = {"toolchain": f"sha256:{pin}", "status": states[status]}
        head_bytes = self.head.stat().st_size
        assert result["toolchain"] == f"sha256:{pin}" and head_bytes <= 512, (result, head_bytes)
        assert result["status"] in ("available", "current"), result
        self.reads(output, {"head": [head_bytes]})
        check_kept_pin_and_files(before, snapshot(self.app))
        print(f"check {head_bytes} bytes, {elapsed:.1f} ms")
        return result

    def sign_head(self, values):
        message = self.pack / "message"
        message.write_text(signed_message(values))
        signature = passed(command("bun", "-e", FIXTURE_CRYPTO, "sign", self.key, message))
        write(self.head, dict(values, signature=signature))

    def client_refuses(self, code):
        before = snapshot(self.app), cache_digest(self.cache), snapshot(self.origin)
        if COUNTS:
            refused(self.update(), code)
        refused(self.bootstrap("update"), code)
        assert before == (snapshot(self.app), cache_digest(self.cache), snapshot(self.origin))


def assert_reads(log, expected):
    counts = {}
    for line in log.splitlines():
        if line.startswith("toolchain-read "):
            _, kind, size = line.split()
            counts.setdefault(kind, []).append(int(size))
    assert {kind: sorted(sizes) for kind, sizes in counts.items()} == {
        kind: sorted(sizes) for kind, sizes in expected.items()
    }, (counts, expected)
    print(f"origin reads {counts}")


def check_seeded_extra_read(head, update):
    head_bytes = head.stat().st_size
    archive_read = next(line for line in update.stderr.splitlines() if line.startswith("toolchain-read archive "))
    for extra in (f"toolchain-read head {head_bytes}", archive_read):
        _, kind, size = extra.split()
        with unittest.TestCase().assertRaises(AssertionError) as refusal:
            assert_reads(f"toolchain-read head {head_bytes}\n{extra}", {"head": [head_bytes]})
        observed, expected = refusal.exception.args[0]
        assert observed[kind] == expected.get(kind, []) + [int(size)], refusal.exception
        print(f"refused seeded extra {kind} read")


def traced(root, argv, env, cwd=None, inject=None, calls="", during=None, tracee_schedule=None, strings=32):
    trace = root / "syscalls"
    # One injection, or several on distinct syscalls.
    injections = [inject] if isinstance(inject, str) else inject or []
    options = [option for spec in injections for option in ("-e", f"inject={spec}")]
    argv = ["strace", "-qq", "-yy", "-s", str(strings), "-o", trace, "-e",
            "trace=fsync,rename,renameat,renameat2" + calls, *options, *argv]
    if during is None and tracee_schedule is None:
        output = command(*argv, cwd=cwd, env=env)
    else:
        with subprocess.Popen([str(arg) for arg in argv], cwd=cwd, env=env,
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True) as pending:
            try:
                if tracee_schedule:
                    tracee_schedule(pending)
                else:
                    during()
            finally:
                out, err = pending.communicate(timeout=10)
            output = subprocess.CompletedProcess(argv, pending.returncode, out, err)
    return output, trace.read_text().splitlines()


def synced_before(trace, index, path):
    """Whether a successful fsync of exactly this path precedes the trace line at index."""
    return any(line.startswith("fsync(") and f"<{path}>" in line and line.rstrip().endswith("= 0")
               for line in trace[:index])


def held(argv, directory, env, act, cwd=None):
    """Runs argv while this process holds the directory's lock, acts once argv has checked
    its directories and can go no further than that lock, then releases it."""
    lock = os.open(directory, os.O_RDONLY)
    try:
        fcntl.flock(lock, fcntl.LOCK_EX)
        pending = subprocess.Popen([str(arg) for arg in argv], cwd=cwd, env=env,
                                   stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        first = ""
        if COUNTS:
            # Development prints one stage line after the separation and before the lock.
            marker = ("toolchain-app-lock" if Path(argv[0]).name == "exact"
                      else "toolchain-read qualification ")
            first = lock_marker(pending, marker)
        else:
            waits_for_lock(pending)
        act()
    finally:
        os.close(lock)
    out, err = pending.communicate(timeout=10)
    return subprocess.CompletedProcess(argv, pending.returncode, out, first + err)


def names_rename(line, destination):
    destination = Path(destination)
    return line.startswith("rename") and (
        f'"{destination}"' in line or f'<{destination.parent}>, "{destination.name}"' in line)


def at_trace(root, matches, act):
    trace = root / "syscalls"
    deadline = time.monotonic() + 5
    while time.monotonic() < deadline:
        lines = trace.read_text().splitlines() if trace.exists() else []
        if lines and matches(lines[-1]):
            act()
            return
        time.sleep(0.005)
    raise AssertionError(f"did not reach the scheduled syscall: {lines}")


def durable_rename(trace, destination, directory):
    index, = [i for i, line in enumerate(trace)
              if names_rename(line, destination)]
    assert any(line.startswith("fsync(") and f"<{directory}>" in line
               for line in trace[index + 1:]), (destination, trace)
    call = trace[index].split("(", 1)[0]
    count = sum(line.startswith(f"{call}(") for line in trace[:index + 1])
    return call, count


def stop_after_the_ledger_rename(s, root):
    """Publishes one head, then kills a second publisher in the signer directory's sync."""
    output, trace = traced(root, s.publisher(FIRST, "absent"), s.env)
    passed(output)
    renamed, = [i for i, line in enumerate(trace) if line.startswith("rename") and f'"{s.ledger}"' in line]
    syncs = sum(line.startswith("fsync(") for line in trace[:renamed])
    old_head = s.head.read_bytes()
    output, trace = traced(root, s.publisher(SECOND, sha(old_head)), s.env,
                           inject=f"fsync:error=EINTR:signal=SIGKILL:when={syncs + 1}")
    assert output.returncode == -signal.SIGKILL, (output, trace)
    assert trace[-2].startswith("fsync(") and f"<{s.signer}>" in trace[-2], trace
    assert any(line.startswith("rename") and f'"{s.ledger}"' in line for line in trace), trace
    assert len(s.rows()) == 2 and s.head.read_bytes() == old_head
    return old_head


def crash_at(root, argv, env, boundary, destination, cwd=None):
    call, count = boundary
    output, trace = traced(root, argv, env, cwd,
                           inject=f"{call}:error=EINTR:signal=SIGKILL:when={count}")
    assert output.returncode == -signal.SIGKILL, (output, trace)
    assert trace[-2].startswith(f"{call}(") and names_rename(trace[-2], destination), trace


UNREAD = "head.json was not read whole and stable"
UNCHECKED = "run `exact update` with the origin reachable, or name a cache outside the origin"


def launch(s, app, origin, cache, *flags):
    airgapped = ["--airgapped-origin"]
    return command(BINS / "exact-bootstrap", app, origin, cache, *airgapped, *flags, "--", "version", env=s.env)


def warm_launch(s, app, origin, cache, *flags):
    """A complete pin whose app recorded this origin and cache runs: nothing looks at the origin."""
    result = launch(s, app, origin, cache, *flags)
    assert result.returncode == 0, f"a warm launch was refused: {result.stderr.strip()}"
    assert result.stdout == "pinned fixture ran\n", result
    assert "://" in str(origin) or "using cached pin" in result.stderr, result
    looked = [line for line in result.stderr.splitlines() if line.startswith(("toolchain-resolve", "toolchain-read"))]
    assert looked == [], f"a warm launch looked at its origin: {looked}"
    work = [line for line in result.stderr.splitlines() if line.startswith("toolchain-hash")]
    assert "--verify" in flags or work == [], f"a warm launch hashed what it ran: {work}"


def absent_origin(s, root):
    """With the origin gone, the app that recorded its cache launches; a fresh app with the pin and the cache does not."""
    s.origin.rename(root / "origin-away")
    try:
        warm_launch(s, s.app, s.origin, s.cache)
        (root / "fresh-app").mkdir()
        shutil.copy(s.app_file, root / "fresh-app" / "app.json")
        result = launch(s, root / "fresh-app", s.origin, s.cache)
        assert result.returncode != 0, f"an app with no record launched with its origin absent: {result.stdout.strip()}"
        refused(result, "toolchain.origin-unchecked")
        assert UNCHECKED in result.stderr and not (root / "fresh-app" / ".exact").exists(), result.stderr
    finally:
        (root / "origin-away").rename(s.origin)


def fresh(folder, commits=(FIRST, SECOND), names=(), files=1):
    """A slice whose commits are packed and qualified and whose app pins the first."""
    s = Slice(Path(folder).resolve(), update_schema())
    packs = {commit: s.build(commit, 128, names, files) for commit in commits}
    for commit in commits:
        s.qualify(commit, True)
    write(s.app_file, {"toolchain": f"sha256:{packs[commits[0]]['hash']}"})
    return s, packs


def control_free(result, code):
    text = result.stdout + result.stderr
    assert result.returncode != 0 and code in text, (code, text)
    found = sorted({ch for ch in text if ch != "\n" and (ord(ch) < 32 or ord(ch) == 127)})
    assert not found and "forged" not in text, f"unsigned bytes reached the terminal: {found!r} in {text!r}"


def refused_naming(result, code, name):
    refused(result, code)
    assert name in result.stderr, (name, result.stderr)


def keeps_the_receipt(result, code):
    refused(result, code)
    text = result.stdout + result.stderr
    assert "toolchainRelease" not in text and "remove" not in text.lower(), (
        f"a refusal asked for the receipt: {text}")
    return text


def swap(directory, other):
    """Puts another directory at a path the command has already resolved."""
    directory.rename(directory.with_name(directory.name + ".checked"))
    other.rename(directory)


class Attacks(unittest.TestCase):
    """Each test carries one attack out with the built commands against a temporary origin."""

    @unittest.skipUnless(sys.platform == "linux" and shutil.which("strace"), "requires Linux strace")
    def test_no_signed_head_before_its_ledger_row(self):
        with tempfile.TemporaryDirectory() as folder:
            s, _ = fresh(folder, (FIRST, SECOND, THIRD))
            root = s.app.parent
            output, trace = traced(root, s.publisher(FIRST, "absent"), s.env)
            passed(output)
            ledger_crash = durable_rename(trace, s.ledger, s.signer)
            old_head = s.head.read_bytes()
            crash_at(root, s.publisher(SECOND, sha(old_head)), s.env, ledger_crash, s.ledger)
            assert len(s.rows()) == 1 and s.head.read_bytes() == old_head
            heads = [s.signed(path.read_bytes()) for path in s.origin.rglob("*") if path.is_file()]
            stray = [head for head in heads if head and head["sequence"] > 1]
            passed(s.publish(THIRD))
            forks = [(head, row) for head in stray for row in s.rows()
                     if head["sequence"] == row["sequence"] and head != row]
            assert not stray and not forks, (
                f"{len(stray)} signed head(s) under the origin for a sequence the ledger did not "
                f"hold; {len(forks)} sequence(s) then signed twice with different fields: {forks}")

    def test_repair_verifies_what_it_restores(self):
        with tempfile.TemporaryDirectory() as folder:
            s, packs = fresh(folder)
            passed(s.publish(FIRST))
            old_head = s.head.read_bytes()
            passed(s.publish(SECOND))
            new_head = s.head.read_bytes()
            # The state a crash leaves after the ledger append and before the head rename.
            s.head.write_bytes(old_head)
            name = f"{packs[SECOND]['hash']}.tar.gz"
            blob, record = s.origin / name, s.origin / "commits" / f"{SECOND}.json"
            clean, clean_record = blob.read_bytes(), record.read_bytes()
            for damage, code in ((bytes([clean[0] ^ 1]) + clean[1:], "toolchain.hash-mismatch"),
                                 (clean + b" ", "toolchain.archive-size"),
                                 (None, "toolchain.archive-unavailable")):
                blob.unlink()
                if damage:
                    blob.write_bytes(damage)
                refused_naming(s.repair(), code, name)
                assert s.head.read_bytes() == old_head, "repair restored a head it could not serve"
            record.write_bytes(clean_record + b" ")
            passed(s.repair(s.pack))
            assert s.head.read_bytes() == new_head
            assert blob.read_bytes() == clean and record.read_bytes() == clean_record
            assert update_result(s.update(), s.schema)["status"] == "updated"

    def test_withdrawal_the_origin_cannot_veto(self):
        with tempfile.TemporaryDirectory() as folder:
            s, packs = fresh(folder, (FIRST, SECOND, THIRD))
            passed(s.publish(FIRST))
            passed(s.publish(SECOND))
            record = s.origin / "commits" / f"{FIRST}.json"
            clean_record = record.read_bytes()
            name = f"{packs[FIRST]['hash']}.tar.gz"
            blob = s.origin / name
            clean = blob.read_bytes()
            record.unlink()
            passed(s.withdraw(FIRST))
            assert record.read_bytes() == clean_record, "the signer's copy restores a deleted record"
            record.write_bytes(clean_record.replace(b"1", b"2", 1))
            passed(s.withdraw(SECOND))
            passed(s.withdraw(FIRST))
            head = json.loads(s.head.read_bytes())
            assert head["sequence"] == 5 and head["record_sha256"] == sha(clean_record)
            assert record.read_bytes() == clean_record, "a changed record is replaced before signing"
            for damage, code in ((None, "toolchain.archive-unavailable"),
                                 (bytes([clean[0] ^ 1]) + clean[1:], "toolchain.hash-mismatch")):
                passed(s.withdraw(SECOND))
                blob.unlink()
                if damage:
                    blob.write_bytes(damage)
                before = s.head.read_bytes(), s.ledger.read_bytes()
                refused_naming(s.withdraw(FIRST), code, name)
                assert before == (s.head.read_bytes(), s.ledger.read_bytes())
                passed(s.publish(FIRST))
                assert blob.read_bytes() == clean, "the pack restores the archive once it matches"
            refused(s.withdraw(THIRD), "toolchain.withdrawal-unauthenticated")

    def test_separation_is_by_identity(self):
        with tempfile.TemporaryDirectory() as folder:
            s, packs = fresh(folder)
            root = s.app.parent

            def publisher(pack=s.pack, qual=s.qual, origin=s.origin, key=s.key):
                for directory in (qual, key.parent):
                    directory.mkdir(parents=True, exist_ok=True)
                if not key.exists():
                    shutil.copy(s.key, key)
                shutil.copy(s.qual / f"{FIRST}.json", qual / f"{FIRST}.json") if qual != s.qual else None
                return command(BINS / "exact-toolchain-publish", pack, qual, origin, FIRST, "absent", key, env=s.env)

            alias = root / "alias"
            alias.symlink_to(s.pack, target_is_directory=True)
            (s.origin / "pack").mkdir()
            for name, layout in (
                ("origin is the pack's commits", dict(origin=s.pack / "commits")),
                ("pack inside the origin", dict(pack=s.origin / "pack")),
                ("qualifications inside the origin", dict(qual=s.origin / "qualified")),
                ("qualifications inside the pack", dict(qual=s.pack / "qualified")),
                ("qualifications are the pack by another name", dict(qual=alias)),
                ("signer inside the origin", dict(key=s.origin / "keys" / "signing.der")),
                ("signer holds every directory", dict(key=root / "signing.der")),
                ("qualifications inside the signer", dict(qual=s.signer / "qualified")),
            ):
                with self.subTest(layout=name):
                    before = snapshot(s.pack / "commits")
                    refused(publisher(**layout), "toolchain.directory-overlap")
                    assert before == snapshot(s.pack / "commits") and not s.head.exists(), name
            shutil.rmtree(s.origin)
            s.origin.mkdir()
            passed(s.publish(FIRST))
            old_head = s.head.read_bytes()
            passed(s.publish(SECOND))
            inner = s.origin / "app"
            inner.mkdir()
            shutil.copy(s.app_file, inner / "app.json")
            first_update = command(*s.updater(inner), cwd=inner, env=s.env)
            if first_update.returncode == 0:
                config = json.loads((inner / "app.json").read_text())
                del config["toolchainRelease"]
                write(inner / "app.json", config)
                s.head.write_bytes(old_head)
                rewound = command(*s.updater(inner), cwd=inner, env=s.env)
                assert not s.updated(rewound), (
                    "an origin writer deleted the receipt and sequence 1 was applied over the accepted sequence 2")
            refused(first_update, "toolchain.directory-overlap")
            refused(command(BINS / "exact-bootstrap", inner, s.origin, s.cache, "--airgapped-origin", "--", "update",
                            env=s.env), "toolchain.directory-overlap")
            launch = command(BINS / "exact-bootstrap", inner, s.origin, s.cache, "--airgapped-origin", "--", "version",
                             env=s.env)
            assert launch.returncode != 0, "the bootstrap launched an app held inside its origin"
            refused(launch, "toolchain.directory-overlap")
            held = root / "held"
            (held / "app").mkdir(parents=True)
            shutil.copy(s.app_file, held / "app" / "app.json")
            for cache in (held / "app", held, s.origin / "cache", root):
                env = dict(s.env, EXACT_TOOLCHAIN_CACHE=str(cache))
                refused(command(*s.updater(held / "app", cache), cwd=held / "app", env=env),
                        "toolchain.directory-overlap")
            env = dict(s.env)
            del env["EXACT_TOOLCHAIN_CACHE"]
            under = command(*s.updater(held / "app", held / "app" / ".exact" / "toolchain"), cwd=held / "app", env=env)
            assert s.updated(under)
            assert (held / "app" / ".exact" / "toolchain" / packs[SECOND]["hash"]).is_dir()

    def test_nothing_unsigned_reaches_a_terminal(self):
        with tempfile.TemporaryDirectory() as folder:
            s, _ = fresh(folder)
            passed(s.publish(FIRST))
            published = s.head.read_bytes()
            forged = {"\x1b[31mforged\x07\r": 1}
            write(s.head, dict(json.loads(published), **forged))
            for result in (s.update("--check", json=False), s.update(json=False), s.update("--check"),
                           s.bootstrap("update", "--check"), s.bootstrap("update")):
                control_free(result, "toolchain.head-invalid")
            refused(s.publish(SECOND), "toolchain.head-ledger-mismatch")
            s.head.write_bytes(published)
            config = json.loads(s.app_file.read_text())
            write(s.app_file, dict(config, toolchainRelease=forged))
            for result in (s.update("--check", json=False), s.bootstrap("update", "--check")):
                control_free(result, "toolchain.receipt-invalid")
            write(s.app_file, config)
            record = s.pack / "commits" / f"{SECOND}.json"
            write(record, dict(json.loads(record.read_text()), archive_bytes=next(iter(forged))))
            s.qualify(SECOND, True)
            control_free(s.publish(SECOND), "toolchain.record-invalid")
            s.ledger.write_text(json.dumps(dict(json.loads(published), **forged)) + "\n")
            control_free(s.publish(FIRST), "toolchain.ledger-invalid")

    def test_signing_time(self):
        with tempfile.TemporaryDirectory() as folder:
            s, _ = fresh(folder)
            backup = Path(s.env["EXACT_TOOLCHAIN_BACKUP_COMMAND"])
            script = backup.read_bytes()
            backup.write_text("#!/bin/sh\nexit 1\n")
            refused(s.publish(FIRST), "toolchain.backup-failed")
            backup.write_bytes(script)
            head, = s.rows()
            now = int(time.time())
            s.sign_head(dict(head, signed_at=now + 10_000))
            ahead = update_result(s.update("--check"), s.schema)
            assert ahead["head_age_seconds"] == 0 and 9_900 < ahead["head_future_seconds"] <= 10_000, ahead
            for text in (passed(s.bootstrap("update", "--check")), passed(s.update("--check", json=False))):
                ahead = re.search(r"The head's signed time is (\d+) s ahead of this clock; check this clock", text)
                assert ahead and 9_900 < int(ahead[1]) <= 10_000 and "s old" not in text, text
            s.ledger.write_bytes(s.head.read_bytes())
            passed(command(BINS / "exact-toolchain-publish", "--backup", s.key, env=s.env))
            # The signer's clock went forward once: it is not locked out, and time never goes back.
            for sequence, attempt, last in ((2, lambda: s.publish(SECOND), now + 10_000),
                                            (4, lambda: s.withdraw(FIRST), now + 20_000)):
                result = attempt()
                assert passed(result) and s.rows()[-1]["sequence"] == sequence
                signed = s.rows()[-1]["signed_at"]
                assert signed == last, f"sequence {sequence} signed {signed}, before its last row's {last}"
                warning, = [line for line in result.stderr.splitlines() if line.startswith("Warning: ")]
                clock, floor = (int(number) for number in re.findall(r"\d{9,}", warning)[:2])
                assert now <= clock <= now + 60 and floor == last, warning
                # A later row than the first: the floor is the last row, not the first.
                s.sign_head(dict(s.rows()[-1], sequence=sequence + 1, signed_at=now + 20_000))
                with s.ledger.open("ab") as ledger:
                    ledger.write(s.head.read_bytes())
                passed(command(BINS / "exact-toolchain-publish", "--backup", s.key, env=s.env))
            s.sign_head(dict(head, signed_at=now + 120))
            write(s.app_file, {"toolchain": s.pin()})
            for text in (passed(s.bootstrap("update", "--check")), passed(s.update("--check", json=False))):
                ahead = re.search(r"The head's signed time is (\d+) s ahead of this clock\.", text)
                assert ahead and 60 < int(ahead[1]) <= 120 and "s old" not in text and "check this clock" not in text, (
                    f"a signed time 120 s ahead of this clock was reported as: {text.strip()}")

    @unittest.skipUnless(COUNTS, "syncs are counted only in development")
    def test_reused_cache_entry_is_synced(self):
        parts = (("javascript", "bin/bun"), ("browser", "session/web/helper.mjs"))
        for files, names in ((1, ()), (8, ()), (1, parts), (8, parts)):
            with self.subTest(files=files, parts=len(names)), tempfile.TemporaryDirectory() as folder:
                s, packs = fresh(folder, names=names, files=files)
                passed(s.publish(FIRST))
                passed(s.publish(SECOND))
                other = s.app.parent / "other"
                other.mkdir()
                write(other / "app.json", {"toolchain": f"sha256:{packs[SECOND]['hash']}"})
                passed(command(BINS / "exact-bootstrap", other, s.origin, s.cache, "--", "version", env=s.env))
                tree = s.cache / packs[SECOND]["hash"]
                retained = {str(tree), str(tree) + ".tar.gz", *(str(path) for path in tree.rglob("*"))}
                applied = s.update()
                assert update_result(applied, s.schema)["status"] == "updated"
                synced = [line.split(" ", 1)[1].rsplit(" ", 1)[0] for line in applied.stderr.splitlines()
                          if line.startswith("toolchain-sync ")]
                counts = {path: synced.count(path) for path in retained}
                assert set(counts.values()) == {1}, (
                    f"a reused entry's files were synced {sorted(set(counts.values()))} times before the pin moved")
                kinds = [path.is_dir() for path in tree.rglob("*")]
                assert len(retained) == (files + 3) + (kinds.count(True) + 1) + 1, retained
                entry = synced.count(str(s.cache.parent))
                assert entry == 1, f"the cache directory's own entry was synced {entry} times before the pin moved"
                repeat = s.update()
                assert update_result(repeat, s.schema)["status"] == "current"
                assert "toolchain-sync " not in repeat.stderr
                made = s.app.parent / "made"
                env = dict(s.env, EXACT_TOOLCHAIN_CACHE=str(made))
                created = command(BINS / "exact", "update", "--json", cwd=other, env=env)
                assert update_result(created, s.schema)["status"] == "updated"
                entry = created.stderr.splitlines().count(f"toolchain-sync {made.parent} 1")
                assert entry == 1, f"a created cache's entry was synced {entry} times before the pin moved"
                print(f"reused core of {files} payload file(s) beside {len(names)} part(s): "
                      f"{len(retained)} syncs, one each; warm repeat 0")

    def test_no_refusal_asks_for_the_receipt(self):
        with tempfile.TemporaryDirectory() as folder:
            s, _ = fresh(folder, (FIRST, SECOND, THIRD))
            passed(s.publish(FIRST))
            first_head = s.head.read_bytes()
            passed(s.publish(SECOND))
            published = s.head.read_bytes()
            assert update_result(s.update(), s.schema)["status"] == "updated"
            config = json.loads(s.app_file.read_text())
            receipt = config["toolchainRelease"]
            earlier = {key: value for key, value in json.loads(published).items() if key != "signed_at"}
            write(s.head, dict(earlier, signature="0" * 128))
            for result in (s.update(), s.update(json=False), s.update("--check"),
                           s.bootstrap("update"), s.bootstrap("update", "--check")):
                text = keeps_the_receipt(result, "toolchain.head-invalid")
                assert "origin" in text and "receipt stays" in text, text
            assert json.loads(s.app_file.read_text()) == config
            s.head.write_bytes(first_head)
            s.client_refuses("toolchain.head-stale")
            for without in ({}, {"signed_at": None}):
                floor = dict(sequence=2, head_sha256=receipt["head_sha256"], **without)
                write(s.app_file, dict(config, toolchainRelease=floor))
                for served in (first_head, published):
                    s.head.write_bytes(served)
                    for result in (s.update(), s.bootstrap("update")):
                        keeps_the_receipt(result, "toolchain.head-stale")
                    assert json.loads(s.app_file.read_text())["toolchainRelease"] == floor
            passed(s.publish(THIRD))
            above = update_result(s.update(), s.schema)
            assert above["status"] == "updated" and above["sequence"] == 3, above
            replaced = json.loads(s.app_file.read_text())["toolchainRelease"]
            assert replaced["sequence"] == 3 and replaced["signed_at"] > 0, replaced

    def test_qualification_names_the_record(self):
        with tempfile.TemporaryDirectory() as folder:
            s, _ = fresh(folder)
            named = sha((s.pack / "commits" / f"{FIRST}.json").read_bytes())
            s.qualify(FIRST, True, record_sha256=named)
            passed(s.publish(FIRST))
            s.qualify(SECOND, True, record_sha256=named)
            before = snapshot(s.origin), snapshot(s.signer)
            result = s.publish(SECOND)
            refused(result, "toolchain.qualification-record")
            assert before == (snapshot(s.origin), snapshot(s.signer))
            if COUNTS:
                work = result.stderr.splitlines()
                verified, staged = work.count("toolchain-verify head 1"), [w for w in work if "toolchain-write " in w]
                assert verified == 2 and not staged, (
                    f"the pack was refused after {verified - 2} head(s) were signed and {len(staged)} stage(s) written")

    def test_rewound_origin_is_not_signed_over(self):
        with tempfile.TemporaryDirectory() as folder:
            s, _ = fresh(folder, (FIRST, SECOND, THIRD))
            passed(s.publish(FIRST))
            old_head = s.head.read_bytes()
            passed(s.publish(SECOND))
            ledger = s.ledger.read_bytes()
            s.head.write_bytes(old_head)
            result = s.publish(THIRD, sha(old_head))
            sequences = [row["sequence"] for row in s.rows()]
            assert sequences == [1, 2], f"a rewound origin made the signer sign sequences {sequences}"
            refused(result, "toolchain.head-ledger-mismatch")
            assert s.ledger.read_bytes() == ledger and s.head.read_bytes() == old_head
    def test_reserved_head_reports_its_age(self):
        with tempfile.TemporaryDirectory() as folder:
            s, _ = fresh(folder)
            passed(s.publish(FIRST))
            head = json.loads(s.head.read_bytes())
            s.sign_head(dict(head, signed_at=1))
            before = snapshot(s.app), snapshot(s.cache)
            for args, status in ((("--check",), "is available"), ((), "Updated toolchain"),
                                 (("--check",), "is current")):
                result = s.update(*args, json=False)
                text = result.stdout + result.stderr
                assert status in text, text
                age = re.search(r"^WARNING: the origin head's signed time is (\d+) s old", text, re.M)
                assert age and int(time.time()) - 30 <= int(age[1]) <= int(time.time()), (
                    f"no old-head warning with its age: {text.strip()}")
                assert result.returncode == int(bool(args)), result
                if status == "is available":
                    check_kept_pin_and_files(before[0], snapshot(s.app))
                    assert before[1] == snapshot(s.cache)
            again = update_result(s.update("--check"), s.schema, old=True)
            assert again["status"] == "current" and again["head_age_warning"], again
            assert again["head_age_seconds"] >= int(time.time()) - 30, again
            old = s.bootstrap("update", "--check")
            assert old.returncode == 1 and "WARNING:" in old.stdout
    def test_enlarged_origin_archive(self):
        with tempfile.TemporaryDirectory() as folder:
            s, packs = fresh(folder)
            passed(s.publish(FIRST))
            passed(s.publish(SECOND))
            name = f"{packs[SECOND]['hash']}.tar.gz"
            with (s.origin / name).open("ab") as blob:
                blob.write(b" ")
            before = snapshot(s.app), snapshot(s.cache)
            for result in (s.update(), s.bootstrap("update")):
                refused(result, "toolchain.archive-size")
                assert name in result.stdout + result.stderr, "the size refusal does not name the archive"
                s.reads(result, {"head": [s.head.stat().st_size],
                                 "record": [(s.origin / "commits" / f"{SECOND}.json").stat().st_size]})
            assert before == (snapshot(s.app), snapshot(s.cache))
    def test_pin_waits_for_the_cache(self):
        with tempfile.TemporaryDirectory() as folder:
            s, packs = fresh(folder)
            passed(s.publish(FIRST))
            passed(s.publish(SECOND))
            assert passed(s.bootstrap("version")) == "pinned fixture ran\n"
            pinned = s.app_file.read_bytes()
            s.cache.chmod(0o555)
            try:
                result = s.update()
                assert s.app_file.read_bytes() == pinned, "the pin moved before its cache entry existed"
                refused(result, "toolchain.io")
            finally:
                s.cache.chmod(0o755)
            for row in packs.values():
                (s.origin / f"{row['hash']}.tar.gz").unlink()
            withheld = s.bootstrap("version")
            assert passed(withheld) == "pinned fixture ran\n" and "using cached pin" in withheld.stderr

    @unittest.skipUnless(sys.platform == "linux" and shutil.which("strace"), "requires Linux strace")
    def test_pin_survives_a_withheld_core(self):
        with tempfile.TemporaryDirectory() as folder:
            s, packs = fresh(folder)
            root = s.app.parent
            passed(s.publish(FIRST))
            passed(s.publish(SECOND))
            original = s.app_file.read_bytes()
            argv = s.updater()
            output, trace = traced(root, argv, s.env, cwd=s.app)
            assert s.updated(output)
            renamed, = [i for i, line in enumerate(trace)
                        if names_rename(line, s.app_file)]
            synced = sum(line.startswith("fsync(") for line in trace[:renamed])
            s.app_file.write_bytes(original)
            shutil.rmtree(s.cache)
            # Stop the update at the first sync after the pin's rename.
            output, _ = traced(root, argv, s.env, cwd=s.app,
                               inject=f"fsync:error=EINTR:signal=SIGKILL:when={synced + 1}")
            assert output.returncode == -signal.SIGKILL, output
            assert s.pin() == f"sha256:{packs[SECOND]['hash']}", "the stop came before the pin moved"
            (s.origin / f"{packs[SECOND]['hash']}.tar.gz").unlink()
            withheld = s.bootstrap("version")
            assert withheld.returncode == 0 and "using cached pin" in withheld.stderr, (
                "the pin names an entry the cache does not hold and the origin withholds: " + withheld.stderr)
    def test_refused_update_leaves_no_cache_entry(self):
        with tempfile.TemporaryDirectory() as folder:
            s, packs = fresh(folder, names=(("javascript", "bin/bun"),))
            passed(s.publish(FIRST))
            passed(s.publish(SECOND))
            (s.cache / packs[SECOND]["parts"]["javascript"]["hash"]).mkdir(parents=True)
            before = snapshot(s.cache), snapshot(s.app)
            for result in (s.update(), s.bootstrap("update")):
                refused(result, "toolchain.incomplete-cache")
                assert before == (snapshot(s.cache), snapshot(s.app)), sorted(snapshot(s.cache))
            assert not list(s.app.parent.glob(".update-*")), "a refused update left its stage"


    @unittest.skipUnless(sys.platform == "linux" and shutil.which("strace"), "requires Linux strace")
    def test_repair_makes_the_ledger_durable_first(self):
        with tempfile.TemporaryDirectory() as folder:
            s, _ = fresh(folder)
            root = s.app.parent
            old_head = stop_after_the_ledger_rename(s, root)
            refused(s.repair(), "toolchain.backup-pending")
            passed(command(BINS / "exact-toolchain-publish", "--backup", s.key, env=s.env))
            output, trace = traced(root, s.repair_argv(), s.env, calls=",openat")
            passed(output)
            exposed = next(i for i, line in enumerate(trace)
                           if line.startswith("openat(") and f"<{s.origin}>" in line and "O_CREAT" in line)
            for path in (s.ledger, s.records, s.signer):
                assert synced_before(trace, exposed, path), (
                    f"repair wrote under the origin before {path.name} was synced")
            assert json.loads(s.head.read_bytes()) == s.rows()[-1] and s.head.read_bytes() != old_head
    def test_stray_head_before_the_first_publication(self):
        for shape in ("link", "special file", "other bytes", "empty directory"):
            with self.subTest(shape=shape), tempfile.TemporaryDirectory() as folder:
                s, _ = fresh(folder)
                s.plant(shape)
                result = s.publish(FIRST, "absent")
                read = shape == "other bytes"
                refused(result, "toolchain.head-ledger-mismatch" if read else "toolchain.io")
                assert ("the file there does not verify under this key" if read else UNREAD) in result.stderr, (
                    f"a stray head got no action: {result.stderr}")
                assert s.ledger.read_bytes() == b"", "a row was signed over a stray head"
                refused(s.repair(), "toolchain.ledger-empty" if read else "toolchain.io")
                shutil.rmtree(s.head) if s.head.is_dir() and not s.head.is_symlink() else s.head.unlink()
                passed(s.publish(FIRST, "absent"))
                assert json.loads(s.head.read_bytes()) == s.rows()[-1] and s.outside.read_bytes() == b"kept"
        with tempfile.TemporaryDirectory() as folder:
            s, _ = fresh(folder)
            passed(s.publish(FIRST))
            head = s.head.read_bytes()
            s.ledger.write_bytes(b"")
            s.ledger.with_suffix(".ledger.backup").unlink()
            lost = s.publish(SECOND)
            assert "contains the origin head's sequence" in lost.stderr, f"a lost ledger was not named: {lost.stderr}"
            refused(lost, "toolchain.ledger-behind")
            s.ledger.unlink()
            result = s.publish(SECOND)
            assert "restore a signer ledger" in result.stderr, f"a lost ledger was not named: {result.stderr}"
            refused(result, "toolchain.ledger-unavailable")
            assert s.head.read_bytes() == head and not s.ledger.exists()
    def test_nothing_at_the_head_wedges_the_signer(self):
        for shape in ("link", "special file", "empty directory", "full directory"):
            with self.subTest(shape=shape), tempfile.TemporaryDirectory() as folder:
                s, _ = fresh(folder, (FIRST, SECOND, THIRD))
                passed(s.publish(FIRST))
                passed(s.publish(SECOND))
                new_head, ledger = s.head.read_bytes(), s.ledger.read_bytes()
                s.plant(shape)
                refused(s.publish(THIRD, sha(new_head)), "toolchain.io")
                assert s.ledger.read_bytes() == ledger
                s.repair_past(shape)
                assert s.head.read_bytes() == new_head and s.ledger.read_bytes() == ledger
                passed(s.publish(THIRD))

    @unittest.skipUnless(sys.platform == "linux" and shutil.which("strace"), "requires Linux strace")
    def test_head_planted_after_the_ledger_append(self):
        for shape in ("link", "empty directory", "full directory"):
            with self.subTest(shape=shape), tempfile.TemporaryDirectory() as folder:
                s, _ = fresh(folder, (FIRST, SECOND, THIRD))
                root = s.app.parent
                output, trace = traced(root, s.publisher(FIRST, "absent"), s.env)
                passed(output)
                renamed, = [i for i, line in enumerate(trace) if line.startswith("rename") and f'"{s.ledger}"' in line]
                syncs = sum(line.startswith("fsync(") for line in trace[:renamed])

                def plant():
                    deadline = time.monotonic() + 5
                    while not (s.ledger.exists() and len(s.rows()) == 2):
                        assert time.monotonic() < deadline, "the ledger append was not reached"
                        time.sleep(0.005)
                    s.plant(shape)

                # Hold the publisher in the signer directory's sync, after the ledger's rename.
                output, trace = traced(root, s.publisher(SECOND, sha(s.head.read_bytes())), s.env,
                                       inject=f"fsync:delay_exit=1500000:when={syncs + 1}", during=plant)
                if shape == "link":
                    told = "Replaced head.json: the origin held something else" in passed(output).splitlines()
                    assert told, f"a link replaced at head.json went untold: {output.stdout}"
                else:
                    s.repair_past(shape, first=output)
                assert json.loads(s.head.read_bytes()) == s.rows()[-1] and len(s.rows()) == 2
                passed(s.publish(THIRD))

    @unittest.skipUnless(COUNTS, "syncs are counted only in development")
    def test_kept_record_is_synced_again(self):
        with tempfile.TemporaryDirectory() as folder:
            s, _ = fresh(folder)
            # What a publisher stopped after the copy's rename leaves: the name, perhaps not durable.
            record = (s.pack / "commits" / f"{FIRST}.json").read_bytes()
            s.records.mkdir()
            copy = s.records / f"{sha(record)}.json"
            copy.write_bytes(record)
            retry = s.publish(FIRST)
            work = passed(retry) and retry.stderr.splitlines()
            append = next(i for i, line in enumerate(work) if line.startswith("toolchain-write ledger "))
            for path in (copy, s.records, s.signer):
                count = work[:append].count(f"toolchain-sync {path} 1")
                assert count == 1, f"{path.name} was synced {count} times before the ledger append of a retry"
            if sys.platform == "linux" and shutil.which("strace"):
                output, trace = traced(s.app.parent, s.publisher(SECOND, sha(s.head.read_bytes())), s.env)
                passed(output)
                renamed, = [i for i, line in enumerate(trace) if line.startswith("rename") and f'"{s.ledger}"' in line]
                kept = s.records / f"{s.rows()[-1]['record_sha256']}.json"
                for path in (kept, s.records, s.signer):
                    assert synced_before(trace, renamed, path), f"{path.name} had no fsync before the ledger rename"

    @unittest.skipUnless(sys.platform == "linux" and shutil.which("strace"), "requires Linux strace")
    def test_retained_entry_is_synced_before_the_pin(self):
        with tempfile.TemporaryDirectory() as folder:
            s, packs = fresh(folder)
            root = s.app.parent
            passed(s.publish(FIRST))
            passed(s.publish(SECOND))
            other = root / "other"
            other.mkdir()
            write(other / "app.json", {"toolchain": f"sha256:{packs[SECOND]['hash']}"})
            passed(command(BINS / "exact-bootstrap", other, s.origin, s.cache, "--airgapped-origin", "--", "version",
                           env=s.env))
            tree = s.cache / packs[SECOND]["hash"]
            output, trace = traced(root, s.updater(), s.env, cwd=s.app)
            assert s.updated(output)
            renamed, = [i for i, line in enumerate(trace) if names_rename(line, s.app_file)]
            for path in (tree, Path(f"{tree}.tar.gz"), *tree.rglob("*"), s.cache, s.cache.parent):
                assert synced_before(trace, renamed, path), (
                    f"the pin was renamed before {path.relative_to(root)} had an fsync")
    def test_replaced_objects_are_named(self):
        with tempfile.TemporaryDirectory() as folder:
            s, packs = fresh(folder)
            assert "Replaced" not in passed(s.publish(FIRST))
            name = f"{packs[FIRST]['hash']}.tar.gz"
            blob, record = s.origin / name, s.origin / "commits" / f"{FIRST}.json"
            clean, clean_record = blob.read_bytes(), record.read_bytes()
            expected = [f"Replaced {object_}: the origin held other bytes"
                        for object_ in (name, f"commits/{FIRST}.json")]
            for again in (lambda: s.repair(s.pack), lambda: s.publish(FIRST)):
                blob.write_bytes(bytes([clean[0] ^ 1]) + clean[1:])
                record.write_bytes(clean_record + b" ")
                told = [line for line in passed(again()).splitlines() if line.startswith("Replaced ")]
                assert told == expected, f"the operator was told {told} of two replaced objects"
                assert blob.read_bytes() == clean and record.read_bytes() == clean_record
            record.write_bytes(clean_record + b" ")
            told = [line for line in passed(s.withdraw(FIRST)).splitlines() if line.startswith("Replaced ")]
            assert told == expected[-1:], told
            blob.unlink()
            assert "Replaced" not in passed(s.repair(s.pack)) and blob.read_bytes() == clean

    def other_pack(self, s, commit, planted=None, size=256):
        """A second, valid pack of the same commit, by default where an origin writer holds it."""
        trusted, planted = s.pack, planted or s.origin / "planted"
        s.pack = planted / "pack"
        (s.pack / "commits").mkdir(parents=True)
        s.build(commit, size, ())
        s.pack = trusted
        return planted
    def test_publisher_uses_the_directories_it_checked(self):
        for change in ("link retargeted", "directory replaced"):
            with self.subTest(change=change), tempfile.TemporaryDirectory() as folder:
                s, _ = fresh(folder)
                root = s.app.parent
                passed(s.publish(FIRST))
                head, ledger = s.head.read_bytes(), s.ledger.read_bytes()
                trusted = (s.pack / "commits" / f"{SECOND}.json").read_bytes()
                planted = self.other_pack(s, SECOND, size=256 if change == "link retargeted" else 128)
                unchecked = sha((planted / "pack" / "commits" / f"{SECOND}.json").read_bytes())
                if change == "link retargeted":
                    hop = root / "hop"
                    hop.symlink_to(root, target_is_directory=True)
                    act = lambda: (hop.unlink(), hop.symlink_to(planted, target_is_directory=True))
                    named = hop / "pack"
                else:
                    (root / "held").mkdir()
                    s.pack.rename(root / "held" / "pack")
                    named = root / "held" / "pack"
                    act = lambda: swap(root / "held", planted)
                result = held(s.publisher(SECOND, sha(head), pack=named), s.signer, s.env, act)
                record = s.origin / "commits" / f"{SECOND}.json"
                signed = len(s.rows()) == 2 and s.rows()[-1]["record_sha256"]
                assert signed != unchecked, (
                    f"the publisher signed a pack from a directory it never checked ({change})")
                if change == "link retargeted":
                    assert result.returncode == 0, (
                        f"the publisher read a pack from a directory it never checked ({change}): {result.stderr}")
                    assert record.read_bytes() == trusted and signed == sha(trusted)
                else:
                    refused(result, "toolchain.directory-changed")
                    assert (s.head.read_bytes(), s.ledger.read_bytes()) == (head, ledger)
    def test_update_uses_the_directories_it_checked(self):
        for change in ("link retargeted", "directory replaced"):
            with self.subTest(change=change), tempfile.TemporaryDirectory() as folder:
                s, _ = fresh(folder)
                root = s.app.parent
                passed(s.publish(FIRST))
                # Another origin directory with an older, validly signed state of the stream.
                (root / "older").mkdir()
                shutil.copytree(s.origin, root / "older" / "origin")
                (root / "held").mkdir()
                s.origin.rename(root / "held" / "origin")
                s.origin = root / "held" / "origin"
                s.head = s.origin / "head.json"
                passed(s.publish(SECOND))
                pinned = s.app_file.read_bytes()
                if change == "link retargeted":
                    hop = root / "hop"
                    hop.symlink_to(root / "held", target_is_directory=True)
                    act = lambda: (hop.unlink(), hop.symlink_to(root / "older", target_is_directory=True))
                    named = hop / "origin"
                else:
                    named = s.origin
                    act = lambda: swap(root / "held", root / "older")
                env = dict(s.env, EXACT_TOOLCHAIN_ORIGIN=str(named))
                argv = [BINS / "exact", "update", "--json"] if COUNTS else [
                    BINS / "exact-bootstrap", s.app, named, s.cache, "--airgapped-origin", "--", "update"]
                result = held(argv, s.app, env, act, cwd=s.app)
                if result.returncode == 0:
                    applied = json.loads(s.app_file.read_bytes())["toolchainRelease"]["sequence"]
                    assert applied == 2, (
                        f"update applied sequence {applied} from a directory it never checked ({change})")
                    assert change == "link retargeted", "the update used a directory it never checked (directory replaced)"
                else:
                    refused(result, "toolchain.directory-changed")
                    assert change == "directory replaced" and s.app_file.read_bytes() == pinned
    def test_signer_copy_is_checked(self):
        with tempfile.TemporaryDirectory() as folder:
            s, packs = fresh(folder)
            passed(s.publish(FIRST))
            passed(s.publish(SECOND))
            passed(s.withdraw(FIRST))
            copy = s.records / f"{s.rows()[-1]['record_sha256']}.json"
            clean = copy.read_bytes()
            before = s.head.read_bytes(), s.ledger.read_bytes(), snapshot(s.origin)
            for damage in (clean + b" ", None):
                copy.unlink()
                if damage:
                    copy.write_bytes(damage)
                for result in (s.repair(), s.withdraw(FIRST)):
                    refused_naming(result, "toolchain.signer-record", copy.name)
                assert before == (s.head.read_bytes(), s.ledger.read_bytes(), snapshot(s.origin))
    def test_first_signed_record_fixes_the_commit(self):
        with tempfile.TemporaryDirectory() as folder:
            s, _ = fresh(folder)
            passed(s.publish(FIRST))
            other = self.other_pack(s, FIRST, s.app.parent / "second") / "pack"
            s.qualify(FIRST, True, record_sha256=sha((other / "commits" / f"{FIRST}.json").read_bytes()))
            before = snapshot(s.origin), snapshot(s.signer)
            refused(s.publish(FIRST, pack=other), "toolchain.immutable-conflict")
            assert before == (snapshot(s.origin), snapshot(s.signer))


class Publication(unittest.TestCase):
    @unittest.skipUnless(COUNTS, "the signer counts work only in development")
    def test_signer_work_at_one_and_eight_entries(self):
        with tempfile.TemporaryDirectory() as folder:
            s = Slice(Path(folder), update_schema())
            s.build(FIRST, 128, ())
            s.qualify(FIRST, True)
            passed(s.publish(FIRST, "absent"))
            ledger = s.ledger
            for retained in range(1, 9):
                start = time.monotonic()
                size = ledger.stat().st_size
                output = s.publish(FIRST, sha(s.head.read_bytes()))
                passed(output)
                elapsed = (time.monotonic() - start) * 1000
                if retained in (1, 8):
                    signatures = output.stderr.splitlines().count("toolchain-verify head 1")
                    assert signatures == retained + 2, output.stderr
                    written = [int(line.split()[-1]) for line in output.stderr.splitlines()
                               if line.startswith("toolchain-write ledger ")]
                    assert written == [size + s.head.stat().st_size + 1]
                    assert output.stderr.splitlines().count("toolchain-read backup-receipt 72") == 1
                    hashes = [line for line in output.stderr.splitlines() if line.startswith("toolchain-hash ")]
                    assert hashes == [f"toolchain-hash backed-ledger {size}",
                                      f"toolchain-hash backup-ledger {written[0]}"], hashes
                    assert output.stderr.splitlines().count("toolchain-backup completed 1") == 1
                    work = output.stderr.splitlines()
                    append = next(i for i, line in enumerate(work) if line.startswith("toolchain-write ledger "))
                    syncs = [sum(line.startswith("toolchain-sync ") for line in lines)
                             for lines in (work[:append], s.repair().stderr.splitlines())]
                    assert syncs == [3, 3], f"publish and repair synced {syncs} signer names at {retained} rows"
                    print(f"signer retained {retained}, verified {signatures}, wrote {written[0]} bytes, "
                          f"synced {syncs[0]} names before the append and {syncs[1]} in repair, {elapsed:.1f} ms")

    def test_qualification_fields(self):
        with tempfile.TemporaryDirectory() as folder:
            s = Slice(Path(folder), update_schema())
            s.build(FIRST, 128, ())
            for key, wrong, code in (
                ("schema", 2, "qualification-schema"),
                ("revision", SECOND, "qualification-revision"),
                ("host_os", "different-host", "qualification-missing-legs"),
                ("host_arch", "different-arch", "qualification-missing-legs"),
            ):
                with self.subTest(field=key):
                    s.qualify(FIRST, True)
                    record = s.qual / f"{FIRST}.json"
                    write(record, dict(json.loads(record.read_bytes()), **{key: wrong}))
                    refused(s.publish(FIRST, "absent"), f"toolchain.{code}")
                    assert snapshot(s.origin) == {}
            s.qualify(FIRST, True)
            wrong_key = Path(folder) / "other" / "other.der"
            wrong_key.parent.mkdir()
            passed(command("bun", "-e", FIXTURE_CRYPTO, "generate", wrong_key))
            argv = s.publisher(FIRST, "absent")
            refused(command(*argv[:-1], wrong_key, env=s.env), "toolchain.key-mismatch")
            assert snapshot(s.origin) == {}

    def test_local_refusals(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            s = Slice(root, update_schema())
            first = s.build(FIRST, 128, ())
            s.qualify(FIRST, True)
            write(s.app_file, {"toolchain": f"sha256:{first['hash']}"})
            nested_pack = s.origin / "pack"
            nested_pack.mkdir()
            refused(command(*s.publisher(FIRST, "absent", pack=nested_pack), env=s.env),
                    "toolchain.directory-overlap")
            refused(s.withdraw(FIRST), "toolchain.withdrawal-unauthenticated")
            (s.origin / "commits").symlink_to(s.pack / "commits", target_is_directory=True)
            refused(s.publish(FIRST, "absent"), "toolchain.origin-invalid")
            (s.origin / "commits").unlink()
            os.mkfifo(s.head)
            if COUNTS:
                # A pipe at the head is a directory origin's: a release CLI reads only HTTPS.
                refused(s.update("--check"), "toolchain.head-invalid")
            refused(s.bootstrap("update", "--check"), "toolchain.head-invalid")
            s.head.unlink()
            passed(s.publish(FIRST, "absent"))
            app_config = s.app_file.read_bytes()
            s.app_file.unlink()
            s.app_file.mkdir()
            refused(s.update("--check"), "toolchain.app-invalid")
            refused(s.bootstrap("update", "--check"), "toolchain.app-invalid")
            s.app_file.rmdir()
            s.app_file.write_bytes(app_config)
            s.sign_head(dict(json.loads(s.head.read_bytes()), signed_at=1))
            for args in (("--check",), ()):
                aged = update_result(s.update(*args), s.schema, old=bool(args))
                assert aged["head_age_warning"] and aged["head_age_seconds"] > 3 * 24 * 3600, aged
            old = s.bootstrap("update", "--check")
            assert old.returncode == 1 and "older than three days" in old.stdout

    def test_distinct_publishers_leave_only_the_winner(self):
        with tempfile.TemporaryDirectory() as folder:
            s = Slice(Path(folder), update_schema())
            packs = {commit: s.build(commit, 128, ()) for commit in (FIRST, SECOND, THIRD)}
            for commit in packs:
                s.qualify(commit, True)
            abort_waiting(s.publisher(FIRST, "absent"), s.key.parent, s.env)
            assert snapshot(s.origin) == {}
            assert s.ledger.read_bytes() == b""
            passed(s.publish(FIRST, "absent"))
            expected = sha(s.head.read_bytes())
            env = dict(s.env)
            env.pop("EXACT_TOOLCHAIN_WORK_COUNTS", None)
            with ThreadPoolExecutor(max_workers=2) as workers:
                results = list(workers.map(
                    lambda commit: command(*s.publisher(commit, expected), env=env), (SECOND, THIRD)
                ))
            loser, = [result for result in results if result.returncode != 0]
            refused(loser, "toolchain.head-conflict")
            winner = json.loads(s.head.read_bytes())["commit"]
            assert winner in (SECOND, THIRD) and winner != loser.args[4]
            assert [row["commit"] for row in s.rows()] == [FIRST, winner]
            assert set(snapshot(s.origin)) == {
                "head.json", "commits", f"commits/{FIRST}.json", f"commits/{winner}.json",
                f"{packs[FIRST]['hash']}.tar.gz", f"{packs[winner]['hash']}.tar.gz",
            }

    @unittest.skipUnless(sys.platform == "linux" and shutil.which("strace"), "requires Linux strace")
    def test_durable_replacements(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder).resolve()
            s = Slice(root, update_schema())
            first = s.build(FIRST, 128, ())
            s.build(SECOND, 128, ())
            s.qualify(FIRST, True)
            s.qualify(SECOND, True)
            write(s.app_file, {"toolchain": f"sha256:{first['hash']}"})
            original = s.app_file.read_bytes()
            output, trace = traced(root, s.publisher(FIRST, "absent"), s.env)
            passed(output)
            ledger = s.ledger
            ledger_crash = durable_rename(trace, ledger, s.signer)
            durable_rename(trace, "head.json", s.origin)
            # An interrupted publication leaves its objects, so the head's rename is counted
            # in a publication that finds them retained.
            output, trace = traced(root, s.publisher(FIRST, sha(s.head.read_bytes())), s.env)
            passed(output)
            head_crash = durable_rename(trace, "head.json", s.origin)
            old_head = s.head.read_bytes()
            old_ledger = ledger.read_bytes()
            publication = s.publisher(SECOND, sha(old_head))
            crash_at(root, publication, s.env, ledger_crash, ledger)
            assert s.head.read_bytes() == old_head and ledger.read_bytes() == old_ledger
            crash_at(root, publication, s.env, head_crash, "head.json")
            assert s.head.read_bytes() == old_head
            assert [row["commit"] for row in s.rows()] == [FIRST, FIRST, SECOND]
            passed(s.repair())

            argv = s.updater()
            output, trace = traced(root, argv, s.env, cwd=s.app)
            assert s.updated(output)
            app_crash = durable_rename(trace, s.app_file, s.app)
            s.app_file.write_bytes(original)
            shutil.rmtree(s.cache)
            call, count = app_crash
            before = snapshot(s.app), snapshot(s.cache)
            output, trace = traced(root, argv, s.env, cwd=s.app, inject=f"{call}:error=EIO:when={count}")
            refused(output, "toolchain.io")
            assert any(names_rename(line, s.app_file) and "(INJECTED)" in line for line in trace), trace
            assert before == (snapshot(s.app), snapshot(s.cache))
            crash_at(root, argv, s.env, app_crash, s.app_file, cwd=s.app)
            assert s.app_file.read_bytes() == original
            assert s.updated(command(*argv, cwd=s.app, env=s.env))

    def test_directory_stream(self):
        from directory_stream_test import slice_check

        schema = update_schema()
        javascript = ("javascript", "bin/bun")
        browser = ("browser", "session/web/helper.mjs")
        runs = [(names, size) for names in ((), (javascript,), (browser,), (javascript, browser))
                for size in (128, 8192)]
        for names, size in runs[-1:] if STREAM else runs:
            with self.subTest(parts=[name for name, _ in names], payload=size):
                with tempfile.TemporaryDirectory() as folder:
                    slice_check(Path(folder), size, names, schema)


def load_tests(loader, tests, _pattern):
    # Keep unfiltered development discovery runnable before a pack exists.
    # An explicit name or a discovery filter can still select Prebuilt or CleanMachine.
    if COUNTS and not PACK and not loader.testNamePatterns:
        return unittest.TestSuite(test for suite in tests for test in suite
                                   if not isinstance(test, (Prebuilt, CleanMachine)))
    return tests


if __name__ == "__main__":
    sys.modules["publish_test"] = sys.modules[__name__]
    from launch_test import Launch
    from recovery_test import Recovery
    from hourly_test import HourlyPublication, HourlyQualification, HourlySigner, fixture_backup, fixture_qualification
    from hardening_test import Hardening, Selection, cache_digest, check_kept_pin_and_files, lock_marker, stream_failures
    from https_test import HttpsOrigin
    from prebuilt_test import PACK, Prebuilt
    from clean_machine_test import CleanMachine
    names = [arg for arg in sys.argv[2:] if arg != "--stream"]
    if not STREAM:
        unittest.main(argv=[sys.argv[0], *names])
    assert not names, "--stream selects its own test; name tests without it"
    stream = unittest.main(argv=[sys.argv[0], "Publication.test_directory_stream"], exit=False).result
    failures = stream_failures(stream, REFUSED) if stream.wasSuccessful() else []
    print("\n".join(failures), file=sys.stderr, end="\n" if failures else "")
    sys.exit(0 if stream.wasSuccessful() and not failures else 1)
