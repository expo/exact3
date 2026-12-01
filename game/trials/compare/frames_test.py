"""Mutations of the evidence used to admit a cell and publish its timings."""
import contextlib
import io
import json
import os
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch
from frame_evidence_test import geometry
from frame_gate import PATHS, PROCESS
from frame_reading import reading_table
from frames import Cell, cell, report, agreement, distribution, samples, TICKS, TARGET, order


class FrameChecks(unittest.TestCase):
    def test_agreement(self):
        # Tick, instances retained, instances drawn, triangles, draws, upload bytes.
        probe = dict(cell="1000 one-percent", camera=[(t, *([0.3]*16)) for t in range(101, 401)],
                     adapter="Metal GPU", target="1280 720 Rgba8Unorm 1",
                     pixels=1000, moved=10, work=[(t, 1000, 1000, 12000, 1, 400)
                                                 for t in range(101, 401)])
        probe.update(geometry(1000))
        agreement(1000, "one-percent", probe, probe)
        for field, bad in (("cell", "1000 all"), ("camera", [(t, *([0.4]*16)) for t in range(101, 401)]),
                           ("adapter", "other GPU"), ("target", "1280 720 Rgba8Unorm 4"),
                           ("pixels", 0), ("pixels", 1011), ("moved", 0),
                           ("work", probe["work"][:-1])):
            with self.subTest(field=field, bad=str(bad)[:12]), self.assertRaises(ValueError):
                agreement(1000, "one-percent", probe, dict(probe, **{field: bad}))
        for column in range(1, 5):
            rows = probe["work"].copy()
            row = list(rows[-1])
            row[column] = 0
            rows[-1] = tuple(row)
            with self.subTest(column=column), self.assertRaises(ValueError):
                agreement(1000, "one-percent", dict(probe, work=rows), probe)

    def test_refusal_precedes_timing(self):
        calls = []
        camera = [(t, *([0.2] * 16)) for t in range(101, 401)]
        work = [(t, 1000, 1000, 12000, 2, 200) for t in range(101, 401)]

        def probe(binary, verb, n, mode, path, lighting):
            calls.append((binary, verb))
            return dict(**geometry(n), path=lighting, cell=f"{n} {mode}", adapter="Metal GPU", target="1280 720 Rgba8Unorm 1",
                        camera=camera, work=work, moved=n, pixels=0 if binary == "C" else 1000)

        output = io.StringIO()
        with tempfile.TemporaryDirectory() as tmp, patch("frames.invoke", probe):
            with contextlib.redirect_stdout(output), self.assertRaisesRegex(ValueError, "pixels"):
                cell(Path(tmp), 1000, "all", ("P", "C"))
        self.assertEqual(calls, [("P", "draw-probe"), ("C", "draw-probe"), ("C", "draw-probe")])
        self.assertNotIn("Path and unit", output.getvalue())

    def test_report_qualifies_each_lighting_comparison(self):
        # Only the current lit path changes. Its sibling still qualifies.
        # Expected robust reasons for process CPU and elapsed, then the legacy cell verdict.
        for seed, count, cpu, elapsed, strict, clocks in (
            ("baseline", 6, None, None, True, "agree"),
            ("clock gap", 6, None, None, True, "differ"),
            ("one high pair", 6, None, None, False, "differ"),
            ("two high pairs", 8, "precision_unmet", None, False, "differ"),
            ("one low repeat", 6, None, None, False, "agree"),
            ("two low repeats", 8, None, "repeat_control", False, "agree"),
            ("centers at eight", 8, None, None, True, "agree"),
            ("wild wait", 6, None, None, False, "agree"),
            ("tiny tick", 6, None, None, False, "differ"),
            ("doubled repeats", 8, "repeat_control", "repeat_control", False, "not established"),
        ):
            calls = []

            def run(binary, verb, n, mode, path, lighting):
                evidence = dict(cell=f"{n} {mode}", path=lighting, target=TARGET, adapter="Metal 0 0 Test GPU")
                if verb == "draw-probe":
                    evidence.update(geometry(n), pixels=10, moved=0,
                                    camera=[(t, *([0.2]*16)) for t in TICKS],
                                    work=[(t, n, n, 12*n, 1, 128 if binary == "P" else 64) for t in TICKS])
                elif verb == "draw-split":
                    evidence["split"] = [(t, 10, 1, 20) for t in TICKS]
                else:
                    repeat = "-repeat-" in path.name
                    calls.append((lighting, repeat))
                    clocks_ns = [400000, 600000, 1000000, 5000000, 3000000]
                    group = int(path.name.split("-")[2])
                    if seed == "tiny tick":
                        clocks_ns[0] = 3000
                        clocks_ns[1] = clocks_ns[2] - clocks_ns[0]
                    if lighting == "lit":
                        if seed == "clock gap":
                            clocks_ns[2] *= 2
                        elif ((seed == "one high pair" and group == 2) or
                              (seed == "two high pairs" and group in (2, 4))):
                            clocks_ns[2] *= 2
                        elif repeat:
                            if seed == "centers at eight":
                                clocks_ns[3] = 5510000 if group <= 4 else 5450000
                            elif ((seed == "one low repeat" and group == 3) or
                                  (seed == "two low repeats" and group in (3, 4))):
                                clocks_ns[3] = 4000000
                            elif seed == "doubled repeats":
                                clocks_ns = [2 * v for v in clocks_ns]
                            elif seed == "wild wait":
                                clocks_ns[4] //= 2
                            elif seed == "tiny tick":
                                clocks_ns[0] *= 2
                    evidence["sample"] = [(t, *clocks_ns) for t in TICKS]
                with path.open("w") as rows:
                    for key, value in evidence.items():
                        if isinstance(value, list):
                            for row in value:
                                print(key, *row, file=rows)
                        else:
                            print(key, value, file=rows)
                return evidence

            output = io.StringIO()
            with self.subTest(seed=seed), tempfile.TemporaryDirectory() as tmp:
                directory = Path(tmp)
                (directory / "mode.txt").write_text("quiet")
                (directory / "build.txt").write_text("test machine")
                with patch.dict(os.environ, FRAME_GATE="robust"), patch("frames.SIZES", (1,)), \
                        patch("frames.MODES", ("still",)), patch("frames.invoke", run), contextlib.redirect_stdout(output):
                    passed = report(directory, ("P", "C"))
                self.assertEqual(passed, not (cpu or elapsed))
                self.assertEqual(calls, [entry for j in range(1, count+1) for entry in order(j)])
                record = json.loads((directory / "qualification.json").read_text())
                unlit, lit = record["cells"]
                self.assertEqual(unlit["status"], "qualified")
                self.assertEqual(lit["current"], "lit")
                self.assertEqual(lit["groups"], count)
                self.assertEqual(lit["caller_process_cpu"], clocks)
                for metric, reason in (("Process CPU through submission", cpu), ("Elapsed through readback", elapsed)):
                    self.assertEqual(lit["measures"][metric]["reasons"], [reason] if reason else [])
                    self.assertEqual(lit["measures"][metric]["status"], "unqualified" if reason else "qualified")
                self.assertEqual(lit["status"], "qualified" if passed else "unqualified")
                if seed == "wild wait":
                    self.assertEqual(lit["measures"]["Wait after submission"]["reasons"], ["repeat_control"])
                if seed == "tiny tick":
                    self.assertEqual(lit["measures"]["Tick CPU"]["status"], "below resolution")
                text = output.getvalue()
                self.assertEqual((directory / "report.txt").read_text(), text)
                replay = io.StringIO()
                with patch("frames.SIZES", (1,)), patch("frames.MODES", ("still",)), contextlib.redirect_stdout(replay):
                    self.assertEqual(report(directory), passed)
                    self.assertEqual(replay.getvalue(), text)
                    with patch.dict(os.environ, FRAME_GATE="strict"):
                        replay.seek(0)
                        replay.truncate()
                        self.assertEqual(report(directory), strict)
                        strict_sentence = [line for line in replay.getvalue().splitlines() if line.startswith("On ")][-1]
                        self.assertEqual(strict_sentence.count("(qualified)"), 2 if strict else 0)
                    if seed == "doubled repeats":
                        for file in directory.glob("1-still-5-*"):
                            file.unlink()
                        replay.seek(0)
                        replay.truncate()
                        self.assertFalse(report(directory))
                        self.assertIn("REFUSED", replay.getvalue().splitlines()[0])
                heading = next(line for line in text.splitlines() if line.startswith("###") and "current lit" in line)
                if passed:
                    self.assertTrue(heading.startswith("### QUALIFIED |"))
                else:
                    self.assertTrue(heading.startswith("### UNQUALIFIED"))
                    for metric, reason in (("Process CPU through submission", cpu), ("Elapsed through readback", elapsed)):
                        self.assertEqual(metric in heading, bool(reason))
                self.assertIn("the eight-group maximum" if not passed else "met the", text)
                self.assertIn("observed", text)
                self.assertIn("chance", text)
                self.assertIn("128–128 estimated bytes from dirty transform pages", text)
                self.assertIn("64–64 actual bytes written to buffers and textures", text)
                sentences = [line for line in text.splitlines() if line.startswith("On ")]
                self.assertEqual(len(sentences), 2)
                unlit_sentence, lit_sentence = sentences
                self.assertTrue(lit_sentence.startswith("On Test GPU,"))
                self.assertIn("Current unlit draws both faces.", unlit_sentence)
                self.assertIn("both lit paths cull back faces", lit_sentence)
                self.assertIn("draws a sky into a float scene", lit_sentence)
                self.assertIn("converts it in one output pass", lit_sentence)
                self.assertIn("1280×720 and one sample", lit_sentence)
                self.assertIn("one tick per draw at phase one", lit_sentence)
                self.assertIn("three cull stages", lit_sentence)
                self.assertNotIn("depth pyramid", lit_sentence)
                self.assertIn("clears a background and writes its target directly", lit_sentence)
                self.assertIn(f"over {count} process groups", lit_sentence)
                self.assertEqual(lit_sentence.count("(qualified)"), sum(r is None for r in (cpu, elapsed)))
                if seed == "clock gap":
                    self.assertIn("1.0000 and 2.0000 ms", lit_sentence)
                    self.assertIn("5.0000 and 5.0000 ms", lit_sentence)
                    self.assertIn("Caller and process CPU differ", lit_sentence)
                if seed == "one high pair":
                    self.assertIn("middle [1.0000, 1.0000], full [1.0000, 2.0000], set aside 2 (low g1, high g2)", lit_sentence)
                if seed == "one low repeat":
                    self.assertIn("middle [1.0000, 1.0000], full [0.8000, 1.0000], set aside 2 (low g3, high g6)", text)
                if seed == "tiny tick":
                    for row in ("Current/predecessor ratio", "Predecessor lit repeat/primary", "Current lit repeat/primary"):
                        self.assertIn(row + " | below resolution |", text)
                    self.assertIn("Current lit ms | 0.0030 [0.0030, 0.0030]", text)
                for limit in ("CPU after submission is not counted", "one-pixel copy",
                              "50 microsecond sleep", "not GPU time", "displayed frame rate",
                              "four samples", "a resolve and its output pass"):
                    self.assertEqual(text.count(limit), 6, limit)  # Each sentence and both tables per cell.

    def test_timings(self):
        # Per-frame sums preserve the pairing of tick and submission.
        rows = [(t, t, 500-t, 550, 2500, 2000) for t in range(101, 401)]
        tick, render, whole, process, elapsed, wait = samples(rows)
        self.assertEqual((tick[0], render[0], wait[0], set(whole)),
                         (101, 399, 2000, {500}))
        self.assertEqual(distribution(list(range(1, 6))), (2, 3, 4))
        for broken in (rows[:-1], rows[1:] + rows[:1], rows[:-1] + [(400, 0, 1, 1, 2, 1)], rows[:-1] + [(400, 1, 1, 1, 1, 2)]):
            with self.assertRaises(ValueError):
                samples(broken)


def reading_cell(current, bad_repeat=False, low=8, high=1, scale=1):
    groups = []
    for number in range(1, 9):
        group = {}
        for path in PATHS:
            for repeat in (False, True):
                value = 1_000_000
                if path == "lit":
                    value = current * (0.5 if number == low else 2 if number == high else 1)
                    if bad_repeat and repeat:
                        value *= 2
                clocks = [1_000_000] * 6
                clocks[PROCESS] = int(value) * scale
                group[path, repeat] = clocks
        groups.append(group)
    return Cell({"primitive-lit": {"adapter": "Metal GPU"}}, None, groups, [], {})


class ReadingTable(unittest.TestCase):
    def test_both_qualifications_and_unrounded_tenth(self):
        with tempfile.TemporaryDirectory() as tmp:
            archives = [Path(tmp) / name for name in ("one", "two")]
            for archive in archives:
                archive.mkdir()
                (archive / "mode.txt").write_text("quiet\n")
                (archive / "gate.txt").write_text("robust\n")
                (archive / "build.txt").write_text("same builds\n")
            for second, bad_first, bad_second, quote in (
                (1_100_000, False, False, True), (900_000, False, False, True),
                (1_100_001, False, False, False), (899_999, False, False, False),
                (1_000_000, True, False, False), (1_000_000, False, True, False),
            ):
                cells = [reading_cell(1_000_000, bad_first),
                         reading_cell(second, bad_second, low=2, high=7, scale=2)]
                with self.subTest(second=second, bad_first=bad_first, bad_second=bad_second), \
                     patch("frame_reading.SIZES", [1000]), patch("frame_reading.MODES", ["all"]), \
                     patch("frame_reading.collect_cell", side_effect=cells):
                    table = reading_table(*archives)
                    prefix = "| 1,000 | all | lit |"
                    rows = [r for r in table.splitlines() if r.startswith(prefix)]
                    self.assertEqual(len(rows), 2 if quote else 1)
                    self.assertTrue(any("Elapsed through readback" in r for r in rows))
                    if quote:
                        cpu = next(r for r in rows if "Process CPU" in r)
                        self.assertIn("1.0000 / 1.0000 | 1.0000 [1.0000, 1.0000] [0.5000, 2.0000] g8/g1", cpu)
                        ratio = second / 1_000_000
                        self.assertIn(f"2.0000 / {2*ratio:.4f} | {ratio:.4f} [{ratio:.4f}, {ratio:.4f}] "
                                      f"[{ratio/2:.4f}, {2*ratio:.4f}] g2/g7", cpu)


if __name__ == "__main__":
    unittest.main()
