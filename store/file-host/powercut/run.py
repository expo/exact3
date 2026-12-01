#!/usr/bin/env python3
"""Build, run and collect the Linux power-cut readings from the dedicated Lima guest."""

import argparse
from collections import Counter
import contextlib
import fcntl
import json
import os
from pathlib import Path
import platform
import random
import shlex
import shutil
import signal
import subprocess
import sys
import tarfile
import threading
import time
import unittest

from linux import trace_window

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[2]
VM = "exact3-data-powercut"
TARGET = "aarch64-unknown-linux-musl"
ROOT = "/var/tmp/exact3-data-powercut"
BIN = "exact-file-host-powercut"
FILES = ("guest_run.py", "linux.py", "replay.py")
LEDGER_RECORDS = {"O", "o", "S", "A", "X", "D", "d"}
FINDINGS = {
    "mount", "damage", "reopen", "reader-disagreement", "lost-strict",
    "epoch-regressed", "lost-destroy", "not-a-prefix", "continuation", "host-epoch",
}
UNFLUSHED = {"f2fs"}
STORE_ONLY = {"reader-disagreement", "continuation", "host-epoch"}


def classify(fs, method, counts):
    found = {key: counts[key] for key in sorted(FINDINGS) if counts[key]}
    unflushed = {}
    if method == "A" and fs in UNFLUSHED:
        unflushed = {key: found.pop(key) for key in list(found) if key not in STORE_ONLY}
    return found, unflushed


class Unavailable(Exception):
    pass


class Lima:
    def __init__(self, state, results):
        self.state = state
        self.results = results
        self.pid = None

    def note(self, pid, purpose):
        with (self.results / "mac-pids").open("a", encoding="utf-8") as log:
            log.write(f"{pid} {purpose}\n")

    def popen(self, args, **kwargs):
        child = subprocess.Popen(args, **kwargs)
        self.note(child.pid, Path(args[0]).name)
        return child

    def run(self, args, **kwargs):
        with self.popen(args, stdin=kwargs.pop("stdin", subprocess.DEVNULL), **kwargs) as child:
            out, _ = child.communicate()
            if child.returncode:
                raise subprocess.CalledProcessError(child.returncode, args, output=out)
            return out

    def start(self):
        with (self.results / "boots.log").open("ab") as log:
            self.run(["limactl", "start", "--yes", "--timeout", "2m", VM], stdout=log, stderr=log)
        agent = int((self.state / "ha.pid").read_text())
        driver = int((self.state / "vz.pid").read_text())
        if driver != agent:
            raise RuntimeError("the Lima host agent does not own the VZ process")
        self.pid = agent
        self.note(self.pid, "owned-vz")

    def cut(self):
        if self.pid is None or int((self.state / "ha.pid").read_text()) != self.pid:
            raise RuntimeError("refusing to cut a VZ process other than the one this run started")
        os.kill(self.pid, signal.SIGKILL)
        self.note(self.pid, "SIGKILL")
        for _ in range(200):
            try:
                os.kill(self.pid, 0)
            except ProcessLookupError:
                self.pid = None
                return
            time.sleep(0.025)
        raise RuntimeError("the killed VZ process did not exit")

    def stop(self):
        if self.pid is not None:
            with (self.results / "boots.log").open("ab") as log:
                self.run(["limactl", "stop", VM], stdout=log, stderr=log)
            self.pid = None

    def ssh(self, *args):
        return [
            "ssh", "-T", "-F", self.state / "ssh.config",
            f"lima-{VM}", shlex.join(["sudo", "-n", *map(str, args)]),
        ]

    def guest(self, *args):
        return self.ssh("python3", f"{ROOT}/guest_run.py", *args)

    def build(self, store):
        sysroot = self.run(["rustc", "--print", "sysroot"], stdout=subprocess.PIPE, text=True).strip()
        linker = Path(sysroot) / "lib/rustlib/aarch64-apple-darwin/bin/rust-lld"
        settings = os.environ.copy()
        settings.update(
            CARGO_BUILD_JOBS="4",
            CARGO_INCREMENTAL="0",
            CARGO_TARGET_DIR=str(REPO / "target"),
            CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=str(linker),
            CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_RUSTFLAGS="-C linker-flavor=ld.lld",
        )
        if store == "sqlite":
            # The C build helper's default target spelling is a Rust triple.
            settings.update(
                CC_aarch64_unknown_linux_musl="/opt/homebrew/bin/zig cc -target aarch64-linux-musl",
                AR_aarch64_unknown_linux_musl="/opt/homebrew/bin/zig ar",
                CFLAGS_aarch64_unknown_linux_musl="-O3 -ffunction-sections -fdata-sections -fPIC",
                CRATE_CC_NO_DEFAULTS="1",
            )
        self.run([
            "cargo", "build", "--locked", "--release", "--target", TARGET, "-p",
            "exact-store-file-host", "--features", {
                "file": "powercut", "native": "powercut-native", "sqlite": "powercut-sqlite",
            }[store], "--bin", BIN,
        ], cwd=REPO, env=settings)

    def deploy(self):
        bundle = self.results / "guest.tar"
        with tarfile.open(bundle, "w") as tar:
            for name in FILES:
                tar.add(HERE / name, arcname=name)
            tar.add(REPO / "target" / TARGET / "release" / BIN, arcname=BIN)
        self.run(self.ssh("install", "-d", "-m", "700", ROOT))
        with bundle.open("rb") as data:
            self.run(self.ssh("tar", "-xf", "-", "-C", ROOT), stdin=data)
        self.run(self.guest("provision"))

    def upload(self, source, destination):
        with source.open("rb") as data:
            self.run(self.ssh("tee", f"{ROOT}/{destination}"), stdin=data, stdout=subprocess.DEVNULL)

    def collect(self, remote, local):
        with local.open("wb") as data:
            self.run(self.ssh("tar", "-Scf", "-", "-C", ROOT, remote), stdout=data)

    def request(self, *args):
        return self.run(self.guest(*args), stdout=subprocess.PIPE, text=True).strip()

    def probe(self):
        self.run(self.ssh("sync"))
        with self.popen(self.guest("probe-write"), stdin=subprocess.PIPE,
                        stdout=subprocess.PIPE, text=True) as child:
            line = child.stdout.readline().strip().split()
            if len(line) != 2 or line[0] != "PROBE":
                raise RuntimeError("the unsynced disk probe did not reach its cut")
            offset = int(line[1])
            self.cut()
            child.wait(timeout=20)
        image = self.state.parent / "_disks" / f"{VM}-data" / "datadisk"
        with image.open("rb") as data:
            data.seek(offset)
            host = [data.read(4096) == bytes([byte]) * 4096 for byte in b"ABc"]
        self.start()
        guest = json.loads(self.request("probe-read"))
        if guest != host or not guest[0]:
            raise RuntimeError(f"probe lost the synced control or disagreed with the image: {host}, {guest}")
        print(f"VZ PROBE host_image={host} reboot={guest} order=flushed,guest-buffered,direct-unsynced",
              flush=True)
        return guest

    def record(self, mode, fs, name, seed, count, log, cut=None, skip_sync=None):
        timer = None
        problems = []
        killed = threading.Event()
        def kill():
            try:
                self.cut()
            except Exception as error:
                problems.append(error)
            finally:
                killed.set()

        extra = [] if skip_sync is None else [str(skip_sync)]
        with log.open("x", buffering=1) as recording, log.with_suffix(".stderr").open("w") as stderr:
            os.fsync(recording.fileno())
            directory = os.open(log.parent, os.O_RDONLY)
            try:
                os.fsync(directory)
            finally:
                os.close(directory)
            with self.popen(
                self.guest(mode, fs, name, seed, count, *extra),
                stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=stderr, text=True,
            ) as child:
                for line in child.stdout:
                    if not line.endswith("\n") and timer is not None:
                        break
                    fields = line.split()
                    if not fields or fields[0] not in LEDGER_RECORDS or not line.endswith("\n"):
                        child.stdin.close()
                        raise RuntimeError(f"invalid writer record: {line!r}")
                    recording.write(line)
                    os.fsync(recording.fileno())
                    try:
                        if not child.stdin.closed:
                            child.stdin.write("ok\n")
                            child.stdin.flush()
                    except BrokenPipeError:
                        if timer is None:
                            raise
                        # Records already sent before the stop are kept; the dead
                        # writer gets no further answer.
                        with contextlib.suppress(BrokenPipeError):
                            child.stdin.close()
                    if cut and timer is None and fields[:len(cut[0])] == cut[0]:
                        timer = threading.Timer(cut[1], kill)
                        timer.start()
                result = child.wait(timeout=60)
        if cut:
            if timer is None:
                raise RuntimeError("writer exited before its random cut point")
            timer.join()
            if problems:
                raise problems[0]
            if not result or not killed.is_set():
                raise RuntimeError("writer completed before VZ was cut")
        elif result:
            raise RuntimeError(f"writer did not finish; see {log.with_suffix('.stderr')}")
        return log


def a(lima, fs, name, seed, commits, skip_sync=None, file_seeds=False, store="file",
      relaxed_control=False):
    mode = "record-a-relaxed" if relaxed_control else "record-a"
    ledger = lima.record(mode, fs, name, seed, commits, lima.results / f"{name}.ledger",
                         skip_sync=skip_sync)
    lima.upload(ledger, f"{name}/ledger")
    counts = json.loads(lima.request("read-a", fs, name, seed ^ 0xA572C0, skip_sync or 0, store))
    seeds = json.loads(lima.request("seed-files", fs, name, seed ^ 0xA572C0)) if file_seeds else None
    lima.collect(name, lima.results / f"{name}.tar")
    lima.run(lima.ssh("rm", "-r", f"{ROOT}/{name}"))
    return Counter(counts), seeds


def seeds(lima, run, seed, commits):
    settings = os.environ.copy()
    settings.update(CARGO_BUILD_JOBS="4", CARGO_INCREMENTAL="0")
    local = [
        "cargo", "test", "--locked", "-p", "exact-store-file-host", "--features",
        "powercut", "--bin", BIN, "ledger::tests::seeded_checker_accepts_half", "--",
        "--ignored", "--exact",
    ]
    with lima.popen(local, cwd=REPO, env=settings, stdout=subprocess.PIPE,
                    stderr=subprocess.STDOUT, text=True) as child:
        result, _ = child.communicate()
        (lima.results / "seed-checker.log").write_text(result)
        if child.returncode != 101 or "half-batch seed escaped the prefix checker" not in result:
            raise RuntimeError("the half-batch checker seed failed to reach its assertion")
    print("SEED half-batch: half-batch seed escaped the prefix checker", flush=True)
    control, details = a(lima, "ext4", f"{run}-seed-control", seed, commits, file_seeds=True)
    if FINDINGS.intersection(control):
        raise RuntimeError(f"unmodified seed control failed: {dict(control)}")
    for variant in ("directory", "retired"):
        print(f"SEED {variant}: {details[variant]}", flush=True)
    skipped, _ = a(lima, "ext4", f"{run}-seed-sync", seed, commits, details["strict_sync"])
    if skipped["lost-strict"] < 1:
        raise RuntimeError(f"the first strict sync seed escaped: {dict(skipped)}")
    print(f"SEED strict-sync: {skipped['lost-strict']} lost-strict findings", flush=True)


def b(lima, fs, name, seed, commits, cuts):
    totals = Counter()
    smallest = {}
    rng = random.Random(seed ^ 0xB572C0)
    for trial in range(1, cuts + 1):
        case_seed = rng.randrange(1, 2**64)
        schedule_points = [["S", str(n)] for n in range(1, commits - 1)]
        schedule_points.extend([["O", "1"], ["O", "2"], ["D"], ["O", "3"]])
        point = rng.choice(schedule_points)
        delay = rng.randrange(6_000) / 1_000_000
        case = f"{name}-{trial:03d}"
        ledger = lima.record("record-b", fs, case, case_seed, commits,
                             lima.results / f"{case}.ledger", (point, delay))
        lima.start()
        lima.run(lima.ssh("mkdir", "-p", f"{ROOT}/{case}/mount"))
        lima.upload(ledger, f"{case}/ledger")
        result = lima.request("read-b", fs, case)
        totals["cuts"] += 1
        totals["advanced"] += ("ADVANCED" in result.splitlines())
        metadata = json.dumps({
            "trial": trial, "seed": case_seed, "point": point, "delay": delay, "fs": fs,
            "result": result.splitlines(),
        }) + "\n"
        with (lima.results / f"{name}.jsonl").open("a", encoding="utf-8") as summary:
            summary.write(metadata)
        found = [line.split()[1] for line in result.splitlines() if line.startswith("FINDING ")]
        totals.update(found)
        records = len(ledger.read_text().splitlines())
        if any(records < smallest.get(kind, float("inf")) for kind in found):
            raw_trace = ledger.with_suffix(".stderr")
            trace = ledger.with_suffix(".trace")
            raw = raw_trace.read_text().splitlines()
            trace.write_text("\n".join(line for line in raw if line[:1].isdigit()) + "\n")
            trace.with_suffix(".marks").write_text(
                "\n".join(line.removeprefix("MARK ") for line in raw if line.startswith("MARK ")) + "\n"
            )
            operations = ledger.with_suffix(".operations")
            operations.write_text(trace_window(trace, records, records + 1))
            lima.upload(operations, f"{case}/operations")
            details = ledger.with_suffix(".json")
            details.write_text(metadata)
            lima.upload(details, f"{case}/case.json")
            archive = lima.results / f"{case}.tar"
            lima.collect(case, archive)
            for kind in found:
                if records < smallest.get(kind, float("inf")):
                    smallest[kind] = records
                    linked = lima.results / f"{name}-finding-{kind}.tar"
                    linked.unlink(missing_ok=True)
                    os.link(archive, linked)
            archive.unlink()
        lima.run(lima.ssh("rm", "-r", f"{ROOT}/{case}"))
        # The next cut would discard an unsynced removal from the guest disk.
        lima.run(lima.ssh("sync"))
        if trial == cuts or trial % 10 == 0:
            print(f"{fs} B {trial}/{cuts} {dict(totals)}", flush=True)
    return totals


@contextlib.contextmanager
def exclusive(state, daily):
    with (state / "exact-powercut.lock").open("a+") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError as error:
            raise Unavailable("the dedicated power-cut VM is already reserved") from error
        when = state / "exact-powercut-last-daily"
        if daily:
            now = time.time()
            if when.exists() and now - when.stat().st_mtime < 86400:
                raise Unavailable("the daily power-cut check already ran in the last 24 hours")
            when.touch()
        yield


def main():
    tests = unittest.defaultTestLoader.loadTestsFromName("test_replay")
    if not unittest.TextTestRunner(stream=sys.stderr, verbosity=0).run(tests).wasSuccessful():
        raise RuntimeError("the rig's own replay and classification tests failed")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--commits", type=int, default=40)
    parser.add_argument("--cuts", type=int, default=3, help="VM cuts per file system")
    parser.add_argument("--seed", type=int, default=1172026004)
    parser.add_argument("--method", choices=("both", "a", "b", "probe", "seeds"), default="both")
    parser.add_argument("--fs", choices=("both", "ext4", "f2fs", "f2fs-barrier"), default="both")
    stores = parser.add_mutually_exclusive_group()
    stores.add_argument("--store", choices=("file", "native", "sqlite"), default="file")
    stores.add_argument("--native", dest="store", action="store_const", const="native",
                        help="exercise the format 2 partition host")
    parser.add_argument("--daily", action="store_true")
    parser.add_argument("--seed-sync", type=int, help="skip the specified writer fsync with strace")
    parser.add_argument("--relaxed-control", action="store_true",
                        help="write every batch relaxed and judge its receipt as strict")
    args = parser.parse_args()
    if args.commits < 6 or args.cuts < 1 or not 0 < args.seed < 2**64:
        parser.error("use at least six commits, one cut, and a nonzero unsigned 64-bit seed")
    if args.store != "file" and (args.seed_sync or args.method == "seeds"):
            parser.error("the injected syscall and file-loss controls require the numbered format 1 host")
    if args.seed_sync and (args.method != "a" or args.fs == "both"):
        parser.error("select method A and one filesystem for the sync seed")
    if args.relaxed_control and (args.store, args.method, args.fs) != ("sqlite", "a", "ext4"):
        parser.error("select --store sqlite --method a --fs ext4 for the relaxed control")
    state = Path(os.environ.get("LIMA_HOME", Path.home() / ".lima")) / VM
    if platform.system() != "Darwin" or platform.machine() != "arm64" or not shutil.which("limactl"):
        raise Unavailable("the power-cut rig requires Lima VZ on Apple Silicon")
    if not (state / "lima.yaml").is_file():
        raise Unavailable(f"the dedicated Lima VM {VM} has not been created")
    with exclusive(state, args.daily):
        run = f"run-{time.time_ns()}"
        results = REPO / "target/powercut" / run
        results.mkdir(parents=True)
        lima = Lima(state, results)
        status = lima.run(
            ["limactl", "list", "-q", "--filter", '.status == "Stopped"', VM],
            stdout=subprocess.PIPE, text=True,
        )
        if status.strip() != VM:
            raise Unavailable("the dedicated VM must be stopped before the rig starts it")
        start = time.monotonic()
        print(f"Recordings: {results.relative_to(REPO)}", flush=True)
        table = []
        try:
            lima.build(args.store)
            lima.start()
            lima.deploy()
            if args.method in ("both", "b", "probe"):
                lima.probe()
            if args.method == "seeds":
                seeds(lima, run, args.seed, args.commits)
            selections = ("ext4", "f2fs") if args.fs == "both" else (args.fs,)
            for fs in selections:
                if args.method in ("both", "a"):
                    counts, _ = a(lima, fs, f"{run}-{fs}-a", args.seed, args.commits, args.seed_sync,
                                  store=args.store, relaxed_control=args.relaxed_control)
                    table.append((fs, "A", counts))
                    print(f"{fs} A {dict(counts)}", flush=True)
                if args.method in ("both", "b"):
                    table.append((fs, "B", b(lima, fs, f"{run}-{fs}-b", args.seed,
                                            args.commits, args.cuts)))
        finally:
            lima.stop()
        print("| FS | Method | Cuts | Flush/FUA | Recovery cuts | Advanced | Raw flags | Findings | Unflushed |")
        print("|---|---|---:|---:|---:|---:|---|---|---|")
        findings = 0
        for fs, method, counts in table:
            found, unflushed = classify(fs, method, counts)
            raw = dict(sorted((found | unflushed).items()))
            findings += sum(found.values())
            print(f"| {fs} | {method} | {counts['cuts']} | {counts['boundary']} | "
                  f"{counts['recovery_cuts']} | {counts['advanced']} | {raw} | {found} | {unflushed} |")
        reading = {"store": args.store, "seed": args.seed, "commits": args.commits,
                   "wall_seconds": round(time.monotonic() - start, 2), "table": table}
        if args.relaxed_control:
            reading["relaxed_control"] = True
        (results / "reading.json").write_text(json.dumps(reading, indent=2) + "\n")
        size = lima.run(["du", "-sk", results], stdout=subprocess.PIPE, text=True).split()[0]
        print(f"Wall {reading['wall_seconds']} s, recordings {size} KiB")
        return bool(findings)


if __name__ == "__main__":
    try:
        sys.exit(main())
    except Unavailable as error:
        print(f"SKIP {error}", file=sys.stderr)
        sys.exit(77)
