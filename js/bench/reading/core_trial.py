"""Rotate warm, checked processes across VM builds on the same CPU.

Each runner is named relative to WORK. 'g1-hermes' is the reading harness's
bytecode adapter. Other names are copies of exact-js-bench. Save stdout to CSV.
"""
import argparse
import csv
import os
from pathlib import Path
import resource
import subprocess
import sys
import time

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("work", type=Path)
parser.add_argument("--runners", nargs="+", required=True)
parser.add_argument("--jobs", nargs="+", required=True)
parser.add_argument("--samples", type=int, default=11)
parser.add_argument("--wasm", action="store_true")
args = parser.parse_args()
work = args.work.resolve()
cpu = os.environ["BENCH_CPU"]
writer = csv.writer(sys.stdout, lineterminator="\n")
writer.writerow(("job", "round", "position", "runner", "warm_ms", "process_cpu_s", "process_wall_s"))
for sample in range(args.samples):
    jobs = args.jobs if sample % 2 == 0 else reversed(args.jobs)
    for job in jobs:
        for pos in range(len(args.runners)):
            runner = args.runners[(sample + pos) % len(args.runners)]
            command = [work / runner, job, "10"]
            if runner == "g1-hermes":
                command.extend(("bytecode", ".hbc"))
            elif args.wasm:
                command = ["node", Path(__file__).resolve().with_name("core_trial_wasm.cjs"), work / (runner + ".wasm"), job]
            before = resource.getrusage(resource.RUSAGE_CHILDREN)
            start = time.monotonic()
            output = subprocess.check_output(["taskset", "-c", cpu, *command], cwd=work, text=True)
            wall = time.monotonic() - start
            after = resource.getrusage(resource.RUSAGE_CHILDREN)
            (row,) = csv.reader(output.splitlines())
            if len(row) != 5 or row[0] != "warm" or float(row[1]) <= 0:
                raise ValueError(f"{runner} {job} produced {row}")
            process_cpu = after.ru_utime + after.ru_stime - before.ru_utime - before.ru_stime
            writer.writerow((job, sample + 1, pos, runner, row[1], f"{process_cpu:.6f}", f"{wall:.6f}"))
            sys.stdout.flush()
