"""Write the event census and CPU samples for the two 10,000-unit checked calls."""
from collections import defaultdict
import csv
import json
from pathlib import Path
import sys

cpu_only = sys.argv[1:2] == ["--cpu-only"]
work, destination = map(Path, sys.argv[2:] if cpu_only else sys.argv[1:])
destination.mkdir(exist_ok=True, parents=True)
with (destination / "cpu.csv").open("w") as f:
    writer = csv.writer(f, lineterminator="\n")
    writer.writerow(["engine", "job", "category", "samples", "percent"])
    for engine in ["main", "pgo", "hermes"]:
        for job in ["j4", "j5"]:
            with (work / f"cpu-{engine}-{job}.tsv").open() as tsv:
                rows = csv.reader(tsv, delimiter="\t")
                next(rows)
                for category, n, percent in rows:
                    writer.writerow([engine, job, category, n, percent])

if cpu_only:
    sys.exit(0)

counts = defaultdict(dict)

def opcode_snapshot(text):
    # dumpOpcodeStats uses minimum widths 25, 22 and 11. Some names fill or
    # exceed their field, leaving no whitespace before the cycle count.
    lines = text.split("Opcodes sorted by frequency:")[0].splitlines()
    return {line[:-33].strip(): int(line[-11:]) for line in lines
            if len(line) >= 58 and line[-11:].strip().isdigit()}

def source_counts(path, coordinates):
    data = json.loads(path.read_text())["data"][0]
    files = {Path(f["filename"]).name: f["segments"] for f in data["files"]}
    result = {}
    for name, (file, line, column) in coordinates.items():
        segments = (s for s in files[file] if (s[0], s[1]) <= (line, column))
        segment = list(segments)[-1]
        if not segment[3]:
            raise ValueError((file, line, column, segment))
        result[name] = segment[2]
    if "functions" in data and coordinates is exact_locations:
        # Rust coverage exports function totals as well as the selected files.
        for file, function in [("core_builtin.rs", "core_call"), ("dispatch.rs", "step"),
                               ("heap.rs", "word_at"), ("vm.rs", "frame")]:
            [row] = [f for f in data["functions"]
                     if f["name"].endswith(f"{len(function)}{function}")
                     and f["filenames"][0].endswith("/js/vm/src/" + file)]
            result[function] = row["count"]
    return result

# Expression positions in the sampled sources. These include language-level
# value tests which native code generation can fold with an adjacent test.
exact_locations = {
    "new handle": ("heap.rs", 509, 19),
    "replace existing handle": ("heap.rs", 506, 16),
    "put": ("heap.rs", 504, 5),
    "test handle kind": ("value.rs", 152, 10),
    "decode reference": ("value.rs", 146, 12),
    "test number": ("value.rs", 155, 12),
    "test boolean": ("value.rs", 163, 10),
}
hermes_locations = {
    "direct interpreter calls of JS": ("Interpreter.cpp", 1269, 10),
    "JS called through callable entry": ("Callable.cpp", 1440, 8),
    "native entry": ("Callable.h", 754, 10),
    "bound entry": ("Callable.cpp", 773, 10),
    "generator resume entry": ("GeneratorPrototype.cpp", 84, 10),
    "iterator next entry": ("Interpreter-slowpaths.cpp", 366, 5),
    "ordinary compressed pointer decode": ("CompressedPointer.h", 44, 10),
    "nonnull compressed pointer decode": ("CompressedPointer.h", 49, 10),
    "value pointer untag": ("HermesValue.h", 379, 10),
    "getTag": ("HermesValue.h", 145, 10),
    "getETag": ("HermesValue.h", 148, 10),
}
for job in ["j4", "j5"]:
    for label, engine in [("main", "main"), ("lazy", "cells")]:
        path = work / f"{label}-counts-{job}.csv"
        puts = 0
        for group, name, *values in csv.reader(path.read_text().splitlines()):
            if group in {"live", "peak"}:
                continue
            counts[engine, group, name][job] = int(values[0])
            if group == "allocation":
                counts[engine, "payload bytes", name][job] = int(values[1])
                puts += int(values[0])
        a, b = (source_counts(work / f"cov-{engine}/{job}-{n}.json", exact_locations) for n in (9, 10))
        for name, total in b.items():
            counts[engine, "source coverage", name][job] = total - a[name]
        assert b["put"] - a["put"] == puts
        assert puts == b["new handle"] - a["new handle"] + b["replace existing handle"] - a["replace existing handle"]

    raw = (work / f"coverage-{job}.txt").read_text()
    a, b = map(opcode_snapshot, raw.split("Opcodes sorted by total time:")[1:])
    for op, n in b.items():
        if n != a.get(op, 0):
            counts["hermes", "op", op][job] = n - a.get(op, 0)
    counts["hermes", "count", "instructions"][job] = sum(b.values()) - sum(a.values())
    counts["hermes", "count", "new GC cells"][job] = int(raw.splitlines()[-1].split()[-1])
    for name, total in source_counts(work / f"coverage-{job}.json", hermes_locations).items():
        counts["hermes", "source coverage", name][job] = total
    for _, name, value in csv.reader((work / f"hermes-stats-{job}.csv").read_text().splitlines()):
        if name in {"hermes_numCollections", "hermes_totalAllocatedBytes"}:
            counts["hermes", "heap stats", name][job] = int(value)

with (destination / "events.csv").open("w") as f:
    writer = csv.writer(f, lineterminator="\n")
    writer.writerow(["engine", "group", "event", "J4_per_record", "J5_per_step"])
    for key, values in sorted(counts.items()):
        writer.writerow([*key, *(f"{values.get(job, 0) / 10000:.4f}" for job in ["j4", "j5"])])
