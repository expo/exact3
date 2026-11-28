"""A/B the spike's axis variants: each a release binary, interleaved, pinned.

Usage: axes.py <samples> <kernels,...> <name=binary[:ENV=V]> ...

Prints, for each kernel, each variant's median ns an iteration (eleventh warm call in a
fresh process, `BENCH_CPU`), its spread and its ratio to the first variant.
"""
import os
from statistics import median
import subprocess
import sys

samples, kernels = int(sys.argv[1]), sys.argv[2].split(",")
variants = []
for spec in sys.argv[3:]:
    name, rest = spec.split("=", 1)
    binary, _, env = rest.partition(":")
    extra = dict([env.split("=")]) if env else {}
    variants.append((name, binary, extra))
cpu = os.environ.get("BENCH_CPU", "89")
for k in kernels:
    iters = 10_000 if k.startswith("k-") else 1_000_000
    t = {v[0]: [] for v in variants}
    for i in range(samples):
        for off in range(len(variants)):
            name, binary, extra = variants[(i + off) % len(variants)]
            out = subprocess.run(["taskset", "-c", cpu, binary, k, "10"], capture_output=True, text=True,
                                 env=os.environ | extra, check=True).stdout
            t[name].append(float(out.split(",")[1]) * 1e6 / iters)
    base = median(t[variants[0][0]])
    print(k, " ".join(f"{n}={median(s):.2f}[{min(s):.2f}-{max(s):.2f}]x{median(s)/base:.3f}" for n, s in t.items()), flush=True)
