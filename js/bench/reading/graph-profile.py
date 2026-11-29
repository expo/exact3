"""Group CPU samples at the first VM source location in their inline stack."""
import argparse
import collections
import csv
import importlib.util
import sys
from pathlib import Path

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("symbolizer", type=Path)
parser.add_argument("samples", nargs="+", type=Path)
args = parser.parse_args()
spec = importlib.util.spec_from_file_location("symbols", args.symbolizer)
symbols = importlib.util.module_from_spec(spec)
spec.loader.exec_module(symbols)

storage = {"heap", "gc", "heap_image"}
properties = {"ic", "shape", "properties", "internal_methods", "object", "descriptors", "views", "enumeration"}
calls = {"call", "functions", "asynchronous", "suspension", "generators", "classes"}

def location(stack):
    leaf = stack[0]
    if leaf["f"] in ("__libc_malloc", "cfree", "__libc_realloc") or "malloc" in leaf["f"]:
        return "allocator", leaf["f"]
    for frame in stack:
        if not frame["s"].startswith("vm/src/"):
            continue
        file = Path(frame["s"]).stem
        name = frame["f"].split(" (.llvm.")[0]
        if file in storage or (file in {"work", "lib"} and any(
                k in name for k in ("::charge", "::reserve", "::collect", "::heap_bytes"))):
            return "storage, charge and collection", file
        if file in properties:
            return "properties and objects", file
        if file in calls or (file == "vm" and any(n in name for n in (
                "call_instruction", "core_instruction", "::frame", "::pop", "::return_instruction"))):
            return "calls, frames and suspension", file
        if file in ("graph", "dispatch", "reduction") or (file == "vm" and name.endswith("::dispatch")):
            return "graph and dispatch", file
        return "other VM operations", file
    return "other native code", leaf["s"] or leaf["f"]

writer = csv.writer(sys.stdout, lineterminator="\n")
writer.writerow(["reading", "category", "source", "samples"])
for path in args.samples:
    rows = collections.Counter(location(stack) for stack in symbols.collect(str(path)))
    for (category, source), n in sorted(rows.items()):
        writer.writerow([path.stem, category, source, n])
