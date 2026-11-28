#!/usr/bin/env python3
"""Measure each hand-written kernel on four release engines with rotated order."""

import csv
import hashlib
import json
import os
from pathlib import Path
from statistics import median
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[3]
SPIKE_ROOT = ROOT / "js/spike"
WORK = Path(sys.argv[1]).resolve()
EXACT = Path(sys.argv[2]).resolve()
SPIKE = Path(sys.argv[3]).resolve()
RESULTS = Path(sys.argv[4]).resolve()
CPU = os.environ.get("BENCH_CPU", "74")
SAMPLES = int(os.environ.get("BENCH_SAMPLES", "11"))
ENGINES = ("spike", "hermes", "first", "exact")
MICRO_N = 1_000_000
COMPOSITE_N = 10_000


def hermesc():
    values = set()
    for path in (ROOT / "target/g1-hermes-bundle/debug/build").glob("hermes-lean-sys-*/output"):
        for line in path.read_text().splitlines():
            prefix = "cargo:rustc-env=HERMES_LEAN_HERMESC_PATH="
            if line.startswith(prefix):
                values.add(Path(line.removeprefix(prefix)))
    if len(values) != 1:
        raise SystemExit(f"expected one Hermes compiler, found {sorted(map(str, values))}")
    return values.pop()


def form(body, suffix):
    if suffix == ".mjs":
        return body + "\nexport { main };\n"
    if suffix == ".first.mjs":
        return body + "\nglobalThis.main=main;\n"
    return '"use strict";\n(function(){\n' + body + "\nglobalThis.main=main;\n})();\n"


def command(engine, kernel, alias):
    if engine == "spike":
        return [SPIKE, kernel, "10", "match", "instruction", "move", "4"]
    if engine == "exact":
        return [EXACT, alias, "10"]
    suffix = ".hbc" if engine == "hermes" else ".first.mjs"
    mode = "bytecode" if engine == "hermes" else "source"
    return [WORK / f"g1-{engine}", alias, "10", mode, suffix]


def install(kernel):
    body = (SPIKE_ROOT / "kernels" / f"{kernel}.js").read_text()
    alias = "j5" if kernel in ("schema", "effect") else "m-loop"
    inputs = WORK / "input"
    for suffix in (".mjs", ".first.mjs", ".hermes.js"):
        (inputs / f"{alias}{suffix}").write_text(form(body, suffix))
    subprocess.run(
        [hermesc(), "-O", "-emit-binary", "-out", inputs / f"{alias}.hbc", inputs / f"{alias}.hermes.js"],
        check=True,
    )
    forms = RESULTS / "forms"
    forms.mkdir(parents=True, exist_ok=True)
    for suffix in (".mjs", ".first.mjs", ".hermes.js", ".hbc"):
        (forms / f"{kernel}{suffix}").write_bytes((inputs / f"{alias}{suffix}").read_bytes())
    return alias, hashlib.sha256(body.encode()).hexdigest()


RESULTS.mkdir(parents=True, exist_ok=True)
failures = []
times = {}
digests = {}
kernels = [path.stem for path in sorted((SPIKE_ROOT / "kernels").glob("*.js"))]
for kernel_index, kernel in enumerate(kernels):
    alias, digests[kernel] = install(kernel)
    samples = {engine: [] for engine in ENGINES}
    for sample in range(SAMPLES):
        for offset in range(len(ENGINES)):
            engine = ENGINES[(kernel_index + sample + offset) % len(ENGINES)]
            run = subprocess.run(
                ["taskset", "-c", CPU, *command(engine, kernel, alias)],
                cwd=WORK,
                text=True,
                capture_output=True,
                timeout=600,
            )
            rows = list(csv.reader(run.stdout.splitlines()))
            if run.returncode or len(rows) != 1 or rows[0][0] != "warm":
                failures.append(
                    f"{kernel} {engine}: status {run.returncode}: {run.stderr.strip()[:300]}"
                )
            else:
                samples[engine].append(float(rows[0][1]))
    for engine in ENGINES:
        if len(samples[engine]) != SAMPLES:
            failures.append(f"{kernel} {engine}: {len(samples[engine])} of {SAMPLES} samples")
        times[kernel, engine] = samples[engine]
    print("timed", kernel, flush=True)

summary = {"cpu": int(CPU), "samples": SAMPLES, "body_sha256": digests, "kernels": {}}
for kernel in kernels:
    n = COMPOSITE_N if kernel in ("schema", "effect") else MICRO_N
    row = {}
    for engine in ENGINES:
        values = times[kernel, engine]
        row[engine] = {
            "median_ms": median(values) if values else None,
            "min_ms": min(values) if values else None,
            "max_ms": max(values) if values else None,
            "ns_per_iteration": median(values) * 1e6 / n if values else None,
        }
    summary["kernels"][kernel] = row
(RESULTS / "reading.json").write_text(json.dumps(summary, indent=2) + "\n")

head = "| Kernel | Spike ns | Hermes ns | First ns | Present VM ns | Spike / Hermes | Spread (spike) |"
lines = [head, "|---|---:|---:|---:|---:|---:|---:|"]
for kernel in kernels:
    row = summary["kernels"][kernel]
    spike = row["spike"]["ns_per_iteration"]
    hermes = row["hermes"]["ns_per_iteration"]
    spread = (row["spike"]["max_ms"] - row["spike"]["min_ms"]) * 1e6 / (
        COMPOSITE_N if kernel in ("schema", "effect") else MICRO_N
    )
    lines.append(
        f"| {kernel} | {spike:.2f} | {hermes:.2f} | {row['first']['ns_per_iteration']:.2f} | "
        f"{row['exact']['ns_per_iteration']:.2f} | {spike / hermes:.2f} | {spread:.2f} |"
    )
(RESULTS / "reading.md").write_text("\n".join(lines) + "\n")
print("\n".join(lines))
for failure in failures:
    print("refused", failure)
sys.exit(1 if failures else 0)
