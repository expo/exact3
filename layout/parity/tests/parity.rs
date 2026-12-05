//! Geometry ledger for recorded browser cases and generated layout worlds.
//! The first line of the ledger gives the totals of the full comparison.
#[path = "suite/admission.rs"]
mod admission;
#[path = "suite/agreements.rs"]
mod agreements;
#[path = "suite/anonymous_extent.rs"]
mod anonymous_extent;
#[path = "suite/attribution.rs"]
mod attribution;
#[path = "suite/attribution_checks.rs"]
mod attribution_checks;
#[path = "suite/buttons.rs"]
mod buttons;
#[path = "suite/census.rs"]
mod census;
#[path = "suite/clamp_contexts.rs"]
mod clamp_contexts;
#[path = "suite/clamp_evidence.rs"]
mod clamp_evidence;
#[path = "suite/clamp_verdicts.rs"]
mod clamp_verdicts;
#[path = "suite/column_census.rs"]
mod column_census;
#[path = "suite/columns.rs"]
mod columns;
#[path = "suite/corpus.rs"]
mod corpus;
#[path = "suite/departures.rs"]
mod departures;
#[path = "suite/document.rs"]
mod document;
#[path = "suite/engine.rs"]
mod engine;
#[path = "suite/extent_edge.rs"]
mod extent_edge;
#[path = "suite/fixture_geometry.rs"]
mod fixture_geometry;
#[path = "suite/floor.rs"]
mod floor;
#[path = "suite/generated.rs"]
mod generated;
#[path = "suite/host.rs"]
mod host;
#[path = "suite/invocations.rs"]
mod invocations;
#[path = "suite/offset_extent.rs"]
mod offset_extent;
#[path = "suite/paint.rs"]
mod paint;
#[path = "suite/replaced_inputs.rs"]
mod replaced_inputs;
#[path = "suite/scroll_size.rs"]
mod scroll_size;
#[path = "suite/sticky.rs"]
mod sticky;
#[path = "suite/style.rs"]
mod style;
#[path = "suite/style_census.rs"]
mod style_census;
#[path = "suite/superseded.rs"]
mod superseded;
#[path = "suite/word_extent.rs"]
mod word_extent;
#[path = "suite/wrapper.rs"]
mod wrapper;
use exact_layout::Available;
use std::{collections::BTreeMap, fmt::Write, path::Path};

#[derive(Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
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
    layout_starts: std::rc::Rc<std::cell::Cell<usize>>,
    nodes: Vec<Node>,
    expected: Expected,
    anonymous: BTreeMap<u32, Anonymous>,
    rule: ComparisonRule,
    offer: [Available; 2],
    extra: String,
    advance: f32,
    relative_pair: Option<(u32, u32)>,
    root_margins: bool,
    kernel_publication: bool,
    fractional_font_metrics: bool,
    inherit_button_font: bool,
    recording_clamp: bool,
    input_encoding: replaced_inputs::Encoding,
    disabled_paragraph_limit: Option<u32>,
    scroll_sizes: bool,
    raw_content: Vec<u32>,
    flex_root_in_viewport: bool,
    columns: Option<columns::Capture>,
    sticky: Option<sticky::Capture>,
    paint: Option<paint::Capture>,
    hosts: host::Hosts,
}
fn definite(w: f32, h: f32) -> [Available; 2] {
    [w, h].map(|n| Available::Definite(style::unit(n)))
}
impl Default for Case {
    fn default() -> Self {
        Self {
            layout_starts: Default::default(),
            nodes: vec![],
            expected: vec![],
            anonymous: BTreeMap::new(),
            rule: ComparisonRule::default(),
            offer: definite(800., 600.),
            extra: String::new(),
            advance: 0.625,
            relative_pair: None,
            root_margins: false,
            kernel_publication: false,
            fractional_font_metrics: false,
            inherit_button_font: false,
            recording_clamp: false,
            input_encoding: Default::default(),
            disabled_paragraph_limit: None,
            scroll_sizes: false,
            raw_content: vec![],
            flex_root_in_viewport: false,
            columns: None,
            sticky: None,
            paint: None,
            hosts: Default::default(),
        }
    }
}
#[derive(Clone, Debug, PartialEq)]
enum Outcome {
    Matched,
    Differs(String),
    Unsupported(String),
    Partial(String),
    /// Every recorded field agrees and a field the adapter computes is
    /// compared too. Never counted as matched.
    Derived(String),
    /// Every compared field agrees, or its recorded value is off the 1/64 px
    /// grid and the solver gives a grid value less than one unit from it: the
    /// recording's binary32 arithmetic, not the pinned browser's layout.
    /// Counted apart from matched and never added to it.
    Unit(String),
    /// A difference whose stored browser control gives the solver's value
    /// and not the recording's (`departures.tsv`).
    Departs(String),
    /// A kept-line limit changes the disputed box, or an agreeing turn loses lines.
    Recording(String),
}
impl Outcome {
    fn unsupported(s: &str) -> Self {
        Self::Unsupported(s.into())
    }
    fn fields(&self) -> (&'static str, &str, usize) {
        match self {
            Self::Matched => ("matched", "-", 0),
            Self::Differs(s) => ("differs", s, 1),
            Self::Unsupported(s) => ("unsupported", s, 2),
            Self::Partial(s) => ("partial", s, 3),
            Self::Derived(s) => ("derived", s, 4),
            Self::Unit(s) => ("unit", s, 5),
            Self::Departs(s) => ("departs", s, 6),
            Self::Recording(s) => ("recording", s, 7),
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
fn ledger_path() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("ledger.tsv")
}

fn ledger_header(totals: [usize; 8], agreements: usize) -> String {
    format!(
        "# {} matched, {} differs, {} unsupported, {} partial, {} derived, {} unit, {} departs, {} recording ({agreements} agree)",
        totals[0], totals[1], totals[2], totals[3], totals[4], totals[5], totals[6], totals[7]
    )
}

/// The outcome of the recorded fields alone, then of the adapter's derived
/// fields beside them. A case is `derived` only when the recorded fields
/// leave it partial and the derived ones complete it; the derived fields
/// never turn a recorded agreement into a match or a difference.
fn with_derived(recorded: Outcome, derived: Option<(&str, Outcome)>) -> Outcome {
    match (recorded, derived) {
        (Outcome::Partial(fields), Some((rule, Outcome::Matched))) => {
            Outcome::Derived(format!("{rule}; recorded {fields}"))
        }
        (recorded, _) => recorded,
    }
}

fn ledger_record(id: &str, outcome: &Outcome, digest: Option<&Digest>) -> String {
    let (state, detail, _) = outcome.fields();
    let mut line = format!("{id}\t{state}\t{detail}");
    if let Some(digest) = digest {
        line.push_str(&format!("\tturns={:016x}", digest.0));
    }
    line
}

/// The recorded adapter's rules that change a case's input: an effect
/// lowered to relative positioning, the captured viewport direction, and
/// embedded SVG's default overflow. The control-wrapper rule is counted by
/// the derived class.
fn adapter_rules(case: &Case) -> Vec<&'static str> {
    let declared = |node: &Node, names: &[&str]| {
        node.css
            .split(';')
            .filter_map(|d| d.split_once(':'))
            .any(|(name, value)| names.contains(&name.trim()) && value.trim() != "none")
    };
    let mut rules = Vec::new();
    let effects = [
        "filter",
        "backdrop-filter",
        "transform",
        "translate",
        "rotate",
        "scale",
    ];
    if case.nodes.iter().any(|n| declared(n, &effects)) {
        rules.push("effect containing block");
    }
    if case.root_margins {
        rules.push("viewport direction");
    }
    if case
        .nodes
        .iter()
        .any(|n| n.kind == "Svg" && !declared(n, &["overflow", "overflow-x", "overflow-y"]))
    {
        rules.push("svg default overflow");
    }
    rules
}

fn matched_id(line: &str) -> Option<&str> {
    let (id, fields) = line.split_once('\t')?;
    (fields.starts_with("matched\t") || fields.starts_with("partial\tpaint hit stacks agree"))
        .then_some(id)
}

/// The unit floor: a case recorded as unit stays unit or becomes matched.
fn unit_id(line: &str) -> Option<&str> {
    let (id, fields) = line.split_once('\t')?;
    fields.starts_with("unit\t").then_some(id)
}

/// The departure floor: a case recorded as departs stays so, or matches.
fn departs_id(line: &str) -> Option<&str> {
    let (id, fields) = line.split_once('\t')?;
    fields.starts_with("departs\t").then_some(id)
}

fn check(stride: usize, refresh: bool) {
    let entries = corpus::inventory();
    assert_eq!(entries.len(), DENOMINATOR);
    let mut inventory = BTreeMap::new();
    for e in &entries {
        *inventory.entry(&e.file).or_insert(0) += 1;
    }
    println!("denominator {DENOMINATOR}; files {inventory:?}");
    let ledger = floor::live(&ledger_path());
    let (header, rows) = ledger.split_once('\n').unwrap();
    let expected: Vec<_> = rows.lines().collect();
    let by_name: std::collections::HashMap<_, _> = expected
        .iter()
        .map(|&row| (row.split_once('\t').unwrap().0, row))
        .collect();
    let mut lost_fields = Vec::new();
    let mut file: BTreeMap<String, [usize; 8]> = BTreeMap::new();
    let mut contexts: BTreeMap<String, [usize; 8]> = BTreeMap::new();
    let departures = departures::Departures::load();
    let attributed = attribution::load();
    let measurements = superseded::Ledger::load();
    let mut fixture_geometry = fixture_geometry::load();
    let fixture_controls = corpus::fixture_controls();
    let mut clamp_rows = clamp_verdicts::load();
    let mut replay = generated::Replay::default();
    let mut stale_clamps = Vec::new();
    let mut solver_layouts = 0;
    let (mut source_turns, mut source_layouts) = (0, 0);
    let (mut reference_layouts, mut reference_boxes) = (0, 0);
    let mut agreements = 0;
    let mut unattributed = Vec::new();
    // The stored departures whose first difference and page are current.
    let mut held = std::collections::BTreeSet::new();
    let mut current_departs = Vec::new();
    let mut changes = vec![];
    let mut current = Vec::new();
    let mut current_units = Vec::new();
    let mut new_rows = String::new();
    let mut census = census::Census::default();
    let mut columns = column_census::Census::default();
    let mut styles = style_census::Census::default();
    let mut rules: BTreeMap<&str, BTreeMap<String, usize>> = BTreeMap::new();
    let (mut accepted, mut turns, mut matched_turns, mut unit_turns) = (0, 0, 0, 0);
    for (index, entry) in entries.iter().enumerate().step_by(stride) {
        let mut recording_turns = 0;
        let (context, outcome, digest, fields) = match &entry.input {
            corpus::Input::Generated(family, seed, rounds, baseline) => {
                let row = clamp_rows.remove(&entry.id);
                let world = replay.run(
                    (family, *seed, *rounds, *baseline),
                    stride == 1,
                    row.as_ref(),
                    measurements.for_document(&entry.id),
                );
                if let Err(why) =
                    clamp_verdicts::verify(&entry.id, world.clamp_verdict.as_ref(), row.as_ref())
                {
                    stale_clamps.push(why);
                }
                solver_layouts += world.layouts;
                reference_layouts += world.reference_layouts;
                reference_boxes += world.reference_boxes;
                source_turns += world.source_turns;
                source_layouts += world.source_layouts;
                assert!(
                    world.most_layouts_per_turn <= 1,
                    "{}: repeated turn layout",
                    entry.id
                );
                recording_turns = world.recording_turns;
                accepted += world.accepted;
                matched_turns += world.matched;
                unit_turns += world.units;
                turns += world.turns;
                if stride == 1 {
                    styles.add(&entry.id, &world.styles, &world.outcome);
                    columns.add(
                        "generated",
                        &world.columns,
                        &world.outcome,
                        world.context == "columns",
                    );
                }
                if departures.holds(&entry.id, &world.outcome, world.difference_page) {
                    held.insert(entry.id.as_str());
                }
                let outcome = departures.classify(&entry.id, world.outcome, world.difference_page);
                let outcome =
                    if world.recording_comparison && !matches!(outcome, Outcome::Departs(_)) {
                        agreements += usize::from(outcome == Outcome::Matched);
                        let (class, detail, _) = outcome.fields();
                        Outcome::Recording(format!("{class} {detail}"))
                    } else {
                        outcome
                    };
                if stride == 1 {
                    if let Some(stale) =
                        attribution::stale(&attributed, &entry.id, &outcome, world.difference_page)
                    {
                        unattributed.push(stale);
                    }
                }
                (world.context, outcome, Some(world.digest), world.fields)
            }
            input => {
                let mut c = match input {
                    corpus::Input::Rust(line) => corpus::rust_case(line),
                    corpus::Input::Fixture(line, variant) => {
                        corpus::fixture(&entry.file, line, *variant)
                    }
                    _ => unreachable!(),
                };
                c.geometry = fixture_geometry
                    .remove(&entry.id)
                    .map(|capture| capture.bind(&entry.id, &c));
                let browser = fixture_controls
                    .get(entry.id.as_str())
                    .map(|(digest, rects)| {
                        let source = match input {
                            corpus::Input::Rust(s) | corpus::Input::Fixture(s, _) => s,
                            _ => unreachable!(),
                        };
                        assert_eq!(
                            *digest,
                            departures::digest(source),
                            "recapture {}",
                            entry.id
                        );
                        held.insert(entry.id.as_str());
                        rects
                    });
                let mut fields = agreements::Fields::default();
                let recorded = match engine::fixture_fields(&c, 0., browser, &mut fields) {
                    Outcome::Matched if c.paint.is_some() => Outcome::Partial(format!(
                        "paint hit stacks agree; 0/{} frame edges compared; unrecorded {}",
                        c.nodes.len() * 4,
                        c.nodes
                            .iter()
                            .map(|n| format!("#{} (all edges)", n.id))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )),
                    outcome => outcome,
                };
                if stride == 1 {
                    let uses = style_census::Uses::read(&c, |id| {
                        c.native.get(&id).is_some_and(|native| native.is_link())
                    });
                    styles.add(&entry.id, &uses, &recorded);
                    let mut uses = column_census::Uses::read(&c);
                    if let corpus::Input::Fixture(line, _) = input {
                        if matches!(
                            entry.file.as_str(),
                            "browser_columns.tsv" | "browser_columns_aligned.tsv"
                        ) {
                            uses.observe_capture(line);
                        }
                    }
                    columns.add(
                        if matches!(input, corpus::Input::Rust(_)) {
                            "source assertions"
                        } else {
                            "browser capture"
                        },
                        &uses,
                        &recorded,
                        engine::context(&c) == "columns",
                    );
                }
                for rule in adapter_rules(&c) {
                    *rules
                        .entry(rule)
                        .or_default()
                        .entry(recorded.fields().0.to_owned())
                        .or_insert(0) += 1;
                }
                let derived = (entry.file == "browser_controls.rs")
                    .then(|| wrapper::observe(&mut c))
                    .flatten()
                    .map(|rule| {
                        let mut observed = agreements::Fields::default();
                        let result = engine::fixture_fields(&c, 0., None, &mut observed);
                        fields.keep_rectangles(
                            observed,
                            Some(c.nodes[0].id),
                            agreements::Field::DerivedFrame,
                            agreements::DERIVED_RECT,
                        );
                        (rule, result)
                    });
                let mut turns = agreements::Turns::default();
                turns.push(0, fields);
                (
                    engine::context(&c).to_owned(),
                    with_derived(recorded, derived),
                    None,
                    turns,
                )
            }
        };
        let is_generated = matches!(entry.input, corpus::Input::Generated(..));
        let (_, _, k) = outcome.fields();
        if !is_generated {
            if outcome == Outcome::Matched
                || matches!(&outcome, Outcome::Partial(detail) if detail.starts_with("paint hit stacks agree"))
            {
                current.push(entry.id.as_str());
            }
            if matches!(outcome, Outcome::Matched | Outcome::Unit(_)) {
                current_units.push(entry.id.as_str());
            }
            if matches!(
                outcome,
                Outcome::Matched | Outcome::Unit(_) | Outcome::Departs(_)
            ) {
                current_departs.push(entry.id.as_str());
            }
        }
        file.entry(entry.file.clone()).or_default()[k] += 1;
        contexts.entry(context.clone()).or_default()[k] += 1;
        census.add(context, &outcome, &entry.id);
        let mut line = ledger_record(&entry.id, &outcome, digest.as_ref());
        if recording_turns > 0 {
            write!(line, "\trecording-only-turns={recording_turns}").unwrap();
        }
        println!("{line}");
        measurements.append(&entry.id, &mut line);
        write!(line, "\tfields={}", fields.encode()).unwrap();
        if refresh {
            writeln!(new_rows, "{line}").unwrap();
        }
        if !is_generated && expected.get(index) != Some(&line.as_str()) {
            if let Some(old) = by_name.get(entry.id.as_str()) {
                lost_fields.extend(agreements::row_losses(old, &line));
            }
            let summary = |row: &str| row.split("\tfields=").next().unwrap().to_owned();
            changes.push(format!(
                "{} => {}",
                expected
                    .get(index)
                    .map_or_else(|| "(absent)".into(), |row| summary(row)),
                summary(&line)
            ));
        }
    }
    assert!(lost_fields.is_empty(), "{}", lost_fields.join("\n"));
    assert!(stale_clamps.is_empty(), "{}", stale_clamps.join("\n"));
    println!("{source_layouts} additional source layouts to protect {source_turns} retained turns");
    println!("{solver_layouts} generated solver layouts in {turns} turns; {reference_layouts} recording layouts projecting {reference_boxes} boxes");
    for (rule, outcomes) in &rules {
        println!("adapter rule {rule}: {outcomes:?}");
    }
    println!("matched differs unsupported partial derived unit departs recording");
    for (label, rows) in [("file", &file), ("context", &contexts)] {
        for (key, counts) in rows {
            println!("{label} {key} {counts:?}");
        }
    }
    let totals = file
        .values()
        .fold([0; 8], |a, v| std::array::from_fn(|i| a[i] + v[i]));
    assert_eq!(totals.iter().sum::<usize>(), DENOMINATOR.div_ceil(stride));
    assert!(totals[0] > 0);
    println!(
        "total {totals:?}; generated accepted {accepted}/{turns} turns; matched {matched_turns}; unit {unit_turns}"
    );
    if stride == 1 {
        assert!(
            clamp_rows.is_empty(),
            "orphaned clamp verdicts: {:?}",
            clamp_rows.keys()
        );
        assert!(fixture_geometry.is_empty(), "orphaned fixture captures");
        census.print();
        columns.print();
        styles.print();
        let stated = ledger_header(totals, agreements);
        println!("{stated}");
    }
    let _ = unattributed;
    let (acceptance_floor, workload) = if stride == 1 {
        (76_001, (106_134, 115_969, 70_547, 1_047_529))
    } else {
        (3_633, (5_463, 5_804, 3_387, 49_916))
    };
    assert_eq!(
        (solver_layouts, turns, reference_layouts, reference_boxes),
        workload,
        "generated layouts, turns, recording layouts and projected boxes"
    );
    assert!(
        accepted >= acceptance_floor,
        "generated input acceptance fell: {accepted} < {acceptance_floor}"
    );
    if refresh {
        let matched = |text: &str| -> Vec<String> {
            text.lines()
                .skip(1)
                .filter_map(matched_id)
                .map(str::to_owned)
                .collect()
        };
        let written = format!("{}\n{new_rows}", ledger_header(totals, agreements));
        let units = floor::changes(
            expected.iter().filter_map(|row| unit_id(row)),
            current_units.iter().copied(),
            true,
        );
        assert!(units.is_empty(), "unit floor: {}", units.join("\n"));
        // A departure stays one, or comes to match, while `departures.tsv`
        // holds its current first difference and page.
        let departs = floor::changes(
            expected
                .iter()
                .filter_map(|row| departs_id(row))
                .filter(|id| held.contains(id)),
            current_departs.iter().copied(),
            true,
        );
        assert!(
            departs.is_empty(),
            "departure floor: {}",
            departs.join("\n")
        );
        println!("{} stored departures", departures.len());
        if let Err(lost) = floor::refresh_checked(
            &ledger_path(),
            matched,
            &current,
            &written,
            agreements::ledger_losses,
        ) {
            panic!("{}", lost.join("\n"));
        }
        return;
    }
    let is_recorded_row = |row: &&str| !row.starts_with("layout_equality");
    let unit_changes = floor::changes(
        expected
            .iter()
            .step_by(stride)
            .filter(|row| is_recorded_row(row))
            .filter_map(|row| unit_id(row)),
        current_units,
        true,
    );
    assert!(
        unit_changes.is_empty(),
        "unit floor: {}",
        unit_changes.join("\n")
    );
    let floor_changes = floor::changes(
        expected
            .iter()
            .step_by(stride)
            .filter(|row| is_recorded_row(row))
            .filter_map(|row| matched_id(row)),
        current,
        false,
    );
    assert!(floor_changes.is_empty(), "{}", floor_changes.join("\n"));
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
    check(20, false)
}
#[test]
fn recorded_geometry_full() {
    corpus::verify_port_sources();
    check(
        1,
        std::env::var("EXACT_LAYOUT_PARITY_REFRESH").as_deref() == Ok("1"),
    )
}

#[test]
fn seeded_match_swap_is_refused_by_case_name() {
    let case = Case {
        nodes: vec![Node::view(1, None, "width:30px;height:20px".into())],
        expected: vec![(1, [Some(0.), Some(0.), Some(30.), Some(20.), None, None])],
        ..Default::default()
    };
    let mut case = corpus::RecordedCase {
        case,
        ..Default::default()
    };
    let ids = ["recorded/one", "recorded/two"];
    let recorded = ids
        .iter()
        .copied()
        .zip([0., 0.02])
        .map(|(id, shift)| ledger_record(id, &engine::evaluate(&case, shift), None))
        .collect::<Vec<_>>();
    case.case.expected[0].1[0] = Some(0.02);
    let current = ids
        .iter()
        .copied()
        .zip([0., 0.02])
        .filter_map(|(id, shift)| {
            (engine::evaluate(&case, shift) == Outcome::Matched).then_some(id)
        })
        .collect::<Vec<_>>();
    let listed = || recorded.iter().filter_map(|row| matched_id(row));
    assert_eq!(listed().collect::<Vec<_>>(), [ids[0]]);
    assert_eq!(current, [ids[1]]);
    let changes = floor::changes(listed(), current.iter().copied(), false);
    assert_eq!(
        changes,
        [
            "previous match lost: recorded/one",
            "new match requires refresh: recorded/two"
        ]
    );
    assert_eq!(
        floor::changes(listed(), current, true),
        ["previous match lost: recorded/one"]
    );
}
#[test]
fn recorded_fixture_uses_the_viewports_containing_direction() {
    let source = include_str!("../../../kernel/tests/it/fixtures/browser_block_justify.tsv");
    let line = source
        .lines()
        .find(|line| {
            line.split('\t').next() == Some("Chrome 151 block justify absolute rtl normal")
        })
        .unwrap();
    let mut observed =
        corpus::fixture("browser_block_justify.tsv", line, corpus::Variant::Original);
    assert_eq!(engine::evaluate(&observed, 0.), Outcome::Matched);
    observed.case.root_margins = false;
    assert_eq!(
        engine::evaluate(&observed, 0.),
        Outcome::Differs("#1 x expected 700 got 0".into())
    );
}

#[test]
fn comparison_refuses_an_offset() {
    let mut affected = 0;
    let fixture = include_str!("../../../kernel/tests/it/fixtures/browser_block_justify.tsv");
    // The comparator's check needs agreeing rows, not all of them: the first
    // sixteen keep it within the blocking unit's time.
    for line in fixture.lines() {
        if affected == 16 {
            break;
        }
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
fn a_scroll_view_default_belongs_to_physical_overflow_y() {
    use exact_layout::Overflow::{Auto, Visible};
    let cases = [
        ("writing-mode:vertical-rl;overflow-y:visible", [Visible; 2]),
        ("writing-mode:vertical-rl", [Auto; 2]),
        ("writing-mode:vertical-rl;overflow-x:visible", [Auto; 2]),
        ("overflow-y:visible", [Visible; 2]),
        ("", [Auto; 2]),
    ];
    for (css, expected) in cases {
        let table = &mut exact_layout::CalcTable::default();
        let style =
            style::compute_for_node(css, None, table, style::default_overflow("ScrollView"))
                .unwrap();
        assert_eq!(style.style.overflow, expected, "{css}");
    }
}

/// An embedded SVG's default hides each physical axis the author leaves out,
/// before the pair maps to logical axes: a vertical SVG that scrolls on
/// physical x scrolls on its block axis and hides its inline axis.
#[test]
fn svg_overflow_default_fills_the_physical_pair() {
    use exact_layout::Overflow::{Hidden, Scroll, Visible};
    let cases = [
        ("overflow-x:scroll", [Scroll, Hidden]),
        (
            "writing-mode:vertical-rl;overflow-x:scroll",
            [Hidden, Scroll],
        ),
        (
            "writing-mode:vertical-lr;overflow-y:scroll",
            [Scroll, Hidden],
        ),
        ("overflow:visible", [Visible; 2]),
        ("", [Hidden; 2]),
    ];
    for (css, expected) in cases {
        let table = &mut exact_layout::CalcTable::default();
        let style =
            style::compute_for_node(css, None, table, style::default_overflow("Svg")).unwrap();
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

#[test]
fn a_second_difference_loses_an_agreeing_field_by_name() {
    let source = include_str!("../cases/browser_zoom.cases");
    let line = source
        .lines()
        .find(|line| line.starts_with("[\"19/5\""))
        .unwrap();
    let mut case = corpus::rust_case(line);
    case.expected[0].1 = [Some(1.), Some(0.), Some(100.), Some(0.), None, None];
    let id = "browser_zoom.rs/19/5";
    let read = |case: &corpus::RecordedCase| {
        let mut fields = agreements::Fields::default();
        let outcome = engine::fixture_fields(case, 0., None, &mut fields);
        let mut turns = agreements::Turns::default();
        turns.push(0, fields);
        (outcome, turns.encode())
    };
    let (before, old) = read(&case);
    case.nodes[1].css.push_str(";width:99px");
    let (after, new) = read(&case);
    assert_eq!(before, Outcome::Differs("#2 x expected 1 got 0".into()));
    assert_eq!(before, after);
    assert_eq!(
        agreements::Turns::losses(id, &old, &new),
        ["browser_zoom.rs/19/5 turn 0 #2 width"]
    );
}
