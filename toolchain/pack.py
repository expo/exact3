#!/usr/bin/env python3
"""Pack a clean local commit into a core and hash-pinned optional parts."""
import fcntl
import hashlib
import json
import os
from pathlib import Path
import platform
import posixpath
import re
import shutil
import subprocess
import sys
import tempfile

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

OTOOL_VERSIONS = re.compile(r" \(compatibility version [^()]*\)$")

def darwin_libraries(path, output):
    """The install names `otool -L` lists, each kept byte for byte between its tab and version suffix."""
    raw = output[:-1] if output.endswith("\n") else output
    lines = raw.split("\n") if raw else []
    if not lines or "\r" in lines[0] or not lines[0].endswith(":"):
        raise SystemExit(
            f"toolchain.binary-linkage: unexpected otool output for {path}; "
            "verify the Mach-O binary with /usr/bin/otool -L and rebuild cleanly"
        )
    libraries = []
    for line in lines[1:]:
        if not line.startswith("\t") or "\r" in line or not OTOOL_VERSIONS.search(line[1:]):
            raise SystemExit(
                f"toolchain.binary-linkage: unexpected otool line {line!r} for {path}; "
                "verify the Mach-O binary with /usr/bin/otool -L and rebuild cleanly"
            )
        name = OTOOL_VERSIONS.sub("", line[1:])
        if not name:
            raise SystemExit(
                f"toolchain.binary-linkage: unexpected otool line {line!r} for {path}; "
                "verify the Mach-O binary with /usr/bin/otool -L and rebuild cleanly"
            )
        libraries.append(name)
    if not libraries:
        raise SystemExit(
            f"toolchain.binary-linkage: {path} reported no Mach-O library dependencies; "
            "verify the binary with /usr/bin/otool -L and rebuild cleanly"
        )
    return libraries

def check_darwin_libraries(path, output):
    for library in darwin_libraries(path, output):
        normalized = posixpath.normpath(library)
        if ".." in Path(library).parts or not normalized.startswith(
            ("/usr/lib/", "/System/Library/Frameworks/")
        ):
            raise SystemExit(
                f"toolchain.binary-linkage: {path} links non-system library {library!r}; "
                "rebuild without Homebrew or third-party dynamic libraries"
            )


def verify_darwin_binary(path, *, target_error=None):
    if not has_arm64_slice(path):
        raise SystemExit(
            target_error
            or f"toolchain.binary-target: {path} has no arm64 Mach-O slice; "
            "build or install an aarch64-apple-darwin binary"
        )
    lipo = subprocess.run(["/usr/bin/lipo", "-archs", str(path)], capture_output=True, text=True)
    archs = lipo.stdout.split() if lipo.returncode == 0 else []
    if not archs:
        raise SystemExit(
            f"toolchain.binary-target: lipo -archs failed for {path}: {lipo.stderr.strip()}; "
            "inspect the binary with /usr/bin/lipo -info and rebuild an aarch64-apple-darwin Mach-O"
        )
    if "arm64" not in archs:
        raise SystemExit(
            target_error
            or f"toolchain.binary-target: {path} has no arm64 Mach-O slice (lipo lists {' '.join(archs)}); "
            "build or install an aarch64-apple-darwin binary"
        )
    for arch in archs:
        otool = subprocess.run(
            ["/usr/bin/otool", "-arch", arch, "-L", str(path)],
            capture_output=True,
            text=True,
        )
        if otool.returncode != 0:
            raise SystemExit(
                f"toolchain.binary-linkage: otool -arch {arch} -L failed for {path}: {otool.stderr.strip()}; "
                "inspect the Mach-O slices with /usr/bin/otool -L and rebuild cleanly"
            )
        check_darwin_libraries(path, otool.stdout)
    signed = subprocess.run(
        ["/usr/bin/codesign", "--verify", "--strict", str(path)],
        capture_output=True,
        text=True,
    )
    if signed.returncode != 0:
        raise SystemExit(
            f"toolchain.binary-signature: {path} failed Mach-O code signature verification: "
            f"{signed.stderr.strip()}; re-sign or rebuild the binary on Apple Silicon"
        )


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

EXTERNAL_PARTS_ALLOWED = frozenset({
    "ios-host",
    "ios-dev-host",
    "ios-sim-host",
    "android-host",
    "debug-symbols",
})

def load_external_parts(external_dir, origin, core_dir):
    """Verify external cross-host part descriptors, copy their verified archives into
    `origin`, and embed compact `share/host-manifests/<part>.json` copies into `core_dir`
    (LLP 1242 D1)."""
    root = Path(external_dir)
    if not root.is_dir():
        raise SystemExit(f"toolchain.external-part-invalid: {root} is not a directory")
    parts, pins = {}, {}
    manifest_dir = core_dir / "share" / "host-manifests"
    for descriptor_path in sorted(root.glob("*.json")):
        try:
            desc = json.loads(descriptor_path.read_text())
            name = desc["name"]
            digest = desc["hash"]
            archive_bytes = desc["archive_bytes"]
            manifest = desc.get("manifest")
        except (OSError, ValueError, KeyError, TypeError) as error:
            raise SystemExit(
                f"toolchain.external-part-invalid: {descriptor_path.name}: {error}"
            )
        if name not in EXTERNAL_PARTS_ALLOWED or name in parts:
            raise SystemExit(
                f"toolchain.external-part-invalid: {descriptor_path.name}: unsupported or duplicate part {name!r}"
            )
        if not isinstance(digest, str) or not re.fullmatch("[0-9a-f]{64}", digest):
            raise SystemExit(
                f"toolchain.external-part-invalid: {descriptor_path.name}: invalid archive sha256"
            )
        if type(archive_bytes) is not int or archive_bytes < 1:
            raise SystemExit(
                f"toolchain.external-part-invalid: {descriptor_path.name}: invalid archive_bytes"
            )
        archive = root / f"{digest}.tar.gz"
        if archive.is_symlink() or not archive.is_file():
            raise SystemExit(
                f"toolchain.external-part-invalid: {descriptor_path.name}: missing archive {archive.name}"
            )
        blob = archive.read_bytes()
        if len(blob) != archive_bytes or hashlib.sha256(blob).hexdigest() != digest:
            raise SystemExit(
                f"toolchain.external-part-invalid: {descriptor_path.name}: archive bytes or sha256 mismatch"
            )
        destination = origin / f"{digest}.tar.gz"
        if not destination.exists():
            temporary = origin / f".{digest}.tar.gz.new"
            temporary.write_bytes(blob)
            temporary.replace(destination)
        else:
            existing = destination.read_bytes()
            if len(existing) != archive_bytes or hashlib.sha256(existing).hexdigest() != digest:
                raise SystemExit(
                    f"toolchain.external-part-invalid: origin archive {destination.name} differs from verified hash"
                )
        parts[name] = {"hash": digest, "archive_bytes": archive_bytes}
        pins[name] = {"sha256": digest, "archive_bytes": archive_bytes}
        if manifest is not None:
            if not isinstance(manifest, dict):
                raise SystemExit(
                    f"toolchain.external-part-invalid: {descriptor_path.name}: manifest must be a JSON object"
                )
            manifest_dir.mkdir(parents=True, exist_ok=True)
            (manifest_dir / f"{name}.json").write_text(
                json.dumps(manifest, sort_keys=True, indent=2) + "\n"
            )
    return parts, pins

def pack(origin, hourly=False, external_parts=None, version=None):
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
    # Each run verifies, runs and archives its own copies of the three binaries, so another
    # pack or build in this checkout cannot replace one between its check and its use.
    with tempfile.TemporaryDirectory(prefix="toolchain-stage-", dir=ROOT / BUILD_DIRECTORY) as stage:
        return pack_staged(
            origin,
            Path(stage),
            commit,
            core_target,
            executable,
            bootstrap,
            external_parts=external_parts,
            version=version,
        )

def pack_staged(origin, stage, commit, core_target, executable, built_bootstrap, external_parts=None, version=None):
    bootstrap = stage / "exact-bootstrap"
    shutil.copyfile(built_bootstrap, bootstrap)
    bootstrap.chmod(0o755)
    if core_target == "aarch64-apple-darwin":
        verify_darwin_binary(bootstrap)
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
    core, javascript, browser = [stage / name for name in ("core", "javascript", "browser")]
    for root in (core, javascript, browser):
        root.mkdir()
    (core / "bin").mkdir()
    packed_exact = core / "bin/exact"
    shutil.copyfile(executable, packed_exact)
    packed_exact.chmod(0o755)
    # Only the browser session driver runs JavaScript; static builds measure Brotli in process.
    bun = shutil.which("bun")
    if not bun:
        raise SystemExit("toolchain.bun-missing: install Bun before packing")
    (javascript / "bin").mkdir()
    packed_bun = javascript / "bin/bun"
    shutil.copyfile(bun, packed_bun)
    packed_bun.chmod(0o755)
    if core_target == "aarch64-apple-darwin":
        verify_darwin_binary(
            packed_bun,
            target_error=f"toolchain.bun-target: {bun} has no arm64 Mach-O slice; install arm64 Bun and put it on PATH",
        )
        verify_darwin_binary(packed_exact)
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
        args = [str(bootstrap), "pack", str(root), commit, target, str(origin), name, str(pins), "--verify-payload"]
        first = json.loads(subprocess.check_output(args, text=True))
        second = json.loads(subprocess.check_output(args, text=True))
        if first != second:
            raise SystemExit("toolchain.not-reproducible: two packs of the same prepared tree differ")
        return first
    parts = {name: component(root, name, {}) for name, root in (("javascript", javascript), ("browser", browser))}
    pins = {name: {"sha256": p["hash"], "archive_bytes": p["archive_bytes"]} for name, p in parts.items()}
    if external_parts is not None:
        ext_parts, ext_pins = load_external_parts(external_parts, origin, core)
        parts.update(ext_parts)
        pins.update(ext_pins)
    packed = component(core, "core", pins)
    packed.update(commit=commit, tree=command("git", "rev-parse", commit + "^{tree}"),
                  committed_at=int(command("git", "show", "-s", "--format=%ct", commit)),
                  target=target, bootstrap_bytes=bootstrap.stat().st_size, bootstrap_sha256=bootstrap_sha256, parts=parts,
                  reproducible=True, rust=command("rustc", "--version"), bun=command(str(packed_bun), "--version"))
    if version is not None:
        packed["version"] = version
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

def parse_cli(argv):
    hourly = False
    external_parts = os.environ.get("EXACT_TOOLCHAIN_EXTERNAL_PARTS") or None
    version = None
    positional = []
    i = 0
    while i < len(argv):
        arg = argv[i]
        if arg == "--hourly":
            hourly = True
            i += 1
        elif arg == "--external-parts":
            if i + 1 >= len(argv):
                raise SystemExit("Use pack.py LOCAL_ORIGIN_DIRECTORY [--external-parts DIR] [--version SEMVER] or --hourly [--external-parts DIR] [--version SEMVER]")
            external_parts = argv[i + 1]
            i += 2
        elif arg == "--version":
            if i + 1 >= len(argv):
                raise SystemExit("Use pack.py LOCAL_ORIGIN_DIRECTORY [--external-parts DIR] [--version SEMVER] or --hourly [--external-parts DIR] [--version SEMVER]")
            version = argv[i + 1]
            if not re.fullmatch(r"(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?", version):
                raise SystemExit(f"toolchain.version-invalid: {version!r} is not a valid SemVer label")
            i += 2
        else:
            positional.append(arg)
            i += 1
    if hourly and positional:
        raise SystemExit("Use pack.py LOCAL_ORIGIN_DIRECTORY [--external-parts DIR] [--version SEMVER] or --hourly [--external-parts DIR] [--version SEMVER]")
    if not hourly and len(positional) != 1:
        raise SystemExit("Use pack.py LOCAL_ORIGIN_DIRECTORY [--external-parts DIR] [--version SEMVER] or --hourly [--external-parts DIR] [--version SEMVER]")
    selected = os.environ.get("EXACT_TOOLCHAIN_PACK_ORIGIN") if hourly else positional[0]
    return hourly, selected, external_parts, version

def main():
    hourly, selected, external_parts, version = parse_cli(sys.argv[1:])
    if not selected:
        raise SystemExit("toolchain.origin-missing: set EXACT_TOOLCHAIN_PACK_ORIGIN under your home directory")
    origin = Path(selected).resolve()
    if not origin.is_relative_to(Path.home().resolve()):
        raise SystemExit("toolchain.origin-invalid: keep the local origin under your home directory")
    try:
        # Local staging retention only; published origins keep objects per LLP 1172.025.001.
        keep = int(os.environ.get("EXACT_TOOLCHAIN_KEEP", "3"))
        if keep < 1:
            raise ValueError()
    except ValueError:
        raise SystemExit("toolchain.retention-invalid: set EXACT_TOOLCHAIN_KEEP to a positive integer")
    origin.mkdir(parents=True, exist_ok=True)
    with (origin / ".pack.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        packed = pack(origin, hourly, external_parts=external_parts, version=version)
        retain(origin, keep)
    print(json.dumps(packed, indent=2))

if __name__ == "__main__":
    main()
