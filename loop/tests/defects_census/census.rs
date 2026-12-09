// The census inventories declared test obligations and their static attachments.
// KNOWN LIMITS
// - Rust target, module and function conditions are unresolved. A launcher under
//   `#[cfg(any())]` can still give its literal web arguments credit.
// - The host check recognizes selected guard shapes only. For example,
//   `test Linux = "$(uname -s)"` is outside the recognized operand order.
// - Ignored Rust tests outside test directories are outside the orphan inventory.
//   For example, it omits `crash_holder_child` in session/ios/src/resident_tests.rs.
// - A module walk stops at a source outside the test inventory and named library entries.
//   For example, web/src/resource.rs includes web/tests/sources.rs, whose tests stay owed
//   even when the library test command selects them.
// - The scan resolves no macro-generated test names. For example, `browser_case!` in
//   web/tests/support/standalone-actions.rs expands to ignored tests absent from the ledger.
// - Witness prints are literal arguments to recognized log calls, either on one line or
//   wrapped immediately after the log call and optional stderr target.
//   The scan does not resolve calls, conditionals, or dynamic seeds.
//   The hourly run establishes whether a print was reached and the check succeeded.
use super::{shell::invocations, web_source::Imports};
use exact_loop::defects::{shape, Record, Table, QUALIFIED};
pub use exact_loop::defects::{PLATFORMS, TABLE as DEFECTS};

pub const LEDGER: &str = "defects/ignored-orphans.toml";
pub const WITNESSES: &str = "defects/witnesses.jsonl";
pub const CLASSES: [&str; 14] = [
    "inactive-route-paint-through",
    "spurious-history-entries",
    "dropped-back-or-dismissal-focus",
    "pointer-occlusion-bypass",
    "real-ime-composition",
    "rtl-and-bidi-composition",
    "multi-browser-divergence",
    "outside-process-assistive-tree",
    "skipped-android-probes",
    "verifier-fail-open-and-dishonest-receipts",
    "capability-door-and-transactional-refusal",
    "store-crash-cut-and-flush-durability",
    "web-control-writer-and-publication-parity",
    "asymmetric-throttling-and-quiet-scroll-wake",
];
use regex::Regex;
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    fs,
    path::{Component, Path},
    process::Command,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ledger {
    rust: Vec<String>,
    web: Vec<String>,
}

#[derive(Deserialize)]
struct Unit {
    check: String,
    gate: Option<bool>,
    prepare: Option<String>,
    build_prepare: Option<String>,
    tool_build: Option<String>,
    platform: Option<exact_loop::units::Platform>,
    package: Option<String>,
    awaited: Option<toml::Value>,
    unavailable_exit: Option<i32>,
    #[serde(default)]
    daily: bool,
    #[serde(default)]
    requires: Vec<String>,
    #[serde(default)]
    paths: Vec<String>,
}

pub fn census<'a>(
    root: &Path,
    files: impl Iterator<Item = &'a str>,
    previous: Option<&str>,
) -> Result<Vec<String>, String> {
    let table: Table = parse(DEFECTS, &read(root, DEFECTS)?)?;
    let defect_units: HashSet<_> =
        table.defect.iter().map(|row| row.unit.as_str()).filter(|unit| !unit.is_empty()).collect();
    let mut findings = Vec::new();
    let mut units = BTreeMap::new();
    let mut copies = Vec::new();
    let mut source_paths = BTreeSet::new();
    let mut manifests = BTreeMap::new();
    let input_file = "loop/tables/units/defects-census.toml";
    let inputs: Option<Unit> =
        read_existing(root, input_file)?.map(|text| parse(input_file, &text)).transpose()?;
    let named_sources: HashSet<_> = inputs
        .iter()
        .flat_map(|unit| &unit.paths)
        .map(String::as_str)
        .filter(|p| {
            [".rs", ".mjs", ".js", ".swift", ".py", ".sh"].iter().any(|ext| p.ends_with(ext))
        })
        .collect();
    let mut test_directories = BTreeSet::new();
    for path in files {
        let test_directory = test_directory(path);
        let source = test_directory.is_some() || named_sources.contains(path);
        let manifest = path.rsplit('/').next() == Some("Cargo.toml") && !out_of_scope(path);
        let unit_table = path.starts_with("loop/tables/units/") && path.ends_with(".toml");
        let copy_table = path.starts_with("copied/") && path.ends_with(".toml");
        if source {
            source_paths.insert(path);
            test_directories.extend(test_directory);
        }
        if !(manifest || unit_table || copy_table) {
            continue;
        }
        let Some(text) = read_existing(root, path)? else { continue };
        if let Some(name) =
            path.strip_prefix("loop/tables/units/").and_then(|p| p.strip_suffix(".toml"))
        {
            // Rows without these markers cannot drive either test scan or require a host.
            // Decode escaped declarations as well, since a TOML escape can spell a marker.
            if defect_units.contains(name)
                || name.starts_with("defects-")
                || text.contains('\\')
                || ["cargo", "ignore", "requires", "bun", "node"]
                    .iter()
                    .any(|marker| text.contains(marker))
            {
                units.insert(name, parse(path, &text)?);
            }
        } else if copy_table {
            copy_units(&parse(path, &text)?, path, &mut copies)?;
        } else if manifest {
            manifests.insert(path, text);
        }
    }
    if let Some(unit) = &inputs {
        for path in &test_directories {
            if root.join(path).is_dir() && !unit.paths.iter().any(|prefix| under(path, prefix)) {
                findings.push(format!(
                    "{input_file}: add {path} to paths so test changes select the census"
                ));
            }
        }
    }

    let sources = read_sources(
        root,
        source_paths,
        test_directories,
        named_sources,
        table.defect.iter().map(|row| row.seed.as_str()),
    )?;
    let ledger: Ledger = parse(LEDGER, &read(root, LEDGER)?)?;
    let previous: Option<Ledger> = previous.map(|text| parse(LEDGER, text)).transpose()?;
    let (rust, launches) = super::rust::orphans(
        &sources,
        &manifests,
        commands(units.values().chain(copies.iter().map(|(_, unit)| unit))),
    )?;
    let web = web_orphans(
        &sources,
        commands(units.values().chain(copies.iter().map(|(_, unit)| unit))),
        launches,
    );
    check_ledger(
        "Rust",
        &ledger.rust,
        previous.as_ref().map(|old| old.rust.as_slice()),
        rust,
        &mut findings,
    );
    check_ledger(
        "web",
        &ledger.web,
        previous.as_ref().map(|old| old.web.as_slice()),
        web,
        &mut findings,
    );
    check_defects(&table, &units, &sources, &manifests, &mut findings);
    check_witnesses(&table, read_existing(root, WITNESSES)?.as_deref(), &mut findings);
    check_platforms(
        units
            .iter()
            .map(|(name, unit)| (format!("loop/tables/units/{name}.toml"), unit))
            .chain(copies.iter().map(|(path, unit)| (path.clone(), unit))),
        &mut findings,
    );
    findings.sort();
    Ok(findings)
}

fn out_of_scope(path: &str) -> bool {
    ["vendor/", "trials/", "game/trials/", "js/vm/", "js/vm-api/", "js/vm-fixtures/", "js/test262/"]
        .iter()
        .any(|prefix| path.starts_with(prefix))
}

fn test_directory(path: &str) -> Option<&str> {
    if out_of_scope(path)
        || !(path.ends_with(".rs") || path.ends_with(".mjs"))
        || (path.contains("/src/") && !is_web_test(path))
    {
        return None;
    }
    let (parent, _) = path.split_once("/tests/")?;
    Some(&path[..parent.len() + "/tests".len()])
}

fn is_web_test(path: &str) -> bool {
    path.starts_with("web/tests/") && path.ends_with(".test.mjs")
}

// Single-line markers locate declarations and seeds in working source. Read through an
// attribute to its declaration in the original file, and through an import across lines.
// Intersect the scan with the Git inventory so ignored build output cannot count.
fn read_sources<'a>(
    root: &Path,
    paths: BTreeSet<&'a str>,
    directories: BTreeSet<&str>,
    named: HashSet<&str>,
    seeds: impl Iterator<Item = &'a str>,
) -> Result<BTreeMap<&'a str, String>, String> {
    let mut sources = BTreeMap::new();
    let roots: Vec<_> = directories
        .into_iter()
        .filter(|path| root.join(path).is_dir())
        .chain(named.into_iter().filter(|path| root.join(path).is_file()))
        .collect();
    if !roots.is_empty() {
        let mut scan = Command::new("rg");
        scan.current_dir(root).args([
            "--no-config",
            "--no-ignore",
            "--hidden",
            "--threads",
            "2",
            "-F",
            "--with-filename",
            "--no-heading",
            "--color",
            "never",
            "-0",
            "-g",
            "*.{rs,mjs,js,swift,py,sh}",
            "-g",
            "!**/target/**",
            "-g",
            "!**/node_modules/**",
            "-e",
            "ignore",
            "-e",
            "#[path",
            "-e",
            "#[ path",
            "-e",
            "mod ",
            "-e",
            "mod\t",
            "-e",
            "include",
            "-e",
            ".test.mjs",
            "-e",
            "import",
            "-e",
            "export",
        ]);
        for seed in seeds.filter(|s| !s.trim().is_empty()).collect::<BTreeSet<_>>() {
            scan.args(["-e", seed]);
        }
        let output = scan
            .arg("--")
            .args(roots)
            .output()
            .map_err(|error| format!("run rg to read census source inputs: {error}"))?;
        if !matches!(output.status.code(), Some(0 | 1)) {
            return Err(format!(
                "rg source inventory failed: {}",
                String::from_utf8_lossy(&output.stderr)
            ));
        }
        let matches = std::str::from_utf8(&output.stdout).map_err(|error| error.to_string())?;
        let mut read_full = BTreeSet::new();
        for line in matches.lines() {
            let (path, text) =
                line.split_once('\0').ok_or("rg did not return a file for a source match")?;
            let Some(&path) = paths.get(path) else { continue };
            let attribute = text.trim_start().strip_prefix("#[").map(str::trim_start);
            let needs_context = text.contains("seed refused: ")
                || if path.ends_with(".rs") {
                    text.contains("ignore")
                        || text.contains("include")
                        || text.contains(".test.mjs")
                        || text.contains("mod ")
                        || text.contains("mod\t")
                        || attribute.is_some_and(|attr| attr.starts_with("path"))
                } else {
                    path.ends_with(".mjs") && (text.contains("import") || text.contains("export"))
                };
            if needs_context {
                read_full.insert(path);
            } else {
                let lines: &mut String = sources.entry(path).or_default();
                lines.push_str(text);
                lines.push('\n');
            }
        }
        for path in read_full {
            if let Some(text) = read_existing(root, path)? {
                sources.insert(path, text);
            }
        }
    }
    // A module without import edges can still be reached by name and must count in the census.
    for path in paths.into_iter().filter(|path| is_web_test(path)) {
        if root.join(path).is_file() {
            sources.entry(path).or_default();
        }
    }
    Ok(sources)
}

fn read_existing(root: &Path, path: &str) -> Result<Option<String>, String> {
    match fs::read_to_string(root.join(path)) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("{path}: {error}")),
    }
}

fn read(root: &Path, path: &str) -> Result<String, String> {
    fs::read_to_string(root.join(path)).map_err(|error| format!("{path}: {error}"))
}

fn parse<T: serde::de::DeserializeOwned>(path: &str, text: &str) -> Result<T, String> {
    toml::from_str(text).map_err(|error| format!("{path}: {error}"))
}

fn copy_units(
    value: &toml::Value,
    path: &str,
    units: &mut Vec<(String, Unit)>,
) -> Result<(), String> {
    if value.get("check").and_then(toml::Value::as_str).is_some() {
        let unit = value.clone().try_into().map_err(|error| format!("{path}: {error}"))?;
        units.push((path.to_owned(), unit));
    }
    if let Some(table) = value.as_table() {
        for (key, child) in table {
            if child.is_table() || child.is_array() {
                copy_units(child, &format!("{path}.{key}"), units)?;
            }
        }
    }
    if let Some(array) = value.as_array() {
        for (index, child) in array.iter().enumerate() {
            if child.is_table() || child.is_array() {
                copy_units(child, &format!("{path}[{index}]"), units)?;
            }
        }
    }
    Ok(())
}

fn check_ledger(
    kind: &str,
    entries: &[String],
    previous: Option<&[String]>,
    orphans: BTreeMap<String, &str>,
    findings: &mut Vec<String>,
) {
    let distinct: BTreeSet<_> = entries.iter().map(String::as_str).collect();
    if distinct.len() != entries.len() {
        findings.push(format!("{LEDGER}: remove duplicate {kind} entries"));
    }
    if let Some(previous) = previous {
        let previous: BTreeSet<_> = previous.iter().map(String::as_str).collect();
        for added in distinct.difference(&previous) {
            findings
                .push(format!("{LEDGER}: {added}: the ledger may only shrink; schedule the test"));
        }
    }
    for stale in distinct.iter().filter(|entry| !orphans.contains_key(**entry)) {
        findings.push(format!("{LEDGER}: {stale}: test is gone or scheduled; remove the entry"));
    }
    for (entry, why) in orphans {
        if !distinct.contains(entry.as_str()) {
            findings.push(format!("{entry}: {why}"));
        }
    }
}

fn check_defects(
    table: &Table,
    units: &BTreeMap<&str, Unit>,
    sources: &BTreeMap<&str, String>,
    manifests: &BTreeMap<&str, String>,
    findings: &mut Vec<String>,
) {
    let mut cells = BTreeSet::new();
    let packages: BTreeMap<_, _> = manifests
        .iter()
        .filter_map(|(path, text)| {
            Some((super::rust::package_name(text)?, path.strip_suffix("Cargo.toml")?))
        })
        .collect();
    findings.extend(shape(table));
    for defect in &table.defect {
        let at = format!("{DEFECTS}: {}", defect.id);
        let cell = (defect.class.as_str(), defect.platform.as_str());
        if !CLASSES.contains(&cell.0) || !PLATFORMS.contains(&cell.1) {
            findings.push(format!("{at}: unknown class or platform: {} / {}", cell.0, cell.1));
        } else if !cells.insert(cell) {
            findings.push(format!("{at}: duplicate class/platform cell: {} / {}", cell.0, cell.1));
        }
        if defect.misshapen().is_some() {
            continue;
        }
        let no_seed = defect.unit.trim().is_empty();
        if defect.active() {
            let hourly = format!("defects-{}", defect.platform);
            let runner = units.get(hourly.as_str()).filter(|unit| {
                let command = unit.check.trim();
                unit.gate == Some(false)
                    && command.strip_prefix("CHROME_NO_SANDBOX=1 ").unwrap_or(command)
                        == format!("cargo run --offline --quiet -p exact-loop --bin exact-loop -- defects --platform {}", defect.platform)
            });
            match runner {
                None => findings.push(format!("{at}: active row needs hourly unit {hourly}")),
                // Hourly would report the runner's failure as the awaited event it names.
                Some(runner) if runner.awaited.is_some() => findings.push(format!(
                    "{at}: hourly unit {hourly} runs active rows; remove its awaited"
                )),
                // An active defect is witnessed each hour by its runner, which runs the whole
                // candidate unit, so the unit's own row may run daily.
                Some(runner) if runner.daily => findings
                    .push(format!("{at}: hourly unit {hourly} runs active rows; remove its daily")),
                Some(runner) => {
                    let code = units.get(defect.unit.as_str()).and_then(|u| u.unavailable_exit);
                    if code.is_some() && runner.unavailable_exit != code {
                        findings.push(format!(
                            "{at}: hourly unit {hourly} needs unavailable_exit = {}, the code of {}",
                            code.unwrap(),
                            defect.unit
                        ));
                    }
                }
            }
        }
        if no_seed {
            continue;
        }
        if let Some(unit) = units.get(defect.unit.as_str()) {
            let package_path = unit.package.as_deref().and_then(|name| packages.get(name));
            let mut inputs = sources.iter().filter(|(path, _)| {
                package_path.is_some_and(|prefix| path.starts_with(*prefix))
                    || unit.paths.iter().any(|prefix| under(path, prefix))
            });
            if defect.active() {
                let prefix = defect.witness_prefix();
                if !inputs.any(|(_, text)| has_witness_print(text, &prefix)) {
                    findings.push(format!(
                        "{at}: seed {:?} has no witness print in {}'s declared inputs",
                        defect.seed, defect.unit
                    ));
                }
            } else if !inputs.any(|(_, text)| text.contains(&defect.seed)) {
                findings.push(format!(
                    "{at}: seed {:?} is absent from {}'s declared inputs",
                    defect.seed, defect.unit
                ));
            }
        } else {
            findings.push(format!(
                "{at}: unit {:?} has no unit table; name a declared unit",
                defect.unit
            ));
        }
    }
    for class in CLASSES {
        for platform in PLATFORMS {
            if !cells.contains(&(class, platform)) {
                findings
                    .push(format!("{DEFECTS}: missing class/platform cell: {class} / {platform}"));
            }
        }
    }
}

// The scan reads code with block comments removed, carried across lines. A `/*` inside a
// string literal therefore hides what follows it, which refuses a print rather than credit one.
fn code_lines(text: &str) -> Vec<String> {
    let mut block = false;
    text.lines()
        .map(|mut rest| {
            let mut code = String::new();
            loop {
                let marker = if block { "*/" } else { "/*" };
                let Some(at) = rest.find(marker) else {
                    if !block {
                        code.push_str(rest);
                    }
                    return code;
                };
                if !block {
                    code.push_str(&rest[..at]);
                }
                rest = &rest[at + 2..];
                block = !block;
            }
        })
        .collect()
}

fn has_witness_print(text: &str, prefix: &str) -> bool {
    let lines = code_lines(text);
    for (index, raw) in lines.iter().enumerate() {
        let line = raw.trim_start();
        if ["//", "/*", "#", "*"].iter().any(|comment| line.starts_with(comment)) {
            continue;
        }
        let Some((before, after)) = line.split_once(prefix) else { continue };
        let Some(quote) = before.chars().last().filter(|ch| ['\'', '"', '`'].contains(ch)) else {
            continue;
        };
        if !after.split_once(quote).is_some_and(|(diagnostic, _)| !diagnostic.trim().is_empty()) {
            continue;
        }
        let same_line = before[..before.len() - quote.len_utf8()].trim_end();
        let call = if !same_line.is_empty() {
            same_line.to_owned()
        } else {
            let mut prefix_lines = Vec::new();
            let mut back = index;
            while back > 0 && prefix_lines.len() < 2 {
                back -= 1;
                let prev = lines[back].trim();
                if prev.is_empty()
                    || ["//", "/*", "#", "*"].iter().any(|comment| prev.starts_with(comment))
                {
                    continue;
                }
                prefix_lines.push(prev);
            }
            prefix_lines.reverse();
            prefix_lines.join("").replace(' ', "")
        };
        if [
            "console.log(",
            "console.info(",
            "console.error(",
            "println!(",
            "eprintln!(",
            "print(",
            "writeln!(stderr,",
            "writeln!(std::io::stderr(),",
        ]
        .iter()
        .any(|print| call.ends_with(print))
        {
            return true;
        }
    }
    false
}

fn under(path: &str, prefix: &str) -> bool {
    prefix == "."
        || path == prefix
        || path.strip_prefix(prefix).is_some_and(|rest| rest.starts_with('/'))
}

fn check_platforms<'a>(
    units: impl Iterator<Item = (String, &'a Unit)>,
    findings: &mut Vec<String>,
) {
    use exact_loop::units::Platform;
    // Recognize literal uname guards, including architecture suffixes and a shell OR fallback.
    let guard = Regex::new(r#"^(?:test\s+|\[\s+)\"?\$\(uname\s+-s[m]?(?:\s*\|[^)]*)?\)\"?\s*(==|=|!=)\s*['\"]?(Darwin|Linux)(?:\b|-)"#).unwrap();
    for (path, unit) in units {
        let platform = unit.platform.unwrap_or_default();
        let (host, name_in_table) = match platform {
            Platform::Macos => ("Darwin", "macos"),
            Platform::Linux => ("Linux", "linux"),
        };
        for requirement in &unit.requires {
            if requirement.split("||").all(|alternative| {
                alternative.split("&&").any(|part| {
                    let part = part.trim();
                    let apple_tool = ["xcrun", "xcodebuild", "simctl"].iter().any(|tool| {
                        let command = part.strip_prefix("command -v ").unwrap_or(part);
                        command.split_whitespace().next() == Some(*tool)
                    });
                    (platform == Platform::Linux && apple_tool)
                        || guard
                            .captures(part)
                            .is_some_and(|test| (&test[2] == host) == (&test[1] == "!="))
                })
            }) {
                findings.push(format!("{path}: platform {name_in_table} contradicts requires {requirement:?}; schedule it on the required host"));
            }
        }
    }
}

fn commands<'a>(units: impl Iterator<Item = &'a Unit>) -> impl Iterator<Item = &'a str> {
    units.flat_map(|unit| {
        [
            Some(unit.check.as_str()),
            unit.prepare.as_deref(),
            unit.build_prepare.as_deref(),
            unit.tool_build.as_deref(),
        ]
        .into_iter()
        .flatten()
    })
}

pub fn join(directory: &str, relative: &str) -> Option<String> {
    if relative.contains(['$', '*', '?', '[', ']', '~', '{', '}']) {
        return None;
    }
    let joined = Path::new(directory).join(relative);
    let mut parts = Vec::new();
    for part in joined.components() {
        match part {
            Component::Normal(value) => parts.push(value.to_str()?),
            Component::CurDir => (),
            Component::ParentDir => {
                parts.pop()?;
            }
            _ => return None,
        }
    }
    Some(parts.join("/"))
}

fn web_orphans<'a>(
    sources: &BTreeMap<&str, String>,
    commands: impl Iterator<Item = &'a str>,
    mut pending: Vec<String>,
) -> BTreeMap<String, &'static str> {
    let imports = Imports::new();
    'invocation: for (cwd, words) in commands
        .filter(|command| command.contains("bun") || command.contains("node"))
        .flat_map(invocations)
    {
        let runtime = words[0].as_str();
        let mut args = words[1..].iter().map(String::as_str).peekable();
        let test = match (runtime, args.peek()) {
            ("bun", Some(&"test")) | ("node", Some(&"--test")) => true,
            ("bun" | "node", _) => false,
            _ => continue,
        };
        if test {
            args.next();
        }
        let mut files = Vec::new();
        while let Some(arg) = args.next() {
            match (runtime, test, arg) {
                (
                    "bun",
                    true,
                    "-t" | "--timeout" | "--max-concurrency" | "--rerun-each" | "--reporter"
                    | "--reporter-outfile",
                )
                | (_, true, "--test-name-pattern")
                | ("bun", _, "--preload")
                | (_, _, "--require" | "-r") => {
                    if args.next().is_none() {
                        continue 'invocation;
                    }
                }
                (_, _, option) if option.starts_with('-') => continue 'invocation,
                (_, _, file) => {
                    if let Some(file) = join(&cwd, file) {
                        if file.ends_with(".mjs") {
                            files.push(file);
                        } else if test && !file.is_empty() {
                            files.extend(
                                sources
                                    .keys()
                                    .filter(|p| under(p, &file) && p.ends_with(".test.mjs"))
                                    .map(|&p| p.to_owned()),
                            );
                        }
                    }
                    if !test {
                        break;
                    }
                }
            }
        }
        pending.extend(files);
    }
    let mut reached = BTreeSet::new();
    while let Some(file) = pending.pop() {
        let Some(source) = sources.get(file.as_str()) else { continue };
        if reached.insert(file.clone()) {
            let directory = file.rsplit_once('/').map_or("", |(directory, _)| directory);
            pending
                .extend(imports.paths(source).into_iter().filter_map(|path| join(directory, path)));
        }
    }
    sources
        .keys()
        .filter(|file| is_web_test(file) && !reached.contains(**file))
        .map(|&file| {
            (file.to_string(), "web test has no invoking unit or test import; wire it to a unit")
        })
        .collect()
}

fn check_witnesses(table: &Table, text: Option<&str>, findings: &mut Vec<String>) {
    let mut records = BTreeMap::new();
    for (number, line) in text.unwrap_or_default().lines().enumerate() {
        match serde_json::from_str::<Record>(line) {
            Err(error) => findings.push(format!("{WITNESSES}:{}: {error}", number + 1)),
            Ok(record) => {
                if let Some(record) = records.insert(record.id.clone(), record) {
                    findings.push(format!("{WITNESSES}: {}: keep one record per row", record.id));
                }
            }
        }
    }
    let hex = |text: &str, length| {
        text.len() == length
            && text.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    };
    for row in table.defect.iter().filter(|row| row.active() && row.misshapen().is_none()) {
        let at = format!("{WITNESSES}: {}", row.id);
        let Some(record) = records.remove(&row.id) else {
            findings.push(format!("{at}: active row needs the qualified record `exact-loop defects --id {} --record <file>` writes on a clean tree", row.id));
            continue;
        };
        let diagnostic =
            record.witness.as_deref().and_then(|w| w.strip_prefix(&row.witness_prefix()));
        if (record.unit.as_str(), record.seed.as_str(), record.platform.as_str())
            != (row.unit.as_str(), row.seed.as_str(), row.platform.as_str())
            || record.status != QUALIFIED
            || record.exit != Some(0)
            || !diagnostic.is_some_and(|d| !d.trim().is_empty() && d.contains(&row.expect))
            || !hex(&record.revision, 40)
            || !hex(&record.tree, 40)
            || !record.output_sha256.as_deref().is_some_and(|digest| hex(digest, 64))
        {
            findings.push(format!(
                "{at}: record is not a qualified exit-zero run printing this row's seed and diagnostic"
            ));
        }
    }
    for id in records.keys() {
        findings.push(format!("{WITNESSES}: {id}: no active row has this id; remove the record"));
    }
}
