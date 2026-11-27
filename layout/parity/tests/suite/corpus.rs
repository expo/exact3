use super::*;
use serde::Deserialize;
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy)]
pub enum Variant {
    Original,
    Static,
    Ratio(u32),
    MinContent,
}

pub enum Input {
    Rust(String),
    Fixture(String, Variant),
    Generated(&'static str, u64, usize, bool),
}
pub struct Entry {
    pub file: String,
    pub id: String,
    pub input: Input,
}

fn files(dir: &Path, extension: &str) -> Vec<PathBuf> {
    let mut paths: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|p| p.unwrap().path())
        .filter(|p| {
            p.extension().is_some_and(|ext| ext == extension)
                && p.file_stem()
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .starts_with("browser_")
        })
        .collect();
    paths.sort();
    paths
}

fn source_matches(port: &str, source: &[u8]) -> bool {
    let expected = port
        .lines()
        .next()
        .and_then(|line| line.strip_prefix("# source-fnv1a "));
    let mut digest = Digest::new();
    digest.add(source);
    expected == Some(format!("{:016x}", digest.0).as_str())
}

/// A source edit requires checking the affected port against its assertions again.
pub fn verify_port_sources() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let sources = root.join("../../kernel/tests/it");
    let mut changed = Vec::new();
    for path in files(&root.join("cases"), "cases") {
        let source = sources.join(path.file_name().unwrap()).with_extension("rs");
        let port = fs::read_to_string(&path).unwrap();
        if !source_matches(&port, &fs::read(&source).unwrap()) {
            changed.push(source.file_name().unwrap().to_string_lossy().into_owned());
        }
        if source.ends_with("browser_flex.rs") {
            verify_anonymous_ports(&port);
        }
    }
    assert!(
        changed.is_empty(),
        "verify port assertions and update the source fingerprint for {changed:?}"
    );
}

#[test]
fn port_guard_refuses_a_changed_source_assertion() {
    let port = include_str!("../../cases/browser_flex.cases");
    let source = include_str!("../../../../kernel/tests/it/browser_flex.rs");
    assert!(source_matches(port, source.as_bytes()));
    let rectangle = "(25.0, 32.0, 50.0, 36.0)";
    assert_eq!(source.matches(rectangle).count(), 1);
    let changed = source.replace(rectangle, "(26.0, 32.0, 50.0, 36.0)");
    assert!(!source_matches(port, changed.as_bytes()));
}

fn anonymous_assertions_match(id: &str, case: &Case) -> bool {
    let (group, name) = id.split_once('/').unwrap();
    // Source rectangles have four components, line origins one, and each
    // content extent two. The clipping test asserts the rectangle only once.
    let expected = match group {
        "18" => 5,
        "51" => 3,
        "104" if name.contains("grid-template-columns:50px") => 6,
        "104" => 2,
        "173" => 4,
        _ => return true,
    };
    let observed = case
        .expected
        .iter()
        .flat_map(|(_, edges)| edges)
        .flatten()
        .count()
        + case
            .anonymous
            .values()
            .map(|a| 4 * usize::from(a.item.is_some()) + usize::from(a.line_y.is_some()))
            .sum::<usize>();
    observed == expected
}

fn verify_anonymous_ports(ports: &str) {
    let mut groups = BTreeMap::new();
    for line in ports.lines().filter(|line| !line.starts_with('#')) {
        let Id(id, _, _, _, _) = serde_json::from_str(line).unwrap();
        let (group, _) = id.split_once('/').unwrap();
        if matches!(group, "18" | "51" | "104" | "173") {
            assert!(
                anonymous_assertions_match(&id, &rust_case(line)),
                "{id}: incomplete port assertions"
            );
            *groups.entry(group.to_owned()).or_insert(0) += 1;
        }
    }
    assert_eq!(
        groups,
        BTreeMap::from([
            ("18".into(), 5),
            ("51".into(), 8),
            ("104".into(), 6),
            ("173".into(), 2)
        ])
    );
}

#[test]
fn anonymous_ports_refuse_omitted_geometry() {
    let ports = include_str!("../../cases/browser_flex.cases");
    verify_anonymous_ports(ports);
    let line = ports
        .lines()
        .find(|line| line.starts_with("[\"104/display:grid;grid-template-columns:50px"))
        .unwrap();
    let Id(id, _, _, _, _) = serde_json::from_str(line).unwrap();
    let mut omitted = rust_case(line);
    omitted.anonymous.clear();
    assert!(!anonymous_assertions_match(&id, &omitted));
}

pub fn inventory() -> Vec<Entry> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut entries = Vec::new();
    for path in files(&root.join("cases"), "cases") {
        let file = format!("{}.rs", path.file_stem().unwrap().to_str().unwrap());
        for line in fs::read_to_string(path)
            .unwrap()
            .lines()
            .filter(|l| !l.starts_with('#'))
        {
            let Id(id, _, _, _, _options) = serde_json::from_str(line).unwrap();
            entries.push(Entry {
                id: format!("{file}/{id}"),
                file: file.clone(),
                input: Input::Rust(line.into()),
            });
        }
    }
    for path in files(&root.join("../../kernel/tests/it/fixtures"), "tsv") {
        let file = path.file_name().unwrap().to_str().unwrap().to_owned();
        for line in fs::read_to_string(path).unwrap().lines() {
            let mut fields = line.split('\t');
            let name = fields.next().unwrap();
            let root = fields.next().unwrap();
            let mut add = |suffix: &str, variant| {
                entries.push(Entry {
                    id: format!("{file}/{name}{suffix}"),
                    file: file.clone(),
                    input: Input::Fixture(line.to_string(), variant),
                })
            };
            add("", Variant::Original);
            if file == "browser_containing_block.tsv" && !root.contains("position:") {
                add(" [static root]", Variant::Static);
            }
            if file == "browser_position.tsv" {
                if name.starts_with("Chrome 151 ratio definite cross ")
                    || name.starts_with("Chrome 151 ratio root overflow ")
                {
                    add(" [50x600]", Variant::Ratio(600));
                    add(" [50x1000]", Variant::Ratio(1000));
                }
                if name.starts_with("Chrome 151 wrapping content bases") {
                    add(" [min-content]", Variant::MinContent);
                }
            }
        }
    }
    let mut generate = |file: &str, family, seed, rounds, baseline| {
        entries.push(Entry {
            id: format!(
                "{file}/{family}/{seed:08x}/{}",
                if baseline { "baseline" } else { "geometry" }
            ),
            file: file.into(),
            input: Input::Generated(family, seed, rounds, baseline),
        })
    };
    // size_cache.rs:318 generates 512 seeds in two modes for each family.
    // Its proof pass reuses the geometry seeds. Short checks reuse the same worlds.
    for seed in 1..=512 {
        for (family, rounds) in [("random", 40), ("panes", 40), ("multicol", 30)] {
            for baseline in [false, true] {
                generate(
                    "layout_equality/size_cache.rs",
                    family,
                    seed,
                    rounds,
                    baseline,
                );
            }
        }
    }
    // layout_equality.rs:646,657,681 add three worlds outside the full seed range.
    for (family, seed, rounds) in [
        ("random", 0x5eed_c0de, 200),
        ("random", 2423214, 14),
        ("panes", 1412, 40),
    ] {
        generate("layout_equality.rs", family, seed, rounds, false);
    }
    entries.sort_by(|a, b| a.id.cmp(&b.id));
    for pair in entries.windows(2) {
        assert_ne!(pair[0].id, pair[1].id, "duplicate case");
    }
    entries
}

// Rust-only ports are grouped below comments naming the kernel file, line and
// test. Native-only inputs retain their props, host block and intrinsic size.
// Missing geometry components were not asserted by the original test.
use serde::de::IgnoredAny;
#[derive(Deserialize)]
struct Id(
    String,
    IgnoredAny,
    IgnoredAny,
    IgnoredAny,
    #[serde(default)] Option<IgnoredAny>,
);
#[derive(Deserialize)]
struct PortNode(
    u32,
    Option<u32>,
    String,
    String,
    String,
    #[serde(default)] Option<Native>,
);
#[derive(Deserialize)]
struct Port(
    String,
    Vec<PortNode>,
    Vec<(u32, Vec<Option<f64>>)>,
    String,
    #[serde(default)] Options,
);
#[derive(Default, Deserialize)]
struct Options {
    offer: Option<[String; 2]>,
    relative: Option<(u32, u32)>,
    #[serde(default)]
    anonymous: BTreeMap<u32, Anonymous>,
    #[serde(default)]
    rule: ComparisonRule,
}
#[path = "native.rs"]
pub mod native;
use native::Native;

#[derive(Default)]
pub(crate) struct RecordedCase {
    pub case: Case,
    pub native: BTreeMap<u32, Native>,
}
impl std::ops::Deref for RecordedCase {
    type Target = Case;
    fn deref(&self) -> &Case {
        &self.case
    }
}
impl std::ops::DerefMut for RecordedCase {
    fn deref_mut(&mut self) -> &mut Case {
        &mut self.case
    }
}

pub fn rust_case(line: &str) -> RecordedCase {
    let Port(_id, nodes, expected, extra, options) = serde_json::from_str(line).unwrap();
    let mut native = BTreeMap::new();
    let mut c = Case {
        nodes: nodes
            .into_iter()
            .map(|PortNode(id, parent, kind, css, text, data)| {
                if let Some(data) = data {
                    native.insert(id, data);
                }
                Node {
                    id,
                    parent,
                    kind,
                    css,
                    text,
                }
            })
            .collect(),
        expected: expected
            .into_iter()
            .map(|(id, edges)| (id, geometry(edges)))
            .collect(),
        extra,
        anonymous: options.anonymous,
        rule: options.rule,
        ..Default::default()
    };
    if let Some(offer) = options.offer {
        c.offer = offer.map(|v| match v.as_str() {
            "min" => Available::MinContent,
            "max" => Available::MaxContent,
            _ => Available::Definite(style::unit(v.parse().unwrap())),
        });
    }
    c.relative_pair = options.relative;
    RecordedCase { case: c, native }
}

fn geometry(values: Vec<Option<f64>>) -> [Option<f64>; 6] {
    assert!(
        matches!(values.len(), 4 | 6),
        "expected four frame edges or six geometry fields"
    );
    std::array::from_fn(|i| values.get(i).copied().flatten())
}

fn frames(field: &str) -> Expected {
    field
        .split_whitespace()
        .map(|item| {
            let (id, rect) = item.split_once('=').unwrap();
            let values: Vec<_> = rect.split(',').map(|n| Some(n.parse().unwrap())).collect();
            (id.parse().unwrap(), geometry(values))
        })
        .collect()
}

pub fn fixture(file: &str, line: &str, variant: Variant) -> RecordedCase {
    let f: Vec<_> = line.split('\t').collect();
    let mut case = Case::default();
    let is_position = file == "browser_position.tsv";
    let relative = is_position && matches!(variant, Variant::Original);
    let css = |s: &str| {
        if relative && !s.split(';').any(|d| d.starts_with("position:")) {
            format!("position:relative;{s}")
        } else {
            s.into()
        }
    };
    let root = if matches!(variant, Variant::Static) {
        format!("position:static;{}", f[1])
    } else {
        css(f[1])
    };
    case.nodes.push(Node::view(1, None, root));
    for raw in f[2].split(" & ") {
        let mut parts = raw.splitn(4, '>');
        let id = parts.next().unwrap().parse().unwrap();
        let parent = parts.next().unwrap().parse().unwrap();
        let mut node = Node::view(id, Some(parent), css(parts.next().unwrap()));
        if let Some(text) = parts.next() {
            node.text = text.replace('|', "\n");
        }
        node.css.push_str(";font-size:16;line-height:18px");
        case.nodes.push(node);
    }
    match file {
        "browser_columns.tsv" | "browser_columns_aligned.tsv" => case.extra = "multicol".into(),
        "browser_paint_order.tsv" => case.extra = "paint-order".into(),
        "browser_sticky.tsv" => case.extra = "sticky".into(),
        "browser_host_block.tsv" => {
            if f[3] != "-" {
                case.extra = "host-block".into();
            }
            case.expected = frames(f[4]);
        }
        _ => case.expected = frames(f[3]),
    }
    if file == "browser_max_content.tsv" {
        case.offer = [Available::MaxContent; 2];
        if f[0].starts_with("fractional ") {
            case.rule = ComparisonRule::FiveCentipixels;
        }
    }
    if is_position && f[0].starts_with("Chrome 151 stretched ratio snapped ") {
        case.rule = ComparisonRule::FlooredUnits;
    }
    match variant {
        Variant::Original | Variant::Static => (),
        Variant::Ratio(h) => {
            case.offer = definite(50., h as f32);
            case.nodes.remove(0);
            case.nodes[0].parent = None;
            case.expected.remove(0);
        }
        Variant::MinContent => {
            case.offer = [Available::MinContent, Available::MaxContent];
            case.nodes.remove(0);
            case.nodes[0].parent = None;
            for n in &mut case.nodes {
                n.css = n.css.replace("position:absolute;", "");
            }
            case.expected.retain(|(id, _)| *id != 1);
        }
    }
    RecordedCase {
        case,
        ..Default::default()
    }
}
