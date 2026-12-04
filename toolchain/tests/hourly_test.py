"""The signer and its backup on the hourly machine."""
from publish_test import *


def fixture_backup(root, signer):
    backup, script = root / "backup", signer / "backup-command"
    backup.mkdir()
    script.write_text(f"#!{sys.executable}\n" + """
import hashlib
import os
from pathlib import Path
from shutil import copyfileobj
import sys
from tempfile import NamedTemporaryFile

args = [Path(p) for p in sys.argv[1:]]
if len(args) not in (2, 3):
    sys.exit(2)
ledger, records = args[0], args[1]
trust = args[2] if len(args) == 3 else None
backup = Path(os.environ["EXACT_TEST_BACKUP"])
def install(source):
    with source.open("rb") as file, NamedTemporaryFile(dir=backup, delete=False) as stage:
        copyfileobj(file, stage)
        stage.flush()
        os.fsync(stage.fileno())
    os.replace(stage.name, backup / source.name)

fd = os.open(backup, os.O_RDONLY)
for source in records.glob("*.json"):
    install(source)
os.fsync(fd)
install(ledger)
if trust is not None:
    install(trust)
os.fsync(fd)
os.close(fd)
if trust is not None:
    backed = (backup / trust.name).read_bytes()
    print(f"exact-trust-backup {hashlib.sha256(backed).hexdigest()}")
""")
    script.chmod(0o700)
    return {"EXACT_TOOLCHAIN_BACKUP_COMMAND": str(script), "EXACT_TEST_BACKUP": str(backup)}


class HourlySigner(unittest.TestCase):
    def test_signer_publishes_and_repairs_a_linux_stream(self):
        for target in dict.fromkeys(("x86_64-unknown-linux-gnu", TARGET)):
            with self.subTest(target=target), tempfile.TemporaryDirectory() as folder:
                s = Slice(Path(folder), update_schema())
                s.build(FIRST, 128, (("javascript", "bin/bun"),), target=target)
                s.qualify(FIRST, True)
                passed(s.publish(FIRST))
                head = s.head.read_bytes()
                assert s.signed(head)["target"] == target
                s.head.unlink()
                passed(s.repair())
                assert s.head.read_bytes() == head
                passed(s.withdraw(FIRST))
                assert [(r["sequence"], r["target"]) for r in s.rows()] == [(1, target), (2, target)]
                if target != TARGET:
                    s.client_refuses("toolchain.head-target")

    def test_records_and_archives_must_match_the_stream_target(self):
        target = "x86_64-unknown-linux-gnu"
        other = "aarch64-apple-darwin"
        with tempfile.TemporaryDirectory() as folder:
            s = Slice(Path(folder), update_schema())
            s.build(FIRST, 128, (), target=target)
            s.qualify(FIRST, True)
            passed(s.publish(FIRST))
            row = s.build(SECOND, 128, (), target=other)
            s.qualify(SECOND, True)
            before = snapshot(s.origin), snapshot(s.signer)
            refused(s.publish(SECOND), "toolchain.record-invalid")
            write(s.pack / "commits" / f"{SECOND}.json", dict(row, target=target))
            s.qualify(SECOND, True)
            refused_naming(s.publish(SECOND), "toolchain.manifest-mismatch", row["hash"] + ".tar.gz")
            assert before == (snapshot(s.origin), snapshot(s.signer))

    def test_ledger_required_before_first_signing(self):
        with tempfile.TemporaryDirectory() as folder:
            s, _ = fresh(folder)
            s.ledger.unlink(missing_ok=True)
            before = snapshot(s.signer), snapshot(s.origin)
            result = s.publish(FIRST)
            assert result.returncode != 0, "signed without a present ledger"
            refused(result, "toolchain.ledger-unavailable")
            assert before == (snapshot(s.signer), snapshot(s.origin))
            s.ledger.mkdir()
            refused(s.publish(FIRST), "toolchain.ledger-invalid")
            s.ledger.rmdir()
            s.ledger.touch(mode=0o600)
            passed(s.publish(FIRST))

    def test_incomplete_backup_stops_the_next_signature(self):
        with tempfile.TemporaryDirectory() as folder:
            s, _ = fresh(folder, (FIRST, SECOND, THIRD))
            script = Path(s.env["EXACT_TOOLCHAIN_BACKUP_COMMAND"])
            backup = Path(s.env["EXACT_TEST_BACKUP"])
            passed(s.publish(FIRST))
            old_head = s.head.read_bytes()
            assert (backup / s.ledger.name).exists(), "the configured backup did not run"
            assert (backup / s.ledger.name).read_bytes() == s.ledger.read_bytes()
            row, = s.rows()
            assert (backup / (row["record_sha256"] + ".json")).is_file()

            saved = script.read_text()
            script.write_text("#!/bin/sh\nexit 1\n")
            refused(s.publish(SECOND), "toolchain.backup-failed")
            assert [row["commit"] for row in s.rows()] == [FIRST, SECOND]
            assert s.head.read_bytes() == old_head
            script.write_text(saved)

            before = tuple(snapshot(p) for p in (s.signer, s.origin, backup))
            repair = s.repair()
            assert repair.returncode != 0, "repair served a row whose backup failed"
            refused(repair, "toolchain.backup-pending")
            assert before == tuple(snapshot(p) for p in (s.signer, s.origin, backup))
            result = s.publish(THIRD)
            assert result.returncode != 0, "signed after the previous backup failed"
            assert "toolchain.backup-pending:" in result.stderr, (
                f"expected toolchain.backup-pending, got {result.stderr.strip()}")
            refused(result, "toolchain.backup-pending")
            assert before == tuple(snapshot(p) for p in (s.signer, s.origin, backup))

            passed(command(BINS / "exact-toolchain-publish", "--backup", s.key, env=s.env))
            assert (backup / s.ledger.name).read_bytes() == s.ledger.read_bytes()
            passed(s.repair())
            passed(s.publish(THIRD))
            assert (backup / s.ledger.name).read_bytes() == s.ledger.read_bytes()

    def test_backup_refuses_a_short_restored_ledger(self):
        with tempfile.TemporaryDirectory() as folder:
            s, _ = fresh(folder)
            passed(s.publish(FIRST))
            old = s.ledger.read_bytes()
            passed(s.publish(SECOND))
            full = s.ledger.read_bytes()
            s.ledger.write_bytes(old)
            before = snapshot(s.signer), snapshot(s.origin)
            result = command(BINS / "exact-toolchain-publish", "--backup", s.key, env=s.env)
            assert result.returncode != 0, "backup accepted a ledger shorter than its receipt"
            refused(result, "toolchain.ledger-behind")
            refused(s.publish(FIRST), "toolchain.ledger-behind")
            refused(s.repair(), "toolchain.ledger-behind")
            assert before == (snapshot(s.signer), snapshot(s.origin))
            s.ledger.write_bytes(b" " + full)
            result = command(BINS / "exact-toolchain-publish", "--backup", s.key, env=s.env)
            assert result.returncode != 0, "backup accepted a different ledger prefix"
            refused(result, "toolchain.ledger-behind")


class HourlyQualification(unittest.TestCase):
    def test_hourly_tree_must_match_the_pack(self):
        with tempfile.TemporaryDirectory() as folder:
            s, _ = fresh(folder, (FIRST,))
            record = s.pack / "commits" / f"{FIRST}.json"
            pack = json.loads(record.read_bytes())
            write(record, dict(pack, tree="a" * 40))
            s.qualify(FIRST, True, tree="b" * 40)
            before = snapshot(s.origin), snapshot(s.signer)
            result = s.publish(FIRST)
            assert result.returncode != 0, "the signer qualified a different tree"
            refused(result, "toolchain.qualification-revision")
            assert before == (snapshot(s.origin), snapshot(s.signer))
            s.qualify(FIRST, True, tree="a" * 40)
            passed(s.publish(FIRST))

    def test_only_a_complete_hourly_run_can_qualify_the_pack(self):
        with tempfile.TemporaryDirectory() as folder:
            s, _ = fresh(folder)
            path = s.qual / f"{FIRST}.json"
            gate = {
                "schema": 1, "revision": FIRST, "scope": "default-features/current-host",
                "host_os": "linux", "host_arch": "x86_64", "gate": {"passed": True},
            }
            good = fixture_qualification(s, FIRST, True)
            bad_command = dict(good["commands"][0], status="failed", exit_code=1)
            before = snapshot(s.signer), snapshot(s.origin)
            for changed, code in (
                (gate, "qualification-gate-only"),
                ({key: value for key, value in good.items() if key != "record_sha256"},
                 "qualification-record"),
                (dict(good, status="interrupted"), "unqualified"),
                (dict(good, not_started=["fixture command"]), "unqualified"),
                (dict(good, failed_count=1), "unqualified"),
                (dict(good, skipped_count=1), "unqualified"),
                (dict(good, awaited_count=1), "unqualified"),
                (dict(good, refused_count=1), "unqualified"),
                (dict(good, commands=[]), "unqualified"),
                (dict(good, commands=[bad_command]), "unqualified"),
                (dict(good, commands=[dict(bad_command, status="skipped")]), "unqualified"),
                (dict(good, commands=[dict(bad_command, status="awaited")]), "unqualified"),
                (dict(good, record_sha256="0" * 64), "qualification-record"),
            ):
                with self.subTest(code=code, receipt=changed):
                    write(path, changed)
                    result = s.publish(FIRST)
                    assert result.returncode != 0, f"admitted {code}: {result.stdout}"
                    assert f"toolchain.{code}:" in result.stderr, result.stderr
                    assert FIRST in result.stderr, result.stderr
                    refused(result, f"toolchain.{code}")
                    assert before == (snapshot(s.signer), snapshot(s.origin))
            write(path, good)
            passed(s.publish(FIRST))


def fixture_qualification(s, commit, green):
    host = os.uname()
    host_os = "macos" if host.sysname == "Darwin" else host.sysname.lower()
    host_arch = "aarch64" if host.machine == "arm64" else host.machine
    req_path = s.qual / "required-qualification.json"
    write(req_path, {
        "required": [{"unit": "fixture", "host_os": host_os, "host_arch": host_arch, "capability_scope": ""}],
    })
    s.env["EXACT_TOOLCHAIN_REQUIRED_QUALIFICATION_SHA256"] = sha(req_path.read_bytes())
    packed = (s.pack / "commits" / f"{commit}.json").read_bytes()
    return {
        "schema": 1, "revision": commit, "tree": json.loads(packed)["tree"],
        "host_os": host_os, "host_arch": host_arch,
        "record_sha256": sha(packed),
        "status": "complete", "passed": green, "not_started": [],
        "passed_count": int(green), "failed_count": int(not green),
        "skipped_count": 0, "awaited_count": 0, "refused_count": 0,
        "commands": [{"command": "fixture command", "units": ["fixture"],
                      "exit_code": 0 if green else 1, "status": "passed" if green else "failed",
                      "execution": "shell"}],
    }


class HourlyPublication(unittest.TestCase):
    def test_hourly_publication_runbook(self):
        from https_test import hosted

        readme = Path(__file__).resolve().parents[1] / "README.md"
        _, heading, section = readme.read_text().partition("\n## Hourly publication\n")
        assert heading, "the hourly publication runbook is missing"
        _, fence, section = section.partition("\n```sh\n")
        assert fence, "the hourly publication commands are missing"
        pack_command, qualify_command, publish, backup = section.split("\n```", 1)[0].splitlines()
        assert "python3 toolchain/pack.py --hourly" in pack_command
        assert qualify_command == 'scripts/hourly --cache "$HOURLY_CACHE"'

        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            s = Slice(root, update_schema())
            prepared = os.environ.get("EXACT_TOOLCHAIN_TEST_PACK")
            if prepared:
                s.pack = Path(prepared).resolve()
                packed = json.loads((s.pack / "pack.json").read_bytes())
                bootstrap = s.pack / "exact-bootstrap"
            else:
                packed = s.build(FIRST, 8192, (("browser", "session/web/helper.mjs"),))
                bootstrap = BINS / "exact-bootstrap"
            commit = packed["commit"]
            write(s.app_file, {"toolchain": f"sha256:{'0' * 64}"})
            hourly_cache = root / "hourly-cache"
            s.qual = hourly_cache / "hourly"
            s.qual.mkdir(parents=True)
            record = fixture_qualification(s, commit, True)
            receipt = s.qual / f"{commit}.json"
            env = dict(s.env, PACK_DIR=str(s.pack), HOURLY_CACHE=str(hourly_cache),
                       STATIC_DIR=str(s.origin), COMMIT=commit, EXPECTED_HEAD="absent",
                       SIGNING_KEY=str(s.key), PUBLISHER=str(BINS / "exact-toolchain-publish"))

            def step(line):
                return command("/bin/sh", "-eu", "-c", line, env=env)

            keep = snapshot(s.signer), snapshot(s.origin)
            write(receipt, {field: value for field, value in record.items() if field != "record_sha256"})
            refused(step(publish), "toolchain.qualification-record")
            assert keep == (snapshot(s.signer), snapshot(s.origin))
            write(receipt, record)
            assert f"Published {commit} at sequence 1" in passed(step(publish))
            current = s.signed(s.head.read_bytes())
            assert current and current["commit"] == commit and current["record_sha256"] == record["record_sha256"]
            backed = Path(s.env["EXACT_TEST_BACKUP"])
            assert (backed / s.ledger.name).read_bytes() == s.ledger.read_bytes()
            record_name = f"{record['record_sha256']}.json"
            assert (backed / record_name).read_bytes() == (s.origin / "commits" / f"{commit}.json").read_bytes()
            assert "Backed up the signer ledger at sequence 1" in passed(step(backup))
            assert s.rows() == [current]

            with hosted(s) as server:
                passed(command(bootstrap, s.app, server.url, s.cache, "--", "update", env=s.env))
                assert s.pin() == f"sha256:{packed['hash']}"
                expected = {f"/stream/{row['hash']}.tar.gz" for row in (packed, *packed["parts"].values())}
                assert server.requests[:2] == ["/stream/head.json", f"/stream/commits/{commit}.json"]
                assert len(server.requests[2:]) == len(expected) and set(server.requests[2:]) == expected
                server.requests.clear()
                child = ["ops", "update", "--json"] if prepared else ["run"]
                output = passed(command(bootstrap, s.app, server.url, s.cache, "--", *child, env=s.env))
                assert ("update" if prepared else "pinned fixture ran") in output
                assert server.requests == []

    def test_bridged_publish_and_repair_backup_trust_floor(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            s = Slice(root, update_schema())
            s.build(FIRST, 128, ())
            s.qualify(FIRST, True)
            s.build(SECOND, 128, ())
            s.qualify(SECOND, True)

            trust_keys = root / "trust-keys"
            trust_keys.mkdir()
            for name in ("root.der", "targets.der", "ts.der"):
                passed(command("bun", "-e", FIXTURE_CRYPTO, "generate", trust_keys / name))
            trust_dir = root / "trust-roots"
            passed(command(
                BINS / "exact-toolchain-publish",
                "--trust-init", trust_dir, "exact.toolchain", "stable",
                trust_keys / "root.der", trust_keys / "targets.der", trust_keys / "ts.der",
                env=s.env,
            ))
            bridge = [
                "--trust-bridge",
                trust_dir / "root.1.txt",
                trust_keys / "targets.der",
                trust_keys / "ts.der",
            ]
            backup_dir = Path(s.env["EXACT_TEST_BACKUP"])
            trust_file = s.key.with_name(s.key.name + ".trust")

            # 1. A legacy 2-arg shell backup script that silently ignores the 3rd arg
            # MUST be refused on bridged publish before exposing origin metadata, leaving
            # backup pending until the backup executable is upgraded.
            legacy_script = s.signer / "legacy-backup-cmd"
            legacy_script.write_text("#!/bin/sh\ncp \"$1\" \"$EXACT_TEST_BACKUP/\" && exit 0\n")
            legacy_script.chmod(0o700)
            legacy_env = dict(s.env, EXACT_TOOLCHAIN_BACKUP_COMMAND=str(legacy_script))
            refused(command(
                BINS / "exact-toolchain-publish",
                s.pack, s.qual, s.origin, FIRST, "absent", s.key, *bridge,
                env=legacy_env,
            ), "toolchain.backup-failed")
            assert not s.head.exists()
            assert not (s.origin / "trust" / "targets.txt").exists()
            assert trust_file.is_file()
            refused(command(
                BINS / "exact-toolchain-publish",
                "--repair-head", s.origin, s.key, *bridge,
                env=s.env,
            ), "toolchain.backup-pending")

            # Upgrading back to standard `fixture_backup` completes `--backup` and repair.
            passed(command(BINS / "exact-toolchain-publish", "--backup", s.key, env=s.env))
            passed(command(
                BINS / "exact-toolchain-publish",
                "--repair-head", s.origin, s.key, *bridge,
                env=s.env,
            ))
            first_trust = trust_file.read_bytes()
            assert (backup_dir / trust_file.name).read_bytes() == first_trust

            # 2. Wipe signer ledger/records/trust and restore ONLY from standard `fixture_backup`;
            # bridged repair MUST succeed and back up the advanced `<key>.trust`.
            s.ledger.unlink()
            trust_file.unlink()
            shutil.rmtree(s.records)
            s.key.with_name(s.key.name + ".ledger.backup").unlink(missing_ok=True)
            s.key.with_name(s.key.name + ".trust.backup").unlink(missing_ok=True)
            shutil.copy2(backup_dir / s.ledger.name, s.ledger)
            shutil.copy2(backup_dir / trust_file.name, trust_file)
            s.records.mkdir()
            for src in backup_dir.glob("*.json"):
                shutil.copy2(src, s.records / src.name)
            passed(command(BINS / "exact-toolchain-publish", "--backup", s.key, env=s.env))

            passed(command(
                BINS / "exact-toolchain-publish",
                "--repair-head", s.origin, s.key, *bridge,
                env=s.env,
            ))
            repaired_trust = trust_file.read_bytes()
            assert repaired_trust != first_trust
            assert (backup_dir / trust_file.name).read_bytes() == repaired_trust

            # 3. Failing backup on a timestamp-only bridged repair (ledger unchanged, `<key>.trust`
            # advanced) MUST leave `toolchain.backup-pending` until `--backup` runs; restoring
            # an older `<key>.trust` MUST fail closed with `toolchain.ledger-behind`.
            refused(command(
                BINS / "exact-toolchain-publish",
                "--repair-head", s.origin, s.key, *bridge,
                env=legacy_env,
            ), "toolchain.backup-failed")
            refused(command(
                BINS / "exact-toolchain-publish",
                "--repair-head", s.origin, s.key, *bridge,
                env=s.env,
            ), "toolchain.backup-pending")
            passed(command(BINS / "exact-toolchain-publish", "--backup", s.key, env=s.env))
            # Finish pushing the backed-up timestamp floor forward onto the origin.
            passed(command(
                BINS / "exact-toolchain-publish",
                "--repair-head", s.origin, s.key, *bridge,
                env=s.env,
            ))
            advanced_trust = trust_file.read_bytes()
            assert (backup_dir / trust_file.name).read_bytes() == advanced_trust

            trust_file.write_bytes(first_trust)
            refused(command(BINS / "exact-toolchain-publish", "--backup", s.key, env=s.env), "toolchain.ledger-behind")
            trust_file.write_bytes(advanced_trust)

            # 4. Wipe and restore again from standard `fixture_backup`; next bridged publish succeeds.
            s.ledger.unlink()
            trust_file.unlink()
            shutil.rmtree(s.records)
            s.key.with_name(s.key.name + ".ledger.backup").unlink(missing_ok=True)
            s.key.with_name(s.key.name + ".trust.backup").unlink(missing_ok=True)
            shutil.copy2(backup_dir / s.ledger.name, s.ledger)
            shutil.copy2(backup_dir / trust_file.name, trust_file)
            s.records.mkdir()
            for src in backup_dir.glob("*.json"):
                shutil.copy2(src, s.records / src.name)
            passed(command(BINS / "exact-toolchain-publish", "--backup", s.key, env=s.env))

            expected_head = hashlib.sha256(s.head.read_bytes()).hexdigest()
            passed(command(
                BINS / "exact-toolchain-publish",
                s.pack, s.qual, s.origin, SECOND, expected_head, s.key, *bridge,
                env=s.env,
            ))
            second_trust = trust_file.read_bytes()
            assert second_trust != advanced_trust
            assert (backup_dir / trust_file.name).read_bytes() == second_trust

            # 5a. Interrupted FIRST bridged publish after ledger append and before `<key>.trust`
            # commit (exact durable state: seq 1 in ledger + records, no `<key>.trust`, no
            # `<origin>/trust/`): `--backup` + `--repair-head --trust-bridge` completes adoption.
            with tempfile.TemporaryDirectory() as adopt_dir:
                aroot = Path(adopt_dir)
                a = Slice(aroot, update_schema())
                a.build(FIRST, 128, ())
                a.qualify(FIRST, True)
                akeys = aroot / "trust-keys"
                akeys.mkdir()
                for name in ("root.der", "targets.der", "ts.der"):
                    passed(command("bun", "-e", FIXTURE_CRYPTO, "generate", akeys / name))
                aroots = aroot / "trust-roots"
                passed(command(
                    BINS / "exact-toolchain-publish",
                    "--trust-init", aroots, "exact.toolchain", "stable",
                    akeys / "root.der", akeys / "targets.der", akeys / "ts.der",
                    env=a.env,
                ))
                abridge = [
                    "--trust-bridge",
                    aroots / "root.1.txt",
                    akeys / "targets.der",
                    akeys / "ts.der",
                ]
                # 5b. Real first `--trust-bridge` publish whose backup command fails MUST
                # commit `<key>.trust` while leaving ZERO files in `<origin>/trust/` and no
                # `head.json`; fixing backup + `--backup` + `--repair-head --trust-bridge` recovers.
                fail_cmd = a.signer / "fail-backup"
                fail_cmd.write_text("#!/bin/sh\nexit 1\n")
                fail_cmd.chmod(0o700)
                refused(command(
                    BINS / "exact-toolchain-publish",
                    a.pack, a.qual, a.origin, FIRST, "absent", a.key, *abridge,
                    env=dict(a.env, EXACT_TOOLCHAIN_BACKUP_COMMAND=str(fail_cmd)),
                ), "toolchain.backup-failed")
                assert not (a.origin / "trust").exists()
                assert not a.head.exists()
                assert a.key.with_name(a.key.name + ".trust").is_file()
                # Also simulate the earlier crash window where the process died right after
                # `ledger.append` and BEFORE `trust_ledger.commit` (no `<key>.trust`, no `trust/`).
                a.key.with_name(a.key.name + ".trust").unlink()
                passed(command(BINS / "exact-toolchain-publish", "--backup", a.key, env=a.env))
                passed(command(
                    BINS / "exact-toolchain-publish",
                    "--repair-head", a.origin, a.key, *abridge,
                    env=a.env,
                ))
                assert (a.origin / "trust" / "root.1.txt").is_file()
                assert (a.origin / "trust" / ".trust-active.1.txt").is_file()
                assert a.key.with_name(a.key.name + ".trust").is_file()
                assert (Path(a.env["EXACT_TEST_BACKUP"]) / (a.key.name + ".trust")).is_file()

    def test_rotate_root_refused_when_head_lags_targets_and_expired_signed_head_recovers(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            s = Slice(root, update_schema())
            s.build(FIRST, 128, ())
            s.qualify(FIRST, True)
            s.build(SECOND, 128, ())
            s.qualify(SECOND, True)

            trust_keys = root / "trust-keys"
            trust_keys.mkdir()
            for name in ("r1.der", "r2.der", "t1.der", "t2.der", "ts1.der", "ts2.der"):
                passed(command("bun", "-e", FIXTURE_CRYPTO, "generate", trust_keys / name))
            trust_roots = root / "trust-roots"
            passed(command(
                BINS / "exact-toolchain-publish",
                "--trust-init", trust_roots, "exact.toolchain", "stable",
                trust_keys / "r1.der", trust_keys / "t1.der", trust_keys / "ts1.der",
                env=s.env,
            ))
            bridge1 = ["--trust-bridge", trust_roots / "root.1.txt", trust_keys / "t1.der", trust_keys / "ts1.der"]
            passed(command(BINS / "exact-toolchain-publish", s.pack, s.qual, s.origin, FIRST, "absent", s.key, *bridge1, env=s.env))
            head1_bytes = s.head.read_bytes()
            head1_hash = hashlib.sha256(head1_bytes).hexdigest()
            passed(command(BINS / "exact-toolchain-publish", s.pack, s.qual, s.origin, SECOND, head1_hash, s.key, *bridge1, env=s.env))
            trust_dir = s.origin / "trust"

            # 1. Simulate crash after `trust.install()` (seq 2) before `expose()` (`head.json` still seq 1):
            # `--trust-rotate-root` into `<origin>/trust` MUST refuse BEFORE exposing `root.2.txt`.
            head2_saved = s.head.read_bytes()
            s.head.write_bytes(head1_bytes)
            refused(command(
                BINS / "exact-toolchain-publish",
                "--trust-rotate-root", trust_dir, trust_dir / "root.1.txt",
                trust_keys / "r1.der", trust_keys / "r2.der",
                trust_keys / "t2.der", trust_keys / "ts2.der",
                env=s.env,
            ), "toolchain.trust-refused")
            assert not (trust_dir / "root.2.txt").exists()

            # Tampered `targets.txt` failing signature verification against root v1 MUST be refused.
            saved_targets = (trust_dir / "targets.txt").read_bytes()
            (trust_dir / "targets.txt").write_bytes(saved_targets.replace(b"sig ", b"sig 0"))
            refused(command(
                BINS / "exact-toolchain-publish",
                "--trust-rotate-root", trust_dir, trust_dir / "root.1.txt",
                trust_keys / "r1.der", trust_keys / "r2.der",
                trust_keys / "t2.der", trust_keys / "ts2.der",
                env=s.env,
            ), "toolchain.trust-refused")
            (trust_dir / "targets.txt").write_bytes(saved_targets)

            # Missing `targets.txt` (or wiped metadata) on a live origin MUST refuse rotation.
            saved_targets = (trust_dir / "targets.txt").read_bytes()
            (trust_dir / "targets.txt").unlink()
            refused(command(
                BINS / "exact-toolchain-publish",
                "--trust-rotate-root", trust_dir, trust_dir / "root.1.txt",
                trust_keys / "r1.der", trust_keys / "r2.der",
                trust_keys / "t2.der", trust_keys / "ts2.der",
                env=s.env,
            ), "toolchain.trust-refused")
            (trust_dir / "targets.txt").write_bytes(saved_targets)
            s.head.write_bytes(head1_bytes)

            # Plain `--repair-head` finishes exposing seq 2 `head.json`, unblocking rotation.
            passed(command(BINS / "exact-toolchain-publish", "--repair-head", s.origin, s.key, env=s.env))
            passed(command(
                BINS / "exact-toolchain-publish",
                "--trust-rotate-root", trust_dir, trust_dir / "root.1.txt",
                trust_keys / "r1.der", trust_keys / "r2.der",
                trust_keys / "t2.der", trust_keys / "ts2.der",
                env=s.env,
            ))
            assert (trust_dir / "root.2.txt").is_file()

            # Wiping head.json, commits/, targets.txt, timestamp.txt, and .trust-active.*
            # while root.1.txt and root.2.txt remain in `<origin>/trust` MUST still refuse
            # `--trust-rotate-root <origin>/trust` (never linking `root.3.txt` without a v2 checkpoint).
            wiped_origin = root / "wiped-live-origin"
            wiped_trust = wiped_origin / "trust"
            wiped_trust.mkdir(parents=True)
            shutil.copy2(trust_dir / "root.1.txt", wiped_trust / "root.1.txt")
            shutil.copy2(trust_dir / "root.2.txt", wiped_trust / "root.2.txt")
            r3_key = trust_keys / "r3.der"
            passed(command("bun", "-e", FIXTURE_CRYPTO, "generate", r3_key))
            refused(command(
                BINS / "exact-toolchain-publish",
                "--trust-rotate-root", wiped_trust, wiped_trust / "root.2.txt",
                trust_keys / "r2.der", r3_key,
                trust_keys / "t2.der", trust_keys / "ts2.der",
                env=s.env,
            ), "toolchain.trust-refused")
            assert not (wiped_trust / "root.3.txt").exists()

            # `.` inside `<origin>/trust` and case-folded `<origin>/Trust` MUST ALSO enforce
            # both `--trust-init` and live `--trust-rotate-root` guards.
            refused(command(
                BINS / "exact-toolchain-publish",
                "--trust-rotate-root", ".", wiped_trust / "root.2.txt",
                trust_keys / "r2.der", r3_key,
                trust_keys / "t2.der", trust_keys / "ts2.der",
                env=s.env,
                cwd=wiped_trust,
            ), "toolchain.trust-refused")
            assert not (wiped_trust / "root.3.txt").exists()
            refused(command(
                BINS / "exact-toolchain-publish",
                "--trust-rotate-root", wiped_origin / "Trust", wiped_trust / "root.2.txt",
                trust_keys / "r2.der", r3_key,
                trust_keys / "t2.der", trust_keys / "ts2.der",
                env=s.env,
            ), "toolchain.trust-refused")
            assert not (wiped_trust / "root.3.txt").exists()
            missing_trust_origin = root / "missing-trust-origin"
            missing_trust_origin.mkdir()
            refused(command(
                BINS / "exact-toolchain-publish",
                "--trust-rotate-root", missing_trust_origin / "Trust", wiped_trust / "root.2.txt",
                trust_keys / "r2.der", r3_key,
                trust_keys / "t2.der", trust_keys / "ts2.der",
                env=s.env,
            ), "toolchain.trust-refused")
            assert not (missing_trust_origin / "Trust").exists()
            assert not (missing_trust_origin / "trust").exists()

            empty_origin_trust = root / "empty-cwd-origin" / "trust"
            empty_origin_trust.mkdir(parents=True)
            refused(command(
                BINS / "exact-toolchain-publish",
                "--trust-init", ".", "exact.toolchain", "stable",
                trust_keys / "r1.der", trust_keys / "t1.der", trust_keys / "ts1.der",
                env=s.env,
                cwd=empty_origin_trust,
            ), "toolchain.trust-refused")
            assert not (empty_origin_trust / "root.1.txt").exists()
            refused(command(
                BINS / "exact-toolchain-publish",
                "--trust-init", empty_origin_trust.parent / "Trust", "exact.toolchain", "stable",
                trust_keys / "r1.der", trust_keys / "t1.der", trust_keys / "ts1.der",
                env=s.env,
            ), "toolchain.trust-refused")
            assert not (empty_origin_trust / "root.1.txt").exists()

        # 2. Short-lived SignedHead crash before `trust.install()`, resumed AFTER expiry:
        # bridged `--repair-head` recovers without deadlock, then fresh publish supersedes.
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            s = Slice(root, update_schema())
            s.build(FIRST, 128, ())
            s.qualify(FIRST, True)
            s.build(SECOND, 128, ())
            s.qualify(SECOND, True)

            trust_keys = root / "trust-keys"
            trust_keys.mkdir()
            for name in ("r1.der", "t1.der", "ts1.der"):
                passed(command("bun", "-e", FIXTURE_CRYPTO, "generate", trust_keys / name))
            trust_dir = root / "signed-head-roots"
            passed(command(
                BINS / "exact-toolchain-publish",
                "--trust-init", trust_dir, "exact.toolchain", "stable",
                trust_keys / "r1.der", trust_keys / "t1.der", trust_keys / "ts1.der",
                "signed-head:1",
                env=s.env,
            ))
            bridge = ["--trust-bridge", trust_dir / "root.1.txt", trust_keys / "t1.der", trust_keys / "ts1.der"]
            passed(command(BINS / "exact-toolchain-publish", s.pack, s.qual, s.origin, FIRST, "absent", s.key, *bridge, env=s.env))
            head1_bytes = s.head.read_bytes()
            head1_hash = hashlib.sha256(head1_bytes).hexdigest()
            trust1_snapshot = {p.name: p.read_bytes() for p in (s.origin / "trust").iterdir() if p.is_file()}

            # Publish seq 2, then rewind origin `head.json` and `trust/` back to seq 1 to
            # simulate a crash AFTER ledger + `<key>.trust` + backup committed and BEFORE `trust.install()`.
            passed(command(BINS / "exact-toolchain-publish", s.pack, s.qual, s.origin, SECOND, head1_hash, s.key, *bridge, env=s.env))
            s.head.write_bytes(head1_bytes)
            for p in list((s.origin / "trust").iterdir()):
                if p.is_file():
                    p.unlink()
            for name, data in trust1_snapshot.items():
                (s.origin / "trust" / name).write_bytes(data)

            # Wait past the 1s `signed-head:1` validity window so seq 2's targets are expired.
            time.sleep(2.1)
            passed(command(BINS / "exact-toolchain-publish", "--repair-head", s.origin, s.key, *bridge, env=s.env))
            head2_hash = hashlib.sha256(s.head.read_bytes()).hexdigest()
            assert head2_hash != head1_hash
            # Now publish fresh unexpired seq 3 cleanly.
            passed(command(BINS / "exact-toolchain-publish", "--withdraw", s.qual, s.origin, FIRST, head2_hash, s.key, *bridge, env=s.env))

        # 3. Signer commits N+1 under v1 (`t1`) and crashes before `trust.install()`,
        # then live origin rotates to root v2 with a NEW targets key (`t2`):
        # bridged `--repair-head` with root v2 supersedes cleanly at N+2 (zero equivocation at N+1).
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            s = Slice(root, update_schema())
            s.build(FIRST, 128, ())
            s.qualify(FIRST, True)
            s.build(SECOND, 128, ())
            s.qualify(SECOND, True)

            trust_keys = root / "trust-keys"
            trust_keys.mkdir()
            for name in ("r1.der", "r2.der", "t1.der", "t2.der", "ts1.der", "ts2.der"):
                passed(command("bun", "-e", FIXTURE_CRYPTO, "generate", trust_keys / name))
            trust_roots = root / "trust-roots"
            passed(command(
                BINS / "exact-toolchain-publish",
                "--trust-init", trust_roots, "exact.toolchain", "stable",
                trust_keys / "r1.der", trust_keys / "t1.der", trust_keys / "ts1.der",
                env=s.env,
            ))
            bridge1 = ["--trust-bridge", trust_roots / "root.1.txt", trust_keys / "t1.der", trust_keys / "ts1.der"]
            passed(command(BINS / "exact-toolchain-publish", s.pack, s.qual, s.origin, FIRST, "absent", s.key, *bridge1, env=s.env))
            head1_bytes = s.head.read_bytes()
            head1_hash = hashlib.sha256(head1_bytes).hexdigest()
            trust1_snapshot = {p.name: p.read_bytes() for p in (s.origin / "trust").iterdir() if p.is_file()}

            # Commit seq 2 to ledger + `<key>.trust` + backup, then rewind origin to seq 1
            # to simulate a crash before `trust.install()`.
            passed(command(BINS / "exact-toolchain-publish", s.pack, s.qual, s.origin, SECOND, head1_hash, s.key, *bridge1, env=s.env))
            s.head.write_bytes(head1_bytes)
            for p in list((s.origin / "trust").iterdir()):
                if p.is_file():
                    p.unlink()
            for name, data in trust1_snapshot.items():
                (s.origin / "trust" / name).write_bytes(data)

            # Rotate live origin to root v2 with a different targets key (`t2`).
            trust_dir = s.origin / "trust"
            passed(command(
                BINS / "exact-toolchain-publish",
                "--trust-rotate-root", trust_dir, trust_dir / "root.1.txt",
                trust_keys / "r1.der", trust_keys / "r2.der",
                trust_keys / "t2.der", trust_keys / "ts2.der",
                env=s.env,
            ))
            assert (trust_dir / "root.2.txt").is_file()

            # Repair under v1 is refused as a root downgrade; repair under v2 supersedes
            # cleanly to sequence 3 (preserving commit SECOND with zero equivocation at seq 2).
            refused(command(BINS / "exact-toolchain-publish", "--repair-head", s.origin, s.key, *bridge1, env=s.env), "toolchain.trust-refused")
            bridge2 = ["--trust-bridge", trust_dir / "root.2.txt", trust_keys / "t2.der", trust_keys / "ts2.der"]
            passed(command(BINS / "exact-toolchain-publish", "--repair-head", s.origin, s.key, *bridge2, env=s.env))
            repaired_head = s.signed(s.head.read_bytes())
            assert repaired_head["sequence"] == 3 and repaired_head["commit"] == SECOND
            assert (trust_dir / ".trust-active.2.txt").is_file()
            assert not (trust_dir / ".trust-active.1.txt").exists()
