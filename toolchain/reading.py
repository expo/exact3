#!/usr/bin/env python3
"""Fifteen local cold and warm starts without Rust or source-tree access."""
import ctypes
import functools
import hashlib
import http.server
import json
import os
import platform
import plistlib
import re
from pathlib import Path
import shutil
import statistics
import subprocess
import sys
import tempfile
import threading
import time

ROOT = Path(__file__).resolve().parent.parent
sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().with_name("tests")))
from tls_fixture import configure_tls

REPEATS = 15
WEB_BAR_SECONDS = 60
MODES = ("hostless_cold", "hostless_warm", "browser_cold", "browser_warm")

def counts_qualify(counts):
    return set(counts) == set(MODES) and all(n == REPEATS for n in counts.values())

# The probe is copied into the sandbox. Its Python is measurement machinery;
# neither the bootstrap nor the toolchain requires Python at run time.
PROBE = r'''
import json, os, pathlib, re, shutil, subprocess, sys, time
root = pathlib.Path(sys.argv[1]); config = json.loads((root / "config.json").read_text())
app = root / config["app"]; cache = root / "cache"; stages = {}; results = {}
bootstrap = root / "exact-bootstrap"
def run(stage, words):
    start = time.perf_counter()
    try:
        p = subprocess.run([str(bootstrap), str(app), config["origin"], str(cache), "--", *words, "--json"], cwd=app, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=60)
        results[stage] = {"exit": p.returncode, "stdout": p.stdout, "stderr": p.stderr}
        for name, size, elapsed in re.findall(r"part=(\w+) fetched_bytes=(\d+) elapsed_ns=(\d+)", p.stderr):
            stages["part_" + name] = int(elapsed) / 1e9
    except subprocess.TimeoutExpired:
        results[stage] = {"exit": 124, "stdout": "", "stderr": "stage exceeded 60 seconds"}
    stages[stage] = time.perf_counter() - start
    return results[stage]
start = time.perf_counter()
assert all(shutil.which(name) is None for name in ("rustc", "cargo", "cc"))
fetch = run("fetch_verify_unpack", ["version"])
bundle = cache / config["hash"]
if fetch["exit"] == 0:
    t = time.perf_counter()
    for src in (bundle / ("examples/" + config["example"])).iterdir(): shutil.copyfile(src, app / src.name)
    manifest = json.loads((app / "app.json").read_text()); manifest["toolchain"] = "sha256:" + config["hash"]
    (app / "app.json").write_text(json.dumps(manifest))
    stages["copy_app"] = time.perf_counter() - t
    opened = run("open", ["open", "web", config["url"]] if config["browser"] else ["open", "/"])
    run("verify", ["verify"])
    stages["through_verify"] = time.perf_counter() - start
    if not config["browser"]:
        page = root / (config["app"] + "-page")
        run("web_build", ["--static-web", "build", str(app), "--out", str(page)])
        index = page / "index.html"
        results["page"] = {"matches": index.is_file() and "Hello world" in index.read_text()}
    if config["browser"] and opened["exit"] == 0:
        shown = run("show", ["show", "web", *([config["test_id"]] if config["test_id"] else [])])
        result = json.loads(shown["stdout"] or ("{}" if config.get("mac") else ""))
        texts = (result.get("result") or {}).get("texts", [])
        results["shown_text"] = {"matches": config["text"] in texts}
        if config.get("mac"):
            results["shown_text"]["texts"] = texts
        stages["through_show"] = time.perf_counter() - start
    run("close", ["close"])
    stages["through_close"] = time.perf_counter() - start
    if not config["browser"]:
        installed = {p.name for p in cache.iterdir() if p.is_dir()}
        results["core_only"] = {"matches": installed == {config["hash"]}}
stages["total"] = time.perf_counter() - start
(root / (config["app"] + "-result.json")).write_text(json.dumps({"stages": stages, "results": results}))
'''

def sandbox(root):
    """Deny checkout reads, while allowing only this run and system runtime files."""
    libc = ctypes.CDLL(None, use_errno=True)
    create, add, restrict = 444, 445, 446  # Landlock syscall numbers on x86-64 and ARM64 Linux.
    refer = 1 << 13  # The bootstrap commits an archive from staging to its cache.
    handled = refer | (refer - 1)
    readonly = (1 << 0) | (1 << 2) | (1 << 3)
    class Rules(ctypes.Structure):
        _fields_ = [("handled", ctypes.c_uint64)]
    class Beneath(ctypes.Structure):
        _pack_ = 1
        _fields_ = [("allowed", ctypes.c_uint64), ("parent", ctypes.c_int32)]
    def checked(result):
        if result < 0:
            raise OSError(ctypes.get_errno(), "Landlock is required for the empty-machine reading")
        return result
    checked(libc.prctl(38, 1, 0, 0, 0))
    rules = Rules(handled)
    fd = checked(libc.syscall(create, ctypes.byref(rules), ctypes.sizeof(rules), 0))
    allowed = [(root, handled)]
    allowed += [(Path(p), readonly) for p in ("/usr", "/lib", "/lib64", "/etc", "/proc", "/sys")]
    allowed += [(Path("/dev"), handled & ~refer)]
    # A present browser is a platform prerequisite, outside the toolchain.
    chrome = os.environ.get("CHROME")
    if chrome:
        allowed.append((Path(chrome).resolve().parent, readonly))
    allowed += [(Path(p).resolve(), (1 << 0) | (1 << 2)) for p in (sys.executable, "/usr/bin/strace", "/bin/cat")]
    for path, access in allowed:
        if not path.exists():
            continue
        parent = os.open(path, os.O_PATH | os.O_CLOEXEC)
        rule = Beneath(access, parent)
        checked(libc.syscall(add, fd, 1, ctypes.byref(rule), 0))
        os.close(parent)
    checked(libc.syscall(restrict, fd, 0))
    os.close(fd)

def mac_python():
    executable = Path(sys.executable).resolve()
    app = executable.parents[1] / "Resources/Python.app/Contents/MacOS/Python"
    return app if app.is_file() else executable

def mac_sandbox(root, executables, chrome=None):
    literals = " ".join(json.dumps(str(p)) for p in executables)
    # The setuid, read-only ps utility needs an unconfined exec to report lease identity.
    profile = f'''(version 1)
(allow default)
(deny file-read* (subpath {json.dumps(str(ROOT))}) (subpath {json.dumps(str(Path.home().resolve()))}))
(deny file-write* (subpath {json.dumps(str(Path.home().resolve()))}))
(allow file-read* file-write* (subpath {json.dumps(str(root))}))
(deny process-exec)
(allow process-exec (literal {literals}))
(allow process-exec (with no-sandbox) (literal "/bin/ps"))
'''
    if chrome:
        profile += f'(allow process-exec (subpath {json.dumps(str(chrome.parents[1] / "Frameworks"))}))'
    path = root / "isolation.sb"
    path.write_text(profile)
    return ["/usr/bin/sandbox-exec", "-f", str(path)]

def canaries(env, prefix):
    arguments = dict(env=env, capture_output=True, timeout=10)
    denied = subprocess.run([*prefix, "/bin/cat", str(ROOT / "Cargo.toml")], **arguments)
    if denied.returncode == 0 or not any(text in denied.stderr for text in
                                        (b"Permission denied", b"Operation not permitted")):
        raise RuntimeError("checkout isolation canary failed")
    canary = Path(env["HOME"]) / "canary"
    canary.write_text("allowed")
    allowed = subprocess.run([*prefix, "/bin/cat", str(canary)], **arguments)
    if allowed.returncode or allowed.stdout != b"allowed":
        raise RuntimeError("sandbox denies its own working files")

def compiler_canary(prefix, env):
    sdk_clang = subprocess.check_output(["/usr/bin/xcrun", "-f", "clang"], text=True, timeout=10).strip()
    compilers = dict.fromkeys(("/usr/bin/clang", sdk_clang))
    for directory in (*os.get_exec_path(), str(Path.home() / ".cargo/bin")):
        for name in ("cc", "clang", "gcc", "cargo", "rustc", "rustup"):
            if path := shutil.which(name, path=directory or "."):
                compilers[os.path.abspath(path)] = None
    for compiler in compilers:
        result = subprocess.run([*prefix, compiler, "--version"], env=env, capture_output=True, timeout=10)
        if result.returncode == 0:
            raise RuntimeError(f"compiler executed in the macOS sandbox: {compiler}")
        if result.returncode != 71 or not all(text in result.stderr
                                             for text in (b"sandbox-exec: execvp()", b"Operation not permitted")):
            raise RuntimeError(f"compiler execution was not refused by the macOS sandbox: {compiler}")
    return len(compilers)

def mac_load():
    start = time.monotonic()
    while True:
        uptime = subprocess.check_output(["/usr/bin/uptime"], text=True)
        load = float(re.search(r"load averages?:\s*([0-9.]+)", uptime)[1])
        elapsed = time.monotonic() - start
        if load <= 18 or elapsed >= 600:
            return load, elapsed
        if elapsed < 1:
            print(f"waiting for load: {load:.2f} > 18", file=sys.stderr, flush=True)
        time.sleep(min(30, 600 - elapsed))

def copy_bootstrap(origin, root, expected=None):
    start = time.perf_counter()
    source, copy = origin / "exact-bootstrap", root / "exact-bootstrap"
    shutil.copyfile(source, copy)
    if expected is not None and hashlib.sha256(copy.read_bytes()).hexdigest() != expected:
        raise SystemExit(f"toolchain.bootstrap-mismatch: {source} differs from pack.json; repack the origin and retry")
    copy.chmod(0o755)
    return time.perf_counter() - start

def public_results(results, expected=None, redact=True):
    """Read diagnostic ids and claims, dropping raw command output on macOS."""
    for stage, result in results.items():
        if "exit" not in result:
            continue
        stdout = result["stdout"]
        if redact:
            del result["stdout"], result["stderr"]
        try:
            envelope = json.loads(stdout)
        except json.JSONDecodeError:
            envelope = {}
        ids = [item["id"] for item in envelope.get("findings", [])]
        if ids:
            result["findings"] = ids
        if stage == "verify":
            verification = envelope.get("result") or {}
            claims = {verdict: [] for verdict in ("held", "false", "unknown")}
            for claim in verification.get("claims", []):
                claims[claim["verdict"]].append(claim["fact"])
            result.update(claims=claims, scope=verification.get("scope"),
                          matches=envelope.get("verdict") == "pass" and bool(claims["held"])
                          and not (claims["false"] or claims["unknown"]))
            held = set(claims["held"])
            if expected is not None and held != expected:
                result.update(matches=False, missing_facts=sorted(expected - held), extra_facts=sorted(held - expected))

class Origin(http.server.SimpleHTTPRequestHandler):
    def do_GET(self):
        self.server.requests += 1
        path = Path(self.translate_path(self.path))
        if path.is_file():
            self.server.transferred += path.stat().st_size
        super().do_GET()
    def log_message(self, *args):
        pass

def summary(values):
    return {"p50_s": statistics.median(values), "min_s": min(values), "max_s": max(values)}

def reading_verdict(output, accepted, full_hello):
    clean = not output["stage_failures"] and accepted
    output["verified_hello"] = clean and full_hello
    output["web_60s_bar"] = output["verified_hello"] and output["summary"]["browser_cold"]["through_show"]["p50_s"] <= WEB_BAR_SECONDS
    output["reading_passed"] = clean and (not full_hello or output["web_60s_bar"])

def main():
    mac = sys.platform == "darwin"
    mode_arg = sys.argv[3] if len(sys.argv) == 4 else ""
    trial = mode_arg == "--probe"
    control = mode_arg == "notes-control"
    if len(sys.argv) not in (3, 4) or (len(sys.argv) == 4 and not (trial or control)):
        raise SystemExit("Use python3 toolchain/reading.py ORIGIN HASH [--probe or notes-control]")
    repeats = 3 if trial else REPEATS
    ps = "/bin/ps" if mac else shutil.which("ps")
    if not ps:
        raise SystemExit("toolchain.ps-missing: install the platform ps command for process lease identity")
    origin = Path(sys.argv[1]).resolve(); digest = sys.argv[2]
    pack = json.loads((origin / "pack.json").read_text()) if mac or digest == "packed" else None
    if digest == "packed":
        digest = pack["hash"]
    if len(digest) != 64 or any(c not in "0123456789abcdef" for c in digest):
        raise SystemExit("toolchain.pin-invalid: pass the archive's lowercase SHA-256 hash")
    chrome = None
    if mac:
        if pack["hash"] != digest:
            raise SystemExit("toolchain.pin-invalid: the origin's bootstrap belongs to its current pack; pass packed or its current hash")
        chrome = Path(os.environ.get("CHROME", "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome")).resolve()
        if not chrome.is_file() or chrome.parent.name != "MacOS" or chrome.parents[1].name != "Contents":
            raise SystemExit("toolchain.browser-missing: set CHROME to a macOS Chrome bundle executable")
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(Origin, directory=str(origin)))
    with tempfile.TemporaryDirectory() as tls:
        certificate = configure_tls(server, Path(tls)).read_bytes()
    server.transferred = 0
    server.requests = 0
    thread = threading.Thread(target=server.serve_forever, daemon=True); thread.start()
    url = f"https://127.0.0.1:{server.server_port}"
    output = {"browser_example": "notes" if control else "hello", "runs": {mode: [] for mode in MODES}, "origin": "loopback HTTPS", "strace": not mac,
              "checkout_denied": True, "stage_failures": {}, "accepted_runs": dict.fromkeys(MODES, 0)}
    facts = {}
    # Session socket claims append a PID and nanoseconds; keep their parent short.
    working = Path("/private/tmp") if mac else Path.home() / ".etr"
    working.mkdir(parents=True, exist_ok=True)
    if mac:
        chrome_version = plistlib.loads((chrome.parents[1] / "Info.plist").read_bytes())["CFBundleShortVersionString"]
        output.update(packed_commit=pack["commit"], core_sha256=digest, bootstrap_sha256=pack.get("bootstrap_sha256"),
                      target=pack["target"], macos=platform.mac_ver()[0],
                      chrome=chrome_version, processors=os.cpu_count(), isolation="sandbox-exec", probe=trial,
                      compiler_check="The sandbox exec allowlist denies compiler execution. Each row checks the denials with canaries. Execution is untraced.",
                      fresh=["app", "session", "HOME", "TMPDIR", "browser process and profile", "pin cache on cold rows"],
                      shared=["macOS and its filesystem cache", "installed Chrome", "loopback origin", "pin cache and bootstrap within each cold/warm pair"])
    else:
        output["compiler_execs"] = 0
    try:
        for repeat in range(repeats):
          for leg in ("hostless", "browser"):
            with tempfile.TemporaryDirectory(prefix="r-", dir=working) as tmp:
                root = Path(tmp)
                for directory in ("home", "minimal-bin", "tmp"):
                    (root / directory).mkdir()
                ca = root / "tls-cert.pem"
                ca.write_bytes(certificate)
                env = {"HOME": str(root / "home"), "PATH": str(root / "minimal-bin"),
                       "TMPDIR": str(root / "tmp"), "LANG": "C.UTF-8", "SSL_CERT_FILE": str(ca)}
                if chrome or os.environ.get("CHROME"):
                    env["CHROME"] = str(chrome or Path(os.environ["CHROME"]).resolve())
                assert all(shutil.which(name, path=env["PATH"]) is None for name in ("rustc", "cargo", "cc"))
                if leg == "browser" and mac:
                    (root / "minimal-bin/ps").symlink_to("/bin/ps")
                elif leg == "browser":
                    shutil.copyfile(ps, root / "minimal-bin/ps")
                    (root / "minimal-bin/ps").chmod(0o755)
                if not mac:
                    bootstrap_s = copy_bootstrap(origin, root)
                (root / "probe.py").write_text(PROBE)
                if mac:
                    python = mac_python()
                    allowed = [python, "/bin/cat", root / "exact-bootstrap",
                               root / "cache" / digest / "bin/exact"]
                    if leg == "browser":
                        allowed.extend([chrome, root / "cache" / pack["parts"]["javascript"]["hash"] / "bin/bun"])
                    prefix = mac_sandbox(root, allowed, chrome if leg == "browser" else None)
                else:
                    canary = subprocess.run(["/bin/cat", str(ROOT / "Cargo.toml")], env=env, capture_output=True,
                                            preexec_fn=lambda: sandbox(root), timeout=10)
                    if canary.returncode == 0 or b"Permission denied" not in canary.stderr:
                        raise RuntimeError("checkout isolation canary failed")
                    (root / "home/canary").write_text("allowed")
                    move_canary = ("import os\n"
                                   "os.rename('home/canary', 'tmp/canary')\n"
                                   "print(open('tmp/canary').read(), end='')")
                    positive = subprocess.run([sys.executable, "-c", move_canary], cwd=root, env=env,
                                              capture_output=True, preexec_fn=lambda: sandbox(root), timeout=10)
                    if positive.returncode or positive.stdout != b"allowed":
                        raise RuntimeError("sandbox denies a rename between its own working directories")
                for mode, app_name in (("cold", "app-a"), ("warm", "app-b")):
                    app = root / app_name; app.mkdir()
                    if mac:
                        for name, directory in (("HOME", "home"), ("TMPDIR", "tmp")):
                            fresh = root / f"{directory}-{mode}"
                            fresh.mkdir()
                            env[name] = str(fresh)
                        canaries(env, prefix)
                        compiler_count = compiler_canary(prefix, env)
                        load, waited = mac_load()
                        if mode == "cold":
                            bootstrap_s = copy_bootstrap(origin, root, pack.get("bootstrap_sha256") or "")
                    (app / "app.json").write_text(json.dumps({"name": "Hello", "toolchain": "sha256:" + digest}))
                    (root / "config.json").write_text(json.dumps({"app": app_name, "hash": digest, "origin": url,
                        "mac": mac, "browser": leg == "browser", "example": "notes" if leg == "browser" and control else "hello",
                        "url": "/missing" if leg == "browser" and control else "/",
                        "test_id": "not-found-title" if control else None, "text": "Page not found" if control else "Hello world"}))
                    trace = root / f"{mode}.trace"
                    before_bytes, before_requests = server.transferred, server.requests
                    args = [str(root / "probe.py"), str(root)]
                    if mac:
                        run = subprocess.run([*prefix, python, *args], env=env, cwd=root, capture_output=True, timeout=180)
                        if run.returncode:
                            raise RuntimeError(run.stderr.decode(errors="replace"))
                    else:
                        subprocess.run(["/usr/bin/strace", "-f", "-e", "trace=execve,openat", "-o", str(trace),
                                        sys.executable, *args], env=env, cwd=root, preexec_fn=lambda: sandbox(root),
                                       check=True, timeout=180, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
                    result = json.loads((root / f"{app_name}-result.json").read_text())
                    result.update(http_bytes=server.transferred-before_bytes, http_requests=server.requests-before_requests)
                    if mac:
                        result.update(load_1m=load, load_wait_s=waited,
                                      compiler_canaries_tried=compiler_count, compiler_canaries_refused=compiler_count,
                                      checkout_denied=True, scratch_readable=True)
                    else:
                        executed = [line for line in trace.read_text().splitlines() if "execve(" in line]
                        forbidden = [line for line in executed if any(f'/{name}"' in line for name in ("cargo", "rustc", "cc", "gcc", "clang", "rustup"))]
                        if forbidden:
                            raise RuntimeError(f"compiler executed: {forbidden}")
                        result.update(exec_count=len(executed), compiler_execs=len(forbidden),
                                      platform_ps_execs=sum('/minimal-bin/ps"' in line and '= -1' not in line for line in executed))
                    result["stages"]["bootstrap_copy"] = bootstrap_s if mode == "cold" else 0
                    for stage in result["stages"]:
                        if stage == "total" or stage.startswith("through_"):
                            result["stages"][stage] += result["stages"]["bootstrap_copy"]
                    if mode == "warm" and (result["http_bytes"] or result["http_requests"]):
                        raise RuntimeError("the second app fetched an already cached pin")
                    if result["results"]["fetch_verify_unpack"]["exit"]:
                        raise RuntimeError(result["results"]["fetch_verify_unpack"])
                    row = result["results"]
                    row.setdefault("verify", {"matches": False})
                    if leg == "browser":
                        row.setdefault("shown_text", {"matches": False})
                    public_results(row, facts.get(leg), redact=mac)
                    if leg == "hostless" and not row.get("core_only", {}).get("matches"):
                        raise RuntimeError("a hostless run fetched an unused part")
                    name = leg + "_" + mode
                    failures = [stage for stage, value in row.items() if value.get("exit", 0) or not value.get("matches", True)]
                    for stage in failures:
                        key = name + ":" + stage
                        output["stage_failures"][key] = output["stage_failures"].get(key, 0) + 1
                    if not failures:
                        facts.setdefault(leg, set(row["verify"]["claims"]["held"]))
                        output["accepted_runs"][name] += 1
                    output["runs"][name].append(result)
                    if mac:
                        print(f"{repeat + 1}/{repeats} {leg}_{mode}, load {load:.2f}, "
                              f"{result['stages']['total']:.3f} s", file=sys.stderr, flush=True)
            print(f"reading {repeat + 1}/{repeats}", file=sys.stderr, flush=True)
    finally:
        server.shutdown(); server.server_close(); thread.join()
    output["summary"] = {}
    for mode, readings in output["runs"].items():
        stages = dict.fromkeys(stage for row in readings for stage in row["stages"])
        output["summary"][mode] = {stage: summary([r["stages"][stage] for r in readings if stage in r["stages"]]) for stage in stages}
    archive_bytes = (origin / f"{digest}.tar.gz").stat().st_size
    output["archive_bytes"] = archive_bytes
    output["fetch_20_mbps_s"] = archive_bytes * 8 / 20_000_000
    if pack is None:
        pack = json.loads((origin / "pack.json").read_text())
    output["parts"] = {name: {"bytes": part["archive_bytes"], "fetch_20_mbps_s": part["archive_bytes"] * 8 / 20_000_000} for name, part in pack["parts"].items()}
    for mode, readings in output["runs"].items():
        output["summary"][mode]["verification_claims"] = len(facts.get(mode.split("_")[0], ()))
        output["summary"][mode]["http_bytes"] = summary([r["http_bytes"] for r in readings])
        for stage in ("total", "through_verify", "through_show"):
            times = [r["stages"][stage] + r["http_bytes"] * 8 / 20_000_000 for r in readings if stage in r["stages"]]
            if times:
                output["summary"][mode][stage + "_at_20_mbps"] = summary(times)
    output["accepted_run_floor"] = repeats
    accepted = all(n == repeats for n in output["accepted_runs"].values()) if trial else counts_qualify(output["accepted_runs"])
    reading_verdict(output, accepted, full_hello=not (control or trial))
    filename = "reading-notes-control.json" if control else ("reading-probe.json" if trial else "reading.json")
    (origin / filename).write_text(json.dumps(output, indent=2) + "\n")
    print(json.dumps({k: v for k, v in output.items() if k != "runs"}, indent=2))
    if not output["reading_passed"]:
        raise SystemExit(1)

if __name__ == "__main__":
    main()
