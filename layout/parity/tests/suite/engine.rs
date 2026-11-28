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
    if case.extra == "paint-order" {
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
}

impl Shaper for Metrics {
    fn metrics(&mut self, font: FontId) -> FontMetrics {
        let face = self.faces[font.0 as usize];
        let mut metrics = DeterministicShaper { em: face.height }.metrics(font);
        if self.kernel_publication {
            // The kernel publishes the measured height as one value. Splitting
            // it into independently rounded fractions adds a layout unit.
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
    edges: [f64; 6],
    content_origin: [f64; 2],
    first_line_y: Option<f64>,
    scroll: Option<Scroll>,
}

/// A scroll container's published scrollport and overflow origin, with the
/// computed border widths (top, right, bottom, left) that place its port.
#[derive(Clone, Copy)]
struct Scroll {
    port: [f64; 4],
    origin: [f64; 2],
    border: [f64; 4],
}

struct Frames {
    nodes: HashMap<u32, Geometry>,
    anonymous: HashMap<u32, Geometry>,
    /// The first laid-out scroll container published without scroll geometry.
    absent_scroll: Option<u32>,
    columns: super::columns::Observations,
}

fn publish_hidden_rows(
    case: &Case,
    computed: &HashMap<u32, Computed>,
    keys: &HashMap<u32, NodeKey>,
    placed: &mut HashMap<NodeKey, Geometry>,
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
                let Some(parent) = placed.get(&keys[&parent]) else {
                    continue;
                };
                [parent.edges[0], parent.edges[1]]
            }
            None => [0.; 2],
        };
        placed.entry(keys[&node.id]).or_insert(Geometry {
            edges: [origin[0], origin[1], 0., 0., 0., 0.],
            content_origin: origin,
            first_line_y: None,
            scroll: None,
        });
    }
}

const GEOMETRY_FIELDS: [&str; 6] = [
    "x",
    "y",
    "width",
    "height",
    "content-width",
    "content-height",
];
const SCROLL_FIELDS: [&str; 6] = [
    "scrollport x",
    "scrollport y",
    "scrollport width",
    "scrollport height",
    "overflow x",
    "overflow y",
];
const ITEM_EDGES: [&str; 4] = ["item x", "item y", "item width", "item height"];

fn geometry(arena: &FragmentArena, f: &Fragment, x: f64, y: f64, read_line: bool) -> Geometry {
    let first_line_y = f.lines.filter(|_| read_line).map(|id| {
        let bytes = arena.lines(id);
        // Two pairs of u64 range endpoints and the inline coordinate precede block.
        let raw = i32::from_le_bytes(bytes[36..40].try_into().unwrap());
        y + LayoutUnit::from_raw(raw).to_f64()
    });
    Geometry {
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
        scroll: None,
    }
}

pub fn evaluate(case: &super::corpus::RecordedCase, shift: f64) -> Outcome {
    judge(
        case,
        &case.native,
        || case.expected.clone(),
        |r| r,
        |expected, frames| match &case.columns {
            Some(capture) => capture.compare(&frames.columns, case.rule),
            None => compare(case, expected, &frames, shift),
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

fn judge(
    case: &Case,
    inputs: &std::collections::BTreeMap<u32, super::corpus::native::Native>,
    expected: impl FnOnce() -> super::Expected,
    configure: impl FnOnce(SolverRegistry) -> SolverRegistry,
    compare_frames: impl FnOnce(&super::Expected, Frames) -> Outcome,
) -> Outcome {
    if !case.extra.is_empty() {
        return Outcome::Unsupported(case.extra.clone());
    }
    let mut tree = SimpleTree::default();
    let mut host = super::corpus::native::Host::default();
    let mut keys = HashMap::new();
    let mut anonymous = HashMap::new();
    let mut computed = HashMap::new();
    let mut fonts = HashMap::new();
    let mut faces = Vec::new();
    let mut root = None;
    let mut viewport_shift = 0.;
    let mut root_solver = Solver::Block;
    for node in &case.nodes {
        let family = missing_kind(&node.kind);
        let parent = node.parent.map(|p| keys[&p]);
        let mut computed_style = match compute_for_node_with_columns(
            &node.css,
            node.parent.map(|p| &computed[&p]),
            &mut tree.calc,
            super::style::default_overflow(&node.kind),
            case.columns.is_some(),
        ) {
            Ok(s) => s,
            Err(reason) => return Outcome::unsupported(reason),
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
                case.columns.is_none(),
            ) {
                Ok(leaf) => leaf,
                Err(reason) => return Outcome::unsupported(reason),
            }
        } else {
            None
        };
        let s = &computed_style.style;
        if case.kernel_publication {
            if s.writing != Writing::default() {
                return Outcome::unsupported("scroll extent writing mode");
            }
            if s.border.right != LayoutUnit::ZERO || s.border.bottom != LayoutUnit::ZERO {
                return Outcome::unsupported("scroll extent end border");
            }
        }
        let wrapped = parent.is_none()
            && (matches!(s.position, Position::Absolute | Position::Fixed)
                || (case.flex_root_in_viewport && solver(s) == Solver::Flex));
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
        // An in-flow root's top margin collapses through the outer rectangle,
        // which has no edges of its own, and so moves that rectangle, the
        // containing block of the root's positioned descendants, with it.
        let mut s = s.clone();
        let s = &mut s;
        if wrapped && !matches!(s.position, Position::Absolute | Position::Fixed) {
            let width = match case.offer[0] {
                Available::Definite(v) => Some(v),
                _ => None,
            };
            if s.margin[0] != LengthValue::Auto {
                match exact_layout::resolve_length(s.margin[0], width, &tree.calc) {
                    Ok(Some(top)) => viewport_shift = top.to_f64(),
                    _ => return Outcome::unsupported("root margin"),
                }
                s.margin[0] = LengthValue::Px(0.);
            }
        }
        let key = tree.insert(parent, s.clone());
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
            let owner = if matches!(solver(s), Solver::Grid | Solver::Flex) {
                let anon = tree.insert(
                    Some(key),
                    BoxStyle {
                        display: Display::Block,
                        writing: s.writing,
                        ..Default::default()
                    },
                );
                tree.set_text_style(anon, text_style.clone());
                anonymous.insert(node.id, anon);
                anon
            } else {
                key
            };
            tree.set_text(owner, node.text.clone());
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
    // A button gives its content its own control font, which the case's
    // faces do not model: a button whose content forms lines is refused
    // until they do.
    let mut in_button = HashSet::new();
    for n in &case.nodes {
        let button = n.kind == "Pressable"
            && inputs
                .get(&n.id)
                .is_none_or(|data| data.properties().str(exact_kernel::PropId::Href).is_none());
        let inside = n.parent.is_some_and(|p| in_button.contains(&p));
        if !hidden.contains(&n.id) && (button || inside) {
            in_button.insert(n.id);
            // Text, and the strut of any line box, take the control font.
            let inline = matches!(
                computed[&n.id].style.display,
                Display::Inline | Display::InlineBlock | Display::InlineFlex | Display::InlineGrid
            );
            if !n.text.is_empty() || inside && inline {
                return Outcome::unsupported("button-text-font");
            }
        }
    }
    let expected = expected();
    let result = catch_unwind(AssertUnwindSafe(|| {
        let mut registry = SolverRegistry::new(exact_layout_block::block_factory);
        registry.register_measured_leaves();
        exact_layout_flex::register_flex(&mut registry);
        exact_layout_grid::register_grid(&mut registry);
        if case.columns.is_some() {
            exact_layout_columns::register_columns(&mut registry);
        }
        let (flex, grid) = (registry.flex, registry.grid);
        let faces = Rc::new(faces);
        let metrics = faces.clone();
        let kernel_publication = case.kernel_publication;
        // A button's frame, and whether its automatic inline size fits its
        // content, by the rule the corpus uses.
        let buttons: HashMap<NodeKey, bool> = case
            .nodes
            .iter()
            .filter(|n| n.kind == "Pressable" && !hidden.contains(&n.id))
            .filter(|n| {
                inputs
                    .get(&n.id)
                    .is_none_or(|data| data.properties().str(exact_kernel::PropId::Href).is_none())
            })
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
        let registry = registry.with_configured_factory(move |question| {
            let metrics = metrics.clone();
            let block = move |kind: &QuestionKind| -> Box<dyn SolverFrame> {
                let frame = exact_layout_block::BlockFrame::new(kind);
                let frame = if aligned {
                    frame.with_block_alignment()
                } else {
                    frame
                };
                Box::new(frame.with_font_services(Box::new(Metrics {
                    faces: metrics.clone(),
                    kernel_publication,
                })))
            };
            let node = question.node;
            let frame: Box<dyn SolverFrame> = match (question.solver, buttons.get(&node)) {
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
        let mut job = LayoutJob::new(1, 1, tree, configure(registry));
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
        job.start(root, space, root_solver)?;
        let fragment = loop {
            match job.step(&mut Budget::new(4096)) {
                Poll::Done(accepted) => break accepted.root,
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
        };
        let line_nodes: HashSet<_> = case
            .anonymous
            .iter()
            .filter_map(|(id, check)| check.line_y.and_then(|_| anonymous.get(id).copied()))
            .collect();
        let mut placed = HashMap::new();
        let mut absent_scroll = None;
        let mut columns = super::columns::Observations::default();
        let column_ids = case.columns.as_ref().map(|_| {
            keys.iter()
                .map(|(&id, &key)| (key, id))
                .collect::<HashMap<_, _>>()
        });
        let (x, y) = margins.map_or((0., viewport_shift), |m| {
            m.origin(job.arena().get(fragment).size.width)
        });
        let mut stack = vec![(fragment, x, y)];
        while let Some((id, x, y)) = stack.pop() {
            let f = job.arena().get(id);
            let mut frame = geometry(job.arena(), &f, x, y, line_nodes.contains(&f.node));
            let scroller = scrollers.get(&f.node);
            if let (Some(scroll), Some(&(_, border))) = (f.scroll, scroller) {
                let (port, overflow) = (scroll.port, scroll.overflow);
                frame.scroll = Some(Scroll {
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
                // Translate the fragment's scroll area to the padding origin.
                for (axis, border) in [f.border.left, f.border.top].into_iter().enumerate() {
                    let border = border.to_f64();
                    let floor = frame.edges[axis + 2] - border;
                    frame.edges[axis + 4] = (frame.edges[axis + 4] - border).max(floor);
                }
            }
            if let Some(id) = column_ids.as_ref().and_then(|ids| ids.get(&f.node)) {
                columns.add(*id, job.arena(), &f, frame.edges);
            }
            placed.insert(f.node, frame);
            stack.extend(
                f.children
                    .iter()
                    .map(|c| (c.fragment, x + c.offset.x.to_f64(), y + c.offset.y.to_f64())),
            );
        }
        if case.kernel_publication {
            publish_hidden_rows(case, &computed, &keys, &mut placed);
        }
        let collect = |keys: HashMap<_, _>| {
            keys.into_iter()
                .filter_map(|(id, key)| placed.get(&key).map(|r| (id, *r)))
                .collect()
        };
        Ok::<_, LayoutRefusal>(Frames {
            nodes: collect(keys),
            anonymous: collect(anonymous),
            absent_scroll,
            columns,
        })
    }));
    match result {
        Ok(Ok(frames)) => compare_frames(&expected, frames),
        Ok(Err(LayoutRefusal::UnsupportedFragmentation(reason))) if case.columns.is_some() => {
            Outcome::unsupported(reason)
        }
        Ok(Err(reason)) => Outcome::Differs(format!("solver refused: {reason:?}")),
        Err(message) => {
            let m = message
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| message.downcast_ref::<&str>().copied())
                .unwrap_or("non-string panic");
            Outcome::Differs(format!("panic {}", m.replace(['\r', '\t', '\n'], " ")))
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

/// Classifies one compared field: `None` when it agrees, `Some(Ok)` with the
/// diagnostic when it is a recording unit, `Some(Err)` when it differs.
pub(super) fn field(
    rule: ComparisonRule,
    id: u32,
    edge: &str,
    want: f64,
    got: Option<f64>,
) -> Option<Result<String, String>> {
    // The ledger compares by equality, then the recording unit. A value
    // the source assertion's tolerance accepts still differs here; the
    // detail says so.
    match got {
        // The browser's values are f32.
        Some(got) if got as f32 == want as f32 => None,
        Some(got) if ComparisonRule::recording_unit(got, want) => {
            Some(Ok(format!("#{id} {edge} expected {want} got {got}")))
        }
        Some(got) if rule.accepts(got, want) => Some(Err(format!(
            "#{id} {edge} expected {want} got {got}, within the source's tolerance"
        ))),
        Some(got) => Some(Err(format!("#{id} {edge} expected {want} got {got}"))),
        None => Some(Err(format!("#{id} {edge} expected {want} got absent"))),
    }
}

fn compare(case: &Case, expected: &super::Expected, frames: &Frames, shift: f64) -> Outcome {
    let mut unit = None;
    let mut assertion = |id, edge, want, got| match field(case.rule, id, edge, want, got)? {
        Ok(detail) => {
            unit.get_or_insert(detail);
            None
        }
        Err(detail) => Some(Outcome::Differs(detail)),
    };
    if let Some(id) = frames.absent_scroll {
        return Outcome::Differs(format!(
            "#{id} scroll container published no scroll geometry"
        ));
    }
    let mut asserted = 0;
    for (id, expected) in expected {
        // The kernel's scrollport is its padding box (it reserves no gutter)
        // and its scrollable overflow begins at the padding origin.
        let scroll = frames.nodes.get(id).and_then(|r| r.scroll);
        if let Some(Scroll {
            port,
            origin,
            border: [top, right, bottom, left],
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
                asserted += 1;
                if let Some(difference) = assertion(*id, edge, want, Some(got)) {
                    return difference;
                }
            }
        }
        for (i, edge) in GEOMETRY_FIELDS.into_iter().enumerate() {
            let Some(want) = expected[i] else { continue };
            let mut origin = 0.;
            if let Some((_, parent)) = case
                .relative_pair
                .filter(|&(child, _)| child == *id && i < 2)
            {
                let Some(rect) = frames.nodes.get(&parent) else {
                    return Outcome::Differs(format!(
                        "#{id} {edge} expected {want} got absent origin #{parent}"
                    ));
                };
                origin = rect.edges[i];
            }
            let got = frames
                .nodes
                .get(id)
                .map(|r| r.edges[i] - origin + if i == 0 { shift } else { 0. });
            asserted += 1;
            if let Some(difference) = assertion(*id, edge, want, got) {
                return difference;
            }
        }
    }
    for (id, expected) in &case.anonymous {
        let item = frames.anonymous.get(id).zip(frames.nodes.get(id));
        if let Some(rect) = expected.item {
            for (i, edge) in ITEM_EDGES.into_iter().enumerate() {
                let got = item.map(|(item, owner)| {
                    item.edges[i] - owner.content_origin.get(i).copied().unwrap_or_default()
                });
                asserted += 1;
                if let Some(difference) = assertion(*id, edge, rect[i], got) {
                    return difference;
                }
            }
        }
        if let Some(want) = expected.line_y {
            let got = item
                .and_then(|(item, owner)| item.first_line_y.map(|y| y - owner.content_origin[1]));
            asserted += 1;
            if let Some(difference) = assertion(*id, "line y", want, got) {
                return difference;
            }
        }
    }
    if asserted == 0 {
        // Agreement needs at least one recorded edge, not only a laid-out tree.
        return Outcome::unsupported("source asserts a relation, not geometry");
    }
    let recorded: HashMap<_, _> = expected.iter().map(|(id, edges)| (*id, edges)).collect();
    let mut missing = Vec::new();
    let mut missing_count = 0;
    let mut scroll_possible = 0;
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
        if frames.nodes.get(&id).is_some_and(|g| g.scroll.is_some()) {
            // A scroll container's row compares its scrollport and both extents.
            scroll_possible += 6;
            if !case.kernel_publication {
                missing.push(format!("#{id} scrollport"));
                missing_count += 4;
            }
            let extents = recorded.get(&id).map_or([None; 2], |e| [e[4], e[5]]);
            for (field, value) in GEOMETRY_FIELDS[4..].iter().zip(extents) {
                if value.is_none() {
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
        let possible = 4 * (case.nodes.len() + frames.anonymous.len()) + scroll_possible;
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
mod tests {
    use super::*;

    #[test]
    fn cross_axis_seed_exposes_missing_capture() {
        let line = include_str!("../../cases/browser_flex.cases")
            .lines()
            .find(|line| line.starts_with("[\"793/flex flex-start\","))
            .unwrap();
        let mut case = super::super::corpus::rust_case(line);
        let move_item = |case: &Case| {
            judge(
                case,
                &Default::default(),
                || case.expected.clone(),
                |registry| registry,
                |expected, mut frames| {
                    frames.nodes.get_mut(&2).unwrap().edges[0] += 1.;
                    compare(case, expected, &frames, 0.)
                },
            )
        };
        let detail = "4/12 frame edges compared; unrecorded #1 (all edges), #2 x, #2 y, #3 x, #3 y";
        assert_eq!(evaluate(&case, 0.), Outcome::Partial(detail.into()));
        assert_eq!(move_item(&case), Outcome::Partial(detail.into()));
        println!("793/flex flex-start: moving #2 x by 1 px is invisible: {detail}");
        case.expected[0].1[0] = Some(0.);
        assert!(matches!(evaluate(&case, 0.), Outcome::Partial(_)));
        assert!(
            matches!(move_item(&case), Outcome::Differs(detail) if detail == "#2 x expected 0 got 1")
        );
    }

    #[test]
    fn line_origin_reads_the_published_block_coordinate() {
        let mut tree = SimpleTree::default();
        let root = tree.insert(
            None,
            BoxStyle {
                padding: [
                    LengthValue::Px(7.),
                    LengthValue::Auto,
                    LengthValue::Auto,
                    LengthValue::Auto,
                ],
                ..Default::default()
            },
        );
        tree.set_text(root, "x".into());
        let registry = SolverRegistry::new(exact_layout_block::block_factory);
        let mut job = LayoutJob::new(1, 1, tree, registry);
        job.start(root, ConstraintSpace::default(), Solver::Block)
            .unwrap();
        let mut shaper = DeterministicShaper::default();
        let root = loop {
            match job.step(&mut Budget::new(256)) {
                Poll::Done(accepted) => break accepted.root,
                Poll::NeedsShaping(batch) => {
                    for (ticket, input) in batch.requests {
                        job.deliver_shaping(ticket, Ok(shaper.shape(&input.request())))
                            .unwrap();
                    }
                }
                Poll::Yielded => (),
                Poll::Refused(reason) => panic!("padded block refused: {reason:?}"),
            }
        };
        let arena = job.arena();
        assert_eq!(
            geometry(arena, &arena.get(root), 0., 3., true).first_line_y,
            Some(10.)
        );
    }

    #[test]
    fn reference_and_candidate_metrics_use_font_size_for_x_height() {
        use exact_kernel::text::Paragraph;
        use exact_kernel::{
            AxisOffer, LineHeight, MonospaceMeasurer, StyleProps, TextBoxEdge, TextBoxTrim,
            TextMeasureRequest, TextMeasurer, TextRun,
        };

        for (font_size, expected) in [(16., 8.), (20., 10.)] {
            let mut style = StyleProps::default();
            style.font_size = font_size;
            style.line_height = LineHeight::Length(18.);
            let paragraph = Paragraph::from_style(&style);
            let runs = [TextRun::new("x", paragraph.strut)];
            let mut request = TextMeasureRequest {
                runs: &runs,
                paragraph,
                width: AxisOffer::MaxContent,
                height: AxisOffer::MaxContent,
                exclusions: &[],
                atoms: Default::default(),
            };
            let mut reference = MonospaceMeasurer::default();
            let untrimmed = reference.measure(&request);
            request.paragraph.text_box_trim = TextBoxTrim::TrimBoth;
            request.paragraph.text_box_edge = TextBoxEdge::ExAlphabetic;
            let trimmed = reference.measure(&request);
            assert_eq!(trimmed.first_baseline, Some(expected));
            let faces = vec![Face {
                size: font_size,
                height: 18.,
                advance: font_size * 0.6,
            }];
            let metrics = Metrics {
                faces: Rc::new(faces),
                kernel_publication: false,
            }
            .metrics(FontId(0));
            assert_eq!(Some(metrics.x_height), trimmed.first_baseline);
            assert_eq!(Some(metrics.ascent), untrimmed.first_baseline);
            assert!((metrics.ascent + metrics.descent - untrimmed.height).abs() < 0.001);
        }
    }
    #[test]
    fn refusal_is_a_difference_on_an_admitted_grid() {
        let case = Case {
            nodes: vec![super::super::Node::view(
                1,
                None,
                "display:grid;width:20px;height:20px;grid-template-columns:20px".into(),
            )],
            expected: vec![(1, [Some(0.), Some(0.), Some(20.), Some(20.), None, None])],
            ..Default::default()
        };
        let case = super::super::corpus::RecordedCase {
            case,
            ..Default::default()
        };
        assert_eq!(evaluate(&case, 0.), Outcome::Matched);
        for refusal in [
            LayoutRefusal::UnlinkedSolver("grid"),
            LayoutRefusal::GridTrackLimit {
                maximum: exact_layout_grid::MAX_GRID_TRACKS,
            },
        ] {
            let outcome = judge(
                &case,
                &Default::default(),
                || case.expected.clone(),
                |mut registry| {
                    registry.grid = match refusal {
                        LayoutRefusal::UnlinkedSolver(_) => {
                            |_, _| Err(LayoutRefusal::UnlinkedSolver("grid"))
                        }
                        _ => |_, _| {
                            Err(LayoutRefusal::GridTrackLimit {
                                maximum: exact_layout_grid::MAX_GRID_TRACKS,
                            })
                        },
                    };
                    registry
                },
                |expected, frames| compare(&case, expected, &frames, 0.),
            );
            assert_eq!(
                outcome,
                Outcome::Differs(format!("solver refused: {refusal:?}"))
            );
        }
        let mut too_many = case;
        too_many.nodes[0].css = "display:grid;grid-template-columns:repeat(4097,1px)".into();
        assert_eq!(
            evaluate(&too_many, 0.),
            Outcome::unsupported("grid-track-limit")
        );
    }

    #[test]
    fn tolerance_and_floor_compare_at_their_source_boundaries() {
        use ComparisonRule::*;
        for (rule, at, beyond) in [
            (Centipixel, 0.01, 0.010_001),
            (FiveCentipixels, 0.05, 0.050_001),
            (UnderTwoCentipixels, 0.019_999, 0.02),
            (LayoutUnit, 1. / 64., 2. / 64.),
            (FlooredUnits, 0.015, 1. / 64.),
            (Exact, 0., 0.000_001),
        ] {
            assert!(rule.accepts(at, 0.));
            assert!(!rule.accepts(beyond, 0.));
        }
        assert!(!FlooredUnits.accepts(-0.001, 0.));
    }

    /// Republishes each finished block fragment without its scroll geometry,
    /// keeping its ordinary overflow.
    struct WithoutScroll(Box<dyn SolverFrame>);

    impl SolverFrame for WithoutScroll {
        fn step(&mut self, ctx: &mut StepContext<'_>, budget: &mut Budget) -> FrameStep {
            match self.0.step(ctx, budget) {
                FrameStep::Finish(FrameAnswer::Layout(id)) => {
                    let fragment = Fragment {
                        scroll: None,
                        ..(*ctx.arena.get(id)).clone()
                    };
                    ctx.arena.release(id);
                    FrameStep::Finish(FrameAnswer::Layout(ctx.arena.insert(fragment)))
                }
                step => step,
            }
        }
    }

    #[test]
    fn a_scroll_container_without_scroll_geometry_differs() {
        let lines = include_str!("../../cases/browser_scroll_padding.cases").lines();
        for line in lines.filter(|line| line.starts_with('[')) {
            let case = super::super::corpus::rust_case(line);
            assert!(matches!(evaluate(&case, 0.), Outcome::Partial(_)), "{line}");
            let seeded =
                judge(
                    &case,
                    &Default::default(),
                    || case.expected.clone(),
                    |registry| {
                        let mut grid = SolverRegistry::new(exact_layout_block::block_factory);
                        exact_layout_grid::register_grid(&mut grid);
                        registry.with_configured_factory(move |question| {
                            let factory = match question.solver {
                                Solver::Block => exact_layout_block::block_factory,
                                Solver::Flex => exact_layout_flex::flex_factory,
                                Solver::Grid => grid.grid,
                                _ => return None,
                            };
                            Some(factory(question.node, &question.kind).map(|frame| {
                                Box::new(WithoutScroll(frame)) as Box<dyn SolverFrame>
                            }))
                        })
                    },
                    |expected, frames| compare(&case, expected, &frames, 0.),
                );
            assert!(
                matches!(&seeded, Outcome::Differs(d) if d.ends_with("published no scroll geometry")),
                "{line}: {seeded:?}"
            );
        }
    }

    #[test]
    fn comparison_refuses_changes_to_either_content_extent() {
        let case = Case {
            nodes: vec![
                super::super::Node::view(1, None, "width:20px;height:20px".into()),
                super::super::Node::view(2, Some(1), "width:30px;height:40px".into()),
            ],
            expected: vec![(1, [0., 0., 20., 20., 30., 40.].map(Some))],
            ..Default::default()
        };
        let case = super::super::corpus::RecordedCase {
            case,
            ..Default::default()
        };
        assert_eq!(
            evaluate(&case, 0.),
            Outcome::Partial("4/8 frame edges compared; unrecorded #2 (all edges)".into())
        );
        for (i, edge) in [(4, "content-width"), (5, "content-height")] {
            let outcome = with_expected(&case, 0., || {
                let mut expected = case.expected.clone();
                *expected[0].1[i].as_mut().unwrap() += 1.;
                expected
            });
            assert!(matches!(outcome, Outcome::Differs(detail) if detail.contains(edge)));
        }
    }
}

#[cfg(test)]
#[path = "engine_cases.rs"]
mod cases;
