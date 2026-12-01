"""Qualify a frame comparison from paired, per-process clock medians in nanoseconds."""
from fractions import Fraction
from statistics import median

METRICS = ("Tick CPU", "Draw CPU", "Calling-thread CPU through submission",
           "Process CPU through submission", "Elapsed through readback", "Wait after submission")
CALLER, PROCESS, ELAPSED = 2, 3, 4
QUOTED = (PROCESS, ELAPSED)
PATHS = ("primitive-lit", "unlit", "lit")
FLOOR_NS = 20_000


def balanced(count, gate):
    return count >= (4 if gate == "strict" else 6) and count % 2 == 0


def bounds(low, high):
    return f"[{float(low):.4f}, {float(high):.4f}]"


class Ratio:
    def __init__(self, numerator, denominator, trim):
        values = [Fraction(n) / Fraction(d) for n, d in zip(numerator, denominator)]
        self.median = median(values)
        ranked = sorted((v, group) for group, v in enumerate(values, 1))
        low, high = ranked[0], ranked[-1]
        self.full = low[0], high[0]
        self.aside = (low[1], high[1]) if trim else ()
        self.interval = (ranked[1][0], ranked[-2][0]) if trim else self.full

    def narrow(self):
        low, high = self.interval
        return 10 * (high - low) <= self.median

    def centered(self):
        return 9 <= 10 * self.median <= 11

    def describe(self):
        full = f"full {bounds(*self.full)}"
        if self.aside:
            low, high = self.aside
            full = f"middle {bounds(*self.interval)}, {full}, set aside 2 (low g{low}, high g{high})"
        return f"{float(self.median):.4f}, {full}"


class Measure:
    def __init__(self, groups, path, metric, gate):
        ready = balanced(len(groups), gate)
        trim = gate == "robust" and ready
        paths = (PATHS[0], path)
        self.primary = [[g[p, False][metric] for g in groups] for p in paths]
        self.below = gate == "robust" and all(median(side) < FLOOR_NS for side in self.primary)
        self.reasons = []
        if self.below:
            self.reasons.append("below_resolution")
            return
        self.pair = Ratio(self.primary[1], self.primary[0], trim)
        self.repeats = [Ratio([g[p, True][metric] for g in groups], primary, trim)
                        for p, primary in zip(paths, self.primary)]
        if not ready or not self.pair.narrow():
            self.reasons.append("precision_unmet")
        # A short archive can expose an off-center median before a middle range exists.
        check_width = ready or gate == "strict"
        if any(not r.centered() or (check_width and not r.narrow()) for r in self.repeats):
            self.reasons.append("repeat_control")


class Comparison:
    def __init__(self, groups, path, gate):
        self.measures = [Measure(groups, path, m, gate) for m in range(len(METRICS))]
        self.verdicts = [m.reasons for m in self.measures]
        if gate == "strict":
            # Under the legacy rule a failure in any column vetoes both published ratios.
            legacy = sorted({r for reasons in self.verdicts for r in reasons})
            for m in QUOTED:
                self.verdicts[m] = legacy
        self.reasons = sorted({r for m in QUOTED for r in self.verdicts[m]})


def precise(groups, gate="robust"):
    return balanced(len(groups), gate) and all(not Comparison(groups, p, gate).reasons for p in PATHS[1:])


def cpu_agrees(groups, path, gate="robust"):
    if not balanced(len(groups), gate):
        return "not established"
    process = Measure(groups, path, PROCESS, gate)
    if process.below or "repeat_control" in process.reasons:
        return "not established"
    for p in (PATHS[0], path):
        for group in groups:
            a, b = group[p, False], group[p, True]
            noise = abs(a[PROCESS] - b[PROCESS]) + 1000
            if any(abs(v[CALLER]-v[PROCESS]) > noise for v in (a, b)):
                return "differ"
    return "agree"
