//! Geometry of a core frame beside the current engine's frame of the same node.
//!
//! The core's geometry is judged against the pinned browser through the solvers of LLP
//! 1186 (`browser.rs`); this comparison is evidence beside that. The solvers compute in
//! sixty-fourths of a point and the current engine in binary32, so LLP 1190 C10 gives
//! each coordinate one of three classes, and no coordinate borrows from another.
#[path = "../../../core-cost/src/classes/grid.rs"]
mod grid;
pub use grid::{coordinate, Class};

/// The solvers' unit in points.
pub const UNIT: f64 = 1. / 64.;

/// What ends the detail of a summed difference.
pub const SUMMED: &str = ", a unit a measured text";

/// A coordinate at its nearest unit: where the hit points of a control are taken.
pub fn snapped(v: f64) -> f64 {
    (v / UNIT).round() * UNIT
}

fn on_grid(v: f64) -> bool {
    (v / UNIT).fract() == 0.
}

/// The kinds of difference one checkpoint can show.
#[derive(Debug, Default, PartialEq)]
pub struct Difference {
    /// Within the unit.
    pub geometry: Option<String>,
    /// Past the unit, on the grid and within one unit for each measured text of the
    /// scene: each measured size is brought to the grid once and a frame sums several.
    /// It differs, and is kept apart so that the work list counts its family by name.
    pub summed: Option<String>,
    pub other: Option<String>,
    /// The scene's measured texts.
    pub measured: usize,
    /// Every difference of every kind, in the order found, each with its kind. A point
    /// at which the two scenes select unlike is `unit hit` or `summed hit` where an edge
    /// of that class explains it, and `other` where none does.
    pub every: Vec<(&'static str, String)>,
    /// Every point asked at which the two scenes select different nodes.
    pub hits: Vec<Hit>,
    /// The nodes read (`PLACED`): those both engines place, at one place; those neither
    /// places that are a windowed list's row holders, and its gaps; and, of the first,
    /// those in a row that repeats a key of its list. A node of two places, a place of
    /// two nodes, a node a single engine places and any other node neither places are
    /// each a difference.
    pub placed: [usize; 4],
}

/// The points at which the two scenes select one pair of different nodes for one reason:
/// every such point asked is held, none is dropped.
#[derive(Debug, PartialEq)]
pub struct Hit {
    pub at: Vec<(f32, f32)>,
    /// The node the core's scene selects there and the current engine's: 0 for none.
    pub selected: [u32; 2],
    /// The edge whose two positions the points lie between, with the kind of the
    /// coordinates that place it; none where no edge of either node does.
    pub edge: Option<(String, Kind)>,
}

impl Difference {
    /// The kind of one coordinate's difference: none where the two are equal.
    pub fn kind(&self, core: f64, interim: f64) -> Option<Kind> {
        match coordinate(core, interim) {
            Class::Equal => None,
            Class::Unit => Some(Kind::Geometry),
            _ if on_grid(core) && (core - interim).abs() <= UNIT * self.measured as f64 => {
                Some(Kind::Summed)
            }
            _ => Some(Kind::Other),
        }
    }

    /// The class applies independently to every coordinate, and the first difference
    /// of each kind is kept.
    pub fn coordinate(&mut self, field: impl FnOnce() -> String, core: f64, interim: f64) {
        let Some(kind) = self.kind(core, interim) else {
            return;
        };
        let mark = if kind == Kind::Summed { SUMMED } else { "" };
        let detail = format!("{}: core {core:?}, interim {interim:?}{mark}", field());
        self.note(kind, detail);
    }

    /// Record one point at which the scenes select unlike. Explained by an edge, it is
    /// of that edge's class and stands beside the coordinates of that class, which
    /// named the class first; explained by none, or by an edge that differs, it is a
    /// difference of its own.
    pub fn hit(&mut self, hit: Hit) {
        let [core, interim] = hit.selected;
        let points: Vec<_> = hit.at.iter().map(|at| format!("{at:?}")).collect();
        let points = points.join(" ");
        let at = format!("hit: at {points} core selects {core}, interim {interim}");
        match &hit.edge {
            Some((edge, Kind::Geometry)) => {
                let detail = format!("{at}, between {edge}, within the unit");
                self.every.push(("unit hit", detail));
            }
            Some((edge, Kind::Summed)) => {
                self.every
                    .push(("summed hit", format!("{at}, between {edge}{SUMMED}")));
            }
            Some((edge, Kind::Other)) => {
                self.note(Kind::Other, format!("{at}, between {edge}, which differ"));
            }
            None => {
                let detail = format!("{at}, and no edge of either node lies between");
                self.note(Kind::Other, detail);
            }
        }
        self.hits.push(hit);
    }

    /// Record one difference: every one is kept, and the first of its kind is named.
    pub fn note(&mut self, kind: Kind, detail: String) {
        let (slot, name) = match kind {
            Kind::Geometry => (&mut self.geometry, "geometry"),
            Kind::Summed => (&mut self.summed, "summed"),
            Kind::Other => (&mut self.other, "other"),
        };
        slot.get_or_insert_with(|| detail.clone());
        self.every.push((name, detail));
    }
}

/// The kind of one difference, the least first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Geometry,
    Summed,
    Other,
}

impl Difference {
    pub fn scene(core: &super::scene::Scene, interim: &super::scene::Scene) -> Self {
        let mut d = Self {
            measured: core.measured(),
            ..Self::default()
        };
        for detail in core.differences(interim) {
            d.note(Kind::Other, detail);
        }
        if core.count != interim.count {
            let (a, b) = (core.count, interim.count);
            d.note(Kind::Other, format!("node count: core {a}, interim {b}"));
        }
        for (key, a) in &core.geometry {
            match (
                a.as_f64(),
                interim.geometry.get(key).and_then(|b| b.as_f64()),
            ) {
                (Some(a), Some(b)) => d.coordinate(|| format!("node {} {}", key.0, key.1), a, b),
                _ => d.note(
                    Kind::Other,
                    format!("{key:?}: core {a}, interim {:?}", interim.geometry.get(key)),
                ),
            }
        }
        for (key, b) in interim
            .geometry
            .iter()
            .filter(|(key, _)| !core.geometry.contains_key(*key))
        {
            d.note(Kind::Other, format!("{key:?}: core absent, interim {b}"));
        }
        d
    }
}
