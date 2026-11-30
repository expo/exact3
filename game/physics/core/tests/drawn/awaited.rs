//! The failures the drawn generator awaits, by cause (LLP 1188 D4).
//!
//! `game/physics/awaited.toml` records, under `[drawn]`, how many scenes of
//! the hourly range and of the blocking sample break a law for each cause,
//! and under `[drawn_seeds]` which. A run of exactly that range passes when
//! each cause's failing seeds are those recorded: a new failure fails it,
//! even where a repaired scene of the same cause leaves its count, and so
//! does a cause that shrinks until its record is lowered. So does a scene
//! stopped for time, and a range not finished. `Slow` of a scene that
//! finishes reads time, not the scene, and is not counted.
use super::laws::{Finding, Law};
use super::scene::{Class, Kind, Scene, Solid};
use std::collections::BTreeMap;
use std::ops::Range;

/// The cause a failing scene is awaited under, from its law, its finding
/// and the scene alone.
pub fn cause(scene: &Scene, f: &Finding) -> &'static str {
    let n = scene.bodies.len();
    let named = [f.pair.0, f.pair.1].map(|i| &scene.bodies[i.min(n - 1)]);
    let far = scene.origin != [0.; 3];
    let face = |b: &super::scene::Body| matches!(b.solid, Solid::Terrain(_));
    let terrain = scene.bodies.iter().any(face);
    let thin = named.iter().any(|b| {
        let class = b.solid.class(scene.spatial);
        matches!(class, Class::Plate | Class::Chain | Class::Mesh)
    });
    let turning = scene
        .bodies
        .iter()
        .any(|b| b.kind == Kind::Prescribed && b.spin != 0.);
    match f.law {
        Law::Depth if far && turning => "depth_far_turning_carrier",
        Law::Depth if far => "depth_far",
        Law::Depth => "depth_near",
        Law::Through => "through",
        Law::Energy if far && terrain => "energy_far_terrain",
        Law::Energy if far => "energy_far",
        Law::Energy => "energy_warm_start",
        Law::RefusedWithin if named.iter().any(|b| face(b)) => "refused_face",
        Law::RefusedWithin if far => "refused_far",
        Law::RefusedWithin => "refused_convex",
        Law::AcceptedThrough => "accepted_through",
        Law::Squeezed => "squeezed",
        Law::Held if f.note.ends_with("free flight") => "held_free_flight",
        Law::Held if f.note.starts_with("slowed") => "held_slowed",
        Law::Held if far => "held_far",
        Law::Held if thin => "held_thin",
        Law::Held => "held_surface",
        Law::ThinOrSlop => "thin_or_slop",
        Law::DeepStart => "deep_start",
        Law::Cap => "cap",
        Law::Slow if f.note == STOPPED => "stopped",
        Law::Slow => "slow",
        Law::Reload => "reload",
        Law::Rerun => "rerun",
        Law::Sound => "sound",
        Law::Domain => "domain",
    }
}

/// What a scene stopped for time is found with.
pub const STOPPED: &str = "it did not end and was stopped";

/// Whether a finding is counted against the record: all but the time a
/// scene that finished took.
pub fn counted(law: Law, note: &str) -> bool {
    law != Law::Slow || note == STOPPED
}

/// The seeds of the scenes breaking a law, by cause, in order.
pub type Counts = BTreeMap<String, Vec<u64>>;

const COLUMNS: [&str; 4] = ["planar", "spatial", "sample_planar", "sample_spatial"];

/// What `game/physics/awaited.toml` records under `[drawn]`.
#[derive(Debug, PartialEq)]
pub struct Record {
    /// The hourly run's seeds within the domain and outside it.
    pub within: Range<u64>,
    pub outside: Range<u64>,
    /// The blocking sample's seeds.
    pub sample: Range<u64>,
    /// For each cause, its law and its counts: planar and spatial over the
    /// hourly range, then over the sample.
    pub causes: BTreeMap<String, (String, [u64; 4])>,
    /// For each cause, the seeds those counts are of, in the same columns.
    pub seeds: BTreeMap<String, [Vec<u64>; 4]>,
}

fn range(text: &str) -> Range<u64> {
    let (a, b) = text.split_once("..").unwrap();
    a.parse().unwrap()..b.parse().unwrap()
}

/// Split an inline table's body at its top-level commas.
fn fields(body: &str) -> Vec<(&str, &str)> {
    let (mut out, mut from, mut quoted) = (Vec::new(), 0, false);
    for (i, c) in body.char_indices() {
        match c {
            '"' => quoted = !quoted,
            ',' if !quoted => {
                out.push(&body[from..i]);
                from = i + 1;
            }
            _ => {}
        }
    }
    out.push(&body[from..]);
    out.into_iter()
        .filter_map(|f| f.split_once('='))
        .map(|(k, v)| (k.trim(), v.trim()))
        .collect()
}

/// Read the `[drawn]` table of an awaited record.
pub fn parse(text: &str) -> Record {
    let mut record = Record {
        within: 0..0,
        outside: 0..0,
        sample: 0..0,
        causes: BTreeMap::new(),
        seeds: BTreeMap::new(),
    };
    let mut inside = "";
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            inside = ["[drawn]", "[drawn_seeds]"]
                .into_iter()
                .find(|t| *t == line)
                .unwrap_or("");
            continue;
        }
        let Some((key, value)) = line.split_once('=').filter(|_| !inside.is_empty()) else {
            continue;
        };
        let (key, value) = (key.trim(), value.trim());
        let text = || value.trim_matches('"');
        if inside == "[drawn_seeds]" {
            let (cause, column) = key.split_once('.').unwrap();
            let at = COLUMNS.iter().position(|c| *c == column).unwrap();
            let seeds = text().split_whitespace().map(|x| x.parse().unwrap());
            record.seeds.entry(cause.to_string()).or_default()[at] = seeds.collect();
            continue;
        }
        match key {
            "within" => record.within = range(text()),
            "outside" => record.outside = range(text()),
            "sample" => record.sample = range(text()),
            _ => {
                let body = value.strip_prefix('{').unwrap().strip_suffix('}').unwrap();
                let (mut law, mut counts) = (String::new(), [0; 4]);
                for (k, v) in fields(body) {
                    let at = COLUMNS.iter().position(|name| *name == k);
                    match (k, at) {
                        ("law", _) => law = v.trim_matches('"').to_string(),
                        (_, Some(i)) => counts[i] = v.parse().unwrap(),
                        _ => {}
                    }
                }
                record.causes.insert(key.to_string(), (law, counts));
            }
        }
    }
    record
}

pub fn record() -> Record {
    parse(include_str!("../../../awaited.toml"))
}

impl Record {
    /// The seeds recorded for a tier, over the hourly range or the sample.
    pub fn counts(&self, spatial: bool, sample: bool) -> Counts {
        let i = usize::from(spatial) + 2 * usize::from(sample);
        self.seeds
            .iter()
            .filter(|(_, c)| !c[i].is_empty())
            .map(|(k, c)| (k.clone(), c[i].clone()))
            .collect()
    }
    /// Each cause and column whose count is not the number of its seeds.
    pub fn unmatched(&self) -> Vec<String> {
        let mut keys: Vec<&String> = self.causes.keys().chain(self.seeds.keys()).collect();
        keys.sort();
        keys.dedup();
        let mut out = Vec::new();
        for k in keys {
            let counts = self.causes.get(k).map_or([0; 4], |c| c.1);
            let seeds = self.seeds.get(k).cloned().unwrap_or_default();
            for (i, column) in COLUMNS.iter().enumerate() {
                if counts[i] != seeds[i].len() as u64 || !seeds[i].is_sorted() {
                    out.push(format!(
                        "{k}.{column}: {} against {:?}",
                        counts[i], seeds[i]
                    ));
                }
            }
        }
        out
    }
}

/// Each cause whose failing seeds differ from its record, as a line; none
/// when they are exactly those recorded.
pub fn compare(recorded: &Counts, found: &Counts) -> Vec<String> {
    let mut keys: Vec<&String> = recorded.keys().chain(found.keys()).collect();
    keys.sort();
    keys.dedup();
    let none = Vec::new();
    keys.into_iter()
        .filter_map(|k| {
            let (r, f) = (
                recorded.get(k).unwrap_or(&none),
                found.get(k).unwrap_or(&none),
            );
            let new: Vec<&u64> = f.iter().filter(|x| !r.contains(x)).collect();
            let gone: Vec<&u64> = r.iter().filter(|x| !f.contains(x)).collect();
            let (a, b) = (f.len(), r.len());
            let line = format!("{k}: {a} scenes against {b} recorded");
            match (new.is_empty(), gone.is_empty()) {
                (true, true) => None,
                (false, _) => Some(format!(
                    "{line}: a new failure, seeds {new:?}; gone {gone:?}"
                )),
                (true, false) => Some(format!("{line}: lower the record, seeds {gone:?} pass")),
            }
        })
        .collect()
}

/// The recorded row's verdict: `compare`, and a line where the run did not
/// reach every seed it was asked for.
pub fn verdict(
    recorded: &Counts,
    found: &Counts,
    asked: &Range<u64>,
    ran: &Range<u64>,
) -> Vec<String> {
    let mut out = compare(recorded, found);
    if ran != asked {
        let (a, b) = (ran.end, asked.end);
        out.push(format!(
            "seeds {a}..{b} were not run: the range is not finished"
        ));
    }
    out
}

/// The `[drawn_seeds]` lines that record what a tier found.
pub fn lines(spatial: bool, found: &Counts) -> String {
    let column = COLUMNS[usize::from(spatial)];
    let mut out = String::new();
    for (cause, seeds) in found {
        let seeds: Vec<String> = seeds.iter().map(u64::to_string).collect();
        out += &format!("{cause}.{column} = \"{}\"\n", seeds.join(" "));
    }
    out
}

/// Count each scene, by its seed, once under each law it breaks.
pub fn tally<'a>(found: impl IntoIterator<Item = (u64, &'a Scene, &'a Finding)>) -> Counts {
    let mut counts = Counts::new();
    for (seed, scene, f) in found {
        if counted(f.law, &f.note) {
            counts
                .entry(cause(scene, f).to_string())
                .or_default()
                .push(seed);
        }
    }
    for seeds in counts.values_mut() {
        seeds.sort();
        seeds.dedup();
    }
    counts
}
