import unittest
from frame_gate import cpu_agrees, precise, Ratio, PATHS
from frames import geometry_agreement, order, SNAPSHOTS


def geometry(n):
    faces = []
    for dim in range(3):
        for sign in (-1, 1):
            corners = []
            for a, b in [(-1,-1),(1,-1),(1,1),(-1,1)]:
                p = [0,0,0]
                p[dim] = sign*0.5
                p[(dim+1)%3], p[(dim+2)%3] = a*sign*0.5, b*0.5
                corners.append(p)
            for i in (1,2):
                faces.append(corners[0] + corners[i] + corners[i+1])
    return dict(pose=[(t, i, i,2,3,0,0,0,1,1,1,1) for t in SNAPSHOTS for i in range(n)],
                triangle=[(t, *face) for t in SNAPSHOTS for face in faces])


class SubmittedScene(unittest.TestCase):
    def test_four_cheaper_draws_are_refused(self):
        good = geometry(3)
        geometry_agreement(3, good, good)
        for fault in ("missing instance", "transform differs", "winding", "degenerate"):
            bad = geometry(3)
            if fault == "missing instance":
                bad["pose"].pop()
            elif fault == "transform differs":
                row = bad["pose"][1]
                bad["pose"][1] = (*row[:2], 7, *row[3:])
            elif fault == "winding":
                row = bad["triangle"][0]
                bad["triangle"][0] = (*row[:4], *row[7:], *row[4:7])
            else:
                row = bad["pose"][2]
                bad["pose"][2] = (*row[:-3], 0,0,0)
            with self.subTest(fault=fault), self.assertRaisesRegex(ValueError, fault):
                geometry_agreement(3, good, bad)

    def test_repeat_ratios_must_center_on_one(self):
        primary = [400000, 600000, 1000000, 2000000, 5000000, 3000000]
        group = {(path, repeat): [v * (2 if repeat else 1) for v in primary]
                 for path, repeat in order(1)}
        self.assertFalse(precise([group] * 6))
        self.assertEqual(cpu_agrees([group] * 6, "lit"), "not established")

    def test_caller_and_process_cpu_need_both_repeat_controls(self):
        clocks = [400000, 600000, 1000000, 1000000, 5000000, 3000000]
        group = {key: clocks.copy() for key in order(1)}
        self.assertEqual(cpu_agrees([group], "lit"), "not established")
        self.assertEqual(cpu_agrees([group] * 6, "lit"), "agree")
        # A large caller repeat difference must not enlarge its own agreement band.
        group["lit", True][2] += 500000
        self.assertEqual(cpu_agrees([group] * 6, "lit"), "differ")
        group["lit", True][2] -= 500000
        for repeat in (False, True):
            group["lit", repeat][3] *= 2
        self.assertEqual(cpu_agrees([group] * 6, "lit"), "differ")
        group[PATHS[0], True][3] *= 2
        self.assertEqual(cpu_agrees([group] * 6, "lit"), "not established")

    def test_process_groups(self):
        self.assertEqual(order(1)[:3], [(p,False) for p in PATHS])
        self.assertEqual(order(2)[:3], order(1)[:3][::-1])
        self.assertEqual(set(order(2)), {(p,r) for p in PATHS for r in (False,True)})
        group = {key: [20000]*6 for key in order(1)}
        for count in (1, 4, 5, 7):
            self.assertFalse(precise([group]*count))
        self.assertTrue(precise([group]*4, "strict"))
        self.assertTrue(precise([group]*6))
        for path in PATHS:
            for metric in range(6):
                bad = dict(group)
                changed = bad[path,True] = [20000]*6
                changed[metric] *= 2
                affected = [group]*4 + [bad]*2
                self.assertEqual(precise(affected), metric not in (3, 4))
                self.assertFalse(precise(affected, "strict"))

    def test_floor_requires_both_primary_medians_below_twenty_microseconds(self):
        group = {key: [19999]*6 for key in order(1)}
        self.assertFalse(precise([group]*6))
        self.assertEqual(cpu_agrees([group]*6, "lit"), "not established")
        for key in group:
            if key[0] == PATHS[0]:
                group[key] = [20000]*6
        self.assertTrue(precise([group]*6))


    def test_middle_spread_keeps_the_tenth_inclusive(self):
        denominator = [1000] * 6
        for values, narrow in (([700, 950, 1000, 1000, 1050, 1300], True),
                               ([700, 949, 1000, 1000, 1050, 1300], False),
                               ([800, 880, 960, 1040, 1120, 1200], False)):
            with self.subTest(values=values):
                ratio = Ratio(values, denominator, True)
                self.assertEqual(ratio.narrow(), narrow)
                self.assertFalse(Ratio(values, denominator, False).narrow())
                self.assertEqual(ratio.aside, (1, 6))
        for value, centered in ((899, False), (900, True), (1100, True), (1101, False)):
            self.assertEqual(Ratio([value]*6, denominator, True).centered(), centered)
