from collections import Counter
import os
from pathlib import Path
import tempfile
import unittest

from guest_run import cut_points
from run import classify
from replay import DISCARD, FLUSH, FUA, HEADER, MAGIC, MARK, SUPER, entries, prefix

SECTOR = 512


def recording(path, operations):
    with path.open("wb") as log:
        log.write(SUPER.pack(MAGIC, 1, len(operations), SECTOR).ljust(SECTOR, b"\0"))
        for offset, size, flags, data in operations:
            mark = data if flags & MARK else b""
            log.write((HEADER.pack(offset, size, flags, len(mark)) + mark).ljust(SECTOR, b"\0"))
            if not flags & MARK:
                log.write(data)


class Replay(unittest.TestCase):
    def test_write_discard_boundary_and_minimal_prefix(self):
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory)
            log = base / "log"
            recording(log, [(1, 1, FUA, b"A" * SECTOR),
                            (2, 1, 0, b"B" * SECTOR),
                            (1, 1, DISCARD, b""),
                            (0, 0, FLUSH, b"")])
            parsed = list(entries(log, 4 * SECTOR))
            self.assertEqual([entry.index for entry in parsed if entry.boundary], [1, 4])
            with (base / "disk").open("w+b") as disk:
                disk.truncate(4 * SECTOR)
                for entry in parsed:
                    entry.apply(disk.fileno())
                self.assertEqual(os.pread(disk.fileno(), 3 * SECTOR, 0),
                                 bytes(2 * SECTOR) + b"B" * SECTOR)
            short = base / "short"
            prefix(log, parsed[1], short)
            self.assertEqual(list(entries(short, 4 * SECTOR)), parsed[:2])

    def test_boundary_uses_only_external_records_already_marked(self):
        with tempfile.TemporaryDirectory() as directory:
            log = Path(directory) / "log"
            lines = ["O 1", "o 1", "S 1 S 2:1:2", "A 1"]
            recording(log, [
                (0, 0, MARK, b"r0"), (0, 0, MARK, b"r1"),
                (0, 0, FLUSH, b""), (0, 0, MARK, b"r2"),
                (0, 0, MARK, b"r3"), (1, 1, FUA, b"A" * SECTOR),
                (0, 0, MARK, b"r4"), (0, 0, MARK, b"end-writer"),
                (0, 0, MARK, b"dm-log-writes-end"),
            ])
            selected = [(entry.index, records, kind) for entry, records, kind
                        in cut_points(log, lines, 1) if kind]
            self.assertEqual(selected, [
                (1, 0, "start"), (2, 1, "between"), (3, 1, "boundary"), (4, 2, "receipt"),
                (6, 3, "boundary"), (7, 4, "receipt"), (8, 4, "end"), (9, 4, "clean"),
            ])
            with self.assertRaisesRegex(ValueError, "unrecorded ledger mark"):
                list(cut_points(log, lines[:-1], 1))

    def test_truncated_payload_is_refused(self):
        with tempfile.TemporaryDirectory() as directory:
            log = Path(directory) / "log"
            recording(log, [(1, 1, FUA, b"short")])
            with self.assertRaisesRegex(ValueError, "truncated"):
                list(entries(log, 4 * SECTOR))

    def test_only_a_mount_without_flushes_disclaims_lost_writes(self):
        counts = Counter({"lost-strict": 3, "reader-disagreement": 1, "cuts": 9})
        self.assertEqual(classify("f2fs", "A", counts),
                         ({"reader-disagreement": 1}, {"lost-strict": 3}))
        for fs, method in (("f2fs-barrier", "A"), ("ext4", "A"), ("f2fs", "B")):
            self.assertEqual(classify(fs, method, counts),
                             ({"lost-strict": 3, "reader-disagreement": 1}, {}))

    def test_every_store_uses_the_same_classes(self):
        flags = {"lost-strict": 3, "damage": 1, "not-a-prefix": 2}
        for store, cuts in (("file", 69), ("native", 106), ("sqlite", 220)):
            counts = Counter(flags, cuts=cuts)
            for fs, method in (("f2fs", "A"), ("f2fs-barrier", "A"),
                               ("ext4", "A"), ("ext4", "B"), ("f2fs", "B")):
                with self.subTest(store=store, fs=fs, method=method):
                    expected = ({}, flags) if (fs, method) == ("f2fs", "A") else (flags, {})
                    self.assertEqual(classify(fs, method, counts), expected)
