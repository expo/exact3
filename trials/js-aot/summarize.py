from collections import defaultdict
import csv
import json
from pathlib import Path
from statistics import median
import sys

groups = defaultdict(list)
for filename in sys.argv[1:]:
    for line in Path(filename).read_text().splitlines():
        reading = json.loads(line)
        if reading['rc'] == 0:
            key = tuple(reading[field] for field in ('engine', 'job', 'variant'))
            groups[key].append(reading)

keys = ('external_ms', 'launch_ms', 'open_ms', 'launch_rss_kib', 'warm_ms', 'warm_rss_kib', 'load')
rows = csv.writer(sys.stdout, lineterminator='\n')
rows.writerow(('engine', 'subject', 'variant', 'samples', 'payload_bytes', 'elf_bytes', 'fuel',
               *(f'{key}_{stat}' for key in keys for stat in ('median', 'min', 'max'))))
for (engine, job, variant), readings in sorted(groups.items()):
    assert len(readings) == 11, (engine, job, variant, len(readings))
    launch = [reading['timing']['launch'] for reading in readings if 'launch' in reading['timing']]
    warm = [reading['timing']['warm'] for reading in readings if 'warm' in reading['timing']]
    values = ([r['process_ms'] for r in readings if 'process_ms' in r],
              [r[0] for r in launch], [r[1] for r in launch], [r[3] for r in launch],
              [r[0] for r in warm], [r[3] for r in warm], [r[2] for r in launch + warm])
    rows.writerow((engine, job, variant, len(readings), readings[0].get('bytes'),
                   readings[0].get('elf_bytes'), readings[0].get('fuel'),
                   *(round(stat(data), 6) if data else ''
                     for data in values for stat in (median, min, max))))
