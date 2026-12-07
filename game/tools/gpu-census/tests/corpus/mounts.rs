//! A world's target has one format, the surface's, stated once at the mount, and its
//! pipelines are made once (LLP 1187.000 A13): a launch makes the pipelines of its
//! mount's format and no other's. A pipeline set is therefore recorded for one mount
//! format: what a module's launches made on mounts that state it.
use super::{Digest, short};
use exact_gpu_device::{Command, Format, Frame, PipelineDesc};
use std::collections::{BTreeMap, BTreeSet};

/// The formats a mount states.
pub const MOUNTS: [Format; 2] = [Format::Rgba8Unorm, Format::Bgra8Unorm];

/// A format as the ledgers name it.
pub fn name(format: &Format) -> String {
    format!("{format:?}")
}

/// The format a capture states its mount gave the frame's target.
pub fn stated(case: &str, text: &str) -> Result<Format, String> {
    let found = MOUNTS.into_iter().find(|m| name(m) == text.trim());
    found.ok_or_else(|| {
        format!(
            "{case}: its capture states the mount format {text:?}; fix: write the format the \
             mount gave the frame's target, {} or {}, as the case's `.mount`",
            name(&MOUNTS[0]),
            name(&MOUNTS[1])
        )
    })
}

/// The mount format a colour target belongs to, by name: its own where a mount states
/// it, and none for the linear format, which a launch on any mount makes.
fn of_target(format: &str) -> Result<Option<&str>, String> {
    if MOUNTS.iter().any(|m| name(m) == format) {
        Ok(Some(format))
    } else if name(&exact_game_render_core::LINEAR_FORMAT) == format {
        Ok(None)
    } else {
        Err(format!(
            "a pipeline draws to {format}, neither a mount's format nor the linear one; fix: \
             say in game/tools/gpu-census/tests/corpus/mounts.rs whether a mount states it"
        ))
    }
}

/// The one mount format a pipeline is made for, by name; none when it draws linear light
/// or depth alone, which every mount's launch makes.
fn of_targets<'a>(targets: impl Iterator<Item = &'a str>) -> Result<Option<&'a str>, String> {
    let mut found = None;
    for format in targets {
        match (of_target(format)?, found) {
            (Some(a), Some(b)) if a != b => {
                return Err(format!("a pipeline draws to both {b} and {a}"));
            }
            (Some(a), _) => found = Some(a),
            (None, _) => (),
        }
    }
    Ok(found)
}

/// A launch on a mount that states `mount` makes `desc`: a pipeline for another mount's
/// format is refused.
pub fn held(case: &str, mount: &Format, desc: &PipelineDesc) -> Result<(), String> {
    let names = desc.targets.iter().map(|t| name(&t.format));
    let names = names.collect::<Vec<_>>();
    let made_for = of_targets(names.iter().map(String::as_str));
    match made_for.map_err(|e| format!("{case}: {e}"))? {
        Some(other) if other != name(mount) => Err(format!(
            "{case}: a launch on a {} mount makes a pipeline for {other}; fix: a launch makes \
             the pipelines of the format its mount states and no other's",
            name(mount)
        )),
        _ => Ok(()),
    }
}

/// A launch of `game` on a mount that states `mount` makes exactly `expected`, the
/// descriptors its mount's sets hold for it: how many, or what it makes beyond them or
/// leaves unmade.
pub fn prepares(
    game: &str,
    mount: &Format,
    frame: &Frame,
    expected: &BTreeSet<Digest>,
) -> Result<usize, String> {
    let mut made = BTreeSet::new();
    for c in &frame.commands {
        if let Command::CreateRenderPipeline(_, p) = c {
            held(game, mount, p)?;
            made.insert(super::canonical(frame, p).0);
        }
    }
    let only = |a: &BTreeSet<Digest>, b| a.difference(b).map(|d| short(d)).collect::<Vec<_>>();
    if made != *expected {
        return Err(format!(
            "{game}: its launch on a {} mount makes {} pipelines where its mount's sets hold \
             {}: beyond them {:?}, unmade {:?}",
            name(mount),
            made.len(),
            expected.len(),
            only(&made, expected),
            only(expected, &made)
        ));
    }
    Ok(made.len())
}

/// What one mount format's sets hold, by descriptor reference.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Held {
    /// The descriptors that draw to the mount's format.
    pub encoded: BTreeSet<String>,
    /// The descriptors every mount's launch makes: linear targets and depth alone.
    pub common: BTreeSet<String>,
    /// Each set's descriptors by its reference.
    pub sets: BTreeMap<String, BTreeSet<String>>,
}

/// Reads the recorded sets against the recorded descriptors: each pipeline set names the
/// mount format it is recorded for and holds no descriptor that draws to another's, and
/// every descriptor is in some set. Gives each mount format's sets.
pub fn check(sets: &str, pipelines: &str) -> Result<BTreeMap<String, Held>, String> {
    let mut made_for = BTreeMap::new();
    for (n, row) in pipelines.lines().enumerate() {
        let at = format!("pipelines.tsv line {}", n + 1);
        let mut cells = row.split('\t');
        let id = cells.next().unwrap_or_default();
        let targets = cells
            .find_map(|c| c.strip_prefix("targets ["))
            .and_then(|c| c.strip_suffix(']'))
            .ok_or(format!("{at}: no targets"))?;
        let formats = targets
            .split("; ")
            .filter(|t| !t.is_empty())
            .map(|t| t.split(' ').next().unwrap_or_default());
        let mount = of_targets(formats).map_err(|e| format!("{at}: {e}"))?;
        made_for.insert(id, mount);
    }
    let mut held = BTreeMap::<String, Held>::new();
    let mut seen = BTreeSet::new();
    for (n, row) in sets.lines().enumerate() {
        let at = format!("sets.tsv line {}", n + 1);
        let cells = row.split('\t').collect::<Vec<_>>();
        if cells[0] != "pipelines" {
            continue;
        }
        let &[_, mount, id, members] = cells.as_slice() else {
            return Err(format!(
                "{at}: a pipeline set names no mount format; fix: record the ledgers by \
                 their recorder"
            ));
        };
        if !MOUNTS.iter().any(|m| name(m) == mount) {
            return Err(format!("{at}: no mount states {mount}"));
        }
        let of_mount = held.entry(mount.to_string()).or_default();
        let set = of_mount.sets.entry(id.to_string()).or_default();
        let descriptors = members
            .split(',')
            .flat_map(|by_layouts| by_layouts.split_once('=').map_or("", |(_, d)| d).split(' '));
        for d in descriptors {
            match made_for.get(d) {
                None => return Err(format!("{at}: {d} is no recorded descriptor")),
                Some(Some(other)) if *other != mount => {
                    return Err(format!(
                        "{at}: the {mount} set {id} holds {d}, which draws to {other}; fix: a \
                         launch makes the pipelines of the format its mount states and no other's"
                    ));
                }
                Some(Some(_)) => of_mount.encoded.insert(d.to_string()),
                Some(None) => of_mount.common.insert(d.to_string()),
            };
            set.insert(d.to_string());
            seen.insert(d);
        }
    }
    match made_for.keys().find(|d| !seen.contains(*d)) {
        Some(d) => Err(format!("pipelines.tsv: {d} is in no mount's set")),
        None => Ok(held),
    }
}

/// How many pipelines the modules' launches prepare on each mount format, from the
/// recorded module rows and `held`: a module's set on a mount is the one of its row's
/// references recorded for that mount. Beside them, under no name, every module's
/// recorded descriptors whatever the mount: what a preflight creates.
pub fn counted(
    shaders: &str,
    held: &BTreeMap<String, Held>,
) -> Result<BTreeMap<String, usize>, String> {
    let mut counts = BTreeMap::<String, usize>::new();
    for (n, row) in shaders.lines().enumerate() {
        let at = format!("shaders.tsv line {}", n + 1);
        let references = row
            .split('\t')
            .find_map(|c| c.strip_prefix("pipelines "))
            .ok_or(format!("{at}: no pipeline set"))?;
        let mut all = BTreeSet::new();
        for (mount, of_mount) in held {
            let sets = references.split('+').filter_map(|r| of_mount.sets.get(r));
            match sets.collect::<Vec<_>>().as_slice() {
                [] => (),
                [set] => {
                    *counts.entry(mount.clone()).or_default() += set.len();
                    all.extend(*set);
                }
                _ => return Err(format!("{at}: two of its sets are recorded for {mount}")),
            }
        }
        if all.is_empty() {
            return Err(format!("{at}: {references} is no recorded pipeline set"));
        }
        *counts.entry(String::new()).or_default() += all.len();
    }
    Ok(counts)
}
