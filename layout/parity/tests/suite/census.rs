use super::Outcome;
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
};

#[derive(Default)]
pub struct Census<'a> {
    clusters: BTreeMap<(&'static str, String, String), (usize, &'a str)>,
    missing: BTreeMap<&'static str, (usize, usize)>,
}

fn without_turn(detail: &str) -> &str {
    detail
        .strip_prefix("turn ")
        .map_or(detail, |turn| turn.split_once(' ').expect("turn detail").1)
}

fn node_detail(detail: &str) -> &str {
    let (id, rest) = detail.split_once(' ').expect("node diagnostic");
    assert!(
        id.strip_prefix('#')
            .is_some_and(|id| id.parse::<u32>().is_ok()),
        "{detail}"
    );
    rest
}

fn differing_field(detail: &str) -> &str {
    if detail.starts_with('#') {
        let field = node_detail(detail);
        return field
            .split_once(" expected ")
            .map_or(field, |(field, _)| field);
    }
    detail.split_once(' ').map_or(detail, |(kind, _)| kind)
}

fn missing_fields(field: &str) -> &[&'static str] {
    match field {
        "(all edges)" => &["x", "y", "width", "height"],
        "x" => &["x"],
        "y" => &["y"],
        "width" => &["width"],
        "height" => &["height"],
        "scrollport" => &[
            "scrollport x",
            "scrollport y",
            "scrollport width",
            "scrollport height",
        ],
        "content-width" => &["content-width"],
        "content-height" => &["content-height"],
        "scroll width" => &["scroll width"],
        "scroll height" => &["scroll height"],
        "anonymous item (all edges)" => &["item x", "item y", "item width", "item height"],
        _ => panic!("unknown unrecorded geometry {field}"),
    }
}

impl<'a> Census<'a> {
    pub fn add(&mut self, context: String, outcome: &Outcome, id: &'a str) {
        let (state, field) = match outcome {
            Outcome::Differs(detail) => ("differs", differing_field(without_turn(detail))),
            Outcome::Unit(detail) => ("unit", differing_field(without_turn(detail))),
            Outcome::Partial(detail) => {
                let (_, unrecorded) = detail
                    .split_once("; unrecorded ")
                    .expect("partial geometry diagnostic");
                let mut fields = unrecorded.split(", ").map(node_detail);
                let first = fields.next().expect("partial geometry omits a field");
                let mut in_case = BTreeSet::new();
                for field in std::iter::once(first)
                    .chain(fields)
                    .flat_map(missing_fields)
                {
                    self.missing.entry(field).or_default().1 += 1;
                    in_case.insert(field);
                }
                for field in in_case {
                    self.missing.entry(field).or_default().0 += 1;
                }
                ("partial", first)
            }
            Outcome::Matched
            | Outcome::Unsupported(_)
            | Outcome::Derived(_)
            | Outcome::Recording(_)
            | Outcome::Departs(_) => return,
        };
        let field = match outcome {
            Outcome::Differs(detail) => {
                let (_, class) = super::column_census::precision(without_turn(detail));
                format!("{field} / {class}")
            }
            _ => field.to_owned(),
        };
        self.clusters
            .entry((state, context, field))
            .or_insert((0, id))
            .0 += 1;
    }

    pub fn print(&self) {
        let mut clusters: Vec<_> = self.clusters.iter().collect();
        clusters.sort_unstable_by_key(|(key, (count, _))| (Reverse(*count), *key));
        for ((state, context, field), (count, id)) in clusters {
            println!("cluster\t{state}\t{context}\t{field}\t{count}\t{id}");
        }
        for (field, (cases, slots)) in &self.missing {
            println!("unrecorded\t{field}\t{cases}\t{slots}");
        }
    }
}
