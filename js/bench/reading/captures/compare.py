"""Eleven fresh processes per cell, ten full warm-ups, rotating engine and workload order."""
import csv
import os
from pathlib import Path
import statistics
import subprocess
import sys

work, output, *paths = map(Path, sys.argv[1:])
names = ["main", "cells", "trained-main", "trained-cells", "target-trained-cells"]
if len(paths) == 2:
    names = ["main", "trained-cells"]
elif len(paths) != len(names):
    raise SystemExit("compare.py WORK NEW_CSV MAIN [CELLS TRAINED_MAIN] TRAINED_CELLS [TARGET_TRAINED_CELLS]")
engines = dict(zip(names, (p.resolve() for p in paths), strict=True))
engines["hermes"] = (work / "g1-hermes").resolve()
cpu = os.environ["BENCH_CPU"]
env = dict(os.environ, EXACT_JS_HEAP_MIB="64")
rows = []
with output.open("x") as stream:
    writer = csv.writer(stream, lineterminator="\n")
    writer.writerow(["sample", "order", "job", "engine", "ms", "load", "rss_KiB", "charged_bytes"])
    for i in range(11):
        for job in (["j5", "j4"] if i % 2 else ["j4", "j5"]):
            for order in range(len(engines)):
                index = (i + order + (len(engines) // 2 if job == "j5" else 0)) % len(engines)
                engine = list(engines)[index]
                command = ["taskset", "-c", cpu, engines[engine], job, "10"]
                if engine == "hermes":
                    command += ["bytecode", ".hbc"]
                data = subprocess.check_output(command, text=True, cwd=work, timeout=180, env=env)
                [row] = csv.reader(data.splitlines())
                if len(row) != 5 or row[0] != "warm":
                    raise ValueError(data)
                writer.writerow([i + 1, order + 1, job, engine, *row[1:]])
                stream.flush()
                rows.append((job, engine, float(row[1])))
for job in ["j4", "j5"]:
    times = {engine: [v for j, e, v in rows if j == job and e == engine] for engine in engines}
    for engine, samples in times.items():
        medians = []
        for reference in ["main", "hermes"]:
            ratios = [v / r for v, r in zip(samples, times[reference], strict=True)]
            medians.append(statistics.median(ratios))
        print(f"{job} {engine} {statistics.median(samples):.3f} ms, "
              f"paired {medians[0]:.3f}x main and {medians[1]:.3f}x Hermes")
