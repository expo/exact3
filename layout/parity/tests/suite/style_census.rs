use super::{Case, Outcome};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::{DefaultHasher, Hash, Hasher};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Feature {
    Clamp,
    Button,
    Alignment,
    Math,
}

impl Feature {
    fn refused(reason: &str) -> Option<Self> {
        match reason {
            "line-clamp" => Some(Self::Clamp),
            "button-content-layout" => Some(Self::Button),
            "justify-items-from-style"
            | "justify-self-from-style"
            | "alignment-keyword"
            | "grid-line"
            | "grid-fit-content-track" => Some(Self::Alignment),
            "calc" => Some(Self::Math),
            _ => None,
        }
    }
}

#[derive(Default)]
pub struct Uses {
    declarations: BTreeMap<Feature, BTreeSet<(String, String)>>,
    content: BTreeMap<Feature, BTreeSet<&'static str>>,
}

fn declaration(name: &str, value: &str) -> Vec<Feature> {
    let mut features = Vec::new();
    if matches!(name, "line-clamp" | "-webkit-line-clamp") && !matches!(value, "0" | "none") {
        features.push(Feature::Clamp);
    }
    if name.starts_with("grid-")
        || name.starts_with("place-")
        || matches!(name, "justify-items" | "justify-self")
        || (name.starts_with("align-") || name == "justify-content")
            && value.split_ascii_whitespace().any(|word| {
                matches!(
                    word,
                    "safe"
                        | "unsafe"
                        | "legacy"
                        | "self-start"
                        | "self-end"
                        | "first"
                        | "last"
                        | "left"
                        | "right"
                )
            })
    {
        features.push(Feature::Alignment);
    }
    if ["calc(", "min(", "max(", "clamp("]
        .iter()
        .any(|function| value.contains(function))
    {
        features.push(Feature::Math);
    }
    features
}

/// Reads the turns of one generated world. A node whose kind, declarations,
/// text, link and inherited features an earlier turn of the world showed adds
/// nothing to the world's union of uses, so it is not read again.
#[derive(Default)]
pub struct Reader {
    seen: HashMap<u64, BTreeSet<Feature>>,
}

impl Reader {
    pub fn read(&mut self, case: &Case, is_link: impl Fn(u32) -> bool) -> Uses {
        Uses::read_with(case, is_link, Some(&mut self.seen))
    }
}

impl Uses {
    pub fn read(case: &Case, is_link: impl Fn(u32) -> bool) -> Self {
        Self::read_with(case, is_link, None)
    }

    fn read_with(
        case: &Case,
        is_link: impl Fn(u32) -> bool,
        mut seen: Option<&mut HashMap<u64, BTreeSet<Feature>>>,
    ) -> Self {
        let mut uses = Self::default();
        let mut inside: BTreeMap<u32, BTreeSet<Feature>> = BTreeMap::new();
        for node in &case.nodes {
            let inherited = node
                .parent
                .and_then(|id| inside.get(&id))
                .cloned()
                .unwrap_or_default();
            let link = is_link(node.id);
            let signature = {
                let mut hasher = DefaultHasher::new();
                (
                    &node.kind,
                    &node.css,
                    node.text.is_empty(),
                    link,
                    &inherited,
                )
                    .hash(&mut hasher);
                hasher.finish()
            };
            if let Some(features) = seen.as_ref().and_then(|seen| seen.get(&signature)) {
                inside.insert(node.id, features.clone());
                continue;
            }
            let mut features = inherited.clone();
            let button = node.kind == "Pressable" && !link;
            if button {
                features.insert(Feature::Button);
                uses.declarations.entry(Feature::Button).or_default();
            }
            let rows: Vec<_> = node
                .css
                .split(';')
                .filter_map(|row| row.split_once(':'))
                .map(|(name, value)| (name.trim(), value.trim()))
                .collect();
            for &(name, value) in &rows {
                for feature in declaration(name, value) {
                    features.insert(feature);
                    uses.declarations
                        .entry(feature)
                        .or_default()
                        .insert((name.into(), value.into()));
                }
                if button {
                    uses.declarations
                        .entry(Feature::Button)
                        .or_default()
                        .insert((name.into(), value.into()));
                }
            }
            for &feature in &features {
                let content = uses.content.entry(feature).or_default();
                if inherited.contains(&feature) {
                    content.insert("descendant");
                }
                if !node.text.is_empty() {
                    content.insert("text");
                }
                if button {
                    content.insert("button");
                }
                if matches!(
                    node.kind.as_str(),
                    "Image" | "Svg" | "Canvas" | "Video" | "WebView"
                ) {
                    content.insert("replaced");
                }
                for row in &rows {
                    let key = match *row {
                        ("display", "flex" | "inline-flex") => "flex",
                        ("display", "grid" | "inline-grid") => "grid",
                        ("display", "inline-block") => "atomic inline",
                        ("float", value) if value != "none" => "float",
                        ("position", "absolute" | "fixed") => "positioned",
                        ("direction", "rtl") => "rtl",
                        _ => continue,
                    };
                    content.insert(key);
                }
            }
            if let Some(seen) = seen.as_mut() {
                seen.insert(signature, features.clone());
            }
            inside.insert(node.id, features);
        }
        uses
    }

    pub fn extend(&mut self, other: Self) {
        for (feature, declarations) in other.declarations {
            self.declarations
                .entry(feature)
                .or_default()
                .extend(declarations);
        }
        for (feature, content) in other.content {
            self.content.entry(feature).or_default().extend(content);
        }
    }

    fn checks(&self, outcome: &Outcome) -> bool {
        match outcome {
            Outcome::Unsupported(reason) => Feature::refused(reason)
                .is_none_or(|feature| self.declarations.contains_key(&feature)),
            _ => true,
        }
    }
}

#[derive(Default)]
pub struct Census {
    outcomes: BTreeMap<(Feature, &'static str, String), usize>,
    declarations: BTreeMap<(Feature, String, String), usize>,
    content: BTreeMap<(Feature, &'static str), usize>,
    overlap: BTreeMap<(Feature, Feature), usize>,
    wrong_reasons: Vec<String>,
}

impl Census {
    pub fn add(&mut self, id: &str, uses: &Uses, outcome: &Outcome) {
        if !uses.checks(outcome) {
            self.wrong_reasons
                .push(format!("{id}: {}", outcome.fields().1));
        }
        let (state, detail, _) = outcome.fields();
        let reason = if state == "unsupported" { detail } else { "-" };
        for (&feature, declarations) in &uses.declarations {
            *self
                .outcomes
                .entry((feature, state, reason.into()))
                .or_default() += 1;
            for (property, value) in declarations {
                *self
                    .declarations
                    .entry((feature, property.clone(), value.clone()))
                    .or_default() += 1;
            }
            for &content in uses.content.get(&feature).into_iter().flatten() {
                *self.content.entry((feature, content)).or_default() += 1;
            }
            for &other in uses.declarations.keys().filter(|&&other| other > feature) {
                *self.overlap.entry((feature, other)).or_default() += 1;
            }
        }
    }

    pub fn print(&self) {
        for ((feature, state, reason), count) in &self.outcomes {
            println!("style census\t{feature:?}\t{state}\t{reason}\t{count}");
        }
        for ((feature, name, value), count) in &self.declarations {
            println!("style declaration\t{feature:?}\t{name}\t{value}\t{count}");
        }
        for ((feature, content), count) in &self.content {
            println!("style content\t{feature:?}\t{content}\t{count}");
        }
        for ((first, second), count) in &self.overlap {
            println!("style overlap\t{first:?}\t{second:?}\t{count}");
        }
        assert!(
            self.wrong_reasons.is_empty(),
            "unexplained adapter refusals:\n{}",
            self.wrong_reasons.join("\n")
        );
    }
}

#[test]
fn census_refuses_a_wrong_reason_and_keeps_overlapping_demands() {
    let case = Case {
        nodes: vec![super::Node::view(
            1,
            None,
            "line-clamp:2;width:max(10px, 25%)".into(),
        )],
        ..Default::default()
    };
    let uses = Uses::read(&case, |_| false);
    assert!(uses.checks(&Outcome::unsupported("line-clamp")));
    assert!(uses.checks(&Outcome::unsupported("calc")));
    assert!(!uses.checks(&Outcome::unsupported("button-content-layout")));
    let mut census = Census::default();
    census.add("mixed", &uses, &Outcome::unsupported("line-clamp"));
    assert_eq!(census.overlap[&(Feature::Clamp, Feature::Math)], 1);
    assert_eq!(census.outcomes.len(), 2);
}
