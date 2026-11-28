//! Applied scenes compared as the comparison ledgers compare them
//! (`engine/core-engine/tests/comparison`), in their three classes. Node identities are
//! numbered in preorder from a subject's first frame and kept across its frames, so a row
//! given a fresh identity differs. A coordinate is equal when its bits are; a unit
//! difference only where the core's coordinate is on the 1/64 grid and within 1/64 of the
//! reference's; and differing otherwise. On a unit difference the node that each control's
//! points select is checked on both hosts. Side rows, including their text baselines and
//! clips, are compared exactly, which is stricter than the ledgers.
use exact_scene::{Side, Snapshot, Tables};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Class {
    Equal,
    Unit,
    Differs,
}

/// The ledgers' rule for one coordinate, the core's against the reference's.
pub fn coordinate(core: f32, reference: f32) -> Class {
    let (core, reference) = (core as f64, reference as f64);
    if core.is_finite() && core.to_bits() == reference.to_bits() {
        Class::Equal
    } else if (core * 64.).fract() == 0. && (core - reference).abs() <= 1. / 64. {
        Class::Unit
    } else {
        Class::Differs
    }
}

/// One subject's node identities, raw to preorder ordinal, kept across its frames.
#[derive(Clone, Default)]
pub struct Identities(BTreeMap<u32, u32>);

impl Identities {
    fn see(&mut self, t: &Tables) -> Vec<u32> {
        let items: BTreeMap<u32, &exact_scene::Item> =
            t.items.iter().map(|i| (i.node.node, i)).collect();
        let mut pending: Vec<u32> = t.roots.iter().rev().copied().collect();
        let mut order = vec![];
        while let Some(id) = pending.pop() {
            let next = self.0.len() as u32 + 1;
            self.0.entry(id).or_insert(next);
            order.push(id);
            pending.extend(items[&id].children.iter().rev());
        }
        order
    }
}

/// A scene's structure and properties as lines, and its geometry beside them.
struct Normal {
    lines: Vec<String>,
    geometry: Vec<(u32, f32)>,
}

fn normal(t: &Tables, order: &[u32], ids: &BTreeMap<u32, u32>) -> Normal {
    let items: BTreeMap<u32, &exact_scene::Item> =
        t.items.iter().map(|i| (i.node.node, i)).collect();
    let id = |raw: u32| ids.get(&raw).copied().unwrap_or(0);
    let mut n = Normal {
        lines: vec![format!(
            "roots {:?} items {}",
            t.roots.iter().map(|&r| id(r)).collect::<Vec<_>>(),
            t.items.len()
        )],
        geometry: vec![],
    };
    for &raw in order {
        let item = items[&raw];
        let x = item.node;
        let children: Vec<_> = item.children.iter().map(|&c| id(c)).collect();
        n.lines.push(format!(
            "{} generation {} kind {} flags {} children {children:?}",
            id(raw),
            x.generation,
            x.kind,
            x.flags
        ));
        n.geometry
            .extend([x.x, x.y, x.width, x.height].map(|c| (id(raw), c)));
    }
    struct Rows<'a>(&'a Tables, &'a BTreeMap<u32, u32>, &'a mut Vec<String>);
    impl exact_scene::Visit for Rows<'_> {
        fn side<R: Side>(&mut self) {
            for (key, (row, text)) in R::of(&self.0.sides) {
                let key = if R::BY_NODE {
                    self.1.get(&(*key as u32)).copied().unwrap_or(0) as u64
                } else {
                    *key
                };
                let row = renumber(&format!("{row:?}"), self.1);
                self.2
                    .push(format!("{} {key} {row} {text:?}", R::TABLE.name()));
            }
        }
    }
    let mut sides = vec![];
    exact_scene::each_side(&mut Rows(t, ids, &mut sides));
    // Raw keys order the rows; their ordinals need not, so the lines are sorted.
    sides.sort();
    n.lines.extend(sides);
    n
}

/// A row's node references, as the comparison ledgers name them, in preorder ordinals.
fn renumber(debug: &str, ids: &BTreeMap<u32, u32>) -> String {
    let mut out = String::new();
    let mut rest = debug;
    'scan: while !rest.is_empty() {
        for field in ["node: ", "outlet: ", "header: ", "scroll: "] {
            if let Some(after) = rest.strip_prefix(field) {
                let digits = after.bytes().take_while(u8::is_ascii_digit).count();
                if digits > 0 {
                    let raw: u32 = after[..digits].parse().unwrap();
                    let mapped = if raw == 0 {
                        0
                    } else {
                        ids.get(&raw).copied().unwrap_or(u32::MAX)
                    };
                    out.push_str(field);
                    out.push_str(&mapped.to_string());
                    rest = &after[digits..];
                    continue 'scan;
                }
            }
        }
        let c = rest.chars().next().unwrap();
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// The comparison of two subjects' frames in order, each subject's identities kept.
#[derive(Default)]
pub struct Frames {
    reference: Identities,
    core: Identities,
}

impl Frames {
    /// The class of the difference between the reference's frame and the core's, and
    /// where the first one is.
    pub fn compare(&mut self, reference: &Tables, core: &Tables) -> (Class, String) {
        let (ra, ca) = (self.reference.see(reference), self.core.see(core));
        let x = normal(reference, &ra, &self.reference.0);
        let y = normal(core, &ca, &self.core.0);
        if let Some((i, (l, r))) = x
            .lines
            .iter()
            .zip(&y.lines)
            .enumerate()
            .find(|(_, (l, r))| l != r)
        {
            return (Class::Differs, format!("line {i}: {l} | {r}"));
        }
        if x.lines.len() != y.lines.len() || x.geometry.len() != y.geometry.len() {
            let (a, b) = (x.lines.len(), y.lines.len());
            return (Class::Differs, format!("{a} and {b} lines"));
        }
        let mut worst = (Class::Equal, String::new());
        for ((node, r), (_, c)) in x.geometry.iter().zip(&y.geometry) {
            let class = coordinate(*c, *r);
            if class > worst.0 {
                worst = (class, format!("node {node}: core {c}, reference {r}"));
            }
        }
        if worst.0 == Class::Unit {
            if let Some(why) = self.hits(reference, core) {
                return (Class::Differs, why);
            }
        }
        worst
    }

    /// The ledgers' hit check: the centre, corners, edge midpoints and one layout unit
    /// either side of each edge of every control, in each host's own scene, select the
    /// same node in the other's.
    fn hits(&self, reference: &Tables, core: &Tables) -> Option<String> {
        let own = [
            ("reference", applied(reference), &self.reference.0),
            ("core", applied(core), &self.core.0),
        ];
        for (k, (name, snapshot, ids)) in own.iter().enumerate() {
            let (_, other, other_ids) = &own[1 - k];
            for (control, points) in controls(snapshot, ids) {
                for (at, selected) in points {
                    let there = hit(other, other_ids, at);
                    if there != selected {
                        return Some(format!(
                            "hit at {at:?} around {name} control {control}: {selected} here, {there} on the other host"
                        ));
                    }
                }
            }
        }
        None
    }
}

/// A frame's tables applied to a fresh snapshot, outside every bracket.
fn applied(t: &Tables) -> Snapshot {
    let mut p = exact_scene::Producer::new(1, 1).unwrap();
    p.walked(t.clone())
        .unwrap()
        .expect("a whole first revision");
    p.snapshot().clone()
}

type Points = Vec<((f32, f32), u32)>;
fn controls(s: &Snapshot, ids: &BTreeMap<u32, u32>) -> Vec<(u32, Points)> {
    let tables = s.tables();
    let mut origin = BTreeMap::<u32, (f32, f32)>::new();
    let mut pending: Vec<_> = tables.roots.iter().map(|&r| (r, (0., 0.))).collect();
    while let Some((id, (px, py))) = pending.pop() {
        let item = s.item(id).expect("applied live node");
        let at = (px + item.node.x, py + item.node.y);
        origin.insert(id, at);
        pending.extend(item.children.iter().map(|&c| (c, at)));
    }
    let mut out = vec![];
    for item in &tables.items {
        let node = item.node.node;
        if !s.takes_input(node) {
            continue;
        }
        let (x, y) = origin[&node];
        let (w, h) = (item.node.width, item.node.height);
        let u = 1. / 64.;
        let xs = [x - u, x, x + u, x + w / 2., x + w - u, x + w, x + w + u];
        let ys = [y - u, y, y + u, y + h / 2., y + h - u, y + h, y + h + u];
        let points = xs
            .iter()
            .flat_map(|&px| ys.iter().map(move |&py| (px, py)))
            .map(|at| (at, hit(s, ids, at)))
            .collect();
        out.push((ids[&node], points));
    }
    out
}

fn hit(s: &Snapshot, ids: &BTreeMap<u32, u32>, (x, y): (f32, f32)) -> u32 {
    s.hit(x, y, &|_| (0., 0.))
        .map_or(0, |n| ids.get(&n).copied().unwrap_or(u32::MAX))
}

/// One frame of each subject, each numbered afresh.
pub fn classify(reference: &Tables, core: &Tables) -> (Class, String) {
    Frames::default().compare(reference, core)
}
