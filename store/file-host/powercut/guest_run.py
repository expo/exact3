"""The Linux side of a recording and the isolated recovery mounts."""

from collections import Counter
import json
import os
from pathlib import Path
import random
import shutil
import sys
import tempfile

from linux import (
    GUEST, ROOT, SIZE, OPTIONS, MountRefusal, advance, command, data_disk, first_strict_sync,
    format_disk, inspect, loop, maintenance_trace, mark, mounted, output, raw_probe,
    recorder, snapshot, sparse, trace_window, write,
)
from replay import FUA, FLUSH, entries, prefix

LOG_SIZE = 1024 * 1024 * 1024
RECOVERY_SIZE = 64 * 1024 * 1024


def record_a(fs, work, seed, count, skip_sync=None, *, relaxed_control=False):
    base = work / "base.img"
    log = work / "writer.log"
    mount = work / "mount"
    mount.mkdir()
    schedule = {
        "writer_seed": seed, "commits": count, "fs": fs, "sync_seed_ordinal": skip_sync,
    }
    if relaxed_control:
        schedule["relaxed_control"] = True
    (work / "schedule.json").write_text(json.dumps(schedule) + "\n")
    sparse(log, LOG_SIZE)
    sparse(base, SIZE)
    with loop(base) as disk:
        format_disk(fs, disk)
    # Every replay starts from the same freshly formatted bytes.
    scratch = work / "writer.img"
    command("cp", "--sparse=always", base, scratch)
    with loop(scratch) as disk, recorder(disk, log) as mapped:
        mark(mapped, "r0")
        with mounted(fs, mapped, mount) as store:
            (work / "mounted-options").write_text(output("findmnt", "-n", "-o", "OPTIONS", store.parent) + "\n")
            write(store, seed, count, work / "writer.trace", mapped, skip_sync,
                  relaxed_control=relaxed_control)
            mark(mapped, "end-writer")
    scratch.unlink()


def check_view(fs, device, mount, ledger, records, recovery_marker=None, mutate=None, exercise=True):
    result = []
    try:
        with mounted(fs, device, mount) as store:
            if mutate:
                mutate(store)
            result = inspect(store, ledger, records)
            if recovery_marker:
                mark(recovery_marker, "checked")
            if exercise and any(line.startswith("STATE ") for line in result) and not any(
                line.split()[1] in ("damage", "reopen", "reader-disagreement", "host-epoch")
                for line in result if line.startswith("FINDING ")
            ):
                result += advance(store)
    except MountRefusal as error:
        result = ["FINDING mount " + " ".join(str(error).split())]
    return result


def cut_points(log, lines, seed):
    """Replay every durability boundary and sample outside those boundaries."""
    rng = random.Random(seed)
    marks = random.Random(seed ^ 1)
    records = 0
    strict = False
    ended = False
    for entry in entries(log, SIZE):
        if entry.label == "end-writer":
            if records != len(lines):
                raise ValueError("writer ended before all external records were marked")
            yield entry, records, "end"
            ended = True
            continue
        if entry.label == "dm-log-writes-end":
            if not ended:
                raise ValueError("dm-log-writes recording has no completed schedule mark")
            yield entry, records, "clean"
            return
        if entry.label and entry.label.startswith("r"):
            number = int(entry.label[1:])
            if number == 0 and entry.index == 1:
                yield entry, 0, "start"
                continue
            if number != records + 1 or number > len(lines):
                raise ValueError("missing, out-of-order or unrecorded ledger mark")
            records = number
            fields = lines[records - 1].split()
            if fields[0] == "S":
                strict = fields[2] == "S"
            if fields[0] in ("o", "d") or (fields[0] == "A" and strict):
                yield entry, records, "receipt"
                continue
            if number == 1 or marks.randrange(32) == 0:
                yield entry, records, "between"
                continue
        kind = "boundary" if entry.boundary else "between" if entry.length and rng.randrange(32) == 0 else None
        yield entry, records, kind
    raise ValueError("dm-log-writes recording has no completed schedule mark")


def second_point(log, seed):
    """One sampled prefix per recovery with recorded writes before inspection."""
    rng = random.Random(seed)
    chosen = None
    writes = 0
    for entry in entries(log, SIZE):
        if entry.label == "checked":
            return chosen
        if entry.length:
            writes += 1
            if rng.randrange(writes) == 0:
                chosen = entry
    return None


def apply_until(log, disk, terminal=None):
    fd = os.open(disk, os.O_RDWR)
    try:
        for entry in entries(log, SIZE):
            entry.apply(fd)
            if terminal is not None and entry.index == terminal.index:
                os.fsync(fd)
                return
        if terminal is None:
            os.fsync(fd)
            return
    finally:
        os.close(fd)
    raise ValueError("cut is beyond the end of the recording")


def finding_key(line):
    return line.split()[1]


def save_a(work, entry, records, result, recovery=None):
    for finding in (line for line in result if line.startswith("FINDING ")):
        key = finding_key(finding)
        destination = work / f"finding-{key}{'-recovery' if recovery else ''}"
        if destination.exists():
            continue
        destination.mkdir()
        prefix(work / "writer.log", entry, destination / "prefix.log")
        if recovery:
            prefix(work / "recovery.log", recovery, destination / "recovery.log")
        lines = (work / "ledger").read_text().splitlines(keepends=True)
        (destination / "ledger").write_text("".join(lines[:records]))
        (destination / "finding").write_text(f"entry {entry.index}, records {records}\n{finding}\n")
        (destination / "operations").write_text(trace_window(work / "writer.trace", records, records + 1))


def observe_a(work, entry, records, result, recovery=None):
    with (work / "cuts.jsonl").open("a") as observations:
        observations.write(json.dumps({
            "entry": entry.index, "records": records, "result": result,
            "recovery": recovery.index if recovery else None,
        }) + "\n")


def read_a(fs, work, seed, skip_sync="0", store="file"):
    mount = work / "mount"
    ledger = work / "ledger"
    log = work / "writer.log"
    lines = ledger.read_text().splitlines()
    (work / "sampling-seed").write_text(f"{seed}\n")
    totals = Counter()
    skip_sync = int(skip_sync)
    if skip_sync:
        index, injected = first_strict_sync(work / "writer.trace", lines)
        if index != skip_sync or "INJECTED" not in injected:
            raise RuntimeError(f"skip-sync seed did not hit the first strict sync: {injected}")
        (work / "seed-sync").write_text(injected + "\n")
    if store != "sqlite":
        flushes, merges, _ = maintenance_trace(work / "writer.trace", lines)
        totals["store_flushes"] = flushes
        totals["store_merges"] = merges
        if len(lines) >= 4000 and min(flushes, merges) < 3:
            raise RuntimeError(f"long schedule must exercise at least three store flushes and merges: {flushes}, {merges}")
    with tempfile.TemporaryDirectory(prefix="exact-powercut-", dir="/dev/shm") as temporary:
        temporary = Path(temporary)
        cursor, cowfile, recovery_file = (temporary / name for name in ("cursor", "cow", "recover"))
        command("cp", "--sparse=always", work / "base.img", cursor)
        sparse(cowfile, SIZE + 8 * 1024 * 1024)
        sparse(recovery_file, RECOVERY_SIZE)
        # The last recovery log stays available while a finding is copied.
        (work / "recovery.log").symlink_to(recovery_file)
        try:
            with loop(cursor) as disk, loop(cowfile) as cow, open(disk, "r+b", buffering=0) as stream:
                for entry, records, kind in cut_points(log, lines, seed):
                    entry.apply(stream.fileno())
                    if kind is None:
                        continue
                    os.fsync(stream.fileno())
                    if kind == "clean":
                        with snapshot(disk, cow) as image:
                            result = check_view(fs, image, mount, ledger, records)
                        findings = [finding_key(line) for line in result if line.startswith("FINDING ")]
                        if (findings and store != "sqlite") or (not findings and "ADVANCED" not in result):
                            raise RuntimeError(f"clean device replay failed: {result}")
                        if store == "sqlite":
                            observe_a(work, entry, records, result)
                            totals.update(findings)
                            save_a(work, entry, records, result)
                        totals["clean"] += 1
                        break
                    totals["cuts"] += 1
                    totals[kind] += 1
                    totals["flush"] += bool(entry.flags & FLUSH)
                    totals["fua"] += bool(entry.flags & FUA)
                    with snapshot(disk, cow) as image, recorder(image, recovery_file) as recorded:
                        mark(recorded, "start")
                        result = check_view(fs, recorded, mount, ledger, records, recorded)
                    if store == "sqlite":
                        observe_a(work, entry, records, result)
                    save_a(work, entry, records, result)
                    totals.update(finding_key(line) for line in result if line.startswith("FINDING "))
                    totals["advanced"] += ("ADVANCED" in result)
                    recovery = second_point(recovery_file, seed ^ entry.index)
                    if recovery is None:
                        continue
                    totals["recovery_cuts"] += 1
                    with snapshot(disk, cow) as image:
                        apply_until(recovery_file, image, recovery)
                        result = check_view(fs, image, mount, ledger, records)
                    if store == "sqlite":
                        observe_a(work, entry, records, result, recovery)
                    save_a(work, entry, records, result, recovery)
                    totals.update(finding_key(line) for line in result if line.startswith("FINDING "))
                    totals["advanced"] += ("ADVANCED" in result)
        finally:
            (work / "recovery.log").unlink()
    if not all(totals[kind] for kind in ("boundary", "between", "recovery_cuts")) or totals["clean"] != 1:
        raise RuntimeError(f"under-covered replay: {dict(totals)}")
    print(json.dumps(totals, sort_keys=True))


def omit_file(store, number, seed):
    path = store / str(number)
    if seed == "directory":
        with path.open("rb") as file:
            os.fsync(file.fileno())
        path.rename(store / f".unsynced-{number}")
    else:
        path.unlink()
    fd = os.open(store, os.O_RDONLY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)


def file_seeds(fs, work, seed):
    mount, log, ledger = (work / name for name in ("mount", "writer.log", "ledger"))
    lines = ledger.read_text().splitlines()
    trace = work / "writer.trace"
    index, _ = first_strict_sync(trace, lines)
    _, _, retirement = maintenance_trace(trace, lines)
    retired = {number for group in retirement.values() for number, kind in group if kind == "log"}
    results = {}
    with tempfile.TemporaryDirectory(prefix="exact-powercut-", dir="/dev/shm") as temporary:
        cursor, cowfile = (Path(temporary) / name for name in ("cursor", "cow"))
        command("cp", "--sparse=always", work / "base.img", cursor)
        sparse(cowfile, SIZE + 8 * 1024 * 1024)
        with loop(cursor) as disk, loop(cowfile) as cow, open(disk, "r+b", buffering=0) as stream:
            for entry, records, kind in cut_points(log, lines, seed):
                entry.apply(stream.fileno())
                if records < 4 or kind not in ("receipt", "boundary"):
                    continue
                os.fsync(stream.fileno())
                with snapshot(disk, cow) as image, mounted(fs, image, mount) as store:
                    logs = list(map(int, output(GUEST, "live-logs", store).split()))
                if not logs:
                    continue
                if "directory" not in results:
                    variant = "directory"
                elif "retired" not in results and len(logs) == 2 and logs[0] in retired:
                    variant = "retired"
                else:
                    continue
                with snapshot(disk, cow) as image:
                    control = check_view(fs, image, mount, ledger, records, exercise=False)
                with snapshot(disk, cow) as image:
                    changed = check_view(
                        fs, image, mount, ledger, records,
                        mutate=lambda path: omit_file(path, logs[0], variant), exercise=False,
                    )
                rejected = [line for line in changed if line.startswith("FINDING damage reader=CannotRecover(Missing)")]
                if any(line.startswith("FINDING ") for line in control) or len(rejected) != 1:
                    raise RuntimeError(f"{variant} seed control={control} seeded={changed}")
                destination = work / f"seed-{variant}"
                destination.mkdir()
                prefix(log, entry, destination / "prefix.log")
                (destination / "ledger").write_text("\n".join(lines[:records]) + "\n")
                (destination / "operations").write_text(trace_window(trace, records, records + 1))
                details = {"seed": variant, "number": logs[0], "entry": entry.index, "refusal": rejected[0]}
                (destination / "seed.json").write_text(json.dumps(details) + "\n")
                results[variant] = details
                if len(results) == 2:
                    break
    if len(results) != 2:
        raise RuntimeError(f"missing file seed target: observed {list(results)}")
    print(json.dumps({"strict_sync": index, **results}, sort_keys=True))


def reproduce(fs, work, case=None):
    if case is not None and (Path(case).name != case or case in (".", "..")):
        raise ValueError("use one saved case from the archive")
    case = work if case is None else work / case
    ledger = case / "ledger"
    records = len(ledger.read_text().splitlines())
    mount = work / "mount"
    mount.mkdir(exist_ok=True)
    data = case / "cut.img"
    with tempfile.TemporaryDirectory(prefix="exact-powercut-", dir="/dev/shm") as temporary:
        cowfile = Path(temporary) / "cow"
        sparse(cowfile, SIZE + 8 * 1024 * 1024)
        if not data.exists():
            data = Path(temporary) / "cursor"
            command("cp", "--sparse=always", work / "base.img", data)
            with loop(data) as disk:
                log = case / "prefix.log"
                apply_until(log, disk)
        with loop(data) as disk, loop(cowfile) as cow, snapshot(disk, cow) as image:
            recovery = case / "recovery.log"
            if recovery.exists():
                apply_until(recovery, image)
            seed = case / "seed.json"
            mutation = None
            if seed.exists():
                details = json.loads(seed.read_text())
                mutation = lambda path: omit_file(path, details["number"], details["seed"])
            result = check_view(fs, image, mount, ledger, records, mutate=mutation)
        print("\n".join(result))



def record_b(fs, work, seed, count):
    mount = work / "mount"
    mount.mkdir(exist_ok=True)
    disk = data_disk()
    format_disk(fs, disk)
    with mounted(fs, disk, mount) as store:
        write(store, seed, count, work / "writer.trace", forward=True)


def read_b(fs, work):
    mount = work / "mount"
    ledger = work / "ledger"
    records = len(ledger.read_text().splitlines())
    disk = data_disk()
    with tempfile.TemporaryDirectory(prefix="exact-powercut-", dir="/dev/shm") as temporary:
        cowfile = Path(temporary) / "cow"
        sparse(cowfile, SIZE + 8 * 1024 * 1024)
        with loop(cowfile) as cow, snapshot(disk, cow) as image:
            result = check_view(fs, image, mount, ledger, records)
        if any(line.startswith("FINDING ") for line in result):
            command("dd", f"if={disk}", f"of={work / 'cut.img'}", "bs=4M", "conv=sparse", "status=none")
    print("\n".join(result))


def provision():
    for mod in ("dm-log-writes", "dm-snapshot", "f2fs"):
        command("modprobe", mod)
    for tool in ("mkfs.ext4", "mkfs.f2fs", "dmsetup", "strace"):
        if not shutil.which(tool):
            raise RuntimeError(f"install the guest distribution package for {tool}")
    print(data_disk())


def main():
    action, *args = sys.argv[1:]
    if action == "provision":
        provision()
    elif action == "probe-write":
        print(f"PROBE {raw_probe(True)}", flush=True)
        sys.stdin.readline()
    elif action == "probe-read":
        print(json.dumps(raw_probe(False)))
    else:
        fs, name, *parameters = args
        if fs not in OPTIONS or Path(name).name != name or name in (".", ".."):
            raise ValueError("expected filesystem and local run name")
        work = ROOT / name
        work.mkdir(exist_ok=True)
        if action in ("record-a", "record-a-relaxed"):
            record_a(fs, work, *map(int, parameters), relaxed_control=action == "record-a-relaxed")
        elif action == "read-a":
            seed, *options = parameters
            read_a(fs, work, int(seed), *options)
        elif action == "seed-files":
            file_seeds(fs, work, *map(int, parameters))
        elif action == "reproduce":
            reproduce(fs, work, *parameters)
        elif action == "record-b":
            record_b(fs, work, *map(int, parameters))
        elif action == "read-b":
            read_b(fs, work)
        else:
            raise ValueError(f"unknown action {action}")


if __name__ == "__main__":
    main()
