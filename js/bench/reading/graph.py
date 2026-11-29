"""Rotate checked warm calls or verification batches on one CPU and retain every observation.

A native runner takes the benchmark CLI. A .wasm runner takes the same compiled
input through graph-wasm.mjs. The Hermes runner is named g1-hermes. With
--verify, pass native graph_cost executables; each call verifies and drops one
artifact a hundred times and prints the average milliseconds per verification.
"""
import argparse
import csv
import os
from pathlib import Path
from statistics import median
import subprocess

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("work", type=Path)
parser.add_argument("output", type=Path)
parser.add_argument("runners", type=Path, nargs="+")
parser.add_argument("--jobs", required=True, nargs="+")
parser.add_argument("--samples", type=int, default=11)
mode = parser.add_mutually_exclusive_group()
mode.add_argument("--verify", action="store_true")
mode.add_argument("--restore", action="store_true")
mode.add_argument("--cpu", action="store_true", help="Linux per-thread running time over the eleventh checked call")
args = parser.parse_args()
work = args.work.resolve()
runners = [runner.resolve() for runner in args.runners]
cpu = os.environ["BENCH_CPU"]
wasm_reader = Path(__file__).with_name("graph-wasm.mjs").resolve()
if args.samples <= 0 or len({r.name for r in runners}) != len(runners):
    parser.error("use positive samples and distinct runner names")

with args.output.open("x") as result:
    output = csv.writer(result)
    columns = ["job", "sample", "order", "runner", "ms", "fuel"]
    if args.cpu:
        columns.append("wall_ms")
    output.writerow(columns)
    for job in args.jobs:
        samples = {r: [] for r in runners}
        fuels = set()
        for sample in range(args.samples):
            for offset in range(len(runners)):
                r = runners[(sample + offset) % len(runners)]
                command = [r, job, "10"]
                if args.verify or args.restore or args.cpu:
                    command = [r, work / "input" / (job + ".exbc")]
                    if args.restore or args.cpu:
                        expected = {"j4": "49995000", "j5": "10000"}.get(job)
                        if expected is None:
                            expected = (work / "input" / (job + ".answer")).read_text().strip()
                        command += ["--restore" if args.restore else "--cpu", expected]
                elif r.name == "g1-hermes":
                    command.extend(["bytecode", ".hbc"])
                elif r.suffix == ".wasm":
                    command = ["node", wasm_reader, r, job]
                raw = subprocess.check_output(["taskset", "-c", cpu, *command], cwd=work, text=True)
                fuel = ""
                if args.verify or args.restore:
                    elapsed = float(raw)
                else:
                    (row,) = csv.reader(raw.splitlines())
                    assert row[0] == "warm", (r, job, row)
                    elapsed = float(row[1])
                    if r.suffix == ".wasm" or args.cpu:
                        fuel = int(row[2])
                        fuels.add(fuel)
                samples[r].append(elapsed)
                observation = [job, sample + 1, offset, r.name, elapsed, fuel]
                if args.cpu:
                    observation.append(row[3] if len(row) > 3 else "")
                output.writerow(observation)
                result.flush()
        assert len(fuels) <= 1, (job, "unequal fuel", fuels)
        print(job, " ".join(f"{r.name} {median(times):.4f}" for r, times in samples.items()), flush=True)
