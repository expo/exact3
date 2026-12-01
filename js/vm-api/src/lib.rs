#![forbid(unsafe_code)]
//! The data module door and the compiler's portable bytecode (LLP 1189).
pub mod bytecode;
pub mod platform;
pub use exact_js_value::Shape;
pub use exact_plan::Value;
use std::sync::Arc;

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub heap_bytes: usize,
    pub call_fuel: u64,
    pub task_fuel: u64,
    pub snapshot_holder_bytes: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            heap_bytes: 64 << 20,
            call_fuel: 16_000_000,
            task_fuel: 1_000_000,
            snapshot_holder_bytes: 64 << 20,
        }
    }
}
/// One recorded change between turns, replayed before the turn that reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionInput {
    /// The session's time, in milliseconds, from the next turn on (LLP 1189 §5.12 H2).
    ClockMs(i64),
}

#[derive(Clone, Debug, PartialEq)]
pub struct SessionInputs {
    pub clock_ms: i64,
    pub random_seed: [u8; 32],
    pub locale: String,
    pub time_zone: String,
    /// The session zone's rules in the internationalisation slice's zone encoding, supplied by
    /// the host from the platform's database; empty when the host supplies none, in which
    /// case the zone must be one the build's slice holds.
    pub time_zone_rules: Vec<u8>,
}
impl Default for SessionInputs {
    fn default() -> Self {
        Self {
            clock_ms: 0,
            random_seed: [0; 32],
            locale: "en".into(),
            time_zone: "UTC".into(),
            time_zone_rules: Vec::new(),
        }
    }
}
macro_rules! id {
    ($name:ident,$ty:ty) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(pub $ty);
    };
}
id!(Generation, u64);
id!(RequestId, u64);
id!(CallId, u64);
id!(BufferHandle, u32);
pub type HostBuffer = Arc<[u8]>;
#[derive(Clone, Debug, PartialEq)]
pub enum HostValue {
    Undefined,
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Bytes(HostBuffer),
    Buffer(BufferHandle),
    Plan(Value, Shape),
}
pub type HostArg = HostValue;
#[derive(Clone, Debug, PartialEq)]
pub enum Completion {
    Ok(HostValue),
    Err { code: String, message: String },
}
/// The operation table's host side. Implementations handle both call kinds.
///
/// ```compile_fail,E0046
/// use exact_js_vm_api::{Host, HostArg, RequestId};
///
/// struct PostOnly;
/// impl Host for PostOnly {
///     fn post(&mut self, _: RequestId, _: u32, _: Vec<HostArg>) {}
/// }
/// ```
pub trait Host {
    fn post(&mut self, request: RequestId, op: u32, args: Vec<HostArg>);
    fn call_sync(&mut self, op: u32, args: Vec<HostArg>) -> Result<HostValue, String>;
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LimitKind {
    Heap,
    Fuel,
    WallBackstop,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub code: String,
    pub message: String,
}
impl Refusal {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}
#[derive(Clone, Debug)]
pub struct ThrownHandle(Arc<u64>);
impl ThrownHandle {
    pub fn new(serial: u64) -> Self {
        Self(Arc::new(serial))
    }
    pub fn serial(&self) -> u64 {
        *self.0
    }
}
impl PartialEq for ThrownHandle {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for ThrownHandle {}

#[derive(Clone, Debug, PartialEq)]
pub struct Thrown {
    pub text: String,
    pub handle: Option<ThrownHandle>,
}
impl From<String> for Thrown {
    fn from(text: String) -> Self {
        Self { text, handle: None }
    }
}
impl From<&str> for Thrown {
    fn from(text: &str) -> Self {
        text.to_owned().into()
    }
}
impl std::ops::Deref for Thrown {
    type Target = str;
    fn deref(&self) -> &str {
        &self.text
    }
}
impl PartialEq<str> for Thrown {
    fn eq(&self, other: &str) -> bool {
        self.text == other
    }
}
#[derive(Clone, Debug, PartialEq)]
pub enum Failure {
    Thrown(Thrown),
    Limit(LimitKind),
    Refused(Refusal),
}
impl From<Refusal> for Failure {
    fn from(r: Refusal) -> Self {
        Self::Refused(r)
    }
}
#[derive(Debug, PartialEq)]
pub enum CallOutcome {
    Settled(Result<Value, Failure>),
    Pending(CallId),
}
#[derive(Debug, Default, PartialEq)]
pub struct TurnOutcome {
    pub settled: Vec<(CallId, Result<Value, Failure>)>,
    pub posted: Vec<RequestId>,
    pub failed: Option<Failure>,
}
#[derive(Clone, Debug)]
pub struct EncodedSnapshot {
    pub bytes: Vec<u8>,
    pub digest: [u8; 32],
}
#[derive(Clone, Copy, Debug)]
#[repr(u32)]
pub enum BuiltinUnit {
    Core = 1,
    RegExp = 2,
    TypedArrays = 4,
    Proxy = 8,
    Intl = 16,
    BigInt = 32,
    WeakRef = 64,
    Normalize = 128,
    StructuredClone = 256,
    RegExpProperties = 512,
    Console = 1024,
    Fetch = 2048,
    Url = 4096,
    TextEncoding = 8192,
    Timers = 16384,
    WebSocket = 32768,
    Intervals = 1 << 16,
    Abort = 1 << 17,
    Request = 1 << 18,
    Base64 = 1 << 19,
    Performance = 1 << 20,
    Crypto = 1 << 21,
}
pub trait JsRealm: Sized {
    type VerifiedBytecode;
    type Snapshot;
    fn new(limits: Limits, inputs: SessionInputs) -> Self;
    fn verify_bytecode(bytes: &[u8]) -> Result<Self::VerifiedBytecode, Refusal>;
    fn load(&mut self, code: Self::VerifiedBytecode) -> Result<(), Failure>;
    fn start_call(
        &mut self,
        export: &str,
        args: &[Value],
        shapes: &[Shape],
        answer: &Shape,
        host: &mut dyn Host,
    ) -> CallOutcome;
    fn deliver(
        &mut self,
        generation: Generation,
        request: RequestId,
        completion: Completion,
        host: &mut dyn Host,
    ) -> TurnOutcome;
    fn step_task(&mut self, host: &mut dyn Host) -> TurnOutcome;
    fn read_thrown(
        &mut self,
        handle: &ThrownHandle,
        property: Option<&str>,
        shape: &Shape,
    ) -> Result<Option<Value>, Failure>;
    /// The name of the most derived intrinsic error class whose prototype
    /// the retained thrown value's prototype chain reaches, read without
    /// running script; `None` for a value that reaches none.
    fn thrown_error_class(&mut self, handle: &ThrownHandle) -> Result<Option<String>, Refusal>;
    fn release_thrown(&mut self, handle: &ThrownHandle) -> Result<(), Refusal>;
    fn share_buffer(&mut self, bytes: HostBuffer) -> Result<BufferHandle, Failure>;
    fn detach(&mut self, handle: BufferHandle) -> Result<(), Failure>;
    fn snapshot(&self) -> Result<Self::Snapshot, Refusal>;
    fn fork(snapshot: &Self::Snapshot) -> Result<Self, Refusal>;
    fn encode_snapshot(snapshot: &Self::Snapshot) -> EncodedSnapshot;
    /// Reopen on this host door, drawing a fresh generation from its session.
    /// Supplying new inputs opens a launch image. None replays the checkpoint.
    fn restore_in_session(
        &self,
        encoded: &EncodedSnapshot,
        limits: Limits,
        inputs: Option<SessionInputs>,
    ) -> Result<Self, Refusal>;
    /// Open a checkpoint in a new session with an independent host door.
    fn from_checkpoint(encoded: &EncodedSnapshot, limits: Limits) -> Result<Self, Refusal>;
    fn from_launch_snapshot(
        encoded: &EncodedSnapshot,
        limits: Limits,
        inputs: SessionInputs,
    ) -> Result<Self, Refusal>;
    fn charged_bytes(&self) -> usize;
    fn fuel_spent(&self) -> u64;
    fn generation(&self) -> Generation;
    fn is_retired(&self) -> bool;
    /// The time the next turn reads, given between turns: before a call
    /// starts or a reply is delivered, never while a turn runs, so a turn's
    /// time does not move (LLP 1189 §5.12 H2). Returns the input to record.
    /// A time earlier than the realm's is refused and changes nothing. It
    /// spends no fuel and mints no generation.
    fn set_clock_ms(&mut self, now_ms: i64) -> Result<SessionInput, Refusal>;
    /// Replay a recorded input, under the rule `set_clock_ms` applies.
    fn apply_session_input(&mut self, input: SessionInput) -> Result<(), Refusal>;
}
