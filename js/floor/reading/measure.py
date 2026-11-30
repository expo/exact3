#!/usr/bin/env python3
"""Times jobs under several engines, every process pinned to one idle
processor, the engines' order rotated within each sample, and reports the
least of the samples in milliseconds.

    measure.py WORKDIR ENGINE=COMMAND... --jobs NAME=JOB,... [--samples N]

WORKDIR holds `input/JOB.*`. In a COMMAND, `{job}` is the job's name; its
first output line is `warm,<milliseconds>,...`.
"""
import argparse, json, os, subprocess, sys, time


def idle_cpu():
    def read():
        out = {}
        for line in open("/proc/stat"):
            if line.startswith("cpu") and line[3].isdigit():
                p = line.split()
                v = list(map(int, p[1:]))
                out[int(p[0][3:])] = (sum(v), v[3] + v[4])
        return out

    a = read()
    time.sleep(0.5)
    b = read()
    rows = sorted(((100.0 * (b[c][1] - a[c][1]) / max(1, b[c][0] - a[c][0]), c) for c in a), reverse=True)
    return rows[0][1], rows[0][0]


def load():
    return open("/proc/loadavg").read().split()[0]


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("workdir")
    ap.add_argument("engines", nargs="+")
    ap.add_argument("--jobs", required=True)
    ap.add_argument("--samples", type=int, default=7)
    ap.add_argument("--cpu", type=int)
    ap.add_argument("--out")
    args = ap.parse_args()
    engines = [e.split("=", 1) for e in args.engines]
    jobs = [j.split("=", 1) for j in args.jobs.split(",")]
    cpu, idle = (args.cpu, -1.0) if args.cpu is not None else idle_cpu()
    print(f"# processor {cpu}, {idle:.0f}% idle, load {load()}, least of {args.samples}", flush=True)
    print("| job | " + " | ".join(name for name, _ in engines) + " |")
    print("|---|" + "---:|" * len(engines), flush=True)
    results = {}
    for label, job in jobs:
        samples = {name: [] for name, _ in engines}
        fields = {}
        for i in range(args.samples):
            for k in range(len(engines)):
                name, command = engines[(i + k) % len(engines)]
                argv = ["taskset", "-c", str(cpu)] + command.replace("{job}", job).split()
                p = subprocess.run(argv, cwd=args.workdir, text=True, capture_output=True, timeout=900)
                if p.returncode != 0:
                    sys.exit(f"{name} {job}: {p.stderr[-600:]}")
                row = p.stdout.splitlines()[0].split(",")
                samples[name].append(float(row[1]))
                fields[name] = row[2:]
        least = {name: min(v) for name, v in samples.items()}
        results[label] = {"job": job, "least": least, "samples": samples, "fields": fields}
        print(f"| {label} | " + " | ".join(f"{least[name]:.2f}" for name, _ in engines) + " |", flush=True)
    print(f"# end load {load()}", flush=True)
    if args.out:
        json.dump(results, open(args.out, "w"), indent=1)


if __name__ == "__main__":
    main()
