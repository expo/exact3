//! A coordinate past the unit is admitted as summed only where the measured texts it
//! stacks are found in the two scenes, each within one unit, and their differences add
//! up to the coordinate's.
use super::super::coordinate::{self, UNIT};
use super::super::scene::Scene;
use serde_json::Value;
use std::collections::BTreeMap;

fn number(scene: &Scene, node: u32, field: &str) -> Option<f64> {
    scene.geometry.get(&(node, field.into()))?.as_f64()
}

fn children(scene: &Scene, node: u32) -> Vec<u32> {
    let list = scene.properties.get(&(node, "children".into()));
    let ids = list.and_then(Value::as_array).map(Vec::as_slice);
    let ids = ids.unwrap_or_default().iter().filter_map(Value::as_u64);
    ids.map(|id| u32::try_from(id).unwrap()).collect()
}

fn measured(scene: &Scene, node: u32) -> bool {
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

/// The measured texts a coordinate stacks: for a height, those the node holds; for a
/// y, those its earlier siblings hold. A width or an x stacks none.
fn stacked(scene: &Scene, node: u32, field: &str) -> Option<Vec<u32>> {
    let mut out = Vec::new();
    match field {
        "height" => texts(scene, node, &mut out),
        "y" => {
            let parents: BTreeMap<u32, u32> = scene
                .properties
                .keys()
                .filter(|(_, name)| name == "children")
                .flat_map(|&(p, _)| children(scene, p).into_iter().map(move |c| (c, p)))
                .collect();
            let siblings = children(scene, *parents.get(&node)?);
            for &earlier in siblings.iter().take_while(|&&s| s != node) {
                texts(scene, earlier, &mut out);
            }
        }
        _ => return None,
    }
    Some(out)
}

/// One summed coordinate, explained: the node, the field, the difference in units and
/// each stacked text's height on both sides.
#[derive(Debug)]
pub(super) struct Sum {
    pub node: u32,
    pub field: String,
    pub units: f64,
    pub values: [f64; 2],
    pub texts: Vec<(u32, f64, f64)>,
}

impl Sum {
    /// The ledger's words: the coordinate, its difference in units and its cause.
    pub fn detail(&self) -> String {
        let (node, field, units, n) = (self.node, &self.field, self.units, self.texts.len());
        let summed = coordinate::SUMMED;
        let [core, current] = self.values;
        format!("node {node} {field} {units:+.2} units over {n} measured texts (core {core:?}, current {current:?}){summed}")
    }
}

/// Every summed coordinate of the two scenes explained, or why one is not.
pub(super) fn explain(core: &Scene, interim: &Scene) -> Result<Vec<Sum>, String> {
    let measured = core.measured() as f64;
    let mut sums = Vec::new();
    for ((node, field), a) in &core.geometry {
        let (Some(a), Some(b)) = (a.as_f64(), number(interim, *node, field)) else {
            continue;
        };
        let class = coordinate::coordinate(a, b);
        let on_grid = (a / UNIT).fract() == 0.;
        if class != coordinate::Class::Differs || !on_grid || (a - b).abs() > UNIT * measured {
            continue;
        }
        let at = format!("node {node} {field}: core {a:?}, interim {b:?}");
        let Some(stack) = stacked(core, *node, field) else {
            return Err(format!("{at}: a {field} stacks no measured text"));
        };
        if stack.is_empty() {
            return Err(format!("{at}: no measured text is stacked there"));
        }
        let mut texts = Vec::new();
        for text in stack {
            let (Some(c), Some(i)) = (
                number(core, text, "height"),
                number(interim, text, "height"),
            ) else {
                return Err(format!("{at}: text node {text} has no height on one side"));
            };
            if coordinate::coordinate(c, i) == coordinate::Class::Differs {
                return Err(format!(
                    "{at}: text node {text} height: core {c:?}, interim {i:?}, past the unit"
                ));
            }
            texts.push((text, c, i));
        }
        // The current engine sums its column in binary32: allow its rounding of each sum.
        let summed: f64 = texts.iter().map(|(_, c, i)| c - i).sum();
        let rounding = (texts.len() + 1) as f64 * f64::from(f32::EPSILON) * b.abs().max(1.);
        if ((a - b) - summed).abs() > rounding {
            return Err(format!(
                "{at}: {:.3} units, its {} measured texts sum to {:.3}",
                (a - b) / UNIT,
                texts.len(),
                summed / UNIT
            ));
        }
        sums.push(Sum {
            node: *node,
            field: field.clone(),
            units: (a - b) / UNIT,
            values: [a, b],
            texts,
        });
    }
    Ok(sums)
}

/// Ten one-line texts in a column, with each text's height and the column's on each side.
#[cfg(test)]
fn column(texts: (f64, f64), core_column: f64, interim_column: f64) -> (Scene, Scene) {
    let scene = |text: f64, column: f64| {
        let mut scene = Scene {
            count: 11,
            geometry: Default::default(),
            properties: Default::default(),
        };
        let ids: Vec<u32> = (2..12).collect();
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
    assert_eq!(height.texts.len(), 10);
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
