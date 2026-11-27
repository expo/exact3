#!/usr/bin/env python3
"""Generate the immutable Unicode property tables for LLP 1186."""

import argparse
from dataclasses import dataclass
from pathlib import Path

UNICODE_VERSION = "18.0.0"
CODE_POINTS = 0x110000
BYTE_BUDGET = 60_000

# DerivedLineBreak.txt and DerivedEastAsianWidth.txt give these narrower
# defaults as directives. The input files describe them in their headers.
IDEOGRAPH_RANGES = ("3400..4DBF", "4E00..9FFF", "F900..FAFF", "20000..2FFFD", "30000..3FFFD")
LINE_BREAK_DEFAULTS = (
    *((r, "ID") for r in IDEOGRAPH_RANGES),
    ("1F000..1F7FF", "ID"),
    ("1F900..1FAFF", "ID"),
    ("1FC00..1FFFD", "ID"),
    ("20A0..20CF", "PR"),
)
WIDTH_DEFAULTS = tuple((r, "W") for r in IDEOGRAPH_RANGES)


def read(ucd, name):
    path = ucd / f"{name}.txt"
    lines = path.read_text(encoding="utf-8").splitlines()
    header = (
        f"# Version: {UNICODE_VERSION}"
        if name == "emoji-data" else f"# {name}-{UNICODE_VERSION}.txt"
    )
    if header not in lines[:12]:
        raise ValueError(f"{path} must be Unicode {UNICODE_VERSION}")
    return lines


def records(lines, *, missing=False):
    for line in lines:
        if missing:
            if not line.startswith("# @missing:"):
                continue
            line = line.removeprefix("# @missing:")
        if data := line.partition("#")[0].strip():
            yield tuple(field.strip() for field in data.split(";"))


def bounds(span):
    start, _, end = span.partition("..")
    lo, hi = int(start, 16), int(end or start, 16)
    if not 0 <= lo <= hi < CODE_POINTS:
        raise ValueError(f"invalid code point range {span}")
    return lo, hi + 1


def paint(values, span, value):
    start, stop = bounds(span)
    values[start:stop] = bytes([value]) * (stop - start)


def property_values(lines, default, decode, extra_defaults=()):
    values = bytearray([default]) * CODE_POINTS
    defaults = list(records(lines, missing=True))
    full_range = (0, CODE_POINTS)
    layers = (
        (row for row in defaults if bounds(row[0]) == full_range),
        extra_defaults,
        (row for row in defaults if bounds(row[0]) != full_range),
        records(lines),
    )
    for layer in layers:
        for span, *fields in layer:
            value = decode(fields)
            if value is not None:
                paint(values, span, value)
    return values


@dataclass
class PropertyEnum:
    variants: list[str]
    aliases: dict[str, int]

    @classmethod
    def from_rows(cls, rows, property_name, *, long_names=False, last=()):
        names = [row[1:] for row in rows if row[0] == property_name]
        # Put unused legacy values after the values stored in the trie.
        names.sort(key=lambda row: row[0] in last)
        variants = [row[int(long_names)].replace("_", "") for row in names]
        if not variants or len(set(variants)) != len(variants) or len(variants) > 256:
            raise ValueError(f"invalid enum for {property_name}")
        aliases = {alias: index for index, row in enumerate(names) for alias in row}
        return cls(variants, aliases)

    def decode(self, fields):
        value, = fields
        return self.aliases[value]


def intern_blocks(values, shift):
    size = 1 << shift
    blocks = {}
    index = []
    for start in range(0, len(values), size):
        block = values[start:start + size]
        index.append(blocks.setdefault(block, len(blocks)))
    return index, list(blocks)


def index_bits(count):
    return max(1, (count - 1).bit_length())


def packed_size(count, bits):
    return (count * bits + 7) // 8


def pack(values, bits):
    """Write fixed-width values, least significant bit first."""
    data = bytearray()
    word = used = 0
    for value in values:
        word |= value << used
        used += bits
        while used >= 8:
            data.append(word & 0xFF)
            word >>= 8
            used -= 8
    if used:
        data.append(word)
    return data


@dataclass
class LeafRuns:
    changes: list[int]
    values: list[int]

    @classmethod
    def encode(cls, leaves):
        changes = []
        values = []
        for leaf in leaves:
            start = len(values)
            mask = 0
            values.append(leaf[0])
            for bit, (left, right) in enumerate(zip(leaf, leaf[1:])):
                if left != right:
                    mask |= 1 << bit
                    values.append(right)
            if start > 0xFFFF:
                raise ValueError("leaf run offsets exceed u16")
            changes.append((start << 16) | mask)
        return cls(changes, values)

    def bytes(self, bits):
        return 4 * len(self.changes) + packed_size(len(self.values), bits)


@dataclass
class PackedTrie:
    bits: int
    leaf_shift: int
    page_shift: int
    top: list[int]
    middle: list[bytes | tuple[int, ...]]
    leaves: list[bytes]
    runs: LeafRuns | None

    @property
    def top_bits(self):
        return index_bits(len(self.middle))

    @property
    def middle_bits(self):
        return index_bits(len(self.leaves))

    @property
    def bytes(self):
        top = packed_size(len(self.top), self.top_bits)
        middle = packed_size(len(self.middle) << self.page_shift, self.middle_bits)
        leaves = (len(self.leaves) << self.leaf_shift) * self.bits // 8
        if self.runs is not None:
            leaves = self.runs.bytes(self.bits)
        return top + middle + leaves

    @classmethod
    def compress(cls, values):
        values = bytes(values)
        bits = max(1, max(values).bit_length())
        best = None
        for leaf_shift in range(3, 9):
            index, leaves = intern_blocks(values, leaf_shift)
            index = bytes(index) if len(leaves) <= 256 else tuple(index)
            runs = None
            if leaf_shift <= 4:
                candidate_runs = LeafRuns.encode(leaves)
                dense_size = packed_size(len(leaves) << leaf_shift, bits)
                if candidate_runs.bytes(bits) < dense_size:
                    runs = candidate_runs
            for page_shift in range(3, 9):
                top, middle = intern_blocks(index, page_shift)
                candidate = cls(bits, leaf_shift, page_shift, top, middle, leaves, runs)
                if best is None or candidate.bytes < best.bytes:
                    best = candidate
        return best


class RustModule:
    def __init__(self):
        self.sections = [
            f"// Generated by gen_tables.py from Unicode {UNICODE_VERSION}.",
            "use super::{Packed, Trie};",
        ]
        self.byte_sizes = {}
        self.byte_terms = []

    def enum(self, name, values, enum):
        args = [name, values, str(len(enum.variants)), *enum.variants]
        inline = ", ".join(args) + ","
        if len(inline) <= 60:
            self.sections.append(f"property_enum!({inline});")
        else:
            items = "\n".join(f"    {arg}," for arg in args)
            self.sections.append(f"property_enum!(\n{items}\n);")
        self.count_array(values, len(enum.variants))

    def count_array(self, name, size):
        self.byte_sizes[name] = size
        self.byte_terms.append(f"core::mem::size_of_val(&{name})")

    def array(self, name, rust_type, values, columns):
        items = list(map(str, values))
        body = "\n".join(
            "    " + ", ".join(items[start:start + columns]) + ","
            for start in range(0, len(items), columns)
        )
        self.sections.append(
            "#[rustfmt::skip]\n"
            f"pub(super) static {name}: [{rust_type}; {len(items)}] = [\n{body}\n];"
        )
        return len(items)

    def packed(self, field, name, values, bits):
        self.array(name, "u8", pack(values, bits), 24)
        return (
            f"    {field}: Packed {{\n"
            f"        bits: {bits},\n"
            f"        data: &{name},\n"
            "    },\n"
        )

    def trie(self, name, values):
        trie = PackedTrie.compress(values)
        top = self.packed("top", f"{name}_TOP", trie.top, trie.top_bits)
        middle = self.packed(
            "middle", f"{name}_MIDDLE", (v for block in trie.middle for v in block), trie.middle_bits,
        )
        changes = "&[]"
        if trie.runs is None:
            leaf_values = (v for block in trie.leaves for v in block)
        else:
            leaf_values = trie.runs.values
            change_name = f"{name}_CHANGES"
            self.array(change_name, "u32", trie.runs.changes, 12)
            changes = f"&{change_name}"
        leaves = self.packed("leaves", f"{name}_LEAVES", leaf_values, trie.bits)
        self.sections.append(
            f"pub(super) const {name}: Trie = Trie {{\n"
            f"    leaf_shift: {trie.leaf_shift},\n"
            f"    page_shift: {trie.page_shift},\n"
            f"{top}{middle}{leaves}"
            f"    changes: {changes},\n"
            "};"
        )
        self.byte_sizes[name] = trie.bytes
        self.byte_terms.append(f"{name}.bytes()")

    def render(self):
        terms = "\n        + ".join(self.byte_terms)
        return "\n\n".join([
            *self.sections,
            f"pub(super) fn table_bytes() -> usize {{\n    {terms}\n}}",
        ]) + "\n"


def line_break_module(ucd, aliases):
    module = RustModule()
    line_break = PropertyEnum.from_rows(aliases, "lb")
    width = PropertyEnum.from_rows(aliases, "ea")
    module.sections.append(
        "/// Unicode Character Database version used by these tables.\n"
        f'pub const UNICODE_VERSION: &str = "{UNICODE_VERSION}";'
    )
    module.enum("LineBreakClass", "LINE_BREAK_VALUES", line_break)
    module.enum("EastAsianWidth", "WIDTH_VALUES", width)
    module.trie("LINE_BREAK", property_values(
        read(ucd, "LineBreak"), line_break.aliases["XX"], line_break.decode, LINE_BREAK_DEFAULTS,
    ))
    module.trie("WIDTH", property_values(
        read(ucd, "EastAsianWidth"), width.aliases["N"], width.decode, WIDTH_DEFAULTS,
    ))
    return module


def single_code_point(span):
    start, stop = bounds(span)
    if stop != start + 1:
        raise ValueError(f"expected a single code point, got {span}")
    return start


def bidi_module(ucd, aliases):
    module = RustModule()
    bidi = PropertyEnum.from_rows(aliases, "bc")
    module.enum("BidiClass", "BIDI_VALUES", bidi)
    module.trie("BIDI", property_values(read(ucd, "DerivedBidiClass"), bidi.aliases["L"], bidi.decode))

    mirrors = {
        single_code_point(cp): single_code_point(target)
        for cp, target in records(read(ucd, "BidiMirroring"))
    }
    bracket_types = {}
    for cp, partner, kind in records(read(ucd, "BidiBrackets")):
        cp = single_code_point(cp)
        if mirrors.get(cp) != single_code_point(partner):
            raise ValueError(f"U+{cp:04X} bracket pair differs from its mirroring glyph")
        bracket_types[cp] = {"o": 1, "c": 2}[kind]

    # A bracket's partner is its mirroring glyph. Share a palette of signed
    # deltas, with two low bits for the optional bracket type.
    values = bytearray(CODE_POINTS)
    palette = {}
    for cp, target in sorted(mirrors.items()):
        entry = ((target - cp) << 2) | bracket_types.get(cp, 0)
        values[cp] = palette.setdefault(entry, len(palette) + 1)
    module.trie("BIDI_GLYPH", values)
    count = module.array("GLYPH_DELTAS", "i32", palette, 12)
    module.count_array("GLYPH_DELTAS", 4 * count)
    return module


def grapheme_module(ucd, aliases):
    module = RustModule()
    grapheme = PropertyEnum.from_rows(
        aliases, "GCB", long_names=True, last=("EB", "EBG", "EM", "GAZ"),
    )
    incb = PropertyEnum.from_rows(aliases, "InCB", long_names=True)
    module.enum("GraphemeBreakClass", "GRAPHEME_VALUES", grapheme)
    module.enum("IndicConjunctBreak", "INCB_VALUES", incb)

    def decode_incb(fields):
        if fields[0] == "InCB":
            return incb.decode(fields[1:])
        return None

    def decode_pictographic(fields):
        if fields[0] == "Extended_Pictographic":
            return 1
        return None

    grapheme_values = property_values(
        read(ucd, "GraphemeBreakProperty"), grapheme.aliases["Other"], grapheme.decode,
    )
    incb_values = property_values(
        read(ucd, "DerivedCoreProperties"), incb.aliases["None"], decode_incb,
    )
    pictographic = property_values(read(ucd, "emoji-data"), 0, decode_pictographic)
    module.trie("PICTOGRAPHIC", pictographic)

    def decode_category(fields):
        category, = fields
        return {"Cn": 1, "Pi": 2, "Pf": 2, "Mn": 3, "Mc": 3}.get(category, 0)

    categories = property_values(read(ucd, "DerivedGeneralCategory"), 1, decode_category)
    # Four grapheme bits, two conjunct bits, and two category bits.
    if max(grapheme_values) >= 16 or max(incb_values) >= 4:
        raise ValueError("grapheme or conjunct property exceeds its bit width")
    module.trie("GRAPHEME", bytes(
        gcb | (icb << 4) | (category << 6)
        for gcb, icb, category in zip(grapheme_values, incb_values, categories)
    ))
    return module


def script_module(ucd, aliases):
    module = RustModule()
    script = PropertyEnum.from_rows(aliases, "sc", long_names=True)
    module.enum("Script", "SCRIPT_VALUES", script)
    module.trie("SCRIPT", property_values(
        read(ucd, "Scripts"), script.aliases["Unknown"], script.decode,
    ))

    lists = {}
    values = bytearray(CODE_POINTS)
    for span, names in records(read(ucd, "ScriptExtensions")):
        scripts = tuple(script.aliases[name] for name in names.split())
        paint(values, span, lists.setdefault(scripts, len(lists) + 1))
    module.trie("SCRIPT_EXTENSIONS", values)

    offsets = [0]
    flat = []
    for scripts in lists:
        flat.extend(f"Script::{script.variants[index]}" for index in scripts)
        offsets.append(len(flat))
    if offsets[-1] > 0xFFFF:
        raise ValueError("script extension list offsets exceed u16")
    count = module.array("SCRIPT_EXT_OFFSETS", "u16", offsets, 16)
    module.count_array("SCRIPT_EXT_OFFSETS", 2 * count)
    count = module.array("SCRIPT_EXT_SCRIPTS", "Script", flat, 4)
    module.count_array("SCRIPT_EXT_SCRIPTS", count)
    return module


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("ucd", type=Path, help="directory containing the Unicode data files")
    ucd = parser.parse_args().ucd
    aliases = list(records(read(ucd, "PropertyValueAliases")))
    modules = {
        "gen_lb.rs": line_break_module(ucd, aliases),
        "gen_bidi.rs": bidi_module(ucd, aliases),
        "gen_grapheme.rs": grapheme_module(ucd, aliases),
        "gen_script.rs": script_module(ucd, aliases),
    }

    total = sum(sum(module.byte_sizes.values()) for module in modules.values())
    if total > BYTE_BUDGET:
        raise ValueError(f"{total:,} table bytes exceed the {BYTE_BUDGET:,}-byte budget")

    outputs = {filename: module.render() for filename, module in modules.items()}
    for filename, content in outputs.items():
        if content.count("\n") > 1_200:
            raise ValueError(f"{filename} exceeds 1,200 lines")

    source = Path(__file__).resolve().parent / "src"
    for filename, module in modules.items():
        (source / filename).write_text(outputs[filename], encoding="utf-8", newline="\n")
        for table, size in module.byte_sizes.items():
            print(f"{table}: {size:,} bytes")
    print(f"Total: {total:,} bytes")


if __name__ == "__main__":
    main()
