#!/usr/bin/env python3
"""Read the retained dispatch, fuel, cache, and generator alternatives."""

import csv
import json
import os
from pathlib import Path
from statistics import median
import subprocess
import sys

SPIKE = Path(sys.argv[1]).resolve()
OUT = Path(sys.argv[2]).resolve()
TWO_WORD = Path(sys.argv[3]).resolve() if len(sys.argv) > 3 else None
CPU = os.environ.get("BENCH_CPU", "74")
SAMPLES = int(os.environ.get("BENCH_SAMPLES", "11"))
CASES = {
    "dispatch": [("loop", d, "instruction", "move", "4") for d in ("match", "threaded", "super")],
    "fuel": [("loop", "match", f, "move", "4") for f in ("instruction", "block", "edge")],
    "calls-dispatch": [("call3", d, "instruction", "move", "4") for d in ("match", "threaded", "super")],
    "calls-fuel": [("call3", "match", f, "move", "4") for f in ("instruction", "block", "edge")],
    "generator-fuel": [("generator-next", "match", f, "move", "4") for f in ("instruction", "block", "edge")],
    "generator-layout": [("generator-next", "match", "instruction", g, "4") for g in ("move", "heap")],
    "cache": [("read-poly", "match", "instruction", "move", width) for width in ("1", "4")],
}

results = {}
failures = []
for axis, cases in CASES.items():
    results[axis] = {}
    for case in cases:
        kernel, dispatch, fuel, generator, cache = case
        label = "/".join(case[1:])
        samples = []
        for _ in range(SAMPLES):
            run = subprocess.run(
                ["taskset", "-c", CPU, SPIKE, kernel, "10", dispatch, fuel, generator, cache],
                text=True,
                capture_output=True,
                timeout=600,
            )
            rows = list(csv.reader(run.stdout.splitlines()))
            if run.returncode or len(rows) != 1 or rows[0][0] != "warm":
                failures.append(f"{axis} {label}: status {run.returncode}: {run.stderr[:200]}")
            else:
                samples.append(float(rows[0][1]))
        if len(samples) != SAMPLES:
            failures.append(f"{axis} {label}: {len(samples)} of {SAMPLES} samples")
        n = 1_000_000
        results[axis][label] = {
            "ns_per_iteration": median(samples) * 1e6 / n if samples else None,
            "spread_ns": (max(samples) - min(samples)) * 1e6 / n if samples else None,
        }
        print("timed", axis, label, flush=True)
if TWO_WORD:
    results["values"] = {}
    for label, binary in (("boxed", SPIKE), ("two-word", TWO_WORD)):
        results["values"][label] = {}
        for kernel in ("loop", "object4", "read-poly", "generator-next", "schema", "effect"):
            samples = []
            for _ in range(SAMPLES):
                run = subprocess.run(
                    ["taskset", "-c", CPU, binary, kernel, "10", "match", "instruction", "move", "4"],
                    text=True, capture_output=True, timeout=600,
                )
                rows = list(csv.reader(run.stdout.splitlines()))
                if run.returncode or len(rows) != 1 or rows[0][0] != "warm":
                    failures.append(f"values {label} {kernel}: status {run.returncode}: {run.stderr[:200]}")
                else:
                    samples.append(float(rows[0][1]))
            n = 10_000 if kernel in ("schema", "effect") else 1_000_000
            results["values"][label][kernel] = {
                "ns_per_iteration": median(samples) * 1e6 / n if samples else None,
                "spread_ns": (max(samples) - min(samples)) * 1e6 / n if samples else None,
            }
            print("timed values", label, kernel, flush=True)
OUT.mkdir(parents=True, exist_ok=True)
(OUT / "axes.json").write_text(json.dumps({"cpu": int(CPU), "samples": SAMPLES, **results}, indent=2) + "\n")
for failure in failures:
    print("refused", failure)
sys.exit(1 if failures else 0)
