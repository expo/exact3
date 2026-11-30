#!/usr/bin/env python3
"""Replay accepted flights against the authored material in binary64 (LLP 1188 D4)."""
import argparse
import sys
sys.dont_write_bytecode = True
from controls import check as check_controls
import hashlib
import csv
import json
import re
import os
from pathlib import Path
import subprocess
import tempfile
from concurrent.futures import ThreadPoolExecutor

HERE = Path(__file__).resolve().parent
GAME = HERE.parents[3]
TOLERANCE = 4.66e-10
SHORT = {
    **{(d, "incident_product"): [0, 1, 2, 3, 5, 8, 13, 21, 742] for d in (2, 3)},
    **{(d, "touching_product"): [0, 1, 5, 8, 14, 19, 209, 368, 2543, 4514, 8030] for d in (2, 3)},
    **{(d, "prescribed_rotating_arms"): [0, 44] for d in (2, 3)},
    **{(d, "parallel_corridors"): [5, 8, 13] for d in (2, 3)},
    **{(d, "successive_carriers"): list(range(8)) for d in (2, 3)},
    **{(d, "coordinate_endpoints"): [0, 1, 2, 3, 42] for d in (2, 3)},
    **{(d, "contact_product"): [*range(24), 2552] for d in (2, 3)},
    **{(d, "coarse_world_coordinates"): [0, 6, 9] for d in (2, 3)},
    (2, "prescribed_corridors"): [0, *range(24, 36)],
    (3, "prescribed_corridors"): [0, *range(24, 36)],
    (2, "thin_prescribed_solids"): [0, 1, 6, 7],
    (3, "thin_prescribed_solids"): [0, 1],
    (2, "spinning_carries"): [0, 3, 4],
    (3, "spinning_carries"): [0, 3, 4],
    **{(dim, "coarse_world_coordinates"): [0, *range(6, 12)] for dim in (2, 3)},
    **{(3, name): [0, 1, 2, 3, 4] for name in ("heightfields", "cylinders", "built_hulls")},
    (2, "chain"): [145, 428, 750, 880, 1024],
    (3, "mesh"): [236, 456, 736, 882, 1097],
    (3, "crease"): [152, 575, 800],
    (3, "compound"): [419],
    (2, "extent"): [692],
    (3, "far_rotated_children"): [16, 32, 33, 34],
    (3, "oblique_slivers"): [0, 14, 20],
}


# One held interval at the first tick, substep and moving root. The judge
# prints enough digits to recover the binary64 finite clearance.
CLEAR_HOLDS = {
    (tier, "coarse_world_coordinates", seed, 1):
        (1, 0.054999999701976776 if seed < 9 else 0.10999999940395355, "0/1/1")
    for tier in (2, 3) for seed in range(6, 12)
}
# At each of these stops the next binary32 clock has material beyond the
# resting band. The reader independently requires both adjacent placements.
for seeds, gap, site in [
    ([2552, 2606, 8996, 15602], 0.007089048624038696, "0/5/2"),
    ([4136, 10742, 17132, 17186], 0.0071845948696136475, "0/5/2"),
    ([11003, 17393], 0.01827645268364303, "0/1/1"),
]:
    for seed in seeds:
        CLEAR_HOLDS[3, "contact_product", seed, 1] = 1, gap, site + "@grid"
for tier in (2, 3):
    CLEAR_HOLDS[tier, "coordinate_endpoints", 42, 1] = 1, 0.03058116499178623, "0/2/2@grid"

# A stopped root keeps this witness only while the blocking material is live.
for tier, gap, site, seeds in [
    (3, 0.02344697541635865, "0/1/1", [8327, 14771, 14825]),
    (3, 0.023447003859963123, "0/1/1", [1829]),
    (3, 0.023845456695006595, "0/1/1", [3431, 3485, 9929, 16427]),
    (3, 0.03125, "0/1/1", [209, 6707, 13151, 13205]),
    (3, 0.03125, "0/2/1", [5069, 11567, 18011, 18065]),
]:
    for seed in seeds:
        CLEAR_HOLDS[tier, "touching_product", seed, 1] = 1, gap, site + "@grid"



def fixtures():
    override = [os.getenv(f"SWEEP_TEST_{d}D") for d in (2, 3)]
    if all(override):
        return dict(zip((2, 3), override))
    packages = [f"exact-game-physics-{dim}d" for dim in (2, 3)]
    cmd = ["cargo", "test", "--locked", "--release", "--manifest-path", str(GAME / "Cargo.toml"),
           "--no-run", "--lib", "--message-format=json-render-diagnostics"]
    for package in packages:
        cmd.extend(["-p", package])
    output = subprocess.check_output(cmd, text=True)
    bins = {}
    for line in output.splitlines():
        row = json.loads(line)
        if row.get("executable") and row["profile"]["test"]:
            for dim, name in zip((2, 3), packages):
                if row["target"]["name"] == name.replace("-", "_"):
                    bins[dim] = row["executable"]
    if len(bins) != 2:
        raise RuntimeError("missing fixture executable")
    return bins


def instruments():
    directory = Path(os.getenv("CARGO_TARGET_DIR", GAME / "target")) / "sweep-replay"
    directory.mkdir(parents=True, exist_ok=True)
    headers = sorted(HERE.glob("*.hpp"))
    flags = ["-O3", "-std=c++17", "-ffp-contract=off"]
    compiler = subprocess.check_output(["c++", "--version"])
    result = {}
    for name in ["sanity", "judge"]:
        source = HERE / f"{name}.cpp"
        digest = hashlib.sha256(compiler)
        for path in [source, *headers]:
            digest.update(path.read_bytes())
        for flag in flags:
            digest.update(flag.encode())
        binary = directory / f"{name}-{digest.hexdigest()}"
        if not binary.exists():
            with tempfile.TemporaryDirectory(dir=directory) as temp:
                built = Path(temp) / name
                subprocess.run(["c++", *flags, str(source), "-o", str(built)], check=True)
                built.replace(binary)
        result[name] = binary
    return result


def run_batch(args):
    tier, bank, family, div, seeds, root, judge, binaries = args
    with tempfile.TemporaryDirectory(dir=root) as folder:
        env = dict(os.environ, SWEEP_RECORD=folder, SWEEP_FAMILY=family,
                   SWEEP_DIVISIONS=str(div), SWEEP_CASES=",".join(map(str, seeds)))
        if bank == "seeded":
            name = "tunnel_tests::generated_sweeps"
        elif family in ("heightfields", "cylinders", "built_hulls"):
            name = "sweep_families::solid_flights::" + family
        elif family in ("chain_regions", "mesh_regions", "oblique_slivers"):
            name = "sweep_families::" + family
        else:
            name = "sweep_families::generated::" + family
        proc = subprocess.run([binaries[tier], name, "--exact", "--ignored", "--nocapture", "--test-threads=1"],
                              env=env, text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        bad_law = set(map(int, re.findall(r"product-law (\d+)", proc.stdout)))
        if proc.returncode != 0:
            if bank != "product":
                raise RuntimeError(f"{tier}D {family} {seeds}: {proc.stdout}")
            if len(seeds) > 1:
                mid = len(seeds) // 2
                return [row for part in (seeds[:mid], seeds[mid:])
                        for row in run_batch((tier, bank, family, div, part, root, judge, binaries))]
            print(f"{tier}D {family} {seeds}: {proc.stdout}", flush=True)
            return [(tier, bank, family, seeds[0], div, 0, 0., -1, -1, -1, 0, 0., "fixture-failed")]
        stems = [str(Path(folder) / f"{seed}-{div}") for seed in seeds]
        replay = subprocess.check_output([judge, *stems], text=True)
        rows = []
        lines = replay.splitlines()
        if len(lines) != len(stems):
            raise RuntimeError(f"expected {len(stems)} replay rows, got {len(lines)}")
        for seed, stem, line in zip(seeds, stems, lines):
            path, ticks, excess, tick, sub, sample, holds, gap, location, *status = line.split()
            if seed in bad_law:
                status.append("law")
            if status:
                location += "/" + "/".join(status)
            if path != stem:
                raise RuntimeError("replay returned a different scene")
            rows.append((tier, bank, family, seed, div, int(ticks), float(excess), int(tick),
                         int(sub), int(sample), int(holds), float(gap), location))
        return rows


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--prepare", action="store_true", help="compile the independent replay instruments")
    sizes = parser.add_mutually_exclusive_group()
    sizes.add_argument("--gate", action="store_true", help="short replay with the divided cylinder pile deferred to hourly")
    sizes.add_argument("--small", action="store_true", help="full grids and the original seed ranges")
    sizes.add_argument("--long", action="store_true", help="full grids and four times the original seed ranges")
    parser.add_argument("--family", help="select a single family")
    parser.add_argument("--tier", type=int, choices=[2, 3])
    parser.add_argument("--seeds", help="comma-separated case numbers within the selected family")
    parser.add_argument("--results", type=Path, help="write one measurement per trajectory")
    parser.add_argument("--jobs", type=int, default=4)
    opts = parser.parse_args()
    built = instruments()
    if opts.prepare:
        return 0
    bins = fixtures()
    with tempfile.TemporaryDirectory() as root:
        judge = built["judge"]
        subprocess.run([built["sanity"]], check=True)
        check_controls(judge,root)
        work = []
        products = set()
        for row in csv.DictReader((HERE / "families.csv").read_text().splitlines()):
            tier, family, bank, count = int(row["tier"]), row["family"], row["set"], int(row["cases"])
            if opts.family and family != opts.family or opts.tier and opts.tier != tier:
                continue
            if bank == "product":
                products.add((tier, family))
            if opts.seeds:
                ids = list(map(int, opts.seeds.split(",")))
            elif bank == "product" and (opts.small or opts.long):
                ids = list(range(count if opts.long else min(count, 256)))
            elif opts.small or opts.long:
                ids = list(range(count // 4 if opts.small and bank == "seeded" else count))
            else:
                ids = SHORT.get((tier, family), [0])
            if min(ids) < 0 or max(ids) >= count:
                raise ValueError(f"case outside {family} generator")
            for div in ([1, 64] if bank == "grid" else [1]):
                batch_ids = ids
                if opts.gate and family == "cylinders" and div == 64:
                    batch_ids = [seed for seed in ids if seed != 4]
                for i in range(0, len(batch_ids), 8):
                    work.append((tier, bank, family, div, batch_ids[i:i+8], root, judge, bins))
        if not work:
            raise ValueError("no matching family")
        failed = 0
        seen_pins = set()
        trajectories = 0
        out = opts.results.open("w") if opts.results else None
        try:
            writer = csv.writer(out) if out else None
            if writer:
                writer.writerow("tier set family seed divisions ticks excess tick sub sample held clear_gap hold_sites".split())
            with ThreadPoolExecutor(max_workers=opts.jobs) as pool:
                for batch in pool.map(run_batch, work):
                    for row in batch:
                        if writer:
                            writer.writerow(row)
                        trajectories += 1
                        key = (row[0], row[2], row[3], row[4])
                        if key in CLEAR_HOLDS:
                            seen_pins.add(key)
                        if row[6] > TOLERANCE or row[10:] != CLEAR_HOLDS.get(key, (0, 0., "-")):
                            failed += 1
                            print(*row, flush=True)
        finally:
            if out:
                out.close()
        if opts.small or opts.long:
            expected = {key for key in CLEAR_HOLDS
                        if (not opts.tier or key[0] == opts.tier)
                        and (not opts.family or key[1] == opts.family)
                        and (not opts.seeds or key[2] in map(int, opts.seeds.split(",")))
                        and (not opts.small or opts.seeds or key[:2] not in products or key[2] < 256)}
            for key in sorted(expected - seen_pins):
                print("missing clear-hold witness", *key)
                failed += 1
        print(f"{trajectories} trajectories, {len(seen_pins)} pinned clear holds, {failed} failures")
        return int(failed != 0)


if __name__ == "__main__":
    raise SystemExit(main())
