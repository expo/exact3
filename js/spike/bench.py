"""Time every spike kernel on the spike, Hermes, the first baseline and the present VM.

Usage: bench.py <reading dir> <spike binary> [kernels...]

The reading dir is the one `js/bench/reading/prepare.py` filled (its `g1-first` and
`g1-hermes` adapters). Each kernel's body (`spike js`) is wrapped as prepare.py wraps a
workload, and runs as job `j1-<id>`, whose checked answer every runner already knows. A
sample is the eleventh warm call in a fresh process pinned to one CPU (`BENCH_CPU`), with
the engines' order rotated; a cell is the median of `BENCH_SAMPLES` (11) samples, given as
nanoseconds an iteration with the minimum and maximum.
"""
import json
import os
from pathlib import Path
from statistics import median
import subprocess
import sys

WORK, SPIKE = Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve()
ROOT = Path(__file__).resolve().parents[2]
CPU = os.environ.get("BENCH_CPU", "89")
SAMPLES = int(os.environ.get("BENCH_SAMPLES", "11"))
ENGINES = os.environ.get("BENCH_ENGINES", "spike,hermes,first,exact").split(",")
EXACT = ROOT / "target/release/exact-js-bench"
SCRIPT_PREFIX = '"use strict";\n(function () {\n'
SCRIPT_SUFFIX = "})();\n"
HERMESC = os.environ["HERMESC"]
ENV = os.environ | {"EXACT_JS_HEAP_MIB": "64"}

listing = subprocess.run([SPIKE], capture_output=True, text=True, check=True).stdout.split()
kernels = dict(zip(listing[0::2], listing[1::2]))
names = sys.argv[3:] or list(kernels)
bodies = WORK / "spike-js"
bodies.mkdir(exist_ok=True)
subprocess.run([SPIKE, "js", bodies], check=True)
inputs = WORK / "input"
iters = {}
for name in names:
    job = kernels[name]
    body = (bodies / f"{name}.js").read_text()
    iters[name] = 10_000 if name.startswith("k-") else 1_000_000
    bind = "\nglobalThis.main = main;\n"
    (inputs / f"{job}.mjs").write_text(body + "\nexport { main };\n")
    (inputs / f"{job}.first.mjs").write_text(body + bind)
    (inputs / f"{job}.hermes.js").write_text(SCRIPT_PREFIX + body + bind + SCRIPT_SUFFIX)
    subprocess.run([HERMESC, "-O", "-emit-binary", "-out", inputs / f"{job}.hbc", inputs / f"{job}.hermes.js"], check=True)


def command(engine, name):
    job = kernels[name]
    return {
        "spike": [SPIKE, name, "10"],
        # The unsafe branch's build, and the spike with K-schema inlined.
        "spike-unsafe": [os.environ.get("SPIKE_UNSAFE", SPIKE), name, "10"],
        "spike-inline": [SPIKE, name, "10"],
        "exact": [EXACT, job, "10"],
        "first": [WORK / "g1-first", job, "10", "source", ".first.mjs"],
        "hermes": [WORK / "g1-hermes", job, "10", "bytecode", ".hbc"],
    }[engine]


failures, cells = [], {}
for name in names:
    samples = {e: [] for e in ENGINES}
    for i in range(SAMPLES):
        for off in range(len(ENGINES)):
            e = ENGINES[(i + off) % len(ENGINES)]
            env = ENV | ({"SPIKE_INLINE": "1"} if e == "spike-inline" else {})
            run = subprocess.run(["taskset", "-c", CPU, *command(e, name)], cwd=WORK, env=env,
                                 capture_output=True, text=True, timeout=900)
            rows = [r.split(",") for r in run.stdout.splitlines()]
            if run.returncode or [r[0] for r in rows] != ["warm"]:
                failures.append(f"{e} {name}: status {run.returncode} {run.stderr.strip()[:300]}")
                continue
            samples[e].append(float(rows[0][1]) * 1e6 / iters[name])
    cells[name] = {e: {"median": median(s), "min": min(s), "max": max(s), "n": len(s)}
                   for e, s in samples.items() if s}
    line = " ".join(f"{e}={cells[name][e]['median']:.2f}" for e in cells[name])
    print(name, line, flush=True)

out = Path(os.environ.get("BENCH_OUT", WORK / "spike-results.json"))
out.write_text(json.dumps({"cpu": CPU, "samples": SAMPLES, "cells": cells, "failures": failures}, indent=1))
print("| Kernel | " + " | ".join(f"{e} ns [min–max]" for e in ENGINES) + " | spike / Hermes |")
print("|---" * (len(ENGINES) + 2) + "|")
for name, c in cells.items():
    cols = [f"{c[e]['median']:.2f} [{c[e]['min']:.2f}–{c[e]['max']:.2f}]" if e in c else "—" for e in ENGINES]
    ratio = c["spike"]["median"] / c["hermes"]["median"] if "spike" in c and "hermes" in c else float("nan")
    print(f"| {name} | " + " | ".join(cols) + f" | {ratio:.2f} |")
for f in failures:
    print("refused", f)
sys.exit(1 if failures else 0)
