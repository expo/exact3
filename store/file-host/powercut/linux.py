"""Guest filesystems, private mapper devices, the writer, and recovery."""

import contextlib
import os
import re
from pathlib import Path
import subprocess
import sys
import time

SIZE = 256 * 1024 * 1024
ROOT = Path("/var/tmp/exact3-data-powercut")
GUEST = ROOT / "exact-file-host-powercut"
OPTIONS = {
    "ext4": "discard,noatime,nosuid,nodev,noauto_da_alloc,data=ordered,user_xattr,barrier=1",
    "f2fs": "noatime,nosuid,nodev,discard,reserve_root=32768,resgid=1065,fsync_mode=nobarrier",
    "f2fs-barrier": "noatime,nosuid,nodev,discard,reserve_root=32768,resgid=1065,fsync_mode=posix",
}


def command(*args, **kwargs):
    return subprocess.run(args, text=True, check=True, **kwargs)


def output(*args):
    return command(*args, stdout=subprocess.PIPE).stdout.strip()


def sparse(path, size):
    with path.open("wb") as file:
        file.truncate(size)


@contextlib.contextmanager
def loop(path):
    device = output("losetup", "--find", "--show", path)
    try:
        yield device
    finally:
        command("losetup", "--detach", device)


@contextlib.contextmanager
def mapper(suffix, table):
    name = f"exact-powercut-{os.getpid()}-{suffix}"
    command("dmsetup", "create", name, "--table", table)
    try:
        yield "/dev/mapper/" + name
    finally:
        command("dmsetup", "remove", "--retry", name)


@contextlib.contextmanager
def recorder(device, image):
    with loop(image) as log:
        sectors = output("blockdev", "--getsz", device)
        with mapper("record", f"0 {sectors} log-writes {device} {log}") as mapped:
            yield mapped


@contextlib.contextmanager
def snapshot(device, cow):
    sectors = output("blockdev", "--getsz", device)
    with mapper("view", f"0 {sectors} snapshot {device} {cow} N 8") as mapped:
        yield mapped


def mark(device, name):
    command("dmsetup", "message", device.removeprefix("/dev/mapper/"), "0", "mark", name)


class MountRefusal(Exception):
    pass


@contextlib.contextmanager
def mounted(fs, device, at):
    result = subprocess.run(
        ["mount", "-t", fs.split("-")[0], "-o", OPTIONS[fs], device, at],
        text=True,
        stderr=subprocess.PIPE,
    )
    if result.returncode:
        raise MountRefusal(result.stderr.strip())
    try:
        yield at / "store"
    finally:
        command("umount", at)


def format_disk(fs, device):
    if fs == "ext4":
        command("mkfs.ext4", "-q", "-F", "-E", "lazy_itable_init=0,lazy_journal_init=0", device)
    else:
        command("mkfs.f2fs", "-q", "-f", device)


def data_disk():
    disks = output("lsblk", "-bdnp", "-o", "NAME,SIZE,TYPE").splitlines()
    choices = [line.split()[0] for line in disks if line.split()[1:] == [str(SIZE), "disk"]]
    if len(choices) != 1:
        raise RuntimeError("attach the sole 256 MiB raw data disk to the dedicated guest")
    if output("lsblk", "-nr", "-o", "TYPE", choices[0]) != "disk":
        raise RuntimeError("refusing to format the data disk with child partitions")
    if output("lsblk", "-nr", "-o", "MOUNTPOINTS", choices[0]):
        raise RuntimeError("refusing to use the mounted data disk")
    return choices[0]


def write(path, seed, count, trace, marker=None, skip_sync=None, forward=False, *,
          relaxed_control=False):
    args = [
        "strace", "-ttt", "-y", "-s", "16", "-o", "/dev/stderr" if forward else trace,
        "-e", "trace=openat,pwrite64,fsync,fdatasync,unlink,unlinkat,ftruncate,rename,renameat",
    ]
    if skip_sync is not None:
        args += ["-e", f"inject=fsync:retval=0:when={skip_sync}"]
    mode = "write-relaxed" if relaxed_control else "write"
    args += [GUEST, mode, path, str(seed), str(count)]
    with trace.with_suffix(".marks").open("w", buffering=1) as times:
        with subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as child:
            for index, line in enumerate(child.stdout, 1):
                print(line, end="", flush=True)
                if sys.stdin.readline() != "ok\n":
                    child.stdin.close()
                    raise RuntimeError("external recording did not confirm the writer's record")
                stamp = f"{index} {time.time_ns()}"
                times.write(stamp + "\n")
                if forward:
                    print("MARK " + stamp, file=sys.stderr, flush=True)
                if marker:
                    mark(marker, f"r{index}")
                child.stdin.write("ok\n")
                child.stdin.flush()
            if child.wait():
                raise RuntimeError("writer refused or exited before completing the schedule")


def inspect(path, ledger, records):
    return output(GUEST, "inspect", path, ledger, str(records)).splitlines()


def advance(path):
    result = subprocess.run([GUEST, "advance", path], text=True, capture_output=True)
    if result.returncode:
        return ["FINDING continuation " + " ".join(result.stderr.split())]
    if result.stdout.strip() != "ADVANCED":
        raise RuntimeError("guest did not confirm a new commit and settled maintenance")
    return ["ADVANCED"]


def trace_window(trace, before, after):
    if not trace.exists():
        return ""
    times = mark_times(trace)
    prior = max((index for index in times if index <= before), default=None)
    later = min((index for index in times if index >= after), default=None)
    lower = times.get(prior, 0)
    upper = times.get(later, lower)
    around = []
    for line in trace.read_text().splitlines():
        if "/store/" not in line:
            continue
        stamp = line.split(" ", 1)[0]
        clock = trace_clock(stamp)
        distance = max(lower - clock, clock - upper, 0)
        around.append((distance, abs(clock - (lower + upper) // 2), clock, line))
    nearest = sorted(around)[:10]
    return "\n".join(item[3] for item in sorted(nearest, key=lambda item: item[2])) + "\n"


def mark_times(trace):
    return {int(index): int(stamp) for index, stamp in (
        line.split() for line in trace.with_suffix(".marks").read_text().splitlines()
    )}


def trace_clock(stamp):
    seconds, _, fraction = stamp.partition(".")
    return int(seconds) * 10**9 + int(fraction.ljust(9, "0"))


def first_strict_sync(trace, ledger):
    starts = [i for i, line in enumerate(ledger, 1) if line.startswith("S 1 S ")]
    if len(starts) != 1 or ledger[starts[0]] != "A 1":
        raise ValueError("the first strict submission and acknowledgement must be adjacent")
    marks = mark_times(trace)
    first = starts[0]
    calls = [line for line in trace.read_text().splitlines() if " fsync(" in line]
    selected = [(i, call) for i, call in enumerate(calls, 1)
                if marks[first] <= trace_clock(call.split()[0]) <= marks[first + 1]]
    if len(selected) != 1 or "/store/" not in selected[0][1]:
        raise ValueError("the first strict commit must have exactly one numbered-file sync")
    return selected[0]


def maintenance_trace(trace, ledger):
    marks = mark_times(trace)
    destroying = [(marks[i], marks[i + 1]) for i, line in enumerate(ledger, 1) if line == "D"]
    numbered = {}
    retirement = {}
    publication = None
    new_run = False
    run_publication = None
    for line in trace.read_text().splitlines():
        stamp, _, call = line.partition(" ")
        if not stamp[:1].isdigit():
            continue
        clock = trace_clock(stamp)
        if any(start <= clock <= end for start, end in destroying):
            continue
        if re.search(r'rename(?:at)?\(.*"/[^"]*/store/[0-9a-f]{32}/r\d+"\) += 0', call):
            new_run = True
        if re.match(r"fdatasync\(\d+<[^>]+/store/[0-9a-f]{32}/0>\) += 0", call):
            run_publication = clock if new_run else None
            new_run = False
        retired = re.match(r'unlink(?:at)?\([^"]*"[^"]+/store/[0-9a-f]{32}/([rl])(\d+)(?:-\d+)?"[^)]*\) += 0', call)
        if run_publication and retired:
            kind, number = retired.groups()
            retirement.setdefault(run_publication, []).append((int(number), "log" if kind == "l" else "run"))
        header = re.match(r'pwrite64\(\d+<[^>]+/store/(\d+)>, "ExBS\\r\\n\\32\\0\\1\\0\\([23])', call)
        if header:
            number, kind = map(int, header.groups())
            numbered[number] = "log" if kind == 2 else "run"
        if re.match(r"fsync\(\d+<[^>]+/store/[01]>\) += 0", call):
            publication = clock
        removed = re.match(r'unlink(?:at)?\([^"]*"[^"]+/store/(\d+)"[^)]*\) += 0', call)
        if publication and removed:
            number = int(removed[1])
            if number in numbered:
                retirement.setdefault(publication, []).append((number, numbered[number]))
    flushes = sum(any(kind == "log" for _, kind in group) for group in retirement.values())
    merges = sum(sum(kind == "run" for _, kind in group) >= 2
                 and all(kind != "log" for _, kind in group) for group in retirement.values())
    return flushes, merges, retirement


def raw_probe(write):
    from mmap import mmap

    disk = data_disk()
    mount = ROOT / "probe"
    mount.mkdir(exist_ok=True)
    if not write:
        with mounted("ext4", disk, mount):
            image = (mount / "blocks").read_bytes()
            return [image[i * 4096:(i + 1) * 4096] == bytes([byte]) * 4096
                    for i, byte in enumerate(b"ABc")]

    format_disk("ext4", disk)
    # This mount is still live when the Mac cuts VZ.
    command("mount", "-t", "ext4", disk, mount)
    path = mount / "blocks"
    with path.open("wb") as file:
        file.write(bytes(3 * 4096))
        file.flush()
        os.fsync(file.fileno())
    fd = os.open(mount, os.O_RDONLY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)
    extent = output("filefrag", "-b4096", "-v", path).splitlines()
    first = next(line for line in extent if line.lstrip().startswith("0:"))
    fields = first.split(":")
    if fields[1].strip().split(".")[0] != "0" or int(fields[3].strip()) != 3:
        raise RuntimeError("probe needs one contiguous three-block extent")
    offset = int(fields[2].strip().split(".")[0]) * 4096
    fd = os.open(path, os.O_WRONLY)
    try:
        if os.pwrite(fd, b"A" * 4096, 0) != 4096:
            raise OSError("short synced probe write")
        os.fsync(fd)
        direct = os.open(path, os.O_WRONLY | os.O_DIRECT)
        try:
            with mmap(-1, 4096) as block:
                block[:] = b"c" * 4096
                if os.pwrite(direct, block, 2 * 4096) != 4096:
                    raise OSError("short direct probe write")
        finally:
            os.close(direct)
        if os.pwrite(fd, b"B" * 4096, 4096) != 4096:
            raise OSError("short unsynced probe write")
    finally:
        os.close(fd)
    return offset
