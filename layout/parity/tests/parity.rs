//! The geometry ledger. Its first line states the four totals of the full comparison.
#[path = "suite/corpus.rs"]
mod corpus;
#[path = "suite/engine.rs"]
mod engine;
#[path = "suite/generated.rs"]
mod generated;
#[path = "suite/style.rs"]
mod style;
use exact_layout::Available;
use std::collections::BTreeMap;

struct Node {
    id: u32,
    parent: Option<u32>,
    kind: String,
    css: String,
    text: String,
}
impl Node {
    fn view(id: u32, parent: Option<u32>, css: String) -> Self {
        Self {
            id,
            parent,
            kind: "View".into(),
            css,
            text: String::new(),
        }
    }
}
type Expected = Vec<(u32, [Option<f64>; 6])>;
#[derive(Default, serde::Deserialize)]
struct Anonymous {
    item: Option<[f64; 4]>,
    line_y: Option<f64>,
}

#[derive(Clone, Copy, Default, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
enum ComparisonRule {
    #[default]
    Centipixel,
    FiveCentipixels,
    UnderTwoCentipixels,
    LayoutUnit,
    FlooredUnits,
    Exact,
}

struct Case {
    nodes: Vec<Node>,
    expected: Expected,
    anonymous: BTreeMap<u32, Anonymous>,
    rule: ComparisonRule,
    offer: [Available; 2],
    extra: String,
    advance: f32,
    relative_pair: Option<(u32, u32)>,
}
fn definite(w: f32, h: f32) -> [Available; 2] {
    [w, h].map(|n| Available::Definite(style::unit(n)))
}
impl Default for Case {
    fn default() -> Self {
        Self {
            nodes: vec![],
            expected: vec![],
            anonymous: BTreeMap::new(),
            rule: ComparisonRule::default(),
            offer: definite(800., 600.),
            extra: String::new(),
            advance: 0.625,
            relative_pair: None,
        }
    }
}
#[derive(Debug, PartialEq)]
enum Outcome {
    Matched,
    Differs(String),
    Unsupported(String),
    Partial(String),
}
impl Outcome {
    fn unsupported(s: &str) -> Self {
        Self::Unsupported(s.into())
    }
    fn fields(&self) -> (&str, &str, usize) {
        match self {
            Self::Matched => ("matched", "-", 0),
            Self::Differs(s) => ("differs", s, 1),
            Self::Unsupported(s) => ("unsupported", s, 2),
            Self::Partial(s) => ("partial", s, 3),
        }
    }
}
// FNV-1a over explicitly delimited records, independent of the toolchain's hashers.
struct Digest(u64);

impl Digest {
    fn new() -> Self {
        Self(0xcbf29ce484222325)
    }

    fn add(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 = (self.0 ^ u64::from(byte)).wrapping_mul(0x100000001b3);
        }
    }

    fn outcome(&mut self, outcome: &Outcome) {
        let (state, detail, _) = outcome.fields();
        self.add(state.as_bytes());
        self.add(b"\t");
        self.add(detail.as_bytes());
        self.add(b"\n");
    }
}
const DENOMINATOR: usize = 7703;
const LEDGER: &str = include_str!("../ledger.tsv");

fn ledger_header(totals: [usize; 4]) -> String {
    format!(
        "# {} matched, {} differs, {} unsupported, {} partial",
        totals[0], totals[1], totals[2], totals[3]
    )
}

fn ledger_record(id: &str, outcome: &Outcome, digest: Option<&Digest>) -> String {
    let (state, detail, _) = outcome.fields();
    let mut line = format!("{id}\t{state}\t{detail}");
    if let Some(digest) = digest {
        line.push_str(&format!("\tturns={:016x}", digest.0));
    }
    line
}

fn check(stride: usize) {
    let entries = corpus::inventory();
    assert_eq!(entries.len(), DENOMINATOR);
    let mut inventory = BTreeMap::new();
    for e in &entries {
        *inventory.entry(&e.file).or_insert(0) += 1;
    }
    println!("denominator {DENOMINATOR}; files {inventory:?}");
    let (header, rows) = LEDGER.split_once('\n').unwrap();
    let expected: Vec<_> = rows.lines().collect();
    let mut file: BTreeMap<String, [usize; 4]> = BTreeMap::new();
    let mut contexts: BTreeMap<String, [usize; 4]> = BTreeMap::new();
    let mut changes = vec![];
    let (mut accepted, mut turns, mut matched_turns) = (0, 0, 0);
    for (index, entry) in entries.iter().enumerate().step_by(stride) {
        let (context, outcome, digest) = match &entry.input {
            corpus::Input::Generated(family, seed, rounds, baseline) => {
                let world = generated::run(family, *seed, *rounds, *baseline);
                accepted += world.accepted;
                matched_turns += world.matched;
                turns += world.turns;
                (world.context, world.outcome, Some(world.digest))
            }
            input => {
                let c = match input {
                    corpus::Input::Rust(line) => corpus::rust_case(line),
                    corpus::Input::Fixture(line, variant) => {
                        corpus::fixture(&entry.file, line, *variant)
                    }
                    _ => unreachable!(),
                };
                (
                    engine::context(&c).to_owned(),
                    engine::evaluate(&c, 0.),
                    None,
                )
            }
        };
        let (_, _, k) = outcome.fields();
        file.entry(entry.file.clone()).or_default()[k] += 1;
        contexts.entry(context.clone()).or_default()[k] += 1;
        let line = ledger_record(&entry.id, &outcome, digest.as_ref());
        println!("{line}");
        if expected.get(index) != Some(&line.as_str()) {
            changes.push(format!(
                "{} => {line}",
                expected.get(index).unwrap_or(&"(absent)")
            ));
        }
    }
    println!("matched differs unsupported partial");
    for (label, rows) in [("file", &file), ("context", &contexts)] {
        for (key, counts) in rows {
            println!("{label} {key} {counts:?}");
        }
    }
    let totals = file
        .values()
        .fold([0; 4], |a, v| std::array::from_fn(|i| a[i] + v[i]));
    assert_eq!(totals.iter().sum::<usize>(), DENOMINATOR.div_ceil(stride));
    assert!(totals[0] > 0);
    println!(
        "total {totals:?}; generated accepted {accepted}/{turns} turns; matched {matched_turns}"
    );
    if stride == 1 {
        let stated = ledger_header(totals);
        println!("{stated}");
        if header != stated {
            changes.push(format!("{header} => {stated}"));
        }
    }
    let acceptance_floor = if stride == 1 { 11_768 } else { 509 };
    assert!(
        accepted >= acceptance_floor,
        "generated input acceptance fell: {accepted} < {acceptance_floor}"
    );
    assert!(
        changes.is_empty() && expected.len() == DENOMINATOR,
        "{} changed rows, {} ledger rows\n{}",
        changes.len(),
        expected.len(),
        changes.join("\n")
    );
}

#[test]
fn recorded_geometry_sample() {
    check(20)
}
#[test]
fn recorded_geometry_full() {
    corpus::verify_port_sources();
    check(1)
}
#[test]
fn comparison_refuses_an_offset() {
    let mut affected = 0;
    let fixture = include_str!("../../../kernel/tests/it/fixtures/browser_block_justify.tsv");
    for line in fixture.lines() {
        let c = corpus::fixture("browser_block_justify.tsv", line, corpus::Variant::Original);
        if matches!(
            engine::evaluate(&c, 0.),
            Outcome::Matched | Outcome::Partial(_)
        ) {
            let seeded = engine::evaluate(&c, 0.02);
            let Outcome::Differs(why) = seeded else {
                panic!("offset did not change an agreeing row: {seeded:?}")
            };
            assert!(
                why.contains(" x expected "),
                "offset failed on the wrong edge: {why}"
            );
            if affected == 0 {
                println!("{}: {why}", line.split('\t').next().unwrap());
            }
            affected += 1;
        }
    }
    assert!(affected > 0);
    println!("0.02 px x offset refused on {affected} agreeing cases");
}

#[test]
fn anonymous_grid_item_horizontal_offset_changes_the_outcome() {
    let line = include_str!("../cases/browser_flex.cases")
        .lines()
        .find(|line| {
            line.starts_with(
                "[\"104/display:grid;grid-template-columns:50px;justify-content:center",
            )
        })
        .unwrap();
    let mut case = corpus::rust_case(line);
    assert_eq!(
        engine::evaluate(&case, 0.),
        Outcome::Partial(
            "5/16 frame edges compared; unrecorded #1 (all edges), #2 (all edges), #3 x, #3 width, #3 height"
                .into()
        )
    );
    case.nodes[1].css = case.nodes[1]
        .css
        .replace("justify-content:center", "justify-content:start");
    assert!(
        matches!(engine::evaluate(&case, 0.), Outcome::Differs(detail) if detail.contains("item x"))
    );
}

#[test]
fn captured_grid_placement_and_flex_column_declaration_are_admitted() {
    let line = include_str!("../../../kernel/tests/it/fixtures/browser_position.tsv")
        .lines()
        .find(|line| line.starts_with("Chrome 151 grid ratio span rows included fraction\t"))
        .unwrap();
    let grid = corpus::fixture("browser_position.tsv", line, corpus::Variant::Original);
    let line = include_str!("../cases/browser_flex.cases")
        .lines()
        .find(|line| line.starts_with("[\"18/") && line.contains("column-count:2"))
        .unwrap();
    let flex = corpus::rust_case(line);
    assert_eq!(engine::evaluate(&grid, 0.), Outcome::Matched);
    assert!(matches!(engine::evaluate(&flex, 0.), Outcome::Partial(_)));
}

#[test]
fn overflow_axes_are_computed_together() {
    let cases = [
        (
            "overflow-y:hidden",
            [exact_layout::Overflow::Auto, exact_layout::Overflow::Hidden],
        ),
        (
            "overflow-y:hidden;overflow-x:clip",
            [exact_layout::Overflow::Hidden; 2],
        ),
        (
            "overflow-x:scroll",
            [exact_layout::Overflow::Scroll, exact_layout::Overflow::Auto],
        ),
        (
            "overflow-x:clip",
            [
                exact_layout::Overflow::Clip,
                exact_layout::Overflow::Visible,
            ],
        ),
    ];
    for (css, expected) in cases {
        let style = style::compute(css, None, &mut exact_layout::CalcTable::default()).unwrap();
        assert_eq!(style.style.overflow, expected, "{css}");
    }
}

#[test]
fn safe_grid_alignment_reaches_the_solver() {
    for keyword in ["right", "self-end"] {
        for (safety, x) in [("safe", 0.), ("unsafe", -20.)] {
            let case = Case {
                nodes: vec![
                    Node::view(
                        1,
                        None,
                        "display:grid;width:100px;height:100px;grid-template-columns:100px".into(),
                    ),
                    Node::view(
                        2,
                        Some(1),
                        format!("width:120px;height:20px;justify-self:{safety} {keyword}"),
                    ),
                ],
                expected: vec![
                    (1, [Some(0.), Some(0.), Some(100.), Some(100.), None, None]),
                    (2, [Some(x), Some(0.), Some(120.), Some(20.), None, None]),
                ],
                ..Default::default()
            };
            let case = corpus::RecordedCase {
                case,
                ..Default::default()
            };
            assert_eq!(
                engine::evaluate(&case, 0.),
                Outcome::Matched,
                "{safety} {keyword}"
            );
        }
    }
}

#[test]
fn adapter_names_unsupported_fit_content_tracks() {
    let case = Case {
        nodes: vec![Node::view(
            1,
            None,
            "display:grid;grid-template-columns:fit-content(50px)".into(),
        )],
        ..Default::default()
    };
    let case = corpus::RecordedCase {
        case,
        ..Default::default()
    };
    assert_eq!(
        engine::evaluate(&case, 0.),
        Outcome::unsupported("grid-fit-content-track")
    );
}
