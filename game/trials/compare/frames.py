"""Run and report admitted offscreen cells. Each invocation owns a new readings directory."""
from collections import namedtuple
from contextlib import redirect_stdout
import hashlib
import io
import json
import math
import os
import platform
import statistics
import subprocess
import sys
import tempfile
from pathlib import Path

from frame_gate import Comparison, ELAPSED, METRICS, PATHS, PROCESS, QUOTED, cpu_agrees, precise

TICKS = range(101, 401)
SIZES = (1000, 8000, 64000)
MODES = ("all", "one-percent", "still")
TARGET = "1280 720 Rgba8Unorm 1"


def distribution(values):
    """Observed ranks nearest 25%, 50%, 75%, rounding ties up as the simulation trial does."""
    v = sorted(values)
    return tuple(v[(k * (len(v) - 1) + 2) // 4] for k in (1, 2, 3))


def sequence(rows):
    if [r[0] for r in rows] != list(TICKS):
        raise ValueError("need exactly ticks 101 through 400 in order")


SNAPSHOTS = (101, 400)
LIMITS = "Gate: camera, forward instance and triangle counts, submitted transforms and winding at two ticks, one frame’s coverage. Image equality, overdraw and timed-frame pixels are untested."
TIMING_LIMITS = (
    "CPU after submission is not counted. Elapsed includes the one-pixel copy and two different waits: "
    "the predecessor blocks in poll and the current poll uses a 50 microsecond sleep. "
    "These are offscreen measurements, not GPU time and not a displayed frame rate. "
    "At the predecessor's desktop default of four samples its direct path is not taken: "
    "it adds a multisampled target, a resolve and its output pass. That configuration is not measured here."
)


def geometry_agreement(n, a, b):
    def submitted(e):
        poses = {}
        for t, slot, *p in e["pose"]:
            key = (t, slot)
            if key in poses or t not in SNAPSHOTS or len(p) != 10:
                raise ValueError(f"duplicate or invalid submitted instance {key}")
            if (not all(map(math.isfinite, p)) or min(p[7:]) <= 0 or
                    abs(sum(q*q for q in p[3:7]) - 1) > 1e-4):
                raise ValueError(f"degenerate transform at {key}")
            if any(abs(scale-1) > 1e-4 for scale in p[7:]):
                raise ValueError(f"submitted cube scale differs from unit size at {key}")
            poses[key] = p
        if any(sum(t == tick for t, _ in poses) != n for tick in SNAPSHOTS):
            raise ValueError("missing instance in submitted transforms")
        for tick in SNAPSHOTS:
            faces = {}
            for t, *v in e["triangle"]:
                if t != tick:
                    continue
                if len(v) != 9 or any(abs(x) != 0.5 for x in v):
                    raise ValueError("cube vertices must be unit-box corners")
                a, b, c = v[:3], v[3:6], v[6:]
                u, w = [y-x for x,y in zip(a,b)], [y-x for x,y in zip(a,c)]
                normal = tuple(u[(i+1)%3]*w[(i+2)%3] - u[(i+2)%3]*w[(i+1)%3] for i in range(3))
                if sum(abs(x) for x in normal) != 1 or sum(x*y for x,y in zip(normal,a)) != 0.5:
                    raise ValueError(f"wrong cube winding at tick {tick}")
                faces.setdefault(normal, []).append({tuple(a),tuple(b),tuple(c)})
            def opposite_halves(pair):
                if len(pair) != 2 or len(pair[0] | pair[1]) != 4:
                    return False
                a, b = pair[0] & pair[1]
                return sum(x != y for x, y in zip(a,b)) == 2
            if len(faces) != 6 or not all(map(opposite_halves, faces.values())):
                raise ValueError(f"incomplete cube winding at tick {tick}")
        return poses

    left, right = submitted(a), submitted(b)
    if left.keys() != right.keys():
        raise ValueError("missing instance slot across engines")
    for key, p in left.items():
        q = right[key]
        sign = -1 if sum(x*y for x,y in zip(p[3:7], q[3:7])) < 0 else 1
        other = q[:3] + [v*sign for v in q[3:7]] + q[7:]
        if any(abs(x-y) > 1e-4 for x,y in zip(p,other)):
            raise ValueError(f"submitted transform differs at {key}: {p} / {q}")


def agreement(n, mode, a, b):
    if a["adapter"] != b["adapter"] or not a["adapter"].startswith("Metal "):
        raise ValueError(f"different or non-Metal adapters: {a['adapter']} / {b['adapter']}")
    moved = {"all": n, "one-percent": n // 100, "still": 0}[mode]
    for side, evidence in zip(("predecessor", "current"), (a, b)):
        if evidence["target"] != TARGET or evidence["moved"] != moved:
            raise ValueError(f"{side} target {evidence['target']}, moved {evidence['moved']}, expected {TARGET} and {moved}")
        if evidence["cell"] != f"{n} {mode}":
            raise ValueError(f"{side} measured the wrong cell")
        sequence(evidence["camera"])
        sequence(evidence["work"])
        for tick, submitted, visible, triangles, draws, _ in evidence["work"]:
            if (submitted, visible, triangles) != (n, n, 12 * n) or draws < 1:
                raise ValueError(f"{side} tick {tick} retained {submitted}, drew {visible} instances, {triangles} triangles in {draws} draws")
    for left, right in zip(a["camera"], b["camera"]):
        if (len(left) != 17 or len(right) != 17 or
                not all(abs(u - v) <= 1e-4 and max(abs(u), abs(v)) < 1
                        for u, v in zip(left[1:], right[1:]))):
            raise ValueError(f"camera projections differ or clip the grid at tick {left[0]}")
    geometry_agreement(n, a, b)
    low, high = sorted((a["pixels"], b["pixels"]))
    if low <= 0 or high > 1280 * 720 or high * 100 > low * 101:
        raise ValueError(f"non-clear pixels {a['pixels']} / {b['pixels']}, require positive counts within factor 1.01")


def samples(rows):
    sequence(rows)
    ticks, draws, process, elapsed, waits = zip(*(r[1:] for r in rows))
    if any(min(row[1:]) <= 0 or row[-1] >= row[-2] for row in rows):
        raise ValueError("need positive clocks with the wait inside tick-to-readback")
    return ticks, draws, [a+b for a,b in zip(ticks,draws)], process, elapsed, waits


def record(path):
    result = {k: [] for k in ("work", "sample", "camera", "pose", "triangle", "split")}
    with path.open() as lines:
        for line in lines:
            key, value = line.strip().split(" ", 1)
            if key in ("work", "sample", "split"):
                result[key].append(tuple(map(int, value.split())))
            elif key in ("camera", "pose", "triangle"):
                words = value.split()
                ids = 2 if key == "pose" else 1
                result[key].append((*map(int, words[:ids]), *map(float, words[ids:])))
            elif key in result:
                raise ValueError(f"duplicate {key} in {path.name}")
            else:
                result[key] = int(value) if key in ("moved", "pixels") else value
    return result


def load():
    return os.getloadavg()[0]


def invoke(binary, verb, n, mode, path, lighting):
    partial = path.with_suffix(".partial")
    cmd = [binary, verb, str(n), mode]
    if lighting != PATHS[0]:
        cmd.append(lighting)
    with partial.open("w") as out, path.with_suffix(".log").open("w") as err:
        subprocess.run(cmd, stdout=out, stderr=err, check=True)
    partial.replace(path)
    return record(path)


def spread(xs, divisor=1):
    x = [v / divisor for v in xs]
    return f"{statistics.median(x):.4f} [{min(x):.4f}, {max(x):.4f}]"


def order(group):
    paths = PATHS if group % 2 else PATHS[::-1]
    return [(p, repeat) for repeat in (False, True) for p in paths]


def qualification_label(reasons):
    return " / ".join("REFUSED" if r == "refused" else "UNQUALIFIED: " + r.replace("_", " ").upper()
                      for r in reasons) or "QUALIFIED"


def status(reasons):
    if "below_resolution" in reasons:
        return "below resolution"
    return "unqualified" if reasons else "qualified"


def verdict(reasons):
    if not reasons or reasons == ["below_resolution"]:
        return status(reasons)
    return "unqualified, " + " and ".join(r.replace("_", " ") for r in reasons)


def reading_sentence(adapter, result, comparison):
    n, path = result["cubes"], result["current"]
    machine = adapter.split(maxsplit=3)[-1]  # Backend, vendor ID, device ID, name.
    movement = {"all": "all turning", "one-percent": "the first 1% turning", "still": "none turning"}

    def quote(metric):
        measure = comparison.measures[metric]
        label = verdict(comparison.verdicts[metric])
        if measure.below:
            unit = " and ".join(spread(side, 1e6) for side in measure.primary)
            return f"{unit} ms ({label})"
        unit = " and ".join(f"{statistics.median(side)/1e6:.4f}" for side in measure.primary)
        return f"{unit} ms, current/predecessor {measure.pair.describe()} ({label})"

    clocks = result["caller_process_cpu"]
    clock_text = ("Caller and process CPU agreement is not established" if clocks == "not established"
                  else f"Caller and process CPU {clocks}")
    extra = " and, at 64,000, an occluder depth pass and a depth pyramid" if n == 64000 else ""
    current_draw = ("Current lit draws a sky into a float scene and converts it in one output pass; "
                    "both lit paths cull back faces." if path == "lit" else "Current unlit draws both faces.")
    groups = result["groups"]
    group_unit = "process group" if groups == 1 else "process groups"
    return (f"On {machine}, we compared predecessor lit against current {path} for {n:,} cubes, "
            f"{movement[result['movement']]}, offscreen at 1280×720 and one sample, "
            "with one tick per draw at phase one and the camera moving. "
            f"Measured over {groups} {group_unit}, median process CPU from the tick's start through "
            f"submission was {quote(PROCESS)}. Tick-to-readback elapsed was {quote(ELAPSED)}. {clock_text}. "
            f"The predecessor's frame includes three cull stages{extra}; it clears a background and writes "
            f"its target directly. {current_draw} {TIMING_LIMITS}")


Cell = namedtuple("Cell", "evidence split groups loads quartiles")


def collect_cell(directory, n, mode, binaries, quiet, gate):
    def read(lighting, verb, label):
        path = directory / f"{n}-{mode}-{label}-{lighting}.txt"
        if binaries:
            binary = binaries[0 if lighting == PATHS[0] else 1]
            r = invoke(binary, verb, n, mode, path, lighting)
        else:
            r = record(path)
        if (r["cell"], r["path"], r["target"]) != (f"{n} {mode}", lighting, TARGET):
            raise ValueError(f"{label} needs the requested scene, lighting and target")
        return r

    evidence = {p: read(p, "draw-probe", "probe") for p in PATHS}
    pred = evidence[PATHS[0]]
    for p in PATHS[1:]:
        agreement(n, mode, pred, evidence[p])
    split = read(PATHS[0], "draw-split", "attribution")
    if split["adapter"] != pred["adapter"]:
        raise ValueError("attribution adapter differs from probe")
    sequence(split["split"])
    if any(len(row) != 4 or min(row[1:]) < 0 for row in split["split"]):
        raise ValueError("need all three predecessor split clocks")
    groups, loads = [], []
    quartiles = {path: [] for path in PATHS}
    limit = 8 if quiet else 1
    if quiet and not binaries:
        # A previous rule may have stopped earlier. Requalify every recorded group.
        limit = max((j for j in range(1, limit + 1) if any(directory.glob(f"{n}-{mode}-{j}-*"))), default=1)
    for j in range(1, limit + 1):
        before = load()
        group = {}
        for path, repeat in order(j):
            r = read(path, "draw-samples", f"{j}-{'repeat' if repeat else 'primary'}")
            if r["adapter"] != pred["adapter"]:
                raise ValueError("timing adapter differs from probe")
            columns = samples(r["sample"])
            group[path,repeat] = tuple(statistics.median(v) for v in columns)
            if not repeat:
                quartiles[path].append([distribution(column) for column in columns])
        groups.append(group)
        loadfile = directory / f"{n}-{mode}-{j}-load.txt"
        if binaries:
            loadfile.write_text(f"{before:.2f}/{load():.2f}\n")
        loads.append(loadfile.read_text().strip())
        # FRAME_GROUPS=8 takes every group: a reading meant for use does not stop on its first success.
        if binaries and precise(groups, gate) and len(groups) >= int(os.environ.get("FRAME_GROUPS", 0)):
            break
    return Cell(evidence, split, groups, loads, quartiles)


def cell(directory, n, mode, binaries, quiet=False, gate="robust"):
    evidence, split, groups, loads, quartiles = collect_cell(directory, n, mode, binaries, quiet, gate)
    pred = evidence[PATHS[0]]
    workload = f"{n:,} cubes, {mode}, moving camera, offscreen 1280×720, one sample"
    if not quiet:
        stop = "Smoke stopped after one process group."
    elif precise(groups, gate):
        stop = f"Both comparisons met the observed-range and repeat rules over {len(groups)} process groups."
    elif len(groups) == 8:
        stop = "The workload reached the eight-group maximum."
    else:
        stop = f"The archive ends after {len(groups)} process groups."
    feed, frame, draw = [statistics.median(x)/1e6 for x in zip(*(r[1:] for r in split["split"]))]
    results = []
    for p in PATHS[1:]:
        comparison = Comparison(groups, p, gate)
        reasons = comparison.reasons
        clocks = cpu_agrees(groups, p, gate)
        measures = {name: dict(status=status(v), reasons=v)
                    for name, v in zip(METRICS, comparison.verdicts)}
        result = dict(cubes=n, movement=mode, current=p, groups=len(groups), measures=measures,
                      status="unqualified" if reasons else "qualified", reasons=reasons, caller_process_cpu=clocks)
        results.append(result)
        missing = [f"{METRICS[m]} ({verdict(comparison.verdicts[m])})"
                   for m in QUOTED if comparison.verdicts[m]]
        label = "UNQUALIFIED — " + ", ".join(missing) if missing else "QUALIFIED"
        print(f"\n### {label} | Predecessor lit against current {p} — {workload}\n")
        print(reading_sentence(pred["adapter"], result, comparison))
        print(f"\nPredecessor diagnostic caller CPU in ms: feed {feed:.4f}, frame {frame:.4f}, draw {draw:.4f}.")
        print(f"Scene admission passed on {pred['adapter']}.")
        for path in (PATHS[0],p):
            e = evidence[path]
            uploads = [r[5] for r in e["work"]]
            quantity = ("estimated bytes from dirty transform pages" if path == PATHS[0]
                        else "actual bytes written to buffers and textures")
            print(f"{path}: {n} instances, {12*n} forward triangles, {e['moved']} moved, "
                  f"{e['pixels']} covered pixels, {min(uploads)}–{max(uploads)} {quantity}, "
                  f"{sorted({r[4] for r in e['work']})} draws.")
        print("\nPath and unit | " + " | ".join(METRICS))
        print("---" + " | ---:" * len(METRICS))
        for side, name in enumerate(("Predecessor lit", f"Current {p}")):
            print(name + " ms | " + " | ".join(spread(m.primary[side], 1e6) for m in comparison.measures))
        for row, ratio in (("Current/predecessor ratio", lambda m: m.pair),
                           ("Predecessor lit repeat/primary", lambda m: m.repeats[0]),
                           (f"Current {p} repeat/primary", lambda m: m.repeats[1])):
            print(row + " | " + " | ".join("below resolution" if m.below else ratio(m).describe()
                                           for m in comparison.measures))
        print("Verdict | " + " | ".join(verdict(v) for v in comparison.verdicts))
        if gate == "strict":
            print("Own controls | " + " | ".join(verdict(m.reasons) for m in comparison.measures))
        print(f"\n{TIMING_LIMITS} {LIMITS}")
        print(f"\n{label} | Predecessor lit against current {p} — {workload}")
        print("Within-process frame quartiles (ms, Q1 / median / Q3), median across primary processes.\n")
        print(f"Clock | Predecessor lit ms | Current {p} ms\n--- | ---: | ---:")
        for i, metric in enumerate(METRICS):
            def triple(path):
                summaries = zip(*(q[i] for q in quartiles[path]))
                return "/".join(f"{statistics.median(values)/1e6:.4f}" for values in summaries)
            print(f"{metric} | {triple(PATHS[0])} | {triple(p)}")
        print(f"\n{TIMING_LIMITS} {LIMITS}")
        print(f"{stop} Loads before/after each group: {' '.join(loads)}.")
    return results


def report(directory, binaries=None):
    kind = (directory / "mode.txt").read_text().strip()
    if kind not in ("smoke", "quiet"):
        raise ValueError("choose smoke or quiet")
    saved_gate = directory / "gate.txt"
    gate = os.environ.get("FRAME_GATE")
    if gate is None:
        gate = saved_gate.read_text().strip() if not binaries and saved_gate.exists() else "robust"
    if gate not in ("robust", "strict"):
        raise ValueError("choose FRAME_GATE=robust or FRAME_GATE=strict")
    if binaries:
        saved_gate.write_text(gate + "\n")
    cells = []
    details = io.StringIO()
    with redirect_stdout(details):
        print((directory / "build.txt").read_text().strip())
        print("Clocks show the median [minimum, maximum] of primary process medians in ms, then paired ratios. "
              "Qualification describes the observed groups and can occur by chance. "
              "These ranges carry no confidence level. A smoke group cannot establish precision.")
        for n in SIZES:
            for mode in MODES:
                try:
                    cells.extend(cell(directory, n, mode, binaries, kind == "quiet", gate))
                except (ValueError, KeyError, OSError, subprocess.CalledProcessError) as error:
                    print(f"REFUSED | {n} {mode} | {error}")
                    for p in PATHS[1:]:
                        cells.append(dict(cubes=n, movement=mode, current=p, status="refused",
                                          reasons=["refused"], detail=str(error), caller_process_cpu="not established"))
    reasons = sorted({r for c in cells for r in c["reasons"]})
    title = f"{qualification_label(reasons)} | {kind.upper()} offscreen frame run ({gate} gate) in {directory.name}"
    output = title + "\n" + details.getvalue()
    if binaries:
        (directory / "report.txt").write_text(output)
        (directory / "qualification.json").write_text(json.dumps({"gate": gate, "cells": cells}, indent=2) + "\n")
    print(output, end="")
    return not reasons


if __name__ == "__main__":
    if len(sys.argv) == 2:
        sys.exit(not report(Path(sys.argv[1])))
    root, predecessor, current = sys.argv[1:]
    Path(root).mkdir(parents=True, exist_ok=True)
    out = Path(tempfile.mkdtemp(prefix="frames-", dir=root))
    print(out, file=sys.stderr, flush=True)
    (out / "mode.txt").write_text(os.environ.get("FRAME_RUN", "smoke") + "\n")
    revisions = []
    for binary, tree in ((predecessor, Path(os.environ["EXACT2"])), (current, Path(__file__).parent)):
        revision = subprocess.check_output(["git", "-C", tree, "rev-parse", "HEAD"], text=True).strip()
        revisions.append(f"Revision {revision} binary SHA256 {hashlib.sha256(Path(binary).read_bytes()).hexdigest()}")
    (out / "build.txt").write_text(f"macOS {platform.mac_ver()[0]}, {platform.machine()}\n"
                                  + "\n".join(revisions) + "\n")
    sys.exit(not report(out, (predecessor, current)))
