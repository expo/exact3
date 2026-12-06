//! What a passing test command's log must show before it earns a pass (loop/README.md).
use super::{has_target_selector, CARGO_VALUE_FLAGS};
use crate::process::Output;
use std::collections::{BTreeMap, BTreeSet};

const LIBTEST_VALUE_FLAGS: &[&str] =
    &["--skip", "--test-threads", "--format", "--logfile", "--shuffle-seed", "--color", "-Z"];
const SEPARATORS: &[&str] = &["&&", "||", ";", "|"];

/// One simple command of a command line.
pub(crate) struct Step {
    /// The separator joining it to the step before; `None` for the first.
    pub(crate) joined: Option<String>,
    /// `NAME=value` words before the program, an enclosing `sh -c`'s first.
    pub(crate) assignments: Vec<String>,
    pub(crate) words: Vec<String>,
}

fn assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// The simple commands a command line runs, in order: words split at `&&`, `||`, `;` and `|`,
/// each after an optional `env` and its assignments, and each `sh -c <script>` read as the
/// steps of its script. Game-row admission and completion evidence both read a command
/// through this, so a wrapped `cargo test` meets the rules a bare one does.
pub(crate) fn steps(line: &str) -> Option<Vec<Step>> {
    let words = shlex::split(&line.replace("&&", " && "))?;
    let mut steps = Vec::new();
    let mut joined: Option<String> = None;
    let mut start = 0;
    for end in 0..=words.len() {
        let separator = words.get(end).filter(|word| SEPARATORS.contains(&word.as_str()));
        if end < words.len() && separator.is_none() {
            continue;
        }
        let mut rest = &words[start..end];
        if rest.first().is_some_and(|word| word == "env") {
            rest = &rest[1..];
        }
        let (assignments, rest) = rest.split_at(rest.iter().take_while(|w| assignment(w)).count());
        match rest {
            [shell, flag, script] if shell == "sh" && flag == "-c" => {
                let mut inner = self::steps(script)?;
                for step in &mut inner {
                    step.assignments.splice(0..0, assignments.iter().cloned());
                }
                if let Some(first) = inner.first_mut() {
                    first.joined.clone_from(&joined);
                }
                steps.extend(inner);
            }
            _ => steps.push(Step {
                joined: joined.clone(),
                assignments: assignments.to_vec(),
                words: rest.to_vec(),
            }),
        }
        joined = separator.cloned();
        start = end + 1;
    }
    Some(steps)
}

/// A harness as Cargo's run header introduces it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Lib,
    Bin,
    Example,
    Test,
    Bench,
    Doc,
}

/// A harness the command names, with the target name spelled as Cargo spells executables.
type Harness = (Kind, Option<String>);

fn normal(name: &str) -> String {
    name.replace('-', "_")
}

/// Each local target's kind per workspace, keyed by the workspace's manifest, from Cargo
/// metadata.
#[derive(Default)]
pub(crate) struct Targets(BTreeMap<String, Workspace>);

/// A workspace's package directories, and each target's kind by its source relative to its
/// package and its name as Cargo spells executables. `None` marks a pair two packages give two
/// kinds.
#[derive(Default)]
struct Workspace {
    members: BTreeSet<String>,
    kinds: BTreeMap<(String, String), Option<Kind>>,
}

impl Targets {
    /// The root workspace's, from each package's directory and targets as `Units` reads them.
    pub(crate) fn new<'a>(
        packages: impl IntoIterator<Item = (&'a str, &'a [crate::units::Target])>,
    ) -> Self {
        let mut targets = Self::default();
        targets.add("Cargo.toml", packages);
        targets
    }

    /// Another workspace's, by its manifest relative to the root.
    pub(crate) fn add<'a>(
        &mut self,
        manifest: &str,
        packages: impl IntoIterator<Item = (&'a str, &'a [crate::units::Target])>,
    ) {
        let workspace = self.0.entry(manifest.to_owned()).or_default();
        let targets = &mut workspace.kinds;
        for (directory, package) in packages {
            workspace.members.insert(directory.to_owned());
            for target in package {
                let kind = match target.kind.first().map(String::as_str) {
                    Some("bin") => Kind::Bin,
                    Some("example") => Kind::Example,
                    Some("test") => Kind::Test,
                    Some("bench") => Kind::Bench,
                    Some("custom-build") | None => continue,
                    Some(_) => Kind::Lib,
                };
                let source = if directory.is_empty() {
                    Some(target.src_path.as_str())
                } else {
                    target.src_path.strip_prefix(directory).and_then(|s| s.strip_prefix('/'))
                };
                let Some(source) = source else { continue };
                targets
                    .entry((source.to_owned(), normal(&target.name)))
                    .and_modify(|known: &mut Option<Kind>| {
                        if *known != Some(kind) {
                            *known = None;
                        }
                    })
                    .or_insert(Some(kind));
            }
        }
    }

    /// The workspace a step's `--manifest-path` selects: the root's without one, the workspace
    /// whose manifest or member it names, and none for a manifest outside every one read.
    fn selected(&self, manifest: Option<&str>) -> Option<&Workspace> {
        let Some(manifest) = manifest else { return self.0.get("Cargo.toml") };
        let path = super::workspaces::relative_manifest(manifest)?;
        let path = path.to_str()?;
        let directory = path.strip_suffix("Cargo.toml")?.trim_end_matches('/');
        self.0.get(path).or_else(|| self.0.values().find(|w| w.members.contains(directory)))
    }
}

/// Cargo prints `Running unittests <source> (<executable>)` for library, binary and example
/// harnesses, `Running <source> (<executable>)` for integration tests and benchmarks, and
/// `Doc-tests <crate>`; the source is relative to its package. The kind is the selected
/// workspace's metadata's for that source and executable name. A target outside the metadata
/// read is read from where Cargo puts it: example harnesses under `examples/`, and Cargo's
/// default paths.
fn header(line: &str, workspace: Option<&Workspace>) -> Option<(Kind, String)> {
    let line = line.trim();
    if let Some(name) = line.strip_prefix("Doc-tests ") {
        return Some((Kind::Doc, normal(name)));
    }
    let (source, executable) =
        line.strip_prefix("Running ")?.strip_suffix(')')?.rsplit_once(" (")?;
    let mut parts = executable.rsplit('/');
    let file = parts.next()?;
    let directory = parts.next();
    let name = normal(file.rsplit_once('-').map_or(file, |(name, _)| name));
    let unit = source.strip_prefix("unittests ");
    let key = (unit.unwrap_or(source).to_owned(), name.clone());
    let known = workspace.and_then(|workspace| workspace.kinds.get(&key));
    let kind = known.copied().flatten().unwrap_or(match unit {
        None => Kind::Test,
        Some(_) if directory == Some("examples") => Kind::Example,
        Some(path) if path == "src/main.rs" || path.starts_with("src/bin/") => Kind::Bin,
        Some(_) => Kind::Lib,
    });
    Some((kind, name))
}

#[derive(Default)]
struct Words<'a> {
    names: Vec<&'a str>,
    harnesses: Vec<Harness>,
    flags: BTreeSet<&'a str>,
    manifest: Option<&'a str>,
}

/// Positional filters, named harnesses and flags, reading `--flag=value` as `--flag value`.
fn words<'a>(words: &'a [String], values: &[&str], cargo: bool) -> Words<'a> {
    let mut read = Words::default();
    let mut words = words.iter().map(String::as_str);
    while let Some(word) = words.next() {
        if !word.starts_with('-') {
            read.names.push(word);
            continue;
        }
        let (flag, inline) = word.split_once('=').map_or((word, None), |(f, v)| (f, Some(v)));
        let value = inline.or_else(|| values.contains(&flag).then(|| words.next()).flatten());
        let kind = match flag {
            "--lib" => Some(Kind::Lib),
            "--doc" => Some(Kind::Doc),
            "--bin" => Some(Kind::Bin),
            "--example" => Some(Kind::Example),
            "--test" => Some(Kind::Test),
            _ => None,
        };
        if let Some(kind) = kind.filter(|_| cargo) {
            let name = value.filter(|_| !matches!(kind, Kind::Lib | Kind::Doc)).map(normal);
            read.harnesses.push((kind, name));
        }
        if cargo && flag == "--manifest-path" {
            read.manifest = value;
        }
        read.flags.insert(flag);
    }
    read
}

#[derive(Default)]
pub(super) struct TestEvidence<'a> {
    cargo: Vec<Option<CargoEvidence<'a>>>,
    bun: usize,
}

struct CargoEvidence<'a> {
    /// Harnesses the command names; each needs its own pass.
    harnesses: Vec<Harness>,
    names: Vec<&'a str>,
    exact: bool,
    /// The manifest the step names, whose workspace's metadata gives its harnesses' kinds.
    manifest: Option<&'a str>,
}

/// One libtest run: from a Cargo run header to the next, so a line a test prints stays in its
/// harness; before any header (a quiet run), also from a further `running N tests` line after a
/// summary.
#[derive(Default)]
struct Run<'a> {
    harness: Option<(Kind, String)>,
    passed: Vec<&'a str>,
    ignored: Vec<&'a str>,
    /// A test whose output, under `--nocapture`, came between its name and its result.
    pending: Option<&'a str>,
    /// The last `test result:` line; a line a test prints comes before libtest's own.
    summary: Option<&'a str>,
}

impl<'a> Run<'a> {
    fn read(&mut self, line: &'a str) {
        if let Some(summary) = line.strip_prefix("test result: ") {
            self.summary = Some(summary);
            return;
        }
        let test = line.strip_prefix("test ").map(str::trim_end).and_then(|rest| {
            rest.split_once(" ... ").or_else(|| rest.strip_suffix(" ...").map(|name| (name, "")))
        });
        if let Some((name, result)) = test {
            let name = name.strip_suffix(" - should panic").unwrap_or(name);
            self.pending = None;
            match result {
                "ok" => self.passed.push(name),
                "FAILED" => {}
                _ if result == "ignored" || result.starts_with("ignored, ") => {
                    self.ignored.push(name)
                }
                _ => self.pending = Some(name),
            }
        } else if let Some(name) = self.pending {
            match line.trim() {
                "ok" => {
                    self.passed.push(name);
                    self.pending = None;
                }
                "FAILED" => self.pending = None,
                _ => {}
            }
        }
    }
}

impl CargoEvidence<'_> {
    fn matches(&self, name: &str, filter: &str) -> bool {
        if self.exact {
            name == filter
        } else {
            name.contains(filter)
        }
    }

    fn satisfied<'a>(&self, log: impl Iterator<Item = &'a str>, targets: &Targets) -> bool {
        let mut runs = vec![Run::default()];
        let workspace = targets.selected(self.manifest);
        for line in log {
            if let Some(found) = header(line, workspace) {
                runs.push(Run { harness: Some(found), ..Run::default() });
                continue;
            }
            let run = runs.last_mut().unwrap();
            if run.harness.is_none() && run.summary.is_some() && libtest_count_line(line).is_some()
            {
                runs.push(Run::default());
            }
            runs.last_mut().unwrap().read(line);
        }
        let mut summaries = Vec::new();
        let mut passing_tests = BTreeSet::new();
        for run in &runs {
            let Some(summary) = run.summary else { continue };
            let Some((passed, counts)) =
                summary.strip_prefix("ok. ").and_then(|text| text.split_once(" passed; "))
            else {
                return false;
            };
            let Ok(passed) = passed.parse::<usize>() else { return false };
            if !counts.starts_with("0 failed;") {
                return false;
            }
            let ignored = counts
                .strip_prefix("0 failed; ")
                .and_then(|counts| counts.split_once(" ignored;"))
                .is_some_and(|(ignored, _)| ignored.parse::<usize>().is_ok_and(|n| n > 0));
            let matching_ignored = run
                .ignored
                .iter()
                .any(|name| self.names.iter().any(|filter| self.matches(name, filter)));
            if passed > 0 {
                passing_tests.extend(run.passed.iter().copied());
            } else if matching_ignored && ignored {
                return false;
            }
            summaries.push((&run.harness, passed));
        }
        let named = self.harnesses.iter().all(|(kind, name)| {
            let mut runs = summaries
                .iter()
                .filter(|(found, _)| {
                    found.as_ref().is_some_and(|(found_kind, found_name)| {
                        found_kind == kind && name.as_ref().is_none_or(|name| name == found_name)
                    })
                })
                .peekable();
            runs.peek().is_some() && runs.all(|(_, passed)| *passed > 0)
        });
        named
            && summaries.iter().any(|(_, passed)| *passed > 0)
            && self
                .names
                .iter()
                .all(|filter| passing_tests.iter().any(|name| self.matches(name, filter)))
    }
}

fn bun_summary(lines: &[&str]) -> Option<u64> {
    let ran = |line: &&str| {
        line.strip_prefix("Ran ").and_then(|rest| rest.split_once(' ')).is_some_and(
            |(count, rest)| {
                count.parse::<u64>().is_ok()
                    && (rest.starts_with("test across ") || rest.starts_with("tests across "))
            },
        )
    };
    let at = lines.iter().rposition(ran)?;
    let mut counts = lines[..at].iter().rev().map_while(|line| {
        let (count, kind) = line.split_once(' ')?;
        Some((count.parse::<u64>().ok()?, kind))
    });
    counts.find(|(_, kind)| *kind == "pass").map(|(n, _)| n)
}

/// Each Bun invocation's pass count. For a single declared invocation, its terminal summary is
/// read across the whole output without splitting on printed `bun test v... (...)` lines. When a
/// combined log covers several invocations, each runs from its `bun test v<version> (<build>)`
/// header to the next.
fn bun_passes(log: &str, expected: usize) -> Vec<Option<u64>> {
    let lines: Vec<_> = log.lines().map(str::trim).collect();
    if expected <= 1 {
        return bun_summary(&lines).into_iter().map(Some).collect();
    }
    let header = |line: &&str| line.starts_with("bun test v") && line.ends_with(')');
    let mut starts: Vec<_> = (0..lines.len()).filter(|&i| header(&lines[i])).collect();
    let headed = !starts.is_empty();
    if !headed {
        starts.push(0);
    }
    let ends = starts.iter().skip(1).copied().chain([lines.len()]);
    let mut summaries = Vec::new();
    for (start, end) in starts.iter().copied().zip(ends) {
        let summary = bun_summary(&lines[start..end]);
        if summary.is_some() || headed {
            summaries.push(summary);
        }
    }
    summaries
}

/// Individual `&&`-joined steps when a blocking command chains more than one Bun invocation, so
/// execution delimits each invocation's output without splitting a combined log on printed
/// headers.
pub(crate) fn chained_bun_steps(command: &str) -> Option<Vec<String>> {
    let steps = steps(command)?;
    if TestEvidence::required(&steps, true).bun <= 1
        || steps.iter().skip(1).any(|step| step.joined.as_deref() != Some("&&"))
        || steps.iter().any(|step| {
            matches!(
                step.words.first().map(String::as_str),
                None | Some("cd" | "export" | "set" | "unset" | "." | "source")
            )
        })
    {
        return None;
    }
    let quote =
        |word: &str| shlex::try_quote(word).map_or_else(|_| word.to_owned(), |q| q.into_owned());
    Some(
        steps
            .into_iter()
            .map(|step| {
                step.assignments
                    .into_iter()
                    .map(|pair| {
                        let (name, value) = pair.split_once('=').unwrap();
                        format!("{name}={}", quote(value))
                    })
                    .chain(step.words.iter().map(|word| quote(word)))
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect(),
    )
}

impl<'a> TestEvidence<'a> {
    pub(super) fn required(steps: &'a [Step], blocking: bool) -> Self {
        let mut evidence = Self::default();
        for step in steps {
            let step = step.words.as_slice();
            let Some(i) =
                step.windows(2).position(|pair| pair[0] == "cargo" || pair == ["bun", "test"])
            else {
                continue;
            };
            if step[i] == "bun" {
                evidence.bun += usize::from(blocking);
                continue;
            }
            let args = &step[i + 2..];
            let listing = |w: &String| matches!(w.as_str(), "--list" | "--help" | "-h");
            if step[i + 1] != "test"
                || args.iter().any(|w| w == "--no-run")
                || !blocking && args.iter().any(listing)
            {
                evidence.cargo.push(None);
                continue;
            }
            let split = args.iter().position(|w| w == "--").unwrap_or(args.len());
            let cargo = self::words(&args[..split], CARGO_VALUE_FLAGS, true);
            let harness =
                self::words(args.get(split + 1..).unwrap_or_default(), LIBTEST_VALUE_FLAGS, false);
            let names: Vec<_> = cargo.names.into_iter().chain(harness.names).collect();
            let selects = has_target_selector(&args[..split])
                || cargo.flags.contains("--doc")
                || harness.flags.contains("--skip")
                || harness.flags.contains("--ignored");
            let required = !names.is_empty() || blocking && selects;
            evidence.cargo.push(required.then(|| CargoEvidence {
                harnesses: cargo.harnesses,
                exact: harness.flags.contains("--exact"),
                names,
                manifest: cargo.manifest,
            }));
        }
        evidence
    }

    pub(super) fn satisfied(&self, log: &str, blocking: bool, targets: &Targets) -> bool {
        let has_cargo_evidence = self.cargo.iter().any(Option::is_some);
        if !blocking {
            return !has_cargo_evidence || libtest_count(log) > 0;
        }
        if let [Some(cargo)] = self.cargo.as_slice() {
            if !cargo.satisfied(log.lines(), targets) {
                return false;
            }
        } else if has_cargo_evidence {
            let mut runs = log.lines().peekable();
            for cargo in &self.cargo {
                if runs.find(|line| line.trim_start().starts_with("Finished ")).is_none() {
                    return false;
                }
                let mut lines = std::iter::from_fn(|| {
                    runs.next_if(|line| !line.trim_start().starts_with("Finished "))
                });
                if let Some(cargo) = cargo {
                    if !cargo.satisfied(&mut lines, targets) {
                        return false;
                    }
                } else {
                    lines.for_each(drop);
                }
            }
        }
        let bun = bun_passes(log, self.bun);
        self.bun == 0 || bun.len() >= self.bun && bun.iter().all(|pass| pass.is_some_and(|n| n > 0))
    }
}

pub(crate) fn needs_test_evidence(text: &str) -> bool {
    let steps = steps(text).unwrap_or_default();
    let evidence = TestEvidence::required(&steps, true);
    evidence.cargo.iter().any(Option::is_some) || evidence.bun > 0
}

fn libtest_count_line(line: &str) -> Option<u64> {
    let (number, kind) = line.strip_prefix("running ")?.split_once(' ')?;
    matches!(kind.trim_end(), "test" | "tests").then(|| number.parse::<u64>().ok()).flatten()
}

pub(crate) fn libtest_count(log: &str) -> u64 {
    log.lines().filter_map(libtest_count_line).sum()
}

pub(crate) fn refuse_empty_tests(
    text: &str,
    output: &mut Output,
    require_run: bool,
    targets: &Targets,
) {
    if !output.success {
        return;
    }
    let steps = steps(text).unwrap_or_default();
    if !TestEvidence::required(&steps, require_run).satisfied(&output.log, require_run, targets) {
        output.success = false;
        output.code = Some(1);
        output.log.push_str(
            "\ntest-filter-empty: require a pass for each filter, in each harness a check names, and in any check that selects harnesses or skips tests",
        );
    }
}
