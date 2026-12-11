//! Session-scoped Rust door/host runtime for `@exact/photos` (`picker` Beta slice,
//! LLP 1209.003 D1, LLP 1172.008.000 §3.5, LLP 1172.008 E2/E3/E7/E9/E12).
//!
//! Enforces MIME allowlists, per-item byte caps, selection-count caps, safe temp-file
//! handoff inside a session-owned staging directory, and deterministic `destroy()`
//! cleanup with zero process-wide mutable state (P12).

use crate::{validate_android_media_uri, MediaKind, PhotosError, PhotosSession, PACKAGE_ID};
use exact_module_door::lease::{Admission, HostCoordinatorRegistry, LeaseId, WaiterId};
use exact_module_door::{CallOrigin, DoorError, ModuleDoor};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value as Json};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Outcome of calling an operation through `ModuleDoor` without discarding queued admissions.
#[derive(Clone, Debug, PartialEq)]
pub enum DoorCallOutcome {
    /// The call ran. The second field holds the calls its release woke that other hosts
    /// queued on the same door; each goes to its own host's `drain_woken`.
    Settled(Json, Woken),
    Queued {
        request_id: u64,
        waiter: WaiterId,
    },
}

/// Calls the door granted a lease to, by request ID, in wake order.
pub type Woken = Vec<(u64, LeaseId)>;

/// Schema hard upper bound for `pickMedia` selection count.
pub const MAX_SCHEMA_SELECTION: usize = 64;
/// Default safe byte cap per picked attachment (50 MiB).
pub const DEFAULT_MAX_FILE_BYTES: u64 = 50 * 1024 * 1024;

pub const ALLOWED_IMAGE_MIMES: &[&str] = &[
    "image/jpeg",
    "image/png",
    "image/webp",
    "image/heic",
    "image/heif",
    "image/gif",
];

pub const ALLOWED_VIDEO_MIMES: &[&str] = &["video/mp4", "video/quicktime", "video/webm"];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PickPolicy {
    pub max_count: usize,
    pub max_bytes_per_item: u64,
    pub allow_images: bool,
    pub allow_videos: bool,
}

impl Default for PickPolicy {
    fn default() -> Self {
        Self {
            max_count: 16,
            max_bytes_per_item: DEFAULT_MAX_FILE_BYTES,
            allow_images: true,
            allow_videos: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PickedAttachment {
    pub id: String,
    pub kind: MediaKind,
    pub mime_type: String,
    pub byte_len: u64,
    pub staged_path: PathBuf,
}

/// Strictly validates MIME type and byte length against `policy` (refusing active
/// content such as `image/svg+xml`, HTML, zero-byte files, and oversized attachments).
pub fn validate_mime_and_size(
    mime: &str,
    byte_len: u64,
    policy: &PickPolicy,
) -> Result<MediaKind, PhotosError> {
    let norm = mime.trim().to_ascii_lowercase();
    let kind = if ALLOWED_IMAGE_MIMES.contains(&norm.as_str()) {
        if !policy.allow_images {
            return Err(PhotosError::UnsupportedMime(format!(
                "image MIME `{norm}` is disallowed by this picker policy"
            )));
        }
        MediaKind::Image
    } else if ALLOWED_VIDEO_MIMES.contains(&norm.as_str()) {
        if !policy.allow_videos {
            return Err(PhotosError::UnsupportedMime(format!(
                "video MIME `{norm}` is disallowed by this picker policy"
            )));
        }
        MediaKind::Video
    } else {
        return Err(PhotosError::UnsupportedMime(format!(
            "MIME `{norm}` is not an allowed raster image or video format"
        )));
    };
    if byte_len == 0 || byte_len > policy.max_bytes_per_item {
        return Err(PhotosError::FileTooLarge {
            bytes: byte_len,
            limit: policy.max_bytes_per_item,
        });
    }
    Ok(kind)
}

fn validate_asset_id(id: &str) -> Result<(), PhotosError> {
    if id.is_empty()
        || id.len() > 256
        || id.contains("..")
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err(PhotosError::InvalidAssetId(format!(
            "asset id `{id}` must be 1..=256 safe ASCII characters without traversal"
        )));
    }
    Ok(())
}

/// Session-scoped native photo picker host managing temp-file handoff and `ModuleDoor` calls.
pub struct NativePhotosHost {
    session_id: u64,
    generation: u64,
    staging_dir: PathBuf,
    policy: PickPolicy,
    session: PhotosSession,
    staged: Vec<PickedAttachment>,
    destroyed: bool,
    /// Session-scoped counter naming staged files so a repeated asset id never overwrites one.
    next_stage: u64,
    /// Calls the door queued behind a held resource, run once their lease is granted.
    queued: BTreeMap<u64, (String, BTreeMap<String, Json>)>,
    resumed: Vec<(u64, Result<Json, DoorError>)>,
}

impl NativePhotosHost {
    pub fn new(
        session_id: u64,
        generation: u64,
        staging_root: impl AsRef<Path>,
        mut policy: PickPolicy,
    ) -> Self {
        policy.max_count = policy.max_count.clamp(1, MAX_SCHEMA_SELECTION);
        let staging_dir = staging_root
            .as_ref()
            .join(format!("exact-photos-{session_id}-{generation}"));
        Self {
            session_id,
            generation,
            staging_dir,
            policy,
            session: PhotosSession::default(),
            staged: Vec::new(),
            destroyed: false,
            next_stage: 0,
            queued: BTreeMap::new(),
            resumed: Vec::new(),
        }
    }

    pub fn session_id(&self) -> u64 {
        self.session_id
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn is_destroyed(&self) -> bool {
        self.destroyed
    }

    pub fn staging_dir(&self) -> &Path {
        &self.staging_dir
    }

    pub fn staged_attachments(&self) -> &[PickedAttachment] {
        &self.staged
    }

    /// Validates an attachment's URI, MIME, size, and selection count cap, then writes
    /// a session-scoped temp file for safe handoff to the app.
    pub fn stage_picked_bytes(
        &mut self,
        request_id: u64,
        asset_id: &str,
        mime: &str,
        bytes: &[u8],
        android_uri: Option<&str>,
    ) -> Result<PickedAttachment, PhotosError> {
        if self.destroyed {
            return Err(PhotosError::Destroyed);
        }
        validate_asset_id(asset_id)?;
        if self.staged.len() >= self.policy.max_count {
            return Err(PhotosError::SelectionLimitExceeded {
                count: self.staged.len() + 1,
                limit: self.policy.max_count,
            });
        }
        self.session.begin_load(request_id, android_uri)?;
        let kind = match validate_mime_and_size(mime, bytes.len() as u64, &self.policy) {
            Ok(k) => k,
            Err(e) => {
                self.session.cancel_load(request_id);
                return Err(e);
            }
        };
        if let Some(uri) = android_uri {
            let uri_kind = validate_android_media_uri(uri)?;
            if uri_kind != kind && !uri.starts_with("content://media/picker/") {
                self.session.cancel_load(request_id);
                return Err(PhotosError::UnsupportedMime(
                    "Android MediaStore URI kind does not match MIME type".into(),
                ));
            }
        }
        if let Err(e) = fs::create_dir_all(&self.staging_dir) {
            self.session.cancel_load(request_id);
            return Err(PhotosError::Io(e.to_string()));
        }
        self.next_stage += 1;
        let staged_path = self
            .staging_dir
            .join(format!("{}-{asset_id}.bin", self.next_stage));
        if let Err(e) = fs::write(&staged_path, bytes) {
            self.session.cancel_load(request_id);
            return Err(PhotosError::Io(e.to_string()));
        }
        self.session.cancel_load(request_id);

        let attachment = PickedAttachment {
            id: asset_id.into(),
            kind,
            mime_type: mime.trim().to_ascii_lowercase(),
            byte_len: bytes.len() as u64,
            staged_path,
        };
        self.staged.push(attachment.clone());
        Ok(attachment)
    }

    /// Executes `pickMedia` through `ModuleDoor` under `Binding::Real`, preserving
    /// door-alphabet trace parity with `PhotosReducer` (LLP 1172.008 E12). Edge work runs
    /// on `Admission::Acquired(_) | Admission::Inherited(_)`; a queued call is kept and run
    /// once its lease is granted (`drain_woken`) or cancelled through the door.
    #[allow(clippy::too_many_arguments)]
    pub fn call_through_door(
        &mut self,
        door: &mut ModuleDoor,
        coords: &mut HostCoordinatorRegistry,
        operation: &str,
        args: BTreeMap<String, Json>,
        owner: u64,
        origin: CallOrigin,
        user_activation: bool,
        foreground: bool,
    ) -> Result<DoorCallOutcome, DoorError> {
        if self.destroyed {
            return Err(DoorError::SessionDestroyed {
                session_id: self.session_id,
            });
        }
        let (ctx, admission) = door.admit_call(
            coords,
            PACKAGE_ID,
            operation,
            &args,
            owner,
            origin,
            user_activation,
            foreground,
            false,
            None,
            None,
        )?;
        if let Admission::Queued(waiter) = admission {
            self.queued
                .insert(ctx.request_id, (operation.to_string(), args));
            return Ok(DoorCallOutcome::Queued {
                request_id: ctx.request_id,
                waiter,
            });
        }
        let outcome = self.run_operation(operation, &args);
        let woken = door.deliver_reply(coords, ctx.request_id, &settled_reply(&outcome))?;
        let elsewhere = self.drain_woken(door, coords, woken);
        outcome.map(|value| DoorCallOutcome::Settled(value, elsewhere))
    }

    fn run_operation(
        &mut self,
        operation: &str,
        _args: &BTreeMap<String, Json>,
    ) -> Result<Json, DoorError> {
        if self.destroyed {
            return Err(DoorError::SessionDestroyed {
                session_id: self.session_id,
            });
        }
        match operation {
            "pickMedia" => Ok(Json::Array(
                self.staged
                    .iter()
                    .map(|a| {
                        let kind = match a.kind {
                            MediaKind::Image => "image",
                            MediaKind::Video => "video",
                        };
                        json!({ "id": a.id, "kind": kind })
                    })
                    .collect(),
            )),
            "queryLibrary" => Err(DoorError::Custom {
                code: "OutOfBeta".into(),
                message: "queryLibrary belongs to the `library` slice, outside the `picker` \
                          Beta slice (LLP 1209.003 D1); use pickMedia"
                    .into(),
            }),
            other => Err(DoorError::Custom {
                code: "UnknownOperation".into(),
                message: format!("unsupported photos operation `{other}`"),
            }),
        }
    }

    /// Runs this host's queued calls whose leases the door has granted, in wake order.
    /// A call woken after `destroy()` is settled with an error so its lease is released.
    /// Returns the granted calls this host did not queue, for their own hosts to run;
    /// entries already settled or cancelled are dropped.
    pub fn drain_woken(
        &mut self,
        door: &mut ModuleDoor,
        coords: &mut HostCoordinatorRegistry,
        woken: Woken,
    ) -> Woken {
        let mut elsewhere = Vec::new();
        let mut pending: std::collections::VecDeque<(u64, LeaseId)> = woken.into();
        while let Some((request_id, lease)) = pending.pop_front() {
            let Some((operation, args)) = self.queued.remove(&request_id) else {
                if door.holds_grant(request_id, lease) {
                    elsewhere.push((request_id, lease));
                }
                continue;
            };
            let outcome = self.run_operation(&operation, &args);
            match door.deliver_reply(coords, request_id, &settled_reply(&outcome)) {
                Ok(next) => pending.extend(next),
                Err(err) => {
                    self.resumed.push((request_id, Err(err)));
                    continue;
                }
            }
            self.resumed.push((request_id, outcome));
        }
        elsewhere
    }

    /// Outcomes of queued calls run by `drain_woken`, oldest first.
    pub fn take_resumed(&mut self) -> Vec<(u64, Result<Json, DoorError>)> {
        std::mem::take(&mut self.resumed)
    }

    /// Withdraws a queued call: it never runs and leaves no waiter in the door. If the
    /// door had already granted it a lease, the release runs the queued calls it wakes
    /// here and returns those other hosts queued. `None` when this host did not queue it.
    pub fn cancel_queued(
        &mut self,
        door: &mut ModuleDoor,
        coords: &mut HostCoordinatorRegistry,
        request_id: u64,
    ) -> Option<Woken> {
        self.queued.remove(&request_id)?;
        let woken = door.cancel_call(coords, request_id);
        Some(self.drain_woken(door, coords, woken))
    }

    /// Cancels every queued call through the door, releasing any lease already granted to
    /// one, then tears the session down. Returns the calls those releases granted that
    /// other hosts queued, for their hosts to run.
    pub fn destroy_through_door(
        &mut self,
        door: &mut ModuleDoor,
        coords: &mut HostCoordinatorRegistry,
    ) -> Woken {
        let mut woken = Vec::new();
        for request_id in std::mem::take(&mut self.queued).into_keys() {
            woken.extend(door.cancel_call(coords, request_id));
        }
        self.destroy();
        woken.retain(|&(id, lease)| door.holds_grant(id, lease));
        woken
    }

    /// Deterministic teardown cancelling in-flight loads and deleting all staged temp
    /// files belonging strictly to this session (P12, E9).
    pub fn destroy(&mut self) {
        self.destroyed = true;
        self.session.destroy();
        for item in self.staged.drain(..) {
            let _ = fs::remove_file(&item.staged_path);
        }
        let _ = fs::remove_dir_all(&self.staging_dir);
    }
}

fn settled_reply(outcome: &Result<Json, DoorError>) -> Result<Json, String> {
    match outcome {
        Ok(v) => Ok(v.clone()),
        Err(e) => Err(format!("{e:?}")),
    }
}
