//! Units and their selection by changed path (LLP 1172.025 B1).
//!
//! A unit is a shell command. It has its own file in
//! `loop/tables/units/`, or is a table with a `check` key in
//! `copied/*.toml`; a workspace package no unit names gets `cargo test -p`.
use crate::process::{capture, tail, Output};
use crate::work::count_selection;
use crate::{table_error, under, validate_path};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Instant;

mod budget;
#[cfg(test)]
#[path = "units/legacy_tests.rs"]
mod legacy;

pub(crate) const SETTINGS: &str = "loop/tables/units.toml";
pub(crate) const EXCEPTION: &str = "loop/tables/loop-exception.toml";

type Command<'a> = (Option<&'a str>, &'a str);
type CopySignature<'a> = [Option<&'a str>; 3];

pub(crate) fn copy_signature(row: &toml::Value) -> CopySignature<'_> {
    ["check", "package", "prepare"].map(|key| row.get(key).and_then(toml::Value::as_str))
}

/// The keys the gate reads; other keys of a copy table are measurements.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Unit {
    #[serde(skip)]
    pub id: String,
    #[serde(default)]
    pub(crate) whole_tables: bool,
    /// Read all repository manifests and locks, including full workspace controls.
    #[serde(default)]
    pub(crate) cargo_inputs: bool,
    pub check: String,
    #[serde(rename = "reason")]
    _reason: Option<serde::de::IgnoredAny>,
    pub prepare: Option<String>,
    /// Compilation completed before admission; never generates check inputs.
    pub build_prepare: Option<String>,
    pub tool_build: Option<String>,
    pub hourly_seconds: Option<f64>,
    pub budget_ms: Option<u64>,
    pub linux_budget_ms: Option<u64>,
    pub measured_ms: Option<u64>,
    readings_ms: Option<[u64; 5]>,
    pub max_format_files: Option<usize>,
    /// Hourly names held exclusively; `checkout` excludes every other command.
    #[serde(default)]
    pub exclusive: Vec<String>,
    pub platform: Option<Platform>,
    /// A successful check publishes this cache for dependent hourly rows.
    pub publishes: Option<String>,
    /// Published caches held for reading during the check.
    #[serde(default)]
    pub prebuilt: Vec<String>,
    /// The peak number of devices owned by a simulator check (one by default).
    pub simulator_slots: Option<usize>,
    /// Hourly admission with no other command running.
    #[serde(default)]
    pub quiet: bool,
    /// An hourly Cargo build completed in the shared compiler phase.
    #[serde(default)]
    pub warm: bool,
    /// Reason this row builds; its named resources govern overlap.
    pub builds: Option<String>,
    gate: Option<bool>,
    #[serde(default)]
    pub paths: Vec<String>,
    #[serde(default)]
    pub requires: Vec<String>,
    pub unavailable_exit: Option<i32>,
    pub awaited: Option<Awaited>,
    pub package: Option<String>,
    #[serde(default)]
    pub packages: Vec<String>,
    #[serde(default)]
    pub block_on_dependency_change: bool,
    /// The file that declares the unit, if any.
    #[serde(skip)]
    pub(crate) source: Option<String>,
    #[serde(skip)]
    pub(crate) workspaces: crate::hourly::artifacts::Workspaces,
}

/// An hourly row red for a recorded reason until a named event.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Awaited {
    pub reason: String,
    pub until: String,
    /// When present, only this complete output line from the check marks the row awaited.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diagnostic: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Linux,
    #[default]
    Macos,
}

impl Platform {
    pub(crate) fn host() -> Result<Self, String> {
        match std::env::consts::OS {
            "linux" => Ok(Self::Linux),
            "macos" => Ok(Self::Macos),
            os => {
                Err(format!("hourly is unassigned on {os}; run scripts/hourly on Linux or macOS"))
            }
        }
    }
}

impl Unit {
    pub(crate) fn package_names(&self) -> impl Iterator<Item = &str> {
        self.package.as_deref().into_iter().chain(self.packages.iter().map(String::as_str))
    }

    pub(crate) fn hourly_host(&self) -> Platform {
        self.platform.unwrap_or_default()
    }

    fn command(&self) -> Command<'_> {
        (self.prepare.as_deref(), &self.check)
    }

    pub(crate) fn measurement(&self) -> (Command<'_>, [Option<u64>; 2], Option<[u64; 5]>) {
        (self.command(), [self.measured_ms, self.budget_ms], self.readings_ms)
    }

    pub(crate) fn price(&self) -> u64 {
        self.measured_ms.or(self.budget_ms).unwrap()
    }

    pub(crate) fn copy_signature(&self) -> CopySignature<'_> {
        [Some(&self.check), self.package.as_deref(), self.prepare.as_deref()]
    }

    pub(crate) fn hard_over(&self, cpu: u64, wall: u64) -> bool {
        let bound = self.price().saturating_mul(10);
        wall > 120000 || cpu > 5000 && cpu > bound
    }

    pub(crate) fn reads_unit_file(&self, path: &str) -> bool {
        self.whole_tables
            || self.source.as_deref() == Some(path)
            || self.paths.iter().any(|p| p == "loop/tables/units" || p == path)
    }

    /// True blocks; false is hourly. Discovery refuses a unit without one.
    pub fn gate(&self) -> bool {
        self.gate == Some(true)
    }

    pub(crate) fn missing_requirements<E>(
        &self,
        mut run: impl FnMut(&str) -> Result<Output, E>,
    ) -> Result<Option<String>, E> {
        let mut missing = Vec::new();
        for command in &self.requires {
            let output = run(command)?;
            if !output.success {
                missing.push(format!("{command}: {}", tail(output.log.trim(), 2000)));
            }
        }
        Ok((!missing.is_empty()).then(|| format!("missing requirements: {}", missing.join(", "))))
    }
}

/// A local package: a workspace member, path dependency or patch.
#[cfg_attr(test, derive(Clone))]
pub(crate) struct Package {
    pub(crate) directory: String,
    pub(crate) member: bool,
    pub(crate) edition: String,
    pub(crate) targets: Vec<Target>,
    dependencies: BTreeSet<String>,
    closure: OnceLock<Vec<String>>,
    pub(crate) workspace_keys: BTreeSet<String>,
}

#[derive(Clone, Deserialize)]
pub(crate) struct Target {
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) name: String,
    pub(crate) kind: Vec<String>,
    pub(crate) src_path: String,
    /// Whether `cargo test` compiles a harness for it.
    #[cfg_attr(not(test), allow(dead_code))]
    #[serde(default)]
    pub(crate) test: bool,
}

pub(crate) struct Units {
    #[cfg(test)]
    pub(crate) work: crate::work::SelectionWork,
    pub(crate) units: Vec<Unit>,
    pub(crate) exception: Option<BudgetException>,
    pub(crate) selection_margin_ms: u64,
    pub(crate) simulator_limit: usize,
    pub(crate) packages: BTreeMap<String, Package>,
    owner_by_directory: HashMap<String, String>,
    pub(crate) metadata_seconds: f64,
    /// Cargo's build directory; every compiler a check starts lists its `<profile>/deps`.
    pub(crate) build: PathBuf,
    pub(crate) target: PathBuf,
    pub(crate) copy_rows: BTreeMap<String, Vec<(String, toml::Value)>>,
    /// All external inputs declared by each package, for declaration checks and hourly selection.
    pub(crate) inputs: BTreeMap<String, BTreeSet<String>>,
}

/// The `loop` path's rule: the blocking rows it selects that not every path selects (its own
/// correctness rows) sum to at most `measured_ms` plus `headroom_percent`; the rows every path
/// selects keep the ordinary bound.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BudgetException {
    pub(crate) name: String,
    /// The loop's own rows' sum when the bound was stated.
    pub(crate) measured_ms: u64,
    #[serde(default)]
    grow: Vec<(u64, String)>,
    pub(crate) headroom_percent: u64,
    pub(crate) reason: String,
}
impl BudgetException {
    fn effective_ms(&self) -> u64 {
        self.measured_ms + self.grow.iter().map(|entry| entry.0).sum::<u64>()
    }

    pub(crate) fn bound_ms(&self) -> u64 {
        self.effective_ms().saturating_mul(100 + self.headroom_percent).div_ceil(100)
    }

    fn exceeded(&self, path: &str, own: u64) -> String {
        format!("{path}: its own rows sum to {own} ms; bound {} ms ({} ms including growth + {}%); move a partition hourly, or append measured growth with a reason", self.bound_ms(), self.effective_ms(), self.headroom_percent)
    }
}
/// A row every path selects may measure a tenth of the per-path bound: every change pays it.
const EVERY_PATH_MS: u64 = 3000;
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Settings {
    selection_margin_ms: Option<u64>,
    hourly_builds: BTreeMap<String, String>,
    hourly_resources: BTreeMap<String, Vec<String>>,
    hourly_tools: BTreeMap<String, String>,
    simulator_limit: Option<usize>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Declarations {
    #[serde(default)]
    settings: Settings,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct BudgetDistribution {
    pub largest: Vec<(String, u64)>,
    pub median_ms: f64,
    pub count: usize,
    pub wide_ms: u64,
}

pub(crate) struct Selection {
    pub(crate) gate: Vec<usize>,
    pub(crate) hourly: Vec<(usize, String)>,
    /// Why every gate unit was selected, when the change is not attributable.
    pub(crate) widened: Option<String>,
}

#[derive(Deserialize)]
struct Metadata {
    target_directory: PathBuf,
    build_directory: Option<PathBuf>,
    packages: Vec<MetadataPackage>,
    workspace_members: Vec<String>,
    resolve: Resolve,
}
#[derive(Deserialize)]
struct MetadataPackage {
    id: String,
    name: String,
    source: Option<String>,
    manifest_path: String,
    edition: String,
    targets: Vec<Target>,
}
#[derive(Deserialize)]
struct Resolve {
    nodes: Vec<Node>,
}
#[derive(Deserialize)]
struct Node {
    id: String,
    dependencies: Vec<String>,
}

impl Units {
    pub(crate) fn load(root: &Path, deadline: Option<Instant>) -> Result<Self, String> {
        Self::load_for(root, deadline, false)
    }

    pub(crate) fn load_for(
        root: &Path,
        deadline: Option<Instant>,
        measuring: bool,
    ) -> Result<Self, String> {
        let root = &root.canonicalize().map_err(|e| format!("{}: {e}", root.display()))?;
        let start = Instant::now();
        let (packages, target, build) = packages(root, deadline)?;
        let metadata_seconds = start.elapsed().as_secs_f64();
        let (visible, in_git) = declaration_paths(root, deadline)?;
        let declaration = |file| if visible.contains(file) { read(root, file) } else { Ok(None) };
        let mut units = Vec::new();
        let rows = declaration(SETTINGS)?.unwrap_or_default();
        let rows: Declarations = toml::from_str(&rows).map_err(|e| table_error(SETTINGS, e))?;
        let settings = rows.settings;
        let selection_margin_ms = settings.selection_margin_ms.unwrap_or(30000);
        let simulator_limit =
            settings.simulator_limit.unwrap_or_else(crate::hourly::schedule::default_simulators);
        if simulator_limit == 0 {
            return Err("settings.simulator_limit must be positive".into());
        }
        if !(1..=30000).contains(&selection_margin_ms) {
            return Err("selection_margin_ms must be within 1..30000".into());
        }
        let exception: Option<BudgetException> = declaration(EXCEPTION)?
            .map(|text| toml::from_str(&text).map_err(|e| table_error(EXCEPTION, e)))
            .transpose()?;
        if exception.as_ref().is_some_and(|e| {
            e.name.trim().is_empty()
                || e.reason.trim().is_empty()
                || e.measured_ms <= 30000
                || e.grow.iter().collect::<BTreeSet<_>>().len() != e.grow.len()
                || e.grow.iter().any(|(ms, reason)| *ms == 0 || reason.trim().is_empty())
                || e.grow
                    .iter()
                    .try_fold(e.measured_ms, |sum, (ms, _)| sum.checked_add(*ms))
                    .is_none()
                || !(1..=25).contains(&e.headroom_percent)
        }) {
            return Err(format!("{EXCEPTION}: state a named loop exception with reason, measured_ms over 30000, positive grow entries with reasons, and headroom_percent within 1..=25"));
        }
        for file in toml_files(root, "loop/tables/units", &visible)? {
            let id = file_unit(&file)
                .filter(|n| *n != "all" && n.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
                    && n.split('-').all(|part| !part.is_empty()
                        && part.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())))
                .ok_or_else(|| format!("{file}: choose a unit name matching [a-z][a-z0-9]*(-[a-z0-9]+)* other than all"))?;
            let text = read(root, &file)?.ok_or_else(|| format!("{file}: disappeared"))?;
            let (row, has_requires) = parse_unit(&file, &text)?;
            units.push(unit(&file, id.into(), row, has_requires, measuring, &settings)?);
        }
        let mut identities = HashMap::new();
        for unit in &units {
            let file = unit.source.as_deref().unwrap();
            if let Some(first) = identities.insert(unit.copy_signature(), file) {
                return Err(format!("{first} and {file}: duplicate unit package, prepare and check; keep one declaration"));
            }
        }
        let mut copy_rows = BTreeMap::new();
        for file in toml_files(root, "copied", &visible)? {
            let text = read(root, &file)?.unwrap_or_default();
            let table: toml::Value = toml::from_str(&text).map_err(|e| format!("{file}: {e}"))?;
            let mut rows = Vec::new();
            visit("", &table, &mut rows);
            for (at, row) in &rows {
                let id = format!("{file}#{at}");
                units.push(unit(
                    &file,
                    id.clone(),
                    decode_copy_unit(&id, row)?,
                    row.get("requires").is_some(),
                    measuring,
                    &settings,
                )?);
            }
            copy_rows.insert(file, rows);
        }
        let commands: BTreeSet<_> = units.iter().map(|u| &u.check).collect();
        if !settings.hourly_tools.keys().all(|c| commands.contains(c)) {
            return Err("settings.hourly_tools: name an existing command".into());
        }
        if !settings.hourly_builds.iter().all(|(c, r)| commands.contains(c) && !r.trim().is_empty())
        {
            return Err("settings.hourly_builds: name existing commands and state reasons".into());
        }
        if !settings
            .hourly_resources
            .iter()
            .all(|(c, rs)| commands.contains(c) && rs.iter().all(|r| !r.trim().is_empty()))
        {
            return Err(
                "settings.hourly_resources: name existing commands and list nonempty resources"
                    .into(),
            );
        }
        for u in &mut units {
            if let Some(reason) = settings.hourly_builds.get(&u.check) {
                u.builds = Some(reason.clone());
                u.quiet |= u.gate();
                u.exclusive.push("build-directory".into());
            }
            if let Some(resources) = settings.hourly_resources.get(&u.check) {
                u.exclusive.clone_from(resources);
                u.quiet |= u.gate() && u.builds.is_some();
            }
            if u.linux_budget_ms == Some(0)
                || u.platform == Some(Platform::Linux)
                    && u.linux_budget_ms.is_none()
                    && (u.quiet || u.budget_ms.is_some() || u.measured_ms.is_some())
            {
                return Err(format!("{}: set a positive linux_budget_ms before assigning a timed or quiet row to Linux", u.id));
            }
        }
        if in_git {
            crate::hourly::artifacts::identify(root, &mut units, deadline)?;
        }
        for u in &mut units {
            if crate::hourly::artifacts::shared_writer(u)
                && !u.exclusive.iter().any(|r| r == "build-directory")
            {
                u.exclusive.push("build-directory".into());
            }
        }
        validate_product_resources(&units, simulator_limit)?;
        let named: BTreeSet<_> =
            units.iter().flat_map(|u| u.package_names().map(str::to_owned)).collect();
        for (name, _) in packages.iter().filter(|(n, p)| p.member && !named.contains(*n)) {
            units.push(Unit {
                id: format!("default:{name}"),
                check: format!("cargo test -p {name}"),
                budget_ms: Some(1000),
                gate: Some(true),
                package: Some(name.clone()),
                ..Unit::default()
            });
        }
        let mut ids = BTreeSet::new();
        let duplicates: BTreeSet<_> =
            units.iter().map(|u| u.id.as_str()).filter(|id| !ids.insert(*id)).collect();
        if !duplicates.is_empty() {
            return Err(format!("duplicate unit ids {duplicates:?}; give each row a unique name"));
        }
        #[cfg(test)]
        let work = crate::work::SelectionWork::default();
        if units.iter().any(|u| u.cargo_inputs) {
            let listing = capture(
                root,
                &[
                    "git",
                    "ls-files",
                    "--cached",
                    "--others",
                    "--exclude-standard",
                    "-z",
                    "--",
                    ":(glob)**/Cargo.toml",
                    ":(glob)**/Cargo.lock",
                ],
                &[],
                deadline,
            )?;
            let paths: BTreeSet<_> = listing
                .split('\0')
                .filter(|p| crate::lockfiles::input(p) && root.join(p).is_file())
                .collect();
            for unit in units.iter_mut().filter(|u| u.cargo_inputs) {
                let extra: Vec<_> = paths
                    .iter()
                    .filter(|p| {
                        !unit.paths.iter().any(|prefix| {
                            count_selection!(work.cargo_input_probes(1));
                            under(p, prefix)
                        })
                    })
                    .map(|p| p.to_string())
                    .collect();
                unit.paths.extend(extra);
            }
        }
        let mut inputs: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for unit in &units {
            if let Some(path) = unit.paths.iter().find(|p| *p != "." && !root.join(p).exists()) {
                return Err(format!(
                    "{}: path {path:?} does not exist; correct or remove it",
                    unit.id
                ));
            }
            for package in unit.package_names() {
                if !packages.contains_key(package) {
                    return Err(format!("{}: {package:?} is not a local Cargo package", unit.id));
                }
                inputs.entry(package.to_string()).or_default().extend(unit.paths.iter().cloned());
            }
        }
        let owner_by_directory =
            packages.iter().map(|(name, p)| (p.directory.clone(), name.clone())).collect();
        Ok(Self {
            #[cfg(test)]
            work,
            units,
            packages,
            owner_by_directory,
            inputs,
            metadata_seconds,
            build,
            target,
            copy_rows,
            exception,
            selection_margin_ms,
            simulator_limit,
        })
    }

    pub(crate) fn budget_sum(&self, selected: &[usize]) -> u64 {
        selected
            .iter()
            .map(|&i| &self.units[i])
            .map(|u| (u.command(), u.price()))
            .collect::<HashMap<_, _>>()
            .values()
            .sum()
    }

    /// The local package whose directory most closely contains `path`.
    pub(crate) fn owner(&self, path: &str) -> Option<&str> {
        std::iter::once(path)
            .chain(path.rmatch_indices('/').map(|(end, _)| &path[..end]))
            .chain(std::iter::once(""))
            .find_map(|directory| {
                count_selection!(self.work.path_checks(1));
                self.owner_by_directory.get(directory).map(String::as_str)
            })
    }

    pub(crate) fn closure(&self, name: &str) -> &[String] {
        self.packages.get(name).map_or(&[], |package| {
            package.closure.get_or_init(|| {
                count_selection!(self.work.closures(1));
                let mut seen = BTreeSet::new();
                let mut stack = vec![name];
                while let Some(next) = stack.pop() {
                    for dependency in
                        self.packages.get(next).into_iter().flat_map(|p| &p.dependencies)
                    {
                        count_selection!(self.work.dependency_edges(1));
                        if seen.insert(dependency.as_str()) {
                            stack.push(dependency);
                        }
                    }
                }
                seen.into_iter().map(str::to_string).collect()
            })
        })
    }

    pub(crate) fn selection_packages<'a>(
        &'a self,
        unit: &'a Unit,
    ) -> impl Iterator<Item = &'a str> {
        unit.package_names().flat_map(|package| {
            std::iter::once(package).chain(
                unit.block_on_dependency_change
                    .then(|| self.closure(package))
                    .into_iter()
                    .flatten()
                    .map(String::as_str),
            )
        })
    }

    pub(crate) fn undeclared(&self, path: &str, prose: &impl Fn(&str) -> bool) -> bool {
        !crate::hourly::timings::is_data(path)
            && !crate::receipt::partial(path)
            && file_unit(path).is_none()
            && !["pieces.toml", "owners.toml"].contains(&path)
            && !self
                .owner(path)
                .is_some_and(|p| self.units.iter().any(|u| u.package_names().any(|n| n == p)))
            && !self.units.iter().any(|u| {
                u.source.as_deref() == Some(path)
                    || u.paths.iter().any(|p| p != "." && under(path, p))
            })
            && !prose(path)
    }

    pub(crate) fn select(
        &self,
        changed: &BTreeSet<String>,
        prose: impl Fn(&str) -> bool,
        all: bool,
        controls: Option<&BTreeMap<String, Vec<bool>>>,
    ) -> Selection {
        let owners: BTreeMap<&str, Option<&str>> = changed
            .iter()
            .filter(|path| !crate::hourly::timings::is_data(path))
            .map(|path| (path.as_str(), self.owner(path)))
            .collect();
        let widened = if all {
            Some("--all selects every gate unit".to_string())
        } else if let Some(path) = changed.iter().find(|p| {
            control(p)
                && controls
                    .and_then(|m| m.get(*p))
                    .is_none_or(|hit| p.as_str() == "Cargo.lock" && hit.iter().all(|r| *r))
        }) {
            Some(format!("{path} is a workspace control file"))
        } else {
            let unknown = changed.iter().find(|p| self.undeclared(p, &prose));
            unknown.map(|path| {
                format!("{path} is in no unit's paths and is not prose; declare its reader")
            })
        };
        let mut selection = Selection { gate: Vec::new(), hourly: Vec::new(), widened };
        for (index, unit) in self.units.iter().enumerate() {
            let hit = changed.iter().any(|c| {
                controls
                    .and_then(|m| m.get(c))
                    .map_or_else(|| self.reads(unit, c, None).is_some(), |hit| hit[index])
            });
            if unit.gate() && (hit || selection.widened.is_some()) {
                selection.gate.push(index);
            } else if hit || all {
                selection.hourly.push((index, "declared gate = false".into()));
            } else if let Some(changed) = unit.package_names().find_map(|package| {
                let closure = self.closure(package);
                owners
                    .values()
                    .flatten()
                    .find(|o| closure.binary_search_by(|name| name.as_str().cmp(o)).is_ok())
            }) {
                let reason =
                    format!("depends on changed package {changed}; it does not block on that");
                selection.hourly.push((index, reason));
            }
        }
        selection
    }
}

fn validate_product_resources(units: &[Unit], simulator_limit: usize) -> Result<(), String> {
    let mut publishers = BTreeMap::new();
    for unit in units {
        if let Some(slots) = unit.simulator_slots {
            if !(1..=simulator_limit).contains(&slots)
                || !unit.exclusive.iter().any(|r| r == "simulator")
            {
                return Err(format!(
                    "{}: simulator_slots requires simulator ownership within the configured limit",
                    unit.id
                ));
            }
        }
        if unit.publishes.is_none() && unit.prebuilt.is_empty() {
            continue;
        }
        if unit.gate() {
            return Err(format!("{}: prebuilt caches require an hourly row", unit.id));
        }
        if let Some(name) = &unit.publishes {
            if unit.prepare.is_some()
                || unit.build_prepare.is_some()
                || unit.tool_build.is_some()
                || crate::hourly::artifacts::check_key(unit).is_none()
                || !name.starts_with("cache:")
                || !unit.exclusive.contains(name)
                || !unit.prebuilt.is_empty()
                || publishers.insert(name, unit.hourly_host()).is_some()
            {
                return Err(format!(
                    "{}: publish {name} with one exclusive builder and no prebuilt inputs",
                    unit.id
                ));
            }
        }
    }
    for unit in units {
        for name in &unit.prebuilt {
            if publishers.get(name) != Some(&unit.hourly_host()) || unit.exclusive.contains(name) {
                return Err(format!(
                    "{}: prebuilt cache {name} needs one publisher on the same platform and shared ownership",
                    unit.id
                ));
            }
        }
    }
    Ok(())
}

pub(crate) fn read(root: &Path, file: &str) -> Result<Option<String>, String> {
    match std::fs::read_to_string(root.join(file)) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{file}: {e}")),
    }
}

pub(crate) fn visit(at: &str, value: &toml::Value, rows: &mut Vec<(String, toml::Value)>) {
    let separator = if at.is_empty() { "" } else { "." };
    match value {
        toml::Value::Table(table) => {
            if table.get("check").is_some_and(|c| !c.is_array() && !c.is_table()) {
                rows.push((at.into(), value.clone()));
            }
            for (key, value) in table {
                visit(&format!("{at}{separator}{key}"), value, rows);
            }
        }
        toml::Value::Array(array) => {
            for (index, value) in array.iter().enumerate() {
                visit(&format!("{at}[{index}]"), value, rows);
            }
        }
        _ => {}
    }
}

fn parse_unit(file: &str, text: &str) -> Result<(Unit, bool), String> {
    let unit = toml::from_str(text).map_err(|e| table_error(file, e))?;
    let table: toml::Table = toml::from_str(text).map_err(|e| table_error(file, e))?;
    Ok((unit, table.contains_key("requires")))
}

fn decode_copy_unit(id: &str, row: &toml::Value) -> Result<Unit, String> {
    #[derive(Deserialize)]
    struct CopyVerification {
        #[serde(flatten)]
        unit: Unit,
    }
    row.clone().try_into::<CopyVerification>().map(|row| row.unit).map_err(|e| table_error(id, e))
}

pub(crate) fn check_schema(file: &str, text: &str) -> Result<(), String> {
    match file {
        SETTINGS => {
            toml::from_str::<Declarations>(text).map(|_| ()).map_err(|e| table_error(file, e))
        }
        EXCEPTION => {
            toml::from_str::<BudgetException>(text).map(|_| ()).map_err(|e| table_error(file, e))
        }
        _ if file_unit(file).is_some() => parse_unit(file, text).map(|_| ()),
        _ => {
            let table: toml::Value = toml::from_str(text).map_err(|e| table_error(file, e))?;
            let mut rows = Vec::new();
            visit("", &table, &mut rows);
            rows.iter().try_for_each(|(at, row)| {
                decode_copy_unit(&format!("{file}#{at}"), row).map(|_| ())
            })
        }
    }
}

fn check_timing_inputs(unit: &Unit) -> Result<(), String> {
    use crate::hourly::timings::DATA;

    let commands = std::iter::once(unit.check.as_str())
        .chain(unit.prepare.as_deref())
        .chain(unit.build_prepare.as_deref())
        .chain(unit.tool_build.as_deref())
        .chain(unit.requires.iter().map(String::as_str));
    let references_file =
        |command: &&str| DATA.iter().any(|path| command.contains(path.rsplit('/').next().unwrap()));
    let mut referenced = BTreeSet::new();
    let mut add = |reference: &str| {
        let path = Path::new(reference.trim_start_matches("./"));
        referenced.extend(DATA.into_iter().filter(|file| path == Path::new(file)));
    };
    for path in &unit.paths {
        add(path);
    }
    for command in commands.filter(references_file) {
        for word in shlex::Shlex::new(command) {
            for reference in word.split(|ch: char| {
                !(ch.is_ascii_alphanumeric() || matches!(ch, '/' | '.' | '_' | '-'))
            }) {
                add(reference);
            }
        }
    }
    let missing: Vec<_> = referenced
        .into_iter()
        .filter(|path| !crate::receipt::declares_timing_input(unit, path))
        .collect();
    if missing.is_empty() {
        Ok(())
    } else {
        Err(format!("{}: name {} exactly in paths", unit.id, missing.join(", ")))
    }
}

fn unit(
    file: &str,
    id: String,
    mut unit: Unit,
    has_requires: bool,
    measuring: bool,
    settings: &Settings,
) -> Result<Unit, String> {
    unit.tool_build = unit.tool_build.or_else(|| settings.hourly_tools.get(&unit.check).cloned());
    unit.id = id.clone();
    unit.source = Some(file.to_string());
    check_timing_inputs(&unit)?;
    if !measuring && unit.readings_ms.is_some_and(|ms| ms.into_iter().max() != unit.measured_ms) {
        return Err(format!(
            "{id}: readings_ms maximum must equal measured_ms; remeasure the unit"
        ));
    }
    for path in unit.paths.iter_mut().filter(|p| *p != ".") {
        validate_path(path).map_err(|e| format!("{id}: {e}"))?;
        *path = path.trim_end_matches('/').to_string();
    }
    let refusal = match (unit.gate, &unit.package) {
        _ if unit.tool_build.as_ref().is_some_and(|t| !t.starts_with("cargo build ") || crate::hourly::artifacts::Plan::key(t, None).is_none() || unit.build_prepare.is_some() || unit.gate() || unit.builds.is_none() && !settings.hourly_builds.contains_key(&unit.check)) => Some("tool_build requires a parsed hourly cargo build, a builds reason and no build_prepare"),
        _ if unit.prepare.is_some() && unit.build_prepare.is_some() => Some("prepare and build_prepare cannot be combined; move the ordered preparation into one command"),
        _ if unit.hourly_seconds.is_some_and(|s| !s.is_finite() || s <= 0.0) => Some("hourly_seconds needs a positive finite scheduling estimate"),
        _ if unit.build_prepare.as_ref().is_some_and(|p| p.trim().is_empty() || unit.builds.is_none() || unit.gate()) => Some("hourly build_prepare needs a command and a builds reason"),
        _ if unit.warm && (unit.gate() || unit.prepare.is_some() || crate::gate::build_command(&unit.check).as_deref() != Some(unit.check.as_str())) => Some("warm requires a nonblocking Cargo build without prepare; declare its build command"),
        _ if unit.max_format_files.is_some() && (unit.gate() || unit.check != "cargo fmt --all -- --check") => Some("max_format_files requires the hourly cargo fmt --all -- --check row"),
        _ if unit.exclusive.iter().any(|r| r.trim().is_empty()) => Some("exclusive resources need nonempty names"),
        _ if unit.check.trim().is_empty() => Some("check is empty"),
        (Some(true), _) if !measuring && unit.budget_ms.is_none_or(|b| b == 0 || b > 60000 && unit.package.as_deref() != Some("exact-loop")) => Some("a blocking row needs budget_ms within 1..60000, or exact-loop under its named exception"),
        (Some(true), _) if !measuring && unit.measured_ms.is_none() => Some("a blocking row needs measured_ms; run scripts/gate measure <row id>"),
        (Some(true), _) if has_requires || unit.unavailable_exit.is_some() => {
            Some("a blocking unit may not declare requires or unavailable_exit; install its tools everywhere or declare it hourly")
        }
        (Some(true), _) if unit.awaited.is_some() => {
            Some("a blocking unit may not be awaited; fix it or declare it hourly")
        }
        _ if unit.awaited.as_ref().is_some_and(|a| a.reason.trim().is_empty() || a.until.trim().is_empty()) => {
            Some("awaited needs a nonempty reason and until: the recorded cause and the event that ends it")
        }
        _ if unit.awaited.as_ref().and_then(|a| a.diagnostic.as_ref()).is_some_and(|d| d.trim().is_empty() || d.contains(['\n', '\r'])) => {
            Some("awaited diagnostic must be one nonempty output line")
        }
        _ if unit.requires.iter().any(|r| r.trim().is_empty()) => Some("requires must contain nonempty commands"),
        _ if unit.unavailable_exit.is_some_and(|c| !(1..=255).contains(&c)) => Some("unavailable_exit must be a nonzero shell exit code (1..255)"),
        (None, _) => {
            Some("has check and no gate; add gate = true (blocks) or gate = false (hourly)")
        }
        (_, None) if unit.packages.is_empty() && unit.paths.is_empty() => {
            Some("a unit needs paths or package")
        }
        (_, None) if unit.packages.is_empty() && unit.block_on_dependency_change => {
            Some("block_on_dependency_change needs package")
        }
        _ => None,
    };
    match refusal {
        Some(refusal) => Err(format!("{id}: {refusal}")),
        None => Ok(unit),
    }
}

type Packages = (BTreeMap<String, Package>, PathBuf, PathBuf);
fn packages(root: &Path, deadline: Option<Instant>) -> Result<Packages, String> {
    if !root.join("Cargo.toml").exists() {
        let target = std::env::var_os("CARGO_TARGET_DIR").map(|path| root.join(path));
        return Ok((BTreeMap::new(), target.unwrap_or_default(), PathBuf::new()));
    }
    #[cfg(test)]
    let (workspace, fixture) = (root, crate::tests::metadata_fixture(root, deadline)?);
    #[cfg(test)]
    let root = fixture.as_ref().map_or(root, |(_, path)| path.as_path());
    let text =
        capture(root, &["cargo", "metadata", "--format-version", "1", "--offline"], &[], deadline)?;
    let metadata: Metadata =
        serde_json::from_str(&text).map_err(|e| format!("cargo metadata: {e}"))?;
    let edges: BTreeMap<_, _> =
        metadata.resolve.nodes.into_iter().map(|n| (n.id, n.dependencies)).collect();
    let local = metadata.packages.into_iter().filter(|p| p.source.is_none());
    let local: BTreeMap<_, _> = local.map(|p| (p.id.clone(), p)).collect();
    let relative = |path: &Path| path.strip_prefix(root).map(|p| p.to_string_lossy().into_owned());
    let mut packages = BTreeMap::new();
    for (id, package) in &local {
        let directory = relative(Path::new(&package.manifest_path).parent().unwrap())
            .map_err(|_| format!("{}: a local package outside the repository", package.name))?;
        let mut targets = package.targets.clone();
        for target in &mut targets {
            target.src_path =
                relative(Path::new(&target.src_path)).unwrap_or(target.src_path.clone());
        }
        let dependencies = edges.get(id).into_iter().flatten();
        let dependencies =
            dependencies.filter_map(|d| local.get(d).map(|p| p.name.clone())).collect();
        let manifest: toml::Value = toml::from_str(
            &std::fs::read_to_string(&package.manifest_path).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        let mut workspace_keys = BTreeSet::new();
        inherited(&manifest, &mut workspace_keys);
        packages.insert(
            package.name.clone(),
            Package {
                directory,
                member: metadata.workspace_members.contains(id),
                edition: package.edition.clone(),
                targets,
                dependencies,
                closure: OnceLock::new(),
                workspace_keys,
            },
        );
    }
    let target = metadata.target_directory;
    let build = metadata.build_directory.unwrap_or_else(|| target.clone());
    #[cfg(test)]
    let [target, build] =
        [target, build].map(|path| workspace.join(path.strip_prefix(root).unwrap_or(&path)));
    Ok((packages, target, build))
}

fn declaration_paths(
    root: &Path,
    deadline: Option<Instant>,
) -> Result<(BTreeSet<String>, bool), String> {
    let listing = capture(
        root,
        &[
            "git",
            "ls-files",
            "--cached",
            "--others",
            "--exclude-standard",
            "--deduplicate",
            "-z",
            "--",
            "loop/tables/units",
            "copied",
            SETTINGS,
            EXCEPTION,
        ],
        &[],
        deadline,
    );
    match listing {
        Ok(listing) => Ok((listing.split_terminator('\0').map(str::to_string).collect(), true)),
        Err(error)
            if !crate::process::stopped(&error)
                && std::env::var_os("GIT_DIR").is_none()
                && root.ancestors().all(|p| {
                    p.join(".git")
                        .symlink_metadata()
                        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
                }) =>
        {
            standalone_declaration_paths(root).map(|paths| (paths, false))
        }
        Err(error) => Err(error),
    }
}

// Measurement and selection also accept standalone declarations, which have no Git ignore rules.
fn standalone_declaration_paths(root: &Path) -> Result<BTreeSet<String>, String> {
    let mut paths = BTreeSet::from([SETTINGS.to_string(), EXCEPTION.to_string()]);
    for directory in ["loop/tables/units", "copied"] {
        let entries = match std::fs::read_dir(root.join(directory)) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(format!("{directory}: {e}")),
        };
        for entry in entries {
            let entry = entry.map_err(|e| format!("{directory}: {e}"))?;
            paths.insert(format!("{directory}/{}", entry.file_name().to_string_lossy()));
        }
    }
    Ok(paths)
}

fn toml_files(
    root: &Path,
    directory: &str,
    visible: &BTreeSet<String>,
) -> Result<Vec<String>, String> {
    let prefix = format!("{directory}/");
    let mut entries: BTreeSet<_> = visible
        .range(prefix.clone()..)
        .map_while(|path| path.strip_prefix(&prefix))
        .map(|path| path.split('/').next().unwrap())
        .map(|name| format!("{prefix}{name}"))
        .collect();
    entries.extend(visible.get(directory).cloned());
    let mut files = Vec::new();
    for file in entries {
        let kind = match std::fs::symlink_metadata(root.join(&file)) {
            Ok(metadata) => metadata.file_type(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(format!("{file}: {e}")),
        };
        if file == directory && !kind.is_dir() {
            return Err(format!("{file}: replace it with a declaration directory"));
        }
        let toml = file.ends_with(".toml");
        if file != directory
            && !kind.is_file()
            && (toml || directory == "loop/tables/units" && kind.is_dir())
        {
            return Err(format!("{file}: replace the directory or link with a regular unit file"));
        }
        files.extend(toml.then_some(file));
    }
    Ok(files)
}

pub(crate) fn file_unit(path: &str) -> Option<&str> {
    let name = path.strip_prefix("loop/tables/units/")?.strip_suffix(".toml")?;
    (!name.contains('/')).then_some(name)
}

/// A change to one of these can affect any unit.
pub(crate) fn control(path: &str) -> bool {
    let files = ["Cargo.lock", "rust-toolchain", "rust-toolchain.toml", "package.json", "bun.lock"];
    files.contains(&path)
        || path.starts_with(".cargo/")
        || ["scripts/gate", "scripts/hourly", "scripts/queue"].contains(&path)
        || (path.starts_with("loop/tables/")
            && path != SETTINGS
            && file_unit(path).is_none()
            && !crate::hourly::timings::is_data(path))
}

fn inherited(value: &toml::Value, keys: &mut BTreeSet<String>) {
    if let Some(table) = value.as_table() {
        for (key, value) in table {
            if key.ends_with("dependencies") {
                keys.extend(
                    value
                        .as_table()
                        .into_iter()
                        .flat_map(|t| t.iter())
                        .filter(|(_, v)| v.get("workspace").and_then(|v| v.as_bool()) == Some(true))
                        .map(|(k, _)| k.clone()),
                );
            } else {
                inherited(value, keys);
            }
        }
    }
}

#[cfg(test)]
#[path = "table_tests.rs"]
pub(crate) mod table_checks;
