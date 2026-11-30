//! One checkpoint's observation of each host, and the class of their difference.
//!
pub use super::coordinate::{Difference, Kind};
use super::scene::{Identities, Scene};
use exact_scene::Snapshot;
use std::collections::{BTreeMap, BTreeSet};

pub struct Observation {
    /// The host took a revision at this checkpoint.
    pub published: bool,
    pub scene: Scene,
    /// Each authored string that `Find` resolves, to its normalised node.
    pub finds: BTreeMap<String, u32>,
    /// For each control, by normalised node: its centre and the points half a unit
    /// either side of each edge of its frame in this host's own scene, each with the
    /// normalised node a hit there selects.
    pub controls: BTreeMap<u32, Vec<((f32, f32), u32)>>,
    /// What pressing and typing into each node does on a fresh boot, by normalised node;
    /// probed once, at boot.
    pub handlers: BTreeMap<(u32, &'static str), String>,
}

impl Observation {
    pub fn read(
        published: bool,
        snapshot: &Snapshot,
        identities: &mut Identities,
        finds: BTreeMap<String, u32>,
    ) -> Self {
        let scene = Scene::read(snapshot, identities);
        let ids = identities.map();
        let mut controls = BTreeMap::new();
        let tables = snapshot.tables();
        let mut origin = BTreeMap::<u32, (f32, f32)>::new();
        let mut pending: Vec<_> = tables.roots.iter().map(|&r| (r, (0., 0.))).collect();
        while let Some((id, (px, py))) = pending.pop() {
            let item = snapshot.item(id).expect("applied live node");
            let at = (px + item.node.x, py + item.node.y);
            origin.insert(id, at);
            pending.extend(item.children.iter().map(|&c| (c, at)));
        }
        for item in &tables.items {
            let node = item.node.node;
            if !snapshot.takes_input(node) {
                continue;
            }
            let (x, y) = origin[&node];
            let w = item.node.width;
            // The centre, and half a unit either side of each edge at its nearest unit,
            // which is where a neighbour shares it. The current engine's edge can lie
            // off the grid, within half a unit of the core's: a point on the edge
            // itself asks which side of that half unit it fell.
            let h = (super::coordinate::UNIT / 2.) as f32;
            let snap = |v: f32| super::coordinate::snapped(f64::from(v)) as f32;
            let (x0, x1, y0, y1) = (snap(x), snap(x + w), snap(y), snap(y + item.node.height));
            let xs = [x0 - h, x0 + h, x + w / 2., x1 - h, x1 + h];
            let ys = [y0 - h, y0 + h, y + item.node.height / 2., y1 - h, y1 + h];
            let points = xs
                .iter()
                .flat_map(|&px| ys.iter().map(move |&py| (px, py)))
                .map(|at| (at, hit(snapshot, &ids, at)))
                .collect();
            controls.insert(ids[&node], points);
        }
        Self {
            published,
            scene,
            finds,
            controls,
            handlers: BTreeMap::new(),
        }
    }
}

fn hit(snapshot: &Snapshot, ids: &BTreeMap<u32, u32>, (x, y): (f32, f32)) -> u32 {
    snapshot
        .hit(x, y, &|_| (0., 0.))
        .map_or(0, |n| ids.get(&n).copied().unwrap_or(u32::MAX))
}

pub fn classify(core: &Observation, interim: &Observation) -> Difference {
    let mut d = Difference::scene(&core.scene, &interim.scene);
    for name in keys(&core.finds, &interim.finds) {
        let (a, b) = (core.finds.get(name), interim.finds.get(name));
        if a != b {
            d.note(
                Kind::Other,
                format!("Find {name:?}: core {a:?}, interim {b:?}"),
            );
        }
    }
    for key in keys(&core.handlers, &interim.handlers) {
        let (a, b) = (core.handlers.get(key), interim.handlers.get(key));
        if a != b {
            let (node, input) = key;
            let detail = format!("handler probe {input} at node {node}: core {a:?}, interim {b:?}");
            d.note(Kind::Other, detail);
        }
    }
    // Each host is asked around its own frames, and the answers are compared point for
    // point: where two frames are one unit apart, the same point lies on different
    // sides of their edges, and that difference is the frame's, already classed.
    for control in keys(&core.controls, &interim.controls) {
        let (a, b) = (core.controls.get(control), interim.controls.get(control));
        let (Some(a), Some(b)) = (a, b) else {
            let detail = format!(
                "control {control}: core {}, interim {}",
                a.is_some(),
                b.is_some()
            );
            d.note(Kind::Other, detail);
            continue;
        };
        for ((at, selected), (there, other)) in a.iter().zip(b) {
            if selected != other {
                let detail = format!(
                    "hit around control {control}: core selects {selected} at {at:?}, interim {other} at {there:?}"
                );
                d.note(Kind::Other, detail);
            }
        }
    }
    if core.published != interim.published {
        let name = if core.published { "core" } else { "interim" };
        d.note(
            Kind::Other,
            format!("publication: only {name} took a revision"),
        );
    }
    d
}

/// The keys of either map, each once.
fn keys<'a, K: Ord, V>(a: &'a BTreeMap<K, V>, b: &'a BTreeMap<K, V>) -> BTreeSet<&'a K> {
    a.keys().chain(b.keys()).collect()
}

/// Remove only the coordinates already compared from the journal comparison.
pub fn scroll_positions(core: &mut super::Event, interim: &super::Event, found: &mut Difference) {
    use super::Event;
    match (core, interim) {
        (Event::Shown { input: a, .. }, Event::Shown { input: b, .. }) => {
            scroll_positions(a, b, found)
        }
        (
            Event::Scroll {
                position: Some(a), ..
            },
            Event::Scroll {
                position: Some(b), ..
            },
        ) => {
            found.coordinate(|| "scroll offset".into(), a.offset, b.offset);
            found.coordinate(|| "scroll maximum".into(), a.maximum, b.maximum);
            *a = *b;
        }
        _ => {}
    }
}
