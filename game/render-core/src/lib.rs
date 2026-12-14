//! The render core (LLP 1183 D4, D6, D7): a world's changed poses and looks in,
//! frames of device commands out.
//!
//! A [`Renderer`] reads one `Sim` through the core's public interface. After each
//! present it reads what changed ([`Renderer::sync`]): poses by their marks, looks
//! by the look store's changes. It keeps what the GPU holds on the CPU as well, so
//! a look report ([`Renderer::report`]) is computed from the bytes the shaders read,
//! with no device. [`Renderer::frame`] turns one view into a `Frame` of plain
//! commands. The renderer never calls a GPU library.
//!
//! What draws is a capability crate, which registers a [`Producer`]. The core owns
//! pose slots, draw records, their order, the pass schedule and every device
//! resource; a producer turns its looks into records and says how they are drawn.
//!
//! # Filtering distant scenery
//!
//! In [`Producer::register`], give [`Registrar::mip_texture`] the levels of
//! an immutable RGBA8 texture from largest to smallest. This 4×2 base has
//! one 2×1 level. The chain may stop before 1×1.
//!
//! ```
//! use exact_game_render_core::{Filter, Registrar};
//! use exact_gpu_device::AddressMode;
//!
//! fn terrain(r: &mut Registrar<'_>, near: Vec<u8>, far: Vec<u8>) {
//!     r.mip_texture(1, [4, 2], vec![near, far]);
//!     r.sampler_address(2, Filter::Linear, AddressMode::Repeat, Filter::Linear);
//! }
//! ```
//!
//! In the fragment shader, sample the `texture_2d<f32>` with `textureSample`.
//! The last argument to [`Registrar::sampler_address`] blends adjacent levels
//! when set to [`Filter::Linear`]. [`Registrar::sampler`] picks the nearest level.
//!
//! # What a producer cannot reach
//!
//! Each refusal below has a twin that differs only by the fix and compiles.
//!
//! A producer issues no device command. A pass gives it one thing to do, which is
//! to draw batches of its own records, each checked against what it registered:
//!
//! ```compile_fail,E0599
//! use exact_game_render_core::*;
//!
//! fn draw(pass: &mut Pass<'_>) {
//!     pass.push(exact_gpu_device::Command::EndRenderPass);
//! }
//! ```
//!
//! ```no_run
//! use exact_game_render_core::*;
//!
//! fn draw(pass: &mut Pass<'_>, pipeline: PipelineId, quad: GeometryId) {
//!     pass.draw(Batch::new(pipeline, quad));
//! }
//! ```
//!
//! A producer does not read the world. What it is given holds looks, and yields
//! the ones it declared:
//!
//! ```compile_fail,E0599
//! use exact_game_render_core::*;
//!
//! fn sync(changes: &Changes<'_>) {
//!     let _entities = changes.world().len();
//! }
//! ```
//!
//! ```no_run
//! use exact_game_render_core::*;
//!
//! fn sync(changes: &Changes<'_>) {
//!     let _places = changes.of::<Place>().count();
//! }
//! ```
#![forbid(unsafe_code)]

mod adding;
mod arrival;
mod baked;
mod batch;
mod clip;
mod counted;
mod depth_fit;
mod faults;
mod frame;
mod gpu;
mod keyed;
mod keys;
mod layers;
mod lit;
mod looks;
mod mirror;
mod order;
mod phases;
mod pixel;
mod poses;
mod post;
mod producer;
mod records;
pub mod refusal;
mod registrar_samplers;
mod renderer;
mod report;
mod rows;
mod schedule;
mod shader;
mod snippet;
mod spatial;
pub use spatial::BoundId;
mod time;
mod view;

pub use adding::Adding;
pub use arrival::RetainedDraw;
pub use clip::{ClipId, MAX_CLIPS};
pub use depth_fit::{Fitted, FrameAt};
pub use exact_gpu_device::{Filter, SampleCount, VertexFormat};
pub use frame::{EffectReport, LookReport, ParameterReport, Totals};
pub use gpu::buffers::{FrameData, FramePosePair};
pub use gpu::{HANDLE_BASE, LINEAR_FORMAT, MAX_READS, TARGET_FORMAT};
#[cfg(not(target_arch = "wasm32"))]
pub use keyed::PreparedKeys;
#[cfg(not(target_arch = "wasm32"))]
pub use keys::text_key;
pub use keys::{text_digest, Row, Selection, ShaderKeys, TableBuilder, PIXEL_CLEAR};
pub use looks::{list, Place};
pub use producer::{
    Batch, Blend, Changes, Draw, GeometryId, OrderedChange, Pass, PayloadId, Pipeline, PipelineId,
    PixelView, Placed, PoseRange, Posed, Producer, Records, Registrar, Rejected, Reported, Role,
    Sampled, Seen, StepPipeline, StepPipelines, INPUT_GROUP, PRODUCER_GROUP,
};
pub use records::Record;
pub use renderer::{RenderCounters, RenderFault, Renderer};
pub use report::Capacity;
pub use schedule::{PassCamera, PassTarget, ScheduledPass, SCHEDULE};
pub use shader::Shader;
pub use snippet::{FieldBlend, ShaderSnippet, SnippetField, SnippetValue};
pub use view::{ViewMath, ORTHOGRAPHIC_DEPTH};
