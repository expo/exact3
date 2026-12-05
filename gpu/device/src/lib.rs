//! Session GPU commands are owned data. Validation precedes execution on every backend.
#![forbid(unsafe_code)]
mod lifecycle;
pub mod pacing;
mod shader;
mod types;
mod validate;
mod wire;
pub use {
    lifecycle::*,
    pacing::*,
    shader::*,
    types::*,
    validate::*,
    wire::{DecodeError, decode, encode},
};

mod replies;
pub use replies::{decode_replies, encode_replies};
#[cfg(not(target_arch = "wasm32"))]
pub use replies::{reply_examples, reply_schema};
use wire::{record, variants};
record!(Refusal {
    command_index: u32,
    reason: String
});
/// Caller identity, retained unchanged on every reply. Zero names unsolicited device events.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SubmissionId(pub u64);
record!(Reply {
    submission: SubmissionId,
    generation: u32,
    body: ReplyBody
});
variants!(ReplyBody {
    Committed = 0,
    Fault { command_index: Option<u32>, reason: String } = 1,
    Readback { id: ReadbackId, width: u32, height: u32, format: Format, bytes: Vec<u8> } = 2,
    PipelineReady(handle: Handle<RenderPipeline>) = 3,
    PassTime { pass: u32, nanos: Option<u64> } = 4,
    DeviceLost { generation: u32 } = 5,
    Refused(refusal: Refusal) = 6,
    #[native_only = "wasm32"]
    PresentSkipped { surface: SurfaceId } = 7,
    Presentation(outcome: Presentation) = 8
});
impl ReplyBody {
    /// The presentation outcome a reply carries, in either form a device gives a
    /// skipped present: the outcome itself, or the surface form, which exists on
    /// native targets alone. None for every other reply, each named here, so a
    /// form added to the device is placed before this compiles.
    pub fn presentation_outcome(&self) -> Option<Presentation> {
        match self {
            Self::Presentation(outcome) => Some(outcome.clone()),
            #[cfg(not(target_arch = "wasm32"))]
            Self::PresentSkipped { .. } => Some(Presentation::PresentSkipped),
            Self::Committed
            | Self::Fault { .. }
            | Self::Readback { .. }
            | Self::PipelineReady(_)
            | Self::PassTime { .. }
            | Self::DeviceLost { .. }
            | Self::Refused(_) => None,
        }
    }
}
/// One session's executor. Poll drains replies without waiting for GPU completion.
/// On wasm32, poll drives staged creation scopes and the frames queued behind them.
/// Committed acknowledges CPU submission, not GPU completion. Refused commits nothing;
/// Fault reports a backend failure after shared validation accepted execution.
pub trait Device {
    fn capabilities(&self) -> Capabilities;
    fn generation(&self) -> u32;
    /// Whether the executor compiles `CreateShaderModule`'s WGSL. One that does not
    /// creates only `CreateBakedShaderModule` modules from artifacts registered with
    /// it (LLP 1187 D3), and a session sends it keys. Every implementor answers, and
    /// a wrapper answers what it wraps does.
    fn compiles_source(&self) -> bool;
    fn submit(&mut self, submission: SubmissionId, frame: &Frame);
    fn poll(&mut self) -> Vec<Reply>;
}
/// A session's sequence for callers that want the ID returned by submit.
#[derive(Default)]
pub struct Submissions(u64);
impl Submissions {
    pub fn submit(&mut self, device: &mut (impl Device + ?Sized), frame: &Frame) -> SubmissionId {
        self.0 = self.0.checked_add(1).expect("submission ids exhausted");
        let id = SubmissionId(self.0);
        device.submit(id, frame);
        id
    }
}
/// Validated frames retained verbatim; invalid submissions produce a refusal and no recording.
pub struct Recorder {
    table: ResourceTable,
    frames: Vec<Frame>,
    replies: Vec<Reply>,
}
impl Recorder {
    pub fn new(generation: u32, capabilities: Capabilities) -> Self {
        Self {
            table: ResourceTable::new(generation, capabilities),
            frames: vec![],
            replies: vec![],
        }
    }
    /// Sets the identity used to validate completed-image targets.
    pub fn with_adapter(mut self, adapter: AdapterIdentity) -> Self {
        self.table = self.table.with_adapter(adapter);
        self
    }
    /// Records a host surface attachment before recording presents to it.
    pub fn attach(&mut self, surface: SurfaceId) {
        self.table.attach(surface);
    }
    pub fn frames(&self) -> &[Frame] {
        &self.frames
    }
}
impl Device for Recorder {
    fn compiles_source(&self) -> bool {
        true
    }
    fn capabilities(&self) -> Capabilities {
        self.table.capabilities
    }
    fn generation(&self) -> u32 {
        self.table.generation
    }
    fn submit(&mut self, submission: SubmissionId, frame: &Frame) {
        match validate(frame, &self.table) {
            Ok(table) => {
                self.table.commit(table);
                self.frames.push(frame.clone());
                self.replies.push(Reply {
                    submission,
                    generation: self.generation(),
                    body: ReplyBody::Committed,
                });
                if frame.picture().is_some() {
                    self.replies.push(Reply {
                        submission,
                        generation: self.generation(),
                        body: ReplyBody::Presentation(Presentation::NotReported),
                    });
                }
            }
            Err(e) => self.replies.push(Reply {
                submission,
                generation: self.generation(),
                body: ReplyBody::Refused(e),
            }),
        }
    }
    fn poll(&mut self) -> Vec<Reply> {
        std::mem::take(&mut self.replies)
    }
}
#[cfg(test)]
mod coverage;
// The shared fixtures name this crate as their users do.
#[cfg(test)]
extern crate self as exact_gpu_device;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod refusal_tests;

#[cfg(not(target_arch = "wasm32"))]
mod javascript;
#[cfg(not(target_arch = "wasm32"))]
pub use javascript::{frame_corpus, frame_schema};
