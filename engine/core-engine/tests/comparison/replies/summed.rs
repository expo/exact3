//! A coordinate past the unit is admitted as summed only where the measured texts it
//! stacks are found in the two scenes, each within one unit, and their differences add
//! up to the coordinate's.
use super::super::classify::Observation;
use super::super::coordinate::{self, UNIT};
use super::super::scene::Scene;
use super::named;
use serde_json::Value;
use std::collections::{btree_map::Entry, BTreeMap};

pub(super) fn number(scene: &Scene, node: u32, field: &str) -> Option<f64> {
    scene.geometry.get(&(node, field.into()))?.as_f64()
}

pub(super) fn children(scene: &Scene, node: u32) -> Vec<u32> {
    let list = scene.properties.get(&(node, "children".into()));
    let ids = list.and_then(Value::as_array).map(Vec::as_slice);
    let ids = ids.unwrap_or_default().iter().filter_map(Value::as_u64);
    ids.map(|id| u32::try_from(id).unwrap()).collect()
}

pub(super) fn measured(scene: &Scene, node: u32) -> bool {
    let kind = scene.properties.get(&(node, "kind".into()));
    kind.is_some_and(|kind| *kind != 0)
}

/// The measured nodes at or under `node`, in order. A measured node is counted once:
/// a caption inside its button is part of the button's measured size.
fn texts(scene: &Scene, node: u32, out: &mut Vec<u32>) {
    if measured(scene, node) {
        out.push(node);
        return;
    }
    for child in children(scene, node) {
        texts(scene, child, out);
    }
}

/// The measured texts one place stacks: how many, what the heights the two scenes give
/// them differ by, summed in order, and why the first that explains nothing does not.
#[derive(Clone, Debug, Default)]
struct Stack {
    texts: usize,
    summed: f64,
    refused: Option<String>,
}

/// What the coordinates of two scenes stack. A coordinate's texts are, for a height, those
/// the node holds; for a y, those its earlier siblings hold. A width or an x stacks none.
struct Stacks<'a> {
    scenes: [&'a Scene; 2],
    parents: BTreeMap<u32, u32>,
    /// The stack above each child of a parent, for each parent asked.
    above: BTreeMap<u32, BTreeMap<u32, Stack>>,
}

impl<'a> Stacks<'a> {
    fn new(core: &'a Scene, interim: &'a Scene) -> Self {
        let lists = (core.properties.keys()).filter(|(_, name)| name == "children");
        let parents = lists
            .flat_map(|&(p, _)| children(core, p).into_iter().map(move |c| (c, p)))
            .collect();
        Self {
            scenes: [core, interim],
            parents,
            above: BTreeMap::new(),
        }
    }

    /// The parent in whose column a coordinate places a node: that of a y.
    fn column(&self, node: u32, field: &str) -> Option<u32> {
        self.parents.get(&node).copied().filter(|_| field == "y")
    }

    /// The current engine's place of a node in the window: the binary32 sum of the y's it
    /// publishes from the root to the node.
    fn window(&self, node: u32) -> f32 {
        let chain = std::iter::successors(Some(node), |at| self.parents.get(at).copied());
        let chain: Vec<u32> = chain.collect();
        let y = |node: &u32| number(self.scenes[1], *node, "y").unwrap_or(f64::NAN) as f32;
        chain.iter().rev().map(y).fold(0., |window, y| window + y)
    }

    /// Stack the measured texts at or under `node`.
    fn stack(&self, node: u32, on: &mut Stack) {
        let [core, interim] = self.scenes;
        let mut held = Vec::new();
        texts(core, node, &mut held);
        for text in held {
            let heights = (
                number(core, text, "height"),
                number(interim, text, "height"),
            );
            let refused = match heights {
                (Some(c), Some(i)) => {
                    on.texts += 1;
                    on.summed += c - i;
                    (coordinate::coordinate(c, i) == coordinate::Class::Differs).then(|| {
                        format!("text node {text} height: core {c:?}, interim {i:?}, past the unit")
                    })
                }
                _ => Some(format!("text node {text} has no height on one side")),
            };
            on.refused = on.refused.take().or(refused);
        }
    }

    fn of(&mut self, node: u32, field: &str) -> Option<Stack> {
        if field == "height" {
            let mut stack = Stack::default();
            self.stack(node, &mut stack);
            return Some(stack);
        }
        let parent = self.column(node, field)?;
        if !self.above.contains_key(&parent) {
            let (mut above, mut stack) = (BTreeMap::new(), Stack::default());
            for child in children(self.scenes[0], parent) {
                above.insert(child, stack.clone());
                self.stack(child, &mut stack);
            }
            self.above.insert(parent, above);
        }
        self.above[&parent].get(&node).cloned()
    }

    /// The coordinates past the unit, in the order the scenes are compared: each node and
    /// field with its two values, where the core's is on the grid and the two are within
    /// a unit for each measured text.
    fn past(&self) -> Vec<(u32, &'a str, [f64; 2])> {
        let [core, interim] = self.scenes;
        let measured = core.measured() as f64;
        let mut past = Vec::new();
        for ((node, field), a) in &core.geometry {
            let (Some(a), Some(b)) = (a.as_f64(), number(interim, *node, field)) else {
                continue;
            };
            let class = coordinate::coordinate(a, b);
            let on_grid = (a / UNIT).fract() == 0.;
            if class == coordinate::Class::Differs && on_grid && (a - b).abs() <= UNIT * measured {
                past.push((*node, field.as_str(), [a, b]));
            }
        }
        past
    }

    /// One such coordinate, explained by the texts it stacks, or why they do not.
    fn sum(&mut self, node: u32, field: &str, [a, b]: [f64; 2]) -> Result<Sum, String> {
        let at = format!("node {node} {field}: core {a:?}, interim {b:?}");
        let Some(stack) = self.of(node, field) else {
            return Err(format!("{at}: a {field} stacks no measured text"));
        };
        if let Some(refused) = stack.refused {
            return Err(format!("{at}: {refused}"));
        }
        if stack.texts == 0 {
            return Err(format!("{at}: no measured text is stacked there"));
        }
        // The current engine sums its column in binary32 and each addition rounds: over n
        // texts in a column of b points that is allowed (n + 1) · 2⁻²³ · b points, which
        // is 64 (n + 1) 2⁻²³ b units and passes one unit at 82 one-line texts of the
        // 16-point body. A unit that no text explains is not rounding: what the texts
        // leave over stays under half a unit whatever the column's length.
        let rounding = (stack.texts + 1) as f64 * f64::from(f32::EPSILON) * b.abs().max(1.);
        let left = ((a - b) - stack.summed).abs();
        if left > rounding || left >= UNIT / 2. {
            return Err(format!(
                "{at}: {:.3} units, its {} measured texts sum to {:.3}",
                (a - b) / UNIT,
                stack.texts,
                stack.summed / UNIT
            ));
        }
        Ok(Sum {
            node,
            field: field.into(),
            units: (a - b) / UNIT,
            values: [a, b],
            texts: stack.texts,
        })
    }
}

/// One summed coordinate, explained: the node, the field, the difference in units, the two
/// values and how many texts it stacks.
#[derive(Debug)]
pub(super) struct Sum {
    pub node: u32,
    pub field: String,
    pub units: f64,
    pub values: [f64; 2],
    pub texts: usize,
}

impl Sum {
    /// The ledger's words: the coordinate, its difference in units and its cause.
    pub fn detail(&self) -> String {
        let (node, field, units, n) = (self.node, &self.field, self.units, self.texts);
        let summed = coordinate::SUMMED;
        let [core, current] = self.values;
        format!("node {node} {field} {units:+.2} units over {n} measured texts (core {core:?}, current {current:?}){summed}")
    }
}

/// Every summed coordinate of the two scenes explained, or why one is not.
pub(super) fn explain(core: &Scene, interim: &Scene) -> Result<Vec<Sum>, String> {
    let mut stacks = Stacks::new(core, interim);
    let past = stacks.past().into_iter();
    past.map(|(node, field, values)| stacks.sum(node, field, values))
        .collect()
}

/// A coordinate past the unit, explained: by the texts it stacks, or as a row's place in a
/// column that drifts.
#[derive(Debug)]
pub(super) enum Explained {
    Sum(Sum),
    Row(named::Row),
    Widths { node: u32, values: [f64; 2] },
}

/// At the start of the third equal-width button, check both preceding widths and
/// their positions. The two widths may add to an offset past one layout unit.
fn preceding_widths(scenes: [&Scene; 2], parent: u32, node: u32) -> Option<()> {
    let read = |scene: &Scene| {
        let [first, second, last] = children(scene, parent).try_into().ok()?;
        let kind = exact_scene::Kind::Button as u64;
        if last != node
            || ![first, second, last].into_iter().all(|id| {
                scene
                    .properties
                    .get(&(id, "kind".into()))
                    .and_then(Value::as_u64)
                    == Some(kind)
            })
        {
            return None;
        }
        let coordinate = |id, field| number(scene, id, field).map(|n| n as f32);
        let a = coordinate(first, "width")?;
        let b = coordinate(second, "width")?;
        (a == b
            && coordinate(first, "x")? == 0.
            && coordinate(second, "x")? == a
            && coordinate(last, "x")? == a + b)
            .then_some([a, b])
    };
    let [a, b] = scenes.map(read);
    let (a, b) = (a?, b?);
    a.into_iter()
        .zip(b)
        .all(|(a, b)| (a - b).abs() <= UNIT as f32)
        .then_some(())
}

pub(super) fn explain_tab_widths(core: &Scene, interim: &Scene) -> Result<Vec<Explained>, String> {
    let mut stacks = Stacks::new(core, interim);
    stacks
        .past()
        .into_iter()
        .map(|(node, field, values)| {
            if field == "x"
                && stacks
                    .parents
                    .get(&node)
                    .is_some_and(|&parent| preceding_widths(stacks.scenes, parent, node).is_some())
            {
                Ok(Explained::Widths { node, values })
            } else {
                stacks.sum(node, field, values).map(Explained::Sum)
            }
        })
        .collect()
}

#[test]
fn a_tab_boundary_must_equal_both_of_its_preceding_widths() {
    let scene = |width: f32| {
        let mut scene = Scene {
            count: 4,
            geometry: Default::default(),
            properties: Default::default(),
        };
        scene
            .properties
            .insert((1, "children".into()), vec![2_u32, 3, 4].into());
        for (i, node) in (2..=4).enumerate() {
            scene.properties.insert(
                (node, "kind".into()),
                (exact_scene::Kind::Button as u32).into(),
            );
            scene
                .geometry
                .insert((node, "width".into()), f64::from(width).into());
            scene
                .geometry
                .insert((node, "x".into()), f64::from(i as f32 * width).into());
        }
        scene
    };
    let mut core = scene(158.390625);
    let interim = scene(158.400009);
    assert!(matches!(
        explain_tab_widths(&core, &interim).unwrap().as_slice(),
        [Explained::Widths { node: 4, .. }]
    ));
    core.geometry.insert((4, "x".into()), 316.765625.into());
    assert!(explain_tab_widths(&core, &interim)
        .unwrap_err()
        .contains("node 4 x"));
}

/// The same, for a plan whose awaited row is the column drift. A coordinate its texts do
/// not sum to is a row's place in a column that drifts, or is explained by nothing. Of a
/// column that drifts every row stands in each engine where that engine's own arithmetic
/// puts it (`named::Column`), a row whose texts do sum to its place with the others.
pub(super) fn explain_drift(
    core: &Observation,
    interim: &Observation,
) -> Result<Vec<Explained>, String> {
    let mut stacks = Stacks::new(&core.scene, &interim.scene);
    let past = stacks.past();
    let mut columns = BTreeMap::new();
    let mut sums = Vec::new();
    for (node, field, values) in past {
        let parent = stacks.column(node, field);
        let sum = stacks.sum(node, field, values);
        if let Err(reason) = &sum {
            let refused = |why: String| format!("{reason}; and not {}: {why}", named::DRIFT);
            let parent = parent.ok_or_else(|| refused(format!("a {field} is no row's place")))?;
            if let Entry::Vacant(column) = columns.entry(parent) {
                let rows = children(&core.scene, parent);
                let origin = stacks.window(parent);
                let read = named::Column::read(core, interim, &rows, origin);
                column.insert(read.map_err(refused)?);
            }
        }
        sums.push((node, parent, sum));
    }
    let explained = sums.into_iter().map(|(node, parent, sum)| {
        match parent.and_then(|parent| columns.get(&parent)) {
            Some(column) => Ok(Explained::Row(column.row(node, sum.is_err()))),
            None => sum.map(Explained::Sum),
        }
    });
    explained.collect()
}

/// Ten one-line texts in a column, with each text's height and the column's on each side.
#[cfg(test)]
fn column(texts: (f64, f64), core_column: f64, interim_column: f64) -> (Scene, Scene) {
    column_of(10, texts, core_column, interim_column)
}

/// The same column of `rows` texts.
#[cfg(test)]
fn column_of(
    rows: u32,
    texts: (f64, f64),
    core_column: f64,
    interim_column: f64,
) -> (Scene, Scene) {
    let scene = |text: f64, column: f64| {
        let mut scene = Scene {
            count: rows as usize + 1,
            geometry: Default::default(),
            properties: Default::default(),
        };
        let ids: Vec<u32> = (2..rows + 2).collect();
        scene.properties.insert((1, "kind".into()), 0.into());
        scene
            .properties
            .insert((1, "children".into()), ids.clone().into());
        scene.geometry.insert((1, "height".into()), column.into());
        for (row, id) in ids.into_iter().enumerate() {
            scene.properties.insert((id, "kind".into()), 1.into());
            scene.geometry.insert((id, "height".into()), text.into());
            scene
                .geometry
                .insert((id, "y".into()), (row as f64 * text).into());
        }
        scene
    };
    (scene(texts.0, core_column), scene(texts.1, interim_column))
}

#[test]
fn a_summed_coordinate_needs_its_texts_to_sum_to_it() {
    // Each text is 19.2 points in the current engine, brought up to the grid in the core.
    let texts = (19.203125, f64::from(19.2f32));
    let interim_column = f64::from((0..10).fold(0f32, |sum, _| sum + 19.2));
    let (core, interim) = column(texts, 192.03125, interim_column);
    let sums = explain(&core, &interim).unwrap();
    let height = sums
        .iter()
        .find(|s| (s.node, s.field.as_str()) == (1, "height"));
    let height = height.unwrap();
    assert_eq!(height.texts, 10);
    assert!(height
        .detail()
        .starts_with("node 1 height +2.00 units over 10"));
    // The same column two units taller with texts the engines agree on is a defect of
    // the column, not of its texts.
    let (core, interim) = column((19.203125, 19.203125), 192.0625, 192.03125);
    let refused = explain(&core, &interim).unwrap_err();
    assert!(refused.contains("sum to 0.000"), "{refused}");
    // A column whose texts each stand a unit off but whose height is one unit more than
    // their sum.
    let (core, interim) = column(texts, 192.046875, interim_column);
    let refused = explain(&core, &interim).unwrap_err();
    assert!(
        refused.contains("its 10 measured texts sum to 2.000"),
        "{refused}"
    );
}

/// A column long enough that its allowance for rounding passes a unit keeps no unit that
/// its texts do not sum to.
#[test]
fn a_long_column_is_lent_no_unit_for_rounding() {
    // 128 texts of 10.15 points in the current engine, each brought up to the grid in the
    // core: 1,300 points, where 129 roundings of binary32 are allowed 1.28 units.
    let texts = (10.15625, f64::from(10.15f32));
    let interim_column = f64::from((0..128).fold(0f32, |sum, _| sum + 10.15));
    let (core, interim) = column_of(128, texts, 1300., interim_column);
    let sums = explain(&core, &interim).unwrap();
    let height = sums.iter().find(|s| s.field == "height").unwrap();
    assert!(
        height.detail().starts_with("node 1 height +51."),
        "{}",
        height.detail()
    );
    assert_eq!(height.texts, 128);
    // The same column one unit taller, which its texts do not sum to.
    let (core, interim) = column_of(128, texts, 1300.015625, interim_column);
    let refused = explain(&core, &interim).unwrap_err();
    assert!(
        refused.contains("its 128 measured texts sum to 51."),
        "{refused}"
    );
}
