#!/usr/bin/env python3
"""Read the realm workloads and checkpoint costs on one allowed Linux CPU."""
import argparse
import csv
import os
from pathlib import Path
import statistics
import subprocess
import sys


def groups():
    jobs = ["J1-1", "J1-2", "J1-4", "J3", "J7", "J8-source", "J8-cached"]
    jobs += [f"J2-{rows}-{leg}" for rows in (512, 4096)
             for leg in ("in", "out", "transform", "callee")]
    for job in jobs:
        for engine in ("quick", "rust"):
            yield engine, job, ["bench", engine, job]
    for size in (10, 100, 1000):
        yield "quick", f"history-{size}", ["state", "replay", str(size)]
        yield "rust", f"history-{size}", ["state", "rust-history", str(size)]
    for size in (1, 8, 32):
        yield "quick", f"heap-{size}MiB", ["state", "quick-image", str(size << 20)]
        yield "rust", f"heap-{size}MiB", ["state", "rust-image", str(size << 20)]


def outcomes(engine, job):
    if job.startswith("history"):
        return ({"replay"}, False) if engine == "quick" else ({"encoded-restore"}, True)
    if job.startswith("heap"):
        return ({"copy", "copy-restore"}, True) if engine == "quick" else (
            {"snapshot", "fork", "encode", "encoded-restore"}, True)
    return {job}, job.startswith("J8")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cpu", type=int, default=int(os.getenv("BENCH_CPU", min(os.sched_getaffinity(0)))))
    parser.add_argument("--samples", type=int, default=5)
    parser.add_argument("--binary", type=Path)
    parser.add_argument("--raw", type=Path)
    args = parser.parse_args()
    if args.cpu not in os.sched_getaffinity(0) or args.samples < 1:
        parser.error("choose an available CPU and a positive sample count")
    os.chdir(Path(__file__).resolve().parents[2])
    binary = args.binary or Path("target/release/examples/score")
    if args.binary is None:
        subprocess.run(
            ["cargo", "build", "--release", "-p", "exact-js-quickjs",
             "--features", "scoreboard", "--example", "score"],
            check=True,
        )
    print(f"Linux logical CPU {args.cpu}, {args.samples} fresh processes per timing", flush=True)
    print("engine workload leg median_ms min_ms max_ms load_min load_max peak_KiB artifact_B",
          flush=True)
    raw = []
    failures = []
    for engine, job, command in groups():
        expected, writes_size = outcomes(engine, job)
        legs = {}
        artifact = None
        for _ in range(args.samples):
            try:
                output = subprocess.check_output(
                    ["taskset", "-c", str(args.cpu), binary, *command], text=True)
                seen = set()
                for line in output.splitlines():
                    fields = line.split(",")
                    label = fields[0]
                    if label in seen:
                        raise ValueError(f"duplicate reading {label}")
                    seen.add(label)
                    if label == "artifact":
                        count = int(fields[1])
                        if artifact is not None and artifact != count:
                            raise ValueError("artifact size changed between runs")
                        artifact = count
                    else:
                        leg, elapsed, load, peak = fields
                        row = float(elapsed), float(load), int(peak)
                        legs.setdefault(leg, []).append(row)
                        raw.append((engine, job, leg, *row))
                if seen != expected | ({"artifact"} if writes_size else set()):
                    raise ValueError(f"unexpected set of readings {sorted(seen)}")
            except (subprocess.CalledProcessError, ValueError) as error:
                failures.append(f"{engine} {job}: {error}")
                break
        for leg, values in legs.items():
            if len(values) != args.samples:
                failures.append(f"{engine} {job} {leg}: {len(values)} checked samples")
                continue
            times, loads, rss = zip(*values)
            print(engine, job, leg, f"{statistics.median(times):.6f}",
                  f"{min(times):.6f}", f"{max(times):.6f}", min(loads), max(loads),
                  max(rss), artifact if artifact is not None else "-", flush=True)
        if not legs:
            failures.append(f"{engine} {job}: no checked reading")
    if args.raw is not None:
        with args.raw.open("w", newline="") as output:
            writer = csv.writer(output)
            writer.writerow(("engine", "workload", "leg", "ms", "load1", "peak_KiB"))
            writer.writerows(raw)
    if failures:
        sys.exit("\n".join(failures))


if __name__ == "__main__":
    main()
