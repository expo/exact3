"""Acceptance checks for update and publication invariants."""
from publish_test import *
from select import select
import stat


class Hardening(unittest.TestCase):
    @unittest.skipUnless(BINS.name == "release" and shutil.which("strings"), "needs release binaries and strings")
    def test_release_has_no_test_switches(self):
        switches = ("EXACT_TOOLCHAIN_TEST_LOOPBACK_HTTP", "EXACT_TOOLCHAIN_DEV_ROOT_PATH",
                    "EXACT_TOOLCHAIN_CA_BUNDLE", "EXACT_TOOLCHAIN_HOLD",
                    "EXACT_TOOLCHAIN_WORK_COUNTS")
        found = {}
        for binary in ("exact", "exact-bootstrap", "exact-toolchain-publish"):
            strings = passed(command("strings", BINS / binary))
            names = [name for name in switches if name in strings]
            if names:
                found[binary] = names
        assert not found, f"release binaries retained test switches: {found}"

    def test_refused_apply_keeps_the_retained_marker(self):
        with tempfile.TemporaryDirectory() as folder:
            s, packs = fresh(folder, (FIRST,), names=(("javascript", "bin/bun"),))
            passed(s.publish(FIRST))
            original = s.app_file.read_bytes()
            passed(s.update())
            s.app_file.write_bytes(original)
            core = packs[FIRST]
            marker = s.cache / core["hash"] / ".complete.json"
            marker.write_bytes(b"{}")
            part = s.cache / core["parts"]["javascript"]["hash"] / ".complete.json"
            saved = part.read_bytes()
            part.unlink()
            before = cache_digest(s.cache), snapshot(s.app)
            for run in (s.update, lambda: s.bootstrap("update")):
                refused(run(), "toolchain.incomplete-cache")
                assert (cache_digest(s.cache), snapshot(s.app)) == before, "a refused apply changed the cache digest"
            part.write_bytes(saved)
            passed(s.update())
            assert marker.read_bytes() != b"{}"

    @unittest.skipUnless(COUNTS or (sys.platform == "linux" and shutil.which("strace")),
                         "needs a pin commit hold or Linux strace")
    def test_aborted_apply_keeps_the_retained_marker(self):
        with tempfile.TemporaryDirectory() as folder:
            s, packs = fresh(folder, (FIRST,))
            passed(s.publish(FIRST))
            original = s.app_file.read_bytes()
            passed(s.update())
            s.app_file.write_bytes(original)
            marker = s.cache / packs[FIRST]["hash"] / ".complete.json"
            marker.write_bytes(b"{}")
            argv = [BINS / "exact-bootstrap", s.app, s.origin, s.cache, "--", "update"]
            if COUNTS:
                hold = Path(folder) / "pin-hold"
                os.mkfifo(hold)
                cache = cache_digest(s.cache)
                pending = subprocess.Popen(argv, env=dict(s.env, EXACT_TOOLCHAIN_HOLD=str(hold)),
                                           stderr=subprocess.PIPE)
                try:
                    lock_marker(pending, "toolchain-hold pin")
                finally:
                    pending.terminate()
                    pending.communicate(timeout=10)
                assert pending.returncode < 0
            else:
                result, trace = traced(Path(folder), argv, s.env)
                passed(result)
                boundary = durable_rename(trace, s.app_file, s.app)
                s.app_file.write_bytes(original)
                marker.write_bytes(b"{}")
                cache = cache_digest(s.cache)
                crash_at(Path(folder), argv, s.env, boundary, s.app_file)
            assert cache_digest(s.cache) == cache
            assert s.app_file.read_bytes() == original

    @unittest.skipUnless(sys.platform == "linux" and shutil.which("strace"), "needs strace")
    def test_directory_source_is_opened_by_resolved_path(self):
        with tempfile.TemporaryDirectory() as folder:
            s, _ = fresh(folder, (FIRST,))
            passed(s.publish(FIRST))
            # The alias is an ancestor so that the no-follow open alone would admit it.
            top = Path(folder) / "top"
            top.symlink_to(s.origin.parent, target_is_directory=True)
            spelt = top / s.origin.name
            log = Path(folder) / "source-open"
            passed(command("strace", "-qq", "-f", "-s", "512", "-o", log,
                           "-e", "trace=openat,openat2",
                           BINS / "exact-bootstrap", s.app, spelt, s.cache, "--", "update", "--check",
                           env=s.env))
            opens = [line for line in log.read_text().splitlines() if "O_DIRECTORY" in line]
            assert not any(f'"{spelt}"' in line for line in opens), "the client opened the operator's spelling"
            assert any(f'"{s.origin}"' in line for line in opens), opens

    @unittest.skipUnless(sys.platform == "linux" and shutil.which("strace"), "needs strace")
    def test_directory_origin_read_has_a_deadline(self):
        with tempfile.TemporaryDirectory() as folder:
            s, _ = fresh(folder, (FIRST,))
            passed(s.publish(FIRST))
            log = Path(folder) / "directory-read"
            trace = ("strace", "-qq", "-f", "-P", s.head, "-o", log, "-e", "trace=read",
                     "-e", "inject=read:delay_enter=600ms",
                     BINS / "exact-bootstrap", s.app, s.origin, s.cache, "--", "update")
            control = command(*trace, "--check", env=s.env)
            passed(control)
            assert "(DELAYED)" in log.read_text(), log.read_text()
            before = snapshot(s.app), snapshot(s.cache)
            env = dict(s.env, EXACT_TOOLCHAIN_FETCH_TIMEOUT_MS="250")
            result = command(*trace, env=env)
            assert "toolchain.origin-timeout: head.json:" in result.stderr, "the directory read outlived its deadline"
            refused(result, "toolchain.origin-timeout")
            assert before == (snapshot(s.app), snapshot(s.cache))
            passed(s.update())

    def test_check_keeps_the_verified_head(self):
        with tempfile.TemporaryDirectory() as folder:
            s, packs = fresh(folder)
            passed(s.publish(FIRST))
            passed(s.publish(SECOND))
            before = s.pin(), snapshot(s.cache)
            head = json.loads(s.head.read_bytes())
            for check in (lambda: s.update("--check"), lambda: s.bootstrap("update", "--check")):
                passed(check())
                config = json.loads(s.app_file.read_bytes())
                assert config.get("toolchainVerifiedRelease") == {
                    "sequence": 2, "head_sha256": sha(signed_message(head).encode()),
                    "signed_at": head["signed_at"],
                }, "check did not durably record the verified head"
                assert (s.pin(), snapshot(s.cache)) == before
                write(s.app_file, {"toolchain": s.pin()})
            passed(s.update("--check"))
            applied = update_result(s.update(), s.schema)
            assert applied["status"] == "updated" and s.pin() == f"sha256:{packs[SECOND]['hash']}"

    def test_old_head_has_a_distinct_check_status(self):
        with tempfile.TemporaryDirectory() as folder:
            s, _ = fresh(folder, (FIRST,))
            passed(s.publish(FIRST))
            passed(s.update("--check"))
            # Give the fixture an old signed time before checking it from a fresh app.
            write(s.app_file, {"toolchain": s.pin()})
            s.sign_head(dict(json.loads(s.head.read_bytes()), signed_at=1))
            cli = s.update("--check")
            bootstrap = s.bootstrap("update", "--check")
            assert cli.returncode == bootstrap.returncode == 1, "old head check did not exit 1"
            assert json.loads(cli.stdout)["exit_code"] == 1
            assert "origin may be withholding newer releases" in bootstrap.stdout
            assert " s old" in bootstrap.stdout and "confirm" in bootstrap.stdout
            passed(s.update())
            s.head.unlink()
            assert s.update("--check").returncode != 1
            assert s.bootstrap("update", "--check").returncode == 3

    @unittest.skipUnless(sys.platform == "linux" and shutil.which("strace"), "needs strace")
    def test_private_stage_at_creation(self):
        for mask in ("0002", "0000"):
            with self.subTest(umask=mask), tempfile.TemporaryDirectory() as folder:
                s, packs = fresh(folder, (FIRST,))
                passed(s.publish(FIRST))
                trace = Path(folder) / "mkdirs"
                passed(command(
                    "sh", "-c", 'umask "$1"; shift; exec "$@"', "sh", mask,
                    "strace", "-qq", "-s", "512", "-e", "trace=mkdir,mkdirat,openat", "-o", trace,
                    BINS / "exact-bootstrap", s.app, s.origin, s.cache, "--", "update",
                    env=s.env,
                ))
                lines = trace.read_text().splitlines()
                creates = [line.split(", ")[-1].split(")")[0] for line in lines
                           if line.startswith("mkdir") and ".stage" in line and line.endswith("= 0")]
                assert len(creates) == 3, creates
                assert creates == ["0700"] * 3, f"stage directories requested nonprivate modes: {creates}"
                writes = [line.split(", ")[-1].split(")")[0] for line in lines
                          if ".stage" in line and "O_CREAT" in line]
                assert writes == ["0600"] * 5, f"stage files requested nonprivate modes: {writes}"
                installed = s.cache / packs[FIRST]["hash"]
                assert all(p.stat().st_mode & (0o077 if p.is_dir() else 0o022) == 0
                           for p in installed.rglob("*"))

def lock_marker(pending, marker):
    captured = bytearray()
    deadline = time.monotonic() + 10
    fd = pending.stderr.fileno()
    while select([fd], [], [], max(0, deadline - time.monotonic()))[0]:
        data = os.read(fd, 1)
        if not data:
            break
        captured.extend(data)
        if data == b"\n" and captured.splitlines()[-1].startswith(marker.encode()):
            return captured.decode()
    raise AssertionError("no pre-lock stage was reached")


def stream_failures(result, codes):
    """What the selected stream did not do: run as one test, unskipped, meeting each family."""
    failures = []
    if result.testsRun != 1 or result.skipped:
        failures.append(f"the stream ran {result.testsRun} tests and skipped {len(result.skipped)}")
    return failures + [f"the stream met no {code} refusal" for code in STREAM_REFUSALS if code not in codes]


class Selection(unittest.TestCase):
    def test_stream_selection_refuses_a_missing_run_or_family(self):
        ran = unittest.TestResult()
        ran.testsRun = 1
        assert stream_failures(ran, STREAM_REFUSALS) == []
        assert stream_failures(unittest.TestResult(), STREAM_REFUSALS) == ["the stream ran 0 tests and skipped 0"]
        ran.skipped.append((self, "seeded"))
        assert stream_failures(ran, STREAM_REFUSALS) == ["the stream ran 1 tests and skipped 1"]
        ran.skipped.clear()
        for code in STREAM_REFUSALS:
            met = [other for other in STREAM_REFUSALS if other != code]
            assert stream_failures(ran, met) == [f"the stream met no {code} refusal"]


def check_kept_pin_and_files(before, after):
    before, after = before.copy(), after.copy()
    old_mode, old_bytes = before.pop("app.json")
    new_mode, new_bytes = after.pop("app.json")
    assert before == after and old_mode == new_mode
    old, new = json.loads(old_bytes), json.loads(new_bytes)
    old.pop("toolchainVerifiedRelease", None)
    new.pop("toolchainVerifiedRelease", None)
    assert old == new


def cache_digest(root):
    digest = hashlib.sha256()
    if root.exists() or root.is_symlink():
        for path in (root, *sorted(root.rglob("*"))):
            mode = path.lstat().st_mode
            data = os.fsencode(os.readlink(path)) if stat.S_ISLNK(mode) else (
                path.read_bytes() if stat.S_ISREG(mode) else b"")
            digest.update(json.dumps([str(path.relative_to(root)), mode, len(data)]).encode() + b"\x00")
            digest.update(data)
    return digest.hexdigest()
