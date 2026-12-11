//! Added lines are checked for conflict markers, pinned Rust formatting, and Swift formatting.
use crate::process::{capture_unless, stopped, MACHINE_LIMIT};
use crate::tree::Inputs;
use crate::units::Units;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;
use std::time::Instant;

/// Without `--color never`, rustfmt colours its diff whenever `TERM` names a colour terminal, even
/// into a file, and no hunk line then starts with `-` or `+`.
pub(super) const SCRIPT: &str = r#"exec rustfmt "+$0" --color never --edition "$1" --check < "$2""#;

/// Formats a Swift file into a temporary copy in the batch's directory and emits unified
/// zero-context hunks against the original file. On platforms without Swift tooling, prints a
/// single marker line and exits 0.
pub(super) const SWIFT_SCRIPT: &str = r#"set -e
file=$0
tmp=$(mktemp "$EXACT_LOOP_SCRATCH/XXXXXXXX")
trap 'rm -f "$tmp"' EXIT
if command -v swift-format >/dev/null 2>&1; then
    swift-format format "$file" > "$tmp"
elif command -v xcrun >/dev/null 2>&1 && xcrun --find swift-format >/dev/null 2>&1; then
    xcrun swift-format format "$file" > "$tmp"
else
    printf 'swift-format-unavailable\n'
    exit 0
fi
status=0
diff -U0 "$file" "$tmp" || status=$?
[ "$status" -le 1 ]"#;

/// The most formatter processes that run at once.
const WORKERS: usize = 16;

/// Each (file, line, category, fix): added conflict markers and overlapping rustfmt hunks.
/// A file in no local package is not formatted, as `cargo fmt --all` leaves it.
pub(crate) fn refusals(
    root: &Path,
    change: (&str, &str),
    units: &Units,
    inputs: &Inputs,
    deadline: Option<Instant>,
    work: &crate::work::Work,
    tools: &[(&str, &Path)],
) -> Result<Vec<(String, usize, &'static str, String)>, String> {
    let workers = std::thread::available_parallelism().map_or(1, usize::from).min(WORKERS);
    refusals_with(workers, root, change, units, inputs, deadline, work, tools)
}

/// `batch`, run again one command at a time when the machine's limit was all that stopped it: a
/// capture then holds the descriptors it held before the commands ran at once.
fn captures(
    commands: &[(PathBuf, Vec<&str>)],
    tools: &[(&str, &Path)],
    deadline: Option<Instant>,
    workers: usize,
) -> Vec<Result<String, String>> {
    let results = batch(commands, tools, deadline, workers);
    let mut stops =
        results.iter().filter_map(|result| result.as_ref().err()).filter(|e| stopped(e)).peekable();
    if workers > 1 && stops.peek().is_some() && stops.all(|e| e.starts_with(MACHINE_LIMIT)) {
        return batch(commands, tools, deadline, 1);
    }
    results
}

/// Each file's command, run in the file's directory by at most `workers` processes at once, with
/// the results in the files' order. A call of `capture` owns its process group, its logs and its
/// signal flags and waits only for its own child; the calls share what they only read and the
/// signal registry, which registers from any thread. A command taken after a stop is not started
/// and carries that stop, so the first stop in the files' order is one that happened. A stop also
/// ends each command that is running, whose capture reaps its process group. A command so ended
/// removes nothing, so its temporary copy is in `EXACT_LOOP_SCRATCH`, which ends with the batch.
fn batch(
    commands: &[(PathBuf, Vec<&str>)],
    tools: &[(&str, &Path)],
    deadline: Option<Instant>,
    workers: usize,
) -> Vec<Result<String, String>> {
    let scratch = match tempfile::tempdir() {
        Ok(scratch) => scratch,
        Err(e) => {
            return commands.iter().map(|_| Err(format!("temporary directory: {e}"))).collect()
        }
    };
    let tools: Vec<_> =
        tools.iter().copied().chain([("EXACT_LOOP_SCRATCH", scratch.path())]).collect();
    let (next, stop) = (AtomicUsize::new(0), OnceLock::new());
    let results: Vec<_> = commands.iter().map(|_| OnceLock::new()).collect();
    let work = || loop {
        let at = next.fetch_add(1, Ordering::Relaxed);
        let Some((file, args)) = commands.get(at) else { break };
        let result = match stop.get() {
            Some(stop) => Err(String::clone(stop)),
            None => {
                let stop = || stop.get().cloned();
                capture_unless(file.parent().unwrap(), args, &tools, deadline, stop, None)
            }
        };
        if let Some(e) = result.as_ref().err().filter(|e| stopped(e)) {
            let _ = stop.set(e.clone());
        }
        let _ = results[at].set(result);
    };
    // The calling thread is one worker, and the only one where the machine gives no thread.
    std::thread::scope(|scope| {
        for _ in 1..workers.min(commands.len()) {
            if std::thread::Builder::new().spawn_scoped(scope, &work).is_err() {
                break;
            }
        }
        work();
    });
    // A worker leaves only when every command is taken, and sets what it takes.
    results.into_iter().map(|result| result.into_inner().unwrap()).collect()
}

/// `refusals`, with at most `workers` formatters running at once.
#[allow(clippy::too_many_arguments)]
pub(super) fn refusals_with(
    workers: usize,
    root: &Path,
    (base, tree): (&str, &str),
    units: &Units,
    inputs: &Inputs,
    deadline: Option<Instant>,
    work: &crate::work::Work,
    tools: &[(&str, &Path)],
) -> Result<Vec<(String, usize, &'static str, String)>, String> {
    let diff =
        ["git", "diff-tree", "-r", "-p", "-U0", "--no-renames", "--no-color", base, tree, "--"];
    let diff = work.capture_lossy(root, &diff, &[], deadline)?;
    let added = additions(&diff)?;
    let mut refusals = Vec::new();
    for (&file, lines) in &added {
        let paired = |prefix| lines.values().any(|line| line.starts_with(prefix));
        if paired("<<<<<<< ") && paired(">>>>>>> ") {
            for (&at, &line) in lines {
                if line == "======="
                    || ["<<<<<<< ", ">>>>>>> ", "||||||| "].iter().any(|p| line.starts_with(p))
                {
                    refusals.push((file.into(), at, "conflict-marker", "resolve the conflict and remove its markers; quote or indent intentional examples".into()));
                }
            }
        }
    }
    let swift: Vec<_> = added
        .iter()
        .filter(|(file, lines)| file.ends_with(".swift") && !lines.is_empty())
        .collect();
    let mut commands = Vec::new();
    for &(file, _) in &swift {
        let name = Path::new(file).file_name().unwrap().to_str().ok_or("non UTF-8 file name")?;
        commands.push((root.join(file), vec!["sh", "-c", SWIFT_SCRIPT, name]));
    }
    for ((file, lines), text) in
        swift.into_iter().zip(captures(&commands, tools, deadline, workers))
    {
        let added_lines: BTreeSet<_> = lines.keys().copied().collect();
        let text = match text {
            Ok(text) => text,
            Err(e) if stopped(&e) => return Err(e),
            Err(e) => {
                let first = e.lines().next().unwrap_or_default();
                refusals.push((
                    (*file).into(),
                    *added_lines.first().unwrap(),
                    "swift-format",
                    format!("swift-format failed on {file}: {first}"),
                ));
                continue;
            }
        };
        if text.trim() == "swift-format-unavailable" {
            #[cfg(target_os = "macos")]
            refusals.push((
                (*file).into(),
                *added_lines.first().unwrap(),
                "swift-format",
                format!("swift-format did not run; install Xcode command-line tools and run `xcrun swift-format format -i {file}`"),
            ));
            continue;
        }
        let changed = unified_old_lines(&text);
        let fix = format!("swift-format changes it; run `xcrun swift-format format -i {file}`");
        for &line in added_lines.intersection(&changed) {
            if !(added_lines.contains(&(line - 1)) && changed.contains(&(line - 1))) {
                refusals.push(((*file).into(), line, "swift-format", fix.clone()));
            }
        }
    }
    let Some(pin) = inputs.get("rust-toolchain.toml") else { return Ok(refusals) };
    let pin: toml::Value = toml::from_str(&String::from_utf8_lossy(pin.bytes()?))
        .map_err(|e| format!("rust-toolchain.toml: {e}"))?;
    let channel = pin.get("toolchain").and_then(|t| t.get("channel")).and_then(|c| c.as_str());
    let channel = channel.ok_or("rust-toolchain.toml: pin [toolchain] channel")?;
    let mut rust = Vec::new();
    let mut commands = Vec::new();
    for (file, lines) in
        added.iter().filter(|(file, lines)| file.ends_with(".rs") && !lines.is_empty())
    {
        let Some(package) = units.owner(file).map(|name| &units.packages[name]) else { continue };
        let edition = package.edition.as_str();
        // From the file's directory, rustfmt reads the configuration that applies to it.
        let name = Path::new(file).file_name().unwrap().to_str().ok_or("non UTF-8 file name")?;
        commands.push((root.join(file), vec!["sh", "-c", SCRIPT, channel, edition, name]));
        rust.push((file, lines, edition));
    }
    for ((file, lines, edition), text) in
        rust.into_iter().zip(captures(&commands, tools, deadline, workers))
    {
        let added: BTreeSet<_> = lines.keys().copied().collect();
        let text = match text {
            Ok(text) => text,
            Err(e) if stopped(&e) => return Err(e),
            Err(e) => {
                let error = e[e.find("error").unwrap_or(0)..].lines().next().unwrap_or_default();
                let at = e.split("<stdin>:").nth(1).and_then(|r| r.split(':').next()?.parse().ok());
                let fix = match at {
                    Some(_) => format!("rustfmt cannot parse it: {error}"),
                    None => format!(
                        "rustfmt +{channel} did not run: {error}; run `rustup toolchain install {channel} --component rustfmt`"
                    ),
                };
                refusals.push((
                    (*file).into(),
                    at.unwrap_or(*added.first().unwrap()),
                    "rustfmt",
                    fix,
                ));
                continue;
            }
        };
        // Old line numbers of the hunks: a removed line, or both neighbours of an insertion.
        let (mut changed, mut at, mut removed) = (BTreeSet::new(), 0usize, false);
        for line in text.lines() {
            if let Some(start) = line.strip_prefix("Diff in <stdin>:") {
                (at, removed) = (start.trim_end_matches(':').parse().unwrap_or(0), false);
            } else if line.starts_with('-') {
                (_, at, removed) = (changed.insert(at), at + 1, true);
            } else if line.starts_with('+') {
                if !removed {
                    changed.extend([at.saturating_sub(1), at]);
                }
            } else {
                (at, removed) = (at + 1, false);
            }
        }
        let fix =
            format!("rustfmt changes it; run `rustfmt +{channel} --edition {edition} {file}`");
        for &line in added.intersection(&changed) {
            if !(added.contains(&(line - 1)) && changed.contains(&(line - 1))) {
                refusals.push(((*file).into(), line, "rustfmt", fix.clone()));
            }
        }
    }
    Ok(refusals)
}

fn unified_old_lines(diff: &str) -> BTreeSet<usize> {
    let mut changed = BTreeSet::new();
    for line in diff.lines() {
        let Some(rest) = line.strip_prefix("@@ -") else { continue };
        let old = rest.split(' ').next().unwrap_or_default();
        let (start, count) = match old.split_once(',') {
            Some((s, c)) => (s.parse::<usize>().unwrap_or(0), c.parse::<usize>().unwrap_or(0)),
            None => (old.parse::<usize>().unwrap_or(0), 1),
        };
        if count == 0 {
            changed.extend([start, start + 1]);
        } else {
            changed.extend(start..start + count);
        }
    }
    changed
}

fn additions(diff: &str) -> Result<BTreeMap<&str, BTreeMap<usize, &str>>, String> {
    let (mut added, mut file, mut at) = (BTreeMap::<_, BTreeMap<_, _>>::new(), None, 0);
    for line in diff.lines() {
        if line.starts_with("diff --git ") {
            file = None;
        } else if let Some(raw) = line.strip_prefix("+++ ").filter(|_| file.is_none()) {
            file = if raw == "/dev/null" {
                None
            } else {
                Some(
                    raw.strip_prefix("b/")
                        .ok_or_else(|| format!("{raw}: use a plain path"))?
                        .trim_end_matches('\t'),
                )
            };
        } else if let Some(hunk) = line.strip_prefix("@@ -") {
            let new = hunk.split(' ').nth(1).unwrap_or_default().trim_start_matches('+');
            at = new
                .split(',')
                .next()
                .unwrap_or_default()
                .parse()
                .map_err(|_| "invalid added-line hunk")?;
        } else if let (Some(name), Some(text)) = (file, line.strip_prefix('+')) {
            added.entry(name).or_default().insert(at, text);
            at += 1;
        }
    }
    Ok(added)
}
