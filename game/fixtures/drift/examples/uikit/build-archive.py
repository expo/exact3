"""Build the Rust archive Xcode links for this SDK and configuration."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys

settings = os.environ
target = {
    ("iphonesimulator", "arm64"): "aarch64-apple-ios-sim",
    ("iphoneos", "arm64"): "aarch64-apple-ios",
}.get((settings["PLATFORM_NAME"], settings["ARCHS"].strip()))
if target is None:
    sys.exit(f"Unsupported Drift destination {settings['PLATFORM_NAME']} {settings['ARCHS']}")

project = Path(settings["SRCROOT"])
output = Path(settings["SCRIPT_OUTPUT_FILE_0"])
cargo = shutil.which("cargo") or str(Path.home() / ".cargo/bin/cargo")
command = [
    cargo, "build", "--locked", "--manifest-path", str(project / "../../Cargo.toml"),
    "--example", "drift_preview", "--target", target, "--message-format=json-render-diagnostics",
    "--target-dir", str(Path(settings["BUILD_DIR"]).parent / "DriftCargo"),
]
if settings["CONFIGURATION"] == "Release":
    command.append("--release")
result = subprocess.run(command, cwd=project, stdout=subprocess.PIPE, check=True, text=True)
messages = (json.loads(line) for line in result.stdout.splitlines())
archives = [
    Path(path) for message in messages
    if message["reason"] == "compiler-artifact" and message["target"]["name"] == "drift_preview"
    for path in message["filenames"] if path.endswith(".a")
]
if len(archives) != 1:
    sys.exit("Cargo must report exactly one drift_preview static library")
archive = archives[0]
if not output.exists() or archive.stat().st_mtime_ns != output.stat().st_mtime_ns:
    shutil.copy2(archive, output)
