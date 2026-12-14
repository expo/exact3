"""Runs the simulator's test processes and judges them against the record.

Invoked by gpu/scripts/simulator with a booted device and the record, or with
--self-test, which judges canned outcomes and needs no device.
"""
import json
import os
import shutil
import subprocess
import sys

SIM = ["--target", "aarch64-apple-ios-sim"]
# Seconds a test process may take; one whose command buffer the simulator
# fails does not exit.
LIMIT = 45
BUILDS = [
    # Open the ordinary wgpu device and check its pixels. Metal parity opens the comparison device.
    ("wgpu", ["--manifest-path", "gpu/Cargo.toml", "-p", "exact-gpu-wgpu",
              "--test", "blend_constant"]),
    ("metal", ["--manifest-path", "gpu/Cargo.toml", "-p", "exact-gpu-metal", "--lib",
               "--test", "device", "--test", "parity", "--test", "spike", "--test", "lifecycle",
               "--test", "hostile", "--test", "registration", "--test", "boundaries"]),
    ("painter", ["--manifest-path", "canvas-painter/checks/Cargo.toml",
                 "--test", "gpu_parity", "--test", "operators"]),
]


# What identifies the simulator's Metal service dying under a test, the one
# outcome a test is run again for: the device is no longer booted after the
# attempt, or the output names the service's process. Anything else (an
# assertion, a panic, a timeout, a crash) is the test's own outcome.
SERVICE = ("SimMetalHost",)
# The executables each build must make, and the fewest tests each must list.
FLOORS = {
    "wgpu/blend_constant": 3,
    "metal/exact_gpu_metal": 1, "metal/device": 1, "metal/parity": 1, "metal/spike": 1,
    "metal/lifecycle": 1, "metal/hostile": 1, "metal/registration": 1,
    "metal/boundaries": 1, "painter/gpu_parity": 1, "painter/operators": 1,
}
# Lines a test prints about the device; the record's conditions are read here.
REPORT = ("device ", "family ", "capability ", "format ")


def read_record(path):
    """Each line, tab separated: a test's name; the source file its refusal
    panics in; the text of the refusal; and the line of the device's own
    report that the refusal follows from."""
    record = {}
    with open(path) as f:
        for number, line in enumerate(f, 1):
            if line.strip() and not line.startswith("#"):
                fields = line.rstrip("\n").split("\t")
                if len(fields) != 4 or not all(fields):
                    raise SystemExit(f"{path}:{number}: name, file, refusal and device line")
                record[fields[0]] = tuple(fields[1:])
    return record


def classify(attempt):
    """One process's outcome, from its exit code and libtest's own summary."""
    code, text = attempt["code"], attempt["text"]
    if code is None:
        return "timeout"
    if code == 0 and "test result: ok. 1 passed; 0 failed; 0 ignored" in text:
        return "pass"
    if code == 0:
        return "ran no test"
    if code == 101 and "test result: FAILED. 0 passed; 1 failed; 0 ignored" in text:
        return "fail"
    return "crash"


def panic(text):
    """The file a test panicked in and its message, or None."""
    lines = text.splitlines()
    for i, line in enumerate(lines):
        if " panicked at " in line:
            where = line.split(" panicked at ", 1)[1].rsplit(":", 3)[0]
            message = []
            for rest in lines[i + 1:]:
                if rest.startswith(("note:", "stack backtrace:", "test result:")) or not rest:
                    break
                message.append(rest)
            return where, "\n".join(message)
    return None


def judge(executables, record, floors=FLOORS):
    """Judges what ran. `executables` maps an executable's label to its listing's
    exit code, the tests it listed and each test's attempts, in order; an
    attempt is the exit code (None for a timeout), the output and whether the
    device's Metal service died during it. Returns the failures."""
    failures = []
    report = {line for exe in executables.values() for attempts in exe["runs"].values()
              for a in attempts for line in a["text"].splitlines() if line.startswith(REPORT)}
    for label, floor in floors.items():
        exe = executables.get(label)
        if exe is None:
            failures.append(f"{label}: the build made no such executable")
        elif exe["listed"] != 0:
            failures.append(f"{label}: --list exited {exe['listed']}")
        elif len(exe["tests"]) < floor:
            failures.append(f"{label}: lists {len(exe['tests'])} tests, fewer than {floor}")
    listed = {f"{label}::{t}" for label, exe in executables.items() for t in exe["tests"]}
    failures += [f"{name}: recorded and not listed" for name in record if name not in listed]
    for label, exe in executables.items():
        for test in exe["tests"]:
            name = f"{label}::{test}"
            attempts = exe["runs"].get(test, [])
            if not attempts:
                failures.append(f"{name}: did not run")
                continue
            for i, a in enumerate(attempts[:-1], 1):
                if not a["service"]:
                    failures.append(f"{name}: attempt {i} {classify(a)}, run again without "
                                    "the simulator's service dying")
            last = attempts[-1]
            outcome = "service died" if last["service"] else classify(last)
            if name not in record:
                if outcome != "pass":
                    failures.append(f"{name}: {outcome}, and the record does not name it")
                continue
            where, reason, condition = record[name]
            found = panic(last["text"])
            if outcome == "pass":
                failures.append(f"{name}: refusal no longer needed; drop its record line")
            elif outcome != "fail" or found is None:
                failures.append(f"{name}: recorded as refused and {outcome}")
            elif found[0] != where or reason not in found[1]:
                failures.append(f"{name}: recorded as refused in {where} with {reason!r}, "
                                f"and panicked in {found[0]} with {found[1][:300]!r}")
            elif condition not in report:
                failures.append(f"{name}: recorded as following from {condition!r}, "
                                "which the device does not report")
    return failures


def self_test():
    refusal_text = "binary archives require a Metal 3 device"
    record = {"metal/a::refused": ("gpu/metal/src/archive_tests.rs", refusal_text,
                                   "family Metal3: unsupported")}
    refusal = ("running 1 test\nthread 'refused' panicked at gpu/metal/src/archive_tests.rs:9:5:\n"
               f"{refusal_text}\nnote: run with `RUST_BACKTRACE=1`\n"
               "test result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured\n")
    ok = "running 1 test\ntest ok ... ok\n\ntest result: ok. 1 passed; 0 failed; 0 ignored\n"
    reports = ok.replace("test ok", "family Metal3: unsupported\ntest reports")

    def attempt(code, text, service=False):
        return {"code": code, "text": text, "service": service}

    def suite(refused=None, passing=None, listed=0, tests=None, device=None):
        runs = {"refused": refused or [attempt(101, refusal)],
                "ok": passing or [attempt(0, ok)]}
        return {"metal/a": {"listed": listed, "tests": list(runs) if tests is None else tests,
                            "runs": runs},
                "metal/device": {"listed": 0, "tests": ["reports"],
                                 "runs": {"reports": [device or attempt(0, reports)]}}}

    floors = {"metal/a": 2, "metal/device": 1}
    assert judge(suite(), record, floors) == [], judge(suite(), record, floors)
    died = attempt(-6, "SimMetalHost: connection interrupted\n", service=True)
    after = suite(passing=[died, attempt(0, ok)])
    assert judge(after, record, floors) == [], "a pass after the service died is the test's"
    other = refusal.replace(refusal_text, "index out of bounds")
    timeout = attempt(None, "running 1 test\n")
    crash = attempt(-11, "running 1 test\n")
    assertion = attempt(101, ok.replace("ok. 1 passed; 0 failed", "FAILED. 0 passed; 1 failed"))
    cases = {
        "an unrecorded test that times out": suite(passing=[timeout]),
        "a listed test that fails with a different reason": suite(refused=[attempt(101, other)]),
        "a listed test that fails in another file": suite(
            refused=[attempt(101, refusal.replace("archive_tests.rs", "tests.rs"))]),
        "a listed test whose device condition is not reported": suite(
            device=attempt(0, reports.replace("Metal3: unsupported", "Metal3: supported"))),
        "a listed test that times out": suite(refused=[timeout]),
        "a listed test that crashes": suite(refused=[crash]),
        "a fail then a pass": suite(passing=[assertion, attempt(0, ok)]),
        "a listing that fails": suite(listed=1),
        "an executable with no tests": dict(suite(tests=[]), **{"metal/a": {
            "listed": 0, "tests": [], "runs": {}}}),
        "an executable the build did not make": {"metal/device": suite()["metal/device"]},
        "an invocation that ran zero tests": suite(passing=[attempt(0, "running 0 tests\n"
                                                         "test result: ok. 0 passed; 0 failed")]),
        "an ignored test": suite(passing=[attempt(0, "test result: ok. 0 passed; 0 failed; "
                                                   "1 ignored")]),
        "a listed test that now passes": suite(refused=[attempt(0, ok)]),
        "the service dying twice": suite(passing=[died, died]),
    }
    wrong = [name for name, case in cases.items() if not judge(case, record, floors)]
    assert not wrong, "the judge passes: " + "; ".join(wrong)
    print(f"PASS simulator judge self-test: {len(cases)} cases fail the row")


def simctl(*args, limit=120):
    return subprocess.run(["xcrun", "simctl", *args], capture_output=True, text=True,
                          timeout=limit)


def booted(device):
    listing = json.loads(simctl("list", "devices", "-j").stdout or "{}")
    return any(d.get("udid") == device and d.get("state") == "Booted"
               for ds in listing.get("devices", {}).values() for d in ds)


def reboot(device):
    for args in (["shutdown", device], ["boot", device], ["bootstatus", device, "-b"]):
        simctl(*args, limit=300)


def once(device, exe, test):
    try:
        done = simctl("spawn", device, exe, test, "--exact", "--test-threads=1",
                      "--nocapture", limit=LIMIT)
        code, text = done.returncode, done.stdout + done.stderr
    except subprocess.TimeoutExpired as e:
        code, text = None, (e.stdout or b"").decode(errors="replace")
    service = code != 0 and (any(s in text for s in SERVICE) or not booted(device))
    return {"code": code, "text": text, "service": service}


def run(device, record_path, logs):
    record = read_record(record_path)
    # This run's outputs only: a log left by an earlier run is not this run's.
    shutil.rmtree(logs, ignore_errors=True)
    os.makedirs(logs)
    executables = {}
    for label, args in BUILDS:
        # Built for the executor's admitted minimum system.
        out = subprocess.run(["cargo", "test", "--no-run", "--message-format=json"] + SIM + args,
                             capture_output=True, text=True,
                             env=dict(os.environ, IPHONEOS_DEPLOYMENT_TARGET="16.0"))
        if out.returncode != 0:
            print(f"FAIL build {label}\n{out.stderr[-4000:]}")
            return 1
        for line in out.stdout.splitlines():
            message = json.loads(line)
            exe = message.get("executable")
            if message.get("reason") != "compiler-artifact" or not exe:
                continue
            name = f"{label}/{message['target']['name']}"
            listing = simctl("spawn", device, exe, "--list", "--format", "terse")
            tests = [t[:-len(": test")] for t in listing.stdout.splitlines()
                     if t.endswith(": test")]
            executables[name] = {"listed": listing.returncode, "tests": tests, "runs": {}}
            print(f"LIST {name}: {len(tests)} tests, exit {listing.returncode}", flush=True)
            for test in tests:
                attempts = [once(device, exe, test)]
                if attempts[0]["service"]:
                    reboot(device)
                    attempts.append(once(device, exe, test))
                executables[name]["runs"][test] = attempts
                for i, a in enumerate(attempts, 1):
                    path = os.path.join(logs, f"{name}::{test}.{i}.log".replace("/", "%"))
                    with open(path, "w") as f:
                        f.write(a["text"])
                    found = panic(a["text"]) or ("", "")
                    print(f"{classify(a).upper()} {name}::{test} attempt {i}"
                          f"{' service died' if a['service'] else ''}"
                          f" {found[0]} {found[1][:300]!r}", flush=True)
                    for detail in a["text"].splitlines():
                        if detail.startswith(REPORT):
                            print("  " + detail, flush=True)
                if attempts[-1]["service"]:
                    reboot(device)
    failures = judge(executables, record)
    for failure in failures:
        print(f"FAIL {failure}")
    outcomes = [classify(a[-1]) for e in executables.values() for a in e["runs"].values()]
    recorded = sum(1 for e, x in executables.items() for t in x["runs"] if f"{e}::{t}" in record)
    retried = sum(1 for x in executables.values() for a in x["runs"].values() if len(a) > 1)
    summary = (f"simulator: {len(outcomes)} tests in {len(executables)} executables, "
               f"{outcomes.count('pass')} passed, {recorded} recorded refusals, "
               f"{retried} run again after the service died, {len(failures)} failures; "
               f"each attempt's output is in {logs}")
    print(summary)
    with open(os.path.join(logs, "summary.txt"), "w") as f:
        f.write("\n".join(failures + [summary]) + "\n")
    return 1 if failures else 0


if __name__ == "__main__":
    if sys.argv[1:] == ["--self-test"]:
        self_test()
    else:
        sys.exit(run(sys.argv[1], sys.argv[2], sys.argv[3]))
