//! Pluggable external deterministic backend simulator seam (LLP 1203 D5).
//!
//! Connects `exact verify` to any external backend simulator over a narrow
//! Rust trait or stdio JSON-lines wire protocol without adding any external
//! backend crate to exact3's workspace.
#![forbid(unsafe_code)]

use crate::{BackendFaultKind, EndpointId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fmt::{self, Display, Formatter};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

/// Provenance reported by an external backend simulator (LLP 1203 D5).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalSimProvenance {
    pub name: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<String>,
    /// Must be `true` for complete coverage; wall-clock drift forces `Incomplete`.
    pub frozen_clock: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assumed_protocols: Vec<String>,
}

/// Synchronous HTTP/RPC request routed from a simulated replica to an external backend.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SimHttpRequest {
    pub method: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub body: String,
}

/// Synchronous HTTP/RPC reply returned by an external backend simulator.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SimHttpResponse {
    pub status: u16,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub body: String,
}

/// Opaque snapshot handle for branching exploration and fast shrinking.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct SnapshotId(pub u64);

/// Explicit refusal returned across the `SimBackend` boundary (P13).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", tag = "error")]
pub enum SimBackendError {
    Io { message: String },
    Protocol { message: String },
    Rejected { code: String, message: String },
    Unsupported { message: String },
}

impl Display for SimBackendError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { message } => write!(f, "sim backend I/O error: {message}"),
            Self::Protocol { message } => write!(f, "sim backend protocol error: {message}"),
            Self::Rejected { code, message } => {
                write!(f, "sim backend rejected ({code}): {message}")
            }
            Self::Unsupported { message } => write!(f, "sim backend unsupported: {message}"),
        }
    }
}

impl std::error::Error for SimBackendError {}

/// Synchronous deterministic backend simulator seam (LLP 1203 D5).
///
/// Exact3's explorer owns virtual time, multi-replica scheduling, and network
/// partitions/drops/reordering; the backend answers each routed request under
/// the strictly frozen virtual clock set by `set_clock`.
pub trait SimBackend {
    fn provenance(&self) -> Result<ExternalSimProvenance, SimBackendError>;
    fn reset(&mut self, seed: u64, clock_ms: u64) -> Result<(), SimBackendError>;
    fn set_clock(&mut self, clock_ms: u64) -> Result<(), SimBackendError>;
    fn handle_request(
        &mut self,
        replica: EndpointId,
        request: SimHttpRequest,
    ) -> Result<SimHttpResponse, SimBackendError>;
    fn inject_fault(&mut self, fault: BackendFaultKind) -> Result<(), SimBackendError>;
    fn snapshot(&mut self) -> Result<Option<SnapshotId>, SimBackendError>;
    fn restore(&mut self, id: SnapshotId) -> Result<(), SimBackendError>;
}

/// One JSON-lines wire request sent from exact3 to an external simulator process.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", tag = "op")]
pub enum SimBackendRequest {
    Provenance,
    Reset {
        seed: u64,
        clock_ms: u64,
    },
    SetClock {
        clock_ms: u64,
    },
    HandleRequest {
        replica: EndpointId,
        request: SimHttpRequest,
    },
    InjectFault {
        fault: BackendFaultKind,
    },
    Snapshot,
    Restore {
        id: SnapshotId,
    },
}

/// One JSON-lines wire reply returned by an external simulator process.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case", tag = "kind")]
pub enum SimBackendReply {
    Ok,
    Provenance { provenance: ExternalSimProvenance },
    Response { response: SimHttpResponse },
    Snapshot { id: Option<SnapshotId> },
    Error { error: SimBackendError },
}

/// Dispatches one wire request against any `SimBackend` implementation.
pub fn dispatch_wire_request<B: SimBackend + ?Sized>(
    backend: &mut B,
    request: SimBackendRequest,
) -> SimBackendReply {
    match request {
        SimBackendRequest::Provenance => match backend.provenance() {
            Ok(provenance) => SimBackendReply::Provenance { provenance },
            Err(error) => SimBackendReply::Error { error },
        },
        SimBackendRequest::Reset { seed, clock_ms } => match backend.reset(seed, clock_ms) {
            Ok(()) => SimBackendReply::Ok,
            Err(error) => SimBackendReply::Error { error },
        },
        SimBackendRequest::SetClock { clock_ms } => match backend.set_clock(clock_ms) {
            Ok(()) => SimBackendReply::Ok,
            Err(error) => SimBackendReply::Error { error },
        },
        SimBackendRequest::HandleRequest { replica, request } => {
            match backend.handle_request(replica, request) {
                Ok(response) => SimBackendReply::Response { response },
                Err(error) => SimBackendReply::Error { error },
            }
        }
        SimBackendRequest::InjectFault { fault } => match backend.inject_fault(fault) {
            Ok(()) => SimBackendReply::Ok,
            Err(error) => SimBackendReply::Error { error },
        },
        SimBackendRequest::Snapshot => match backend.snapshot() {
            Ok(id) => SimBackendReply::Snapshot { id },
            Err(error) => SimBackendReply::Error { error },
        },
        SimBackendRequest::Restore { id } => match backend.restore(id) {
            Ok(()) => SimBackendReply::Ok,
            Err(error) => SimBackendReply::Error { error },
        },
    }
}

/// Serves newline-delimited JSON requests until EOF on `reader`.
pub fn serve_jsonl_loop<B: SimBackend + ?Sized, R: BufRead, W: Write>(
    backend: &mut B,
    mut reader: R,
    mut writer: W,
) -> Result<(), SimBackendError> {
    let mut line = String::new();
    loop {
        line.clear();
        let read = reader
            .read_line(&mut line)
            .map_err(|e| SimBackendError::Io {
                message: e.to_string(),
            })?;
        if read == 0 {
            return Ok(());
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<SimBackendRequest>(trimmed) {
            Ok(req) => dispatch_wire_request(backend, req),
            Err(e) => SimBackendReply::Error {
                error: SimBackendError::Protocol {
                    message: format!("invalid request JSON: {e}"),
                },
            },
        };
        let encoded = serde_json::to_string(&reply).map_err(|e| SimBackendError::Protocol {
            message: format!("failed to encode reply: {e}"),
        })?;
        writeln!(writer, "{encoded}").map_err(|e| SimBackendError::Io {
            message: e.to_string(),
        })?;
        writer.flush().map_err(|e| SimBackendError::Io {
            message: e.to_string(),
        })?;
    }
}

/// Client driving a `SimBackend` over newline-delimited JSON streams.
pub struct JsonLinesSimBackend<R: BufRead, W: Write> {
    reader: R,
    writer: W,
    line: String,
}

impl<R: BufRead, W: Write> JsonLinesSimBackend<R, W> {
    pub fn new(reader: R, writer: W) -> Self {
        Self {
            reader,
            writer,
            line: String::new(),
        }
    }

    fn exchange(&mut self, req: &SimBackendRequest) -> Result<SimBackendReply, SimBackendError> {
        let encoded = serde_json::to_string(req).map_err(|e| SimBackendError::Protocol {
            message: format!("failed to encode request: {e}"),
        })?;
        writeln!(self.writer, "{encoded}").map_err(|e| SimBackendError::Io {
            message: e.to_string(),
        })?;
        self.writer.flush().map_err(|e| SimBackendError::Io {
            message: e.to_string(),
        })?;
        self.line.clear();
        let read = self
            .reader
            .read_line(&mut self.line)
            .map_err(|e| SimBackendError::Io {
                message: e.to_string(),
            })?;
        if read == 0 {
            return Err(SimBackendError::Protocol {
                message: "external simulator closed stdout before replying".into(),
            });
        }
        serde_json::from_str::<SimBackendReply>(self.line.trim()).map_err(|e| {
            SimBackendError::Protocol {
                message: format!("invalid reply JSON: {e}"),
            }
        })
    }
}

impl<R: BufRead, W: Write> SimBackend for JsonLinesSimBackend<R, W> {
    fn provenance(&self) -> Result<ExternalSimProvenance, SimBackendError> {
        Err(SimBackendError::Unsupported {
            message: "use provenance_query(&mut self) or ProcessSimBackend::provenance".into(),
        })
    }

    fn reset(&mut self, seed: u64, clock_ms: u64) -> Result<(), SimBackendError> {
        match self.exchange(&SimBackendRequest::Reset { seed, clock_ms })? {
            SimBackendReply::Ok => Ok(()),
            SimBackendReply::Error { error } => Err(error),
            other => Err(unexpected_reply("ok", &other)),
        }
    }

    fn set_clock(&mut self, clock_ms: u64) -> Result<(), SimBackendError> {
        match self.exchange(&SimBackendRequest::SetClock { clock_ms })? {
            SimBackendReply::Ok => Ok(()),
            SimBackendReply::Error { error } => Err(error),
            other => Err(unexpected_reply("ok", &other)),
        }
    }

    fn handle_request(
        &mut self,
        replica: EndpointId,
        request: SimHttpRequest,
    ) -> Result<SimHttpResponse, SimBackendError> {
        match self.exchange(&SimBackendRequest::HandleRequest { replica, request })? {
            SimBackendReply::Response { response } => Ok(response),
            SimBackendReply::Error { error } => Err(error),
            other => Err(unexpected_reply("response", &other)),
        }
    }

    fn inject_fault(&mut self, fault: BackendFaultKind) -> Result<(), SimBackendError> {
        match self.exchange(&SimBackendRequest::InjectFault { fault })? {
            SimBackendReply::Ok => Ok(()),
            SimBackendReply::Error { error } => Err(error),
            other => Err(unexpected_reply("ok", &other)),
        }
    }

    fn snapshot(&mut self) -> Result<Option<SnapshotId>, SimBackendError> {
        match self.exchange(&SimBackendRequest::Snapshot)? {
            SimBackendReply::Snapshot { id } => Ok(id),
            SimBackendReply::Error { error } => Err(error),
            other => Err(unexpected_reply("snapshot", &other)),
        }
    }

    fn restore(&mut self, id: SnapshotId) -> Result<(), SimBackendError> {
        match self.exchange(&SimBackendRequest::Restore { id })? {
            SimBackendReply::Ok => Ok(()),
            SimBackendReply::Error { error } => Err(error),
            other => Err(unexpected_reply("ok", &other)),
        }
    }
}

impl<R: BufRead, W: Write> JsonLinesSimBackend<R, W> {
    /// Queries provenance once over the wire (cached by `ProcessSimBackend::spawn`).
    pub fn provenance_query(&mut self) -> Result<ExternalSimProvenance, SimBackendError> {
        match self.exchange(&SimBackendRequest::Provenance)? {
            SimBackendReply::Provenance { provenance } => Ok(provenance),
            SimBackendReply::Error { error } => Err(error),
            other => Err(unexpected_reply("provenance", &other)),
        }
    }
}

/// Child-process `SimBackend` speaking the JSON-lines wire protocol over stdio.
pub struct ProcessSimBackend {
    child: Child,
    wire: JsonLinesSimBackend<BufReader<ChildStdout>, ChildStdin>,
    cached_provenance: ExternalSimProvenance,
}

impl ProcessSimBackend {
    pub fn spawn<S, I, A>(program: S, args: I) -> Result<Self, SimBackendError>
    where
        S: AsRef<OsStr>,
        I: IntoIterator<Item = A>,
        A: AsRef<OsStr>,
    {
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| SimBackendError::Io {
                message: format!("failed to spawn external simulator: {e}"),
            })?;
        let stdin = child.stdin.take().ok_or_else(|| SimBackendError::Io {
            message: "external simulator stdin unavailable".into(),
        })?;
        let stdout = child.stdout.take().ok_or_else(|| SimBackendError::Io {
            message: "external simulator stdout unavailable".into(),
        })?;
        let mut wire = JsonLinesSimBackend::new(BufReader::new(stdout), stdin);
        let cached_provenance = match wire.provenance_query() {
            Ok(p) => p,
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e);
            }
        };
        Ok(Self {
            child,
            wire,
            cached_provenance,
        })
    }
}

impl Drop for ProcessSimBackend {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl SimBackend for ProcessSimBackend {
    fn provenance(&self) -> Result<ExternalSimProvenance, SimBackendError> {
        Ok(self.cached_provenance.clone())
    }

    fn reset(&mut self, seed: u64, clock_ms: u64) -> Result<(), SimBackendError> {
        self.wire.reset(seed, clock_ms)
    }

    fn set_clock(&mut self, clock_ms: u64) -> Result<(), SimBackendError> {
        self.wire.set_clock(clock_ms)
    }

    fn handle_request(
        &mut self,
        replica: EndpointId,
        request: SimHttpRequest,
    ) -> Result<SimHttpResponse, SimBackendError> {
        self.wire.handle_request(replica, request)
    }

    fn inject_fault(&mut self, fault: BackendFaultKind) -> Result<(), SimBackendError> {
        self.wire.inject_fault(fault)
    }

    fn snapshot(&mut self) -> Result<Option<SnapshotId>, SimBackendError> {
        self.wire.snapshot()
    }

    fn restore(&mut self, id: SnapshotId) -> Result<(), SimBackendError> {
        self.wire.restore(id)
    }
}

fn unexpected_reply(expected: &str, got: &SimBackendReply) -> SimBackendError {
    SimBackendError::Protocol {
        message: format!("expected `{expected}` reply, got {got:?}"),
    }
}
