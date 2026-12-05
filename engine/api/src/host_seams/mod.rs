//! Opt-in host, data, carrier, and capability seams extracted from `runner/` (LLP 1210.000 D1).
//!
//! Gated behind the `host-seams` Cargo feature so `--no-default-features` and release `hello`
//! link zero bytes from these modules (P9).

pub mod auth;
pub mod canonical;
pub mod canvas_capture;
pub mod canvas_draw;
pub mod device;
pub mod failure;
pub mod grants;
pub mod hardened;
pub mod json_fmt;
pub mod launch_env;
pub mod listen;
pub mod local_network;
pub mod presence;
pub mod process;
pub mod request;
pub mod retirement;
pub mod source;
pub mod store;
pub mod upload;

pub use crate::secrets::{SecretLease, SecretWait, SharedSecrets};
pub use exact_canvas;
pub use exact_plan::{Items, Str, Value};

pub use canonical::{CanonicalEncoder, CanonicalRunner, CanonicalRunnerOptions};
pub use canvas_draw::{DrawReply, DrawRequest, Drawn};
pub use failure::{Failure, FailureCode};
pub use json_fmt::{field_bool, field_num, field_str, num, quote, untyped_json, value_json, Num};
pub use local_network::CallOrigin;
pub use presence::Occupancy;
pub use process::{ProcessOp, WorkClock, PROCESS_URL};
pub use request::{
    io_grants, Answer, CacheMode, CompletionTiming, Dispatch, FailureKind, HttpScheduling,
    LongPoll, Message, Outcome, Placement, Redirect, Reply, Request, RequestClass, RequestOut,
    Response, RetryReader, Retrying, SocketOp, SocketOrigin, SocketSend, SurfaceOutcome,
    SurfaceRequest, Work, BODY_TO_HELD_BYTES, BODY_WRITTEN, LONG_POLL_REPLY, MAX_BODY_FROM_BYTES,
    MAX_BODY_FROM_PATH, MAX_BODY_TO_BYTES, MAX_HOST_WORK_BYTES, MAX_TIMEOUT_MS, NATIVE_URL,
};
pub use retirement::{ModuleIdentity, ModuleInstance};
pub use source::{
    Announce, BackgroundState, DataError, DataSource, DataSourceWrapper, InFlight, Interrupt,
    Native, NativeCall, NativeHandler, Overlaid, PreloadWake, SnapshotModule, SyncAnswers, Target,
    Write, BACKGROUND,
};
pub use store::{Socket, SocketCall, Store, StoreChange, StoreError, StoreWrite};
pub use upload::{UPLOAD_PROGRESS, UPLOAD_SENDING};
