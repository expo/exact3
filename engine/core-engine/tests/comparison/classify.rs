//! One checkpoint's observation of each host, and the class of their difference.
//!
//! What a tap selects (LLP 1190 C10). The engines agree on hits when at every point of
//! the surface their scenes select the same node. A scene answers a hit from rectangles
//! alone: the hit region of each node that takes input, which is its frame and slop, and
//! the clip of each node that has one. Its answer is therefore constant on each cell its
//! own edges cut the surface into, and two scenes can answer unlike only in a strip
//! between their two positions of one edge, or where they hold the same edges and order
//! or clip them unlike. `points` asks every such strip whole and, in a scene of fewer
//! than `CELLS` cells, every cell.
pub use super::coordinate::{Difference, Hit, Kind};
use super::scene::{repeats, Found, Identities, Place, Scene, Unplaced};
use exact_scene::{ClipRect, Side, Slop, Snapshot};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// The cells that the distinct edges of both scenes cut the surface into are each asked
/// while there are fewer than this many. In a larger scene every strip is still asked
/// whole, and what is ordered or clipped unlike behind equal edges is asked at the
/// points about each control alone.
pub const CELLS: usize = 4096;

/// One rectangle a hit reads, placed as the scene's own arithmetic places it.
#[derive(Clone, Debug)]
pub struct Region {
    /// Its left, top, right and bottom in window coordinates.
    pub edges: [f32; 4],
    /// The nodes whose offsets sum to its origin, from a root to its own node.
    pub chain: Vec<u32>,
}

pub struct Observation {
    /// The host took a revision at this checkpoint.
    pub published: bool,
    pub scene: Scene,
    /// Each authored string that `Find` resolves, to its canonical identity.
    pub finds: BTreeMap<String, Found>,
    /// Each authored string that `Find` resolves to no node, with the whole of its
    /// answer: a string that names nothing and a question the engine refuses differ.
    pub misses: BTreeMap<String, String>,
    /// The window frame of each control, by normalised node: its left, top, width and
    /// height.
    pub controls: BTreeMap<u32, [f32; 4]>,
    /// Every rectangle a hit reads in this host's scene, by normalised node: the hit
    /// region of a node whose flags take input, and (marked) the clip of a node that
    /// bounds its descendants.
    pub regions: BTreeMap<(u32, bool), Region>,
    /// The host's scene and its numbering of the nodes, which answer a hit at any
    /// point. A seed replaces it to make a host answer unlike the scene it publishes.
    pub asked: (Snapshot, BTreeMap<u32, u32>),
    /// What pressing and typing into each node does on a fresh boot, by normalised node;
    /// probed once, at boot.
    pub handlers: BTreeMap<(u32, &'static str), String>,
    /// Where each node of the scene comes from in the plan, by normalised node: every
    /// place this host's engine stated for it at the revision the scene holds, in the
    /// order stated; none for a node it did not place there.
    pub places: BTreeMap<u32, Vec<Place>>,
    /// What each node the engine did not place is, by normalised node: a windowed list's
    /// row holder or gap, or none of them.
    pub unplaced: BTreeMap<u32, Option<Unplaced>>,
}

impl Observation {
    pub fn read(
        published: bool,
        snapshot: &Snapshot,
        identities: &mut Identities,
        finds: BTreeMap<String, Found>,
    ) -> Self {
        use exact_scene::flag::{DISABLED, EDITABLE, PRESSABLE};
        let scene = Scene::read(snapshot, identities);
        let ids = identities.map();
        let (mut controls, mut regions) = (BTreeMap::new(), BTreeMap::new());
        let tables = snapshot.tables();
        let mut pending: Vec<_> = (tables.roots.iter())
            .map(|&r| (r, (0f32, 0f32), Vec::new()))
            .collect();
        while let Some((id, (px, py), mut chain)) = pending.pop() {
            let item = snapshot.item(id).expect("applied live node");
            let n = &item.node;
            // The sums a hit makes, in its order.
            let (ox, oy) = (px + n.x, py + n.y);
            chain.push(ids[&id]);
            if snapshot.takes_input(id) {
                controls.insert(ids[&id], [ox, oy, n.width, n.height]);
            }
            // Whether a node whose flags take input is inert is the hit's to say: its
            // region is read here either way.
            if n.flags & (PRESSABLE | EDITABLE) != 0 && n.flags & DISABLED == 0 {
                let slop = snapshot.row::<Slop>(id);
                let s = slop.map_or(Slop::default(), |(s, _)| *s);
                let (x, y) = (ox - s.left, oy - s.top);
                let (w, h) = (n.width + s.left + s.right, n.height + s.top + s.bottom);
                let edges = [x, y, x + w, y + h];
                let chain = chain.clone();
                regions.insert((ids[&id], false), Region { edges, chain });
            }
            if let Some((c, _)) = snapshot.row::<ClipRect>(id) {
                let (x, y) = (ox + c.x, oy + c.y);
                let edges = [x, y, x + c.width, y + c.height];
                let chain = chain.clone();
                regions.insert((ids[&id], true), Region { edges, chain });
            }
            pending.extend(item.children.iter().map(|&c| (c, (ox, oy), chain.clone())));
        }
        Self {
            published,
            scene,
            finds,
            misses: BTreeMap::new(),
            controls,
            regions,
            places: identities.places(tables.items.iter().map(|item| item.node.node)),
            unplaced: identities.unplaced(snapshot),
            asked: (snapshot.clone(), ids),
            handlers: BTreeMap::new(),
        }
    }

    /// The normalised node a hit at a point selects in this host's scene: 0 for none.
    pub fn hit(&self, (x, y): (f32, f32)) -> u32 {
        let (snapshot, ids) = &self.asked;
        let hit = snapshot.hit(x, y, &|_| (0., 0.));
        hit.map_or(0, |n| ids.get(&n).copied().unwrap_or(u32::MAX))
    }
}

/// A point of the interval from `a` up to `b`: its middle, or `a` itself where the two
/// are neighbours and no value lies between them.
fn middle(a: f32, b: f32) -> f32 {
    let m = a + (b - a) / 2.;
    if a < m && m < b {
        m
    } else {
        a
    }
}

/// The middle of each interval that the cuts strictly inside `from..to` part it into.
fn middles(cuts: impl Iterator<Item = f32>, from: f32, to: f32) -> Vec<f32> {
    let mut bounds: Vec<f32> = cuts.filter(|v| from < *v && *v < to).collect();
    bounds.extend([from, to]);
    bounds.sort_by(f32::total_cmp);
    bounds.dedup();
    if bounds.len() == 1 {
        return bounds;
    }
    bounds.windows(2).map(|w| middle(w[0], w[1])).collect()
}

/// The centre of a control's frame and the points half a unit either side of each of
/// its edges at its nearest unit, which is where a neighbour shares it.
fn around([x, y, w, height]: [f32; 4]) -> impl Iterator<Item = (f32, f32)> {
    let h = (super::coordinate::UNIT / 2.) as f32;
    let snap = |v: f32| super::coordinate::snapped(f64::from(v)) as f32;
    let (x0, x1, y0, y1) = (snap(x), snap(x + w), snap(y), snap(y + height));
    let xs = [x0 - h, x0 + h, x + w / 2., x1 - h, x1 + h];
    let ys = [y0 - h, y0 + h, y + height / 2., y1 - h, y1 + h];
    xs.into_iter()
        .flat_map(move |px| ys.into_iter().map(move |py| (px, py)))
}

/// Every point both scenes are asked at, each once.
///
/// The points about each control's frame in each host's own scene. Then, for each
/// rectangle both scenes hold and each of its edges that they place unlike, the strip
/// between the two positions, over the length of the edge in either scene: the edges
/// of every rectangle of either scene that reaches into the strip part it into cells,
/// on each of which both answers are constant, and each cell is asked at its middle,
/// so no stretch of the strip goes unasked. Then, in a scene of fewer than `CELLS`
/// cells, the middle of every cell that the distinct edges of both scenes cut.
fn points(core: &Observation, interim: &Observation) -> Vec<(f32, f32)> {
    let (mut seen, mut points) = (BTreeSet::new(), Vec::new());
    let mut ask = |at: (f32, f32)| {
        if at.0.is_finite() && at.1.is_finite() && seen.insert((at.0.to_bits(), at.1.to_bits())) {
            points.push(at);
        }
    };
    for frame in core.controls.values().chain(interim.controls.values()) {
        around(*frame).for_each(&mut ask);
    }
    let regions = || core.regions.values().chain(interim.regions.values());
    for (key, a) in &core.regions {
        let Some(b) = interim.regions.get(key) else {
            continue;
        };
        for edge in 0..4 {
            let (lo, hi) = (
                a.edges[edge].min(b.edges[edge]),
                a.edges[edge].max(b.edges[edge]),
            );
            if !(lo < hi) {
                continue;
            }
            // The strip: across the edge from one position to the other, and along it
            // over the edge's length in either scene.
            let (across, along) = (edge % 2, 1 - edge % 2);
            let from = a.edges[along].min(b.edges[along]);
            let to = a.edges[along + 2].max(b.edges[along + 2]);
            let mut strip = [0f32; 4];
            (strip[across], strip[across + 2]) = (lo, hi);
            (strip[along], strip[along + 2]) = (from, to);
            let reaching = || {
                regions().filter(move |r| {
                    (0..2).all(|axis| {
                        r.edges[axis] <= strip[axis + 2] && strip[axis] <= r.edges[axis + 2]
                    })
                })
            };
            let cuts =
                |axis: usize| reaching().flat_map(move |r| [r.edges[axis], r.edges[axis + 2]]);
            for p in middles(cuts(across), lo, hi) {
                for q in middles(cuts(along), from, to) {
                    ask(if across == 0 { (p, q) } else { (q, p) });
                }
            }
        }
    }
    let every = |axis: usize| {
        let cuts = regions().flat_map(move |r| [r.edges[axis], r.edges[axis + 2]]);
        let mut cuts: Vec<f32> = cuts.filter(|v| v.is_finite()).collect();
        cuts.sort_by(f32::total_cmp);
        cuts.dedup();
        cuts
    };
    let (xs, ys) = (every(0), every(1));
    if xs.len().saturating_sub(1) * ys.len().saturating_sub(1) < CELLS {
        for row in ys.windows(2) {
            for column in xs.windows(2) {
                ask((middle(column[0], column[1]), middle(row[0], row[1])));
            }
        }
    }
    points
}

/// The kind of the difference between the two scenes' positions of one edge of one
/// rectangle: the worst of the published coordinates that sum to it, each classed as
/// the scene comparison classes it. None where none of them differs.
fn edge_kind(
    d: &Difference,
    [core, interim]: [&Observation; 2],
    (node, clip): (u32, bool),
    chains: [&[u32]; 2],
    edge: usize,
) -> Option<Kind> {
    if chains[0] != chains[1] {
        return Some(Kind::Other);
    }
    let (offset, size) = (["x", "y"][edge % 2], ["width", "height"][edge % 2]);
    let mut terms: Vec<_> = chains[0].iter().map(|&c| (c, offset.to_owned())).collect();
    if clip {
        terms.push((node, format!("clip {offset}")));
    }
    if edge >= 2 {
        let size = if clip {
            format!("clip {size}")
        } else {
            size.into()
        };
        terms.push((node, size));
    }
    let mut worst = None;
    for term in terms {
        let value = |o: &Observation| o.scene.geometry.get(&term).and_then(Value::as_f64);
        worst = worst.max(match (value(core), value(interim)) {
            (Some(a), Some(b)) => d.kind(a, b),
            (None, None) => None,
            _ => Some(Kind::Other),
        });
    }
    // Slop is a property and has no class: a region that differs by it differs.
    let slop = (node, Slop::TABLE.name().to_owned());
    if !clip && core.scene.properties.get(&slop) != interim.scene.properties.get(&slop) {
        worst = Some(Kind::Other);
    }
    worst
}

/// What explains two selections at one point: an edge that decides whether the hit
/// reaches one of the two nodes selected (an edge of that node's own hit region, or of
/// an ancestor's clip) and that the two scenes place either side of the point, so that
/// the node holds the point in one scene and not in the other. Its kind is that of the
/// coordinates that place it; of several such edges the worst is named.
fn explained(
    d: &Difference,
    scenes: [&Observation; 2],
    at: (f32, f32),
    selected: [u32; 2],
) -> Option<(String, Kind)> {
    let [core, interim] = scenes;
    let mut found: Option<(String, Kind)> = None;
    for node in selected.into_iter().filter(|node| *node != 0) {
        let own = (node, false);
        let Some(region) = core.regions.get(&own).or(interim.regions.get(&own)) else {
            continue;
        };
        let ancestors = &region.chain[..region.chain.len() - 1];
        let keys = ancestors.iter().map(|&c| (c, true)).chain([own]);
        for key in keys {
            let (Some(a), Some(b)) = (core.regions.get(&key), interim.regions.get(&key)) else {
                continue;
            };
            for edge in 0..4 {
                let (pa, pb) = (a.edges[edge], b.edges[edge]);
                let c = [at.0, at.1][edge % 2];
                // The interval is half-open, as a hit region is: a region holds its
                // leading edge and not its trailing one (`Snapshot::hit`). With one
                // edge placed at a < b, the points whose selection it changes are
                // exactly a <= p < b, whether it leads or trails: at a one scene's
                // rectangle holds the point on this side and the other's does not, and
                // at b both answer alike. So the lesser position is explained and the
                // greater is not. The arrival plan's (160.0, 2998.3984) lies on the
                // lesser position of control 230's top edge, and that edge explains it.
                if !(pa.min(pb) <= c && c < pa.max(pb)) {
                    continue;
                }
                let chains = [&a.chain[..], &b.chain[..]];
                let Some(kind) = edge_kind(d, scenes, key, chains, edge) else {
                    continue;
                };
                if found.as_ref().is_none_or(|(_, worst)| kind > *worst) {
                    let part = if key.1 { "clip " } else { "" };
                    let side = ["left", "top", "right", "bottom"][edge];
                    let name = format!(
                        "node {}'s {part}{side} edges, core {pa:?} and interim {pb:?}",
                        key.0
                    );
                    found = Some((name, kind));
                }
            }
        }
    }
    found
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
    // A string neither host resolves: the two answers whole.
    for name in keys(&core.misses, &interim.misses) {
        if let (Some(a), Some(b)) = (core.misses.get(name), interim.misses.get(name)) {
            if a != b {
                d.note(Kind::Other, format!("Find {name:?}: core {a}, interim {b}"));
            }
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
    for control in keys(&core.controls, &interim.controls) {
        let (a, b) = (
            core.controls.contains_key(control),
            interim.controls.contains_key(control),
        );
        if a != b {
            d.note(
                Kind::Other,
                format!("control {control}: core {a}, interim {b}"),
            );
        }
    }
    // A name is one place in both scenes. Names are given by first appearance, which
    // follows the order an engine emits siblings in, so two that the engines emit in
    // exchanged order take each other's names: each name is then two places, whether or
    // not any row tells the two nodes apart. A node neither engine places stands by its
    // parent's child list alone, which is allowed of a node from no site and of no
    // other: it is a windowed list's row holder or gap in both scenes, the same one.
    let stated = |places: &[Place]| match places {
        [] => "none".to_owned(),
        places => places
            .iter()
            .map(Place::to_string)
            .collect::<Vec<_>>()
            .join(" and "),
    };
    // The names each scene holds at each place, a name once however often it is stated
    // there.
    let at = |o: &'_ Observation| {
        let mut named: BTreeMap<Place, Vec<u32>> = BTreeMap::new();
        for (node, places) in &o.places {
            for place in places {
                let nodes = named.entry(place.clone()).or_default();
                if !nodes.contains(node) {
                    nodes.push(*node);
                }
            }
        }
        named
    };
    let (named, beside) = (at(core), at(interim));
    for node in keys(&core.places, &interim.places) {
        match (claims(core, *node), claims(interim, *node)) {
            ([], []) => {
                let is = |o: &'_ Observation| o.unplaced.get(node).cloned().flatten();
                let named = |is: Option<&Unplaced>| {
                    is.map_or(
                        "no row holder or gap of a windowed list".into(),
                        Unplaced::to_string,
                    )
                };
                match (is(core), is(interim)) {
                    (Some(a), Some(b)) if a == b => {
                        d.placed[1 + usize::from(matches!(a, Unplaced::Gap(..)))] += 1;
                    }
                    (a, b) => {
                        let (a, b) = (named(a.as_ref()), named(b.as_ref()));
                        let detail =
                            format!("node {node} placed by neither engine: core {a}, interim {b}");
                        d.note(Kind::Other, detail);
                    }
                }
            }
            // One place, stated once by each engine. Counted where the place names this
            // node alone in each scene: a pair whose place two nodes of a scene share is a
            // difference below, and counted in none.
            ([a], [b]) if a == b => {
                if [&named, &beside].iter().all(|at| at[a].len() == 1) {
                    d.placed[0] += 1;
                    d.placed[3] += usize::from(a.keys.iter().any(|k| repeats(k)));
                }
            }
            // Any other answer differs: unlike places, a node one engine alone places, and
            // a node an engine states at two places or twice at one, whichever it stated
            // first and whatever the other engine states.
            (a, b) => {
                let (a, b) = (stated(a), stated(b));
                let detail = format!("place of node {node}: core {a}, interim {b}");
                d.note(Kind::Other, detail);
            }
        }
    }
    // A place is one live node of each scene: two nodes of a scene at one place could be
    // exchanged with every name still at its place.
    for (engine, places) in [("core", &named), ("interim", &beside)] {
        for (place, nodes) in places.iter().filter(|(_, nodes)| nodes.len() > 1) {
            let detail = format!("nodes of one place: {engine} nodes {nodes:?} at {place}");
            d.note(Kind::Other, detail);
        }
    }
    // The node the reference selects, under the core's name for the node of its place.
    let corresponding = |node: u32| {
        let place = match claims(interim, node) {
            [place] => Some(place),
            _ => None,
        };
        match place.and_then(|place| named.get(place)) {
            Some(nodes) if nodes.len() == 1 => nodes[0],
            _ => node,
        }
    };
    // Both scenes are asked at every point, and every point at which they select unlike
    // is recorded with both nodes. One is explained only by an edge the two scenes
    // place either side of it, and is then of that coordinate's class; any other is
    // the hit's own difference, whatever else in the scene differs. A selection named
    // by its place and not as the reference's scene numbers it is of two nodes that
    // exchanged names, which no edge explains.
    let mut hits: Vec<Hit> = Vec::new();
    for at in points(core, interim) {
        let own = [core.hit(at), interim.hit(at)];
        let selected = [own[0], corresponding(own[1])];
        if selected[0] != selected[1] {
            let edge = Some(()).filter(|()| selected == own);
            let edge = edge.and_then(|()| explained(&d, [core, interim], at, selected));
            let same = |h: &&mut Hit| h.selected == selected && h.edge == edge;
            match hits.iter_mut().find(same) {
                Some(hit) => hit.at.push(at),
                None => hits.push(Hit {
                    at: vec![at],
                    selected,
                    edge,
                }),
            }
        }
    }
    hits.into_iter().for_each(|hit| d.hit(hit));
    if core.published != interim.published {
        let name = if core.published { "core" } else { "interim" };
        d.note(
            Kind::Other,
            format!("publication: only {name} took a revision"),
        );
    }
    d
}

/// Every place a host's engine stated for a node of its scene; none for a node the scene
/// does not hold.
fn claims(o: &Observation, node: u32) -> &[Place] {
    o.places.get(&node).map_or(&[], Vec::as_slice)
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
