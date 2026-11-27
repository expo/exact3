"""LLP 1187 §3. Build and execute the fixtures and retain the unstripped link maps."""
from collections import Counter
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

FIXTURES = Path(__file__).resolve().parent
GPU = FIXTURES.parent
ORACLE = ("wgpu", "wgpu_core", "wgpu_hal", "wgpu_types", "naga")


def text_bytes(binary, link_map):
    # Restrict the last delta to the end of __text. Generic arguments never own a symbol.
    section = re.search(r"^(0x\w+)\s+(0x\w+)\s+__TEXT\s+__text$", link_map, re.M)
    start, size = (int(x, 16) for x in section.groups())
    end = start + size
    nm = subprocess.check_output(
        ["xcrun", "nm", "-n", "-C", "--defined-only", "-s", "__TEXT", "__text", binary],
        text=True,
    )
    symbols = []
    for line in nm.splitlines():
        address, kind, name = line.split(maxsplit=2)
        address = int(address, 16)
        if start <= address < end and kind in ("t", "T"):
            symbols.append((address, name))
    counts = Counter()
    for (address, name), (following, _) in zip(symbols, symbols[1:] + [(end, "")]):
        own = re.match(r"<?(\w+)::", name)
        if own:
            counts[own[1]] += following - address
    return counts


def reading(package, dest):
    target = GPU / "target"
    example = f"matched_{package}"
    mapfile = dest / f"{example}.map"
    subprocess.run(
        ["cargo", "rustc", "--manifest-path", GPU / package / "Cargo.toml", "--target-dir", target, "--release", "--example", example, "--",
         "-C", f"link-arg=-Wl,-map,{mapfile}"], check=True,
    )
    binary = target / "release/examples" / example
    shader = dest / ("painter.metallib" if package == "painter" else "quads.metallib")
    resources = [] if package == "wgpu" else [
        shader, shader.with_suffix(".compiler"), shader.with_suffix(".manifest-sha256"),
    ]
    binary = Path(shutil.copy2(binary, dest / (example + ".unstripped")))
    stripped = dest / example
    subprocess.run(["xcrun", "strip", "-o", stripped, binary], check=True)
    subprocess.run([stripped, dest], check=True)
    link_map = mapfile.read_text(errors="surrogateescape")
    counts = text_bytes(binary, link_map)
    objects = link_map.split("# Object files:\n")[1].split("# Sections:")[0]
    linked = [line for line in objects.splitlines()
              if re.search(r"/lib(" + "|".join(ORACLE) + r")-[\da-f]+\.rlib\(", line)]
    object_ids = {int(re.match(r"\[\s*(\d+)\]", line)[1]) for line in linked}
    live = link_map.split("# Symbols:\n")[1].split("# Dead Stripped Symbols:")[0]
    linked_bytes = sum(int(size, 16) for size, obj in
                       re.findall(r"^0x\w+\s+(0x\w+)\s+\[\s*(\d+)\]", live, re.M)
                       if int(obj) in object_ids)
    if package != "wgpu":
        assert not linked and linked_bytes == 0, linked
        assert not any(counts[c] for c in ORACLE)
    else:
        assert linked_bytes > 0 and all(counts[c] > 0 for c in ORACLE)
    names = ORACLE if package == "wgpu" else ("exact_gpu_" + package,)
    print(example, "own text", {c: counts[c] for c in names}, "stripped", stripped.stat().st_size,
          "external shader input", sum(p.stat().st_size for p in resources), "oracle objects", len(linked),
          "live bytes from oracle objects", linked_bytes)


if __name__ == "__main__":
    parent = GPU / "target/admission"
    parent.mkdir(parents=True, exist_ok=True)
    destination = Path(tempfile.mkdtemp(dir=parent))
    print("Link maps and stripped executables:", destination, flush=True)
    subprocess.run(
        ["cargo", "run", "--manifest-path", GPU / "Cargo.toml", "--release",
         "-p", "exact-gpu-painter", "--example", "bake_measurements", "--", destination],
        check=True,
    )
    for package in ("metal", "wgpu", "painter"):
        reading(package, destination)
    a, b = (destination / f"{shader}.metallib" for shader in ("quads", "painter"))
    left, right = a.read_bytes(), b.read_bytes()
    assert left != right, "the swap needs two distinct baked libraries"
    try:
        a.write_bytes(right)
        b.write_bytes(left)
        mismatches = []
        for example in ("matched_metal", "matched_painter"):
            bad = subprocess.run([destination / example, destination], capture_output=True)
            if bad.returncode == 0 or b"Metal manifest SHA-256 mismatch" not in bad.stderr:
                mismatches.append(f"{example}: {bad.returncode} {bad.stderr.decode(errors='replace')}")
            else:
                print(example, "refused swapped library: Metal manifest SHA-256 mismatch")
        assert not mismatches, "\n".join(mismatches)
    finally:
        a.write_bytes(left)
        b.write_bytes(right)
