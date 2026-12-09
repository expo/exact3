//! A device archive links the origin engine, the partition's writer and the start that opens
//! them, so the normal dependency graph of each, on every target, reaches no compiler
//! package (`contract`, `contract-*`) and no development session (`exact-session`,
//! `exact-session-*`). An edge into the compiler that awaits its removal is listed under the
//! root whose graph holds it, with what removes it; a listed edge that no longer exists
//! fails until its entry is removed. No edge into a session is awaited.
//!
//! The unit that runs this check reads `Cargo.lock` through the origin engine's closure,
//! which holds both graphs, so an edge a graph package gains with a new dependency selects
//! it. A manifest edit that moves a dev- or build-only dependency into `[dependencies]`
//! leaves the lock as it was: the unit lists the manifest of each graph package with such a
//! dependency that reaches the compiler, and the check refuses one it does not list.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::OnceLock;

const ROOTS: [&str; 3] = [
    "exact-engine-origin",
    "exact-partition-writer",
    "exact-origin-start",
];

/// An edge into the compiler that awaits its removal, with what removes it.
type Awaited = (&'static str, &'static str, &'static str);

/// Per root, the edges into the compiler its graph holds that await their removal.
const AWAITED: [(&str, &[Awaited]); 3] = [
    ("exact-engine-origin", &[]),
    ("exact-partition-writer", &[]),
    ("exact-origin-start", &[]),
];

/// The unit that runs this check.
const UNIT: &str = "loop/tables/units/origin-device-graph.toml";

type Edge = (String, String);

fn compiler(name: &str) -> bool {
    name == "contract" || name.starts_with("contract-")
}

fn session(name: &str) -> bool {
    name == "exact-session" || name.starts_with("exact-session-")
}

/// The edges of the normal graph of `roots` in the workspace at `root`, for every target.
fn graph(root: &Path, roots: &[&str], locked: bool) -> Result<BTreeSet<Edge>, String> {
    let mut cargo = Command::new(env!("CARGO"));
    cargo.current_dir(root).args([
        "tree",
        "--offline",
        "--target",
        "all",
        "--edges",
        "normal",
        "--prefix",
        "depth",
        "--format",
        "{p}",
    ]);
    for name in roots {
        cargo.args(["-p", name]);
    }
    if locked {
        cargo.arg("--locked");
    }
    let output = cargo.output().map_err(|e| format!("cargo tree: {e}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned());
    }
    let mut edges = BTreeSet::new();
    let mut path: Vec<String> = Vec::new();
    let text = String::from_utf8_lossy(&output.stdout);
    for line in text.lines().filter(|line| !line.is_empty()) {
        let digits = line.bytes().take_while(u8::is_ascii_digit).count();
        let depth: usize = line[..digits]
            .parse()
            .map_err(|_| format!("no depth in {line:?}"))?;
        let name = line[digits..].split(' ').next().unwrap_or_default();
        if depth > path.len() || name.is_empty() {
            return Err(format!("unparsed line {line:?}"));
        }
        path.truncate(depth);
        if let Some(from) = path.last() {
            edges.insert((from.clone(), name.to_string()));
        }
        path.push(name.to_string());
    }
    Ok(edges)
}

/// The edges of `edges` that `root` reaches. One `cargo tree` prints a package's
/// dependencies once over all its roots, so a root's graph is walked, not read off its lines.
fn reached(edges: &BTreeSet<Edge>, root: &str) -> BTreeSet<Edge> {
    let mut seen = BTreeSet::from([root.to_string()]);
    let mut next = vec![root.to_string()];
    let mut held = BTreeSet::new();
    while let Some(from) = next.pop() {
        for edge in edges.iter().filter(|(source, _)| *source == from) {
            held.insert(edge.clone());
            if seen.insert(edge.1.clone()) {
                next.push(edge.1.clone());
            }
        }
    }
    held
}

/// Every refusal of `edges`, per root: an edge into the compiler its graph holds that its
/// own entries do not await, an awaited edge its graph no longer holds, and an edge into a
/// development session.
fn judged(edges: &BTreeSet<Edge>, awaited: &[(&str, &[Awaited])]) -> Vec<String> {
    let mut refusals = Vec::new();
    for (root, awaited) in awaited {
        let reached = reached(edges, root);
        refusals.extend(reached.iter().filter(|(from, to)| session(to) && !session(from)).map(|(from, to)| {
            format!("{root}: {from} -> {to}: a device archive cannot carry the development session")
        }));
        let into: BTreeSet<Edge> = (reached.into_iter())
            .filter(|(from, to)| compiler(to) && !compiler(from))
            .collect();
        let listed: BTreeSet<Edge> = (awaited.iter())
            .map(|(from, to, _)| (from.to_string(), to.to_string()))
            .collect();
        refusals.extend(into.difference(&listed).map(|(from, to)| {
            format!("{root}: {from} -> {to}: a device archive cannot carry the compiler; move what needs it to a development package")
        }));
        refusals.extend(listed.difference(&into).map(|(from, to)| {
            format!("{root}: {from} -> {to} is awaited and no longer exists: remove its entry from AWAITED")
        }));
    }
    refusals
}

/// The manifests, relative to the workspace at `root`, of the workspace packages in
/// `edges` outside the compiler with a dev- or build-only dependency whose normal graph
/// reaches the compiler.
fn unlocked(root: &Path, edges: &BTreeSet<Edge>) -> Result<BTreeSet<String>, String> {
    let mut cargo = Command::new(env!("CARGO"));
    cargo.current_dir(root);
    cargo.args(["metadata", "--offline", "--locked", "--format-version", "1"]);
    let output = cargo.output().map_err(|e| format!("cargo metadata: {e}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned());
    }
    let meta: serde_json::Value =
        serde_json::from_slice(&output.stdout).map_err(|e| e.to_string())?;
    let name = |id: &str| -> String {
        let packages = meta["packages"].as_array().into_iter().flatten();
        let package = packages.into_iter().find(|p| p["id"] == id);
        package.map_or_else(String::new, |p| {
            p["name"].as_str().unwrap_or_default().into()
        })
    };
    let (mut normal, mut other) = (BTreeMap::new(), BTreeMap::new());
    for node in meta["resolve"]["nodes"].as_array().into_iter().flatten() {
        let id = node["id"].as_str().unwrap_or_default();
        for dep in node["deps"].as_array().into_iter().flatten() {
            let kinds = dep["dep_kinds"].as_array().into_iter().flatten();
            let map = match kinds.into_iter().any(|kind| kind["kind"].is_null()) {
                true => &mut normal,
                false => &mut other,
            };
            let to = dep["pkg"].as_str().unwrap_or_default();
            map.entry(id).or_insert_with(Vec::new).push(to);
        }
    }
    let reaches = |from: &str| {
        let (mut seen, mut next) = (BTreeSet::from([from]), vec![from]);
        while let Some(id) = next.pop() {
            if compiler(&name(id)) {
                return true;
            }
            for to in normal.get(id).into_iter().flatten() {
                if seen.insert(*to) {
                    next.push(*to);
                }
            }
        }
        false
    };
    let held: BTreeSet<&str> = edges
        .iter()
        .flat_map(|(a, b)| [a.as_str(), b.as_str()])
        .collect();
    let workspace = meta["workspace_root"].as_str().unwrap_or_default();
    let mut manifests = BTreeSet::new();
    for package in meta["packages"].as_array().into_iter().flatten() {
        let id = package["id"].as_str().unwrap_or_default();
        let package_name = package["name"].as_str().unwrap_or_default();
        let member = meta["workspace_members"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|m| m == id);
        if !member || compiler(package_name) || !held.contains(package_name) {
            continue;
        }
        if other.get(id).into_iter().flatten().any(|to| reaches(to)) {
            let manifest = package["manifest_path"].as_str().unwrap_or_default();
            let relative = Path::new(manifest)
                .strip_prefix(workspace)
                .map_err(|e| e.to_string())?;
            manifests.insert(relative.to_string_lossy().into_owned());
        }
    }
    Ok(manifests)
}

/// A refusal for each of `unlocked` that `paths` does not list.
fn unlisted(unlocked: &BTreeSet<String>, paths: &[String]) -> Vec<String> {
    (unlocked.iter())
        .filter(|manifest| !paths.contains(manifest))
        .map(|manifest| format!("{manifest}: a dev- or build-only dependency reaches the compiler, so an edit here can add an edge without changing Cargo.lock; list it in {UNIT}'s paths"))
        .collect()
}

/// The paths the unit's table lists.
fn unit_paths(workspace: &Path) -> Vec<String> {
    let text = fs::read_to_string(workspace.join(UNIT)).unwrap();
    let table: toml::Value = toml::from_str(&text).unwrap();
    let paths = table["paths"].as_array().unwrap().iter();
    paths
        .map(|path| path.as_str().unwrap().to_string())
        .collect()
}

fn workspace() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
}

/// The workspace's graph and the manifests the lock cannot see, read once for the tests
/// that judge them.
fn read() -> &'static (BTreeSet<Edge>, BTreeSet<String>) {
    static READ: OnceLock<(BTreeSet<Edge>, BTreeSet<String>)> = OnceLock::new();
    READ.get_or_init(|| {
        let edges = graph(workspace(), &ROOTS, true).unwrap();
        let unlocked = unlocked(workspace(), &edges).unwrap();
        (edges, unlocked)
    })
}

#[test]
fn the_device_graphs_reach_no_compiler() {
    let (edges, unlocked) = read();
    // Each root's own edges were read, so an empty reading cannot pass.
    for root in ROOTS {
        assert!(edges.iter().any(|(from, _)| from == root), "{root}");
    }
    let mut refusals = judged(edges, &AWAITED);
    refusals.extend(unlisted(unlocked, &unit_paths(workspace())));
    assert!(refusals.is_empty(), "{refusals:#?}");
    println!(
        "{} edges; manifests listed for the lock: {unlocked:?}",
        edges.len()
    );
}

/// A workspace of empty packages, each depending on the packages named beside it.
fn seed_workspace(dir: &Path, packages: &[(&str, &[&str])]) {
    for (name, depends) in packages {
        let directory = dir.join(name);
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("lib.rs"), "").unwrap();
        let mut manifest = format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n[lib]\npath = \"lib.rs\"\n[dependencies]\n"
        );
        for depend in *depends {
            manifest.push_str(&format!("{depend} = {{ path = \"../{depend}\" }}\n"));
        }
        fs::write(directory.join("Cargo.toml"), manifest).unwrap();
    }
    let members: Vec<String> = packages
        .iter()
        .map(|(name, _)| format!("{name:?}"))
        .collect();
    let members = members.join(", ");
    fs::write(
        dir.join("Cargo.toml"),
        format!("[workspace]\nmembers = [{members}]\n"),
    )
    .unwrap();
}

/// The check's own seeds: an edge into the compiler that no entry awaits is refused by
/// name, and so is an awaited edge that no longer exists, and an edge awaited under one
/// root that the other root's graph gains; the graph they all leave is accepted.
#[test]
fn the_check_refuses_a_new_compiler_edge_and_an_awaited_edge_gone() {
    let awaited: [(&str, &[Awaited]); 2] = [
        (
            "exact-engine-origin",
            &[("exact-engine-interim", "contract", "seed")],
        ),
        ("exact-partition-writer", &[]),
    ];
    let roots = ["exact-engine-origin", "exact-partition-writer"];
    let read = |packages: &[(&str, &[&str])]| {
        let seed = tempfile::tempdir().unwrap();
        seed_workspace(seed.path(), packages);
        judged(&graph(seed.path(), &roots, false).unwrap(), &awaited)
    };
    let refused = read(&[
        ("exact-engine-origin", &["exact-engine-interim", "contract"]),
        ("exact-engine-interim", &[]),
        ("exact-partition-writer", &[]),
        ("contract", &[]),
    ]);
    assert_eq!(
        refused,
        [
            "exact-engine-origin: exact-engine-origin -> contract: a device archive cannot carry the compiler; move what needs it to a development package",
            "exact-engine-origin: exact-engine-interim -> contract is awaited and no longer exists: remove its entry from AWAITED",
        ],
    );
    let crossed = read(&[
        ("exact-engine-origin", &["exact-engine-interim"]),
        ("exact-engine-interim", &["contract"]),
        ("exact-partition-writer", &["exact-engine-interim"]),
        ("contract", &[]),
    ]);
    assert_eq!(
        crossed,
        ["exact-partition-writer: exact-engine-interim -> contract: a device archive cannot carry the compiler; move what needs it to a development package"],
    );
    let held = read(&[
        ("exact-engine-origin", &["exact-engine-interim"]),
        ("exact-engine-interim", &["contract"]),
        ("exact-partition-writer", &[]),
        ("contract", &[]),
    ]);
    assert_eq!(held, Vec::<String>::new());
    println!("seeds refused: {refused:#?} {crossed:#?}");
}

/// The listing's seed: the unit's paths without `engine/origin/Cargo.toml`, whose dev-only
/// dependencies reach the compiler, are refused naming it.
#[test]
fn a_manifest_the_lock_cannot_see_is_refused_unless_listed() {
    let (_, unlocked) = read();
    let mut paths = unit_paths(workspace());
    paths.retain(|path| path != "engine/origin/Cargo.toml");
    let refused = unlisted(unlocked, &paths);
    assert_eq!(refused.len(), 1, "{refused:#?}");
    assert!(
        refused[0].starts_with("engine/origin/Cargo.toml: "),
        "{refused:#?}"
    );
    println!("seed refused: {refused:#?}");
}

/// The start's seeds: under the third root, an edge into the compiler the origin engine's
/// root awaits is refused, since the start awaits none, and so is an edge into a session.
#[test]
fn the_check_refuses_a_start_that_reaches_the_compiler_or_a_session() {
    let seed = tempfile::tempdir().unwrap();
    seed_workspace(
        seed.path(),
        &[
            ("exact-engine-origin", &["exact-engine-interim"]),
            ("exact-engine-interim", &["contract"]),
            ("exact-partition-writer", &[]),
            (
                "exact-origin-start",
                &["exact-engine-origin", "exact-session"],
            ),
            ("exact-session", &[]),
            ("contract", &[]),
        ],
    );
    let awaited: [(&str, &[Awaited]); 3] = [
        (
            "exact-engine-origin",
            &[("exact-engine-interim", "contract", "seed")],
        ),
        ("exact-partition-writer", &[]),
        ("exact-origin-start", &[]),
    ];
    let refused = judged(&graph(seed.path(), &ROOTS, false).unwrap(), &awaited);
    assert_eq!(
        refused,
        [
            "exact-origin-start: exact-origin-start -> exact-session: a device archive cannot carry the development session",
            "exact-origin-start: exact-engine-interim -> contract: a device archive cannot carry the compiler; move what needs it to a development package",
        ],
    );
    println!("seeds refused: {refused:#?}");
}
