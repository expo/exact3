use super::{
    clamp_evidence, clamp_verdicts, column_census, engine, style_census, Case, Digest, Node,
    Outcome,
};
use exact_scene_schema::dom::{PropList, PropValue};
use exact_scene_schema::{NodeType, PropId};
use exact_style_api::css::{Dimension, StyleProps};
use exact_style_api::{
    AlignItems, BorderStyle, Display, FlexDirection, JustifyContent, Overflow, PositionType,
    StyleId, StyleMask,
};
use std::collections::BTreeMap;

/// Minimal DOM operation enum matching the generated layout worlds (no `exact-kernel`).
#[derive(Clone, Debug)]
#[allow(dead_code)]
pub(super) enum Op {
    CreateView {
        id: u32,
        node_type: NodeType,
    },
    DestroyView {
        id: u32,
    },
    SetProp {
        id: u32,
        prop: PropId,
        value: PropValue,
    },
    ClearProp {
        id: u32,
        prop: PropId,
    },
    SetStyle {
        id: u32,
        patch: Box<StyleProps>,
    },
    ClearStyle {
        id: u32,
        mask: StyleMask,
    },
    SetChildren {
        id: u32,
        children: Vec<u32>,
    },
    AttachRoot {
        id: u32,
    },
    DetachRoot {
        id: u32,
    },
}

pub(super) struct DomNode {
    pub(super) node_type: NodeType,
    pub(super) parent: Option<u32>,
    children: Vec<u32>,
    pub(super) props: PropList,
    pub(super) style: StyleProps,
}

impl DomNode {
    pub(super) fn children(&self) -> Vec<u32> {
        self.children.clone()
    }
}

/// Lightweight layout-free DOM replay store for generated layout worlds.
#[derive(Default)]
pub(super) struct Kernel {
    nodes: BTreeMap<u32, DomNode>,
}

impl Kernel {
    pub(super) fn with_monospace() -> Self {
        Self::default()
    }

    pub(super) fn node(&self, id: u32) -> Option<&DomNode> {
        self.nodes.get(&id)
    }

    pub(super) fn apply(&mut self, _gen: u32, _seq: u64, ops: &[Op]) -> Result<(), String> {
        for op in ops {
            match op {
                Op::CreateView { id, node_type } => {
                    self.nodes.insert(
                        *id,
                        DomNode {
                            node_type: *node_type,
                            parent: None,
                            children: Vec::new(),
                            props: PropList::default(),
                            style: StyleProps::default(),
                        },
                    );
                }
                Op::DestroyView { id } => {
                    if let Some(old) = self.nodes.remove(id) {
                        if let Some(pid) = old.parent {
                            if let Some(p) = self.nodes.get_mut(&pid) {
                                p.children.retain(|c| c != id);
                            }
                        }
                        for c in old.children {
                            if let Some(ch) = self.nodes.get_mut(&c) {
                                if ch.parent == Some(*id) {
                                    ch.parent = None;
                                }
                            }
                        }
                    }
                }
                Op::SetProp { id, prop, value } => {
                    if let Some(n) = self.nodes.get_mut(id) {
                        n.props.set(*prop, value.clone());
                    }
                }
                Op::ClearProp { id, prop } => {
                    if let Some(n) = self.nodes.get_mut(id) {
                        n.props.remove(*prop);
                    }
                }
                Op::SetStyle { id, patch } => {
                    if let Some(n) = self.nodes.get_mut(id) {
                        n.style.apply_patch(patch);
                    }
                }
                Op::ClearStyle { id, mask } => {
                    if let Some(n) = self.nodes.get_mut(id) {
                        n.style.clear(*mask);
                    }
                }
                Op::SetChildren { id, children } => {
                    let prev = self
                        .nodes
                        .get(id)
                        .map(|n| n.children.clone())
                        .unwrap_or_default();
                    for c in prev {
                        if let Some(ch) = self.nodes.get_mut(&c) {
                            if ch.parent == Some(*id) {
                                ch.parent = None;
                            }
                        }
                    }
                    for &c in children {
                        if let Some(ch) = self.nodes.get_mut(&c) {
                            ch.parent = Some(*id);
                        }
                    }
                    if let Some(n) = self.nodes.get_mut(id) {
                        n.children = children.clone();
                    }
                }
                Op::AttachRoot { .. } | Op::DetachRoot { .. } => {}
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Comparison {
    Geometry,
    Baseline,
}
struct ProofCounts {
    world: World,
    first: Vec<Op>,
    rounds: usize,
}
fn compare(
    _: &str,
    _: u64,
    rounds: usize,
    world: World,
    first: Vec<Op>,
    _: Comparison,
) -> ProofCounts {
    ProofCounts {
        world,
        first,
        rounds,
    }
}
include!(concat!(env!("OUT_DIR"), "/generators.rs"));

pub struct Reading {
    pub fields: super::agreements::Turns,
    pub context: String,
    pub outcome: Outcome,
    /// The digest of the first differing turn's browser page.
    pub difference_page: Option<u64>,
    pub accepted: usize,
    pub recording_turns: usize,
    pub recording_comparison: bool,
    pub clamp_verdict: Option<clamp_verdicts::Row>,
    pub matched: usize,
    pub units: usize,
    pub turns: usize,
    pub layouts: usize,
    pub reference_layouts: usize,
    pub reference_boxes: usize,
    pub source_layouts: usize,
    pub source_turns: usize,
    pub most_layouts_per_turn: usize,
    pub digest: Digest,
    pub columns: column_census::Uses,
    pub styles: style_census::Uses,
}

struct Publication {
    frames: Result<engine::Frames, Outcome>,
    clamp_input: Option<u64>,
    controls: clamp_evidence::Controls,
}

/// Both comparison modes use the same document settings. Keep only the current
/// seed's distinct node lists, and compare each turn to its own kernel frames.
#[derive(Default)]
pub struct Replay {
    seed: Option<(String, u64)>,
    encoding: super::replaced_inputs::Source,
    publications: std::collections::HashMap<Vec<Node>, Publication>,
}

impl Replay {
    pub fn run(
        &mut self,
        world: (&str, u64, usize, bool),
        observe_columns: bool,
        stored: Option<&clamp_verdicts::Row>,
        measurements: Option<&BTreeMap<usize, Vec<super::superseded::Measurement>>>,
    ) -> Reading {
        let inputs = self.start(world);
        let mut source_fields = BTreeMap::new();
        let mut source_layouts = 0;
        if self.encoding.has_held_turns() {
            let (family, seed, rounds, baseline) = world;
            walk_source(family, seed, rounds, baseline, |turn, case, expected| {
                if case.input_encoding == super::replaced_inputs::Encoding::Kernel {
                    let frames = self
                        .publication(case)
                        .frames
                        .as_ref()
                        .expect("held source layout");
                    let mut fields = super::agreements::Fields::default();
                    engine::compare_fields(case, &expected(), frames, 0., &mut fields);
                    source_fields.insert(turn, fields);
                    source_layouts += case.layout_starts.get();
                }
            });
        }
        judge(
            self,
            inputs,
            observe_columns,
            stored,
            measurements,
            source_fields,
            source_layouts,
        )
    }

    pub fn controls(&mut self, world: (&str, u64, usize, bool)) -> Option<clamp_verdicts::Row> {
        let mut evidence = clamp_verdicts::Turns::default();
        let inputs = self.start(world);
        walk_world(inputs, self.encoding, |turn, k, case, _| {
            if case.input_encoding == super::replaced_inputs::Encoding::Kernel
                || !case.recording_clamp
            {
                return;
            }
            let publication = self.publication(&case);
            let (Ok(frames), Some(_)) = (&publication.frames, publication.clamp_input) else {
                return;
            };
            let result = engine::compare(&case, &kernel_frames(k, &case.nodes), frames, 0.);
            publication.observe(
                &mut evidence,
                clamp_verdicts::Source::Controls,
                turn,
                &case,
                &result,
            );
        });
        evidence.finish()
    }

    fn start(&mut self, world: (&str, u64, usize, bool)) -> ProofCounts {
        let (family, seed, rounds, baseline) = world;
        let encoding = super::replaced_inputs::world(family, seed, baseline);
        if self.encoding != encoding
            || !self
                .seed
                .as_ref()
                .is_some_and(|(f, n)| f == family && *n == seed)
        {
            self.encoding = encoding;
            self.publications.clear();
            self.seed = Some((family.into(), seed));
        }
        inputs(family, seed, rounds, baseline)
    }

    fn publication(&mut self, case: &Case) -> &mut Publication {
        if !self.publications.contains_key(&case.nodes) {
            let frames = engine::frames(case);
            let clamp_input = frames.as_ref().ok().and_then(|f| f.clamp_input(case));
            self.publications.insert(
                case.nodes.clone(),
                Publication {
                    frames,
                    clamp_input,
                    controls: Default::default(),
                },
            );
        }
        self.publications.get_mut(&case.nodes).unwrap()
    }
}

impl Publication {
    fn observe(
        &mut self,
        evidence: &mut clamp_verdicts::Turns,
        source: clamp_verdicts::Source<'_>,
        turn: usize,
        case: &Case,
        result: &Outcome,
    ) -> bool {
        self.clamp_input.is_some_and(|input| {
            evidence.observe(source, turn, result, input, |difference| {
                let frames = self.frames.as_ref().expect("clamp geometry was published");
                self.controls
                    .observed(case, &engine::Solved::from_frames(frames), difference)
                    .cause
                    .is_some()
            })
        })
    }
}

fn inputs(family: &str, seed: u64, rounds: usize, baseline: bool) -> ProofCounts {
    let mode = if baseline {
        Comparison::Baseline
    } else {
        Comparison::Geometry
    };
    match family {
        "random" => run_random(seed, rounds, mode),
        "panes" => run_panes_counted(seed, rounds, mode),
        "multicol" => run_multicol_counted(seed, mode),
        _ => unreachable!(),
    }
}

/// Visits each turn of a world: its number, the kernel after it and the case
/// drawn from that kernel.
fn walk_world(
    ProofCounts {
        mut world,
        first,
        rounds,
    }: ProofCounts,
    encoding: super::replaced_inputs::Source,
    mut visit: impl FnMut(usize, &Kernel, Case, bool),
) {
    let mut k = Kernel::with_monospace();
    k.apply(0, 0, &first).unwrap();
    let mut applied = 1;
    for turn in 0..=rounds {
        if turn > 0 {
            world.mutate();
        }
        let changed = turn == 0 || world.log[applied..].iter().any(|batch| !batch.is_empty());
        for batch in &world.log[applied..] {
            k.apply(0, applied as u64, batch).unwrap();
            applied += 1;
        }
        visit(turn, &k, encoding.at(turn).apply(kernel_case(&k)), changed);
    }
}

/// One turn's case of a generated world, without its frames; the world is
/// walked no further.
pub fn walk_to(
    family: &str,
    seed: u64,
    rounds: usize,
    baseline: bool,
    turn: usize,
    visit: impl FnOnce(&Case),
) {
    let kernel = kernel_at((family, seed, rounds, baseline), turn);
    visit(&super::replaced_inputs::Encoding::Web.apply(kernel_case(&kernel)));
}

pub(super) fn kernel_at(world: (&str, u64, usize, bool), turn: usize) -> Kernel {
    let (family, seed, rounds, baseline) = world;
    let ProofCounts {
        mut world, first, ..
    } = inputs(family, seed, rounds, baseline);
    let mut k = Kernel::with_monospace();
    k.apply(0, 0, &first).unwrap();
    let mut applied = 1;
    for t in 0..=turn {
        if t > 0 {
            world.mutate();
        }
        for batch in &world.log[applied..] {
            k.apply(0, applied as u64, batch).unwrap();
            applied += 1;
        }
    }
    k
}

/// Each turn of a generated world with its case and the recording's frames.
pub fn walk(
    family: &str,
    seed: u64,
    rounds: usize,
    baseline: bool,
    mut visit: impl FnMut(usize, &Case, &dyn Fn() -> super::Expected),
) {
    walk_world(
        inputs(family, seed, rounds, baseline),
        Default::default(),
        |turn, _k, case, _| visit(turn, &case, &|| case_frames(&case)),
    );
}

/// Visit the retained source when independently checking its protected fields.
pub(super) fn walk_source(
    family: &str,
    seed: u64,
    rounds: usize,
    baseline: bool,
    mut visit: impl FnMut(usize, &Case, &dyn Fn() -> super::Expected),
) {
    walk_world(
        inputs(family, seed, rounds, baseline),
        super::replaced_inputs::world(family, seed, baseline),
        |turn, _k, case, _| visit(turn, &case, &|| case_frames(&case)),
    );
}

fn dimension(d: &Dimension) -> String {
    match d {
        Dimension::Points(x) => format!("{x}px"),
        Dimension::Percent(x) => format!("{x}%"),
        Dimension::Auto => "auto".into(),
        _ => panic!("new generated dimension {d:?}"),
    }
}
fn declarations(s: &StyleProps) -> String {
    let mut rows = Vec::new();
    for id in s.mask.iter() {
        use StyleId::*;
        let v = match id {
            Width => dimension(&s.width),
            Height => dimension(&s.height),
            MinHeight => dimension(&s.min_height),
            MaxWidth => dimension(&s.max_width),
            PaddingLeft => dimension(&s.padding_left),
            PaddingTop => dimension(&s.padding_top),
            MarginTop => dimension(&s.margin_top),
            MarginLeft => dimension(&s.margin_left),
            FlexBasis => dimension(&s.flex_basis),
            Left => dimension(&s.left),
            Right => dimension(&s.right),
            Top => dimension(&s.top),
            Bottom => dimension(&s.bottom),
            FlexGrow => s.flex_grow.to_string(),
            FlexShrink => s.flex_shrink.to_string(),
            Display => s.display.name().into(),
            FlexDirection => s.flex_direction.name().into(),
            JustifyContent => s.justify_content.name().into(),
            AlignItems => s.align_items.name().into(),
            PositionType => s.position_type.name().into(),
            OverflowY => s.overflow_y.name().into(),
            RowGap => s.row_gap.to_string(),
            ColumnGap => s.column_gap.to_string(),
            ColumnCount => s.column_count.to_string(),
            ColumnWidth => dimension(&s.rare.column_width),
            ColumnFill => s.column_fill.name().into(),
            BreakBefore => s.break_before.name().into(),
            BreakInside => s.break_inside.name().into(),
            BorderWidthTop => s.border_width_top.to_string(),
            BorderWidthRight => s.border_width_right.to_string(),
            BorderWidthBottom => s.border_width_bottom.to_string(),
            BorderWidthLeft => s.border_width_left.to_string(),
            BorderStyleTop => s.border_style_top.name().into(),
            BorderStyleRight => s.border_style_right.name().into(),
            BorderStyleBottom => s.border_style_bottom.name().into(),
            BorderStyleLeft => s.border_style_left.name().into(),
            Widows => s.widows.to_string(),
            Orphans => s.orphans.to_string(),
            FontSize => s.font_size.to_string(),
            LineClamp => s.line_clamp.to_string(),
            _ => panic!("unmapped generator row {id:?}"),
        };
        let name = if id == StyleId::PositionType {
            "position".into()
        } else {
            id.name().replace('_', "-")
        };
        rows.push(format!("{name}:{v}"));
    }
    rows.join(";")
}

pub(super) fn document_case() -> Case {
    Case {
        offer: super::definite(320., 480.),
        advance: 0.6,
        root_margins: true,
        kernel_publication: true,
        inherit_button_font: true,
        flex_root_in_viewport: true,
        // The source compares the incremental and reference publications
        // bit for bit; any difference is a difference here too.
        rule: super::ComparisonRule::Exact,
        ..Default::default()
    }
}

pub(super) fn kernel_case(k: &Kernel) -> Case {
    let mut case = super::replaced_inputs::Encoding::Kernel.apply(document_case());
    let mut stack = vec![1];
    while let Some(id) = stack.pop() {
        let n = k.node(id).unwrap();
        case.recording_clamp |= n.style.line_clamp > 0;
        stack.extend(n.children().into_iter().rev());
        case.nodes.push(Node {
            id,
            parent: n.parent,
            kind: n.node_type.name().into(),
            css: declarations(&n.style),
            text: n.props.str(PropId::Text).unwrap_or("").into(),
        });
    }
    case
}

fn case_frames(case: &Case) -> super::Expected {
    let mut probe = super::attribution::clone_case(case);
    probe.layout_starts = Default::default();
    let Ok(solved) = engine::solved(&probe) else {
        return case.nodes.iter().map(|n| (n.id, [None; 6])).collect();
    };
    case.nodes
        .iter()
        .map(|n| {
            let fields = solved
                .nodes
                .get(&n.id)
                .map(|g| g.0.map(Some))
                .unwrap_or([Some(0.); 6]);
            (n.id, fields)
        })
        .collect()
}

fn kernel_frames(k: &Kernel, _nodes: &[Node]) -> super::Expected {
    case_frames(&kernel_case(k))
}

fn judge(
    replay: &mut Replay,
    inputs: ProofCounts,
    observe_columns: bool,
    stored: Option<&clamp_verdicts::Row>,
    measurements: Option<&BTreeMap<usize, Vec<super::superseded::Measurement>>>,
    mut source_fields: BTreeMap<usize, super::agreements::Fields>,
    source_layouts: usize,
) -> Reading {
    let source_turns = source_fields.len();
    let mut fields = super::agreements::Turns::default();
    let mut evidence = clamp_verdicts::Turns::default();
    let mut first_pending = None;
    let mut first_missing = None;
    let mut first_partial = None;
    let mut first_unit = None;
    let mut first_difference = None;
    let mut difference_page = None;
    let mut digest = Digest::new();
    let mut accepted = 0;
    let mut matched = 0;
    let mut units = 0;
    let mut visited = 0;
    let mut layouts = 0;
    let (mut reference_layouts, mut reference_boxes) = (0, 0);
    let mut most_layouts_per_turn = 0;
    let mut recording_turns = 0;
    let mut recording_difference = false;
    let mut context = String::new();
    let mut columns = column_census::Uses::default();
    let mut styles = style_census::Uses::default();
    let mut style_reader = style_census::Reader::default();
    let mut reference = None;
    walk_world(inputs, Default::default(), |turn, k, case, changed| {
        if changed {
            reference = None;
        }
        visited += 1;
        if observe_columns {
            columns.extend(column_census::Uses::read(&case));
            styles.extend(style_reader.read(&case, |_| false));
        }
        if turn == 0 {
            context = engine::context(&case).to_string();
        }
        let retained = source_fields.remove(&turn);
        let mut agreeing = super::agreements::Fields::default();
        let mut expected = || {
            reference_layouts += 1;
            reference_boxes += case.nodes.len();
            case_frames(&case)
        };
        let publication = replay.publication(&case);
        let result = match &publication.frames {
            Ok(frames) => engine::compare_fields(
                &case,
                reference.get_or_insert_with(&mut expected),
                frames,
                0.,
                &mut agreeing,
            ),
            Err(outcome) => outcome.clone(),
        };
        if let Some(rows) = measurements.and_then(|m| m.get(&turn)) {
            assert!(
                retained.is_none(),
                "a held source turn cannot be superseded"
            );
            super::superseded::enforce(
                turn,
                &case,
                reference
                    .as_ref()
                    .expect("protected turn lost its recording"),
                publication
                    .frames
                    .as_ref()
                    .expect("protected turn lost its layout"),
                &mut agreeing,
                rows,
            )
            .expect("protected publication must agree with its pinned reading");
        }
        let held = retained.is_some();
        fields.push(turn, retained.unwrap_or(agreeing));
        let recording_only = publication.observe(
            &mut evidence,
            clamp_verdicts::Source::Stored(stored),
            turn,
            &case,
            &result,
        );
        if held && first_difference.is_none() {
            if let Outcome::Unsupported(reason) = &result {
                first_pending.get_or_insert_with(|| {
                    (
                        engine::context(&case).to_owned(),
                        Outcome::Unsupported(format!("turn {turn} product input: {reason}")),
                    )
                });
            }
        }
        layouts += case.layout_starts.get();
        most_layouts_per_turn = most_layouts_per_turn.max(case.layout_starts.get());
        recording_turns += usize::from(recording_only);
        if !matches!(result, Outcome::Unsupported(_)) {
            accepted += 1;
        }
        if result == Outcome::Matched && !recording_only {
            matched += 1;
        }
        if matches!(result, Outcome::Unit(_)) {
            units += 1;
        }
        digest.outcome(&result);
        match result {
            Outcome::Differs(why) => {
                if first_difference.is_none() {
                    recording_difference = recording_only;
                    difference_page =
                        Some(super::departures::digest(&super::departures::page(&case)));
                }
                first_difference.get_or_insert_with(|| {
                    (
                        engine::context(&case).to_owned(),
                        Outcome::Differs(format!("turn {turn} {why}")),
                    )
                });
            }
            Outcome::Unsupported(why) => {
                first_missing.get_or_insert_with(|| {
                    (engine::context(&case).to_owned(), Outcome::Unsupported(why))
                });
            }
            Outcome::Partial(why) => {
                first_partial.get_or_insert_with(|| {
                    (
                        engine::context(&case).to_owned(),
                        Outcome::Partial(format!("turn {turn} {why}")),
                    )
                });
            }
            Outcome::Unit(why) => {
                first_unit.get_or_insert_with(|| {
                    (
                        engine::context(&case).to_owned(),
                        Outcome::Unit(format!("turn {turn} {why}")),
                    )
                });
            }
            Outcome::Matched => (),
            Outcome::Derived(why) => panic!("a generated world derives no field: {why}"),
            Outcome::Recording(_) => unreachable!("classified after comparing all turns"),
            Outcome::Departs(why) => panic!("a turn is never classified a departure: {why}"),
        }
    });
    let (context, outcome) = first_difference
        .or(first_pending)
        .or(first_missing)
        .or(first_partial)
        .or(first_unit)
        .unwrap_or((context, Outcome::Matched));
    let recorded = match &outcome {
        Outcome::Differs(_) => recording_difference,
        Outcome::Matched => recording_turns > 0,
        _ => false,
    };
    Reading {
        fields,
        clamp_verdict: evidence.finish(),
        recording_comparison: recorded,
        recording_turns,
        context,
        outcome,
        difference_page,
        accepted,
        matched,
        units,
        turns: visited,
        layouts,
        most_layouts_per_turn,
        reference_layouts,
        reference_boxes,
        source_turns,
        source_layouts,
        digest,
        columns,
        styles,
    }
}

#[cfg(test)]
fn sized_kernel(width: f32, height: Dimension, child: Option<(f32, f32)>) -> Kernel {
    let set_style = |id, width, height, border| {
        let mut patch = StyleProps::default();
        patch.width = Dimension::Points(width);
        patch.height = height;
        patch.flex_shrink = 0.;
        patch.display = Display::Flex;
        patch.border_width_left = border;
        patch.border_style_left = BorderStyle::Solid;
        for id in [
            StyleId::Width,
            StyleId::Height,
            StyleId::FlexShrink,
            StyleId::Display,
            StyleId::BorderWidthLeft,
            StyleId::BorderStyleLeft,
        ] {
            patch.mask.set(id);
        }
        Op::SetStyle {
            id,
            patch: Box::new(patch),
        }
    };
    let create = |id| Op::CreateView {
        id,
        node_type: NodeType::View,
    };
    let mut ops = vec![
        create(1),
        set_style(1, width, height, 3.),
        Op::AttachRoot { id: 1 },
    ];
    if let Some((width, height)) = child {
        ops.extend([
            create(2),
            set_style(2, width, Dimension::Points(height), 0.),
            Op::SetChildren {
                id: 1,
                children: vec![2],
            },
        ]);
    }
    let mut k = Kernel::with_monospace();
    k.apply(0, 0, &ops).unwrap();
    k
}

#[cfg(test)]
fn evaluate(case: &Case) -> Outcome {
    engine::with_expected(case, 0., || case.expected.clone())
}

#[test]
fn generated_line_metrics_keep_the_measured_total_height() {
    let mut k = Kernel::with_monospace();
    let mut style = StyleProps::default();
    style.display = Display::Block;
    style.width = Dimension::Points(6.);
    style.font_size = 10.;
    for property in [StyleId::Display, StyleId::Width, StyleId::FontSize] {
        style.mask.set(property);
    }
    k.apply(
        0,
        0,
        &[
            Op::CreateView {
                id: 1,
                node_type: NodeType::Text,
            },
            Op::SetStyle {
                id: 1,
                patch: Box::new(style),
            },
            Op::SetProp {
                id: 1,
                prop: PropId::Text,
                value: "x".into(),
            },
            Op::AttachRoot { id: 1 },
        ],
    )
    .unwrap();
    let mut case = kernel_case(&k);
    case.expected = kernel_frames(&k, &case.nodes);
    assert_eq!(case.expected[0].1, [0., 0., 6., 12., 6., 12.].map(Some));
    assert_eq!(evaluate(&case), Outcome::Matched);
    case.kernel_publication = false;
    assert_eq!(
        evaluate(&case),
        Outcome::Differs("#1 height expected 12 got 12.015625".into())
    );
}

#[test]
fn generated_scroll_extent_uses_the_padding_edge_origin() {
    let k = sized_kernel(20., Dimension::Points(20.), Some((50., 30.)));
    let mut case = kernel_case(&k);
    case.expected = kernel_frames(&k, &case.nodes);
    assert_eq!(case.expected[0].1, [0., 0., 23., 20., 50., 30.].map(Some));
    assert_eq!(case.expected[1].1[4..], [Some(50.), Some(30.)]);
    assert_eq!(evaluate(&case), Outcome::Matched);
    case.expected[0].1[4] = Some(49.);
    assert_eq!(
        evaluate(&case),
        Outcome::Differs("#1 content-width expected 49 got 50".into())
    );
}

/// A recorded scroll size agrees with every extent the browser's getter
/// reports as the same whole pixel, a half going up. Seeds: the extents one
/// unit outside each end of that pixel differ, and so does a frame edge one
/// unit away.
#[test]
fn a_scroll_size_compares_as_the_browser_reports_it() {
    let k = sized_kernel(20., Dimension::Points(20.), Some((50., 30.)));
    let mut case = kernel_case(&k);
    case.expected = kernel_frames(&k, &case.nodes);
    for (recorded, agrees) in [
        (49.484375, false),
        (49.5, true),
        (50.484375, true),
        (50.5, false),
    ] {
        case.expected[0].1[4] = Some(recorded);
        assert_eq!(evaluate(&case) == Outcome::Matched, agrees, "{recorded}");
    }
    assert_eq!(
        evaluate(&case),
        Outcome::Differs("#1 content-width expected 50.5 got 50".into())
    );
    case.expected[0].1[4] = Some(50.484375);
    case.expected[0].1[2] = Some(23.015625);
    assert_eq!(
        evaluate(&case),
        Outcome::Differs("#1 width expected 23.015625 got 23".into())
    );
}

#[test]
fn generated_reference_keeps_its_raw_empty_extent_and_authored_percent() {
    let k = sized_kernel(20., Dimension::Points(20.), None);
    let case = kernel_case(&k);
    let expected = kernel_frames(&k, &case.nodes);
    assert_eq!(expected[0].1, [0., 0., 23., 20., 20., 20.].map(Some));
    assert_eq!(
        engine::with_expected(&case, 0., || expected),
        Outcome::Matched
    );

    let k = sized_kernel(20., Dimension::Percent(45.), None);
    let case = kernel_case(&k);
    let expected = kernel_frames(&k, &case.nodes);
    assert_eq!(expected[0].1[3], Some(216.));
    assert_eq!(
        engine::with_expected(&case, 0., || expected),
        Outcome::Matched
    );
}

#[test]
fn generated_root_keeps_the_kernel_margin_offset() {
    let nodes = vec![
        Node::view(
            1,
            None,
            "width:100px;height:40px;margin-top:10px;margin-left:auto;margin-right:auto".into(),
        ),
        Node::view(2, Some(1), "width:20px;height:20px".into()),
    ];
    let case = Case {
        nodes,
        root_margins: true,
        offer: super::definite(320., 480.),
        expected: vec![
            (
                1,
                [Some(110.), Some(10.), Some(100.), Some(40.), None, None],
            ),
            (2, [Some(110.), Some(10.), Some(20.), Some(20.), None, None]),
        ],
        ..Default::default()
    };
    assert_eq!(evaluate(&case), Outcome::Matched);
    let mut seeded = case;
    seeded.root_margins = false;
    assert_eq!(
        evaluate(&seeded),
        Outcome::Differs("#1 x expected 110 got 0".into())
    );
}

#[test]
fn generated_static_root_contains_its_positioned_child() {
    let mut k = sized_kernel(40., Dimension::Points(40.), Some((10., 10.)));
    let mut style = StyleProps::default();
    style.position_type = PositionType::Absolute;
    style.left = Dimension::Points(50.);
    style.top = Dimension::Points(7.);
    for id in [StyleId::PositionType, StyleId::Left, StyleId::Top] {
        style.mask.set(id);
    }
    k.apply(
        0,
        1,
        &[Op::SetStyle {
            id: 2,
            patch: Box::new(style),
        }],
    )
    .unwrap();
    let mut case = kernel_case(&k);
    case.expected = kernel_frames(&k, &case.nodes);
    let authored = case.expected[1].1;
    assert_eq!(authored[..4], [Some(53.), Some(7.), Some(10.), Some(10.)]);
    // Isolate placement from overflow, which the viewport also owns.
    for (_, fields) in &mut case.expected {
        fields[4..].fill(None);
    }
    assert_eq!(evaluate(&case), Outcome::Matched);
}

#[test]
fn generated_relative_root_is_placed_by_its_margins() {
    let mut k = sized_kernel(20., Dimension::Points(20.), None);
    let mut style = StyleProps::default();
    style.position_type = PositionType::Relative;
    style.left = Dimension::Points(13.);
    style.top = Dimension::Points(7.);
    for id in [StyleId::PositionType, StyleId::Left, StyleId::Top] {
        style.mask.set(id);
    }
    k.apply(
        0,
        1,
        &[Op::SetStyle {
            id: 1,
            patch: Box::new(style),
        }],
    )
    .unwrap();
    let mut case = kernel_case(&k);
    case.expected = kernel_frames(&k, &case.nodes);
    assert_eq!(evaluate(&case), Outcome::Matched);
}

#[test]
fn generated_scroll_extents_use_the_direction_and_both_border_edges() {
    for direction in ["ltr", "rtl"] {
        let mut case = document_case();
        case.nodes.push(Node::view(1, None, format!("direction:{direction};width:20px;height:30px;border-width-right:3px;border-style-right:solid;border-width-bottom:4px;border-style-bottom:solid;padding-left:2px")));
        let solved = engine::solved(&case).expect("horizontal scroll projection");
        assert_eq!(solved.nodes[&1].0[2..], [25., 34., 22., 30.]);
        case.nodes[0].css.push_str(";writing-mode:vertical-rl");
        assert!(
            matches!(engine::solved(&case), Err(Outcome::Unsupported(reason)) if reason == "UnsupportedWritingMode")
        );
    }
}

#[test]
fn the_static_flex_position_aligns_the_final_auto_width() {
    let case = Case {
        nodes: vec![
            Node::view(
                1,
                None,
                "display:flex;position:relative;justify-content:flex-end;width:320px;height:80px"
                    .into(),
            ),
            Node::view(
                2,
                Some(1),
                "position:absolute;top:0;height:10px;max-width:125px".into(),
            ),
            Node::view(3, Some(2), "width:30px;height:10px".into()),
        ],
        expected: vec![
            (1, [Some(0.), Some(0.), Some(320.), Some(80.), None, None]),
            (2, [Some(290.), Some(0.), Some(30.), Some(10.), None, None]),
            (3, [Some(290.), Some(0.), Some(30.), Some(10.), None, None]),
        ],
        flex_root_in_viewport: true,
        ..Default::default()
    };
    assert_eq!(evaluate(&case), Outcome::Matched);
}

#[test]
fn generated_hidden_subtree_keeps_zero_geometry_at_its_parent_origin() {
    let mut k = sized_kernel(40., Dimension::Points(40.), Some((20., 20.)));
    let mut root = StyleProps::default();
    root.display = Display::Block;
    root.margin_top = Dimension::Points(9.);
    root.margin_left = Dimension::Points(7.);
    for id in [StyleId::Display, StyleId::MarginTop, StyleId::MarginLeft] {
        root.mask.set(id);
    }
    let mut hidden = StyleProps::default();
    hidden.display = Display::None;
    hidden.mask.set(StyleId::Display);
    k.apply(
        0,
        1,
        &[
            Op::CreateView {
                id: 3,
                node_type: NodeType::View,
            },
            Op::SetStyle {
                id: 1,
                patch: Box::new(root),
            },
            Op::SetStyle {
                id: 2,
                patch: Box::new(hidden),
            },
            Op::SetChildren {
                id: 2,
                children: vec![3],
            },
        ],
    )
    .unwrap();
    let mut case = kernel_case(&k);
    case.expected = kernel_frames(&k, &case.nodes);
    assert_eq!(evaluate(&case), Outcome::Matched);
    case.expected.remove(0);
    case.kernel_publication = false;
    assert_eq!(
        evaluate(&case),
        Outcome::Differs("#2 x expected 7 got absent".into())
    );
    case.kernel_publication = true;
    case.expected[1].1[4] = Some(1.);
    assert_eq!(
        evaluate(&case),
        Outcome::Differs("#3 content-width expected 1 got 0".into())
    );
}

#[test]
fn a_later_difference_outranks_a_held_turn_refusal() {
    // Limit this generated document to the refusal at turn 2, then include later turns.
    let replay = |rounds| {
        Replay::default()
            .run(("random", 0x2d, rounds, true), false, None, None)
            .outcome
    };
    assert!(
        matches!(replay(2), Outcome::Unsupported(why) if why.starts_with("turn 2 product input:"))
    );
    assert!(matches!(
        replay(40),
        Outcome::Differs(_) | Outcome::Unsupported(_)
    ));
}

#[test]
fn unchanged_first_difference_cannot_hide_a_later_turn_change() {
    let record = |later| {
        let first = Outcome::Differs("first geometry differs".into());
        let mut digest = Digest::new();
        digest.outcome(&first);
        digest.outcome(&later);
        super::ledger_record("world", &first, Some(&digest))
    };
    let matching = record(Outcome::Matched);
    let differing = record(Outcome::Differs("later geometry differs".into()));
    assert_ne!(matching, differing);
    assert_ne!(
        differing,
        record(Outcome::Unsupported("later input".into()))
    );
}

/// Prints one generated world's case at one turn, with the recording's frame
/// a node (x, y, width, height, content width, content height) and the
/// replay's outcome: where a reduction to a browser control starts. Set
/// `EXACT_PARITY_WORLD` to `<family> <hex seed> <turn> <baseline|geometry>`.
#[test]
#[ignore = "an instrument: set EXACT_PARITY_WORLD"]
fn print_world_turn() {
    let spec = std::env::var("EXACT_PARITY_WORLD").expect("set EXACT_PARITY_WORLD");
    let fields: Vec<&str> = spec.split_whitespace().collect();
    let [family, seed, turn, mode] = fields[..] else {
        panic!("expected <family> <hex seed> <turn> <baseline|geometry>")
    };
    let seed = u64::from_str_radix(seed, 16).unwrap();
    let turn: usize = turn.parse().unwrap();
    let mode = if mode == "baseline" {
        Comparison::Baseline
    } else {
        Comparison::Geometry
    };
    let ProofCounts {
        mut world, first, ..
    } = match family {
        "random" => run_random(seed, 40, mode),
        "panes" => run_panes_counted(seed, 40, mode),
        _ => run_multicol_counted(seed, mode),
    };
    let mut k = Kernel::with_monospace();
    k.apply(0, 0, &first).unwrap();
    let mut applied = 1;
    for t in 0..=turn {
        if t > 0 {
            world.mutate();
        }
        for batch in &world.log[applied..] {
            k.apply(0, applied as u64, batch).unwrap();
            applied += 1;
        }
    }
    let case = kernel_case(&k);
    let expected = kernel_frames(&k, &case.nodes);
    for (n, (_, frame)) in case.nodes.iter().zip(&expected) {
        println!(
            "{} parent={:?} {} css={} text={:?} recorded={:?}",
            n.id, n.parent, n.kind, n.css, n.text, frame
        );
    }
    println!(
        "{:?}",
        engine::with_expected(&case, 0., || kernel_frames(&k, &case.nodes))
    );
    let page = super::departures::page(&case);
    println!("page {:016x} {page}", super::departures::digest(&page));
}

/// The shortest paragraph that shows the integer line limit: two words in a
/// box that holds one a line. The recording and the solver keep the first
/// line. The pinned browser draws both, 38.40625 px, with the limit and
/// without it; which of the two a paragraph follows is the paragraph
/// contract's to say (`AWAITED.md`, `random/000001e6`).
#[test]
fn an_integer_line_limit_keeps_one_line_of_two_words() {
    let mut style = StyleProps::default();
    style.display = Display::Block;
    style.width = Dimension::Points(20.);
    style.line_clamp = 1;
    for id in [StyleId::Display, StyleId::Width, StyleId::LineClamp] {
        style.mask.set(id);
    }
    let mut k = Kernel::with_monospace();
    k.apply(
        0,
        0,
        &[
            Op::CreateView {
                id: 1,
                node_type: NodeType::Text,
            },
            Op::SetStyle {
                id: 1,
                patch: Box::new(style),
            },
            Op::SetProp {
                id: 1,
                prop: PropId::Text,
                value: "a b".into(),
            },
            Op::AttachRoot { id: 1 },
        ],
    )
    .unwrap();
    let mut case = kernel_case(&k);
    case.expected = kernel_frames(&k, &case.nodes);
    assert_eq!(evaluate(&case), Outcome::Matched);
    case.nodes[0].css = case.nodes[0].css.replace(";line-clamp:1", "");
    assert_eq!(
        evaluate(&case),
        Outcome::Differs("#1 height expected 19.203125 got 38.40625".into())
    );
}

#[test]
fn standard_paragraph_clamp_matches_the_recorded_text_measurement() {
    for width in [24., 36.] {
        for limit in [1, 2, 8] {
            let mut style = StyleProps::default();
            style.display = Display::Block;
            style.width = Dimension::Points(width);
            style.font_size = 10.;
            style.line_clamp = limit;
            for id in [
                StyleId::Display,
                StyleId::Width,
                StyleId::FontSize,
                StyleId::LineClamp,
            ] {
                style.mask.set(id);
            }
            let mut k = Kernel::with_monospace();
            k.apply(
                0,
                0,
                &[
                    Op::CreateView {
                        id: 1,
                        node_type: NodeType::Text,
                    },
                    Op::SetStyle {
                        id: 1,
                        patch: Box::new(style),
                    },
                    Op::SetProp {
                        id: 1,
                        prop: PropId::Text,
                        value: "xx xx xx xx xx".into(),
                    },
                    Op::AttachRoot { id: 1 },
                ],
            )
            .unwrap();
            let mut case = kernel_case(&k);
            case.expected = kernel_frames(&k, &case.nodes);
            assert_eq!(evaluate(&case), Outcome::Matched, "{width}px {limit} lines");
            if limit == 1 {
                case.nodes[0].css = case.nodes[0]
                    .css
                    .split(';')
                    .filter(|d| !d.starts_with("line-clamp:"))
                    .collect::<Vec<_>>()
                    .join(";");
                assert!(
                    matches!(evaluate(&case), Outcome::Differs(why) if why.contains("height")),
                    "lost line limit at {width}px"
                );
            }
        }
    }
}

#[test]
fn hidden_frame_keeps_its_parents_unbroken_column_origin() {
    let draw = super::attribution::draw(
        "hidden column origin",
        ("multicol", 0xe4, 30, true),
        4,
        None,
    );
    let solved = engine::solved(&draw.case).unwrap();
    let hidden = 27;
    let recorded = draw.expected.iter().find(|row| row.0 == hidden).unwrap().1;
    assert_eq!(&recorded[..4], &[Some(0.), Some(73.5), Some(0.), Some(0.)]);
    assert_eq!(&solved.nodes[&hidden].0[..4], &[0., 73.5, 0., 0.]);
    assert_eq!(&solved.nodes[&18].0[..2], &[164., 42.5]);
}
