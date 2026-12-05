#!/usr/bin/env python3
"""Pack a clean local commit into a core and hash-pinned optional parts."""
import fcntl
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parent.parent
BUILD_DIRECTORY = "target"
BUILD_PROFILE = "release"

def command(*args):
    return subprocess.check_output(args, cwd=ROOT, text=True).strip()

def clean():
    if command("git", "status", "--porcelain"):
        raise SystemExit("toolchain.dirty-tree: commit the tree before packing it")

def build_targets():
    system, machine = platform.system(), platform.machine()
    if (system, machine) == ("Linux", "x86_64"):
        return "x86_64-unknown-linux-gnu", "x86_64-unknown-linux-musl"
    if (system, machine) == ("Darwin", "arm64"):
        return ("aarch64-apple-darwin",) * 2
    raise SystemExit(f"toolchain.unsupported-host: cannot pack on {system} {machine}")

def build_products(root, core_target, bootstrap_target):
    directory = root / BUILD_DIRECTORY
    return (directory / core_target / BUILD_PROFILE / "exact",
            directory / bootstrap_target / BUILD_PROFILE / "exact-bootstrap")

def has_arm64_slice(path):
    arm64 = 0x0100000C
    with path.open("rb") as file:
        magic = int.from_bytes(file.read(4), "big")
        if magic in (0xCFFAEDFE, 0xFEEDFACF):
            order = "little" if magic == 0xCFFAEDFE else "big"
            return int.from_bytes(file.read(4), order) == arm64
        if magic in (0xCAFEBABE, 0xBEBAFECA, 0xCAFEBABF, 0xBFBAFECA):
            order = "big" if magic in (0xCAFEBABE, 0xCAFEBABF) else "little"
            size = 20 if magic in (0xCAFEBABE, 0xBEBAFECA) else 32
            for _ in range(int.from_bytes(file.read(4), order)):
                arch = file.read(size)
                if len(arch) != size:
                    break
                if int.from_bytes(arch[:4], order) == arm64:
                    return True
    return False

def copy_browser(root, browser, tracked):
    pending = [root / name for name in (
        "session/web/helper.mjs", "tools/browser/app.schema.json", "plan/tables/format.json")]
    copied = set()
    while pending:
        path = pending.pop().resolve()
        if path in copied:
            continue
        name = path.relative_to(root).as_posix()
        if name not in tracked:
            raise SystemExit(f"toolchain.runtime-input: untracked dependency {name}")
        copied.add(path)
        destination = browser / name
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(path, destination)
        for spec in re.findall(r'''(?:from\s*|import\s*\(\s*|import\s*)['"]([^'"]+)['"]''', path.read_text()):
            if spec.startswith("."):
                dependency = (path.parent / spec).resolve()
                if not dependency.is_file():
                    raise SystemExit(f"toolchain.runtime-input: missing dependency {spec}")
                pending.append(dependency)

MOBILE_PART_NAMES = ("ios-arm64", "android-arm64", "web-runtime")

def sha256_file(path):
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(65536), b""):
            digest.update(chunk)
    return digest.hexdigest()

def stage_mobile_archives(stage, mobile_dir):
    staged = []
    if not mobile_dir:
        return staged
    root = Path(mobile_dir).resolve()
    if not root.is_dir():
        raise SystemExit(f"toolchain.mobile-dir-missing: {root} is not a directory")
    for name in MOBILE_PART_NAMES:
        source = root / name
        if not source.is_dir():
            continue
        dest = stage / name
        dest.mkdir(parents=True, exist_ok=True)
        files = {}
        for item in sorted(p for p in source.rglob("*") if p.is_file()):
            rel = item.relative_to(source).as_posix()
            if rel == "pack-manifest.json":
                continue
            target_file = dest / rel
            target_file.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(item, target_file)
            files[rel] = {"sha256": sha256_file(target_file), "bytes": target_file.stat().st_size}
        (dest / "pack-manifest.json").write_text(
            json.dumps({"part": name, "files": files}, indent=2, sort_keys=True) + "\n"
        )
        staged.append((name, dest))
    return staged

def pack(origin, hourly=False, mobile_dir=None):
    core_target, bootstrap_target = build_targets()
    executable, bootstrap = build_products(ROOT, core_target, bootstrap_target)
    build = ["cargo", "build", "--target-dir", str(ROOT / BUILD_DIRECTORY), "--locked", "--profile", BUILD_PROFILE]
    bootstrap_flags = ["--config", f'target.{bootstrap_target}.linker="rust-lld"'] if bootstrap_target != core_target else []
    clean()
    commit = command("git", "rev-parse", "HEAD")
    if hourly and commit != command("git", "rev-parse", "main"):
        raise SystemExit("toolchain.not-main: run the hourly pack on the integrated main tree")
    env = os.environ.copy()
    env.pop("CARGO_BUILD_TARGET", None)
    env.pop("CROSS_COMPILE", None)
    env.setdefault("CARGO_BUILD_JOBS", "48")
    subprocess.run([*build, "--target", core_target,
                    "-p", "exact-cli", "--bin", executable.name], cwd=ROOT, env=env, check=True)
    subprocess.run([*build, "--target", bootstrap_target, *bootstrap_flags,
                    "-p", "exact-toolchain", "--bin", bootstrap.name], cwd=ROOT, env=env, check=True)
    clean()
    if commit != command("git", "rev-parse", "HEAD"):
        raise SystemExit("toolchain.tree-moved: retry packing the committed tree")
    target = command(str(bootstrap), "target")
    old = records(origin)
    current = origin / "pack.json"
    try:
        targets = [row["target"] for _, row in old]
        if current.exists():
            targets.append(json.loads(current.read_text())["target"])
    except (OSError, ValueError, KeyError, TypeError) as error:
        raise SystemExit(f"toolchain.record-invalid: repair the origin's pack records: {error}")
    for existing in targets:
        if existing != target:
            raise SystemExit(f"toolchain.origin-target: origin holds {existing}, cannot pack {target}; use a separate origin")
    stage = ROOT / BUILD_DIRECTORY / "toolchain-stage"
    if stage.exists():
        shutil.rmtree(stage)
    core, javascript, browser = [stage / name for name in ("core", "javascript", "browser")]
    for root in (core, javascript, browser):
        root.mkdir(parents=True)
    (core / "bin").mkdir()
    shutil.copyfile(executable, core / "bin/exact")
    (core / "bin/exact").chmod(0o755)
    # Only the browser session driver runs JavaScript; static builds measure Brotli in process.
    bun = shutil.which("bun")
    if not bun:
        raise SystemExit("toolchain.bun-missing: install Bun before packing")
    (javascript / "bin").mkdir()
    packed_bun = javascript / "bin/bun"
    shutil.copyfile(bun, packed_bun)
    if core_target == "aarch64-apple-darwin" and not has_arm64_slice(packed_bun):
        raise SystemExit(f"toolchain.bun-target: {bun} has no arm64 Mach-O slice; install arm64 Bun and put it on PATH")
    packed_bun.chmod(0o755)
    copy_browser(ROOT, browser, set(command("git", "ls-files").splitlines()))
    for app in ("hello", "notes"):
        destination = core / "examples" / app
        destination.mkdir(parents=True)
        for path in sorted((ROOT / "apps" / app).iterdir()):
            if path.suffix in (".contract", ".json", ".forma"):
                shutil.copyfile(path, destination / path.name)
    (core / "docs").mkdir()
    shutil.copyfile(ROOT / "cli/REFERENCE.md", core / "docs/REFERENCE.md")
    installed_bootstrap = origin / "exact-bootstrap"
    shutil.copyfile(bootstrap, installed_bootstrap)
    installed_bootstrap.chmod(0o755)
    bootstrap_sha256 = hashlib.sha256(installed_bootstrap.read_bytes()).hexdigest()
    def component(root, name, parts):
        pins = stage / "parts.json"
        pins.write_text(json.dumps(parts))
        args = [str(bootstrap), "pack", str(root), commit, target, str(origin), name, str(pins)]
        first = json.loads(subprocess.check_output(args, text=True))
        second = json.loads(subprocess.check_output(args, text=True))
        if first != second:
            raise SystemExit("toolchain.not-reproducible: two packs of the same prepared tree differ")
        return first
    part_roots = [("javascript", javascript), ("browser", browser)]
    part_roots.extend(stage_mobile_archives(stage, mobile_dir or os.environ.get("EXACT_PACK_MOBILE_DIR")))
    parts = {name: component(root, name, {}) for name, root in part_roots}
    pins = {name: {"sha256": p["hash"], "archive_bytes": p["archive_bytes"]} for name, p in parts.items()}
    packed = component(core, "core", pins)
    packed.update(commit=commit, tree=command("git", "rev-parse", commit + "^{tree}"),
                  committed_at=int(command("git", "show", "-s", "--format=%ct", commit)),
                  target=target, bootstrap_bytes=bootstrap.stat().st_size, bootstrap_sha256=bootstrap_sha256, parts=parts,
                  reproducible=True, rust=command("rustc", "--version"), bun=command(bun, "--version"))
    packed["packed_sequence"] = max((r[1]["packed_sequence"] for r in old), default=0) + 1
    (origin / "commits").mkdir(exist_ok=True)
    record = origin / "commits" / f"{commit}.json"
    temporary = record.with_suffix(".new")
    temporary.write_text(json.dumps(packed, indent=2) + "\n")
    temporary.replace(record)
    temporary = origin / ".pack.json"
    temporary.write_text(json.dumps(packed, indent=2) + "\n")
    temporary.replace(origin / "pack.json")
    return packed

def records(origin):
    rows, errors = [], []
    for path in (origin / "commits").glob("*.json"):
        try:
            row = json.loads(path.read_text())
            hashes = [row["hash"], *(p["hash"] for p in row["parts"].values())]
            if row["commit"] != path.stem or not re.fullmatch("[0-9a-f]{40}", row["commit"]) or type(row["packed_sequence"]) is not int or row["packed_sequence"] < 1:
                raise ValueError("invalid commit or packing sequence")
            for digest in hashes:
                if not isinstance(digest, str) or not re.fullmatch("[0-9a-f]{64}", digest) or not (origin / (digest + ".tar.gz")).is_file():
                    raise ValueError("missing or invalid referenced archive")
            rows.append((path, row))
        except (OSError, ValueError, KeyError, TypeError) as error:
            errors.append(f"{path.name}: {error}")
    if errors:
        raise SystemExit("toolchain.record-invalid: " + "; ".join(errors) + "; repair the records and referenced archives before retaining")
    return sorted(rows, key=lambda r: (r[1]["packed_sequence"], r[0].name), reverse=True)

def retain(origin, keep):
    if type(keep) is not int or keep < 1:
        raise SystemExit("toolchain.retention-invalid: keep a positive number of packed commits")
    rows = records(origin)
    hashes = set()
    for _, row in rows[:keep]:
        hashes.add(row["hash"])
        hashes.update(p["hash"] for p in row["parts"].values())
    for path, _ in rows[keep:]:
        path.unlink()
    for path in origin.glob("*.tar.gz"):
        if path.name.removesuffix(".tar.gz") not in hashes:
            path.unlink()

def main():
    args = list(sys.argv[1:])
    mobile_dir = None
    if "--mobile-archives" in args:
        idx = args.index("--mobile-archives")
        if idx + 1 >= len(args):
            raise SystemExit("Use --mobile-archives DIRECTORY")
        mobile_dir = args[idx + 1]
        del args[idx:idx + 2]
    hourly = args == ["--hourly"]
    if not hourly and len(args) != 1:
        raise SystemExit("Use pack.py LOCAL_ORIGIN_DIRECTORY [--mobile-archives DIR] or --hourly with EXACT_TOOLCHAIN_PACK_ORIGIN")
    selected = os.environ.get("EXACT_TOOLCHAIN_PACK_ORIGIN") if hourly else args[0]
    if not selected:
        raise SystemExit("toolchain.origin-missing: set EXACT_TOOLCHAIN_PACK_ORIGIN under your home directory")
    origin = Path(selected).resolve()
    if not origin.is_relative_to(Path.home().resolve()):
        raise SystemExit("toolchain.origin-invalid: keep the local origin under your home directory")
    try:
        keep = int(os.environ.get("EXACT_TOOLCHAIN_KEEP", "3"))
        if keep < 1:
            raise ValueError()
    except ValueError:
        raise SystemExit("toolchain.retention-invalid: set EXACT_TOOLCHAIN_KEEP to a positive integer")
    origin.mkdir(parents=True, exist_ok=True)
    with (origin / ".pack.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        packed = pack(origin, hourly, mobile_dir=mobile_dir)
        retain(origin, keep)
    print(json.dumps(packed, indent=2))

if __name__ == "__main__":
    main()
