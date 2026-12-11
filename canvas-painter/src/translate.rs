use crate::dashes::{Pattern as DashPattern, Stroke, Unit};
use crate::gradient::{Definition, Kind, STOP_POINTS};
use crate::image::{IMAGE_BYTES, Image, ImageShade, Tiling};
use crate::records::*;
use crate::shapes::{aliased, polyline};
use crate::strokes::{dashed, outlines, undashed};
use exact_canvas::{
    COMPOSITE,
    geom::Matrix,
    list::{Op, Record, records, text_at},
};
use exact_gpu_painter::*;
use std::{
    collections::HashMap,
    sync::{Arc, Weak},
};

/// Points one canvas generation may hold and one callback may generate:
/// recorded path verbs, flattened and stroked outline vertices, clip copies
/// and gradient stop snapshots, dash entries and interval transitions.
pub const RECORDING_POINTS: usize = 1 << 22;

#[derive(Debug, PartialEq, Eq)]
pub enum CanvasError {
    Malformed(String),
    Unsupported(&'static str),
    /// The recording needs more geometry than [`RECORDING_POINTS`].
    Exhausted(&'static str),
    /// Images or blurs need more than a stated cap: what, and the cap.
    Over(&'static str, u64),
}

impl std::fmt::Display for CanvasError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Malformed(reason) => write!(f, "cannot replay canvas recording: {reason}"),
            Self::Unsupported(call) => write!(f, "painter does not support {call}"),
            Self::Exhausted(what) => write!(
                f,
                "canvas recording exceeds the painter's {RECORDING_POINTS}-point budget at \
                 {what}; draw fewer or simpler paths per canvas"
            ),
            Self::Over(what, cap) => write!(
                f,
                "canvas {what} exceed the painter's cap of {cap}; supply smaller images or \
                 draw smaller shadow blurs"
            ),
        }
    }
}

impl std::error::Error for CanvasError {}

pub(crate) fn spent(what: &'static str) -> impl Fn(Exhausted) -> CanvasError {
    move |_| CanvasError::Exhausted(what)
}

/// Development-only work counted where it is done.
#[cfg(debug_assertions)]
#[derive(Clone, Debug, Default)]
pub(crate) struct Work {
    pub records: usize,
    pub operands: usize,
    pub path_verbs: usize,
}

macro_rules! count {
    ($ctx:expr, $field:ident, $amount:expr) => {{
        #[cfg(debug_assertions)]
        {
            $ctx.work.$field += $amount;
        }
    }};
}

#[derive(Clone, Copy, Debug)]
enum Verb {
    Move([f64; 2]),
    Line([f64; 2]),
    Quad([f64; 4]),
    Cubic([f64; 6]),
    Close,
}

impl Verb {
    fn points(self) -> usize {
        match self {
            Self::Close => 1,
            Self::Move(_) | Self::Line(_) => 1,
            Self::Quad(_) => 2,
            Self::Cubic(_) => 3,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
struct StrokeKey {
    revision: u64,
    matrix: [f64; 4],
    width: f32,
    cap: LineCap,
    join: LineJoin,
    miter: f32,
    offset: f64,
    rectangle: bool,
}

#[cfg(not(test))]
type Verbs = Vec<Verb>;
#[cfg(test)]
use path_budget_tests::Verbs;

/// A recorded path in canvas coordinates, with the device geometry of its
/// last fill and stroke shared by every draw until the path changes.
#[derive(Default)]
struct Geometry {
    verbs: Verbs,
    points: usize,
    /// A segment or a closed subpath paints; a closed point draws its cap.
    painted: bool,
    revision: u64,
    fill: Option<(u64, Arc<Path>)>,
    stroke: Option<(StrokeKey, Held, Arc<Path>)>,
    /// The revision at which the list said the path is its author's
    /// rectangle, for the next stroke of it.
    rectangle: Option<u64>,
}

/// The pattern a stroke's geometry was cut by, if any, not kept alive, and
/// the translation it was cut under: a dashed stroke is cut in the author's
/// user space, which the translation moves.
type Held = Option<(Weak<dyn DashPattern>, [f64; 2])>;

impl Geometry {
    fn mark(&self) -> Mark {
        Mark::Length(self.verbs.len(), self.points, self.painted)
    }
}

#[derive(Clone, Copy)]
enum Paint {
    Solid([f32; 4]),
    Gradient(u32),
    Pattern(u32),
}

/// A `createPattern` result: its image, the directions it repeats in and
/// its pattern matrix.
#[derive(Clone)]
struct Pattern {
    image: Arc<Image>,
    repeats: [bool; 2],
    matrix: Matrix,
}

/// One clip, sharing the clips under it with every saved state.
struct ClipNode {
    path: Arc<Path>,
    rule: FillRule,
    parent: Option<Arc<ClipNode>>,
}

#[derive(Clone)]
struct State {
    matrix: Matrix,
    fill: Paint,
    stroke: Paint,
    style: StrokeStyle,
    dash: Option<Arc<dyn DashPattern>>,
    /// Entries held by distinct patterns from the outermost save through this state.
    dash_points: usize,
    dash_offset: f64,
    alpha: f32,
    composite: &'static str,
    clip: Option<Arc<ClipNode>>,
    shadow: [f32; 4],
    shadow_blur: f64,
    shadow_offset: [f64; 2],
    /// `imageSmoothingEnabled`, and `imageSmoothingQuality` from 0 (low).
    smoothing: (bool, u8),
}

impl Default for State {
    fn default() -> Self {
        Self {
            matrix: Matrix::IDENTITY,
            fill: Paint::Solid([0., 0., 0., 1.]),
            stroke: Paint::Solid([0., 0., 0., 1.]),
            style: StrokeStyle::default(),
            dash: None,
            dash_points: 0,
            dash_offset: 0.,
            alpha: 1.,
            composite: "source-over",
            clip: None,
            shadow: [0.; 4],
            shadow_blur: 0.,
            shadow_offset: [0.; 2],
            smoothing: (true, 0),
        }
    }
}

/// What a refused callback must put back. Paths and the saved-state stack
/// only grow or are cleared within a callback, so a length or the moved-out
/// original restores each.
enum Mark {
    Length(usize, usize, bool),
    Cleared(Verbs, usize, bool),
}

enum Undo {
    Defined(u32),
    Stop(u32, u64),
    Image(u32),
    Pattern(u32, Option<Pattern>),
}

struct Journal {
    state: State,
    floor: usize,
    popped: Vec<State>,
    current: Mark,
    temporary: Mark,
    gradients: Vec<Undo>,
    retained: usize,
}

/// One canvas generation's translation state, kept between callbacks.
pub struct Context {
    size: [u32; 2],
    state: State,
    stack: Vec<State>,
    current: Geometry,
    temporary: Geometry,
    gradients: HashMap<u32, Definition>,
    /// Images the host supplied by source and their bytes; the source each
    /// id the list has defined names, resolved when it is drawn; patterns.
    sources: HashMap<String, Arc<Image>>,
    image_bytes: u64,
    images: HashMap<u32, String>,
    patterns: HashMap<u32, Pattern>,
    /// Points held between callbacks: path verbs and gradient stops.
    retained: usize,
    /// The dash link unit, where the context's maker gave it.
    dashes: Option<&'static dyn Unit>,
    #[cfg(debug_assertions)]
    pub(crate) work: Work,
}

/// One callback's translation: the list it builds, its point allowance and
/// the blur samples its list may still take.
struct Pass {
    list: PaintList,
    left: Allowance,
    blur_left: u64,
    journal: Journal,
}

fn transform(matrix: Matrix, op: Op) -> Result<Transform, CanvasError> {
    let t = matrix.operands().map(|x| x as f32);
    if t.into_iter().all(f32::is_finite) {
        Ok(Transform(t))
    } else {
        Err(malformed(op, "matrix exceeds the painter's finite range"))
    }
}

fn linear(m: Matrix) -> Matrix {
    let [a, b, c, d, _, _] = m.operands();
    Matrix::new(a, b, c, d, 0., 0.)
}

fn fill_rule(r: Record<'_>) -> Result<FillRule, CanvasError> {
    Ok([FillRule::NonZero, FillRule::EvenOdd][choice(r, 2)?])
}

impl Context {
    pub fn new(size: [u32; 2]) -> Result<Self, CanvasError> {
        if size.contains(&0) {
            return Err(CanvasError::Malformed("empty backing store".into()));
        }
        Ok(Self {
            size,
            state: State::default(),
            stack: vec![],
            current: Geometry::default(),
            temporary: Geometry::default(),
            gradients: HashMap::new(),
            sources: HashMap::new(),
            image_bytes: 0,
            images: HashMap::new(),
            patterns: HashMap::new(),
            retained: 0,
            dashes: None,
            #[cfg(debug_assertions)]
            work: Work::default(),
        })
    }

    /// Give the context the dash link unit (`exact_canvas_painter_dash::DASHES`),
    /// for a list schema that carries the line-dash records. Without it a
    /// `setLineDash` list that is not empty is refused by name.
    pub fn with_dashes(mut self, unit: &'static dyn Unit) -> Self {
        self.dashes = Some(unit);
        self
    }

    pub fn size(&self) -> [u32; 2] {
        self.size
    }

    /// Supply the decoded image the list names by `source`, before or after
    /// the list defines it, once a source. Its bytes are charged against
    /// [`IMAGE_BYTES`] for the life of the context; a refusal changes nothing.
    pub fn add_image(&mut self, source: &str, image: Image) -> Result<(), CanvasError> {
        let Some(bytes) = image.bytes() else {
            return Err(CanvasError::Malformed(
                "image dimensions are zero or do not match its pixels".into(),
            ));
        };
        if self.sources.contains_key(source) {
            return Err(CanvasError::Malformed(format!(
                "image source {source:?} was already supplied"
            )));
        }
        let total = self.image_bytes + bytes;
        if total > IMAGE_BYTES {
            return Err(CanvasError::Over("decoded image bytes", IMAGE_BYTES));
        }
        self.image_bytes = total;
        self.sources.insert(source.to_owned(), Arc::new(image));
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn stops(&self, id: u32) -> usize {
        self.gradients[&id].stops()
    }

    /// Translate one callback's ordered lists. A refusal leaves the context
    /// exactly as it was before the call.
    pub fn translate(&mut self, lists: &[&[u8]]) -> Result<PaintList, CanvasError> {
        let mut pass = Pass {
            list: PaintList::default(),
            left: Allowance(
                RECORDING_POINTS.saturating_sub(self.retained + self.state.dash_points),
            ),
            blur_left: BLUR_SAMPLES,
            journal: Journal {
                state: self.state.clone(),
                floor: self.stack.len(),
                popped: vec![],
                current: self.current.mark(),
                temporary: self.temporary.mark(),
                gradients: vec![],
                retained: self.retained,
            },
        };
        // An outer level, so `reset` can restore the painter to no clip.
        pass.list.save();
        let result = self.reestablish(&mut pass).and_then(|()| {
            for bytes in lists {
                framed(bytes)?;
                for r in records(bytes).map_err(|e| CanvasError::Malformed(e.0))? {
                    self.record(&mut pass, r)?;
                }
            }
            Ok(())
        });
        match result {
            Ok(()) => Ok(pass.list),
            Err(error) => {
                self.rollback(pass.journal);
                Err(error)
            }
        }
    }

    fn rollback(&mut self, j: Journal) {
        self.state = j.state;
        self.stack.truncate(j.floor);
        self.stack.extend(j.popped.into_iter().rev());
        for (geometry, mark) in [
            (&mut self.current, j.current),
            (&mut self.temporary, j.temporary),
        ] {
            (geometry.points, geometry.painted) = match mark {
                Mark::Length(n, points, painted) => {
                    geometry.verbs.truncate(n);
                    (points, painted)
                }
                Mark::Cleared(verbs, points, painted) => {
                    geometry.verbs = verbs;
                    (points, painted)
                }
            };
            geometry.revision += 1;
            geometry.fill = None;
            geometry.stroke = None;
        }
        for undo in j.gradients.into_iter().rev() {
            match undo {
                Undo::Defined(id) => {
                    self.gradients.remove(&id);
                }
                Undo::Stop(id, key) => {
                    if let Some(g) = self.gradients.get_mut(&id) {
                        g.remove(key);
                    }
                }
                Undo::Image(id) => {
                    self.images.remove(&id);
                }
                Undo::Pattern(id, before) => {
                    match before {
                        Some(p) => self.patterns.insert(id, p),
                        None => self.patterns.remove(&id),
                    };
                }
            }
        }
        self.retained = j.retained;
    }

    /// The painter starts each list unclipped: rebuild the saved clips.
    fn reestablish(&self, pass: &mut Pass) -> Result<(), CanvasError> {
        let mut below: Option<&Arc<ClipNode>> = None;
        for (level, state) in self.stack.iter().chain([&self.state]).enumerate() {
            let mut fresh = vec![];
            let mut node = state.clip.as_ref();
            while let Some(n) = node {
                if below.is_some_and(|b| Arc::ptr_eq(b, n)) {
                    break;
                }
                fresh.push(n);
                node = n.parent.as_ref();
            }
            for n in fresh.into_iter().rev() {
                clip(pass, n)?;
            }
            if level < self.stack.len() {
                pass.list.save();
            }
            below = state.clip.as_ref();
        }
        Ok(())
    }

    fn pop(&mut self, pass: &mut Pass) -> Option<State> {
        let state = self.stack.pop()?;
        if self.stack.len() < pass.journal.floor {
            pass.journal.floor = self.stack.len();
            pass.journal.popped.push(state.clone());
        }
        Some(state)
    }

    fn clear_path(&mut self, temporary: bool, pass: &mut Pass) {
        let (geometry, mark) = if temporary {
            (&mut self.temporary, &mut pass.journal.temporary)
        } else {
            (&mut self.current, &mut pass.journal.current)
        };
        self.retained -= geometry.points;
        if let Mark::Length(n, points, painted) = *mark {
            geometry.verbs.truncate(n);
            *mark = Mark::Cleared(std::mem::take(&mut geometry.verbs), points, painted);
        } else {
            geometry.verbs.clear();
        }
        geometry.points = 0;
        geometry.painted = false;
        geometry.revision += 1;
    }

    fn push_verb(
        &mut self,
        pass: &mut Pass,
        temporary: bool,
        verb: Verb,
    ) -> Result<(), CanvasError> {
        pass.left
            .take(verb.points())
            .map_err(spent("a path verb"))?;
        let geometry = if temporary {
            &mut self.temporary
        } else {
            &mut self.current
        };
        geometry.verbs.push(verb);
        geometry.painted |= !matches!(verb, Verb::Move(_));
        geometry.points += verb.points();
        geometry.revision += 1;
        self.retained += verb.points();
        Ok(())
    }

    fn record(&mut self, pass: &mut Pass, r: Record<'_>) -> Result<(), CanvasError> {
        count!(self, records, 1);
        if r.op == Op::LineDash {
            pass.left.take(r.len()).map_err(spent("dash lengths"))?;
        }
        for x in r.operands() {
            count!(self, operands, 1);
            if !x.is_finite() {
                return Err(malformed(r.op, "non-finite operand"));
            }
        }
        let p = |i: usize| [r.at(i), r.at(i + 1)];
        let path2d = matches!(
            r.op,
            Op::PathMoveTo | Op::PathLineTo | Op::PathQuadTo | Op::PathCubicTo | Op::PathClose
        );
        match r.op {
            Op::Save => {
                self.stack.push(self.state.clone());
                pass.list.save();
            }
            Op::Restore => {
                if let Some(saved) = self.pop(pass) {
                    self.state = saved;
                    pass.list.restore();
                }
            }
            Op::Reset => {
                for _ in 0..=self.stack.len() {
                    pass.list.restore();
                }
                pass.list.save();
                self.state = State::default();
                while self.pop(pass).is_some() {}
                self.clear_path(false, pass);
                self.clear_path(true, pass);
                let [w, h] = self.size.map(|v| v as f32);
                erase(pass, Path::rect(0., 0., w, h));
            }
            Op::SetTransform => {
                self.state.matrix =
                    Matrix::new(r.at(0), r.at(1), r.at(2), r.at(3), r.at(4), r.at(5));
            }
            Op::FillColor => self.state.fill = Paint::Solid(color(r, 0)?),
            Op::StrokeColor => self.state.stroke = Paint::Solid(color(r, 0)?),
            Op::FillGradient => self.state.fill = Paint::Gradient(self.gradient(r)?),
            Op::StrokeGradient => self.state.stroke = Paint::Gradient(self.gradient(r)?),
            Op::LinearGradient | Op::RadialGradient | Op::ConicGradient => {
                let circle = |i| [r.at(i), r.at(i + 1), r.at(i + 2)];
                let kind = match r.op {
                    Op::LinearGradient => Kind::Linear {
                        from: p(1),
                        to: p(3),
                    },
                    Op::RadialGradient if r.at(3) >= 0. && r.at(6) >= 0. => Kind::Radial {
                        from: circle(1),
                        to: circle(4),
                    },
                    Op::RadialGradient => return Err(malformed(r.op, "negative gradient radius")),
                    _ => Kind::Conic {
                        angle: r.at(1),
                        center: p(2),
                    },
                };
                let id = object_id(r)?;
                if self.gradients.contains_key(&id) {
                    return Err(malformed(r.op, "gradient id already defined"));
                }
                self.gradients.insert(id, Definition::new(kind));
                pass.journal.gradients.push(Undo::Defined(id));
            }
            Op::ColorStop => {
                let at = r.at(1);
                if !(0. ..=1.).contains(&at) {
                    return Err(malformed(r.op, "expected a stop offset from zero to one"));
                }
                let (id, rgba) = (self.gradient(r)?, color(r, 2)?);
                pass.left
                    .take(2 * STOP_POINTS)
                    .map_err(spent("a gradient stop"))?;
                let key = self.gradients.get_mut(&id).expect("checked").add(at, rgba);
                self.retained += 2 * STOP_POINTS;
                pass.journal.gradients.push(Undo::Stop(id, key));
            }
            Op::LineWidth => self.state.style.width = positive(r)?,
            Op::LineCap => {
                self.state.style.cap =
                    [LineCap::Butt, LineCap::Round, LineCap::Square][choice(r, 3)?];
            }
            Op::LineJoin => {
                self.state.style.join =
                    [LineJoin::Miter, LineJoin::Round, LineJoin::Bevel][choice(r, 3)?];
            }
            Op::MiterLimit => self.state.style.miter_limit = positive(r)?,
            Op::GlobalAlpha => {
                if !(0. ..=1.).contains(&r.at(0)) {
                    return Err(malformed(r.op, "expected alpha from zero to one"));
                }
                self.state.alpha = r.at(0) as f32;
            }
            Op::Composite => self.state.composite = COMPOSITE[choice(r, COMPOSITE.len())?],
            Op::LineDash => {
                let dash = match self.dashes {
                    Some(unit) => unit
                        .accept(&mut r.operands())
                        .map_err(|_| malformed(r.op, "expected paired nonnegative dash lengths"))?,
                    // The empty list sets no pattern and asks nothing of the unit.
                    None if r.is_empty() => None,
                    None => return Err(CanvasError::Unsupported(NO_DASH_UNIT)),
                };
                let saved = self.stack.last().map_or(0, |s| s.dash_points);
                self.state.dash_points = saved + if dash.is_some() { r.len() } else { 0 };
                self.state.dash = dash;
            }
            Op::LineDashOffset => self.state.dash_offset = r.at(0),
            Op::BeginPath => self.clear_path(false, pass),
            Op::MoveTo | Op::PathMoveTo => self.push_verb(pass, path2d, Verb::Move(p(0)))?,
            Op::LineTo | Op::PathLineTo => self.push_verb(pass, path2d, Verb::Line(p(0)))?,
            Op::QuadTo | Op::PathQuadTo => {
                let q = [r.at(0), r.at(1), r.at(2), r.at(3)];
                self.push_verb(pass, path2d, Verb::Quad(q))?
            }
            Op::CubicTo | Op::PathCubicTo => {
                let c = std::array::from_fn(|i| r.at(i));
                self.push_verb(pass, path2d, Verb::Cubic(c))?
            }
            Op::ClosePath | Op::PathClose => self.push_verb(pass, path2d, Verb::Close)?,
            Op::AxisRectangle => {
                let geometry = self.geometry_mut(r.at(0) != 0.);
                geometry.rectangle = Some(geometry.revision);
            }
            Op::Fill | Op::Stroke | Op::Clip | Op::FillPath | Op::StrokePath | Op::ClipPath => {
                let temporary = matches!(r.op, Op::FillPath | Op::StrokePath | Op::ClipPath);
                if matches!(r.op, Op::Fill | Op::Clip | Op::FillPath | Op::ClipPath) {
                    fill_rule(r)?;
                }
                if self.state.matrix.invertible() {
                    self.paint_path(pass, r, temporary)?;
                }
                if temporary {
                    self.clear_path(true, pass);
                }
            }
            Op::FillRect | Op::StrokeRect | Op::ClearRect => self.rect(pass, r)?,
            // A font record is metadata for the text draws, which are refused.
            Op::Font if r.len() < 9 => return Err(malformed(r.op, "fewer than nine operands")),
            Op::Image => {
                let id = object_id(r)?;
                if self.images.contains_key(&id) {
                    return Err(malformed(r.op, "image id already defined"));
                }
                let source = text_at(&r, 1);
                pass.left
                    .take(source.len())
                    .map_err(spent("an image source"))?;
                self.retained += source.len();
                self.images.insert(id, source);
                pass.journal.gradients.push(Undo::Image(id));
            }
            Op::Pattern => {
                let id = object_id(r)?;
                let rep = choice_at(r, 2, 4).map_err(|_| malformed(r.op, "unknown repetition"))?;
                let image = self.image_named(r.at(1), r.op)?;
                let pattern = Pattern {
                    image,
                    repeats: [rep <= 1, rep == 0 || rep == 2],
                    matrix: Matrix::IDENTITY,
                };
                let before = self.patterns.insert(id, pattern);
                pass.journal.gradients.push(Undo::Pattern(id, before));
            }
            Op::PatternTransform => {
                let id = object_id(r)?;
                let Some(pattern) = self.patterns.get_mut(&id) else {
                    return Err(malformed(r.op, "pattern was not defined"));
                };
                let before = pattern.clone();
                pattern.matrix = Matrix::new(r.at(1), r.at(2), r.at(3), r.at(4), r.at(5), r.at(6));
                pass.journal.gradients.push(Undo::Pattern(id, Some(before)));
            }
            Op::FillPattern | Op::StrokePattern => {
                let id = object_id(r)?;
                if !self.patterns.contains_key(&id) {
                    return Err(malformed(r.op, "pattern was not defined"));
                }
                match r.op {
                    Op::FillPattern => self.state.fill = Paint::Pattern(id),
                    _ => self.state.stroke = Paint::Pattern(id),
                }
            }
            Op::ImageSmoothing => {
                let enabled = choice_at(r, 0, 2)? != 0;
                let quality = choice_at(r, 1, 3)? as u8;
                self.state.smoothing = (enabled, quality);
            }
            Op::DrawImage => self.image(pass, r)?,
            Op::Font => {}
            Op::ShadowColor => self.state.shadow = color(r, 0)?,
            Op::ShadowBlur => {
                let blur = r.at(0);
                if !(blur.is_finite() && blur >= 0.) {
                    return Err(malformed(r.op, "expected a non-negative shadow blur"));
                }
                self.state.shadow_blur = blur;
            }
            Op::ShadowOffset => self.state.shadow_offset = [r.at(0), r.at(1)],
            Op::FillText | Op::StrokeText => return Err(CanvasError::Unsupported(r.op.name())),
            Op::PutImageData => self.put(pass, r)?,
        }
        Ok(())
    }

    fn gradient(&self, r: Record<'_>) -> Result<u32, CanvasError> {
        let id = object_id(r)?;
        if self.gradients.contains_key(&id) {
            Ok(id)
        } else {
            Err(malformed(r.op, "gradient was not defined"))
        }
    }

    /// Reserve the mapped input before reading it. The flatten or cut can
    /// spend that reservation on the same points; any surplus stays spent.
    fn with_materialized<T>(
        &mut self,
        pass: &mut Pass,
        temporary: bool,
        m: Matrix,
        op: Op,
        what: &'static str,
        draw: impl FnOnce(&Path, &mut Allowance) -> Result<T, CanvasError>,
    ) -> Result<T, CanvasError> {
        let mut left = pass.left;
        pass.left
            .take(self.geometry(temporary).points)
            .map_err(spent(what))?;
        count!(self, path_verbs, self.geometry(temporary).verbs.len());
        let path = materialized(self.geometry(temporary), m, op)?;
        let result = draw(&path, &mut left)?;
        pass.left.0 = pass.left.0.min(left.0);
        Ok(result)
    }

    /// The recorded path's device-space fill, shared until the path changes.
    fn filled(
        &mut self,
        pass: &mut Pass,
        temporary: bool,
        op: Op,
    ) -> Result<Arc<Path>, CanvasError> {
        let revision = self.geometry(temporary).revision;
        if let Some((at, path)) = &self.geometry(temporary).fill
            && *at == revision
        {
            return Ok(Arc::clone(path));
        }
        let device = self.fill_at(pass, temporary, op, [0.; 2], "a flattened path")?;
        self.geometry_mut(temporary).fill = Some((revision, Arc::clone(&device)));
        Ok(device)
    }

    /// The recorded path's stroke outline and, where `shadow` gives a device
    /// offset, its shadow's, the same outline moved by it before it is
    /// clipped to the device. The centreline is cut once and both are
    /// expanded from that cut. A solid stroke's user space is the canvas
    /// mapped by the inverse of the matrix's linear part, so a large
    /// translation never meets the points in `f32`; a dashed one is cut in
    /// the author's user space, where the browser measures, and its dashes
    /// are moved to that same stroke space.
    fn stroked(
        &mut self,
        pass: &mut Pass,
        temporary: bool,
        op: Op,
        shadow: Option<[f64; 2]>,
    ) -> Result<(Arc<Path>, Option<Arc<Path>>), CanvasError> {
        let revision = self.geometry(temporary).revision;
        let rectangle = self.geometry_mut(temporary).rectangle.take() == Some(revision);
        let state = &self.state;
        let [a, b, c, d, e, f] = state.matrix.operands();
        let key = StrokeKey {
            revision,
            matrix: [a, b, c, d],
            width: state.style.width,
            cap: state.style.cap,
            join: state.style.join,
            miter: state.style.miter_limit,
            offset: state.dash_offset,
            rectangle,
        };
        let held = match &self.geometry(temporary).stroke {
            Some((at, dash, path))
                if *at == key
                    && dash.as_ref().map(|(d, at)| (d.as_ptr().cast::<()>(), *at))
                        == state
                            .dash
                            .as_ref()
                            .map(|d| (Arc::as_ptr(d).cast::<()>(), [e, f])) =>
            {
                Some(Arc::clone(path))
            }
            _ => None,
        };
        if let (Some(shape), None) = (&held, shadow) {
            return Ok((Arc::clone(shape), None));
        }
        let at = |[ox, oy]: [f64; 2]| transform(Matrix::new(a, b, c, d, ox, oy), op);
        let t = at([0.; 2])?;
        let inverse = linear(state.matrix).invert().expect("an invertible matrix");
        let cut = match self.state.dash.clone() {
            None => self.with_materialized(
                pass,
                temporary,
                inverse,
                op,
                "a stroke centerline",
                |path, left| undashed(path, t, left),
            )?,
            Some(dash) => {
                let whole = self.state.matrix.invert().expect("an invertible matrix");
                let (x, y) = inverse.apply(e, f);
                self.with_materialized(
                    pass,
                    temporary,
                    whole,
                    op,
                    "a dashed stroke outline",
                    |path, left| {
                        let stroke = Stroke {
                            path,
                            shift: [x, y],
                            rectangle,
                            caps: key.cap != LineCap::Butt,
                            matrix: t,
                            offset: key.offset,
                        };
                        dashed(&*dash, &stroke, left)
                    },
                )?
            }
        };
        let shadow = match shadow {
            Some(offset) => Some(at(offset)?),
            None => None,
        };
        let fresh = held.is_none().then_some(t);
        let [shape, shadow] = outlines(
            self.state.style,
            self.state.dash.is_some(),
            cut,
            fresh,
            shadow,
            &mut pass.left,
        )?;
        let shape = match (held, shape) {
            (Some(shape), _) => shape,
            (None, Some(shape)) => {
                let dash = self.state.dash.as_ref();
                let dash = dash.map(|d| (Arc::downgrade(d), [e, f]));
                self.geometry_mut(temporary).stroke = Some((key, dash, Arc::clone(&shape)));
                shape
            }
            (None, None) => unreachable!("an outline is made where none is held"),
        };
        Ok((shape, shadow))
    }

    /// The fill moved by `offset` device pixels before it is clipped to the
    /// device.
    fn fill_at(
        &mut self,
        pass: &mut Pass,
        temporary: bool,
        op: Op,
        [ox, oy]: [f64; 2],
        what: &'static str,
    ) -> Result<Arc<Path>, CanvasError> {
        let m = Matrix::new(1., 0., 0., 1., ox, oy);
        self.with_materialized(pass, temporary, m, op, what, |path, left| {
            let contours = path
                .flatten_within(Transform::identity(), left)
                .map_err(spent(what))?;
            Ok(Arc::new(polyline(&contours)))
        })
    }

    /// Where the current state casts a shadow, its device offset.
    fn shadow_offset(&self) -> Result<Option<[f64; 2]>, CanvasError> {
        let s = &self.state;
        if s.shadow[3] == 0. || (s.shadow_blur == 0. && s.shadow_offset == [0.; 2]) {
            return Ok(None);
        }
        let [dx, dy] = s.shadow_offset;
        finite(Op::ShadowOffset, dx)?;
        finite(Op::ShadowOffset, dy)?;
        Ok(Some([dx, dy]))
    }

    fn geometry(&self, temporary: bool) -> &Geometry {
        if temporary {
            &self.temporary
        } else {
            &self.current
        }
    }

    fn geometry_mut(&mut self, temporary: bool) -> &mut Geometry {
        if temporary {
            &mut self.temporary
        } else {
            &mut self.current
        }
    }

    fn paint_path(
        &mut self,
        pass: &mut Pass,
        r: Record<'_>,
        temporary: bool,
    ) -> Result<(), CanvasError> {
        match r.op {
            Op::Clip | Op::ClipPath => {
                let path = self.filled(pass, temporary, r.op)?;
                let node = Arc::new(ClipNode {
                    path,
                    rule: fill_rule(r)?,
                    parent: self.state.clip.take(),
                });
                clip(pass, &node)?;
                self.state.clip = Some(node);
                Ok(())
            }
            _ if !self.geometry(temporary).painted => Ok(()),
            Op::Fill | Op::FillPath => {
                let rule = fill_rule(r)?;
                let path = self.filled(pass, temporary, r.op)?;
                let shadow = match self.shadow_offset()? {
                    Some(o) => Some(self.fill_at(pass, temporary, r.op, o, "a shadow outline")?),
                    None => None,
                };
                self.draw(pass, path, shadow, rule, r.op)
            }
            _ => {
                let shadow = self.shadow_offset()?;
                let (path, shadow) = self.stroked(pass, temporary, r.op, shadow)?;
                self.draw(pass, path, shadow, FillRule::NonZero, r.op)
            }
        }
    }

    fn rect(&mut self, pass: &mut Pass, r: Record<'_>) -> Result<(), CanvasError> {
        if !self.state.matrix.invertible() {
            return Ok(());
        }
        let (mut x, mut y, mut w, mut h) =
            (f32_at(r, 0)?, f32_at(r, 1)?, f32_at(r, 2)?, f32_at(r, 3)?);
        if !(x + w).is_finite() || !(y + h).is_finite() {
            return Err(malformed(
                r.op,
                "rectangle exceeds the painter's finite range",
            ));
        }
        if r.op == Op::StrokeRect {
            // The browser strokes the rectangle from its corner of least x
            // and y, clockwise, whatever the signs of its sides: where a
            // dash pattern begins.
            if w < 0. {
                (x, w) = (finite(r.op, r.at(0) + r.at(2))?, -w);
            }
            if h < 0. {
                (y, h) = (finite(r.op, r.at(1) + r.at(3))?, -h);
            }
        }
        let path = if w != 0. && h != 0. {
            Path::rect(x, y, w, h)
        } else if r.op == Op::StrokeRect && (w != 0. || h != 0.) {
            // With one side zero it is the closed subpath of its two
            // corners: joins at both, no caps, and dashed there and back.
            let mut p = Path::new();
            p.move_to(x, y).line_to(x + w, y + h).close();
            p
        } else {
            return Ok(());
        };
        let t = transform(self.state.matrix, r.op)?;
        if r.op == Op::ClearRect {
            let rows = aliased([x, y, w, h], t, self.size, &mut pass.left);
            erase(pass, rows.map_err(spent("a clear"))?);
            return Ok(());
        }
        // A shadow's offset is in device pixels, after the matrix.
        let shadow = match self.shadow_offset()? {
            Some([ox, oy]) => {
                let [a, b, c, d, e, f] = self.state.matrix.operands();
                Some(transform(Matrix::new(a, b, c, d, e + ox, f + oy), r.op)?)
            }
            None => None,
        };
        let (shape, shadow) = if r.op == Op::FillRect {
            let mut flat = |t| {
                let contours = path
                    .flatten_within(t, &mut pass.left)
                    .map_err(spent("a flattened rectangle"))?;
                Ok::<_, CanvasError>(Arc::new(polyline(&contours)))
            };
            let shape = flat(t)?;
            (shape, shadow.map(&mut flat).transpose()?)
        } else {
            // A rectangle with two sides is the author's, by its operands.
            let cut = match &self.state.dash {
                None => undashed(&path, t, &mut pass.left)?,
                Some(dash) => {
                    let stroke = Stroke {
                        path: &path,
                        shift: [0.; 2],
                        rectangle: w != 0. && h != 0.,
                        caps: self.state.style.cap != LineCap::Butt,
                        matrix: t,
                        offset: self.state.dash_offset,
                    };
                    dashed(&**dash, &stroke, &mut pass.left)?
                }
            };
            let (style, dashes) = (self.state.style, self.state.dash.is_some());
            let [shape, shadow] = outlines(style, dashes, cut, Some(t), shadow, &mut pass.left)?;
            (shape.expect("asked for"), shadow)
        };
        self.draw(pass, shape, shadow, FillRule::NonZero, r.op)
    }

    /// Draw `path`, and first its shadow, `shadow` being the same outline
    /// moved by the shadow offset.
    fn draw(
        &mut self,
        pass: &mut Pass,
        path: Arc<Path>,
        shadow: Option<Arc<Path>>,
        rule: FillRule,
        op: Op,
    ) -> Result<(), CanvasError> {
        let composite = composite(self.state.composite)?;
        // An empty outline from a nonempty path still erases under an
        // operator whose transparent source clears the destination.
        let empty = |p: &Option<Arc<Path>>| p.as_ref().is_none_or(|p| p.verbs().is_empty());
        if path.verbs().is_empty() && empty(&shadow) && !composite.unbounded() {
            return Ok(());
        }
        let stroke = matches!(op, Op::Stroke | Op::StrokePath | Op::StrokeRect);
        let paint = if stroke {
            self.state.stroke
        } else {
            self.state.fill
        };
        let ink = match paint {
            Paint::Solid(rgba) => solid(rgba, self.state.alpha, composite),
            Paint::Gradient(id) => {
                let inverse = self.state.matrix.invert().expect("an invertible matrix");
                let gradient = self.gradients.get_mut(&id).expect("defined when selected");
                let mut shade = gradient
                    .paint(inverse, self.state.alpha, &mut pass.left)
                    .map_err(spent("a gradient stop snapshot"))?;
                shade.layer = composite.unbounded();
                Ink::Shaded(Arc::new(shade))
            }
            Paint::Pattern(id) => {
                let p = &self.patterns[&id];
                let inverse = self.state.matrix.invert().expect("an invertible matrix");
                let to_pattern = p
                    .matrix
                    .invert()
                    .ok_or(CanvasError::Unsupported("a pattern with a singular matrix"))?;
                let map = to_pattern.then(inverse);
                Ink::Shaded(Arc::new(ImageShade {
                    image: Arc::clone(&p.image),
                    map,
                    tiling: Tiling::Repeat(p.repeats),
                    smooth: self.sampling(map)?,
                    alpha: self.state.alpha,
                }))
            }
        };
        if let Some(shadow) = shadow {
            self.shadow(pass, shadow, rule, paint, composite)?;
        }
        pass.list.0.push(PainterCommand::Draw {
            path,
            rule,
            ink,
            op: composite,
        });
        Ok(())
    }

    /// HTML §4.12.5.1.14: `drawImage` fills its destination rectangle, under
    /// the matrix, with the source rectangle's texels, clamped to it.
    fn image(&mut self, pass: &mut Pass, r: Record<'_>) -> Result<(), CanvasError> {
        let image = self.image_named(r.at(0), r.op)?;
        let Some(inverse) = self.state.matrix.invert() else {
            return Ok(());
        };
        // The source rectangle clipped to the image, and the destination
        // in the same proportion, as the recorder resolves them for the
        // size it was told.
        let [
            mut sx,
            mut sy,
            mut sw,
            mut sh,
            mut dx,
            mut dy,
            mut dw,
            mut dh,
        ] = std::array::from_fn(|i| r.at(i + 1));
        for (p, d) in [
            (&mut sx, &mut sw),
            (&mut sy, &mut sh),
            (&mut dx, &mut dw),
            (&mut dy, &mut dh),
        ] {
            if *d < 0. {
                *p += *d;
                *d = -*d;
            }
        }
        let (kx, ky) = (dw / sw, dh / sh);
        let (ux, uy) = (sw / dw, sh / dh);
        let (x0, y0) = (sx.max(0.), sy.max(0.));
        let (x1, y1) = (
            (sx + sw).min(image.width.into()),
            (sy + sh).min(image.height.into()),
        );
        if [sw, sh, dw, dh].contains(&0.) || x1 <= x0 || y1 <= y0 {
            return Ok(());
        }
        let (dx, dy) = (dx + (x0 - sx) * kx, dy + (y0 - sy) * ky);
        let (dw, dh) = ((x1 - x0) * kx, (y1 - y0) * ky);
        let (sx, sy) = (x0, y0);
        let [x, y, w, h] = [dx, dy, dw, dh].map(|v| v as f32);
        if ![x, y, w, h, x + w, y + h].iter().all(|v| v.is_finite()) {
            return Err(malformed(
                r.op,
                "image rectangle exceeds the painter's finite range",
            ));
        }
        let path = Path::rect(x, y, w, h);
        let t = transform(self.state.matrix, r.op)?;
        let contours = path
            .flatten_within(t, &mut pass.left)
            .map_err(spent("a flattened image"))?;
        let source = Matrix::new(ux, 0., 0., uy, sx - dx * ux, sy - dy * uy);
        let map = source.then(inverse);
        let shade = ImageShade {
            image,
            map,
            tiling: Tiling::Clamp([sx, sy, x1, y1]),
            smooth: self.sampling(map)?,
            alpha: self.state.alpha,
        };
        self.image_draw(pass, polyline(&contours), shade)
    }

    /// Whether an image is sampled bilinearly through `map`, from device
    /// pixels to texels. The browser resamples high quality bicubically and
    /// medium quality from mipmaps when it shrinks, which are refused.
    fn sampling(&self, map: Matrix) -> Result<bool, CanvasError> {
        let [a, b, c, d, ..] = map.operands();
        match self.state.smoothing {
            (false, _) | (true, 0) => Ok(self.state.smoothing.0),
            (true, 1) if (a * d - b * c).abs() <= 1. => Ok(true),
            (true, 1) => Err(CanvasError::Unsupported(
                "imageSmoothingQuality medium, shrinking",
            )),
            _ => Err(CanvasError::Unsupported("imageSmoothingQuality high")),
        }
    }

    /// The image a record names by id, from its source as the host has
    /// supplied it by now.
    fn image_named(&self, id: f64, op: Op) -> Result<Arc<Image>, CanvasError> {
        let source = self
            .images
            .get(&(id as u32))
            .filter(|_| id == f64::from(id as u32))
            .ok_or_else(|| malformed(op, "image was not defined"))?;
        self.sources
            .get(source)
            .cloned()
            .ok_or(CanvasError::Unsupported(
                "an image its host has not supplied",
            ))
    }

    fn image_draw(
        &mut self,
        pass: &mut Pass,
        path: Path,
        shade: ImageShade,
    ) -> Result<(), CanvasError> {
        let op = composite(self.state.composite)?;
        let path = Arc::new(path);
        // The image is the draw's paint, so a shadow of it is refused.
        if self.shadow_offset()?.is_some() {
            self.shadow(
                pass,
                Arc::clone(&path),
                FillRule::NonZero,
                Paint::Pattern(0),
                op,
            )?;
        }
        pass.list.0.push(PainterCommand::Draw {
            path,
            rule: FillRule::NonZero,
            ink: Ink::Shaded(Arc::new(shade)),
            op,
        });
        Ok(())
    }

    /// HTML §4.12.5.1.16: `putImageData` replaces the backing pixels of its
    /// rectangle with the premultiplied data, outside the matrix, clip,
    /// alpha, operator and shadows: drawn at the outer level, the rectangle
    /// erased and the pixels added, then the clips rebuilt.
    fn put(&mut self, pass: &mut Pass, r: Record<'_>) -> Result<(), CanvasError> {
        let whole = |v: f64| v.fract() == 0.;
        let shaped =
            r.len() >= 4 && (0..4).all(|i| whole(r.at(i))) && r.at(2) >= 0. && r.at(3) >= 0.;
        if !shaped || r.at(2) * r.at(3) != (r.len() - 4) as f64 {
            return Err(malformed(r.op, "expected x y w h and w × h pixels"));
        }
        if (4..r.len()).any(|i| !whole(r.at(i)) || !(0. ..2f64.powi(32)).contains(&r.at(i))) {
            return Err(malformed(r.op, "expected 32-bit pixels"));
        }
        let [x, y, w, h] = [0, 1, 2, 3].map(|i| r.at(i));
        let [cw, ch] = self.size.map(f64::from);
        let (x0, y0) = (x.max(0.), y.max(0.));
        let (x1, y1) = ((x + w).min(cw), (y + h).min(ch));
        if x0 >= x1 || y0 >= y1 {
            return Ok(());
        }
        pass.left
            .take(((x1 - x0) * (y1 - y0)) as usize)
            .map_err(spent("image data"))?;
        let mut pixels = vec![];
        for row in y0 as usize..y1 as usize {
            for col in x0 as usize..x1 as usize {
                let at = (row as f64 - y) * w + (col as f64 - x);
                let v = r.at(4 + at as usize) as u32;
                let a = v & 255;
                let premultiplied = |c: u32| {
                    let p = c * a + 128;
                    ((p + (p >> 8)) >> 8) as u8
                };
                let [r, g, b] = [v >> 24, (v >> 16) & 255, (v >> 8) & 255].map(premultiplied);
                pixels.push([r, g, b, a as u8]);
            }
        }
        for _ in 0..=self.stack.len() {
            pass.list.restore();
        }
        pass.list.save();
        let [x0, y0, x1, y1] = [x0, y0, x1, y1].map(|v| v as f32);
        let rect = || Arc::new(Path::rect(x0, y0, x1 - x0, y1 - y0));
        erase(pass, (*rect()).clone());
        let data = ImageData {
            origin: [x0 as u32, y0 as u32],
            width: (x1 - x0) as u32,
            pixels,
        };
        pass.list.0.push(PainterCommand::Draw {
            path: rect(),
            rule: FillRule::NonZero,
            ink: Ink::Shaded(Arc::new(data)),
            op: CompositeOp::Lighter,
        });
        self.reestablish(pass)
    }

    /// HTML §4.12.5.1.18: a shadow is drawn, before the shape, when its
    /// colour is not transparent and it is offset or blurred: `path`, the
    /// shape's outline moved by the offset in device pixels, blurred by
    /// half the shadow blur, in the shadow colour times the paint's alpha.
    fn shadow(
        &self,
        pass: &mut Pass,
        path: Arc<Path>,
        rule: FillRule,
        paint: Paint,
        op: CompositeOp,
    ) -> Result<(), CanvasError> {
        let s = &self.state;
        let refuse = |what| Err(CanvasError::Unsupported(what));
        let Paint::Solid([.., a]) = paint else {
            return refuse("a shadow of a gradient, pattern or image");
        };
        if op != CompositeOp::SourceOver {
            return refuse("a shadow under an operator");
        }
        let [r, g, b, alpha] = s.shadow;
        let ink = solid([r, g, b, alpha * a], s.alpha, op);
        // The blur's deviation is half the shadow blur, in device pixels.
        let sigma = finite(Op::ShadowBlur, s.shadow_blur / 2.)?;
        if sigma > 0. {
            // Charged before the painter allocates it.
            let samples = blur_samples(&path, sigma, self.size[0], self.size[1])
                .filter(|&n| n <= pass.blur_left)
                .ok_or(CanvasError::Over(
                    "shadow blur samples a callback",
                    BLUR_SAMPLES,
                ))?;
            pass.blur_left -= samples;
        }
        pass.list.0.push(match sigma {
            0. => PainterCommand::Draw {
                path,
                rule,
                ink,
                op,
            },
            _ => PainterCommand::Blurred {
                path,
                rule,
                ink,
                sigma,
            },
        });
        Ok(())
    }
}

fn composite(name: &'static str) -> Result<CompositeOp, CanvasError> {
    use CompositeOp::*;
    Ok(match name {
        "source-over" => SourceOver,
        "destination-out" => DestinationOut,
        "source-atop" => SourceAtop,
        "destination-over" => DestinationOver,
        "lighter" => Lighter,
        "xor" => Xor,
        "screen" => Screen,
        "copy" => Copy,
        "source-in" => SourceIn,
        "source-out" => SourceOut,
        "destination-in" => DestinationIn,
        "destination-atop" => DestinationAtop,
        "multiply" => Multiply,
        "overlay" => Overlay,
        "darken" => Darken,
        "lighten" => Lighten,
        "color-dodge" => ColorDodge,
        "color-burn" => ColorBurn,
        "hard-light" => HardLight,
        "soft-light" => SoftLight,
        "difference" => Difference,
        "exclusion" => Exclusion,
        "hue" => Hue,
        "saturation" => Saturation,
        "color" => Color,
        "luminosity" => Luminosity,
        other => return Err(CanvasError::Unsupported(other)),
    })
}

/// Premultiplied pixels a `putImageData` writes, row by row from `origin`.
#[derive(Debug)]
struct ImageData {
    origin: [u32; 2],
    width: u32,
    pixels: Vec<[u8; 4]>,
}

impl Shade for ImageData {
    /// Sampled only within its rectangle, which is its draw's path.
    fn sample(&self, x: u32, y: u32) -> [f32; 4] {
        let [ox, oy] = self.origin;
        let at = (y.wrapping_sub(oy) as usize) * self.width as usize + x.wrapping_sub(ox) as usize;
        self.pixels
            .get(at)
            .map_or([0.; 4], |p| p.map(|c| f32::from(c) / 255.))
    }
}

/// A solid colour as the browser stores and blends it: alpha rounded to
/// 8 bits, each 8-bit channel premultiplied by it with rounding, and
/// source-over as `s + ⌊d × (256 − a) / 256⌋`, which the floored draw
/// ([`Ink::Floored`]) is in every channel.
pub(crate) fn solid([r, g, b, a]: [f32; 4], global: f32, composite: CompositeOp) -> Ink {
    // An operator that reads the destination takes the source as the
    // browser does: each channel times the alpha in floating point, then, in
    // its integer pipeline, to a step, half up; color-dodge, color-burn and
    // soft-light, in floating point, keep it; the non-separable four keep
    // the colour, whose hue, saturation and luminance their shader takes at
    // a finer step, and step the alpha, so a source under half a step of
    // alpha is transparent.
    if composite.reads_destination() {
        use CompositeOp::*;
        let a = a * global;
        let step = |v: f32| (v * 255. + 0.5).floor() / 255.;
        let (colour, alpha): (fn(f32) -> f32, fn(f32) -> f32) = match composite {
            ColorDodge | ColorBurn | SoftLight => (|v| v, |v| v),
            Hue | Saturation | Color | Luminosity => (|v| v, step),
            _ => (step, step),
        };
        return Ink::Solid([colour(r * a), colour(g * a), colour(b * a), alpha(a)]);
    }
    let a8 = (a * global * 255.).round();
    let premultiplied = |c: f32| {
        let p = (c * 255.).round() as u32 * a8 as u32 + 128;
        ((p + (p >> 8)) >> 8) as u8
    };
    let [r, g, b] = [r, g, b].map(premultiplied);
    match (composite, a8 as u8) {
        (CompositeOp::SourceOver, a @ 1..=254) => Ink::Floored([r, g, b, a]),
        _ => {
            let [r, g, b] = [r, g, b].map(|c| f32::from(c) / 255.);
            Ink::Solid([r, g, b, a8 / 255.])
        }
    }
}

/// Clears ignore paint, alpha and compositing: erase what the path covers.
fn erase(pass: &mut Pass, path: Path) {
    pass.list.0.push(PainterCommand::Draw {
        path: Arc::new(path),
        rule: FillRule::NonZero,
        ink: Ink::Solid([1.; 4]),
        op: CompositeOp::DestinationOut,
    });
}

fn clip(pass: &mut Pass, node: &ClipNode) -> Result<(), CanvasError> {
    let points = node.path.verbs().len();
    pass.left.take(points).map_err(spent("a clip"))?;
    pass.list
        .clip((*node.path).clone(), node.rule, Transform::identity());
    Ok(())
}

fn materialized(geometry: &Geometry, m: Matrix, op: Op) -> Result<Path, CanvasError> {
    let mut path = Path::new();
    let at = |x: f64, y: f64| {
        let (x, y) = m.apply(x, y);
        Ok::<_, CanvasError>((finite(op, x)?, finite(op, y)?))
    };
    for &v in geometry.verbs.iter() {
        match v {
            Verb::Move([x, y]) => {
                let (x, y) = at(x, y)?;
                path.move_to(x, y);
            }
            Verb::Line([x, y]) => {
                let (x, y) = at(x, y)?;
                path.line_to(x, y);
            }
            Verb::Quad([a, b, x, y]) => {
                let ((a, b), (x, y)) = (at(a, b)?, at(x, y)?);
                path.quad_to(a, b, x, y);
            }
            Verb::Cubic([a, b, c, d, x, y]) => {
                let ((a, b), (c, d), (x, y)) = (at(a, b)?, at(c, d)?, at(x, y)?);
                path.cubic_to(a, b, c, d, x, y);
            }
            Verb::Close => {
                path.close();
            }
        }
    }
    Ok(path)
}

/// What a context made without the dash unit answers a pattern with.
const NO_DASH_UNIT: &str = "setLineDash without the dash unit";

#[cfg(test)]
#[path = "dash_budget_tests.rs"]
mod dash_budget_tests;

#[cfg(test)]
#[path = "path_budget_tests.rs"]
mod path_budget_tests;
