#!/usr/bin/env python3
"""Count optimized Hermes bytecode beside one counted spike run."""

import csv
import json
from pathlib import Path
import re
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[3]
SPIKE = Path(sys.argv[1]).resolve()
FORMS = Path(sys.argv[2]).resolve()
OUT = Path(sys.argv[3]).resolve()

compilers = set()
for path in (ROOT / "target/g1-hermes-bundle/debug/build").glob("hermes-lean-sys-*/output"):
    for line in path.read_text().splitlines():
        prefix = "cargo:rustc-env=HERMES_LEAN_HERMESC_PATH="
        if line.startswith(prefix):
            compilers.add(Path(line.removeprefix(prefix)))
if len(compilers) != 1:
    raise SystemExit(f"expected one Hermes compiler, found {sorted(map(str, compilers))}")
compiler = compilers.pop()

results = {}
for source in sorted(FORMS.glob("*.hermes.js")):
    kernel = source.name.removesuffix(".hermes.js")
    dump = subprocess.run(
        [compiler, "-O", "-dump-bytecode", source], text=True, capture_output=True, check=True
    ).stdout
    functions = {}
    current = None
    for line in dump.splitlines():
        match = re.match(r"Function<([^>]*)>", line)
        if match:
            current = match.group(1)
            functions[current] = 0
        elif current is not None and re.match(r"    [A-Z][A-Za-z0-9]+\s", line):
            functions[current] += 1
    run = subprocess.run(
        ["taskset", "-c", "74", SPIKE, kernel, "0", "match", "instruction", "move", "4"],
        text=True, capture_output=True, check=True,
    )
    row = next(csv.reader(run.stdout.splitlines()))
    n = 10_000 if kernel in ("schema", "effect") else 1_000_000
    results[kernel] = {
        "hermes_main_static": functions.get("main", 0),
        "hermes_all_static": sum(functions.values()),
        "hermes_functions": functions,
        "spike_runtime_per_iteration": int(row[4]) / n,
    }
    print("counted", kernel)
OUT.mkdir(parents=True, exist_ok=True)
(OUT / "bytecode.json").write_text(json.dumps(results, indent=2) + "\n")
