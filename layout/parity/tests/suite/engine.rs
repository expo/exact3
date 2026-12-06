use super::{style::*, Case, ComparisonRule, Outcome};
use exact_layout::*;
use std::{
    collections::{HashMap, HashSet},
    panic::{catch_unwind, AssertUnwindSafe},
    rc::Rc,
};

pub fn missing_kind(kind: &str) -> Option<&'static str> {
    match kind {
        "View" | "Text" | "ScrollView" => None,
        "Canvas" | "Svg" | "WebView" | "Video" | "Image" => Some("replaced-leaf"),
        "TextInput" | "Pressable" | "Control" => Some("control"),
        kind => panic!("unmapped node kind {kind}"),
    }
}

pub fn context(case: &Case) -> &'static str {
    if case.paint.is_some() {
        return "other";
    }
    if case
        .nodes
        .iter()
        .any(|n| missing_kind(&n.kind) == Some("control"))
    {
        return "controls";
    }
    if case
        .nodes
        .iter()
        .any(|n| missing_kind(&n.kind) == Some("replaced-leaf"))
    {
        return "replaced";
    }
    let has = |key| {
        case.nodes
            .iter()
            .any(|n| n.css.split(';').any(|d| d.starts_with(key)))
    };
    if has("position:sticky") {
        "sticky"
    } else if has("column-count:") || has("column-width:") {
        "columns"
    } else if has("position:absolute") || has("position:fixed") {
        "positioned"
    } else if has("display:grid") || has("display:inline-grid") {
        "grid"
    } else if has("display:flex") || has("display:inline-flex") {
        "flex"
    } else if case.nodes.iter().any(|n| !n.text.is_empty()) {
        "inline"
    } else {
        "block"
    }
}

// A face keeps its font size apart from its line strut height.
#[derive(Clone, Copy)]
struct Face {
    size: f32,
    height: f32,
    advance: f32,
}

struct Metrics {
    faces: Rc<Vec<Face>>,
    kernel_publication: bool,
    fractional_font_metrics: bool,
}

impl Shaper for Metrics {
    fn metrics(&mut self, font: FontId) -> FontMetrics {
        let face = self.faces[font.0 as usize];
        let mut metrics = DeterministicShaper { em: face.height }.metrics(font);
        if self.kernel_publication {
            // The kernel publishes the measured height as one value. Splitting
            // it into independently rounded fractions adds a layout unit.
            let metric = |value: f32| {
                if self.fractional_font_metrics {
                    value
                } else {
                    value.round()
                }
            };
            let ascent = metric(face.size * 0.8);
            let descent = metric(face.size * 0.2);
            metrics.ascent = ascent + ((face.height - ascent - descent) * 0.5).floor();
            metrics.descent = face.height - metrics.ascent;
            metrics.ideographic_baseline = -metrics.descent;
        }
        metrics.x_height = face.size * 0.5;
        metrics
    }
    fn shape(&mut self, _: &ShapeRequest<'_>) -> ShapedRun {
        unreachable!("shape requests are batched")
    }
    fn fallback(
        &mut self,
        text: &str,
        style: &FontStyle,
        _: Lang,
    ) -> Vec<(std::ops::Range<usize>, FontId)> {
        vec![(0..text.len(), style.font)]
    }
    fn word_boundaries(&mut self, _: &str, _: Lang) -> Option<Segmentation> {
        None
    }
    fn capabilities(&self) -> ShaperCapabilities {
        DeterministicShaper::default().capabilities()
    }
}

fn solver(s: &BoxStyle) -> Solver {
    match s.display {
        Display::Flex | Display::InlineFlex => Solver::Flex,
        Display::Grid | Display::InlineGrid => Solver::Grid,
        _ => Solver::Block,
    }
}

struct RootMargins {
    sides: [Option<LayoutUnit>; 4],
    inline: Option<LayoutUnit>,
    rtl: bool,
}

impl RootMargins {
    fn resolve(
        style: &BoxStyle,
        space: &mut ConstraintSpace,
        calc: &CalcTable,
    ) -> Result<Self, UnitDiagnostic> {
        let inline = space.percent_basis[0];
        let sides = resolve_lengths(style.margin, [inline; 4], calc)?;
        let [top, right, bottom, left] = sides.map(Option::unwrap_or_default);
        for (offer, margins) in space.available.iter_mut().zip([left + right, top + bottom]) {
            if let Available::Definite(size) = offer {
                *size = *size - margins;
            }
        }
        Ok(Self {
            sides,
            inline,
            rtl: style.writing.direction == Direction::Rtl,
        })
    }

    fn origin(&self, width: LayoutUnit) -> (f64, f64) {
        let [top, right, _, left] = self.sides;
        let x = if let Some(inline) = self.inline {
            let (start, end) = if self.rtl {
                (right, left)
            } else {
                (left, right)
            };
            let free = (inline - width - start.unwrap_or_default() - end.unwrap_or_default())
                .max(LayoutUnit::ZERO);
            let margin = start.unwrap_or_else(|| {
                if end.is_none() {
                    LayoutUnit::from_raw(free.raw() / 2)
                } else {
                    free
                }
            });
            if self.rtl {
                inline - width - margin
            } else {
                margin
            }
        } else {
            left.unwrap_or_default()
        };
        (x.to_f64(), top.unwrap_or_default().to_f64())
    }
}

#[derive(Clone, Copy)]
struct Geometry {
    index: u32,
    edges: [f64; 6],
    content_origin: [f64; 2],
    first_line_y: Option<f64>,
    lines: Option<usize>,
    scroll: Option<Scroll>,
}

/// A scroll container's published scrollport and overflow origin, with the
/// computed border widths (top, right, bottom, left) that place its port.
#[derive(Clone, Copy)]
struct Scroll {
    extent: [f64; 2],
    port: [f64; 4],
    origin: [f64; 2],
    border: [f64; 4],
}

pub(super) struct Frames {
    pieces: HashMap<u32, Vec<[f64; 4]>>,
    nodes: HashMap<u32, Geometry>,
    anonymous: HashMap<u32, Geometry>,
    /// The first laid-out scroll container published without scroll geometry.
    absent_scroll: Option<u32>,
    /// The boxes whose computed overflow makes them scroll containers.
    scrollers: HashSet<u32>,
    columns: super::columns::Observations,
    paint: Vec<(u32, LayoutRect)>,
    host_sizes: HashMap<u32, [f64; 2]>,
    sticky: HashMap<u32, (Option<u32>, StickyConstraint)>,
}

pub(super) struct FixtureBox {
    pub count: usize,
    pub rect: Option<[f64; 4]>,
    pub scroll: Option<([f64; 4], [f64; 2])>,
}

impl Frames {
    pub(super) fn fixture_item(&self, id: u32) -> Option<[f64; 4]> {
        self.anonymous
            .get(&id)
            .map(|item| item.edges[..4].try_into().unwrap())
    }

    pub(super) fn fixture_box(&self, id: u32) -> FixtureBox {
        let node = self.nodes.get(&id);
        FixtureBox {
            count: self
                .pieces
                .get(&id)
                .map_or(usize::from(node.is_some()), Vec::len),
            rect: node.map(|n| n.edges[..4].try_into().unwrap()),
            scroll: node.and_then(|n| n.scroll.map(|s| (s.port, s.extent))),
        }
    }

    /// Hash in document order, independent of map iteration and pointer width.
    pub(super) fn clamp_input(&self, case: &Case) -> Option<u64> {
        if !case.recording_clamp || !self.nodes.values().any(|g| g.lines.is_some()) {
            return None;
        }
        let mut digest = super::Digest::new();
        for axis in case.offer {
            let Available::Definite(value) = axis else {
                unreachable!("generated document offer")
            };
            digest.add(&value.raw().to_le_bytes());
        }
        digest.add(&case.advance.to_bits().to_le_bytes());
        digest.add(&[
            case.root_margins as u8,
            case.kernel_publication as u8,
            case.flex_root_in_viewport as u8,
        ]);
        for node in &case.nodes {
            digest.add(&node.id.to_le_bytes());
            digest.add(&node.parent.unwrap_or_default().to_le_bytes());
            for field in [&node.kind, &node.css, &node.text] {
                digest.add(&(field.len() as u64).to_le_bytes());
                digest.add(field.as_bytes());
            }
            let frame = self.nodes.get(&node.id);
            digest.add(&[u8::from(frame.is_some())]);
            if let Some(parts) = self.pieces.get(&node.id) {
                digest.add(&(parts.len() as u64).to_le_bytes());
                for value in parts.iter().flatten() {
                    digest.add(&value.to_le_bytes());
                }
            }
            if let Some(frame) = frame {
                digest.add(&frame.lines.map_or(u64::MAX, |n| n as u64).to_le_bytes());
                digest.add(&[u8::from(frame.scroll.is_some())]);
                for value in frame.edges.into_iter().chain(
                    frame
                        .scroll
                        .into_iter()
                        .flat_map(|s| s.port.into_iter().chain(s.origin)),
                ) {
                    digest.add(&value.to_le_bytes());
                }
            }
        }
        Some(digest.0)
    }
}

/// The copied node publication retains an unfragmented origin for hidden
/// descendants. The root's finished column record owns that block layout.
fn root_column_origins(
    arena: &FragmentArena,
    root: FragmentId,
    x: f64,
    y: f64,
) -> HashMap<NodeKey, [f64; 2]> {
    let mut origins = HashMap::new();
    let placed = arena.get(root);
    let Some(record) = arena.column_record(placed.node) else {
        return origins;
    };
    let x = x + placed.border.left.to_f64() + placed.padding.left.to_f64();
    let y = y + placed.border.top.to_f64() + placed.padding.top.to_f64();
    let flow = arena.get(record.content);
    let mut stack: Vec<_> = flow
        .children
        .iter()
        .map(|c| (c.fragment, x + c.offset.x.to_f64(), y + c.offset.y.to_f64()))
        .collect();
    while let Some((id, x, y)) = stack.pop() {
        let f = arena.get(id);
        if f.index == 0 {
            origins.insert(f.node, [x, y]);
        }
        stack.extend(
            f.children
                .iter()
                .map(|c| (c.fragment, x + c.offset.x.to_f64(), y + c.offset.y.to_f64())),
        );
    }
    origins
}

fn publish_hidden_rows(
    case: &Case,
    computed: &HashMap<u32, Computed>,
    keys: &HashMap<u32, NodeKey>,
    placed: &mut HashMap<NodeKey, Geometry>,
    origins: &HashMap<NodeKey, [f64; 2]>,
) {
    let mut hidden = HashSet::new();
    for node in &case.nodes {
        if computed[&node.id].style.display != Display::None
            && node.parent.is_none_or(|id| !hidden.contains(&id))
        {
            continue;
        }
        hidden.insert(node.id);
        // No fragment is published for a hidden descendant. The kernel's
        // node records retain its parent origin with zero size and extent.
        let origin = match node.parent {
            Some(parent) => {
                let key = keys[&parent];
                let Some(parent) = placed.get(&key) else {
                    continue;
                };
                origins
                    .get(&key)
                    .copied()
                    .unwrap_or([parent.edges[0], parent.edges[1]])
            }
            None => [0.; 2],
        };
        placed.entry(keys[&node.id]).or_insert(Geometry {
            index: 0,
            edges: [origin[0], origin[1], 0., 0., 0., 0.],
            content_origin: origin,
            first_line_y: None,
            lines: None,
            scroll: None,
        });
    }
}

use super::agreements::{
    Field, Fields, Judge, EDGES as GEOMETRY_FIELDS, ITEM as ITEM_EDGES, PORT as SCROLL_FIELDS,
};
use super::scroll_size::{self, Recorded, Site};

fn geometry(arena: &FragmentArena, f: &Fragment, x: f64, y: f64, read_line: bool) -> Geometry {
    let first_line_y = f.lines.filter(|_| read_line).and_then(|id| {
        arena.with_lines(id, |lines| lines.first().map(|l| y + l.origin.y.to_f64()))
    });
    Geometry {
        index: f.index,
        edges: [
            x,
            y,
            f.size.width.to_f64(),
            f.size.height.to_f64(),
            f.overflow.x.to_f64() + f.overflow.width.to_f64(),
            f.overflow.y.to_f64() + f.overflow.height.to_f64(),
        ],
        content_origin: [
            x + f.padding.left.to_f64() + f.border.left.to_f64(),
            y + f.padding.top.to_f64() + f.border.top.to_f64(),
        ],
        first_line_y,
        lines: None,
        scroll: None,
    }
}

/// The source's raw content field for an undecorated box with a single
/// marginless child. Read the placed child even when it fits inside the port.
fn raw_child_extent(
    arena: &FragmentArena,
    tree: &dyn LayoutTree,
    f: &Fragment,
) -> Result<[f64; 2], LayoutRefusal> {
    let mut children = f.children.iter();
    let unsupported = || LayoutRefusal::UnlinkedSolver("raw child content extent");
    let placed = children.next().ok_or_else(unsupported)?;
    if children.next().is_some()
        || f.lines.is_some()
        || f.border != LayoutSides::default()
        || f.padding != LayoutSides::default()
        || tree.style(f.node).writing.direction != Direction::Ltr
    {
        return Err(unsupported());
    }
    let child = arena.get(placed.fragment);
    let style = tree.style(child.node);
    if style.margin != [LengthValue::Px(0.); 4] {
        return Err(unsupported());
    }
    let r = child.overflow_for_parent(style);
    Ok([
        (placed.offset.x + r.x + r.width)
            .max(LayoutUnit::ZERO)
            .to_f64(),
        (placed.offset.y + r.y + r.height)
            .max(LayoutUnit::ZERO)
            .to_f64(),
    ])
}

pub fn evaluate(case: &super::corpus::RecordedCase, shift: f64) -> Outcome {
    evaluate_fixture(case, shift, None)
}

pub fn evaluate_fixture(
    case: &super::corpus::RecordedCase,
    shift: f64,
    browser: Option<&super::Expected>,
) -> Outcome {
    fixture_fields(case, shift, browser, &mut Fields::default())
}

pub fn fixture_fields(
    case: &super::corpus::RecordedCase,
    shift: f64,
    browser: Option<&super::Expected>,
    fields: &mut Fields,
) -> Outcome {
    judge(
        case,
        &case.native,
        || case.expected.clone(),
        |r| r,
        |expected, frames| match &case.columns {
            Some(capture) => capture.compare_fields(&frames.columns, case.rule, fields),
            None if case.paint.is_some() => {
                case.paint.as_ref().unwrap().compare(&frames.paint, fields)
            }
            None if case.sticky.is_some() => case
                .sticky
                .as_ref()
                .unwrap()
                .compare(&frames.sticky, fields),
            None => {
                let mut host_difference = None;
                for (id, size) in &case.hosts.used {
                    let actual = frames.host_sizes.get(id);
                    for (axis, name) in [Field::HostWidth, Field::HostHeight]
                        .into_iter()
                        .enumerate()
                    {
                        if actual.is_some_and(|got| got[axis] == size[axis]) {
                            fields.keep(*id, 0, name);
                        }
                    }
                    if !actual
                        .is_some_and(|actual| (0..2).all(|a| (actual[a] - size[a]).abs() < 0.01))
                    {
                        host_difference.get_or_insert_with(|| {
                            Outcome::Differs(format!(
                                "host block #{id} used {actual:?}, expected {size:?}"
                            ))
                        });
                    }
                }
                let recorded = compare_fields(case, expected, &frames, shift, fields);
                let complete = case
                    .geometry
                    .as_ref()
                    .map(|capture| capture.compare(&frames, fields));
                if let Some(outcome) = host_difference {
                    return outcome;
                }
                if let Some(complete) = complete {
                    match &recorded {
                        Outcome::Matched => return complete,
                        Outcome::Partial(detail) => {
                            if complete != Outcome::Matched {
                                return complete;
                            }
                            return detail
                                .split_once("; recording unit ")
                                .map_or(Outcome::Matched, |(_, unit)| {
                                    Outcome::Unit(unit.to_owned())
                                });
                        }
                        _ => (),
                    }
                }
                if let Some(rectangles) = browser {
                    let mut observed = Fields::default();
                    let measurement =
                        compare_fields(case, rectangles, &frames, shift, &mut observed);
                    fields.keep_rectangles(
                        observed,
                        None,
                        Field::BrowserFrameCount,
                        super::agreements::BROWSER_RECT,
                    );
                    // Rectangle evidence can decide only a rectangle assertion.
                    let covered = expected.iter().all(|(id, edges)| {
                        edges[4..].iter().all(Option::is_none)
                            && rectangles.iter().any(|(measured, _)| measured == id)
                    });
                    if let Outcome::Differs(why) = &recorded {
                        if covered && measurement == Outcome::Matched {
                            return Outcome::Departs(format!(
                                "{why}; browser rectangles in fixture-attribution.tsv"
                            ));
                        }
                    }
                }
                recorded
            }
        },
    )
}

pub fn with_expected(
    case: &Case,
    shift: f64,
    expected: impl FnOnce() -> super::Expected,
) -> Outcome {
    judge(
        case,
        &Default::default(),
        expected,
        |registry| registry,
        |expected, frames| compare(case, expected, &frames, shift),
    )
}

/// The solver's published values of each node, in the recording's fields:
/// x, y, width, height and the two extents, with a scroll container's port
/// relative to its border box.
pub struct Solved {
    pub pieces: HashMap<u32, Vec<[f64; 4]>>,
    pub lines: std::collections::BTreeMap<u32, usize>,
    pub scroll_origins: HashMap<u32, [f64; 2]>,
    pub nodes: HashMap<u32, ([f64; 6], Option<[f64; 4]>)>,
    /// The boxes the input's computed overflow makes scroll containers,
    /// whether or not the solver published a port for them.
    pub scrollers: HashSet<u32>,
}

/// The solver's values of a case. `Err` names why the solver gave no layout.
pub fn solved(case: &Case) -> Result<Solved, Outcome> {
    frames(case)
        .as_ref()
        .map(Solved::from_frames)
        .map_err(Clone::clone)
}

impl Solved {
    pub(super) fn field(&self, id: u32, field: &str) -> Option<f64> {
        if let Some((index, axis)) = super::attribution::fragment_field(field) {
            return self.pieces.get(&id)?.get(index).map(|box_| box_[axis]);
        }
        let (edges, port) = self.nodes.get(&id)?;
        if field == "fragments" {
            return Some(self.pieces.get(&id).map_or(1, Vec::len) as f64);
        }
        if let Some(i) = GEOMETRY_FIELDS.iter().position(|f| f.name() == field) {
            return Some(edges[i]);
        }
        match SCROLL_FIELDS.iter().position(|f| f.name() == field)? {
            i @ 0..=3 => Some(port.as_ref()?[i]),
            i => Some(self.scroll_origins.get(&id)?[i - 4]),
        }
    }

    pub(super) fn from_frames(frames: &Frames) -> Self {
        let values = frames
            .nodes
            .iter()
            .map(|(&id, g)| (id, (g.edges, g.scroll.map(|s| s.port))));
        Self {
            pieces: frames.pieces.clone(),
            nodes: values.collect(),
            lines: frames
                .nodes
                .iter()
                .filter_map(|(&id, g)| Some((id, g.lines?)))
                .collect(),
            scroll_origins: frames
                .nodes
                .iter()
                .filter_map(|(&id, g)| Some((id, g.scroll?.origin)))
                .collect(),
            scrollers: frames.scrollers.clone(),
        }
    }
}

pub(super) fn frames(case: &Case) -> Result<Frames, Outcome> {
    layout(
        case,
        &Default::default(),
        false,
        |registry| registry,
        4096,
        |_, _| (),
    )
}

fn judge(
    case: &Case,
    inputs: &std::collections::BTreeMap<u32, super::corpus::native::Native>,
    expected: impl FnOnce() -> super::Expected,
    configure: impl FnOnce(SolverRegistry) -> SolverRegistry,
    compare_frames: impl FnOnce(&super::Expected, Frames) -> Outcome,
) -> Outcome {
    match layout(case, inputs, true, configure, 4096, |_, _| ()) {
        Ok(frames) => compare_frames(&expected(), frames),
        Err(outcome) => outcome,
    }
}

fn layout(
    case: &Case,
    inputs: &std::collections::BTreeMap<u32, super::corpus::native::Native>,
    read_effects: bool,
    configure: impl FnOnce(SolverRegistry) -> SolverRegistry,
    slice: u32,
    mut accepted_layout: impl FnMut(&FragmentArena, &AcceptedLayout),
) -> Result<Frames, Outcome> {
    if !case.extra.is_empty() && (read_effects || case.extra != "top-layer-activation-order") {
        return Err(Outcome::Unsupported(case.extra.clone()));
    }
    let mut tree = SimpleTree::default();
    let mut host = super::corpus::native::Host::default();
    let mut keys = HashMap::new();
    let mut anonymous = HashMap::new();
    let mut clamped = HashSet::new();
    let mut legacy_limits = HashMap::new();
    let mut computed = HashMap::new();
    let mut fonts = HashMap::new();
    let mut faces = Vec::new();
    let mut root = None;
    let mut viewport_shift = 0.;
    let mut root_solver = Solver::Block;
    let mut surfaces = Vec::new();
    let mut surface_margins = HashMap::new();
    for node in &case.nodes {
        let family = missing_kind(&node.kind);
        let parent = node.parent.map(|p| keys[&p]);
        let css = if case.hosts.blocks.is_empty() {
            std::borrow::Cow::Borrowed(node.css.as_str())
        } else {
            super::host::viewport_lengths(&node.css, case.offer)
        };
        let zoom = super::corpus::native::embedded_zoom(node).map_err(Outcome::unsupported)?;
        let mut computed_style = match compute_for_node_with_columns(
            &css,
            node.parent.map(|p| &computed[&p]),
            &mut tree.calc,
            super::style::default_overflow(&node.kind),
            true,
            zoom,
        ) {
            Ok(s) => s,
            Err(reason) => return Err(Outcome::unsupported(reason)),
        };
        let t = &mut computed_style.text;
        let height = t
            .line_height
            .map_or(t.font.size * 1.2, |v| v.to_f64() as f32);
        t.font.font = *fonts
            .entry((t.font.size.to_bits(), height.to_bits()))
            .or_insert_with(|| {
                let id = FontId(
                    faces
                        .len()
                        .try_into()
                        .expect("case has too many distinct faces"),
                );
                faces.push(Face {
                    size: t.font.size,
                    height,
                    advance: t.font.size * case.advance,
                });
                id
            });
        let text_style = t.clone();
        let leaf = if family.is_some() {
            let default = Default::default();
            match host.leaf(
                node,
                inputs.get(&node.id).unwrap_or(&default),
                &mut computed_style.style,
                t.font.size,
                zoom.unwrap_or(1.),
            ) {
                Ok(leaf) => leaf,
                Err(reason) => return Err(Outcome::unsupported(reason)),
            }
        } else {
            None
        };
        let s = &computed_style.style;
        // A generated world's root is the root of the offer, as the
        // recording's engine lays it out: its own margins place it and a
        // static root is relative, so it contains every positioned box no
        // positioned ancestor holds. Only an absolutely positioned root is
        // wrapped, in the offer that contains it.
        let absolute = matches!(s.position, Position::Absolute | Position::Fixed);
        let wrapped = parent.is_none()
            && (absolute
                || (case.flex_root_in_viewport
                    && !case.kernel_publication
                    && solver(s) == Solver::Flex));
        let parent = if wrapped {
            // Flex returns pending positions to its caller. The fixture's
            // outer rectangle receives them and lays out positioned roots.
            let mut viewport = BoxStyle {
                display: Display::Block,
                position: Position::Relative,
                ..Default::default()
            };
            viewport.size = case.offer.map(|a| match a {
                Available::Definite(v) => LengthValue::Px(v.to_f64() as f32),
                _ => LengthValue::Auto,
            });
            let cb = tree.insert(None, viewport);
            root = Some(cb);
            Some(cb)
        } else {
            parent
        };
        let mut s = s.clone();
        let s = &mut s;
        if parent.is_none() && case.kernel_publication && s.position == Position::Static {
            s.position = Position::Relative;
        }
        // A browser capture's flex root sits in the page's body. Its top
        // margin collapses through that body, which has no edges of its own,
        // and moves it, the containing block of the root's positioned
        // descendants, with it. The outer rectangle is a relative block, not
        // a formatting context, so the margin is lifted onto its offset.
        if wrapped
            && !case.kernel_publication
            && !matches!(s.position, Position::Absolute | Position::Fixed)
        {
            let width = match case.offer[0] {
                Available::Definite(v) => Some(v),
                _ => None,
            };
            if s.margin[0] != LengthValue::Auto {
                match exact_layout::resolve_length(s.margin[0], width, &tree.calc) {
                    Ok(Some(top)) => viewport_shift = top.to_f64(),
                    _ => return Err(Outcome::unsupported("root margin")),
                }
                s.margin[0] = LengthValue::Px(0.);
            }
        }
        if computed_style.paragraph_limit.is_some()
            && case.kernel_publication
            && node.kind == "Text"
            && s.display != Display::None
            && solver(s) != Solver::Flex
        {
            s.display = Display::Block;
        }
        let parent = if let Some(&block) = case.hosts.blocks.get(&node.id) {
            *s = if case.hosts.top_layer.contains_key(&node.id) {
                HostBlock::top_layer_style(s)
            } else {
                block
                    .root_style(s, &tree.calc)
                    .map_err(|_| Outcome::unsupported("host-block-size"))?
            };
            let [Available::Definite(w), Available::Definite(h)] = block.offer() else {
                unreachable!()
            };
            let margin = resolve_lengths([s.margin[1], s.margin[2]], [Some(w); 2], &tree.calc)
                .map_err(|_| Outcome::unsupported("host-block-margin"))?
                .map(Option::unwrap_or_default);
            surface_margins.insert(node.id, margin);
            let viewport = tree.insert(
                None,
                BoxStyle {
                    display: Display::Block,
                    position: Position::Relative,
                    size: [w, h].map(|v| LengthValue::Px(v.to_f64() as f32)),
                    ..Default::default()
                },
            );
            surfaces.push((node.id, viewport, block.offer()));
            Some(viewport)
        } else {
            parent
        };
        let key = tree.insert(parent, s.clone());
        if let Some(limit) = computed_style
            .web_limit
            .filter(|_| case.disabled_paragraph_limit != Some(node.id))
        {
            legacy_limits.insert(key, limit);
        }
        if root.is_none() {
            root = Some(key);
            root_solver = solver(s);
        }
        tree.set_text_style(key, text_style.clone());
        if let Some(leaf) = leaf {
            tree.set_measured_leaf(key, tree.epoch(key), Some(Rc::from(leaf)))
                .unwrap();
        }
        if !node.text.is_empty() {
            tree.set_text(key, node.text.clone());
            if matches!(solver(s), Solver::Grid | Solver::Flex) {
                anonymous.insert(node.id, key.anonymous_text());
            }
        }
        if let Some(limit) = computed_style.paragraph_limit {
            let owner = anonymous.get(&node.id).copied().unwrap_or(key);
            clamped.insert(owner);
            if case.disabled_paragraph_limit != Some(node.id) {
                tree.set_paragraph_limit(key, Some(limit));
            }
        }
        assert!(keys.insert(node.id, key).is_none());
        computed.insert(node.id, computed_style);
    }
    let root = root.expect("case has no root");
    // Every generated box whose computed style scrolls must publish a scroll
    // fragment. A hidden subtree generates no box, so nothing in it scrolls.
    let mut hidden = HashSet::new();
    for n in &case.nodes {
        if computed[&n.id].style.display == Display::None
            || n.parent.is_some_and(|p| hidden.contains(&p))
        {
            hidden.insert(n.id);
        }
    }
    let scrollers: HashMap<NodeKey, (u32, [f64; 4])> = case
        .nodes
        .iter()
        .filter(|n| !hidden.contains(&n.id) && computed[&n.id].style.is_scroll_container())
        .map(|n| {
            let b = computed[&n.id].style.border;
            let border = [b.top, b.right, b.bottom, b.left].map(LayoutUnit::to_f64);
            (keys[&n.id], (n.id, border))
        })
        .collect();
    super::buttons::check_font(case, &tree, &keys, &hidden)?;
    let result = catch_unwind(AssertUnwindSafe(|| {
        let mut registry = SolverRegistry::new(exact_layout_block::block_factory);
        registry.register_measured_leaves();
        exact_layout_flex::register_flex(&mut registry);
        exact_layout_grid::register_grid(&mut registry);
        exact_layout_columns::register_columns(&mut registry);
        let (flex, grid) = (registry.flex, registry.grid);
        let faces = Rc::new(faces);
        let metrics = faces.clone();
        let kernel_publication = case.kernel_publication;
        let fractional_font_metrics = case.fractional_font_metrics;
        // A button's frame, and whether its automatic inline size fits its
        // content, by the rule the corpus uses.
        let buttons: HashMap<NodeKey, bool> = case
            .nodes
            .iter()
            .filter(|n| n.kind == "Pressable" && !hidden.contains(&n.id))
            .filter(|n| inputs.get(&n.id).is_none_or(|data| !data.is_link()))
            .map(|n| {
                let style = &computed[&n.id].style;
                let parent = n.parent.map(|p| computed[&p].style.display);
                (keys[&n.id], exact_layout_block::button_fits(style, parent))
            })
            .collect();
        // The alignment rules are linked only for a case that asks for them.
        let aligned = case.nodes.iter().any(|n| {
            n.parent.is_some_and(|p| {
                exact_layout_block::requests_alignment(&computed[&n.id].style, &computed[&p].style)
            })
        });
        let has_limits = !clamped.is_empty();
        let legacy_limits = Rc::new(legacy_limits);
        let clamp_sizes = exact_layout_block::ClampSizes::default();
        let registry = registry.with_configured_factory(move |question| {
            let metrics = metrics.clone();
            let block = move |kind: &QuestionKind| -> Box<dyn SolverFrame> {
                let mut frame = exact_layout_block::BlockFrame::new(kind);
                if has_limits {
                    frame = frame.with_paragraph_clamping();
                }
                let frame = if aligned {
                    frame.with_block_alignment()
                } else {
                    frame
                };
                Box::new(frame.with_font_services(Box::new(Metrics {
                    faces: metrics.clone(),
                    kernel_publication,
                    fractional_font_metrics,
                })))
            };
            let node = question.node;
            let limits = legacy_limits.clone();
            let sizes = clamp_sizes.clone();
            let block = move |kind: &QuestionKind| -> Box<dyn SolverFrame> {
                if limits.is_empty() {
                    block(kind)
                } else {
                    Box::new(exact_layout_block::ClampFrame::with_line_limit(
                        kind,
                        limits.get(&node).copied(),
                        sizes.clone(),
                        block.clone(),
                    ))
                }
            };
            let frame: Box<dyn SolverFrame> = match (question.solver, buttons.get(&node)) {
                (Solver::Columns, Some(true)) => {
                    return Some(exact_layout_columns::fitted_button(node, &question.kind))
                }
                (Solver::Block, Some(&fits)) => Box::new(exact_layout_block::ButtonFrame::new(
                    &question.kind,
                    fits,
                    move |kind| Ok(block(kind)),
                )),
                (Solver::Flex | Solver::Grid, Some(&fits)) => {
                    let factory = if question.solver == Solver::Flex {
                        flex
                    } else {
                        grid
                    };
                    Box::new(exact_layout_block::ButtonFrame::new(
                        &question.kind,
                        fits,
                        move |kind| factory(node, kind),
                    ))
                }
                (Solver::Block, None) => block(&question.kind),
                _ => return None,
            };
            Some(Ok(frame))
        });
        let mut job = LayoutReleases::default().into_job(1, 1, tree, configure(registry));
        let mut space = ConstraintSpace::root(case.offer, EnvRevision(1));
        let style = job.tree().style(root);
        space.writing = style.writing;
        // The generated worlds offer a containing rectangle to a root box.
        // Its own margins shrink the offer and place its resulting border box.
        let margins = if case.root_margins
            && job.tree().parent(keys[&case.nodes[0].id]).is_none()
            && style.display != Display::None
        {
            Some(
                RootMargins::resolve(style, &mut space, job.tree().calc_table())
                    .map_err(LayoutRefusal::InvalidLength)?,
            )
        } else {
            None
        };
        let sticky_offer = if read_effects && case.sticky.is_some() {
            let [Available::Definite(width), Available::Definite(height)] = case.offer else {
                return Err(LayoutRefusal::UnsupportedSpace);
            };
            Some(LayoutSize { width, height })
        } else {
            None
        };
        let mut layers = case
            .paint
            .as_ref()
            .filter(|_| read_effects)
            .map(|_| {
                super::paint::Layers::new(
                    case,
                    &keys,
                    surfaces
                        .iter()
                        .map(|s| s.0)
                        .filter(|id| !hidden.contains(id)),
                )
            })
            .transpose()?;
        let mut solve =
            |root, space, root_solver, surface: Option<u32>| -> Result<FragmentId, LayoutRefusal> {
                case.layout_starts.set(case.layout_starts.get() + 1);
                job.start(root, space, root_solver)?;
                loop {
                    match job.step(&mut Budget::new(slice)) {
                        Poll::Done(accepted) => {
                            accepted_layout(job.arena(), &accepted);
                            if let Some(layers) = &mut layers {
                                let rank = surface.map(|id| case.hosts.top_layer[&id]);
                                layers.snapshot(&job, rank)?;
                            }
                            if surface.is_some() {
                                job.arena().retain(accepted.root);
                            }
                            break Ok(accepted.root);
                        }
                        Poll::NeedsShaping(batch) => {
                            for (ticket, input) in batch.requests {
                                let mut shaper = DeterministicShaper {
                                    em: faces[input.font.0 as usize].advance,
                                };
                                job.deliver_shaping(ticket, Ok(shaper.shape(&input.request())))
                                    .unwrap();
                            }
                        }
                        Poll::Yielded => (),
                        Poll::Refused(reason) => return Err(reason),
                    }
                }
            };
        let mut extra = Vec::new();
        for (id, surface, offer) in surfaces {
            if !hidden.contains(&id) {
                extra.push(solve(
                    surface,
                    ConstraintSpace::root(offer, EnvRevision(1)),
                    Solver::Block,
                    Some(id),
                )?);
            }
        }
        let fragment = solve(root, space, root_solver, None)?;
        let line_nodes: HashSet<_> = case
            .anonymous
            .iter()
            .filter_map(|(id, check)| check.line_y.and_then(|_| anonymous.get(id).copied()))
            .collect();
        let mut placed = HashMap::new();
        let mut absent_scroll = None;
        let mut divided = HashMap::<NodeKey, Vec<Geometry>>::new();
        let mut columns = super::columns::Observations::default();
        let column_ids = case.columns.as_ref().map(|_| {
            keys.iter()
                .map(|(&id, &key)| (key, id))
                .collect::<HashMap<_, _>>()
        });
        let (x, y) = margins.map_or((0., viewport_shift), |m| {
            m.origin(job.arena().get(fragment).size.width)
        });
        let raw_content: Vec<_> = case.raw_content.iter().map(|id| keys[id]).collect();
        let mut stack = vec![(fragment, x, y)];
        stack.extend(extra.iter().map(|id| (*id, 0., 0.)));
        while let Some((id, x, y)) = stack.pop() {
            let f = job.arena().get(id);
            let mut frame = geometry(job.arena(), &f, x, y, line_nodes.contains(&f.node));
            if clamped.contains(&f.node) {
                frame.lines = Some(f.lines.map_or(0, |lines| {
                    exact_layout_block::lines::line_boxes(&job.arena().lines(lines)).len()
                }));
            }
            let scroller = scrollers.get(&f.node);
            if let (Some(scroll), Some(&(_, border))) = (f.scroll.as_deref(), scroller) {
                let (port, overflow) = (scroll.port, scroll.overflow);
                frame.scroll = Some(Scroll {
                    extent: [overflow.width.to_f64(), overflow.height.to_f64()],
                    port: [port.x, port.y, port.width, port.height].map(LayoutUnit::to_f64),
                    origin: [overflow.x, overflow.y].map(LayoutUnit::to_f64),
                    border,
                });
                if case.scroll_sizes || case.kernel_publication {
                    frame.edges[4] = overflow.width.to_f64();
                    frame.edges[5] = overflow.height.to_f64();
                }
            } else if let Some(&(id, _)) = scroller {
                absent_scroll.get_or_insert(id);
            } else if case.kernel_publication {
                frame.edges[4..].copy_from_slice(
                    &super::columns::visible_scroll(job.arena(), job.tree(), &f)
                        .map(LayoutUnit::to_f64),
                );
            }
            if raw_content.contains(&f.node) {
                let extent = raw_child_extent(job.arena(), job.tree(), &f)?;
                frame.edges[4..].copy_from_slice(&extent);
            }
            if let Some(id) = column_ids.as_ref().and_then(|ids| ids.get(&f.node)) {
                columns.add(
                    *id,
                    job.arena(),
                    job.tree(),
                    &f,
                    frame.edges,
                    case.columns.as_ref().unwrap().raw_scroll,
                );
            }
            if let Some(previous) = placed.insert(f.node, frame) {
                let pieces = divided.entry(f.node).or_default();
                if pieces.is_empty() {
                    pieces.push(previous);
                }
                pieces.push(frame);
            }
            stack.extend(
                f.children
                    .iter()
                    .map(|c| (c.fragment, x + c.offset.x.to_f64(), y + c.offset.y.to_f64())),
            );
        }
        let mut sticky = HashMap::new();
        if let Some(viewport) = sticky_offer {
            let ids: HashMap<_, _> = keys.iter().map(|(&id, &key)| (key, id)).collect();
            for (key, record) in job.sticky_constraints(
                viewport,
                LayoutPoint {
                    x: LayoutUnit::from_f64(x, Rounding::Trunc)?,
                    y: LayoutUnit::from_f64(y, Rounding::Trunc)?,
                },
            )? {
                sticky.insert(ids[&key], (record.scroller.map(|k| ids[&k]), record));
            }
        }
        let mut pieces = HashMap::new();
        if !divided.is_empty() {
            for (&id, key) in &keys {
                let Some(mut parts) = divided.remove(key) else {
                    continue;
                };
                parts.sort_by_key(|g| g.index);
                let g = placed.get_mut(key).unwrap();
                let extents =
                    scroll_size::fragments(parts.iter().map(|p| [p.edges[4], p.edges[5]]));
                let unit = scroll_size::UNIT as f64;
                g.edges[4..].copy_from_slice(&extents.map(|count| count as f64 / unit));
                pieces.insert(
                    id,
                    parts
                        .iter()
                        .map(|p| p.edges[..4].try_into().unwrap())
                        .collect(),
                );
            }
        }
        if case.kernel_publication {
            let origins = if hidden.is_empty() || !job.tree().style(root).establishes_columns() {
                HashMap::new()
            } else {
                root_column_origins(job.arena(), fragment, x, y)
            };
            publish_hidden_rows(case, &computed, &keys, &mut placed, &origins);
        }
        for (&id, owner) in &anonymous {
            if let Some(lines) = placed.get(owner).and_then(|f| f.lines) {
                if let Some(f) = placed.get_mut(&keys[&id]) {
                    f.lines = Some(lines);
                }
            }
        }
        let collect = |keys: HashMap<_, _>| {
            keys.into_iter()
                .filter_map(|(id, key)| placed.get(&key).map(|r| (id, *r)))
                .collect()
        };
        for held in extra {
            job.arena().release(held);
        }
        let mut host_sizes = HashMap::new();
        for (&id, &block) in &case.hosts.blocks {
            if let Some(frame) = placed.get(&keys[&id]) {
                let [x, y, w, h, _, _] = frame.edges;
                let unit = |v: f64| LayoutUnit::from_f64(v, Rounding::Trunc).unwrap();
                let rect = LayoutRect {
                    x: unit(x),
                    y: unit(y),
                    width: unit(w),
                    height: unit(h),
                };
                host_sizes.insert(
                    id,
                    block
                        .used(rect, surface_margins[&id])
                        .map(LayoutUnit::to_f64),
                );
            }
        }
        Ok::<_, LayoutRefusal>(Frames {
            pieces,
            paint: layers.map_or_else(Vec::new, super::paint::Layers::finish),
            host_sizes,
            sticky,
            nodes: collect(keys),
            anonymous: collect(anonymous),
            absent_scroll,
            scrollers: scrollers.values().map(|&(id, _)| id).collect(),
            columns,
        })
    }));
    match result {
        Ok(Ok(frames)) => Ok(frames),
        Ok(Err(LayoutRefusal::UnlinkedSolver(
            reason @ ("paint-value"
            | "paint-host-embedding"
            | "paint-anonymous-fragment"
            | "paint-inline-or-float"
            | "top-layer-activation-order"
            | "sticky-columns"
            | "sticky-nested-or-inline"
            | "sticky-table"
            | "raw child content extent"),
        ))) => Err(Outcome::unsupported(reason)),
        Ok(Err(LayoutRefusal::UnsupportedWritingMode)) => {
            Err(Outcome::unsupported("UnsupportedWritingMode"))
        }
        Ok(Err(LayoutRefusal::UnsupportedFragmentation(reason))) => {
            Err(Outcome::unsupported(reason))
        }
        Ok(Err(reason)) => Err(Outcome::Differs(format!("solver refused: {reason:?}"))),
        Err(message) => {
            let m = message
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| message.downcast_ref::<&str>().copied())
                .unwrap_or("non-string panic");
            Err(Outcome::Differs(format!(
                "panic {}",
                m.replace(['\r', '\t', '\n'], " ")
            )))
        }
    }
}

impl ComparisonRule {
    pub(super) fn accepts(self, got: f64, want: f64) -> bool {
        if !got.is_finite() || !want.is_finite() {
            return false;
        }
        // The browser assertions operate in f32.
        let (got, want) = (got as f32, want as f32);
        match self {
            Self::Centipixel => (got - want).abs() <= 0.01,
            Self::UnderTwoCentipixels => (got - want).abs() < 0.02,
            Self::FiveCentipixels => (got - want).abs() <= 0.05,
            Self::LayoutUnit => (got - want).abs() <= 1. / 64.,
            Self::FlooredUnits => (got * 64.).floor() == (want * 64.).floor(),
            Self::Exact => got == want,
        }
    }

    /// A recorded value off the 1/64 px grid cannot be the pinned browser's
    /// layout; a solver value is a recording unit only when it is the grid
    /// value nearest the recording (within half a unit). The farther grid
    /// neighbour, and two values both on the grid, never qualify.
    pub(super) fn recording_unit(got: f64, want: f64) -> bool {
        let on_grid = |v: f64| (v * 64.).fract() == 0.;
        got.is_finite()
            && want.is_finite()
            && !on_grid(want)
            && on_grid(got)
            && (got - want).abs() <= 1. / 128.
    }
}

pub(super) fn compare(
    case: &Case,
    expected: &super::Expected,
    frames: &Frames,
    shift: f64,
) -> Outcome {
    compare_fields(case, expected, frames, shift, &mut Fields::default())
}

pub(super) fn compare_fields(
    case: &Case,
    expected: &super::Expected,
    frames: &Frames,
    shift: f64,
    fields: &mut Fields,
) -> Outcome {
    let mut judge = Judge::new(fields);
    let mut unread = Vec::new();
    if let Some(id) = frames.absent_scroll {
        judge.difference = Some(format!(
            "#{id} scroll container published no scroll geometry"
        ));
    }
    for (id, expected) in expected {
        if let Some(parts) = frames.pieces.get(id) {
            judge
                .difference
                .get_or_insert_with(|| format!("#{id} fragments expected 1 got {}", parts.len()));
        } else if frames.nodes.contains_key(id) {
            judge.fields.keep(*id, 0, Field::Frame);
        }
        // The kernel's scrollport is its padding box (it reserves no gutter)
        // and its scrollable overflow begins at the padding origin.
        let scroll = frames.nodes.get(id).and_then(|r| r.scroll);
        if let Some(Scroll {
            port,
            origin,
            border: [top, right, bottom, left],
            ..
        }) = scroll.filter(|_| case.kernel_publication)
        {
            let want = expected.map(|edge| edge.unwrap_or(f64::NAN));
            let port_want = [left, top, want[2] - left - right, want[3] - top - bottom];
            let fields = SCROLL_FIELDS.into_iter();
            for (edge, (got, want)) in fields.zip(
                port.into_iter()
                    .chain(origin)
                    .zip(port_want.into_iter().chain([0.; 2])),
            ) {
                judge.compare(case.rule, *id, 0, edge, want, Some(got));
            }
        }
        // A recorded scroll size is one the browser's getter reports; a raw
        // content assertion is not.
        let scroll_size =
            (case.scroll_sizes || case.kernel_publication) && !case.raw_content.contains(id);
        for (i, edge) in GEOMETRY_FIELDS.into_iter().enumerate() {
            let Some(want) = expected[i] else { continue };
            let mut origin = 0.;
            if let Some((_, parent)) = case
                .relative_pair
                .filter(|&(child, _)| child == *id && i < 2)
            {
                let Some(rect) = frames.nodes.get(&parent) else {
                    judge.difference.get_or_insert_with(|| {
                        format!("#{id} {edge} expected {want} got absent origin #{parent}")
                    });
                    continue;
                };
                origin = rect.edges[i];
            }
            let got = frames
                .nodes
                .get(id)
                .map(|r| r.edges[i] - origin + if i == 0 { shift } else { 0. });
            if let Some(extent) = got.filter(|_| i >= 4 && scroll_size) {
                // One comparison gives both verdicts (`scroll_size`). A
                // fixture that records nothing finer than its scroll sizes
                // is drawn in whole pixels: its recorded integer is its
                // extent, in layout units exactly.
                // A sum of fragments can lie beyond a layout unit's range.
                let count = scroll_size::count(extent);
                if let Some(beyond) = scroll_size::beyond_range(count) {
                    judge.difference.get_or_insert_with(|| {
                        format!("#{id} {edge} expected {want} got {beyond}")
                    });
                    continue;
                }
                let recorded = if case.scroll_sizes {
                    assert_eq!(want.fract(), 0., "#{id} {edge}: a whole-pixel extent");
                    Recorded::Whole(want as i64)
                } else {
                    Recorded::Extent(want)
                };
                let verdicts = scroll_size::judge(Site::EngineExtent, recorded, count, None);
                let difference = || format!("#{id} {edge} expected {want} got {extent}");
                if !judge.scroll((*id, 0, edge), verdicts, difference) {
                    unread.push((*id, format!("#{id} {edge} (browser getter unread)")));
                }
                continue;
            }
            judge.compare(case.rule, *id, 0, edge, want, got);
        }
    }
    for (id, expected) in &case.anonymous {
        let item = frames.anonymous.get(id).zip(frames.nodes.get(id));
        if let Some(rect) = expected.item {
            for (i, edge) in ITEM_EDGES.into_iter().enumerate() {
                let got = item.map(|(item, owner)| {
                    item.edges[i] - owner.content_origin.get(i).copied().unwrap_or_default()
                });
                judge.compare(case.rule, *id, 0, edge, rect[i], got);
            }
        }
        if let Some(want) = expected.line_y {
            let got = item
                .and_then(|(item, owner)| item.first_line_y.map(|y| y - owner.content_origin[1]));
            judge.compare(case.rule, *id, 0, Field::FirstLineY, want, got);
        }
    }
    if let Some(why) = judge.difference {
        return Outcome::Differs(why);
    }
    let unit = judge.unit;
    let recorded: HashMap<_, _> = expected.iter().map(|(id, edges)| (*id, edges)).collect();
    // A scroll size whose recording does not fix its getter is unrecorded
    // until the browser's reading of it is stored.
    // A scroll container's extents are already among the fields possible.
    let unread_beside = unread
        .iter()
        .filter(|(id, _)| !frames.nodes.get(id).is_some_and(|g| g.scroll.is_some()))
        .count();
    let mut missing_count = unread.len();
    let mut missing: Vec<_> = unread.into_iter().map(|(_, field)| field).collect();
    let mut scroll_possible = 0;
    let mut raw_fields = 0;
    for node in &case.nodes {
        let id = node.id;
        if let Some(edges) = recorded.get(&id) {
            for (edge, value) in GEOMETRY_FIELDS[..4].iter().zip(edges.iter()) {
                if value.is_none() {
                    missing.push(format!("#{id} {edge}"));
                    missing_count += 1;
                }
            }
        } else {
            missing.push(format!("#{id} (all edges)"));
            missing_count += 4;
        }
        let extents = recorded.get(&id).map_or([None; 2], |e| [e[4], e[5]]);
        let raw = case.raw_content.contains(&id);
        if raw {
            raw_fields += extents.iter().flatten().count();
        }
        if frames.nodes.get(&id).is_some_and(|g| g.scroll.is_some()) {
            // A scroll container's row compares its scrollport and both extents.
            scroll_possible += 6;
            if !case.kernel_publication {
                missing.push(format!("#{id} scrollport"));
                missing_count += 4;
            }
            let fields = if raw {
                &[Field::ScrollWidth, Field::ScrollHeight][..]
            } else {
                &GEOMETRY_FIELDS[4..]
            };
            for (field, value) in fields.iter().zip(extents) {
                if raw || value.is_none() {
                    missing.push(format!("#{id} {field}"));
                    missing_count += 1;
                }
            }
        }
        if frames.anonymous.contains_key(&id)
            && case
                .anonymous
                .get(&id)
                .and_then(|entry| entry.item)
                .is_none()
        {
            missing.push(format!("#{id} anonymous item (all edges)"));
            missing_count += 4;
        }
    }
    if let (Some(detail), true) = (&unit, missing.is_empty()) {
        // Every compared field agrees up to the recording's grid.
        Outcome::Unit(detail.clone())
    } else if missing.is_empty() {
        Outcome::Matched
    } else {
        let possible = 4 * (case.nodes.len() + frames.anonymous.len())
            + scroll_possible
            + raw_fields
            + unread_beside;
        // A recording unit beside unrecorded edges stays partial.
        let unit = unit.map_or(String::new(), |detail| format!("; recording unit {detail}"));
        Outcome::Partial(format!(
            "{}/{possible} frame edges compared; unrecorded {}{unit}",
            possible - missing_count,
            missing.join(", ")
        ))
    }
}

#[cfg(test)]
#[path = "engine_checks.rs"]
mod tests;

#[cfg(test)]
#[path = "engine_cases.rs"]
mod cases;
