"""Worker and publisher invariants. Run with python3 toolchain/tests/mobile_products.py."""
import hashlib
import json
import shlex
from pathlib import Path
import sys
import tarfile
import tempfile
from types import SimpleNamespace
from unittest.mock import patch
import unittest
from zipfile import ZipFile

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import mobile_release as release
import mobile_worker as worker
import expo_handoff as expo


class Products(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.app = self.root / "shop"
        self.app.mkdir()
        (self.app / "app.contract").write_text("component Shop:\n  view:\n    text \"Hi\"\n")
        (self.app / "app.json").write_text('{"app":{"id":"dev.exact.shop","name":"Shop"}}')
        self.source = release.source_id(self.app)

    def test_input_must_bind_approved_source_and_every_byte(self):
        prepared = self.root / "worker"
        prepared.mkdir()
        (prepared / "base.zip").write_bytes(b"first")
        approval = release.seal(prepared, {"source": self.source, "platform": "android"})
        release.verify(prepared, approval)
        for name in ("base.zip", "extra", "input.json"):
            p = prepared / name
            saved = p.read_bytes() if p.exists() else None
            p.write_bytes(b"changed")
            with self.assertRaises(ValueError):
                release.verify(prepared, approval)
            if saved is None:
                p.unlink()
            else:
                p.write_bytes(saved)
        with self.assertRaises(ValueError):
            release.verify(prepared, "0" * 64)
        (self.app / "app.contract").write_text("different")
        self.assertNotEqual(self.source, release.source_id(self.app))

    def test_links_are_refused(self):
        (self.app / "other.contract").symlink_to("app.contract")
        with self.assertRaises(ValueError):
            release.source_id(self.app)

    def test_archive_rejects_duplicate_and_escaping_paths(self):
        for name in ["../escape", "/absolute", "two/../entries", r"a\b"]:
            archive = self.root / "bad.zip"
            with ZipFile(archive, "w") as z:
                z.writestr(name, b"bad")
            with self.assertRaises(ValueError):
                release.members(archive)
        with self.assertWarns(UserWarning):
            with ZipFile(archive, "w") as z:
                z.writestr("same", b"one")
                z.writestr("same", b"two")
        with self.assertRaises(ValueError):
            release.members(archive)

    def test_no_overwrite_on_failure_or_success(self):
        out = self.root / "new"
        with self.assertRaises(ValueError):
            with release.publish(out) as d:
                (d / "app.aab").write_bytes(b"partial")
                raise ValueError("stop")
        self.assertFalse(out.exists())
        out.mkdir()
        with self.assertRaises(FileExistsError):
            with release.publish(out):
                self.fail("must refuse existing destinations")

    def test_preview_does_not_accept_a_simulator_or_empty_ipa(self):
        p = self.root / "preview.ipa"
        with ZipFile(p, "w") as z:
            z.writestr("Payload/Fake.app/Info.plist", b"fake")
        with self.assertRaises(ValueError):
            expo.preview(p)

    def test_submission_names_an_explicit_artifact_and_profile(self):
        command = expo.submit_command("android", "Shop.aab")
        self.assertEqual(command[command.index("--profile") + 1], "exact")
        self.assertEqual(command[command.index("--path") + 1], "Shop.aab")
        self.assertNotIn("--latest", command)


    def fake_receipt(self, platform="android", rehearsal=False):
        root = self.root / platform
        root.mkdir()
        name = "app.aab" if platform == "android" else "app.ipa"
        (root / name).write_bytes(b"synthetic package")
        (root / "symbols.zip").write_bytes(b"synthetic symbols")
        record = dict(platform=platform, id="dev.exact.shop", version="1.0", build="2",
                      product="android" if platform == "android" else "ios-archive",
                      schema=1, plan="plan", native="identity", rehearsal=rehearsal,
                      source="private", files=release.inventory(root))
        data = release.encode(record)
        (root / "receipt.json").write_bytes(data)
        return SimpleNamespace(input=root, expect=release.digest(data), service="submit",
                               project_id="11111111-1111-4111-8111-111111111111",
                               slug="sample", app_id=record["id"], asc_id=None,
                               out=self.root / (platform + "-submit"))

    def test_refuse_rehearsal_and_mismatched_app_or_symbols(self):
        with self.assertRaisesRegex(ValueError, "rehearsal"):
            expo.prepare(self.fake_receipt(rehearsal=True))
        args = self.fake_receipt("ios")
        with self.assertRaisesRegex(ValueError, "App Store Connect"):
            expo.prepare(args)
        args.asc_id = "123456"
        args.app_id = "other"
        with self.assertRaisesRegex(ValueError, "app ID"):
            expo.prepare(args)
        args.app_id = "dev.exact.shop"
        for name in ("symbols.zip", "app.ipa"):
            file = args.input / name
            saved = file.read_bytes()
            file.write_bytes(b"changed")
            with self.assertRaises(ValueError):
                expo.observe(args.input, args.expect)
            with self.assertRaises(ValueError):
                expo.prepare(args)
            self.assertFalse(args.out.exists())
            file.write_bytes(saved)
        self.assertNotIn("source", expo.observe(args.input, args.expect))
        result = expo.prepare(args)
        self.assertEqual(result["status"], "recipe")
        self.assertEqual(result["argv"][-1], "app.ipa")

    def test_isolated_internal_submission_profile(self):
        args = self.fake_receipt()
        args.project_id = "wrong"
        with self.assertRaises(ValueError):
            expo.prepare(args)
        args.project_id = "11111111-1111-4111-8111-111111111111"
        recipe = expo.prepare(args)
        self.assertEqual(recipe["argv"], expo.submit_command("android", "app.aab"))
        self.assertEqual(set(recipe["files"]), {"eas.json", "app.json", "package.json", "app.aab"})
        config = json.loads((args.out / "eas.json").read_bytes())
        self.assertEqual(config["submit"]["exact"]["android"]["track"], "internal")
        self.assertEqual(config["submit"]["exact"]["android"]["releaseStatus"], "draft")
        check_args = SimpleNamespace(service="verify", input=args.out, expect=recipe["expect"])
        self.assertEqual(expo.prepare(check_args)["status"], "verified")
        (args.out / "app.json").write_text("{}")
        with self.assertRaises(ValueError):
            expo.prepare(check_args)

    def test_apple_worker_resolves_the_sdk_toolchain_from_the_checkout(self):
        # A job can start outside the checkout with a different default Rust.
        with patch("mobile_worker.subprocess.run") as invocation:
            invocation.return_value = SimpleNamespace(returncode=1, stdout=b"")
            with self.assertRaisesRegex(ValueError, "device host"):
                worker.ios_payload(self.app, self.root, self.root, {})
        self.assertEqual(invocation.call_args.kwargs["cwd"], worker.ROOT)
        self.assertIn(self.app / "app.contract", invocation.call_args.args[0])

    def test_module_digest_ignores_workspace_and_packaging_time(self):
        variants = []
        for name in ("direct", "hosted"):
            path = self.root / (name + ".zip")
            with ZipFile(path, "x") as archive:
                worker.add_bytes(archive, "assets/app.plan", b"same plan")
            variants.append(path.read_bytes())
            with ZipFile(path) as archive:
                self.assertEqual(archive.infolist()[0].date_time, (1980, 1, 1, 0, 0, 0))
        self.assertEqual(*variants)

    def test_worker_snapshot_is_explicit_and_never_includes_dotfiles(self):
        (self.app / ".env").write_bytes(b"excluded")
        (self.app / "private.p12").write_bytes(b"excluded")
        selected = expo.source_inventory(self.app)
        self.assertEqual(selected["excluded"], 2)
        args = SimpleNamespace(service="exact-build", input=self.app, out=self.root / "archive",
                               expect=selected["source"])
        result = expo.prepare(args)
        self.assertEqual(result["status"], "blocked")
        with tarfile.open(args.out / "app.tar.gz") as tar:
            self.assertEqual(set(tar.getnames()), {"app.contract", "app.json"})
        args.out = self.root / "job"
        args.service = "build"
        args.platform = "android"
        args.version = "1.2.0"
        args.build_number = "2"
        args.sdk_url = "https://example.org/sdk.tar.gz?private=1"
        args.sdk_sha256 = "f" * 64
        args.project_id = "11111111-1111-4111-8111-111111111111"
        args.slug = "sample"
        with self.assertRaises(ValueError):
            expo.prepare(args)
        args.sdk_url = "https://example.org/sdk.tar.gz"
        result = expo.prepare(args)
        self.assertNotIn("argv", result)
        profile = json.loads((args.out / "eas.json").read_text())["build"]["exact"]
        self.assertTrue(profile["withoutCredentials"])
        job = (args.out / ".eas/build/exact.yml").read_text()
        self.assertIn("--rehearsal", job)
        self.assertIn(args.sdk_sha256, job)
        self.assertNotIn("submit", job)
        args.out = self.root / "changed"
        (self.app / "app.contract").write_bytes(b"different")
        with self.assertRaises(ValueError):
            expo.prepare(args)
        self.assertFalse(args.out.exists())

    def test_static_export_never_copies_a_checkout_or_credentials(self):
        args = SimpleNamespace(input=self.app, out=self.root / "dist", service="hosting",
                               slug="shop", project_id="11111111-1111-4111-8111-111111111111")
        (self.app / "index.html").write_text("web")
        (self.app / ".env").write_text("excluded")
        self.assertNotIn(".env", expo.source_inventory(self.app)["files"])
        args.expect = release.digest(release.encode(release.inventory(self.app)))
        with self.assertRaises(ValueError):
            expo.prepare(args)
        for n in ["app.contract", "app.json", ".env"]:
            (self.app / n).unlink()
        with self.assertRaises(ValueError):
            expo.prepare(args)
        args.expect = release.digest(release.encode(release.inventory(self.app)))
        self.assertNotIn("--prod", expo.prepare(args)["argv"])

    def test_update_rejects_changed_head_missing_blob_and_unlisted_file(self):
        root = self.root / "stage"
        (root / "blobs").mkdir(parents=True)
        manifest = {"assets": {"p": {"sha256": list(hashlib.sha256(b"p").digest()), "bytes": 1}}}
        head = release.encode({"manifest": json.dumps(manifest), "targets": "t", "timestamp": "s"})
        (root / "candidate.json").write_bytes(head)
        args = SimpleNamespace(service="update", input=root, out=self.root / "static",
                               expect="0" * 64)
        with self.assertRaisesRegex(ValueError, "head"):
            expo.prepare(args)
        args.expect = release.digest(head)
        with self.assertRaisesRegex(ValueError, "blob"):
            expo.prepare(args)
        blob = root / "blobs" / release.digest(b"p")
        blob.write_bytes(b"q")
        with self.assertRaisesRegex(ValueError, "blob"):
            expo.prepare(args)
        blob.write_bytes(b"p")
        (root / "other").touch()
        with self.assertRaisesRegex(ValueError, "unexpected"):
            expo.prepare(args)
        self.assertFalse(args.out.exists())
        (root / "other").unlink()
        expo.prepare(args)
        self.assertEqual((args.out / "update.json").read_bytes(), head)

    def test_android_manifest_cannot_drift(self):
        xml = ('<manifest xmlns:android="http://schemas.android.com/apk/res/android" '
               'package="dev.exact.shop" android:versionCode="1" android:versionName="1.0">'
               '<uses-sdk android:targetSdkVersion="36"/><application android:label="Shop"/>'
               '</manifest>')
        meta = dict(id="dev.exact.shop", name="Shop", version="1.0", build="1", rehearsal=True)
        release.android_manifest(xml, meta)
        with self.assertRaises(ValueError):
            release.android_manifest(xml, dict(meta, rehearsal=False))
        for old, bad in [("36", "28"), ("dev.exact.shop", "dev.other"), ("1.0", "1.1"),
                         ("<application ", '<application android:debuggable="true" '),
                         ("<application ", '<application android:usesCleartextTraffic="true" ')]:
            with self.assertRaises(ValueError):
                release.android_manifest(xml.replace(old, bad), meta)

    def test_ci_plans_the_exact_inputs_it_exports(self):
        guide = Path(__file__).resolve().parents[1] / "guides/ci-release.yml"
        lines = guide.read_text().replace("\\\n", " ").splitlines()
        commands = [shlex.split(line) for line in lines if "--store-input" in line]
        self.assertEqual(len(commands), 4)
        for plan, export in zip(commands[:2], commands[2:]):
            plan.remove("--plan")
            self.assertEqual(plan, export)
            platform = plan[plan.index("build") + 1].upper()
            self.assertIn(platform + "_WORKER_SIGNATURE", plan[0])
            for option, suffix in (("--store-input", "INPUT"), ("--expect", "APPROVAL"),
                                   ("--out", "OUT")):
                self.assertEqual(plan[plan.index(option) + 1],
                                 "${" + platform + "_STORE_" + suffix + ":?}")

    def prepared(self, platform):
        root = self.root / platform
        root.mkdir()
        meta = dict(id="dev.exact.shop", name="Shop", platform=platform, version="1.0",
                    build="1", rehearsal=False, source=self.source, compiler="a" * 40,
                    plan=release.digest(b"plan"), product="android" if platform == "android"
                    else "ios-archive", native="b" * 40 if platform == "android"
                    else "12345678-1234-1234-1234-123456789ABC")
        return root, meta

    def preview(self, root, meta, out=""):
        (root / "input.json").unlink(missing_ok=True)
        approval = release.seal(root, meta)
        with patch.object(Path, "cwd", return_value=self.app), \
             patch.dict(release.os.environ, {}, clear=True), \
             patch.object(release, "run", side_effect=AssertionError("unexpected SDK or signer")):
            return release.main(meta["platform"], root, approval, out, "", "", "plan")

    def test_plan_refuses_approved_but_unusable_android_modules(self):
        root, meta = self.prepared("android")
        with self.assertRaisesRegex(ValueError, "base.zip"):
            self.preview(root, meta)
        with ZipFile(root / "base.zip", "w") as z:
            z.writestr("assets/app.plan", b"plan")
        symbols = root / release.SYMBOL
        symbols.parent.mkdir(parents=True)
        symbols.write_bytes(b"symbols")
        with self.assertRaisesRegex(ValueError, "base module"):
            self.preview(root, meta)
        with ZipFile(root / "base.zip", "a") as z:
            for name in ("manifest/AndroidManifest.xml", "resources.pb", "assets/launch.exls",
                         "dex/classes.dex", release.LIB):
                z.writestr(name, b"file")
        with self.assertRaisesRegex(ValueError, "arm64"):
            self.preview(root, meta)
        with patch.object(release, "elf", return_value=(meta["native"], "code")):
            for change in (dict(native="c" * 40), dict(plan="d" * 64)):
                with self.assertRaisesRegex(ValueError, "plan or native"):
                    self.preview(root, dict(meta, **change))
            with self.assertRaisesRegex(ValueError, "output"):
                self.preview(root, meta, self.app / "nested")
            with self.assertRaises(FileExistsError):
                self.preview(root, meta, self.root)
            out = self.root / "new" / "publish"
            result = self.preview(root, meta, out)
            self.assertFalse(out.parent.exists())
            self.assertIn("native-symbols", result["checked"])
            self.assertIn("signing", result["pending"])
            self.assertFalse(result["store_qualified"])
            self.assertNotIn("files", result)

    def test_plan_checks_apple_archive_before_requesting_signing_tools(self):
        root, meta = self.prepared("ios")
        archive = root / "App.xcarchive"
        app = archive / "Products/Applications/Shop.app"
        app.mkdir(parents=True)
        plist = release.plistlib.dumps
        (archive / "Info.plist").write_bytes(plist({
            "ApplicationProperties": {"ApplicationPath": "Applications/Shop.app"}}))
        info = dict(CFBundleIdentifier=meta["id"], CFBundleVersion="1",
                    CFBundleShortVersionString="1.0", CFBundlePackageType="APPL",
                    CFBundleExecutable="Shop", CFBundleIcons={"CFBundlePrimaryIcon": {}})
        (app / "Info.plist").write_bytes(plist(info))
        (app / "PrivacyInfo.xcprivacy").write_bytes(plist({}))
        (app / "_CodeSignature").mkdir()
        for name in ("Shop", "hello.plan", "launch.exls", "Assets.car",
                     "embedded.mobileprovision", "_CodeSignature/CodeResources"):
            (app / name).write_bytes(b"plan")
        with self.assertRaisesRegex(ValueError, "dSYM"):
            self.preview(root, meta)
        dwarf = archive / "dSYMs/Shop.app.dSYM/Contents/Resources/DWARF/Shop"
        dwarf.parent.mkdir(parents=True)
        dwarf.write_bytes(b"debug info")
        result = self.preview(root, meta)
        self.assertIn("archive-layout", result["checked"])
        self.assertIn("native-uuid", result["pending"])
        self.assertIn("signing", result["pending"])
        for change, reason in ((dict(plan="c" * 64), "plan"), (dict(build="2"), "identity"),
                               (dict(store_qualified=True), "metadata")):
            with self.assertRaisesRegex(ValueError, reason):
                self.preview(root, dict(meta, **change))
        for path in (dwarf, app / "Shop", app / "Assets.car", app / "embedded.mobileprovision",
                     app / "launch.exls", app / "_CodeSignature/CodeResources"):
            content = path.read_bytes()
            path.write_bytes(b"")
            with self.assertRaises(ValueError, msg=str(path)):
                self.preview(root, meta)
            path.write_bytes(content)
        (archive / "Info.plist").write_bytes(plist({
            "ApplicationProperties": {"ApplicationPath": "Applications/Other.app"}}))
        with self.assertRaisesRegex(ValueError, "archive path"):
            self.preview(root, meta)

    def test_wrong_version_and_payload_cannot_enter_signer(self):
        for product in ("android", "ios-payload"):
            root = self.root / product
            root.mkdir()
            meta = dict(id="dev.exact.shop", name="Shop", version="1.0", build="1", rehearsal=True,
                        source=self.source, product=product, platform=product.split("-")[0])
            approval = release.seal(root, meta)
            with self.assertRaises(ValueError):
                release.approve(self.app, root, approval, meta["platform"], "1.0", "2")


if __name__ == "__main__":
    unittest.main()
