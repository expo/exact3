use super::{Case, Outcome};
use std::collections::{BTreeMap, BTreeSet};

const FIELDS: [&str; 8] = [
    "x",
    "y",
    "width",
    "height",
    "content-width",
    "content-height",
    "line-x",
    "line-y",
];

fn declarations(css: &str) -> impl Iterator<Item = (&str, &str)> {
    css.split(';')
        .filter_map(|row| row.split_once(':'))
        .map(|(property, value)| (property.trim(), value.trim()))
}

fn establishes_columns(css: &str) -> bool {
    declarations(css).any(|(property, value)| {
        matches!(property, "columns" | "column-count" | "column-width")
            && !matches!(value, "auto" | "auto auto" | "0")
    }) && !declarations(css).any(|(property, value)| {
        property == "display" && !matches!(value, "block" | "inline-block" | "flow-root")
    })
}

#[derive(Default)]
pub struct Uses {
    active: bool,
    properties: BTreeSet<(String, String)>,
    content: BTreeSet<&'static str>,
    fields: [usize; 8],
}

impl Uses {
    pub fn read(case: &Case) -> Self {
        let mut uses = Self::default();
        let mut inside = BTreeSet::new();
        for node in &case.nodes {
            let nested = node.parent.is_some_and(|id| inside.contains(&id));
            let multicol = establishes_columns(&node.css);
            if !nested && !multicol {
                continue;
            }
            uses.active = true;
            inside.insert(node.id);
            if nested {
                uses.content.insert("descendant");
            }
            if nested && multicol {
                uses.content.insert("nested columns");
            }
            if !node.text.is_empty() {
                uses.content.insert("text");
            }
            match node.kind.as_str() {
                "Image" | "Svg" | "Canvas" | "Video" | "WebView" => {
                    uses.content.insert("replaced");
                }
                "ScrollView" => {
                    uses.content.insert("scroller");
                }
                _ => (),
            }
            let mut block = nested;
            for (property, value) in declarations(&node.css) {
                if matches!(
                    property,
                    "columns"
                        | "column-count"
                        | "column-width"
                        | "column-gap"
                        | "column-fill"
                        | "column-span"
                        | "break-before"
                        | "break-after"
                        | "break-inside"
                        | "orphans"
                        | "widows"
                        | "box-decoration-break"
                ) || property.starts_with("column-rule")
                {
                    uses.properties.insert((property.into(), value.into()));
                }
                match (property, value) {
                    ("display", "flex" | "inline-flex") => {
                        uses.content.insert("flex");
                        block = false;
                    }
                    ("display", "grid" | "inline-grid") => {
                        uses.content.insert("grid");
                        block = false;
                    }
                    ("display", "none" | "contents" | "inline") => block = false,
                    ("float", value) if value != "none" => {
                        uses.content.insert("float");
                    }
                    ("position", value) if value != "static" => {
                        uses.content.insert("positioned");
                    }
                    ("overflow" | "overflow-x" | "overflow-y", "hidden" | "scroll" | "auto") => {
                        uses.content.insert("scroller");
                    }
                    _ => (),
                }
            }
            if block {
                uses.content.insert("block");
            }
        }
        if uses.active {
            for (_, values) in &case.expected {
                for (count, value) in uses.fields.iter_mut().zip(values) {
                    *count += usize::from(value.is_some());
                }
            }
        }
        uses
    }

    /// The capture has separate fields for rectangle lists, scroll extents
    /// and line starts. Count its browser observations before any source
    /// assertion substitutes a different expectation.
    pub fn observe_capture(&mut self, row: &str) {
        let fields = row.split('\t').skip(3).take(3);
        for ((start, end), field) in [(0, 4), (4, 6), (6, 8)].into_iter().zip(fields) {
            if field == "-" {
                continue;
            }
            let separator = if start == 6 { ':' } else { '=' };
            for item in field.split_whitespace() {
                let (_, values) = item.split_once(separator).unwrap();
                for rect in values.split(['/', ';']) {
                    assert_eq!(rect.split(',').count(), end - start);
                    self.fields[start..end].iter_mut().for_each(|n| *n += 1);
                }
            }
        }
    }

    pub fn extend(&mut self, other: Self) {
        self.active |= other.active;
        self.properties.extend(other.properties);
        self.content.extend(other.content);
    }
}

pub fn precision(detail: &str) -> (&str, &'static str) {
    let Some((head, pair)) = detail.split_once(" expected ") else {
        return (
            detail.split_whitespace().next().unwrap_or(""),
            "non-numeric",
        );
    };
    let field = head.split_once(' ').map_or(head, |(_, field)| field);
    let Some((expected, actual)) = pair.split_once(" got ") else {
        return (field, "non-numeric");
    };
    let (Ok(expected), Ok(actual)) = (expected.parse::<f64>(), actual.parse::<f64>()) else {
        return (field, "non-numeric");
    };
    let class = if (expected - actual).abs() > 1. / 64. {
        "over one unit"
    } else {
        match ((expected * 64.).fract() != 0., (actual * 64.).fract() != 0.) {
            (true, false) => "reference off grid",
            (false, true) => "solver off grid",
            (true, true) => "both off grid",
            (false, false) => "both on grid",
        }
    };
    (field, class)
}

#[derive(Default)]
pub struct Census {
    classes: BTreeMap<(&'static str, &'static str), usize>,
    properties: BTreeMap<(&'static str, String, String), usize>,
    content: BTreeMap<(&'static str, &'static str), usize>,
    fields: BTreeMap<&'static str, [usize; 8]>,
    differences: BTreeMap<(&'static str, String, &'static str), usize>,
    column_context: BTreeMap<(String, &'static str), usize>,
}

impl Census {
    pub fn add(&mut self, source: &'static str, uses: &Uses, outcome: &Outcome, in_columns: bool) {
        let difference = if let Outcome::Differs(detail) = outcome {
            let detail = if detail.starts_with("turn ") {
                detail.splitn(3, ' ').nth(2).unwrap()
            } else {
                detail
            };
            Some(precision(detail))
        } else {
            None
        };
        if let Some((field, class)) = difference.filter(|_| in_columns) {
            *self
                .column_context
                .entry((field.into(), class))
                .or_default() += 1;
        }
        if !uses.active {
            return;
        }
        let class = match outcome {
            Outcome::Matched => "matched",
            Outcome::Differs(_) => "differs",
            Outcome::Unsupported(_) => "unsupported",
            Outcome::Partial(_) => "partial",
            Outcome::Derived(_) => "derived",
            Outcome::Unit(_) => "unit",
            Outcome::Departs(_) => "departs",
        };
        *self.classes.entry((source, class)).or_default() += 1;
        for (property, value) in &uses.properties {
            *self
                .properties
                .entry((source, property.clone(), value.clone()))
                .or_default() += 1;
        }
        for &content in &uses.content {
            *self.content.entry((source, content)).or_default() += 1;
        }
        for (total, count) in self
            .fields
            .entry(source)
            .or_default()
            .iter_mut()
            .zip(uses.fields)
        {
            *total += count;
        }
        if let Some((field, class)) = difference {
            *self
                .differences
                .entry((source, field.into(), class))
                .or_default() += 1;
        }
    }

    pub fn print(&self) {
        for ((source, class), count) in &self.classes {
            println!("multicol class\t{source}\t{class}\t{count}");
        }
        for ((source, property, value), count) in &self.properties {
            println!("multicol property\t{source}\t{property}\t{value}\t{count}");
        }
        for ((source, content), count) in &self.content {
            println!("multicol content\t{source}\t{content}\t{count}");
        }
        for (source, fields) in &self.fields {
            if *source != "generated" {
                for (field, count) in FIELDS.into_iter().zip(fields) {
                    println!("multicol field\t{source}\t{field}\t{count}");
                }
            }
        }
        for ((source, field, class), count) in &self.differences {
            println!("multicol difference\t{source}\t{field}\t{class}\t{count}");
        }
        for ((field, class), count) in &self.column_context {
            println!("multicol context difference\t{field}\t{class}\t{count}");
        }
    }
}

#[test]
fn column_census_distinguishes_reference_precision_from_solver_precision() {
    assert_eq!(
        precision("#1 y expected 76.79999542236328 got 76.796875"),
        ("y", "reference off grid")
    );
    assert_eq!(
        precision("#1 y expected 76.796875 got 76.79999542236328"),
        ("y", "solver off grid")
    );
    assert_eq!(
        precision("#1 width expected 76.79999542236328 got 76.78125"),
        ("width", "over one unit")
    );
    assert_eq!(
        precision("#1 width expected 1 got 1.015625"),
        ("width", "both on grid")
    );
}
