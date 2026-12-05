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

pub(super) fn fixtures(wanted: impl Fn(&str) -> bool) -> Vec<Entry> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut entries = Vec::new();
    for path in files(&root.join("cases"), "cases") {
        let file = format!("{}.rs", path.file_stem().unwrap().to_str().unwrap());
        if !wanted(&file) {
            continue;
        }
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
        if !wanted(&file) {
            continue;
        }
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
    entries
}

pub fn inventory() -> Vec<Entry> {
    let mut entries = fixtures(|_| true);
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
    #[serde(default)]
    raw_content: Vec<u32>,
    button_advance_em: Option<f32>,
    offer: Option<[String; 2]>,
    relative: Option<(u32, u32)>,
    #[serde(default)]
    scroll_sizes: bool,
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
    pub geometry: Option<super::fixture_geometry::Capture>,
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
    let Port(name, nodes, expected, extra, options) = serde_json::from_str(line).unwrap();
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
        // A receipt assertion adds no edge. The same case still compares
        // every dimension recorded before the equal report.
        extra: match extra.as_str() {
            "source asserts an unchanged receipt after an equal report, not geometry" => {
                String::new()
            }
            _ => extra,
        },
        raw_content: options.raw_content,
        scroll_sizes: options.scroll_sizes,
        anonymous: options.anonymous,
        rule: options.rule,
        ..Default::default()
    };
    if let Some(advance) = options.button_advance_em {
        assert!(
            advance.is_finite() && advance > 0.,
            "invalid recorded control advance"
        );
        c.advance = advance;
        c.inherit_button_font = true;
    }
    if let Some(offer) = options.offer {
        c.offer = offer.map(|v| match v.as_str() {
            "min" => Available::MinContent,
            "max" => Available::MaxContent,
            _ => Available::Definite(style::unit(v.parse().unwrap())),
        });
    }
    if c.extra == "top-layer" && c.expected.is_empty() {
        c.expected.extend(super::host::observed_top_layer(&name));
    }
    if matches!(c.extra.as_str(), "host-block" | "top-layer") {
        for (&id, n) in &native {
            if n.properties()
                .str(exact_scene_schema::PropId::Popover)
                .is_some()
            {
                c.hosts.top_layer.insert(id, 0);
            }
        }
        let result = native
            .iter()
            .filter_map(|(id, n)| Some((*id, n.host_block.as_deref()?)))
            .try_for_each(|(id, data)| c.hosts.native(id, data));
        if !c.hosts.blocks.is_empty() || result.is_err() {
            c.extra = if c.hosts.top_layer.len() > 1 {
                "top-layer-activation-order"
            } else {
                result.err().unwrap_or_default()
            }
            .into();
        }
    }
    c.relative_pair = options.relative;
    RecordedCase {
        case: c,
        native,
        geometry: None,
    }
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

#[path = "../../../corpus/src/box_page.rs"]
pub(super) mod box_page;

pub(super) const RESIZED_GRID: &str = "browser_cases.rs/998/650";

pub(super) fn grid_resize_page() -> String {
    let initial = include_str!("../../cases/browser_cases.cases")
        .lines()
        .find(|line| line.starts_with(r#"["998/150","#))
        .unwrap();
    let markup = departures::page(&rust_case(initial));
    box_page::page(
        &markup,
        r##"
const grid = document.querySelector("#n1");
if (grid.getBoundingClientRect().width !== 150 || grid.firstElementChild.getBoundingClientRect().width !== 150)
    throw Error("expected one 150px track before resizing");
grid.style.width = "650px";
for (const [i, box] of document.querySelectorAll("[id]").entries()) {
    if (box.id !== "n" + (i + 1)) throw Error("unexpected recorded box order");
    box.dataset.box = i;
}"##,
    )
}

/// Recaptured border rectangles, bound to the source case they measure.
pub fn fixture_controls() -> BTreeMap<&'static str, (u64, Expected)> {
    include_str!("../../fixture-attribution.tsv")
        .lines()
        .skip(1)
        .filter_map(|line| {
            let fields: Vec<_> = line.split('\t').collect();
            (fields[5] != "-").then(|| {
                assert_eq!(fields[2], "recorded kernel departure");
                assert_eq!(fields[0], RESIZED_GRID);
                assert_eq!(
                    format!("{:016x}", departures::digest(&grid_resize_page())),
                    fields[6],
                    "recapture the resized grid"
                );
                (
                    fields[0],
                    (
                        u64::from_str_radix(fields[4], 16).unwrap(),
                        frames(fields[5]),
                    ),
                )
            })
        })
        .collect()
}

pub fn fixture(file: &str, line: &str, variant: Variant) -> RecordedCase {
    let f: Vec<_> = line.split('\t').collect();
    let mut case = Case::default();
    let is_position = file == "browser_position.tsv";
    let is_columns = matches!(file, "browser_columns.tsv" | "browser_columns_aligned.tsv");
    let relative = is_position && matches!(variant, Variant::Original);
    // These captures measure from the offer, whose inline direction is the
    // root's. The root's margins take part in its viewport placement.
    case.root_margins = relative
        || (file == "browser_sticky.tsv" && f[3] == "0")
        || (file == "browser_block_justify.tsv" && matches!(variant, Variant::Original));
    case.flex_root_in_viewport = relative;
    let css = |s: &str| {
        if relative && !s.split(';').any(|d| d.starts_with("position:")) {
            format!("position:relative;{s}")
        } else {
            s.into()
        }
    };
    let root = if matches!(variant, Variant::Static) {
        format!("position:static;{}", f[1])
    } else if is_columns {
        format!("font-size:16;line-height:18px;{}", f[1])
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
        if !is_columns {
            node.css.push_str(";font-size:16;line-height:18px");
        }
        case.nodes.push(node);
    }
    match file {
        "browser_columns.tsv" | "browser_columns_aligned.tsv" => {
            case.columns = Some(super::columns::Capture::parse(&f[3..6]));
        }
        "paint-family.tsv" => {
            case.paint = Some(super::paint::Capture::from_fields(
                f[3],
                f[4..].iter().copied(),
            ))
        }
        "browser_paint_order.tsv" => case.paint = Some(super::paint::Capture::read(f[0], f[3])),
        "browser_sticky.tsv" => case.sticky = Some(super::sticky::Capture::parse(f[3], f[4])),
        "browser_host_block.tsv" => {
            if f[3] != "-" {
                case.hosts.fixture(f[3], f[5]);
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

#[test]
fn captured_root_margins_are_in_the_viewport_coordinates() {
    let fixture = include_str!("../../../../kernel/tests/it/fixtures/browser_position.tsv");
    for display in ["block", "flex", "grid"] {
        let lead = format!("{display} root: width, margin auto\t");
        let line = fixture
            .lines()
            .find(|line| line.starts_with(&lead))
            .unwrap();
        let mut case = self::fixture("browser_position.tsv", line, Variant::Original);
        assert_eq!(super::engine::evaluate(&case, 0.), Outcome::Matched);
        case.nodes[0]
            .css
            .push_str(";margin-left:0px;margin-right:0px");
        assert_eq!(
            super::engine::evaluate(&case, 0.),
            Outcome::Differs("#1 x expected 350 got 0".into())
        );
    }
}

#[test]
fn a_positioned_child_of_the_flex_root_reaches_the_viewport_publication() {
    let line = include_str!("../../../../kernel/tests/it/fixtures/browser_position.tsv")
        .lines()
        .find(|line| line.starts_with("flex: absolute, both insets, margin auto\t"))
        .unwrap();
    let mut case = fixture("browser_position.tsv", line, Variant::Original);
    assert_eq!(
        engine::evaluate(&case, 0.),
        Outcome::Partial("4/8 frame edges compared; unrecorded #1 (all edges)".into())
    );
    case.flex_root_in_viewport = false;
    case.nodes[0].css.push_str(";position:static");
    assert_eq!(
        engine::evaluate(&case, 0.),
        Outcome::Partial("4/8 frame edges compared; unrecorded #1 (all edges)".into())
    );
}

#[test]
fn captured_scroll_padding_compares_both_axes() {
    let mut count = 0;
    for line in include_str!("../../cases/browser_scroll_padding.cases")
        .lines()
        .filter(|line| !line.starts_with('#'))
    {
        let mut case = rust_case(line);
        assert!(case.scroll_sizes);
        assert_eq!(case.expected.len(), 1);
        assert!(
            matches!(engine::evaluate(&case, 0.), Outcome::Partial(_)),
            "{line}"
        );
        for axis in 4..6 {
            *case.case.expected[0].1[axis].as_mut().unwrap() += 1.;
            let outcome = engine::evaluate(&case, 0.);
            let edge = ["content-width", "content-height"][axis - 4];
            assert!(matches!(outcome, Outcome::Differs(why) if why.contains(edge)));
            *case.case.expected[0].1[axis].as_mut().unwrap() -= 1.;
        }
        count += 1;
    }
    assert_eq!(count, 17);
}

/// A fixture that records nothing finer than its scroll sizes has
/// whole-pixel geometry, so its extent is the recorded integer itself, not
/// any extent the getter reports as that pixel. Seed: the grandchild a
/// quarter pixel further past the padding edge gives an extent of 250.25 px,
/// which the getter reports as the recorded 250.
#[test]
fn a_scroll_only_fixture_compares_the_extent_itself() {
    let line = include_str!("../../cases/browser_scroll_padding.cases")
        .lines()
        .find(|line| line.contains("a grandchild 30 past the padding edge"))
        .unwrap();
    let mut case = rust_case(line);
    assert!(matches!(engine::evaluate(&case, 0.), Outcome::Partial(_)));
    case.case.nodes[3].css = case.nodes[3]
        .css
        .replace("margin-right:-40px", "margin-right:-40.25px");
    let getter = |px| super::scroll_size::getter(super::scroll_size::units(px).unwrap());
    assert_eq!(getter(250.25), getter(250.));
    assert_eq!(
        engine::evaluate(&case, 0.),
        Outcome::Differs("#2 content-width expected 250 got 250.25".into())
    );
}

#[test]
fn none_clears_the_previous_maximum_on_a_ratio_item() {
    let line = include_str!("../../../../kernel/tests/it/fixtures/browser_position.tsv")
        .lines()
        .find(|line| line.contains("ratio inline probe text uncapped\t"))
        .unwrap();
    let mut case = fixture("browser_position.tsv", line, Variant::Original);
    assert_eq!(engine::evaluate(&case, 0.), Outcome::Matched);
    case.nodes[1].css = case.nodes[1].css.replace(";max-height:none", "");
    assert_eq!(
        engine::evaluate(&case, 0.),
        Outcome::Differs("#1 height expected 80 got 60".into())
    );
}

#[test]
fn grid_spans_from_style_size_the_items_on_both_axes() {
    let fixtures = include_str!("../../../../kernel/tests/it/fixtures/browser_position.tsv");
    for (suffix, placement, edge) in [
        ("span included fraction", "grid-column:1/3", "width"),
        ("span rows included fraction", "grid-row:1/3", "height"),
    ] {
        let name = format!("Chrome 151 grid ratio {suffix}");
        let line = fixtures.lines().find(|l| l.starts_with(&name)).unwrap();
        let mut case = fixture("browser_position.tsv", line, Variant::Original);
        assert_eq!(engine::evaluate(&case, 0.), Outcome::Matched, "{name}");
        let item = case.nodes.iter_mut().find(|node| node.id == 2).unwrap();
        item.css = item
            .css
            .split(';')
            .filter(|d| *d != placement)
            .collect::<Vec<_>>()
            .join(";");
        assert_eq!(
            engine::evaluate(&case, 0.),
            Outcome::Differs(format!("#2 {edge} expected 50 got 60")),
            "{name}"
        );
    }
}
