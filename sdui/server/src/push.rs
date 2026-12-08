//! Session-owned epoch-fenced, checkpointed persistent binary `X3RS` push hub
//! (`LLP 1220.000` D2, `LLP 1222.001` D2, `P12`).
//!
//! Zero process-wide mutable state (`P12`): every server instance owns a [`PushHub`] with a
//! nonzero OS-entropy server incarnation `epoch: u64`, single-owner [`ScreenSession`] channels,
//! bounded per-channel history rings (`MAX_HISTORY = 64`), bounded per-subscriber queues
//! (`MAX_SUBSCRIBER_QUEUE = 32`), and `Frame::Done`-delimited cold checkpoints guaranteeing
//! state equivalence after arbitrary rollover or server restart.

use crate::template::{ScreenSession, TemplateError};
use exact_engine_wire::DecodeBudget;
use exact_sdui_wire::{
    decode_x3rs, encode_stream_frame, try_encode_frame, Frame, Profile, ScalarValue,
    KEEPALIVE_PING, MAX_SLOT_DELTA_PATCHES,
};
use std::collections::hash_map::RandomState;
use std::collections::{BTreeMap, VecDeque};
use std::hash::{BuildHasher, Hasher};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

pub const MAX_HISTORY: usize = 64;
pub const MAX_SUBSCRIBER_QUEUE: usize = 32;

/// Mint a nonzero 64-bit server/channel epoch from OS entropy + wall clock (zero global static state, `P12`).
fn mint_nonzero_epoch(salt: u64) -> u64 {
    let rs = RandomState::new();
    let mut h = rs.build_hasher();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    h.write_u128(nanos);
    h.write_u64(salt);
    let mut v = h.finish();
    if v == 0 {
        v = 1;
    }
    v
}

#[derive(Clone, Debug)]
struct DeltaEntry {
    seq: u64,
    wire_framed: Vec<u8>,
}

struct ChannelState {
    epoch: u64,
    skeleton_id: u64,
    has_skeleton: bool,
    requires_component_frames: bool,
    init_framed: Vec<u8>,
    skeleton_framed: Vec<u8>,
    done_framed: Vec<u8>,
    latest_seq: u64,
    /// Single-owner ScreenSession when attached via `attach_session` (`P12`).
    session: Option<ScreenSession>,
    /// Materialized slot overrides for legacy unattached channels (`publish_skeleton` / `publish_delta`).
    unattached_overrides: BTreeMap<u16, ScalarValue>,
    history: VecDeque<DeltaEntry>,
    subscribers: Vec<SyncSender<Vec<u8>>>,
}

impl ChannelState {
    fn new(epoch: u64) -> Self {
        Self {
            epoch: epoch.max(1),
            skeleton_id: 0,
            has_skeleton: false,
            requires_component_frames: false,
            init_framed: Vec::new(),
            skeleton_framed: Vec::new(),
            done_framed: Vec::new(),
            latest_seq: 0,
            session: None,
            unattached_overrides: BTreeMap::new(),
            history: VecDeque::new(),
            subscribers: Vec::new(),
        }
    }

    fn broadcast(&mut self, wire_framed: &[u8]) {
        self.subscribers
            .retain(|tx| match tx.try_send(wire_framed.to_vec()) {
                Ok(()) => true,
                // Disconnect/evict slow or closed subscribers cleanly (no unbounded growth).
                Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => false,
            });
    }

    fn cold_catchup_frames(&self) -> Vec<Vec<u8>> {
        if !self.has_skeleton {
            return Vec::new();
        }
        let mut catchup = Vec::new();
        catchup.push(self.init_framed.clone());
        catchup.push(self.skeleton_framed.clone());
        if let Some(session) = &self.session {
            match session.checkpoint_deltas() {
                Ok(deltas) => {
                    for d in deltas {
                        catchup.push(encode_stream_frame(&d));
                    }
                }
                // Fail closed rather than emitting a `Done`-terminated cold checkpoint that
                // silently omits modified slots (`LLP 1222.001` D2).
                Err(_) => return Vec::new(),
            }
        } else if !self.unattached_overrides.is_empty() {
            let diffs: Vec<(u16, ScalarValue)> = self
                .unattached_overrides
                .iter()
                .map(|(&k, v)| (k, v.clone()))
                .collect();
            let chunks: Vec<&[(u16, ScalarValue)]> = diffs.chunks(MAX_SLOT_DELTA_PATCHES).collect();
            let k = chunks.len() as u64;
            let base_seq = self.latest_seq.saturating_sub(k).saturating_add(1);
            for (idx, chunk) in chunks.into_iter().enumerate() {
                let chunk_seq = base_seq.saturating_add(idx as u64).min(self.latest_seq);
                if let Ok(raw) = try_encode_frame(
                    Profile::FirstParty,
                    &Frame::SlotDelta {
                        skeleton_id: self.skeleton_id,
                        seq: chunk_seq,
                        patches: chunk.to_vec(),
                    },
                ) {
                    catchup.push(encode_stream_frame(&raw));
                }
            }
        } else if self.latest_seq > 0 {
            if let Ok(raw) = try_encode_frame(
                Profile::FirstParty,
                &Frame::SlotDelta {
                    skeleton_id: self.skeleton_id,
                    seq: self.latest_seq,
                    patches: Vec::new(),
                },
            ) {
                catchup.push(encode_stream_frame(&raw));
            }
        }
        catchup.push(self.done_framed.clone());
        catchup
    }
}

/// Subscription handle returned by [`PushHub::subscribe`].
pub struct PushSubscription {
    pub epoch: u64,
    pub catchup_frames: Vec<Vec<u8>>,
    pub rx: Receiver<Vec<u8>>,
}

/// Session-owned multi-channel binary `X3RS` push broadcaster (`P12`).
pub struct PushHub {
    epoch: u64,
    channels: Mutex<BTreeMap<String, ChannelState>>,
}

impl Default for PushHub {
    fn default() -> Self {
        Self::new()
    }
}

impl PushHub {
    pub fn new() -> Self {
        Self {
            epoch: mint_nonzero_epoch(0xE3_1222),
            channels: Mutex::new(BTreeMap::new()),
        }
    }

    /// Construct a `PushHub` with a deterministic nonzero `epoch` (for tests).
    pub fn with_epoch(epoch: u64) -> Self {
        Self {
            epoch: epoch.max(1),
            channels: Mutex::new(BTreeMap::new()),
        }
    }

    /// Hub's base nonzero incarnation epoch (`X-Exact-Push-Epoch`).
    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    /// Attach a single-owner [`ScreenSession`] to `channel` (`P12`).
    /// Re-attaching an existing channel mints a fresh nonzero channel epoch and closes prior
    /// subscribers so sequence numbers across skeleton incarnations never collide.
    pub fn attach_session(&self, channel: &str, session: ScreenSession) -> u64 {
        let compiled = session.compiled();
        let skel_id = compiled.skeleton_id;
        let init_framed = encode_stream_frame(&compiled.init_bytes);
        let skel_framed = encode_stream_frame(&compiled.skeleton_bytes);
        let done_framed = encode_stream_frame(&compiled.done_bytes);
        let seq = session.seq();

        let mut map = self.channels.lock().unwrap();
        let next_epoch = match map.get(channel) {
            Some(prev) if prev.has_skeleton => {
                let mut cand = mint_nonzero_epoch(prev.epoch ^ skel_id);
                if cand == prev.epoch {
                    cand = prev.epoch.wrapping_add(1).max(1);
                }
                cand
            }
            _ => self.epoch,
        };
        let mut st = ChannelState::new(next_epoch);
        st.skeleton_id = skel_id;
        st.has_skeleton = true;
        st.requires_component_frames = compiled.requires_component_frames;
        st.init_framed = init_framed;
        st.skeleton_framed = skel_framed;
        st.done_framed = done_framed;
        st.latest_seq = seq;
        st.session = Some(session);
        // Dropping any previous ChannelState closes prior subscribers so they reconnect cleanly under `next_epoch`.
        map.insert(channel.to_owned(), st);
        next_epoch
    }

    /// Atomically apply `updates` through the channel's owned [`ScreenSession`], record the
    /// encoded `SlotDelta` in the bounded 64-entry ring, and broadcast to live subscribers.
    /// Returns `(channel_epoch, Option<(seq, raw_delta_bytes)>)`.
    pub fn update_session(
        &self,
        channel: &str,
        updates: &[(&str, ScalarValue)],
    ) -> Result<(u64, Option<(u64, Vec<u8>)>), TemplateError> {
        let mut map = self.channels.lock().unwrap();
        let Some(st) = map.get_mut(channel) else {
            return Err(TemplateError {
                code: "UNKNOWN_CHANNEL",
                message: format!("push channel '{channel}' is not initialized"),
                fix: Some("call PushHub::attach_session before update_session".into()),
            });
        };
        let Some(session) = st.session.as_mut() else {
            return Err(TemplateError {
                code: "UNATTACHED_CHANNEL",
                message: format!("push channel '{channel}' has no attached ScreenSession"),
                fix: Some(
                    "call PushHub::attach_session to manage slot state via ScreenSession".into(),
                ),
            });
        };
        let Some(delta_raw) = session.diff(updates)? else {
            return Ok((st.epoch, None));
        };
        let seq = session.seq();
        let wire_framed = encode_stream_frame(&delta_raw);
        if st.history.len() >= MAX_HISTORY {
            st.history.pop_front();
        }
        st.history.push_back(DeltaEntry {
            seq,
            wire_framed: wire_framed.clone(),
        });
        st.latest_seq = seq;
        st.broadcast(&wire_framed);
        Ok((st.epoch, Some((seq, delta_raw))))
    }

    /// Encode a complete finite `X3RS` stream (`[Init, Skeleton, checkpoint..., Done]`) or
    /// matching single-delta stream straight from the channel's single-owner `ScreenSession`,
    /// returning `(channel_epoch, stream_bytes)`.
    /// Only takes the 1-delta shortcut when `(client_epoch, client_skeleton_id, client_last_seq)`
    /// prove the client is strictly one sequence step behind the new delta; otherwise returns
    /// the full materialized checkpoint so no intermediate slot update is ever skipped.
    pub fn snapshot_stream_for_channel(
        &self,
        channel: &str,
        client_epoch: Option<u64>,
        client_skeleton_id: Option<u64>,
        client_last_seq: Option<u64>,
        latest_delta: Option<&[u8]>,
    ) -> Option<(u64, Vec<u8>)> {
        let map = self.channels.lock().unwrap();
        let st = map.get(channel)?;
        let session = st.session.as_ref()?;
        let compiled = session.compiled();
        if let Some(delta) = latest_delta {
            if client_epoch == Some(st.epoch)
                && client_skeleton_id == Some(compiled.skeleton_id)
                && client_last_seq.is_some()
                && st.latest_seq.checked_sub(1) == client_last_seq
            {
                return Some((st.epoch, compiled.encode_delta_stream(delta)));
            }
        }
        let deltas = session.checkpoint_deltas().ok()?;
        Some((st.epoch, compiled.encode_stream_with_deltas(&deltas)))
    }

    /// Return the current channel epoch (or hub epoch if uninitialized).
    pub fn channel_epoch(&self, channel: &str) -> u64 {
        self.channels
            .lock()
            .unwrap()
            .get(channel)
            .map(|st| st.epoch)
            .unwrap_or(self.epoch)
    }

    /// Publish a full `Init` + `Skeleton` pair for an unattached legacy channel, resetting its
    /// delta ring and broadcasting a `Done`-delimited cold frame sequence to subscribers.
    pub fn publish_skeleton(
        &self,
        channel: &str,
        skeleton_id: u64,
        seq: u64,
        init_frame: &[u8],
        skeleton_frame: &[u8],
    ) {
        let init_framed = encode_stream_frame(init_frame);
        let skel_framed = encode_stream_frame(skeleton_frame);
        let done_raw =
            try_encode_frame(Profile::FirstParty, &Frame::Done { skeleton_id }).unwrap_or_default();
        let done_framed = encode_stream_frame(&done_raw);
        let mut map = self.channels.lock().unwrap();
        let next_epoch = match map.get(channel) {
            Some(prev) if prev.has_skeleton => {
                let mut cand = mint_nonzero_epoch(prev.epoch ^ skeleton_id);
                if cand == prev.epoch {
                    cand = prev.epoch.wrapping_add(1).max(1);
                }
                cand
            }
            _ => self.epoch,
        };
        let mut st = ChannelState::new(next_epoch);
        st.skeleton_id = skeleton_id;
        st.has_skeleton = true;
        st.init_framed = init_framed.clone();
        st.skeleton_framed = skel_framed.clone();
        st.done_framed = done_framed.clone();
        st.latest_seq = seq;
        st.session = None;
        // Replacing an existing incarnation rotates the channel epoch and closes prior subscribers
        // so stale cursors cannot match a restarted sequence under the old epoch.
        map.insert(channel.to_owned(), st);
    }

    /// Publish a sparse `SlotDelta` frame for an unattached legacy channel.
    /// Refuses silently/returns `false` when the channel is owned by a `ScreenSession` (`P12`),
    /// or when `skeleton_id` mismatches or `seq <= latest_seq`. Decodes and folds patches into
    /// `unattached_overrides` so cold resync remains lossless after history rollover.
    pub fn publish_delta(
        &self,
        channel: &str,
        skeleton_id: u64,
        seq: u64,
        delta_frame: &[u8],
    ) -> bool {
        let mut budget = DecodeBudget::first_party_remote().track();
        let Ok(Frame::SlotDelta {
            skeleton_id: decoded_skel,
            seq: decoded_seq,
            patches,
        }) = decode_x3rs(delta_frame, &mut budget)
        else {
            return false;
        };
        if decoded_skel != skeleton_id || decoded_seq != seq {
            return false;
        }
        let wire_framed = encode_stream_frame(delta_frame);
        let mut map = self.channels.lock().unwrap();
        let Some(st) = map.get_mut(channel) else {
            return false;
        };
        if st.session.is_some() || !st.has_skeleton || st.skeleton_id != skeleton_id {
            return false;
        }
        if seq <= st.latest_seq {
            return false;
        }
        for (slot_idx, val) in patches {
            st.unattached_overrides.insert(slot_idx, val);
        }
        if st.history.len() >= MAX_HISTORY {
            st.history.pop_front();
        }
        st.history.push_back(DeltaEntry {
            seq,
            wire_framed: wire_framed.clone(),
        });
        st.latest_seq = seq;
        st.broadcast(&wire_framed);
        true
    }

    /// Send a 4-byte `0x0000_0000` keepalive ping to all active subscribers on `channel`.
    pub fn send_keepalive(&self, channel: &str) {
        let mut map = self.channels.lock().unwrap();
        if let Some(st) = map.get_mut(channel) {
            st.broadcast(&KEEPALIVE_PING);
        }
    }

    /// Subscribe to `channel`, returning minimal catch-up wire frames based on the client's
    /// resumable `(client_epoch, client_skeleton_id, client_last_seq)` cursor (`LLP 1222.001` D2):
    /// - Matching `epoch` and `skeleton_id` with `floor <= client_last_seq <= latest_seq`:
    ///   only missed `SlotDelta` frames (empty if already current). Zero `+ 1` overflow on `u64::MAX`.
    /// - Otherwise: full `Frame::Done`-delimited cold checkpoint
    ///   `[Init, Skeleton, checkpoint_deltas..., Done]`.
    pub fn subscribe(
        &self,
        channel: &str,
        client_epoch: Option<u64>,
        client_skeleton_id: Option<u64>,
        client_last_seq: u64,
    ) -> PushSubscription {
        let (tx, rx) = mpsc::sync_channel(MAX_SUBSCRIBER_QUEUE);
        let mut map = self.channels.lock().unwrap();
        let st = map
            .entry(channel.to_owned())
            .or_insert_with(|| ChannelState::new(self.epoch));
        let ch_epoch = st.epoch;
        let mut catchup = Vec::new();
        if st.has_skeleton {
            let floor = st
                .history
                .front()
                .map(|e| e.seq.saturating_sub(1))
                .unwrap_or(st.latest_seq);
            let can_resume = client_epoch == Some(ch_epoch)
                && client_skeleton_id == Some(st.skeleton_id)
                && floor <= client_last_seq
                && client_last_seq <= st.latest_seq;
            if can_resume {
                for entry in &st.history {
                    if entry.seq > client_last_seq {
                        catchup.push(entry.wire_framed.clone());
                    }
                }
            } else {
                catchup = st.cold_catchup_frames();
            }
        }
        st.subscribers.push(tx);
        PushSubscription {
            epoch: ch_epoch,
            catchup_frames: catchup,
            rx,
        }
    }

    /// Capability-checked subscribe / reconnect (`LLP 1229.004` D2.1 / S1(c)): refuses
    /// fail-closed whenever the attached screen requires `COMPONENT_FRAMES` and the client
    /// capability header does not advertise it.
    pub fn subscribe_for_client(
        &self,
        channel: &str,
        caps: crate::sdk::ClientCapabilities,
        client_epoch: Option<u64>,
        client_skeleton_id: Option<u64>,
        client_last_seq: u64,
    ) -> Result<PushSubscription, TemplateError> {
        {
            let map = self.channels.lock().unwrap();
            if let Some(st) = map.get(channel) {
                if st.requires_component_frames && !caps.component_frames {
                    return Err(TemplateError {
                        code: "MISSING_COMPONENT_FRAMES",
                        message: format!(
                            "push channel '{channel}' requires client capability COMPONENT_FRAMES"
                        ),
                        fix: Some(
                            "advertise COMPONENT_FRAMES on initial connect and reconnect".into(),
                        ),
                    });
                }
            }
        }
        Ok(self.subscribe(channel, client_epoch, client_skeleton_id, client_last_seq))
    }

    /// Number of currently live subscribers on `channel`.
    pub fn subscriber_count(&self, channel: &str) -> usize {
        self.channels
            .lock()
            .unwrap()
            .get(channel)
            .map(|st| st.subscribers.len())
            .unwrap_or(0)
    }
}
