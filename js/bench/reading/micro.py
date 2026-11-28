"""Time one call and one allocation of each kind on every engine, and write out the VM's path for each.

Usage: micro.py <work> <release exact-js-bench> <counting exact-js-bench> <results> [names...]

Each microbenchmark is a million of one operation in a loop (`js/bench/src/micro.rs`). A
sample is the eleventh warm call in a fresh process, pinned to one CPU, with the engines'
order rotated; the time of one operation is the median minus the `loop` job's median, over
a million. The VM's path is one warm call's development counts, over a million, minus the
loop's. A cell missing any sample, or a refused leg, fails the run.
"""
import csv
import json
import os
from pathlib import Path
from statistics import median
import subprocess
import sys

WORK, EXACT, COUNTED, RESULTS = (Path(a).resolve() for a in sys.argv[1:5])
RESULTS.mkdir(parents=True, exist_ok=True)
CPU = os.environ.get("BENCH_CPU", str(max(os.sched_getaffinity(0))))
SAMPLES = int(os.environ.get("BENCH_SAMPLES", "5"))
ENV = os.environ | {"EXACT_JS_HEAP_MIB": os.environ.get("EXACT_JS_HEAP_MIB", "64")}
NAMES = sys.argv[5:] or sorted(p.stem[2:] for p in (WORK / "input").glob("m-*.answer"))
if "loop" not in NAMES:
    NAMES = ["loop", *NAMES]
ENGINES = ("exact", "first", "hermes")
N = 1_000_000
PATH = ("instructions", "calls", "frames", "allocations", "allocated bytes", "handle lookups",
        "page lookups", "shape walks", "dictionary scans", "attribute probes", "feedback probes",
        "prototype steps", "fuel checks", "suspended words out")


def command(engine, job):
    if engine == "exact":
        return [EXACT, job, "10"]
    if engine == "first":
        return [WORK / "g1-first", job, "10", "source", ".first.mjs"]
    return [WORK / "g1-hermes", job, "10", "bytecode", ".hbc"]


failures = []
times = {}
for name in NAMES:
    job = f"m-{name}"
    samples = {e: [] for e in ENGINES}
    for i in range(SAMPLES):
        for offset in range(len(ENGINES)):
            engine = ENGINES[(i + offset) % len(ENGINES)]
            run = subprocess.run(["taskset", "-c", CPU, *command(engine, job)], cwd=WORK, env=ENV,
                                 text=True, capture_output=True, timeout=600)
            rows = list(csv.reader(run.stdout.splitlines()))
            if run.returncode or [r[0] for r in rows] != ["warm"]:
                failures.append(f"{engine} {job}: status {run.returncode} {run.stderr.strip()[:400]}")
                continue
            samples[engine].append(float(rows[0][1]))
    for engine in ENGINES:
        if len(samples[engine]) != SAMPLES:
            failures.append(f"{engine} {job}: {len(samples[engine])} of {SAMPLES} samples")
        times[engine, name] = samples[engine]
    print("timed", job, flush=True)


def path(name):
    out = subprocess.run([COUNTED, "counts", f"m-{name}"], cwd=WORK, env=ENV, text=True,
                         capture_output=True, check=True).stdout
    (RESULTS / f"micro-counts-{name}.csv").write_text(out)
    table = {}
    for row in csv.reader(out.splitlines()):
        if row[0] == "count":
            table[row[1]] = int(row[2])
        elif row[0] == "call" and row[1] not in ("through a getter", "from native code"):
            table["calls"] = table.get("calls", 0) + int(row[2])
        elif row[0] == "allocation":
            table["allocations"] = table.get("allocations", 0) + int(row[2])
            table["allocated bytes"] = table.get("allocated bytes", 0) + int(row[3])
    table["instructions"] += table.get("reductions", 0)
    return table


paths = {name: path(name) for name in NAMES}
loop = {e: median(times[e, "loop"]) for e in ENGINES if times[e, "loop"]}
summary = {"samples": SAMPLES, "ns": {}, "path": {}}
head = "| Kind | Exact ns | First ns | Hermes ns | Exact / first | " + " | ".join(PATH) + " |"
print("\n" + head)
print("|" + "---|" * (head.count("|") - 1))
for name in NAMES:
    ns = {}
    for e in ENGINES:
        if times[e, name] and e in loop:
            ms = median(times[e, name]) - (0 if name == "loop" else loop[e])
            ns[e] = ms * 1e6 / N
    base = paths["loop"]
    per = {k: (paths[name].get(k, 0) - (0 if name == "loop" else base.get(k, 0))) / N for k in PATH}
    summary["ns"][name] = ns
    summary["path"][name] = per
    ratio = ns["exact"] / ns["first"] if ns.get("first", 0) > 0 and "exact" in ns else float("nan")
    print(f"| {name} | " + " | ".join(f"{ns.get(e, float('nan')):.1f}" for e in ENGINES)
          + f" | {ratio:.1f} | " + " | ".join(f"{per[k]:.2f}" for k in PATH) + " |")
(RESULTS / "micro.json").write_text(json.dumps(summary, indent=1) + "\n")
for failure in failures:
    print("refused", failure)
sys.exit(1 if failures else 0)
