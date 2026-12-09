//! Portable non-blocking framed Unix `socketpair` transport (`LLP 1211.003` D1, §3).

use crate::reload::{ReloadDiagnostic, ReloadPhase};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::net::UnixStream;

pub const MAX_FRAME_BYTES: usize = 32 * 1024 * 1024;

#[derive(Clone, Debug)]
pub enum ControlMsg {
    Hello {
        pid: u32,
        profile: String,
        mode: String,
        auto_reload: bool,
    },
    Status {
        phase: ReloadPhase,
        pending_contract: bool,
        pending_ts: bool,
        diagnostics: Vec<ReloadDiagnostic>,
    },
    ReloadBundle {
        seq: u64,
        required_profile: String,
        plan_bytes: Option<Vec<u8>>,
        ibc_bytes: Option<Vec<u8>>,
    },
    DtsUpdated {
        path: String,
    },
    ReloadAck {
        seq: u64,
        ok: bool,
        generation: u64,
        rolled_back: bool,
        reset_slots: Vec<String>,
        route_reset: bool,
        duration_ms: u32,
        diagnostics: Vec<ReloadDiagnostic>,
    },
    RequestReload {
        req_id: u64,
    },
    SetAutoReload {
        enabled: bool,
    },
    RequestRollback {
        req_id: u64,
    },
    KernelOverride {
        seq: u64,
        name: String,
        ibc_bytes: Vec<u8>,
    },
    ClearKernelOverride {
        seq: u64,
        name: String,
    },
    KernelStatus {
        name: String,
        diagnostics: Vec<ReloadDiagnostic>,
    },
}

#[derive(Serialize, Deserialize)]
struct WireDiag {
    file: Option<String>,
    line: Option<u32>,
    column: Option<u32>,
    id: String,
    message: String,
    fix: Option<String>,
}

impl From<&ReloadDiagnostic> for WireDiag {
    fn from(d: &ReloadDiagnostic) -> Self {
        Self {
            file: d.file.clone(),
            line: d.line,
            column: d.column,
            id: d.id.clone(),
            message: d.message.clone(),
            fix: d.fix.clone(),
        }
    }
}

impl From<WireDiag> for ReloadDiagnostic {
    fn from(d: WireDiag) -> Self {
        Self {
            file: d.file,
            line: d.line,
            column: d.column,
            id: d.id,
            message: d.message,
            fix: d.fix,
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum WireHeader {
    Hello {
        pid: u32,
        profile: String,
        mode: String,
        auto_reload: bool,
    },
    Status {
        phase: String,
        pending_contract: bool,
        pending_ts: bool,
        diagnostics: Vec<WireDiag>,
    },
    Bundle {
        seq: u64,
        required_profile: String,
        plan_len: usize,
        ibc_len: usize,
    },
    Dts {
        path: String,
    },
    Ack {
        seq: u64,
        ok: bool,
        generation: u64,
        rolled_back: bool,
        reset_slots: Vec<String>,
        route_reset: bool,
        duration_ms: u32,
        diagnostics: Vec<WireDiag>,
    },
    ReqReload {
        req_id: u64,
    },
    SetAuto {
        enabled: bool,
    },
    ReqRollback {
        req_id: u64,
    },
    KernelOverride {
        seq: u64,
        name: String,
        ibc_len: usize,
    },
    ClearKernelOverride {
        seq: u64,
        name: String,
    },
    KernelStatus {
        name: String,
        diagnostics: Vec<WireDiag>,
    },
}

pub fn encode_msg(msg: &ControlMsg) -> Vec<u8> {
    let (header, p_bytes, i_bytes): (WireHeader, &[u8], &[u8]) = match msg {
        ControlMsg::Hello {
            pid,
            profile,
            mode,
            auto_reload,
        } => (
            WireHeader::Hello {
                pid: *pid,
                profile: profile.clone(),
                mode: mode.clone(),
                auto_reload: *auto_reload,
            },
            &[],
            &[],
        ),
        ControlMsg::Status {
            phase,
            pending_contract,
            pending_ts,
            diagnostics,
        } => (
            WireHeader::Status {
                phase: phase.as_str().to_string(),
                pending_contract: *pending_contract,
                pending_ts: *pending_ts,
                diagnostics: diagnostics.iter().map(WireDiag::from).collect(),
            },
            &[],
            &[],
        ),
        ControlMsg::ReloadBundle {
            seq,
            required_profile,
            plan_bytes,
            ibc_bytes,
        } => {
            let pb = plan_bytes.as_deref().unwrap_or(&[]);
            let ib = ibc_bytes.as_deref().unwrap_or(&[]);
            (
                WireHeader::Bundle {
                    seq: *seq,
                    required_profile: required_profile.clone(),
                    plan_len: pb.len(),
                    ibc_len: ib.len(),
                },
                pb,
                ib,
            )
        }
        ControlMsg::DtsUpdated { path } => (WireHeader::Dts { path: path.clone() }, &[], &[]),
        ControlMsg::ReloadAck {
            seq,
            ok,
            generation,
            rolled_back,
            reset_slots,
            route_reset,
            duration_ms,
            diagnostics,
        } => (
            WireHeader::Ack {
                seq: *seq,
                ok: *ok,
                generation: *generation,
                rolled_back: *rolled_back,
                reset_slots: reset_slots.clone(),
                route_reset: *route_reset,
                duration_ms: *duration_ms,
                diagnostics: diagnostics.iter().map(WireDiag::from).collect(),
            },
            &[],
            &[],
        ),
        ControlMsg::RequestReload { req_id } => {
            (WireHeader::ReqReload { req_id: *req_id }, &[], &[])
        }
        ControlMsg::SetAutoReload { enabled } => {
            (WireHeader::SetAuto { enabled: *enabled }, &[], &[])
        }
        ControlMsg::RequestRollback { req_id } => {
            (WireHeader::ReqRollback { req_id: *req_id }, &[], &[])
        }
        ControlMsg::KernelOverride {
            seq,
            name,
            ibc_bytes,
        } => (
            WireHeader::KernelOverride {
                seq: *seq,
                name: name.clone(),
                ibc_len: ibc_bytes.len(),
            },
            &[],
            ibc_bytes.as_slice(),
        ),
        ControlMsg::ClearKernelOverride { seq, name } => (
            WireHeader::ClearKernelOverride {
                seq: *seq,
                name: name.clone(),
            },
            &[],
            &[],
        ),
        ControlMsg::KernelStatus { name, diagnostics } => (
            WireHeader::KernelStatus {
                name: name.clone(),
                diagnostics: diagnostics.iter().map(WireDiag::from).collect(),
            },
            &[],
            &[],
        ),
    };
    let hdr_bytes = serde_json::to_vec(&header).unwrap_or_default();
    let total = 4 + hdr_bytes.len() + p_bytes.len() + i_bytes.len();
    let mut out = Vec::with_capacity(4 + total);
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(hdr_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&hdr_bytes);
    out.extend_from_slice(p_bytes);
    out.extend_from_slice(i_bytes);
    out
}

pub fn decode_frame(body: &[u8]) -> Result<ControlMsg, String> {
    if body.len() < 4 {
        return Err("truncated control frame".into());
    }
    let hdr_len = u32::from_le_bytes([body[0], body[1], body[2], body[3]]) as usize;
    if 4 + hdr_len > body.len() {
        return Err("control frame header exceeds body".into());
    }
    let header: WireHeader = serde_json::from_slice(&body[4..4 + hdr_len])
        .map_err(|e| format!("invalid control JSON: {e}"))?;
    let rest = &body[4 + hdr_len..];
    Ok(match header {
        WireHeader::Hello {
            pid,
            profile,
            mode,
            auto_reload,
        } => ControlMsg::Hello {
            pid,
            profile,
            mode,
            auto_reload,
        },
        WireHeader::Status {
            phase,
            pending_contract,
            pending_ts,
            diagnostics,
        } => ControlMsg::Status {
            phase: ReloadPhase::parse(&phase),
            pending_contract,
            pending_ts,
            diagnostics: diagnostics.into_iter().map(Into::into).collect(),
        },
        WireHeader::Bundle {
            seq,
            required_profile,
            plan_len,
            ibc_len,
        } => {
            if plan_len + ibc_len > rest.len() {
                return Err("bundle payload truncated".into());
            }
            ControlMsg::ReloadBundle {
                seq,
                required_profile,
                plan_bytes: (plan_len > 0).then(|| rest[..plan_len].to_vec()),
                ibc_bytes: (ibc_len > 0).then(|| rest[plan_len..plan_len + ibc_len].to_vec()),
            }
        }
        WireHeader::Dts { path } => ControlMsg::DtsUpdated { path },
        WireHeader::Ack {
            seq,
            ok,
            generation,
            rolled_back,
            reset_slots,
            route_reset,
            duration_ms,
            diagnostics,
        } => ControlMsg::ReloadAck {
            seq,
            ok,
            generation,
            rolled_back,
            reset_slots,
            route_reset,
            duration_ms,
            diagnostics: diagnostics.into_iter().map(Into::into).collect(),
        },
        WireHeader::ReqReload { req_id } => ControlMsg::RequestReload { req_id },
        WireHeader::SetAuto { enabled } => ControlMsg::SetAutoReload { enabled },
        WireHeader::ReqRollback { req_id } => ControlMsg::RequestRollback { req_id },
        WireHeader::KernelOverride { seq, name, ibc_len } => {
            if ibc_len > rest.len() {
                return Err("kernel override payload truncated".into());
            }
            ControlMsg::KernelOverride {
                seq,
                name,
                ibc_bytes: rest[..ibc_len].to_vec(),
            }
        }
        WireHeader::ClearKernelOverride { seq, name } => {
            ControlMsg::ClearKernelOverride { seq, name }
        }
        WireHeader::KernelStatus { name, diagnostics } => ControlMsg::KernelStatus {
            name,
            diagnostics: diagnostics.into_iter().map(Into::into).collect(),
        },
    })
}

/// Ignore `SIGPIPE` process-wide so a closed control peer never kills a raw-mode TUI.
pub fn ignore_sigpipe() {
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }
}

fn configure_socket(fd: RawFd) -> io::Result<()> {
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFD);
        if flags < 0 {
            return Err(io::Error::last_os_error());
        }
        if libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) < 0 {
            return Err(io::Error::last_os_error());
        }
        #[cfg(target_os = "macos")]
        {
            let one: libc::c_int = 1;
            let _ = libc::setsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_NOSIGPIPE,
                (&one as *const libc::c_int).cast(),
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            );
        }
        let buf_sz: libc::c_int = 256 * 1024;
        for opt in [libc::SO_SNDBUF, libc::SO_RCVBUF] {
            let _ = libc::setsockopt(
                fd,
                libc::SOL_SOCKET,
                opt,
                (&buf_sz as *const libc::c_int).cast(),
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            );
        }
    }
    Ok(())
}

/// Non-blocking framed Unix stream with incremental read/write buffers (never deadlocks
/// on macOS's 8 KiB default `SO_SNDBUF`).
pub struct ReloadSocket {
    stream: UnixStream,
    read_buf: Vec<u8>,
    write_q: VecDeque<u8>,
    closed: bool,
}

impl ReloadSocket {
    pub fn from_stream(stream: UnixStream) -> io::Result<Self> {
        ignore_sigpipe();
        configure_socket(stream.as_raw_fd())?;
        stream.set_nonblocking(true)?;
        Ok(Self {
            stream,
            read_buf: Vec::new(),
            write_q: VecDeque::new(),
            closed: false,
        })
    }

    /// Adopt an inherited `--reload-fd` after validating `fd > 2` and `SO_TYPE == SOCK_STREAM`.
    pub fn from_inherited_fd(fd: RawFd) -> io::Result<Self> {
        if fd <= 2 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("refusing invalid reload fd {fd} (must be > 2)"),
            ));
        }
        let mut sock_type: libc::c_int = 0;
        let mut len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
        let rc = unsafe {
            libc::getsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_TYPE,
                (&mut sock_type as *mut libc::c_int).cast(),
                &mut len,
            )
        };
        if rc != 0 || sock_type != libc::SOCK_STREAM {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("fd {fd} is not a SOCK_STREAM socket"),
            ));
        }
        let stream = unsafe { UnixStream::from_raw_fd(fd) };
        Self::from_stream(stream)
    }

    pub fn raw_fd(&self) -> RawFd {
        self.stream.as_raw_fd()
    }

    pub fn is_closed(&self) -> bool {
        self.closed
    }

    pub fn has_pending_write(&self) -> bool {
        !self.write_q.is_empty() && !self.closed
    }

    pub fn send(&mut self, msg: &ControlMsg) {
        if self.closed {
            return;
        }
        self.write_q.extend(encode_msg(msg));
        let _ = self.flush_writes();
    }

    pub fn flush_writes(&mut self) -> io::Result<()> {
        while !self.write_q.is_empty() && !self.closed {
            let (head, _) = self.write_q.as_slices();
            if head.is_empty() {
                self.write_q.make_contiguous();
                continue;
            }
            match self.stream.write(head) {
                Ok(0) => {
                    self.closed = true;
                    break;
                }
                Ok(n) => {
                    self.write_q.drain(..n);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => {
                    self.closed = true;
                    break;
                }
            }
        }
        Ok(())
    }

    pub fn poll_read(&mut self) -> Vec<ControlMsg> {
        let mut tmp = [0u8; 16384];
        loop {
            if self.closed {
                break;
            }
            match self.stream.read(&mut tmp) {
                Ok(0) => {
                    self.closed = true;
                    break;
                }
                Ok(n) => self.read_buf.extend_from_slice(&tmp[..n]),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => {
                    self.closed = true;
                    break;
                }
            }
        }
        let mut out = Vec::new();
        while self.read_buf.len() >= 4 {
            let len = u32::from_le_bytes([
                self.read_buf[0],
                self.read_buf[1],
                self.read_buf[2],
                self.read_buf[3],
            ]) as usize;
            if len > MAX_FRAME_BYTES {
                self.closed = true;
                self.read_buf.clear();
                break;
            }
            if self.read_buf.len() < 4 + len {
                break;
            }
            let frame = self.read_buf[4..4 + len].to_vec();
            self.read_buf.drain(..4 + len);
            if let Ok(msg) = decode_frame(&frame) {
                out.push(msg);
            }
        }
        out
    }
}
