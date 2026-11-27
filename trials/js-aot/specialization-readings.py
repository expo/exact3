import json
import os
import re
import subprocess
import sys

binary = sys.argv[1]
cpu, = os.sched_getaffinity(0)
for rep in range(11):
    variants = ('generic', 'specialized')
    if rep % 2:
        variants = variants[::-1]
    for variant in variants:
        env = os.environ.copy()
        env['AOT_J1_VARIANT'] = variant
        lines = subprocess.check_output(
            [binary, 'aot_trial::warm', '--exact', '--nocapture'], env=env, text=True)
        line, = re.findall(r'\bj1,([^\r\n]+)', lines)
        ms, avg, rss, fuel = line.split(',')
        print(json.dumps({
            'engine': 'exact', 'job': 'j1-1', 'variant': variant, 'rep': rep, 'cpu': cpu,
            'rc': 0, 'timing': {'warm': [float(ms), 0, float(avg), int(rss)]}, 'fuel': int(fuel),
        }))
