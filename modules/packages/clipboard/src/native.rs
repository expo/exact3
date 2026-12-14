//! Session-scoped native host adapter for `@exact/clipboard`
//! (LLP 1172.008 E2/E3/E7/E12, LLP 1209.003 D1).
//!
//! Every operation is admitted by `ModuleDoor` (grants, user activation, foreground,
//! a destroyed session) and runs only once the door grants its lease; a call queued
//! behind a held pasteboard lease waits, and runs when a completion wakes it.
#![forbid(unsafe_code)]

use crate::{
    sanitize_html, sanitize_png, ClipboardItem, ClipboardTempTracker, SanitizeError,
    MAX_CLIPBOARD_BYTES, PACKAGE_ID,
};
use exact_module_door::lease::{Admission, HostCoordinatorRegistry, LeaseId};
use exact_module_door::{CallOrigin, DoorError, ModuleDoor};
use serde_json::{json, Value as Json};
use std::collections::{BTreeMap, VecDeque};
use std::fs::OpenOptions;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

/// A host call's outcome: its reply, or the request still pending in the door
/// (queued behind a held resource, or awaiting a host event).
#[derive(Clone, Debug, PartialEq)]
pub enum HostReply {
    Done(Json),
    Pending { request_id: u64 },
}

/// Thin host pasteboard edge injected into `ClipboardNativeHost`.
pub trait ClipboardEdge: Send {
    fn read_text(&self) -> Option<String>;
    fn write_text(&mut self, text: &str) -> Result<(), String>;
    fn write_html(&mut self, clean_html: &str) -> Result<(), String>;
    fn write_png_spill(&mut self, clean_png: &[u8], expires_at_ms: u64) -> Result<PathBuf, String>;
    /// Called with the staged image once the door accepts the write.
    fn spill_accepted(&mut self, _path: &Path) {}
    /// Unlinks a spill this edge wrote and stops tracking it.
    fn discard_spill(&mut self, path: &Path);
    fn sweep_expired_spills(&mut self, now_ms: u64) -> usize;
    fn destroy(&mut self) -> usize;
    fn is_destroyed(&self) -> bool;
}

/// Names tried before a spill write gives up on finding a free one.
const SPILL_NAME_ATTEMPTS: u32 = 16;

/// A tag no other session in this or another process shares: the process id and a
/// value from a freshly keyed hasher, which the standard library seeds from the OS.
fn unique_session_tag() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u32(std::process::id());
    format!("{}-{:016x}", std::process::id(), hasher.finish())
}

/// Session-scoped real host pasteboard + real filesystem temp-file spill tracker (zero global state, P12).
pub struct RealClipboardEdge {
    destroyed: bool,
    item: ClipboardItem,
    spill_dir: PathBuf,
    session_tag: String,
    next_spill_seq: u64,
    tracker: ClipboardTempTracker,
    /// Seed: open spill files truncating instead of `create_new` (tests only).
    #[cfg(test)]
    pub(crate) seed_overwrite_spills: bool,
}

impl RealClipboardEdge {
    pub fn new(spill_dir: PathBuf) -> Self {
        Self::with_session_tag(spill_dir, unique_session_tag())
    }

    pub(crate) fn with_session_tag(spill_dir: PathBuf, session_tag: String) -> Self {
        Self {
            destroyed: false,
            item: ClipboardItem::default(),
            spill_dir,
            session_tag,
            next_spill_seq: 0,
            tracker: ClipboardTempTracker::default(),
            #[cfg(test)]
            seed_overwrite_spills: false,
        }
    }

    pub fn spill_dir(&self) -> &Path {
        &self.spill_dir
    }

    pub fn last_html(&self) -> Option<&str> {
        self.item.html.as_deref()
    }

    pub fn spill_paths(&self) -> Vec<PathBuf> {
        self.tracker.paths()
    }

    fn open_new(&self, path: &Path) -> std::io::Result<std::fs::File> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(test)]
        if self.seed_overwrite_spills {
            options.create_new(false).create(true).truncate(true);
        }
        options.open(path)
    }
}

impl ClipboardEdge for RealClipboardEdge {
    fn read_text(&self) -> Option<String> {
        self.item.text.clone()
    }

    fn write_text(&mut self, text: &str) -> Result<(), String> {
        if self.destroyed {
            return Err("SESSION_DESTROYED".into());
        }
        self.item = ClipboardItem::text(text);
        Ok(())
    }

    fn write_html(&mut self, clean_html: &str) -> Result<(), String> {
        if self.destroyed {
            return Err("SESSION_DESTROYED".into());
        }
        self.item = ClipboardItem::html(clean_html);
        Ok(())
    }

    /// Writes a new spill file this session alone names; never opens an existing one.
    fn write_png_spill(&mut self, clean_png: &[u8], expires_at_ms: u64) -> Result<PathBuf, String> {
        if self.destroyed {
            return Err("SESSION_DESTROYED".into());
        }
        std::fs::create_dir_all(&self.spill_dir).map_err(|e| format!("spill dir: {e}"))?;
        for _ in 0..SPILL_NAME_ATTEMPTS {
            self.next_spill_seq += 1;
            let name = format!(
                "exact-clipboard-{}-{}.png",
                self.session_tag, self.next_spill_seq
            );
            let path = self.spill_dir.join(name);
            let mut file = match self.open_new(&path) {
                Ok(file) => file,
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(format!("spill open: {e}")),
            };
            if let Err(e) = file.write_all(clean_png).and_then(|()| file.sync_all()) {
                drop(file);
                let _ = std::fs::remove_file(&path);
                return Err(format!("spill write: {e}"));
            }
            self.tracker.track(path.clone(), expires_at_ms);
            return Ok(path);
        }
        Err(format!(
            "no free spill name after {SPILL_NAME_ATTEMPTS} attempts"
        ))
    }

    fn spill_accepted(&mut self, _path: &Path) {
        self.item = ClipboardItem::default();
    }

    fn discard_spill(&mut self, path: &Path) {
        self.tracker.discard(path);
    }

    fn sweep_expired_spills(&mut self, now_ms: u64) -> usize {
        self.tracker.sweep_expired(now_ms)
    }

    fn destroy(&mut self) -> usize {
        self.destroyed = true;
        self.item = ClipboardItem::default();
        self.tracker.destroy()
    }

    fn is_destroyed(&self) -> bool {
        self.destroyed
    }
}

/// An admitted operation with the arguments it runs with. A PNG's bytes are held here
/// once and passed to the door as a typed buffer (`ByteArgs`), never as JSON.
pub(crate) enum Op {
    ReadText,
    WriteText(String),
    WriteHtml(String),
    WritePng { png: Vec<u8>, expires_at_ms: u64 },
}

impl Op {
    fn name(&self) -> &'static str {
        match self {
            Op::ReadText => "readText",
            Op::WriteText(_) => "writeText",
            Op::WriteHtml(_) => "writeHtml",
            Op::WritePng { .. } => "writePng",
        }
    }

    pub(crate) fn args(&self) -> BTreeMap<String, Json> {
        match self {
            Op::ReadText => BTreeMap::new(),
            Op::WriteText(text) => BTreeMap::from([("text".into(), json!(text))]),
            Op::WriteHtml(html) => BTreeMap::from([("html".into(), json!(html))]),
            Op::WritePng { .. } => BTreeMap::new(),
        }
    }
}

/// A refusal after admission: its wire code and a message.
type Refusal = (String, String);

fn refusal(code: &str, message: impl Into<String>) -> Refusal {
    (code.into(), message.into())
}

/// Session-scoped native host for `@exact/clipboard` executing behind `ModuleDoor` (`Binding::Real`).
pub struct ClipboardNativeHost<E: ClipboardEdge = RealClipboardEdge> {
    edge: E,
    pub(crate) max_bytes: usize,
    deferred: BTreeMap<u64, Op>,
    resumed: Vec<(u64, Result<Json, DoorError>)>,
    unclaimed_wakes: Vec<(u64, LeaseId)>,
    /// Seed: keep a spill whose reply the door refused (tests only).
    #[cfg(test)]
    pub(crate) seed_keep_refused_spill: bool,
}

impl ClipboardNativeHost<RealClipboardEdge> {
    pub fn new_real(spill_dir: PathBuf) -> Self {
        Self::new(RealClipboardEdge::new(spill_dir))
    }
}

impl<E: ClipboardEdge> ClipboardNativeHost<E> {
    pub fn new(edge: E) -> Self {
        Self {
            edge,
            max_bytes: MAX_CLIPBOARD_BYTES,
            deferred: BTreeMap::new(),
            resumed: Vec::new(),
            unclaimed_wakes: Vec::new(),
            #[cfg(test)]
            seed_keep_refused_spill: false,
        }
    }

    pub fn edge(&self) -> &E {
        &self.edge
    }

    #[cfg(test)]
    pub(crate) fn edge_mut(&mut self) -> &mut E {
        &mut self.edge
    }

    pub fn is_destroyed(&self) -> bool {
        self.edge.is_destroyed()
    }

    /// Requests queued in the door that run when a completion wakes them.
    pub fn pending_count(&self) -> usize {
        self.deferred.len()
    }

    /// Replies of queued calls that a completion inside this host ran.
    pub fn take_resumed(&mut self) -> Vec<(u64, Result<Json, DoorError>)> {
        std::mem::take(&mut self.resumed)
    }

    /// Wakes a completion here granted to requests this host never queued.
    pub fn take_unclaimed_wakes(&mut self) -> Vec<(u64, LeaseId)> {
        std::mem::take(&mut self.unclaimed_wakes)
    }

    /// Reads plain text (`clipboard.read`, user activation, foreground).
    pub fn read_text(
        &mut self,
        door: &mut ModuleDoor,
        coords: &mut HostCoordinatorRegistry,
        owner: u64,
        user_activation: bool,
        foreground: bool,
    ) -> Result<HostReply, DoorError> {
        let origin = if user_activation {
            CallOrigin::UserGesture
        } else {
            CallOrigin::App
        };
        self.call(
            door,
            coords,
            owner,
            origin,
            user_activation,
            foreground,
            Op::ReadText,
        )
    }

    fn check_write_size(&self, kind: &str, bytes: usize) -> Result<(), DoorError> {
        if bytes > self.max_bytes {
            return Err(DoorError::Custom {
                code: "PAYLOAD_TOO_LARGE".into(),
                message: format!("clipboard {kind} exceeds {} byte cap", self.max_bytes),
            });
        }
        Ok(())
    }

    /// Writes plain text, enforcing the 64 MiB payload cap.
    pub fn write_text(
        &mut self,
        door: &mut ModuleDoor,
        coords: &mut HostCoordinatorRegistry,
        owner: u64,
        foreground: bool,
        text: &str,
    ) -> Result<HostReply, DoorError> {
        self.check_write_size("text", text.len())?;
        let op = Op::WriteText(text.into());
        self.call(door, coords, owner, CallOrigin::App, false, foreground, op)
    }

    /// Sanitizes and writes HTML, answering the sanitized markup.
    pub fn write_html(
        &mut self,
        door: &mut ModuleDoor,
        coords: &mut HostCoordinatorRegistry,
        owner: u64,
        foreground: bool,
        raw_html: &str,
    ) -> Result<HostReply, DoorError> {
        self.check_write_size("HTML", raw_html.len())?;
        let op = Op::WriteHtml(raw_html.into());
        self.call(door, coords, owner, CallOrigin::App, false, foreground, op)
    }

    /// `writePng`: sanitizes a PNG/APNG and writes it to a session spill file, unlinked
    /// at `expires_at_ms` or `destroy()`. A payload over the cap is refused on its length,
    /// before it is copied or the door sees it; an owned buffer is moved, not copied, into
    /// the call, and a borrowed one is copied once, only after the length check.
    #[allow(clippy::too_many_arguments)]
    pub fn write_sanitized_png_spill<P: AsRef<[u8]> + Into<Vec<u8>>>(
        &mut self,
        door: &mut ModuleDoor,
        coords: &mut HostCoordinatorRegistry,
        owner: u64,
        foreground: bool,
        raw_png: P,
        expires_at_ms: u64,
    ) -> Result<HostReply, DoorError> {
        self.check_write_size("PNG", raw_png.as_ref().len())?;
        let op = Op::WritePng {
            png: raw_png.into(),
            expires_at_ms,
        };
        self.call(door, coords, owner, CallOrigin::App, false, foreground, op)
    }

    #[allow(clippy::too_many_arguments)]
    fn call(
        &mut self,
        door: &mut ModuleDoor,
        coords: &mut HostCoordinatorRegistry,
        owner: u64,
        origin: CallOrigin,
        user_activation: bool,
        foreground: bool,
        op: Op,
    ) -> Result<HostReply, DoorError> {
        let png = match &op {
            Op::WritePng { png, .. } => Some([("png", png.as_slice())]),
            _ => None,
        };
        let (ctx, admission) = door.admit_call_with_bytes(
            coords,
            PACKAGE_ID,
            op.name(),
            &op.args(),
            png.as_ref().map_or(&[], |png| png),
            owner,
            origin,
            user_activation,
            foreground,
        )?;
        match admission {
            Admission::Acquired(_) | Admission::Inherited(_) => {
                let (result, woken) = self.execute(door, coords, ctx.request_id, op);
                let resumed = self.resume(door, coords, woken);
                self.resumed.extend(resumed);
                result.map(HostReply::Done)
            }
            Admission::Queued(_) => {
                self.deferred.insert(ctx.request_id, op);
                Ok(HostReply::Pending {
                    request_id: ctx.request_id,
                })
            }
        }
    }

    /// Runs the queued calls `woken` names (as `deliver_reply` returns them), and any
    /// their completions wake in turn, answering each reply.
    pub fn resume(
        &mut self,
        door: &mut ModuleDoor,
        coords: &mut HostCoordinatorRegistry,
        woken: Vec<(u64, LeaseId)>,
    ) -> Vec<(u64, Result<Json, DoorError>)> {
        let mut queue: VecDeque<(u64, LeaseId)> = woken.into();
        let mut results = Vec::new();
        while let Some((request_id, lease)) = queue.pop_front() {
            let Some(call) = door.pending_call(request_id) else {
                self.deferred.remove(&request_id);
                continue;
            };
            if call.lease != Some(lease) {
                continue;
            }
            let Some(op) = self.deferred.remove(&request_id) else {
                self.unclaimed_wakes.push((request_id, lease));
                continue;
            };
            if call.context.generation != door.generation {
                queue.extend(door.cancel_call(coords, request_id));
                results.push((request_id, Err(DoorError::Cancelled { request_id })));
                continue;
            }
            let (result, more) = self.execute(door, coords, request_id, op);
            queue.extend(more);
            results.push((request_id, result));
        }
        results
    }

    /// Performs a call holding its lease and delivers the reply, answering what it woke.
    /// A spill the call wrote is kept only once the door accepts the reply.
    fn execute(
        &mut self,
        door: &mut ModuleDoor,
        coords: &mut HostCoordinatorRegistry,
        request_id: u64,
        op: Op,
    ) -> (Result<Json, DoorError>, Vec<(u64, LeaseId)>) {
        let (outcome, spill) = self.perform(op);
        let wire = outcome.clone().map_err(|(code, _)| code);
        match door.deliver_reply_waking(coords, request_id, &wire) {
            (Ok(()), woken) => {
                if let Some(path) = spill {
                    self.edge.spill_accepted(&path);
                }
                let result = outcome.map_err(|(code, message)| DoorError::Custom { code, message });
                (result, woken)
            }
            (Err(e), woken) => {
                #[cfg(test)]
                let spill = spill.filter(|_| !self.seed_keep_refused_spill);
                if let Some(path) = spill {
                    self.edge.discard_spill(&path);
                }
                (Err(e), woken)
            }
        }
    }

    /// The call's outcome, and the spill file it wrote, if any.
    fn perform(&mut self, op: Op) -> (Result<Json, Refusal>, Option<PathBuf>) {
        let max = self.max_bytes;
        let too_large = |what: &str| {
            refusal(
                "PAYLOAD_TOO_LARGE",
                format!("{what} exceeds {max} byte cap"),
            )
        };
        let mut spill = None;
        let result = match op {
            Op::ReadText => match self.edge.read_text() {
                Some(text) if text.len() > max => Err(too_large("clipboard text")),
                text => Ok(json!({ "text": text })),
            },
            Op::WriteText(text) => self
                .edge
                .write_text(&text)
                .map(|()| Json::Null)
                .map_err(|code| refusal(&code, "clipboard writeText failed")),
            Op::WriteHtml(raw) => match sanitize_html(&raw) {
                Ok(clean) => self
                    .edge
                    .write_html(&clean)
                    .map(|()| json!(clean))
                    .map_err(|code| refusal(&code, "clipboard writeHtml failed")),
                Err(SanitizeError::PayloadTooLarge { .. }) => Err(too_large("clipboard HTML")),
                Err(other) => Err(refusal("SANITIZE_FAILED", other.code())),
            },
            Op::WritePng { png, expires_at_ms } => match sanitize_png(&png) {
                Ok(clean) => match self.edge.write_png_spill(&clean, expires_at_ms) {
                    Ok(path) => {
                        spill = Some(path);
                        Ok(Json::Null)
                    }
                    Err(message) => Err(refusal("SPILL_FAILED", message)),
                },
                Err(SanitizeError::PayloadTooLarge { .. }) => Err(too_large("clipboard PNG")),
                Err(other) => Err(refusal("INVALID_PNG", other.code())),
            },
        };
        (result, spill)
    }

    pub fn sweep_expired_spills(&mut self, now_ms: u64) -> usize {
        self.edge.sweep_expired_spills(now_ms)
    }

    /// Unlinks every session spill file, drops queued calls, and destroys the door.
    pub fn destroy(
        &mut self,
        door: &mut ModuleDoor,
        coords: &mut HostCoordinatorRegistry,
    ) -> usize {
        self.deferred.clear();
        self.resumed.clear();
        self.unclaimed_wakes.clear();
        let removed = self.edge.destroy();
        door.destroy(coords);
        removed
    }

    /// Runs the canonical `@exact/clipboard` scenario for L0/L1/Real door-alphabet trace parity (E12).
    pub fn run_canonical_scenario(
        &mut self,
        door: &mut ModuleDoor,
        coords: &mut HostCoordinatorRegistry,
    ) -> Result<(Json, Json), DoorError> {
        fn done(reply: HostReply) -> Result<Json, DoorError> {
            match reply {
                HostReply::Done(value) => Ok(value),
                HostReply::Pending { request_id } => Err(DoorError::Custom {
                    code: "PENDING".into(),
                    message: format!("request {request_id} is queued in an uncontended scenario"),
                }),
            }
        }
        done(self.write_text(door, coords, 1, true, "hello exact")?)?;
        let text = done(self.read_text(door, coords, 1, true, true)?)?;
        let html = done(self.write_html(
            door,
            coords,
            1,
            true,
            "<p onclick=\"x()\">Safe<script>evil()</script></p>",
        )?)?;
        self.destroy(door, coords);
        Ok((text, html))
    }
}
