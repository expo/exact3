//! Session-owned persistent binary `X3RS` push hub (`LLP 1220.000` D2, `P12`).
//!
//! Zero process-wide mutable state: every server instance owns a [`PushHub`] managing
//! bounded per-channel history rings (`MAX_HISTORY = 64`) and bounded per-subscriber
//! queues (`MAX_SUBSCRIBER_QUEUE = 32`). Slow subscribers are evicted cleanly on queue
//! saturation so they reconnect and resync via `X-Exact-Skeleton-Id` + `X-Exact-Last-Seq`.

use exact_sdui_wire::{encode_stream_frame, KEEPALIVE_PING};
use std::collections::{BTreeMap, VecDeque};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::Mutex;

pub const MAX_HISTORY: usize = 64;
pub const MAX_SUBSCRIBER_QUEUE: usize = 32;

#[derive(Clone, Debug)]
struct DeltaEntry {
    seq: u64,
    wire_framed: Vec<u8>,
}

#[derive(Default)]
struct ChannelState {
    skeleton_id: u64,
    has_skeleton: bool,
    init_framed: Vec<u8>,
    skeleton_framed: Vec<u8>,
    skeleton_seq: u64,
    history: VecDeque<DeltaEntry>,
    subscribers: Vec<SyncSender<Vec<u8>>>,
}

impl ChannelState {
    fn broadcast(&mut self, wire_framed: &[u8]) {
        self.subscribers
            .retain(|tx| match tx.try_send(wire_framed.to_vec()) {
                Ok(()) => true,
                // Disconnect/evict slow or closed subscribers cleanly (no unbounded growth).
                Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => false,
            });
    }
}

/// Subscription handle returned by [`PushHub::subscribe`].
pub struct PushSubscription {
    pub catchup_frames: Vec<Vec<u8>>,
    pub rx: Receiver<Vec<u8>>,
}

/// Session-owned multi-channel binary `X3RS` push broadcaster (`P12`).
pub struct PushHub {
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
            channels: Mutex::new(BTreeMap::new()),
        }
    }

    /// Publish a full `Init` + `Skeleton` pair for `channel`, resetting its delta ring
    /// and broadcasting the new skeleton to all connected subscribers.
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
        let mut map = self.channels.lock().unwrap();
        let st = map.entry(channel.to_owned()).or_default();
        st.skeleton_id = skeleton_id;
        st.has_skeleton = true;
        st.init_framed = init_framed.clone();
        st.skeleton_framed = skel_framed.clone();
        st.skeleton_seq = seq;
        st.history.clear();
        let mut combined = Vec::with_capacity(init_framed.len() + skel_framed.len());
        combined.extend_from_slice(&init_framed);
        combined.extend_from_slice(&skel_framed);
        st.broadcast(&combined);
    }

    /// Publish a sparse `SlotDelta` frame for `channel` on `skeleton_id` at `seq`,
    /// recording it in the bounded ring (`<= 64`) and fanning it out to live subscribers.
    pub fn publish_delta(&self, channel: &str, skeleton_id: u64, seq: u64, delta_frame: &[u8]) {
        let wire_framed = encode_stream_frame(delta_frame);
        let mut map = self.channels.lock().unwrap();
        let st = map.entry(channel.to_owned()).or_default();
        if !st.has_skeleton || st.skeleton_id != skeleton_id {
            return;
        }
        if st.history.len() >= MAX_HISTORY {
            st.history.pop_front();
        }
        st.history.push_back(DeltaEntry {
            seq,
            wire_framed: wire_framed.clone(),
        });
        st.broadcast(&wire_framed);
    }

    /// Send a 4-byte `0x0000_0000` keepalive ping to all active subscribers on `channel`.
    pub fn send_keepalive(&self, channel: &str) {
        let mut map = self.channels.lock().unwrap();
        if let Some(st) = map.get_mut(channel) {
            st.broadcast(&KEEPALIVE_PING);
        }
    }

    /// Subscribe to `channel`, returning minimal catch-up wire frames based on the client's
    /// resumable `(client_skeleton_id, client_last_seq)` cursor:
    /// - Matching `skeleton_id` with `client_last_seq` inside the bounded ring: only missed
    ///   `SlotDelta` frames (empty if already current).
    /// - Otherwise: full `Init` + `Skeleton` plus any subsequent deltas.
    pub fn subscribe(
        &self,
        channel: &str,
        client_skeleton_id: Option<u64>,
        client_last_seq: u64,
    ) -> PushSubscription {
        let (tx, rx) = mpsc::sync_channel(MAX_SUBSCRIBER_QUEUE);
        let mut map = self.channels.lock().unwrap();
        let st = map.entry(channel.to_owned()).or_default();
        let mut catchup = Vec::new();
        if st.has_skeleton {
            let can_resume = client_skeleton_id == Some(st.skeleton_id)
                && (st.history.is_empty() && client_last_seq >= st.skeleton_seq
                    || st
                        .history
                        .front()
                        .is_some_and(|first| client_last_seq + 1 >= first.seq));
            if can_resume {
                for entry in &st.history {
                    if entry.seq > client_last_seq {
                        catchup.push(entry.wire_framed.clone());
                    }
                }
            } else {
                catchup.push(st.init_framed.clone());
                catchup.push(st.skeleton_framed.clone());
                for entry in &st.history {
                    catchup.push(entry.wire_framed.clone());
                }
            }
        }
        st.subscribers.push(tx);
        PushSubscription {
            catchup_frames: catchup,
            rx,
        }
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
