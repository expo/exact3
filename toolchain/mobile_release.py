"""Offline store publisher embedded in exact build (LLP 1265.000). Python 3.9+."""
import base64
from contextlib import contextmanager
import datetime
import hashlib
import json
import os
from pathlib import Path
import plistlib
import re
import shutil
import stat
import struct
import subprocess
import sys
import tempfile
from xml.etree import ElementTree as XML
from zipfile import BadZipFile, ZipFile, ZIP_DEFLATED

BUNDLETOOL = "a099cfa1543f55593bc2ed16a70a7c67fe54b1747bb7301f37fdfd6d91028e29"
LIB = "lib/arm64-v8a/libexact_android.so"
SYMBOL = "symbols/arm64-v8a/libexact_android.so"
ANDROID = "{http://schemas.android.com/apk/res/android}"


def check(condition, message):
    if not condition:
        raise ValueError(message)


def require(name):
    value = os.environ.get(name)
    check(value, f"Set {name} in the publisher environment.")
    return value


def run(*args, binary=False, env=None):
    result = subprocess.run(args, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                            stdin=subprocess.DEVNULL, env=env)
    # Tool output may contain provisioning information. Keep it out of receipts.
    check(result.returncode == 0, f"{Path(args[0]).name} {args[1]} failed ({result.returncode})")
    return result.stdout if binary else result.stdout.decode()


def digest(data):
    return hashlib.sha256(data).hexdigest()


def sha(path):
    with path.open("rb") as f:
        h = hashlib.sha256()
        for block in iter(lambda: f.read(1024 * 1024), b""):
            h.update(block)
        return h.hexdigest()


def encode(value):
    return (json.dumps(value, sort_keys=True, separators=(",", ":")) + "\n").encode()


def inventory(root, source=False):
    check(root.is_dir() and not root.is_symlink(), "expected a directory without links")
    result = {}

    def walk(folder):
        for path in sorted(folder.iterdir()):
            if source and path.name in (".git", ".exact", ".DS_Store"):
                continue
            check(not path.is_symlink(), f"links are not allowed in inputs ({path.name})")
            if path.is_dir():
                walk(path)
            else:
                check(path.is_file(), "expected regular files")
                result[path.relative_to(root).as_posix()] = {"sha256": sha(path),
                                                            "bytes": path.stat().st_size}
    walk(root)
    return result


def source_id(app):
    files = inventory(app, source=True)
    check("app.contract" in files and "app.json" in files, "missing app.contract or app.json")
    return digest(encode(files))


def identity(app):
    config = json.loads((app / "app.json").read_bytes())
    info = config.get("app", config)
    identifier, label = info["id"], info["name"]
    check(re.fullmatch(r"[A-Za-z][\w-]*(\.[A-Za-z][\w-]*)+", identifier, re.ASCII)
          and label.strip(), "invalid app identity")
    check(config.get("id", identifier) == identifier, "app identifiers disagree")
    return identifier, label


def version_check(version, build):
    check(re.fullmatch(r"[0-9]+(\.[0-9]+){0,2}", version) and
          re.fullmatch(r"[1-9][0-9]{0,9}", build) and int(build) <= 2100000000,
          "use a numeric version and a positive build number up to 2100000000")


def seal(root, meta):
    data = encode(dict(meta, schema=1, files=inventory(root)))
    with (root / "input.json").open("xb") as f:
        f.write(data)
    return digest(data)


def verify(root, approval):
    files = inventory(root)
    check(files.pop("input.json", {}).get("sha256") == approval, "worker approval mismatch")
    data = (root / "input.json").read_bytes()
    check(digest(data) == approval, "worker manifest changed")
    record = json.loads(data)
    check(type(record["schema"]) is int and record["schema"] == 1 and record["files"] == files,
          "worker contents changed")
    return record


def members(path):
    names = set()
    with ZipFile(path) as z:
        for entry in z.infolist():
            name = entry.filename
            mode = stat.S_IFMT(entry.external_attr >> 16)
            check(name not in names and "\\" not in name and ":" not in name
                  and all(p not in ("", ".", "..") for p in name.removesuffix("/").split("/"))
                  and mode in (0, stat.S_IFREG, stat.S_IFDIR), "unsafe or duplicate archive member")
            names.add(name)
        check(z.testzip() is None, "broken archive")
    return names


def fresh_output(out):
    if out.exists() or out.is_symlink():
        raise FileExistsError(f"choose a new output directory ({out})")


@contextmanager
def publish(out):
    fresh_output(out)
    out.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=out.parent) as tmp:
        stage = Path(tmp) / "ready"
        stage.mkdir(mode=0o700)
        yield stage
        # Reserve the name exclusively before replacing the empty directory.
        out.mkdir(mode=0o700)
        try:
            stage.replace(out)
        except OSError:
            out.rmdir()
            raise


def elf(data, symbols):
    check(data[:6] == b"\x7fELF\x02\x01" and struct.unpack_from("<HH", data, 16) == (3, 183),
          "expected an arm64 ELF shared library")
    ph, sh = struct.unpack_from("<QQ", data, 32)
    phsize, phnum, shsize, shnum, names = struct.unpack_from("<5H", data, 54)
    alignments = [struct.unpack_from("<Q", data, pos + 48)[0]
                  for pos in range(ph, ph + phnum * phsize, phsize)
                  if struct.unpack_from("<I", data, pos)[0] == 1]
    check(alignments and min(alignments) >= 16384, "ELF load alignment below 16 KiB")
    sections = [struct.unpack_from("<II16xQQ", data, sh + i * shsize) for i in range(shnum)]
    _, _, offset, length = sections[names]
    table = data[offset:offset + length]
    content = {table[name:].split(b"\0", 1)[0]: data[pos:pos + size]
               for name, kind, pos, size in sections if kind != 8}
    note = content.get(b".note.gnu.build-id", b"")
    check(note[:16] == struct.pack("<III4s", 4, 20, 3, b"GNU\0") and len(note) == 36
          and content.get(b".text"), "missing native code or ELF build ID")
    if symbols:
        check(content.get(b".symtab") and content.get(b".debug_line"), "native symbols missing")
    return note[16:].hex(), digest(content[b".text"])


def android_input(root):
    base = root / "base.zip"
    names = members(base)
    required = {"manifest/AndroidManifest.xml", "resources.pb", LIB, "assets/app.plan",
                "assets/launch.exls", "dex/classes.dex"}
    check(required <= names and all(n in required or n.startswith(("assets/", "res/"))
          or re.fullmatch(r"dex/classes[0-9]+\.dex", n) for n in names), "invalid base module")
    check("assets/exact-origin.txt" not in names, "origin override in bundle")
    with ZipFile(base) as z:
        check(all(z.getinfo(n).file_size for n in required), "empty base module entry")
        identity = elf(z.read(LIB), False)
        check(elf((root / SYMBOL).read_bytes(), True) == identity, "native symbol mismatch")
        return identity[0], digest(z.read("assets/app.plan"))


def android_manifest(xml, meta):
    manifest = XML.fromstring(xml)
    app = manifest.find("application")
    check(manifest.get("package") == meta["id"] and
          manifest.get(ANDROID + "versionCode") == meta["build"] and
          manifest.get(ANDROID + "versionName") == meta["version"] and
          app is not None and app.get(ANDROID + "label") == meta["name"] and
          all(app.get(ANDROID + k, "false") == "false"
              for k in ("debuggable", "testOnly", "usesCleartextTraffic")) and
          int(manifest.find("uses-sdk").get(ANDROID + "targetSdkVersion")) >= 36 and
          (meta["rehearsal"] or app.get(ANDROID + "icon")),
          "unexpected release manifest")


def android_product(root, meta):
    files = set(meta["files"])
    check({"base.zip", SYMBOL} <= files, "expected base.zip and arm64 symbols")
    check(files <= {"base.zip", SYMBOL, "symbols/mapping.txt"}, "extra worker files")
    check("-" not in meta["id"], "invalid Android application ID")
    check(android_input(root) == (meta["native"], meta["plan"]), "worker plan or native mismatch")


def sign_android(root, meta, work, out):
    android_product(root, meta)
    tool = Path(require("EXACT_BUNDLETOOL"))
    check(sha(tool) == BUNDLETOOL, "expected bundletool-all-1.18.3.jar")
    bundletool = ["java", "-jar", tool]
    config = work / "config.json"
    config.write_bytes(encode({
        "optimizations": {"uncompressNativeLibraries": {
            "enabled": True, "alignment": "PAGE_ALIGNMENT_16K"}},
        "compression": {"uncompressedGlob": ["assets/**"]},
    }))
    unsigned = work / "unsigned.aab"
    signed = out / "app.aab"
    run(*bundletool, "build-bundle", f"--modules={root / 'base.zip'}", f"--output={unsigned}",
        f"--config={config}")
    store = ["-keystore", require("EXACT_STORE_KEYSTORE"), "-storepass:env", "EXACT_STORE_PASSWORD"]
    require("EXACT_STORE_PASSWORD")
    alias = require("EXACT_STORE_ALIAS")
    check(not alias.startswith("-"), "invalid key alias")
    pin = require("EXACT_STORE_CERT_SHA256").lower()
    check(digest(run("keytool", "-exportcert", *store, "-alias", alias, binary=True)) == pin,
          "expected upload certificate does not match")
    key = ["-keypass:env", "EXACT_KEY_PASSWORD"] if os.getenv("EXACT_KEY_PASSWORD") else []
    run("jarsigner", *store, *key, "-signedjar", signed, unsigned, alias)
    run("jarsigner", "-verify", "-strict", *store, signed, alias)
    actual = run("keytool", "-printcert", "-jarfile", signed, "-rfc")
    certs = re.findall(r"-----BEGIN CERTIFICATE-----(.*?)-----END CERTIFICATE-----", actual, re.S)
    check(certs and digest(base64.b64decode(certs[0])) == pin, "unexpected bundle signer")
    run(*bundletool, "validate", f"--bundle={signed}")
    android_manifest(run(*bundletool, "dump", "manifest", "--module=base", f"--bundle={signed}"), meta)
    members(signed)
    with ZipFile(root / "base.zip") as before, ZipFile(signed) as after:
        for name in before.namelist():
            if name.startswith(("assets/", "lib/", "dex/")):
                check(before.read(name) == after.read("base/" + name), "bundle payload changed")
    with ZipFile(out / "symbols.zip", "x", ZIP_DEFLATED) as archive:
        archive.write(root / SYMBOL, SYMBOL.removeprefix("symbols/"))
    mapping = root / "symbols/mapping.txt"
    if mapping.exists():
        shutil.copyfile(mapping, out / "mapping.txt")
    return {"certificate": pin}


def uuid(path):
    ids = re.findall(r"^UUID: ([0-9A-Fa-f-]+) \(arm64\)", run("xcrun", "dwarfdump", "--uuid", path), re.M)
    check(len(ids) == 1, "missing unique arm64 UUID")
    return ids[0]


def distribution(app, meta):
    team = require("EXACT_APPLE_TEAM")
    run("codesign", "--verify", "--deep", "--strict", app)
    ent = plistlib.loads(run("codesign", "-d", "--entitlements", ":-", app, binary=True))
    profile = plistlib.loads(run("security", "cms", "-D", "-i", app / "embedded.mobileprovision",
                                 binary=True))
    check(team in profile["TeamIdentifier"] and "ProvisionedDevices" not in profile
          and not profile.get("ProvisionsAllDevices") and
          profile["ExpirationDate"] > datetime.datetime.utcnow(), "invalid App Store profile")
    for grants in [ent, profile["Entitlements"]]:
        check(grants["application-identifier"] == team + "." + meta["id"] and
              grants["com.apple.developer.team-identifier"] == team and
              not grants.get("get-task-allow"), "unexpected team, identifier or debug grants")
    with tempfile.TemporaryDirectory() as tmp:
        prefix = str(Path(tmp) / "identity")
        run("codesign", "-d", "--extract-certificates=" + prefix, app)
        leaf = Path(prefix + "0")
        check(leaf.read_bytes() in profile["DeveloperCertificates"] and
              sha(leaf) == require("EXACT_STORE_CERT_SHA256").lower(), "unexpected distribution signer")
        subject = run("openssl", "x509", "-inform", "der", "-in", leaf, "-subject", "-noout")
        check("Apple Distribution:" in subject, "expected Apple Distribution certificate")
        run("openssl", "x509", "-inform", "der", "-in", leaf, "-checkend", "0", "-noout")


def nonempty(path):
    check(path.is_file() and path.stat().st_size > 0, f"missing or empty {path.name}")


def apple_files(app, meta, signed):
    info = plistlib.loads((app / "Info.plist").read_bytes())
    check(info["CFBundleIdentifier"] == meta["id"] and info["CFBundleVersion"] == meta["build"]
          and info["CFBundleShortVersionString"] == meta["version"] and info["CFBundlePackageType"] == "APPL",
          "Apple product identity mismatch")
    executable = info["CFBundleExecutable"]
    check(executable and executable == Path(executable).name, "invalid bundle executable")
    binary = app / executable
    plan = app / "hello.plan"
    for path in (binary, plan, app / "launch.exls"):
        nonempty(path)
    if signed:
        check(info.get("CFBundleIcons"), "missing application icon")
        for path in ("Assets.car", "embedded.mobileprovision", "_CodeSignature/CodeResources"):
            nonempty(app / path)
        check(isinstance(plistlib.loads((app / "PrivacyInfo.xcprivacy").read_bytes()), dict),
              "missing privacy manifest")
    return binary, sha(plan)


def apple_native(app, binary, meta, signed):
    platforms = re.findall(r"^\s*platform (\S+)", run("xcrun", "vtool", "-show-build", binary), re.M)
    check(platforms == ["IOS"], "requires an iOS device executable")
    if signed:
        distribution(app, meta)
    else:
        check(not (app / "_CodeSignature").exists() and not (app / "embedded.mobileprovision").exists()
              and "LC_CODE_SIGNATURE" not in run("xcrun", "otool", "-l", binary),
              "expected an unsigned device payload")
    return uuid(binary)


def apple_product(app, meta, signed):
    binary, plan = apple_files(app, meta, signed)
    return apple_native(app, binary, meta, signed), plan


def only(folder, pattern):
    matches = list(folder.glob(pattern))
    check(len(matches) == 1, f"expected one {pattern}")
    return matches[0]


def archive_files(archive, meta):
    app = only(archive / "Products/Applications", "*.app")
    info = plistlib.loads((archive / "Info.plist").read_bytes())
    check(info["ApplicationProperties"]["ApplicationPath"] == f"Applications/{app.name}",
          "archive path does not identify the application")
    symbols = only(archive / "dSYMs", "*.app.dSYM")
    binary, plan = apple_files(app, meta, signed=True)
    nonempty(symbols / "Contents/Resources/DWARF" / binary.name)
    return app, binary, symbols, plan


def apple_archive(archive, meta):
    app, binary, symbols, plan = archive_files(archive, meta)
    native = apple_native(app, binary, meta, signed=True)
    check(uuid(symbols) == native, "dSYM UUID mismatch")
    return native, plan


def sign_apple(root, meta, work, out):
    archive = root / "App.xcarchive"
    expected = (meta["native"], meta["plan"])
    check(apple_archive(archive, meta) == expected, "device archive mismatch")
    team = require("EXACT_APPLE_TEAM")
    options = dict(method="app-store-connect", destination="export", teamID=team, signingStyle="manual",
                   provisioningProfiles={meta["id"]: require("EXACT_APPLE_PROFILE")},
                   signingCertificate="Apple Distribution",
                   manageAppVersionAndBuildNumber=False, uploadSymbols=False)
    plist = work / "options.plist"
    plist.write_bytes(plistlib.dumps(options))
    export = work / "export"
    run("xcodebuild", "-exportArchive", "-archivePath", archive, "-exportPath", export,
        "-exportOptionsPlist", plist)
    ipa = out / "app.ipa"
    shutil.copyfile(only(export, "*.ipa"), ipa)
    members(ipa)
    with ZipFile(ipa) as z:
        z.extractall(work / "inspect")
    app = only(work / "inspect/Payload", "*.app")
    # ZipFile does not preserve execute bits.
    binary = plistlib.loads((app / "Info.plist").read_bytes())["CFBundleExecutable"]
    check(binary == Path(binary).name, "invalid app executable")
    (app / binary).chmod(0o755)
    check(apple_product(app, meta, True) == expected, "export changed native identity or plan")
    shutil.make_archive(str(out / "symbols"), "zip", archive, "dSYMs")
    return {"team": team, "certificate": require("EXACT_STORE_CERT_SHA256").lower()}


def approve(app, root, approval, platform, version, build):
    meta = verify(root, approval)
    check(isinstance(meta["rehearsal"], bool), "invalid rehearsal marker")
    check(meta["platform"] == platform and meta["product"] == (
        "android" if platform == "android" else "ios-archive"), "worker product or platform mismatch")
    check(meta["source"] == source_id(app) and identity(app) == (meta["id"], meta["name"]),
          "source or app identity mismatch")
    version_check(meta["version"], meta["build"])
    check((not version or version == meta["version"]) and (not build or build == meta["build"]),
          "version or build number differs from worker")
    fields = {"schema", "files", "id", "name", "version", "build", "source", "platform",
              "product", "rehearsal", "compiler", "native", "plan"}
    check(set(meta) == fields and re.fullmatch(r"[0-9a-f]{40}", meta["compiler"])
          and re.fullmatch(r"[0-9a-f]{64}", meta["plan"]), "invalid worker metadata")
    check(meta["rehearsal"] or not meta["id"].startswith("com.example."),
          "example IDs require a rehearsal")
    if platform == "ios":
        check(all(name.startswith("App.xcarchive/") for name in meta["files"]), "extra worker files")
        check(re.fullmatch(r"[a-fA-F0-9]{8}(-[a-fA-F0-9]{4}){3}-[a-fA-F0-9]{12}", meta["native"]),
              "invalid archive UUID")
    origin = "local-unattested"
    if os.getenv("EXACT_WORKER_PUBLIC_KEY") or os.getenv("EXACT_WORKER_SIGNATURE"):
        run("openssl", "dgst", "-sha256", "-verify", require("EXACT_WORKER_PUBLIC_KEY"),
            "-signature", require("EXACT_WORKER_SIGNATURE"), root / "input.json")
        origin = "worker-attested"
    return {**meta, "origin": origin, "input": approval}


def inspect_input(root, meta):
    checked = ["inventory", "source", "app-identity", "plan-digest"]
    pending = ["signing", "store-acceptance"]
    if meta["platform"] == "android":
        android_product(root, meta)
        checked.extend(["base-module", "arm64-alignment", "native-symbols"])
        pending.extend(["linked-manifest", "bundle-validation"])
    else:
        _, _, _, plan = archive_files(root / "App.xcarchive", meta)
        check(plan == meta["plan"], "archive plan mismatch")
        checked.extend(["archive-layout", "bundle-metadata", "symbol-files"])
        pending.extend(["device-platform", "native-uuid", "distribution-profile"])
    result = {k: v for k, v in meta.items() if k != "files"}
    return dict(result, checked=checked, pending=pending, store_qualified=False)


def main(platform, directory, approval, output, version, build, mode):
    app, root, out = Path.cwd(), Path(directory), Path(output)
    check(platform in ("android", "ios") and mode in ("plan", "export"), "invalid publisher mode")
    meta = approve(app, root, approval, platform, version, build)
    if output or mode == "export":
        check(not any(out.resolve().is_relative_to(p.resolve()) for p in (app, root)),
              "choose a fresh output outside the app and worker input")
        fresh_output(out)
    if mode == "plan":
        return inspect_input(root, meta)
    with publish(out) as dest, tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp)
        snapshot = work / "input"
        shutil.copytree(root, snapshot, symlinks=True)
        check(verify(snapshot, approval)["files"] == meta["files"], "input changed during copy")
        sign = sign_android if platform == "android" else sign_apple
        evidence = sign(snapshot, meta, work, dest)
        check(source_id(app) == meta["source"], "app changed during export")
        result = {**meta, **evidence, "files": inventory(dest), "store_qualified": False}
        receipt = dest / "receipt.json"
        receipt.write_bytes(encode(result))
        result["receipt_sha256"] = sha(receipt)
    return result


if __name__ == "__main__":
    try:
        print(json.dumps(main(*sys.argv[1:])))
    except (ValueError, OSError, KeyError, IndexError, TypeError, AttributeError, BadZipFile,
            struct.error, XML.ParseError, plistlib.InvalidFileException) as error:
        sys.exit(f"Store export refused: {error}")
