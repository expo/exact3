//! Typed rendering refusals, decoded by a host with the development sidecar.
#![allow(unexpected_cfgs)]

#[cfg(panic = "immediate-abort")]
pub use exact_game_core::data::refusal::raised;
pub use exact_game_core::data::refusal::{raise_refusal, Argument, Refusal};
use exact_gpu_device::VertexFormat;
use std::fmt;

/// Vertex layout formatted identically in development and delivery without linking Debug in delivery.
pub(crate) struct VertexFormats<'a>(pub &'a [VertexFormat]);

impl fmt::Display for VertexFormats<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.0, f)
    }
}

impl From<VertexFormats<'_>> for Argument {
    fn from(v: VertexFormats<'_>) -> Self {
        Self::Formats(
            v.0.iter()
                .map(|format| match format {
                    VertexFormat::Float32 => 0,
                    VertexFormat::Float32x2 => 1,
                    VertexFormat::Float32x3 => 2,
                    VertexFormat::Float32x4 => 3,
                    VertexFormat::Uint32 => 4,
                    VertexFormat::Unorm8x4 => 5,
                })
                .collect(),
        )
    }
}

pub(crate) fn role_name(role: crate::Role) -> &'static str {
    match role {
        crate::Role::Color => "Color",
        crate::Role::DepthOnly => "DepthOnly",
    }
}

pub(crate) fn sampled_name(kind: crate::Sampled) -> &'static str {
    match kind {
        crate::Sampled::Color => "Color",
        crate::Sampled::Depth => "Depth",
    }
}

#[cfg(any(
    exact_delivery_refusals,
    exact_render_delivery_refusals,
    all(target_arch = "wasm32", not(debug_assertions))
))]
fn raise(code: &'static str, arguments: Vec<Argument>) -> ! {
    raise_refusal(Refusal { code, arguments })
}

// The build reads these declarations for the sidecar so both profiles render the same sentence.
macro_rules! refusals {
    ($( $name:ident ($($arg:ident : $ty:ty),*) = $code:literal : $message:literal; )*) => {
        $( #[cfg_attr(exact_baked_shaders, allow(dead_code))] pub(crate) fn $name($($arg: $ty),*) -> ! {
            let _ = ($(&$arg),*);
            #[cfg(not(any(exact_delivery_refusals, exact_render_delivery_refusals, all(target_arch = "wasm32", not(debug_assertions)))))]
            panic!($message);
            #[cfg(any(exact_delivery_refusals, exact_render_delivery_refusals, all(target_arch = "wasm32", not(debug_assertions))))]
            raise($code, vec![$($arg.into()),*]);
        } )*
    };
}

refusals! {
    mip_texture(binding: u32, width: u32, height: u32, levels: usize) = "E0612": "invalid mip texture at binding {binding} ({width}×{height}, {levels} levels). Supply a positive size and tightly packed RGBA8 levels from the base through at most 1×1, under 4 GiB per frame";
    frame_buffer() = "E0610": "invalid frame buffer declaration: use distinct nonzero bindings, aligned positive sizes and at most eight storage buffers per stage";
    frame_write() = "E0611": "invalid frame buffer write: use a declared binding and an aligned range inside its size";
    payload_run() = "E0603": "a payload run needs a positive length and a declared payload size: register the size and request at least one record";
    payload_offset(at: u32, len: u32) = "E0604": "payload offset {at} is outside its run of {len}: write a slot of the run";

    counted_layout() = "E0600": "a counted pipeline has no vertex layout: use only the vertex index";
    counted_range() = "E0601": "a counted record requires `.counted(pipeline, vertices)` without a geometry range or base vertex: state its pipeline and vertices per repetition";
    counted_vertices() = "E0602": "counted vertices must be positive and their product fit u32: reduce the count or vertices";

    pipeline_target(name: &'static str) = "E0214": "producer `{name}` declares a pipeline for the wrong target: match Pipeline::linear to the target format";
    shared_depth(name: &'static str) = "E0215": "pass `{name}` cannot load its shared depth: declare an earlier source of the same size and preserve its depth until this pass";
    lit_missing() = "E0216": "a lit view has no capable post producer: register Post::lit before drawing the view";
    clip_limit(producer: &'static str, max: usize) = "E0218": "`{producer}` exceeded the clip rectangle limit of {max}: free unused clips with `Records::free_clip` before allocating more";
    clip_invalid(producer: &'static str) = "E0219": "`{producer}` passed an invalid, stale, foreign, or still-referenced clip: allocate a finite non-negative clip with `Records::alloc_clip`, keep its owner and renderer, and remove referencing records before freeing";
    pose_rule() = "E0220": "pose ordering requires a rule; fix: call Registrar::pose_order before setting a subscribed record";
    pose_key() = "E0221": "pose ordering returned u64::MAX; fix: return a lower sort key";
    geometry_vertices(name: &'static str, bytes: usize, stride: usize) = "E0222": "`{name}` registered geometry of {bytes} bytes of vertices of {stride} bytes each: pass whole vertices of the layout, and at least one";
    geometry_empty_indices(name: &'static str) = "E0223": "`{name}` registered geometry of no index: pass `None` to draw the vertices in order";
    geometry_index(name: &'static str, highest: u32, count: u32) = "E0224": "`{name}` registered geometry of an index {highest} past its {count} vertices: index the vertices given";
    pipeline_stage(name: &'static str, role: &'static str, verb: &'static str) = "E0225": "`{name}` registered a pipeline of role {role} with{verb} a fragment stage: a colour pipeline has one (`Pipeline::fragment`)";
    pose_access() = "E0226": "pose access requires Registrar::poses: request poses at registration";
    payload_size(producer: &'static str, actual: usize, registered: usize) = "E0227": "`{producer}` wrote a payload record of {actual} bytes and registered {registered}: register the size it writes (`Registrar::payload`)";
    foreign_renderer() = "E0228": "token belongs to another renderer: allocate or register it with this renderer";
    foreign_payload() = "E0229": "payload belongs to another producer: allocate it with this producer";
    unheld_payload(producer: &'static str, index: u32) = "E0230": "`{producer}` named payload {index}, which it does not hold: allocate it with `Records::payload`, and free it once";
    foreign_poses() = "E0231": "poses belong to another producer: allocate them with this producer";
    unheld_poses(producer: &'static str, first: u32) = "E0232": "`{producer}` named a run of poses at slot {first:#x}, which it does not hold: allocate it with `Records::poses`, and free it once";
    live_payload(producer: &'static str, index: u32, named: u32) = "E0233": "`{producer}` freed payload {index} while {named} of its records name it: remove them, or set them to another payload, first";
    part_limit() = "E0234": "record part exceeds u16: use at most 65536 parts per owner";
    clip_unsupported(producer: &'static str) = "E0235": "`{producer}` set a clip, and there is no clip table yet: leave `Draw::clip` zero";
    sort_max(producer: &'static str) = "E0236": "`{producer}` set the sort key `u64::MAX`, which a batch's keys cannot include: use a lower key";
    empty_poses(producer: &'static str) = "E0237": "`{producer}` asked for a run of no poses: ask for at least one";
    pose_slot(producer: &'static str, at: u32, len: u32) = "E0238": "`{producer}` wrote pose {at} of a run of {len}: write a slot of the run";
    live_poses(producer: &'static str, first: u32, named: u32) = "E0239": "`{producer}` freed a run of poses at slot {first:#x} while {named} of its records name it: remove them, or set them to another run, first";
    foreign_geometry() = "E0240": "geometry belongs to another producer: register it with this producer";
    vertices_range(producer: &'static str, bytes: usize, first: u32, len: u32) = "E0241": "`{producer}` rewrote {bytes} bytes of vertices from vertex {first} of {len}: write whole vertices inside the geometry registered";
    batch_renderer(name: &'static str, pass: &'static str) = "E0242": "`{name}` in pass `{pass}`: geometry belongs to another renderer: register it with this renderer";
    batch_unregistered(name: &'static str, pass: &'static str) = "E0243": "`{name}` in pass `{pass}` drew a pipeline or a geometry it did not register: draw its own";
    batch_role(name: &'static str, pass: &'static str, pipeline: &'static str, expected: &'static str) = "E0244": "`{name}` in pass `{pass}` drew a pipeline of role {pipeline} in a pass of role {expected}: draw a pipeline registered for the pass's role";
    batch_layout(name: &'static str, pass: &'static str, geometry: VertexFormats<'_>, pipeline: VertexFormats<'_>) = "E0245": "`{name}` in pass `{pass}` drew geometry of {geometry} through a pipeline that reads {pipeline}: register the pipeline with the geometry's layout";
    batch_range(name: &'static str, pass: &'static str, count: u32, first: u32, base: i64, len: u32, vertices: i64) = "E0246": "`{name}` in pass `{pass}` drew {count} from {first} with base vertex {base} of a geometry of {len} and {vertices} vertices: draw a range inside the geometry registered";
    batch_sample(name: &'static str, pass: &'static str, texture: &'static str) = "E0247": "`{name}` in pass `{pass}` drew a pipeline that samples `{texture}` in the pass `{pass}`, which does not read it: add it to the pass (`ScheduledPass::reads`), and report through the frame's schedule (`Renderer::report_scheduled`)";
    bone_missing() = "E0248": "a bone of the run the record is drawn with";
    producer_after_sync() = "E0249": "a producer is added before the first sync: add it when the renderer is made";
    producer_unnamed() = "E0250": "a producer has no name: call `Registrar::name`";
    producer_no_pipeline(name: &'static str) = "E0251": "`{name}` takes part in no pass: register a pipeline for a role (`Registrar::pipeline`)";
    producer_payload_align(name: &'static str, payload: usize) = "E0252": "`{name}` registered a payload record of {payload} bytes: it is a multiple of four (`Registrar::payload`)";
    duplicate_look(name: &'static str, look: &'static str, other: &'static str) = "E0253": "`{name}` declares the look `{look}`, which `{other}` already draws: one producer draws a look";
    missed_present(presents: u64) = "E0254": "the simulation presented {presents} times since the renderer last read it, so the pose before the last tick was never read: advance it with `Renderer::advance`, which reads after each present";
    sim_unsynced() = "E0255": "the simulation presented and the renderer did not sync: advance it with `Renderer::advance`, or call `Renderer::sync` after each present";
    view_unsynced(view: u32) = "E0256": "the renderer has not read view {view} since it last ran, or at this tick: pass it to `Renderer::advance`, or to `Renderer::sync` after `Sim::view`";
    view_no_camera() = "E0257": "the view has no camera: set one in the game's `view` (`v.camera(…)`)";
    view_empty(width: u32, height: u32) = "E0258": "the view is {width} by {height} pixels: a view that is drawn has a size";
    pass_role_target(name: &'static str, target: &'static str) = "E0259": "pass `{name}` has the wrong role for `{target}`: give it a colour target, or make it depth-only; a depth-only pass needs a depth target";
    pass_target_empty(name: &'static str, target: &'static str) = "E0260": "pass `{name}` target `{target}` has zero size: give it positive dimensions";
    pass_target_redeclared(name: &'static str, target: &'static str) = "E0261": "pass `{name}` redeclares target `{target}`: use one size and kind per name";
    pass_too_many_reads(name: &'static str, max: usize) = "E0262": "pass `{name}` reads too many textures: a pass reads at most {max}";
    pass_clear_nonfinite(name: &'static str) = "E0378": "pass `{name}` clears to a nonfinite colour: use four finite components";
    hud_pass_missing(producer: &'static str) = "E0379": "`{producer}` draws only in `post.hud`, and this frame's schedule has no `post.hud` pass: register a `Post` producer or include a `post.hud` pass in the schedule";
    pass_reads_own(name: &'static str, read: &'static str) = "E0263": "pass `{name}` reads `{read}` and draws into it: read a texture an earlier pass drew";
    pass_reads_missing(name: &'static str, read: &'static str) = "E0264": "pass `{name}` reads `{read}`, which no earlier pass drew: put a pass into it before this one";
    pass_sample_kind(name: &'static str, texture: &'static str, kind: &'static str) = "E0265": "pass `{name}` samples `{texture}` as {kind}: declare a target of that kind";
    frame_phase(phase: f32) = "E0266": "a frame's phase is {phase}: it is between the last two ticks, in 0..=1";
    gpu_missing_sample(name: &'static str, texture: &'static str, kind: &'static str) = "E0267": "`{name}` samples `{texture}` as {kind}, and the schedule made no texture of that name and kind: draw a pass into one before the pass that reads it";
    payload_generations() = "E0268": "payload generations exhausted: start a new renderer";
    pose_generations() = "E0269": "pose generations exhausted: start a new renderer";
    pixel_virtual(w: u32, h: u32) = "E0270": "a virtual pixel view is {w} by {h}: give it two positive dimensions";
    pixel_twice() = "E0271": "a pixel-art view was registered twice: state its pixel-art rules once";
    pixel_perspective() = "E0273": "pixel snapping needs an orthographic camera: use Lens::orthographic or turn snapping off";
    pixel_missing() = "E0274": "pixel-art options were attached without a registered pixel-art producer: add the producer's pixel-art path first";
    post_unlisted(name: &'static str) = "E0275": "post effect `{name}` is not listed in this renderer; add `.effect::<{name}>()` to its Post registration";
    post_shadowed(effect: &'static str, name: &'static str) = "E0276": "effect `{effect}` declares `{name}` in a function, and its module declares `{name}`: rename one, since a module declaration's references are namespaced by name";
    layer_array(name: &'static str, layers: u32, width: u32, height: u32) = "E0277": "array `{name}` of {layers} layers of {width} by {height} pixels: give it a layer or more of a positive size, one array a name, and keep four bytes a pixel of each layer (`Producer::layer`)";
    layer_write(name: &'static str, layer: u32, x: u32, y: u32, width: u32, height: u32, bytes: usize) = "E0278": "a write of {bytes} bytes into ({x}, {y}, {width}x{height}) of layer {layer} of array `{name}`: name an array a producer registered, a layer below its count and a rectangle inside it, give four bytes a pixel, and keep a row within the renderer's bound (`Renderer::layer_bound`)";
}

// A view extent can be refused by a host before it replaces a render target.
macro_rules! view_refusal {
    ($name:ident($($arg:ident: $ty:ty),*) = $code:literal : $message:literal;) => {
        pub(crate) fn $name($($arg: $ty),*) -> exact_game_core::data::refusal::Fragment {
            use exact_game_core::data::refusal::Fragment;
            let arguments = vec![$($arg.into()),*];
            #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
            return Fragment::new(format!($message), $code, arguments);
            #[cfg(all(target_arch = "wasm32", not(debug_assertions)))]
            Fragment::delivery($code, arguments)
        }
    };
}
view_refusal! {
    pixel_fit(vw: u32, vh: u32, sw: u32, sh: u32) = "E0272": "the {sw} by {sh} surface cannot fit the {vw} by {vh} virtual view at a whole scale: lower the virtual size or raise the surface size";
}

pub(crate) fn raise_pixel_fit(refusal: exact_game_core::data::refusal::Fragment) -> ! {
    #[cfg(not(any(
        exact_delivery_refusals,
        exact_render_delivery_refusals,
        all(target_arch = "wasm32", not(debug_assertions))
    )))]
    panic!("{refusal}");
    #[cfg(any(
        exact_delivery_refusals,
        exact_render_delivery_refusals,
        all(target_arch = "wasm32", not(debug_assertions))
    ))]
    raise_refusal(refusal.data)
}
