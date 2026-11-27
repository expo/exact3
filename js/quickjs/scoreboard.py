#!/usr/bin/env python3
"""Run each realm and workload in its own pinned Linux process."""
import json
import os
from pathlib import Path
import platform
import subprocess
import tempfile
import sys

ROOT = Path(__file__).resolve().parents[2]
os.chdir(ROOT)
CPU = min(os.sched_getaffinity(0))
JOBS = ["empty", "cases", "sdk", "limits", "corpus", "J1-1", "J1-2", "J1-4", "J2-512", "J2-4096", "J3", "J4", "J5", "J6", "J7", "J8", "J8-snapshot"]


def cargo(*args):
    proc = subprocess.run(["cargo", "build", "--offline", "--release", "--message-format=json-render-diagnostics", *args],
                          check=True, stdout=subprocess.PIPE, text=True)
    rows = (json.loads(line) for line in proc.stdout.splitlines())
    return {r["target"]["name"]: Path(r["executable"]) for r in rows
            if r["reason"] == "compiler-artifact" and r.get("executable")}


def pinned(binary, *args):
    proc = subprocess.run(["taskset", "-c", str(CPU), binary, *args], stdout=subprocess.PIPE, text=True)
    return proc.returncode, proc.stdout.splitlines()



def main():
    for directory in (ROOT, ROOT / "js/conformance"):
        subprocess.run(["bun", "install", "--offline", "--frozen-lockfile", "--ignore-scripts"],
                       cwd=directory, stdout=subprocess.DEVNULL, check=True)
    bins = cargo("-p", "exact-js-quickjs", "--features", "scoreboard", "--examples")
    bins.update(cargo("-p", "exact-js-bench", "--bin", "core_only"))
    print(f"{platform.machine()} {platform.system()}, CPU {CPU}, median of five, RSS in KiB")
    for name in ["minimal_baseline", "core_only", "quick_minimal", "quick_compiler", "quick_source"]:
        rc, lines = pinned(bins[name])
        if rc or lines != ["42"]:
            raise ValueError(f"{name} did not answer 42")
        print(f"SIZE {name} {bins[name].stat().st_size} bytes")
    failed = []
    with tempfile.TemporaryDirectory() as d:
        subprocess.run(["bun", "js/quickjs/examples/score/bundle.mjs", d], check=True)
        print("engine workload load1 baseline_KiB peak_KiB result")
        for engine in ["rust", "quick"]:
            for job in JOBS:
                load = os.getloadavg()[0]
                rc, lines = pinned(bins["score"], engine, job, d)
                memory = [s[4:] for s in lines if s.startswith("MEM ")]
                for line in lines:
                    if not line.startswith("MEM "):
                        print(f"{engine} {job} {load:.2f} {memory[0] if memory else '? ?'} {line}", flush=True)
                if rc or len(memory) != 1:
                    expected = {
                        ("rust", "J4"): "REFUSED s2.unsupported Cannot lower expression",
                        ("rust", "J5"): "REFUSED s2.unsupported Cannot lower spread argument",
                        ("rust", "J6"): "REFUSED s2.unsupported Cannot lower object spread",
                        ("quick", "J8-snapshot"): "REFUSED SnapshotUnavailable",
                    }.get((engine, job))
                    known = expected and any(line.startswith(expected) for line in lines)
                    if (engine, job) == ("rust", "corpus"):
                        known = ("APP letters pass" in lines and all(any(line.startswith(f"APP {app} s2.unsupported")
                                 for line in lines) for app in ("bell", "tide")))
                    if not (rc == 2 and len(memory) == 1 and known):
                        failed.append((engine, job))
    if failed:
        sys.exit(f"unexpected failures: {failed}")


if __name__ == "__main__":
    main()
