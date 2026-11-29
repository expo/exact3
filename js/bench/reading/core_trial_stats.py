"""Reduce the register/page trial's counts, leaf CPU samples or timed CSV."""
import argparse
from collections import Counter, defaultdict
import csv
import json
from math import comb
from pathlib import Path
import re
from statistics import median
import sys

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("reading", choices=("counts", "kernel-counts", "fresh-counts", "profiles", "hermes-profiles", "baseline-profile", "timings", "comparisons"))
parser.add_argument("source", type=Path)
args = parser.parse_args()
writer = csv.writer(sys.stdout, lineterminator="\n")


def hermes_counts(path):
    text = path.read_text()
    histograms = []
    for table in text.split("Opcodes sorted by frequency:\n")[1:]:
        histogram = {}
        for line in table.splitlines()[1:]:
            if line.startswith("stat,"):
                break
            # The C++ table uses minimum widths. Long opcode names run
            # into the cycle count, but every frequency has a separator.
            name, _, freq = re.fullmatch(r"([A-Za-z][A-Za-z0-9_]*?)\s*(\d+)\s+(\d+)\s*", line).groups()
            assert name not in histogram
            histogram[name] = int(freq)
        histograms.append(histogram)
    before, after = histograms
    ops = {name: n - before.get(name, 0) for name, n in after.items()}
    stats = dict(re.findall(r"^stat,([^,]+),(-?\d+)$", text, re.MULTILINE))
    return [
        sum(ops.values()), sum(n for name, n in ops.items() if name.startswith(("Call", "Construct"))),
        stats["cells"], "", "", "", stats["hermes_totalAllocatedBytes"], stats["hermes_numCollections"],
    ]


def count_header():
    writer.writerow(("job", "runner", "instructions", "calls", "allocations", "handle_lookups",
                     "page_lookups", "fuel", "allocation_bytes", "collections"))


def exact_counts(file):
    with file.open() as f:
        rows = list(csv.reader(f))
    count = {r[1]: int(r[2]) for r in rows if r[0] == "count"}
    calls = sum(int(r[2]) for r in rows if r[0] == "call" and r[1] not in ("through a getter", "from native code"))
    allocations = [r for r in rows if r[0] == "allocation"]
    return [count["instructions"] + count["reductions"], calls, sum(int(r[2]) for r in allocations),
            count["handle lookups"], count["page lookups"], count["fuel"],
            sum(int(r[3]) for r in allocations), count["collections"]]


def counts(work):
    count_header()
    for job in ("j4", "j5"):
        for mode in ("main", "checked", "guard", "masked", "unchecked", "direct", "tagged"):
            writer.writerow([job, mode, *exact_counts(work / f"{job}.{mode}.counts")])
        writer.writerow([job, "hermes", *hermes_counts(work / f"{job}.hermes.counts")])


def kernel_counts(work):
    count_header()
    for job in (work / "input/micro.list").read_text().splitlines():
        if job.startswith("alloc-"):
            continue
        for mode in ("main", "checked", "unchecked", "direct", "masked"):
            writer.writerow([job, mode, *exact_counts(work / f"kernel-counts/{job}.{mode}.counts")])


def fresh_counts(work):
    writer.writerow(("job", "runner", "kind", "new_handles", "rewrites", "record_puts"))
    for job in ("j4", "j5"):
        for mode in ("main", "checked", "guard", "masked", "unchecked", "direct", "tagged"):
            def rows(suffix):
                with (work / f"{job}.{mode}.{suffix}").open() as source:
                    return {r[1]: (int(r[2]), int(r[3])) for r in csv.reader(source) if r[0] == "allocation"}
            puts, fresh = rows("counts"), rows("new-records")
            for kind, (total, payload) in puts.items():
                # The reader skips zero counts, including rewrite-only kinds.
                new, fresh_payload = fresh.get(kind, (0, payload))
                assert new <= total and fresh_payload == payload
                writer.writerow((job, mode, kind, new, total - new, total))


def category(symbol):
    if re.search(r"Realm>::(dispatch|execute)$|::(Body>::unpack|Word>::step_rare|data_instruction)$", symbol):
        return "dispatch/decode/general execute"
    if re.search(r"collect_roots|::gc::|::(root|ensure_roots|charge)$", symbol):
        return "GC/roots/charge"
    if re.search(r"::heap::|::page_(address|range)::|Arc<\[u8; 16384\]>", symbol):
        return "heap records/pages"
    if re.search(r"::(shape|ic|properties)::|Realm>::(.*(slot|shape|proto|prop|attrs|own_|lookup|key|descriptor)|writable|extensible|store$|changed$)", symbol):
        return "properties/shapes/sites"
    if re.search(r"Realm>::(.*(call|frame|closure|suspend|resume|generator|return)|function$)|::register_file::", symbol):
        return "calls/frames/resume"
    if re.search(r"malloc|realloc|cfree|raw_vec|alloc::alloc::|::alloc_system::", symbol):
        return "system allocation"
    return "other"


def profiles(work):
    writer.writerow(("job", "runner", "exclusive_leaf_category", "ticks", "total_ticks", "percent"))
    for file in sorted(work.glob("*.residual.json")):
        job, runner, *_ = file.name.split(".")
        leaves = [stack[0]["f"].split(" (.llvm.")[0] for stack in json.loads(file.read_text())]
        for name, n in sorted(Counter(map(category, leaves)).items()):
            writer.writerow((job, runner, name, n, len(leaves), f"{100*n/len(leaves):.2f}"))


def leaf_profiles(work, baseline=False):
    writer.writerow(("job", "leaf_function", "ticks", "total_ticks", "percent"))
    for job in ("j4", "j5"):
        leaves = Counter()
        paths = ([work / f"{job}.main.sample.json"] if baseline else
                 [work / f"{job}.hermes.leaf-{sample}.json" for sample in range(8)])
        for path in paths:
            leaves.update(stack[0]["f"].split(" (.llvm.")[0] for stack in json.loads(path.read_text()))
        total = sum(leaves.values())
        most = leaves.most_common(20)
        for name, n in [*most, ("other", total - sum(n for _, n in most))]:
            writer.writerow((job, name, n, total, f"{100*n/total:.2f}"))


def read_times(path):
    with path.open() as source:
        data = defaultdict(dict)
        for row in csv.DictReader(source):
            cell = data[row["job"], row["runner"]]
            round_no = int(row["round"])
            assert round_no not in cell
            cell[round_no] = float(row["warm_ms"])
    rounds = set(range(1, max(max(cell) for cell in data.values()) + 1))
    assert len(rounds) >= 11
    assert all(set(cell) == rounds for cell in data.values())
    return data


def timings(path):
    data = read_times(path)
    writer.writerow(("job", "runner", "n", "median_ms", "median_ms_minus_loop", "min_ms", "max_ms",
                     "median_over_main", "median_over_hermes", "paired_median_over_main", "paired_median_over_checked"))
    for (job, runner), cell in data.items():
        main = data.get((job, "main"))
        checked = data.get((job, "checked-final"))
        time = median(cell.values())
        hermes = data.get((job, "g1-hermes"))
        loop = data.get(("m-loop", runner))
        writer.writerow((job, runner, len(cell), f"{time:.5f}", f"{time-median(loop.values()):.5f}" if loop else "",
                         min(cell.values()), max(cell.values()), f"{time/median(main.values()):.5f}" if main else "",
                         f"{time/median(hermes.values()):.5f}" if hermes else "",
                         f"{median(cell[i]/main[i] for i in cell):.5f}" if main else "",
                         f"{median(cell[i]/checked[i] for i in cell):.5f}" if checked else ""))


def comparisons(path):
    data = read_times(path)
    writer.writerow(("job", "reference", "variant", "rounds", "variant_faster", "paired_median_ratio",
                     "low", "high", "median_interval_coverage", "paired_median_percent_of_main_hermes_gap"))
    for job in dict.fromkeys(j for j, _ in data):
        main = data.get((job, "main"))
        hermes = data.get((job, "g1-hermes"))
        for ref, variant in (("main", "checked-final"), ("main", "masked-final"), ("main", "direct-final"),
                             ("checked-final", "masked-final"), ("checked-final", "guard-final"),
                             ("checked-final", "unchecked-final"), ("checked-final", "direct-final"),
                             ("checked-final", "tagged-final"), ("unchecked-final", "direct-final")):
            a, b = data.get((job, ref)), data.get((job, variant))
            if not a or not b:
                continue
            ratios = sorted(b[i] / a[i] for i in a)
            n = len(ratios)
            # Conservative distribution-free median interval for independent pairs.
            k = 0
            tail = 0
            while 2 * (tail + comb(n, k)) / 2**n <= .05:
                tail += comb(n, k)
                k += 1
            gap = median(100 * (a[i] - b[i]) / (main[i] - hermes[i]) for i in a) if main and hermes else None
            writer.writerow((job, ref, variant, n, sum(r < 1 for r in ratios), f"{median(ratios):.5f}",
                             f"{ratios[k-1]:.5f}", f"{ratios[-k]:.5f}", f"{1-2*tail/2**n:.5f}",
                             f"{gap:.3f}" if gap is not None else ""))


{"counts": counts, "kernel-counts": kernel_counts, "fresh-counts": fresh_counts,
 "profiles": profiles, "hermes-profiles": leaf_profiles, "baseline-profile": lambda path: leaf_profiles(path, True),
 "timings": timings, "comparisons": comparisons}[args.reading](args.source)
