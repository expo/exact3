use super::{Unit, Units};
use std::path::{Path, PathBuf};
use std::time::Instant;

const MAX_MEASURED_MS: u64 = 3500;
const WORKSPACE_CONTROLS: &[&str] =
    &["Cargo.lock", "rust-toolchain", "rust-toolchain.toml", "package.json", "bun.lock"];
const BLOCKING_SCRIPTS: &[(&str, &str)] = &[
    (
        "bun web/tests/routes/model/check.mjs --blocking",
        "The route session model runs in Bun without building a product.",
    ),
    (
        "bun install --frozen-lockfile",
        "The lockfile checks install the declared JavaScript dependencies.",
    ),
    (
        "cargo check -p exact-collection-host --target wasm32-unknown-unknown",
        "The collection host checks the Wasm interface without building a product.",
    ),
];
const CARGO_FLAGS: &[&str] = &[
    "--bins",
    "--doc",
    "--lib",
    "--locked",
    "--no-fail-fast",
    "--offline",
    "--tests",
    "--workspace",
];
const CARGO_VALUES: &[&str] = &[
    "-p",
    "--package",
    "--exclude",
    "--manifest-path",
    "--target-dir",
    "--test",
    "--bin",
    "--example",
    "--features",
    "-F",
    "-j",
    "--jobs",
    "--profile",
];
const HARNESS_FLAGS: &[&str] = &["--exact", "--ignored", "--include-ignored", "--nocapture"];
const HARNESS_VALUES: &[&str] = &["--skip", "--test-threads"];
const BUN_VALUES: &[&str] = &["--test-name-pattern", "-t", "--timeout"];

/// Each blocking row's refusals; rows wholly in the game and GPU workspaces, whose Bun files
/// pass the shared file check, are left to their own scope unless `exempt` asks for exactly
/// those. A failure to read those workspaces is the error, never an empty scope.
pub(super) fn check(
    root: &Path,
    units: &Units,
    deadline: Option<Instant>,
    exempt: bool,
) -> Result<Vec<(String, String)>, String> {
    let read;
    let scope = match &units.scope {
        Some(scope) => scope,
        None => {
            read = super::game_scope::Scope::new(root, deadline, units.environment.as_ref())?;
            &read
        }
    };
    Ok(units
        .units
        .iter()
        .filter(|unit| {
            let game = || {
                let paths = unit
                    .paths
                    .iter()
                    .map(String::as_str)
                    .filter(|p| !WORKSPACE_CONTROLS.contains(p));
                let package = unit.package.as_deref().map(|name| {
                    units.packages.get(name).map_or("", |package| package.directory.as_str())
                });
                let mut inputs = paths.chain(package).peekable();
                let commands =
                    || std::iter::once(unit.check.as_str()).chain(unit.prepare.as_deref());
                inputs.peek().is_some()
                    && inputs.all(super::game_scope::game_path)
                    && commands().all(|command| scope.command(command))
                    && commands().all(|command| bun_files(root, units, unit, command))
            };
            unit.gate() && exempt == (unit.source.is_some() && game())
        })
        .flat_map(|unit| {
            violations(root, units, unit).into_iter().map(|reason| (unit.id.clone(), reason))
        })
        .collect())
}

fn violations(root: &Path, units: &Units, unit: &Unit) -> Vec<String> {
    let mut reasons = Vec::new();
    if let Err(reason) = check_command(root, units, unit) {
        reasons.push(reason);
    }
    if unit.prepare.as_deref().is_some_and(|command| !read_only_prepare(command)) {
        reasons.push("blocking prepare must be a read-only probe; move binary, Wasm or fixture preparation hourly".into());
    }
    match unit.measured_ms {
        Some(ms) if ms > MAX_MEASURED_MS => {
            reasons.push(format!("blocking measured_ms is {ms} ms, over {MAX_MEASURED_MS} ms"))
        }
        None => reasons.push(format!(
            "blocking units need a declared measured_ms; run scripts/gate measure {} --check and declare a measured or hourly row",
            unit.id
        )),
        _ => {}
    }
    reasons
}

pub(super) fn literal(word: &str) -> bool {
    word.bytes().all(|b| b.is_ascii_alphanumeric() || b"_./:=,+@%^-".contains(&b))
}

fn words(step: &str) -> Option<Vec<&str>> {
    let words: Vec<_> = step.split_ascii_whitespace().collect();
    (!step.contains(['\n', '\r']) && !words.is_empty() && words.iter().all(|w| literal(w)))
        .then_some(words)
}

/// Bun treats a positional argument as a path filter; a blocking one names one test file in
/// the checkout, which the unit's inputs cover both as written and as it resolves.
fn test_file(root: &Path, units: &Units, unit: &Unit, word: &str) -> bool {
    let name = word.rsplit('/').next().unwrap_or(word);
    let stem = ["mjs", "cjs", "mts", "cts", "js", "jsx", "ts", "tsx"]
        .iter()
        .find_map(|extension| name.strip_suffix(extension)?.strip_suffix('.'));
    word.contains('/')
        && stem.is_some_and(|stem| {
            [".test", "_test", ".spec", "_spec"].iter().any(|kind| stem.ends_with(kind))
        })
        && covered_path(root, units, unit, word).is_some_and(|path| path.is_file())
}

/// The resolved path of a relative path without `..` that stays in the checkout, when the
/// unit's inputs cover it both as written and as it resolves.
fn covered_path(root: &Path, units: &Units, unit: &Unit, word: &str) -> Option<PathBuf> {
    let covered =
        |path: &Path| path.to_str().is_some_and(|path| units.reads(unit, path, None).is_some());
    let written: PathBuf =
        Path::new(word).components().filter(|c| *c != std::path::Component::CurDir).collect();
    let root = root.canonicalize().ok()?;
    let path = root.join(word).canonicalize().ok()?;
    (!word.starts_with('/')
        && !word.split('/').any(|part| part == "..")
        && covered(&written)
        && path.strip_prefix(&root).is_ok_and(covered))
    .then_some(path)
}

/// Whether every path a command's `bun test` steps name stays in the checkout and in the
/// unit's inputs as written and as it resolves; the game and GPU scope reads them as written.
fn bun_files(root: &Path, units: &Units, unit: &Unit, command: &str) -> bool {
    let steps = crate::hourly::artifacts::steps(command).unwrap_or_default();
    steps.iter().all(|step| match step.words.as_slice() {
        [bun, test, files @ ..] if bun == "bun" && test == "test" => {
            files.iter().all(|file| covered_path(root, units, unit, file).is_some())
        }
        _ => true,
    })
}

fn check_command(root: &Path, units: &Units, unit: &Unit) -> Result<(), String> {
    let command = unit.check.as_str();
    for step in command.split("&&").map(str::trim) {
        if BLOCKING_SCRIPTS.iter().any(|&(check, reason)| check == step && !reason.is_empty()) {
            continue;
        }
        let words = words(step).ok_or(
            "blocking checks need literal cargo test, bun test, or a named script, joined only by &&",
        )?;
        let mut args = words.as_slice();
        while let Some((name, value)) = args.first().and_then(|word| word.split_once('=')) {
            if !matches!(name, "CARGO_BUILD_JOBS" | "CARGO_INCREMENTAL")
                || value.parse::<u32>().is_err()
            {
                return Err(format!("blocking checks cannot assign {name}; use only numeric CARGO_BUILD_JOBS or CARGO_INCREMENTAL"));
            }
            args = &args[1..];
        }
        match args {
            ["cargo", "test", args @ ..] => {
                let end = args.iter().position(|word| *word == "--").unwrap_or(args.len());
                flags(&args[..end], CARGO_FLAGS, CARGO_VALUES, |_| true, "Cargo")?;
                if end < args.len() {
                    flags(&args[end + 1..], HARNESS_FLAGS, HARNESS_VALUES, |_| true, "harness")?;
                }
            }
            ["bun", "test", args @ ..] => {
                let mut files = Vec::new();
                flags(args, &[], BUN_VALUES, |file| {
                    files.push(file.to_owned());
                    true
                }, "Bun")?;
                if files.is_empty() {
                    return Err("blocking Bun tests need explicit test files".into());
                }
                if let Some(file) = files.iter().find(|file| !test_file(root, units, unit, file)) {
                    return Err(format!(
                        "blocking Bun tests need explicit test files; {file} is not a test file in the tree and the unit's inputs"
                    ));
                }
            }
            [command, ..] => return Err(format!(
                "blocking checks cannot use {command}; declare cargo test, bun test, or a named script with a reason"
            )),
            [] => return Err("blocking checks need a command after their assignments".into()),
        }
    }
    Ok(())
}

fn flags(
    words: &[&str],
    switches: &[&str],
    values: &[&str],
    mut positional: impl FnMut(&str) -> bool,
    kind: &str,
) -> Result<(), String> {
    let mut words = words.iter().copied();
    while let Some(word) = words.next() {
        let (flag, inline) = word.split_once('=').map_or((word, None), |(k, v)| (k, Some(v)));
        if !word.starts_with('-') && positional(word)
            || inline.is_none() && switches.contains(&word)
        {
            continue;
        }
        let refusal = || {
            format!("blocking {kind} does not admit {word}; use listed debug test arguments or move the command hourly")
        };
        if !values.contains(&flag) {
            return Err(refusal());
        }
        let value = inline
            .or_else(|| words.next())
            .filter(|v| !v.is_empty() && !v.starts_with('-'))
            .ok_or_else(refusal)?;
        if flag == "--profile" && !matches!(value, "dev" | "test") {
            return Err("blocking Cargo commands allow only --profile dev or test".into());
        }
    }
    Ok(())
}

fn read_only_prepare(command: &str) -> bool {
    words(command).is_some_and(|args| {
        matches!(
            args.as_slice(),
            ["true" | ":"] | ["test", "-f" | "-d" | "-x", _] | ["command", "-v", _]
        )
    })
}
