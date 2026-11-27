"""Runs the J2 matrix: each (binary, scheme, shape, rows) as fresh processes,
interleaved, on one CPU; prints the median, minimum and maximum per leg.

usage: python3 run.py <cpu> <samples> <dir with j2x-* binaries and *.hbc> [binary prefix] > out.txt

The Rust driver rows run with glibc's trim and mmap thresholds raised: its
output vectors are large, and without that the first read in a fresh process
pays page faults (about 0.3 ms at 4,096 J2 rows) that a later call does not.
"""
import collections, itertools, statistics, subprocess, sys

cpu, samples, root = sys.argv[1], int(sys.argv[2]), sys.argv[3]
configs = [('j2', 512), ('j2', 4096), ('wide', 512), ('wide', 4096)]
runs = [('pre', s) for s in ('json', 'json-native', 'jsi', 'jsi-shared', 'host-object',
                             'columns-eager', 'columns-lazy', 'native-state', 'callee')]
runs += [('cols', s) for s in ('patch-create', 'patch-create-shared', 'jsi', 'callee')]
runs += [('base', s) for s in ('jsi', 'callee')]
runs += [('abi', 'c-abi')]
runs += [('rust-pre', 'jsi'), ('rust-pre', 'columns'), ('rust-cols', 'patch')]
res = collections.defaultdict(list)
only = sys.argv[4] if len(sys.argv) > 4 else ''
jobs = [(b, s, shape, n) for (b, s), (shape, n) in itertools.product(runs, configs) if b.startswith(only)]
rust_env = {'MALLOC_TRIM_THRESHOLD_': '1000000000', 'MALLOC_MMAP_THRESHOLD_': '1000000000'}
for i in range(samples):
    order = jobs[i % len(jobs):] + jobs[:i % len(jobs)]
    for b, s, shape, n in order:
        argv = ([f'{root}/j2rs-{b[5:]}', f'{root}/j2x-{shape}.hbc', shape, str(n), '1', s]
                if b.startswith('rust-') else [f'{root}/j2x-{b}', s, shape, str(n), '1'])
        out = subprocess.run(['taskset', '-c', cpu, *argv],
                             capture_output=True, text=True, check=True,
                             env={'J2X_HBC': f'{root}/j2x-{shape}.hbc',
                                  **(rust_env if b.startswith('rust-') else {})}).stdout
        for line in out.split():
            _, _, _, leg, t = line.split(',')
            res[(b, s, shape, n, leg)].append(float(t))
for k in sorted(res):
    v = res[k]
    print(*k, '%.3f' % statistics.median(v), '%.3f' % min(v), '%.3f' % max(v), len(v))
