"""Replay unchanged browser documents after removing one rule in a private solver build."""

from pathlib import Path
import difflib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib


HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[3]
TESTS = {
    "grid": "grid_fractional_tracks_match_browser",
    "margins": "flex_item_margins_match",
    "static": "flex_static_insets_match",
    "root": "flex_static_root_matches",
    "text": "flex_item_text_matches",
    "keywords": "flex_intrinsic_keywords_match",
    "basis": "flex_nested_zero_basis_matches",
    "ratio": "flex_item_ratio_transfer_matches",
}
# The stored draws a rule of the `drawn` family is replayed against.
DRAWN = {
    "family": ["--seed", "1186", "--replay", "layout/corpus/data/drawn-flex.jsonl.gz"],
    "probes": ["--cases", "layout/corpus/data/drawn-flex-probes.jsonl.gz",
               "--replay", "layout/corpus/data/drawn-flex-probes.jsonl.gz"],
    "edges": ["--edges", "--seed", "1186", "--replay", "layout/corpus/data/drawn-flex-edges.jsonl.gz"],
    "stack": ["--stack", "--seed", "1186", "--replay", "layout/corpus/data/drawn-flex-stack.jsonl.gz"],
}


def replay(filters, workspace, environment):
    command = ["cargo", "test", "--locked", "--offline", "-p", "exact-layout-corpus",
               "--bin", "exact-layout-corpus", "--", "--test-threads=1", *filters]
    run = subprocess.run(command, cwd=workspace, env=environment, stdout=subprocess.PIPE,
                         stderr=subprocess.STDOUT, text=True)
    if run.returncode == 0 and re.search(rf"test result: ok\. {len(filters)} passed;", run.stdout):
        return []
    failures = re.findall(r"---- (\S+) stdout ----\n(.*?)(?=\n---- |\n\nfailures:)",
                          run.stdout, re.S)
    if run.returncode != 101 or not failures or not re.search(
        rf"test result: FAILED\. {len(filters) - len(failures)} passed; {len(failures)} failed;", run.stdout
    ):
        sys.exit(f"Expected completed geometry replays for {filters}\n{run.stdout}")
    edges = []
    for test, output in failures:
        rows = [line for line in output.splitlines() if line.startswith(("flex-", "grid-"))]
        if test.split("::")[-1] not in filters or not rows or any(
            not re.fullmatch(r"(?:flex|grid)-[\w-]+\t[^\t]+\t\d+ [\w-]+ -?\d+ -?\d+", row)
            for row in rows
        ):
            sys.exit(run.stdout)
        edges.extend(rows)
    if len(edges) != len(set(edges)):
        sys.exit("Duplicate control in the seeded reading")
    return sorted(edges)


def draw(workspace, environment):
    """Replay each stored draw: its name, the containers lost and the digest of which."""
    build = subprocess.run(["cargo", "test", "--locked", "--offline", "-p", "exact-layout-corpus",
                            "--bin", "exact-layout-corpus", "--no-run", "--message-format=json"],
                           cwd=workspace, env=environment, stdout=subprocess.PIPE, text=True)
    if build.returncode:
        sys.exit("The reader did not build")
    engine = [row["executable"] for row in map(json.loads, build.stdout.splitlines())
              if row.get("executable")][-1]
    rows = []
    for name, arguments in DRAWN.items():
        run = subprocess.run(["bun", "layout/corpus/src/draw-flex.mjs", "--engine", engine, *arguments],
                             cwd=workspace, env=environment, stdout=subprocess.PIPE, text=True, check=True)
        summary = json.loads(run.stdout)
        rows.append(f"{name}\t{summary['count'] - summary['matched']}\t{summary['digest']}")
    return rows


def copy_package(source, workspace):
    destination = workspace / source.relative_to(ROOT)
    if destination.exists():
        return
    shutil.copytree(source, destination, ignore=shutil.ignore_patterns("target"))
    manifest = tomllib.loads((source / "Cargo.toml").read_text())
    for section in ("dependencies", "dev-dependencies", "build-dependencies"):
        for dep in manifest.get(section, {}).values():
            if isinstance(dep, dict) and "path" in dep:
                copy_package((source / dep["path"]).resolve(), workspace)


def prepare(workspace, environment):
    copy_package(ROOT / "layout/corpus", workspace)
    effects = Path("layout/parity/tests/suite/effects.rs")
    (workspace / effects).parent.mkdir(parents=True)
    shutil.copyfile(ROOT / effects, workspace / effects)
    package = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["package"]
    (workspace / "Cargo.toml").write_text(
        '[workspace]\nresolver = "2"\nmembers = ["layout/corpus"]\n\n[workspace.package]\n'
        + "".join(f"{k} = {json.dumps(package[k])}\n" for k in ("edition", "version", "license"))
    )
    # Retain the checkout's pinned dependency versions while dropping unrelated members.
    shutil.copyfile(ROOT / "Cargo.lock", workspace / "Cargo.lock")
    subprocess.run(["cargo", "metadata", "--offline", "--format-version", "1"], cwd=workspace,
                   env=environment, stdout=subprocess.DEVNULL, check=True)


def main():
    rules = {}
    for directory in [HERE, HERE.with_name("grid-seeds")]:
        for name, rule in tomllib.loads((directory / "rules.toml").read_text()).items():
            rules[name] = {**rule, "edges": directory / f"{name}.tsv"}
    drawn = [name for name in rules if rules[name]["families"] == ["drawn"]]
    chosen = sys.argv[1:] or [name for name in rules if name not in drawn]
    if chosen == ["drawn"]:
        chosen = drawn
    for name in chosen:
        if name not in rules:
            sys.exit(f"Unknown solver rule {name}")
    with tempfile.TemporaryDirectory(prefix="flex-rule-") as directory:
        workspace = Path(directory)
        environment = dict(os.environ, CARGO_TARGET_DIR=str(workspace / "target"))
        prepare(workspace, environment)
        filters = sorted({TESTS[f] for name in chosen for f in rules[name]["families"]
                          if f != "drawn"})
        unmatched = replay(filters, workspace, environment) if filters else []
        if any(name in drawn for name in chosen):
            unmatched += [row for row in draw(workspace, environment) if row.split("\t")[1] != "0"]
        if unmatched:
            sys.exit("A control differs before any rule is removed\n" + "\n".join(unmatched))
        for name in chosen:
            rule = rules[name]
            package = rule.get("package", "flex")
            changed = set()
            for file, old, new in rule["remove"]:
                path = Path("layout", package, "src", file)
                changed.add(path)
                source = workspace / path
                code = source.read_text()
                if code.count(old) != 1:
                    sys.exit(f"{name}: expected exactly one rule in {file}: {old}")
                source.write_text(code.replace(old, new))
            if name in drawn:
                edges = draw(workspace, environment)
            else:
                edges = replay([TESTS[f] for f in rule["families"]], workspace, environment)
            for path in changed:
                shutil.copyfile(ROOT / path, workspace / path)
            edges = [row for row in edges
                     if re.match(rule.get("controls", ".*"), row.split("\t")[1])]
            if not edges or name in drawn and all(row.split("\t")[1] == "0" for row in edges):
                sys.exit(f"{name}: removing the rule must break a matching control")
            path = rule["edges"]
            expected = path.read_text().splitlines()
            if expected != edges:
                sys.exit("\n".join(difflib.unified_diff(expected, edges, fromfile=str(path),
                                                       tofile="solver without rule", lineterm="")))
            if name in drawn:
                print(f"{name}: " + ", ".join("{1} of the {0}".format(*row.split("\t")) for row in edges),
                      flush=True)
            else:
                print(f"{name}: {len(edges)} named edges", flush=True)


if __name__ == "__main__":
    main()
