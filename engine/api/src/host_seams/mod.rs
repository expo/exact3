//! Opt-in host, data, carrier, VM, formatting, and capability seams extracted
//! from `runner/` (LLP 1210.000 D1).
//!
//! Gated behind the `host-seams` Cargo feature so `--no-default-features` and release `hello`
//! link zero bytes from these modules (P9).

pub mod activation;
pub mod auth;
pub mod bridge;
pub mod canonical;
pub mod canvas_capture;
pub mod canvas_draw;
pub mod canvas_performance;
pub mod compare;
pub mod component;
pub mod conform;
pub mod decorations;
pub mod delivery;
pub mod deps;
pub mod design;
pub mod device;
pub mod failure;
pub mod fetches;
pub mod format;
pub mod grants;
pub mod hardened;
pub mod head;
pub mod held;
pub mod history;
pub mod json_fmt;
pub mod launch_env;
pub mod listen;
pub mod lists;
pub mod local_network;
pub mod machine;
pub mod midi;
pub mod page;
pub mod persist;
pub mod picker;
pub mod plan_helpers;
pub mod presence;
pub mod process;
pub mod request;
pub mod retirement;
pub mod router;
pub mod row_json;
pub mod rows;
pub mod site_index;
pub mod sound;
pub mod source;
pub mod stdlib;
pub mod store;
pub mod strings;
pub mod surface_record;
pub mod time;
pub mod tools;
pub mod transport;
pub mod upload;
pub mod uses;
pub mod viewport;
pub mod viewport_reads;
pub mod vm;
pub mod wakelock;
pub mod web_runtime;

pub use crate::secrets::{SecretLease, SecretWait, SharedSecrets};
pub use exact_canvas;
pub use exact_plan::{Items, Str, Value};

pub use bridge::icon_of;
pub use canonical::{CanonicalEncoder, CanonicalRunner, CanonicalRunnerOptions};
pub use canvas_draw::{DrawReply, DrawRequest, Drawn};
pub use conform::mismatch as conformance_mismatch;
pub use delivery::Delivery;
pub use deps::{Input, RowDependencies};
pub use failure::{Failure, FailureCode};
pub use fetches::{declared_request, decode_reply_of, decode_source_reply, request_of};
pub use format::{formatting, FormatLink};
pub use head::Head;
pub use json_fmt::{
    error, field_bool, field_num, field_str, num, quote, untyped_json, value_json, Num,
};
pub use local_network::CallOrigin;
pub use page::Page;
pub use picker::{Picked, PickerRequest, PICKED};
pub use plan_helpers::{
    keep_mounted_idents, key_text, key_text_into, panel_sites, press_writes_router,
    resource_placeholder, window_with, zero, InstanceStep, ORIENTATION_WORDS, QUEUE_BOUND,
};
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
pub use router::{launch_matches, routing, RouterChange, RouterContext, RouterEval, Routing};
pub use row_json::row_json;
pub use site_index::{Site, SiteIndex};
pub use source::{
    Announce, BackgroundState, DataError, DataSource, DataSourceWrapper, InFlight, Interrupt,
    Native, NativeCall, NativeHandler, Overlaid, PreloadWake, SnapshotModule, SyncAnswers, Target,
    Write, BACKGROUND,
};
pub use store::{Socket, SocketCall, Store, StoreChange, StoreError, StoreWrite};
pub use time::{TimeError, MAX_CLOCK_MS};
pub use upload::{UPLOAD_PROGRESS, UPLOAD_SENDING};
pub use uses::{svg_filters, svg_islands, uses, Capability, Uses};
pub use viewport::{
    Contrast, Fold, Gamut, Hover, InvalidViewport, Pointer, Posture, Preferences, Update, Viewport,
};
pub use vm::Trap;
