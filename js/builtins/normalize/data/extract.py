"""Keep the Unicode 18 fields used by canonical ordering and composition."""
import hashlib
from pathlib import Path
import sys


def pinned(name, sha256):
    data = (Path(sys.argv[1]) / name).read_bytes()
    if hashlib.sha256(data).hexdigest() != sha256:
        raise ValueError(f"{name}: expected Unicode 18.0.0 ({sha256})")
    return data.decode("utf-8").splitlines()


excluded = set()
for line in pinned(
    "DerivedNormalizationProps.txt",
    "98ac7f67d985fe781e317f6182e885e94cabb0c314769e6dd73e48b226931ccd",
):
    fields = line.partition("#")[0].split(";")
    if len(fields) < 2 or fields[1].strip() != "Full_Composition_Exclusion":
        continue
    bounds = fields[0].strip().split("..")
    excluded.update(range(int(bounds[0], 16), int(bounds[-1], 16) + 1))

with Path(sys.argv[2]).open("w", encoding="ascii", newline="\n") as dest:
    dest.write("# Unicode 18.0.0. See LICENSE.\n")
    for line in pinned(
        "UnicodeData.txt",
        "0736451de439ae7baf1425136617da495e09ee5afbe6e394374db7009ea08950",
    ):
        point, _, _, order, _, mapping, *_ = line.split(";")
        if order == "0" and not mapping:
            continue
        mode = "X" if int(point, 16) in excluded else "C"
        if mapping.startswith("<"):
            mode = "K"
            mapping = mapping.split(" ", 1)[1]
        dest.write(f"{point};{order};{mode};{mapping}\n")
