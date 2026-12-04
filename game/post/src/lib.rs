//! Typed full-screen effects a view declares in the order they run.
//!
//! A single-pass effect function receives linear-light colour and returns linear-light
//! colour. The wrapper applies the exact piecewise sRGB transfer once on entry to
//! a chain and once on exit. An identity chain therefore preserves every stored
//! colour byte.

#![forbid(unsafe_code)]

use exact_game_core::data::{self, Data, KeyMap};
use exact_game_core::{components, Component, Look, Owner, Tick, ViewTick};
use exact_game_derive::Data;
use exact_game_render_core::{
    validate_shader, Batch, Changes, Draw, EffectReport, GeometryId, OrderedChange, Pass,
    PassTarget, Pipeline, PipelineId, Producer, Records, Registrar, Reported, Role, Sampled,
    ScheduledPass, ShaderSnippet, VertexFormat, ViewMath,
};
pub use exact_game_render_core::{FieldBlend as ParameterKind, SnippetField};

mod ao;
mod bloom;
mod steps;
pub use ao::{ao_list, AmbientOcclusion};
pub use bloom::{bloom_list, Bloom};
pub use steps::{EffectStep, EffectSteps};

const SLOTS: usize = 8;
const PAYLOAD_BYTES: usize = SLOTS * 16 * 2 + 16;
/// What an effect samples: the scene's own target for the first effect, then
/// the two linear targets in turn.
const SOURCES: [&str; 3] = ["post.scene", "post.a", "post.b"];

/// A behaviour broken on purpose, for a check to refuse (development builds).
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PostSeed {
    /// A parameter update drops the chain's colour transfers.
    TransfersDropped,
    /// The targets between effects are 8-bit, as the scene's.
    NarrowTargets,
    /// Every declaration, at any depth, is namespaced wherever its name is
    /// spelled, members and fields included.
    Unscoped,
    /// Structural effect changes keep the cached schedule.
    DepthRequirementIgnored,
    /// Every view uses the producer's depth-sampling choice.
    ProducerChoosesDepth,
    /// Teardown removes records without returning their payloads.
    PayloadFreeSkipped,
}

/// The values an effect function reads. Calls append fields in the record's
/// declaration order; `step` fields retain the older tick until phase one.
#[derive(Default)]
pub struct Parameters {
    values: Vec<[f32; 4]>,
}

impl Parameters {
    fn push(&mut self, value: [f32; 4]) {
        assert!(
            self.values.len() < SLOTS,
            "an effect has at most eight parameter fields"
        );
        self.values.push(value);
    }

    pub fn f32(&mut self, value: f32) {
        self.push([value, 0.0, 0.0, 0.0]);
    }

    pub fn colour(&mut self, value: [u8; 4]) {
        self.push(value.map(|v| v as f32 / 255.0));
    }

    pub fn vec4(&mut self, value: [f32; 4]) {
        self.push(value);
    }

    pub fn step(&mut self, value: u32) {
        self.push([value as f32, 0.0, 0.0, 0.0]);
    }
}

/// Typed parameters and either a pass declaration or a WGSL function named `effect` over the post
/// interface. The type is also a view-local look so `ViewPost::post` can declare it.
///
/// A single-pass function's module is private to the effect: its functions, structs,
/// aliases and module-scope `const`, `override` and `var` are namespaced. A
/// function's parameter or local named like one of those is refused at
/// registration (E0276): rename one. Multi-pass modules use their own unique entry and helper names.
pub trait Effect: Look + Data {
    const NAME: &'static str;
    /// Whether this effect reads scene depth.
    const DEPTH: bool = false;
    /// Whether this effect reads `exact_globals` or `post_depth` directly (validated with the full post module).
    const GLOBALS: bool = false;
    /// Ordered fractional passes, when this effect needs neighbouring pixels.
    const STEPS: Option<&'static EffectSteps> = None;
    /// A namespaced effect function, or the complete step module when STEPS is set.
    const WGSL: &'static str;
    const FIELDS: &'static [SnippetField];
    fn parameters(&self, out: &mut Parameters);
}

/// Adds post declarations to the per-view function.
pub trait ViewPost {
    /// Appends one effect. Repeated effect types remain distinct.
    fn post<E: Effect>(&mut self, effect: E);
}

impl ViewPost for ViewTick<'_> {
    fn post<E: Effect>(&mut self, effect: E) {
        self.ordered_instance("exact.post").look(effect);
    }
}

/// Darkens the edge outside `radius`, over `softness`, by `strength`.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct Vignette {
    pub strength: f32,
    pub radius: f32,
    pub softness: f32,
    pub colour: [u8; 4],
}

impl Default for Vignette {
    fn default() -> Self {
        Self {
            strength: 0.0,
            radius: 0.72,
            softness: 0.28,
            colour: [0, 0, 0, 255],
        }
    }
}

/// Colour grading in linear colour: exposure, contrast, saturation, lift, gain.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct Grade {
    pub exposure: f32,
    pub contrast: f32,
    pub saturation: f32,
    pub lift: f32,
    pub gain: f32,
}

impl Default for Grade {
    fn default() -> Self {
        Self {
            exposure: 0.0,
            contrast: 1.0,
            saturation: 1.0,
            lift: 0.0,
            gain: 1.0,
        }
    }
}

/// No tone mapping, the `x/(1+x)` Reinhard curve, or the fitted Filmic curve.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
pub enum ToneCurve {
    #[default]
    None,
    Reinhard,
    Filmic,
}

impl ToneCurve {
    /// The curve's scalar definition, used by reports and reference checks.
    pub fn map(self, x: f32) -> f32 {
        match self {
            Self::None => x,
            Self::Reinhard => x / (1.0 + x),
            Self::Filmic => {
                ((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14)).clamp(0.0, 1.0)
            }
        }
    }
}

/// Selects a tone curve. The selection is stepped at the newer tick.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Data)]
pub struct ToneMap {
    pub curve: ToneCurve,
}

/// Colours pixels beside a scene-depth discontinuity.
///
/// Outline sees geometry registered for a depth-only pass. Geometry with no such
/// pipeline, including sprites, contributes no depth and is left unchanged.
#[derive(Clone, Copy, Debug, PartialEq, Data)]
pub struct Outline {
    pub width: f32,
    pub colour: [u8; 4],
    pub threshold: f32,
}

impl Default for Outline {
    fn default() -> Self {
        Self {
            width: 1.0,
            colour: [0, 0, 0, 255],
            threshold: 0.01,
        }
    }
}

mod vignette_component {
    use super::*;
    components! { looks: [Vignette], }
}
mod grade_component {
    use super::*;
    components! { looks: [Grade], }
}
mod tone_map_component {
    use super::*;
    components! { looks: [ToneMap], }
}
mod outline_component {
    use super::*;
    components! { looks: [Outline], }
}

pub use grade_component::list as grade_list;
pub use outline_component::list as outline_list;
pub use tone_map_component::list as tone_map_list;
pub use vignette_component::list;

impl Effect for Vignette {
    const NAME: &'static str = "vignette";
    const WGSL: &'static str = r#"fn effect(colour: vec4f, depth: vec4f, size: vec2f, point: vec2f, p: array<vec4f, 8>) -> vec4f {
    let aspect = size.x / size.y;
    let q = (point - vec2f(0.5)) * vec2f(aspect, 1.0);
    let edge = smoothstep(p[1].x - p[2].x, p[1].x, length(q));
    return mix(colour, vec4f(p[3].rgb, colour.a), edge * clamp(p[0].x, 0.0, 1.0));
}"#;
    const FIELDS: &'static [SnippetField] = &[
        SnippetField {
            name: "strength",
            blend: ParameterKind::Blend,
        },
        SnippetField {
            name: "radius",
            blend: ParameterKind::Blend,
        },
        SnippetField {
            name: "softness",
            blend: ParameterKind::Blend,
        },
        SnippetField {
            name: "colour",
            blend: ParameterKind::Blend,
        },
    ];
    fn parameters(&self, out: &mut Parameters) {
        out.f32(self.strength);
        out.f32(self.radius);
        out.f32(self.softness);
        out.colour(self.colour);
    }
}

impl Effect for Grade {
    const NAME: &'static str = "grade";
    const WGSL: &'static str = r#"fn effect(colour: vec4f, depth: vec4f, size: vec2f, point: vec2f, p: array<vec4f, 8>) -> vec4f {
    var c = colour.rgb * exp2(p[0].x);
    c = (c - vec3f(0.5)) * p[1].x + vec3f(0.5);
    let luma = dot(c, vec3f(0.2126, 0.7152, 0.0722));
    c = mix(vec3f(luma), c, p[2].x);
    return vec4f((c + vec3f(p[3].x)) * p[4].x, colour.a);
}"#;
    const FIELDS: &'static [SnippetField] = &[
        SnippetField {
            name: "exposure",
            blend: ParameterKind::Blend,
        },
        SnippetField {
            name: "contrast",
            blend: ParameterKind::Blend,
        },
        SnippetField {
            name: "saturation",
            blend: ParameterKind::Blend,
        },
        SnippetField {
            name: "lift",
            blend: ParameterKind::Blend,
        },
        SnippetField {
            name: "gain",
            blend: ParameterKind::Blend,
        },
    ];
    fn parameters(&self, out: &mut Parameters) {
        out.f32(self.exposure);
        out.f32(self.contrast);
        out.f32(self.saturation);
        out.f32(self.lift);
        out.f32(self.gain);
    }
}

impl Effect for ToneMap {
    const NAME: &'static str = "tone-map";
    const WGSL: &'static str = r#"fn effect(colour: vec4f, depth: vec4f, size: vec2f, point: vec2f, p: array<vec4f, 8>) -> vec4f {
    let mode = u32(p[0].x);
    let r = colour.rgb / (vec3f(1.0) + colour.rgb);
    let f = clamp((colour.rgb * (2.51 * colour.rgb + vec3f(0.03))) / (colour.rgb * (2.43 * colour.rgb + vec3f(0.59)) + vec3f(0.14)), vec3f(0.0), vec3f(1.0));
    return vec4f(select(select(colour.rgb, r, mode == 1u), f, mode == 2u), colour.a);
}"#;
    const FIELDS: &'static [SnippetField] = &[SnippetField {
        name: "curve",
        blend: ParameterKind::Step,
    }];
    fn parameters(&self, out: &mut Parameters) {
        out.step(match self.curve {
            ToneCurve::None => 0,
            ToneCurve::Reinhard => 1,
            ToneCurve::Filmic => 2,
        });
    }
}

impl Effect for Outline {
    const DEPTH: bool = true;
    const NAME: &'static str = "outline";
    const WGSL: &'static str = r#"fn effect(colour: vec4f, depth: vec4f, size: vec2f, point: vec2f, p: array<vec4f, 8>) -> vec4f {
    let edge = select(0.0, 1.0, depth.w > p[2].x && p[0].x > 0.0);
    return mix(colour, vec4f(p[1].rgb, colour.a), edge);
}"#;
    const FIELDS: &'static [SnippetField] = &[
        SnippetField {
            name: "width",
            blend: ParameterKind::Blend,
        },
        SnippetField {
            name: "colour",
            blend: ParameterKind::Blend,
        },
        SnippetField {
            name: "threshold",
            blend: ParameterKind::Blend,
        },
    ];
    fn parameters(&self, out: &mut Parameters) {
        out.f32(self.width);
        out.colour(self.colour);
        out.f32(self.threshold);
    }
}

struct Entry {
    steps: Option<Box<steps::RegisteredSteps>>,
    depth: bool,
    id: u64,
    name: &'static str,
    pipelines: Option<[PipelineId; 6]>,
    scene_pipelines: Option<[PipelineId; 6]>,
    snippet: ShaderSnippet,
    look: fn(&mut Registrar<'_>),
    encode: fn(&ShaderSnippet, &OrderedChange<'_>, bool) -> Option<Vec<u8>>,
}

impl Entry {
    fn new<E: Effect>() -> Self {
        let minimum = const {
            match E::STEPS {
                Some(steps) => steps.minimum_output_level(),
                None => None,
            }
        };
        let steps = E::STEPS.map(|steps| {
            let level = minimum.unwrap_or_else(|| {
                panic!(
                    "effect `{}`: declare at least one step with target None to write the chain output",
                    E::NAME
                )
            });
            Box::new(steps::RegisteredSteps::new(steps, level))
        });
        Self {
            steps,
            depth: E::DEPTH,
            id: E::ID,
            name: E::NAME,
            pipelines: None,
            scene_pipelines: None,
            snippet: if E::STEPS.is_some() || E::GLOBALS {
                ShaderSnippet::module::<E>(E::NAME, E::WGSL, E::FIELDS)
            } else {
                ShaderSnippet::new::<E>(E::NAME, E::WGSL, E::FIELDS)
            },
            look: |r| match E::STEPS {
                Some(_) => r.named_look::<E>(E::NAME),
                None => r.look::<E>(),
            },
            encode: |snippet, change, starts_over| {
                let (now, before) = change.pair::<E>()?;
                Some(encoded(
                    snippet,
                    if starts_over {
                        now
                    } else {
                        before.unwrap_or(now)
                    },
                    now,
                ))
            },
        }
    }
}

fn encoded<E: Effect>(snippet: &ShaderSnippet, before: &E, now: &E) -> Vec<u8> {
    let (mut a, mut b) = (Parameters::default(), Parameters::default());
    before.parameters(&mut a);
    now.parameters(&mut b);
    assert_eq!(
        a.values.len(),
        E::FIELDS.len(),
        "effect `{}` must classify every parameter field",
        E::NAME
    );
    assert_eq!(
        a.values.len(),
        b.values.len(),
        "an effect's fields are fixed"
    );
    let mut bytes = snippet.pack::<SLOTS>(&a.values, &b.values);
    bytes.extend([0u8; 12]);
    bytes
}

impl Entry {
    fn register<const MULTI: bool>(
        &mut self,
        r: &mut Registrar<'_>,
        number: usize,
        source: &mut String,
        seed: bool,
        lit: bool,
    ) {
        (self.look)(r);
        // Only a native session that records selections needs the digest.
        if r.records_selection() {
            let kind = self.selection_kind(MULTI, lit);
            let digest = self.snippet.digest();
            r.shader_part_named(kind, &[digest as u32, (digest >> 32) as u32], self.name);
        }
        if MULTI && self.steps.is_some() {
            return;
        }
        let function = numbered("post_", number, "_effect");
        source.push_str(&match seed {
            #[cfg(debug_assertions)]
            true => self.snippet.assemble_seeded(numbered("post_", number, "")),
            _ => self.snippet.assemble(numbered("post_", number, "")),
        });
        source.push_str(&shader_stage::<true>(number, &function));
        self.pipelines = Some(effect_pipelines::<true>(r, number));
    }

    fn bytes(&self, change: &OrderedChange<'_>, starts_over: bool) -> Option<Vec<u8>> {
        (self.encode)(&self.snippet, change, starts_over)
    }

    fn report(&self, bytes: &[u8], phase: f32) -> EffectReport {
        EffectReport {
            name: self.name,
            parameters: self.snippet.blend::<SLOTS>(bytes, phase),
        }
    }
}

fn effect_pipelines<const DEPTH: bool>(r: &mut Registrar<'_>, number: usize) -> [PipelineId; 6] {
    // Each source has an encoded target followed by a linear target.
    std::array::from_fn(|n| {
        let pipeline = Pipeline::new(Role::Color, "post_vertex", &[VertexFormat::Float32])
            .fragment(numbered("post_fragment_", number, ""))
            .depth_write(false)
            .samples(0, SOURCES[n / 2], Sampled::Color);
        let pipeline = if DEPTH {
            pipeline.samples(1, "post.depth", Sampled::Depth)
        } else {
            pipeline
        };
        r.pipeline(if n % 2 == 1 {
            pipeline.linear()
        } else {
            pipeline
        })
    })
}

fn shader_stage<const DEPTH: bool>(number: usize, function: &str) -> String {
    let depth = if DEPTH {
        r#"    let limit = vec2i(exact_globals.viewport) - vec2i(1);
    let centre = textureLoad(post_depth, clamp(pixel, vec2i(0), limit), 0);
    let left = textureLoad(post_depth, clamp(pixel - vec2i(i32(max(values[0].x, 1.0)), 0), vec2i(0), limit), 0);
    let right = textureLoad(post_depth, clamp(pixel + vec2i(i32(max(values[0].x, 1.0)), 0), vec2i(0), limit), 0);
    let up = textureLoad(post_depth, clamp(pixel - vec2i(0, i32(max(values[0].x, 1.0))), vec2i(0), limit), 0);
    let down = textureLoad(post_depth, clamp(pixel + vec2i(0, i32(max(values[0].x, 1.0))), vec2i(0), limit), 0);
    let edge = max(max(abs(centre - left), abs(centre - right)), max(abs(centre - up), abs(centre - down)));
"#
    } else {
        "let centre = 0.0; let left = 0.0; let right = 0.0; let edge = 0.0;"
    };
    data::text(&[
        "\n@fragment fn post_fragment_",
        &data::decimal(number as u64),
        r#"(in: PostVertex) -> @location(0) vec4f {
    let at = in.position;
    let raw = post_payloads[in.payload];
    var values: array<vec4f, 8>;
    for (var i = 0u; i < 8u; i++) {
        let step = (raw.stepped.x & (1u << i)) != 0u;
        values[i] = select(mix(raw.before[i], raw.now[i], exact_globals.phase), raw.before[i], step && exact_globals.phase < 1.0);
    }
    let pixel = vec2i(at.xy);
"#,
        depth,
        r#"    let sampled = textureLoad(post_colour, pixel, 0);
    let linear = select(sampled, vec4f(post_srgb_to_linear(sampled.rgb), sampled.a), raw.stepped.y != 0u);
    let effected = "#,
        function,
        r#"(linear, vec4f(centre, left, right, edge), exact_globals.viewport, at.xy / exact_globals.viewport, values);
    return select(effected, vec4f(post_linear_to_srgb(effected.rgb), effected.a), raw.stepped.z != 0u);
}
"#,
    ])
}

/// `before`, the effect's number, then `after`: a name in the post shader.
fn numbered(before: &str, number: usize, after: &str) -> String {
    data::text(&[before, &data::decimal(number as u64), after])
}

struct Active {
    owner: Owner,
    entry: usize,
    payload: exact_game_render_core::PayloadId,
    bytes: Vec<u8>,
    transitioning: bool,
}

#[derive(Default)]
struct ViewState {
    linear: bool,
    retiring: bool,
    tick: Tick,
    active: Vec<Active>,
    scheduled: Option<(usize, [u32; 2], bool, bool)>,
}

type BoxPost = fn(Post) -> Box<dyn Producer>;

/// A producer containing the effects a game permits. `builtins` contains the four
/// effects shipped by this crate; `effect` adds a game's own public effect type.
pub struct Post {
    box_steps: Option<BoxPost>,
    box_lit: Option<BoxPost>,
    multi: Option<Box<exact_game_render_core::StepPipelines>>,
    lit: Option<&'static LitHooks>,
    entries: Vec<Entry>,
    views: KeyMap<u32, ViewState>,
    geometry: Option<GeometryId>,
    seed: Option<PostSeed>,
}

impl Post {
    #[inline]
    pub fn new() -> Self {
        Self {
            box_steps: None,
            box_lit: None,
            multi: None,
            lit: None,
            entries: Vec::new(),
            views: KeyMap::new(),
            geometry: None,
            seed: None,
        }
    }

    /// Enables float scenes for views that request them.
    #[inline]
    pub fn lit(mut self) -> Self {
        self.box_lit = Some(|post| Box::new(RegisteredPost::<false, true>(post)));
        self.enable_lit();
        self
    }

    fn enable_lit(&mut self) {
        self.lit = Some(&LIT);
        if !self.entries.iter().any(|entry| entry.id == ToneMap::ID) {
            self.entries.push(Entry::new::<ToneMap>());
        }
    }

    /// Breaks one behaviour, for a check to refuse.
    #[doc(hidden)]
    #[cfg(debug_assertions)]
    pub fn seeded(mut self, seed: PostSeed) -> Self {
        self.seed = Some(seed);
        self
    }

    fn seeded_with(&self, seed: PostSeed) -> bool {
        cfg!(debug_assertions) && self.seed == Some(seed)
    }

    fn state(&mut self, view: exact_game_core::ViewId) -> &mut ViewState {
        if !self.views.contains_key(view.0) {
            self.views.insert(view.0, ViewState::default());
        }
        self.views.get_mut(view.0).unwrap()
    }

    #[inline]
    pub fn builtins() -> Self {
        Self::new()
            .effect::<Vignette>()
            .effect::<Grade>()
            .effect::<ToneMap>()
            .effect::<Outline>()
    }

    #[inline]
    pub fn effect<E: Effect>(mut self) -> Self {
        if E::STEPS.is_some() {
            self.box_steps = Some(|post| {
                if post.lit.is_some() {
                    Box::new(RegisteredPost::<true, true>(post))
                } else {
                    Box::new(RegisteredPost::<true, false>(post))
                }
            });
        }
        self.declare::<E>();
        self
    }

    #[doc(hidden)]
    pub fn declare<E: Effect>(&mut self) {
        assert!(
            !self.entries.iter().any(|entry| entry.id == E::ID),
            "effect `{}` was registered twice",
            E::NAME
        );
        if E::STEPS.is_some() {
            self.multi.get_or_insert_with(Default::default);
        }
        self.entries.push(Entry::new::<E>());
    }

    #[doc(hidden)]
    pub fn registered<const MULTI: bool, const LIT: bool>(mut self) -> impl Producer {
        assert_eq!(
            MULTI,
            self.multi.is_some(),
            "declare the steps of every effect"
        );
        if LIT {
            self.enable_lit();
        }
        assert_eq!(
            LIT,
            self.lit.is_some(),
            "declare the scene format of the post producer"
        );
        RegisteredPost::<MULTI, LIT>(self)
    }
}

/// Declares a fixed post producer. Each effect supplies its own pass requirements.
#[macro_export]
macro_rules! post {
    (lit; builtins $(, $effect:ty)* $(,)?) => { $crate::post!(@ true, builtins; $($effect),*) };
    (lit; $($effect:ty),* $(,)?) => { $crate::post!(@ true, new; $($effect),*) };
    ($($effect:ty),* $(,)?) => { $crate::post!(@ false, new; $($effect),*) };
    (@ $lit:literal, $initial:ident; $($effect:ty),*) => {{
        let mut post = $crate::Post::$initial();
        $(post.declare::<$effect>();)*
        post.registered::<{false $(|| <$effect as $crate::Effect>::STEPS.is_some())*}, $lit>()
    }};
}

impl Default for Post {
    fn default() -> Self {
        Self::builtins()
    }
}

impl Post {
    fn sync_with<const LIT: bool>(&mut self, changes: &Changes<'_>, out: &mut Records<'_>) {
        let Some(view) = out.view() else {
            return;
        };
        if self.views.get(view.0).is_some_and(|state| state.retiring) {
            let state = self.views.remove(view.0).unwrap();
            for active in state.active {
                out.remove(&active.owner, active.entry as u32);
                if !self.seeded_with(PostSeed::PayloadFreeSkipped) {
                    out.free_payload(active.payload);
                }
            }
            return;
        }
        let invalidate = !self.seeded_with(PostSeed::DepthRequirementIgnored);
        let transfers_kept = !self.seeded_with(PostSeed::TransfersDropped);
        self.state(view);
        let state = self.views.get_mut(view.0).unwrap();
        if state.tick != changes.tick() {
            state.tick = changes.tick();
            for active in state
                .active
                .iter_mut()
                .filter(|active| active.transitioning)
            {
                active.bytes.copy_within(SLOTS * 16..SLOTS * 32, 0);
                out.update_payload(active.payload, &active.bytes);
                active.transitioning = false;
            }
        }
        let mut structural = state.scheduled.is_none();
        for change in changes.ordered() {
            let (owner, look) = change.key();
            let Some(entry) = self.entries.iter().position(|entry| entry.id == look) else {
                continue;
            };
            let found = state
                .active
                .iter()
                .position(|active| active.owner == *owner && active.entry == entry);
            if let Some(bytes) = self.entries[entry].bytes(&change, changes.starts_over()) {
                match found {
                    Some(at) => {
                        let transitioning = bytes[..SLOTS * 16] != bytes[SLOTS * 16..SLOTS * 32];
                        let mut bytes = bytes;
                        if transfers_kept {
                            // The chain's ends follow its structure, not a parameter.
                            let flags = SLOTS * 32 + 4..;
                            bytes[flags.clone()].copy_from_slice(&state.active[at].bytes[flags]);
                        }
                        state.active[at].bytes = bytes;
                        state.active[at].transitioning = transitioning;
                        out.update_payload(state.active[at].payload, &state.active[at].bytes);
                    }
                    None => {
                        let payload = out.payload(&bytes);
                        state.active.push(Active {
                            owner: owner.clone(),
                            entry,
                            payload,
                            bytes,
                            transitioning: false,
                        });
                        structural = true;
                    }
                }
            } else if let Some(at) = found {
                let active = state.active.remove(at);
                out.remove(&active.owner, active.entry as u32);
                out.free_payload(active.payload);
                structural = true;
            }
        }
        if structural {
            if invalidate {
                state.scheduled = None;
            }
            if let Some(hooks) = self.lit.filter(|_| LIT) {
                (hooks.sync)(state, &self.entries, out);
            }
            exact_game_core::data::shared_sort_by_key(&mut state.active, |active| {
                active
                    .owner
                    .ordered_ordinal("exact.post")
                    .expect("post declarations use the ordered channel") as u64
            });
            let active_len = state.active.len();
            for (order, active) in state.active.iter_mut().enumerate() {
                let flags = [
                    u32::from(order == 0 && !state.linear),
                    u32::from(order + 1 == active_len),
                ];
                for (offset, flag) in [4usize, 8].into_iter().zip(flags) {
                    active.bytes[offset + SLOTS * 32..offset + SLOTS * 32 + 4]
                        .copy_from_slice(&flag.to_le_bytes());
                }
                out.update_payload(active.payload, &active.bytes);
                out.set(
                    &active.owner,
                    active.entry as u32,
                    Draw::new(order as u64)
                        .payload(active.payload)
                        .words([active.entry as u32, 0]),
                );
            }
        }
    }

    fn register_with<const MULTI: bool, const LIT: bool>(&mut self, r: &mut Registrar<'_>) {
        r.name("post");
        if MULTI {
            r.passes(&["post"]);
            r.post_steps::<LIT>();
        } else if LIT {
            r.passes(&["post"]);
            r.lit();
        } else {
            r.post();
        }
        r.payload(PAYLOAD_BYTES);
        self.geometry = Some(r.geometry(&[VertexFormat::Float32], vec![0; 12], None));
        let mut source = String::from(
            r#"struct PostPayload { before: array<vec4f, 8>, now: array<vec4f, 8>, stepped: vec4u }
@group(1) @binding(0) var<storage, read> post_payloads: array<PostPayload>;
@group(2) @binding(0) var post_colour: texture_2d<f32>;
@group(2) @binding(1) var post_depth: texture_depth_2d;
struct PostVertex {
    @builtin(position) position: vec4f,
    @location(0) @interpolate(flat) payload: u32,
}
@vertex fn post_vertex(@builtin(vertex_index) i: u32, @builtin(instance_index) instance: u32) -> PostVertex {
    let p = array(vec2f(-1.0, -1.0), vec2f(3.0, -1.0), vec2f(-1.0, 3.0));
    var out: PostVertex;
    out.position = vec4f(p[i], 1.0, 1.0);
    out.payload = exact_record(instance).payload;
    return out;
}
fn post_srgb_to_linear(x: vec3f) -> vec3f {
    return select(x / 12.92, pow((x + vec3f(0.055)) / 1.055, vec3f(2.4)), x > vec3f(0.04045));
}
fn post_linear_to_srgb(x: vec3f) -> vec3f {
    return select(x * 12.92, 1.055 * pow(max(x, vec3f(0.0)), vec3f(1.0 / 2.4)) - vec3f(0.055), x > vec3f(0.0031308));
}
"#,
        );
        let seed = self.seeded_with(PostSeed::Unscoped);
        // The shader's selection: whether it is lit and seeded, then each effect by
        // its snippet's digest, in order; an effect a game writes is selected as a
        // built-in is.
        r.shader_part(1, &[u32::from(self.lit.is_some()), u32::from(seed)]);
        for (number, entry) in self.entries.iter_mut().enumerate() {
            entry.register::<MULTI>(r, number, &mut source, seed, LIT);
        }
        if LIT {
            (self.lit.unwrap().register)(&mut self.entries, r, &mut source);
        }
        if MULTI {
            let pipelines = self.multi.as_mut().unwrap();
            steps::register(&mut self.entries, &mut source, r, pipelines);
        }
        validate_shader("post", &source);
        r.shader(source);
    }

    fn schedule_with<const MULTI: bool, const LIT: bool>(
        &mut self,
        view: exact_game_core::ViewId,
        pixels: [u32; 2],
        reversed: bool,
        skipped: bool,
    ) -> Option<Vec<ScheduledPass>> {
        let narrow = self.seeded_with(PostSeed::NarrowTargets);
        let producer_depth = self.seeded_with(PostSeed::ProducerChoosesDepth);
        let state = self.views.get_mut(view.0)?;
        let next = (state.active.len(), pixels, reversed, skipped);
        if state.scheduled == Some(next) {
            return None;
        }
        state.scheduled = Some(next);
        let mut passes = match self.lit.filter(|_| LIT) {
            Some(hooks) => (hooks.schedule)(state, &self.entries, narrow, producer_depth),
            None => post_schedule::<false>(
                state.active.len() as u32,
                pixels,
                reversed,
                skipped,
                narrow,
                false,
                true,
            ),
        };
        if MULTI {
            steps::expand(state, &self.entries, &mut passes);
        }
        Some(passes)
    }

    fn draw_with<const MULTI: bool, const LIT: bool>(&self, _: Role, pass: &mut Pass<'_>) {
        let (Some(view), Some(order)) = (pass.view(), pass.post()) else {
            return;
        };
        let Some(state) = self.views.get(view.0) else {
            return;
        };
        let pipeline = match if MULTI { pass.step() } else { None } {
            Some(pipeline) => pipeline,
            None => {
                let Some(active) = state.active.get(order as usize) else {
                    return;
                };
                let source = SOURCES
                    .iter()
                    .position(|name| pass.reads(name))
                    .expect("an effect reads a post target");
                let linear = matches!(pass.target(), PassTarget::Linear(..));
                let entry = &self.entries[active.entry];
                let pipelines =
                    if LIT && state.linear || self.seeded_with(PostSeed::ProducerChoosesDepth) {
                        entry.scene_pipelines.or(entry.pipelines)
                    } else {
                        entry.pipelines
                    };
                pipelines.unwrap()[source * 2 + usize::from(linear)]
            }
        };
        pass.draw(
            Batch::new(pipeline, self.geometry.expect("registered post geometry"))
                .range(0, 3)
                .keys(order as u64..order as u64 + 1),
        );
    }
}

// The boxed producer carries only the draw, schedule and registration its declaration uses.
struct RegisteredPost<const MULTI: bool, const LIT: bool>(Post);

impl<const MULTI: bool, const LIT: bool> Producer for RegisteredPost<MULTI, LIT> {
    fn step_pipelines(&self) -> Option<&exact_game_render_core::StepPipelines> {
        if MULTI {
            self.0.step_pipelines()
        } else {
            None
        }
    }
    fn scene(&mut self, view: exact_game_core::ViewId, linear: bool) {
        if LIT {
            self.0.scene(view, linear);
        }
    }
    fn sync(&mut self, changes: &Changes<'_>, out: &mut Records<'_>) {
        self.0.sync_with::<LIT>(changes, out);
    }
    fn view_moving(&self, view: exact_game_core::ViewId) -> bool {
        self.0.view_moving(view)
    }
    fn forget_view(&mut self, view: exact_game_core::ViewId) {
        self.0.forget_view(view);
    }
    fn report(&self, view: &ViewMath, out: &mut Reported<'_>) {
        self.0.report(view, out);
    }
    fn register(&mut self, r: &mut Registrar<'_>) {
        self.0.register_with::<MULTI, LIT>(r);
    }
    fn schedule(
        &mut self,
        view: exact_game_core::ViewId,
        pixels: [u32; 2],
        reversed: bool,
        skipped: bool,
    ) -> Option<Vec<ScheduledPass>> {
        self.0
            .schedule_with::<MULTI, LIT>(view, pixels, reversed, skipped)
    }
    fn draw(&self, role: Role, pass: &mut Pass<'_>) {
        self.0.draw_with::<MULTI, LIT>(role, pass);
    }
}

impl Producer for Post {
    fn step_pipelines(&self) -> Option<&exact_game_render_core::StepPipelines> {
        self.multi.as_deref()
    }
    #[inline]
    fn into_boxed(self) -> Box<dyn Producer> {
        match self.box_steps.or(self.box_lit) {
            Some(boxed) => boxed(self),
            None => Box::new(RegisteredPost::<false, false>(self)),
        }
    }
    fn register(&mut self, r: &mut Registrar<'_>) {
        match (self.multi.is_some(), self.lit.is_some()) {
            (true, true) => self.register_with::<true, true>(r),
            (true, false) => self.register_with::<true, false>(r),
            (false, true) => self.register_with::<false, true>(r),
            (false, false) => self.register_with::<false, false>(r),
        }
    }
    fn schedule(
        &mut self,
        view: exact_game_core::ViewId,
        pixels: [u32; 2],
        reversed: bool,
        skipped: bool,
    ) -> Option<Vec<ScheduledPass>> {
        if self.multi.is_some() {
            self.schedule_with::<true, true>(view, pixels, reversed, skipped)
        } else {
            self.schedule_with::<false, true>(view, pixels, reversed, skipped)
        }
    }
    fn draw(&self, role: Role, pass: &mut Pass<'_>) {
        if self.multi.is_some() {
            self.draw_with::<true, true>(role, pass)
        } else {
            self.draw_with::<false, true>(role, pass)
        };
    }
    fn scene(&mut self, view: exact_game_core::ViewId, linear: bool) {
        if let Some(hooks) = self.lit {
            (hooks.scene)(self, view, linear);
        }
    }

    fn sync(&mut self, changes: &Changes<'_>, out: &mut Records<'_>) {
        self.sync_with::<true>(changes, out);
    }
    fn view_moving(&self, view: exact_game_core::ViewId) -> bool {
        self.views
            .get(view.0)
            .is_some_and(|state| state.active.iter().any(|active| active.transitioning))
    }

    fn forget_view(&mut self, view: exact_game_core::ViewId) {
        if let Some(state) = self.views.get_mut(view.0) {
            state.retiring = true;
        }
    }

    fn report(&self, _: &ViewMath, out: &mut Reported<'_>) {
        out.each_effect(|record, payload, phase| {
            self.entries[record.words[0] as usize].report(payload, phase)
        });
    }
}

fn post_schedule<const LIT: bool>(
    count: u32,
    pixels: [u32; 2],
    reversed: bool,
    skipped: bool,
    narrow: bool,
    linear: bool,
    depth: bool,
) -> Vec<ScheduledPass> {
    const READS: [&[&str]; 3] = [
        &["post.scene", "post.depth"],
        &["post.a", "post.depth"],
        &["post.b", "post.depth"],
    ];
    if count == 0 || skipped {
        return Vec::new();
    }
    let mut passes = Vec::with_capacity(count as usize + 2);
    if !LIT || depth {
        passes.push(
            ScheduledPass::depth_only()
                .named("post.depth")
                .target(PassTarget::Depth("post.depth", pixels)),
        );
    }
    let scene = if LIT && linear {
        PassTarget::Linear("post.scene", pixels)
    } else {
        PassTarget::Color("post.scene", pixels)
    };
    passes.push(ScheduledPass::color().named("post.scene").target(scene));
    for n in 0..count as usize {
        // Effect n reads what effect n - 1 wrote, and writes `post.a` or `post.b`
        // in turn; the last writes the view.
        let into = SOURCES[1 + n % 2];
        let pass = ScheduledPass::color()
            .named("post")
            .target(match n + 1 == count as usize {
                true => PassTarget::View,
                false if narrow => PassTarget::Color(into, pixels),
                false => PassTarget::Linear(into, pixels),
            })
            .clear(None, true)
            .reads(if !LIT || depth {
                READS[if n == 0 { 0 } else { 1 + (n - 1) % 2 }]
            } else {
                [&["post.scene"][..], &["post.a"], &["post.b"]]
                    [if n == 0 { 0 } else { 1 + (n - 1) % 2 }]
            })
            .effect(if reversed {
                count - n as u32 - 1
            } else {
                n as u32
            });
        passes.push(pass);
    }
    if LIT && linear {
        passes.push(
            ScheduledPass::color()
                .named("post.encoded")
                .encoded_only()
                .clear(None, false)
                .depth_from(scene),
        );
    }
    passes
}

struct LitHooks {
    register: fn(&mut [Entry], &mut Registrar<'_>, &mut String),
    scene: fn(&mut Post, exact_game_core::ViewId, bool),
    sync: fn(&mut ViewState, &[Entry], &mut Records<'_>),
    schedule: fn(&ViewState, &[Entry], bool, bool) -> Vec<ScheduledPass>,
}
const LIT: LitHooks = LitHooks {
    register: |entries, r, source| {
        let count = entries.len();
        for (number, entry) in entries
            .iter_mut()
            .enumerate()
            .filter(|(_, e)| e.has_colour_only_entry())
        {
            let function = numbered("post_", number, "_effect");
            let variant = count + number;
            source.push_str(&shader_stage::<false>(variant, &function));
            entry.scene_pipelines = Some(effect_pipelines::<false>(r, variant));
        }
    },
    scene: |post, view, linear| {
        let state = post.state(view);
        if state.linear != linear {
            state.linear = linear;
            state.scheduled = None;
        }
    },
    sync: |state, entries, out| {
        let automatic = state
            .active
            .iter()
            .position(|a| a.owner.ordered_ordinal("exact.post") == Some(u32::MAX));
        if let Some(at) = automatic.filter(|_| !state.linear || state.active.len() > 1) {
            let active = state.active.remove(at);
            out.remove(&active.owner, active.entry as u32);
            out.free_payload(active.payload);
        }
        if state.linear && state.active.is_empty() {
            let entry = entries.iter().position(|e| e.id == ToneMap::ID).unwrap();
            let bytes = encoded(
                &entries[entry].snippet,
                &ToneMap::default(),
                &ToneMap::default(),
            );
            state.active.push(Active {
                owner: Owner::Instance {
                    scope: (u32::MAX, u32::MAX),
                    key: b"\x0a\0\0\0exact.post\xff\xff\xff\xff".as_slice().into(),
                },
                entry,
                payload: out.payload(&bytes),
                bytes,
                transitioning: false,
            });
        }
    },
    schedule: |state, entries, narrow, producer_depth| {
        let (_, pixels, reversed, skipped) = state.scheduled.unwrap();
        post_schedule::<true>(
            state.active.len() as u32,
            pixels,
            reversed,
            skipped,
            narrow,
            state.linear,
            !(state.linear || producer_depth)
                || state.active.iter().any(|a| entries[a.entry].depth),
        )
    },
};

impl Entry {
    fn has_colour_only_entry(&self) -> bool {
        !self.depth && self.steps.is_none()
    }

    fn selection_kind(&self, multi: bool, lit: bool) -> u32 {
        if multi && self.steps.is_some() {
            3 // Complete module, appended after the namespaced effects.
        } else if lit && !self.has_colour_only_entry() {
            4 // No colour-only fragment for this effect in a lit view.
        } else {
            2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(debug_assertions)]
    #[test]
    fn seeded_leaked_registration_name_is_refused() {
        let accept = |source: &str| {
            let compact: String = source.split_whitespace().collect();
            assert!(
                !compact.contains("Box::leak("),
                "retain or borrow registration names"
            );
        };
        let source = include_str!("lib.rs").split("#[cfg(test)]").next().unwrap();
        accept(source);
        let seeded = source.replace(
            "name: E::NAME,",
            "name: Box::leak(E::NAME.to_owned().into_boxed_str()),",
        );
        assert_ne!(source, seeded);
        assert!(std::panic::catch_unwind(|| accept(&seeded)).is_err());
    }

    #[derive(Clone, Copy, Debug, PartialEq, Data)]
    struct Broken;
    #[derive(Clone, Copy, Debug, PartialEq, Data)]
    struct WrongSignature;
    #[derive(Clone, Copy, Debug, PartialEq, Data)]
    struct WrongFields {
        amount: f32,
    }
    components! { looks: [Broken, WrongSignature, WrongFields], }
    impl Effect for Broken {
        const NAME: &'static str = "broken-lines";
        const WGSL: &'static str = "fn effect( -> vec4f {";
        const FIELDS: &'static [SnippetField] = &[];
        fn parameters(&self, _: &mut Parameters) {}
    }
    impl Effect for WrongSignature {
        const NAME: &'static str = "wrong-signature";
        const WGSL: &'static str = "fn effect() -> vec4f { return vec4f(1.0); }";
        const FIELDS: &'static [SnippetField] = &[];
        fn parameters(&self, _: &mut Parameters) {}
    }
    impl Effect for WrongFields {
        const NAME: &'static str = "wrong-fields";
        const WGSL: &'static str = r#"fn effect(colour: vec4f, depth: vec4f, size: vec2f, point: vec2f, p: array<vec4f, 8>) -> vec4f { return colour; }"#;
        const FIELDS: &'static [SnippetField] = &[SnippetField {
            name: "other",
            blend: ParameterKind::Step,
        }];
        fn parameters(&self, out: &mut Parameters) {
            out.f32(self.amount);
        }
    }

    #[test]
    fn tone_curves_map_three_stated_inputs() {
        for (input, none, reinhard, filmic) in [
            (0.0, 0.0, 0.0, 0.0),
            (0.5, 0.5, 1.0 / 3.0, 0.6163069),
            (1.0, 1.0, 0.5, 0.8037974),
        ] {
            assert_eq!(ToneCurve::None.map(input), none);
            assert!((ToneCurve::Reinhard.map(input) - reinhard).abs() < 0.000001);
            assert!((ToneCurve::Filmic.map(input) - filmic).abs() < 0.000001);
        }
    }

    #[test]
    fn parameters_keep_both_ticks_and_step_classification() {
        let old = ToneMap {
            curve: ToneCurve::None,
        };
        let new = ToneMap {
            curve: ToneCurve::Filmic,
        };
        let snippet = ShaderSnippet::new::<ToneMap>(ToneMap::NAME, ToneMap::WGSL, ToneMap::FIELDS);
        let bytes = encoded(&snippet, &old, &new);
        assert_eq!(bytes.len(), PAYLOAD_BYTES);
        assert_eq!(&bytes[0..4], &0.0f32.to_le_bytes());
        assert_eq!(&bytes[SLOTS * 16..SLOTS * 16 + 4], &2.0f32.to_le_bytes());
        assert_eq!(
            u32::from_le_bytes(bytes[SLOTS * 32..SLOTS * 32 + 4].try_into().unwrap()),
            1
        );
    }

    #[test]
    fn seeded_bad_effect_names_itself_and_its_line() {
        let panic = match std::panic::catch_unwind(|| Post::new().effect::<Broken>()) {
            Ok(_) => panic!("the broken effect was accepted"),
            Err(panic) => panic,
        };
        let text = panic.downcast_ref::<String>().unwrap();
        assert!(
            text.contains("broken-lines") && text.contains("wgsl:1:"),
            "{text}"
        );
    }

    #[test]
    fn seeded_effect_signature_is_refused_at_registration() {
        let panic = match std::panic::catch_unwind(|| Post::new().effect::<WrongSignature>()) {
            Ok(_) => panic!("an incompatible effect signature was accepted"),
            Err(panic) => panic,
        };
        let text = panic.downcast_ref::<String>().unwrap();
        assert!(
            text.contains("wrong-signature") && text.contains("signature"),
            "{text}"
        );
    }

    #[test]
    fn seeded_field_list_must_match_data_shape_and_drive_blending() {
        let panic = match std::panic::catch_unwind(|| Post::new().effect::<WrongFields>()) {
            Ok(_) => panic!("a conflicting field declaration was accepted"),
            Err(panic) => panic,
        };
        let text = panic.downcast_ref::<String>().unwrap();
        assert!(
            text.contains("wrong-fields") && text.contains("amount"),
            "{text}"
        );
    }

    #[test]
    fn forgetting_a_view_leaves_no_zombie_view_state() {
        use exact_game_core::{
            Camera, Game, Identity, Input, Lens, Registration, Settings, Sim, Size, View, ViewId,
            World,
        };
        use exact_game_render_core::Renderer;
        use std::cell::RefCell;
        use std::rc::Rc;

        struct SharedPost(Rc<RefCell<Post>>);
        impl Producer for SharedPost {
            fn register(&mut self, r: &mut Registrar<'_>) {
                self.0.borrow_mut().register(r);
            }
            fn sync(&mut self, changes: &Changes<'_>, out: &mut Records<'_>) {
                self.0.borrow_mut().sync(changes, out);
            }
            fn schedule(
                &mut self,
                view: ViewId,
                pixels: [u32; 2],
                reversed: bool,
                skipped: bool,
            ) -> Option<Vec<ScheduledPass>> {
                self.0
                    .borrow_mut()
                    .schedule(view, pixels, reversed, skipped)
            }
            fn view_moving(&self, view: ViewId) -> bool {
                self.0.borrow().view_moving(view)
            }
            fn forget_view(&mut self, view: ViewId) {
                self.0.borrow_mut().forget_view(view);
            }
            fn draw(&self, role: Role, pass: &mut Pass<'_>) {
                self.0.borrow().draw(role, pass);
            }
            fn report(&self, view: &ViewMath, out: &mut Reported<'_>) {
                self.0.borrow().report(view, out);
            }
        }

        struct TwoViews;
        impl Game for TwoViews {
            type Args = ();
            fn registration() -> Registration {
                Registration::new().list(list())
            }
            fn setup(_: &mut World, _: &()) {}
            fn tick(_: &mut World, _: &Input, _: &()) {}
            fn view(_: &exact_game_core::Read, v: &mut ViewTick) {
                v.camera(Camera::new(
                    exact_game_core::math::Pose::IDENTITY,
                    Lens::orthographic(2.0),
                ));
                if v.anchor("effected").is_some() {
                    v.post(Vignette {
                        strength: 0.5,
                        ..Vignette::default()
                    });
                }
            }
        }

        let mut sim = Sim::new::<TwoViews>((), 1, Identity::default()).unwrap();
        let post = Rc::new(RefCell::new(Post::builtins()));
        let mut renderer = Renderer::new(Default::default(), 1, 1);
        renderer.add(SharedPost(post.clone()));
        let size = Size {
            width: 64.0,
            height: 64.0,
        };
        let mut effected =
            View::new(ViewId(0), size, 1.0).with_anchor("effected", Default::default());
        let mut plain = View::new(ViewId(1), size, 1.0);
        renderer.advance(
            &mut sim,
            &mut [&mut effected, &mut plain],
            2,
            &Settings::default(),
        );
        assert_eq!(post.borrow().views.len(), 2);
        renderer.forget(ViewId(0));
        assert_eq!(post.borrow().views.len(), 1);
        assert!(post.borrow().views.contains_key(ViewId(1).0));
        renderer.forget(ViewId(1));
        assert!(
            post.borrow().views.is_empty(),
            "zombie ViewState remained: {}",
            post.borrow().views.len()
        );
    }
}
