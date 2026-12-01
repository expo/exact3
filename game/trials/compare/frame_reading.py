"""Print the measures that qualify across two archived eight-group readings."""
import argparse
from pathlib import Path
from statistics import median

from frame_gate import METRICS, PATHS, QUOTED, Measure, bounds
from frames import MODES, SIZES, collect_cell


def qualified(archive, n, mode):
    cell = collect_cell(archive, n, mode, None, quiet=True, gate="robust")
    if len(cell.groups) != 8:
        raise ValueError(f"{archive.name}: {n} {mode} needs eight groups")
    measures = {}
    for path in PATHS[1:]:
        for clock in QUOTED:
            measure = Measure(cell.groups, path, clock, "robust")
            if not measure.reasons:
                measures[path, clock] = measure
    return cell.evidence[PATHS[0]]["adapter"], measures


def columns(measure):
    times = " / ".join(f"{median(side)/1e6:.4f}" for side in measure.primary)
    pair = measure.pair
    low, high = pair.aside
    return f"{times} | {float(pair.median):.4f} {bounds(*pair.interval)} {bounds(*pair.full)} g{low}/g{high}"


def reading_table(first, second):
    if first.samefile(second):
        raise ValueError("supply two distinct reading archives")
    if (first / "build.txt").read_bytes() != (second / "build.txt").read_bytes():
        raise ValueError("use readings of the same builds on the same machine")
    for archive in (first, second):
        mode = (archive / "mode.txt").read_text().strip()
        gate = (archive / "gate.txt").read_text().strip()
        if (mode, gate) != ("quiet", "robust"):
            raise ValueError(f"{archive.name}: use a quiet reading with the robust gate")
    lines = ["| Cubes | Turning | Current | Clock | R1 ms (P / C) | R1 ratio, middle, full, low/high | "
             "R2 ms (P / C) | R2 ratio, middle, full, low/high |",
             "| ---: | --- | --- | --- | ---: | --- | ---: | --- |"]
    for n in SIZES:
        for mode in MODES:
            adapter, first_measures = qualified(first, n, mode)
            other, second_measures = qualified(second, n, mode)
            if adapter != other:
                raise ValueError(f"{n} {mode}: the two adapters differ")
            for key in sorted(first_measures.keys() & second_measures.keys()):
                path, clock = key
                left, right = first_measures[key], second_measures[key]
                if 9 * left.pair.median <= 10 * right.pair.median <= 11 * left.pair.median:
                    turn = "1%" if mode == "one-percent" else mode
                    lines.append(f"| {n:,} | {turn} | {path} | {METRICS[clock]} | {columns(left)} | {columns(right)} |")
    return "\n".join(lines)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("first", type=Path)
    parser.add_argument("second", type=Path)
    parser.add_argument("--check", action="store_true", help="compare the table with FRAMES.md")
    args = parser.parse_args()
    table = reading_table(args.first, args.second)
    if args.check:
        document = Path(__file__).with_name("FRAMES.md").read_text()
        recorded = document.partition("<!-- reading table -->\n")[2].partition("\n<!-- end reading table -->")[0]
        if table != recorded:
            parser.exit(1, "FRAMES.md differs from these readings; regenerate its table\n")
    else:
        print(table)
