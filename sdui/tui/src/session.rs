//! Pure-Rust session-owned SDUI runtime for TUI hosts (`LLP 1210.000`, `LLP 1222.000`, `P12`).
//!
//! Zero process-wide mutable state and zero C-ABI/JNI overhead: TUI apps link `exact-sdui-host`
//! directly in-process, borrowing `ProjectedScene`, `ChartVectorLowering`, `LeafVectorScene`,
//! and `MathBox` ASTs directly from their `TuiSduiSession`.

use exact_core::sub_arena::{SubArenaId, SubArenaProfile, SubArenaQuota};
use exact_sdui_host::{
    decode_sdv1, lower_node_leaf_scene, ChartVectorLowering, DispatchedServerAction,
    LeafVectorScene, ProjectedScene, RemoteRegion, WidgetHost, WidgetRegion, WidgetRenderState,
    WidgetStepOutcome,
};
use exact_sdui_wire::math_layout::{decode_math_ast, MathBox};
use exact_sdui_wire::{NodeAttr, NodeKind, ScalarValue, WireError};
use std::collections::{BTreeMap, BTreeSet};

/// Sandboxed `X3WD` projected node ceiling (`LLP 1210.000` D2, `LLP 1222.000` D3).
pub const MAX_SANDBOXED_NODES: usize = 512;
/// FirstParty `X3RS` projected node ceiling (`LLP 1222.000` D3).
pub const MAX_FIRST_PARTY_NODES: usize = 4_096;

/// Hard-isolated wire/rendering profile for a [`crate::TerminalSduiSurface`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TuiProfile {
    FirstParty,
    Sandboxed,
}

impl TuiProfile {
    pub const fn profile_str(self) -> &'static str {
        match self {
            Self::FirstParty => "first_party",
            Self::Sandboxed => "sandboxed",
        }
    }

    pub const fn max_nodes(self) -> usize {
        match self {
            Self::FirstParty => MAX_FIRST_PARTY_NODES,
            Self::Sandboxed => MAX_SANDBOXED_NODES,
        }
    }
}

/// Session error returned by [`TuiSduiSession`] operations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TuiSduiError {
    ProfileMismatch,
    BudgetExceeded,
    Quarantined(String),
    UnknownArena(u32),
    InvalidData(String),
    Wire(WireError),
}

impl From<WireError> for TuiSduiError {
    fn from(e: WireError) -> Self {
        match e {
            WireError::ProfileMismatch => Self::ProfileMismatch,
            WireError::BudgetExceeded | WireError::OpLimitExceeded => Self::BudgetExceeded,
            other => Self::Wire(other),
        }
    }
}

impl std::fmt::Display for TuiSduiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ProfileMismatch => write!(f, "profile mismatch refused"),
            Self::BudgetExceeded => write!(f, "node or frame budget exceeded"),
            Self::Quarantined(r) => write!(f, "widget quarantined: {r}"),
            Self::UnknownArena(id) => write!(f, "unknown arena {id}"),
            Self::InvalidData(m) => write!(f, "invalid SDUI data: {m}"),
            Self::Wire(w) => write!(f, "wire error: {w:?}"),
        }
    }
}

impl std::error::Error for TuiSduiError {}

/// Validated scene status for one arena inside [`TuiSduiSession`].
#[derive(Clone, Debug)]
pub enum ArenaView<'a> {
    Projected(&'a ProjectedScene),
    Fallback { summary: &'a str, reason: &'a str },
    Empty,
}

/// Single-session pure-Rust SDUI runtime anchoring isolated `Sandboxed` (`X3WD`) and
/// `FirstParty` (`X3RS`) sub-arenas inside one `CoreSession` (`P12`).
pub struct TuiSduiSession {
    pub host: WidgetHost,
    pub envelope_digest: u64,
    registered_components: BTreeSet<String>,
    allowed_actions: BTreeSet<String>,
    widgets: BTreeMap<u32, WidgetRegion>,
    remotes: BTreeMap<u32, RemoteRegion>,
    remote_rev_counter: u32,
}

impl TuiSduiSession {
    pub fn new(session_id: u64, envelope_digest: u64) -> Self {
        Self {
            host: WidgetHost::new(session_id),
            envelope_digest,
            registered_components: BTreeSet::new(),
            allowed_actions: BTreeSet::new(),
            widgets: BTreeMap::new(),
            remotes: BTreeMap::new(),
            remote_rev_counter: 0,
        }
    }

    pub fn register_component(&mut self, name: impl Into<String>) {
        let name = name.into();
        self.registered_components.insert(name.clone());
        for remote in self.remotes.values_mut() {
            remote.registered_components.insert(name.clone());
        }
    }

    pub fn register_action(&mut self, name: impl Into<String>) {
        let name = name.into();
        self.allowed_actions.insert(name.clone());
        for remote in self.remotes.values_mut() {
            remote.allowed_actions.insert(name.clone());
        }
    }

    fn ensure_remote(&mut self, arena_id: u32) -> Result<&mut RemoteRegion, TuiSduiError> {
        if self.widgets.contains_key(&arena_id)
            || self
                .host
                .arenas
                .profile(SubArenaId(arena_id))
                .is_some_and(|p| p != SubArenaProfile::FirstParty)
        {
            return Err(TuiSduiError::ProfileMismatch);
        }
        if !self.remotes.contains_key(&arena_id) {
            let remote = RemoteRegion::new(
                SubArenaId(arena_id),
                self.envelope_digest,
                self.registered_components.clone(),
                self.allowed_actions.clone(),
            );
            self.remotes.insert(arena_id, remote);
        }
        Ok(self.remotes.get_mut(&arena_id).expect("remote inserted"))
    }

    /// Mount or atomically remount a `Sandboxed` (`X3WD`) widget into `arena_id`.
    /// Healthy remounts bless the widget and prune settled `CoreSession` outcomes;
    /// poison-pill failures quarantine cleanly and retain the static fallback card.
    pub fn mount_widget(
        &mut self,
        arena_id: u32,
        message_id: u64,
        widget_hash: u64,
        frame_bytes: &[u8],
        fallback_summary: impl Into<String>,
    ) -> Result<WidgetStepOutcome, TuiSduiError> {
        if self.remotes.contains_key(&arena_id)
            || self
                .host
                .arenas
                .profile(SubArenaId(arena_id))
                .is_some_and(|p| p != SubArenaProfile::Sandboxed)
        {
            return Err(TuiSduiError::ProfileMismatch);
        }
        let fallback = fallback_summary.into();
        if let Some(existing) = self.widgets.get_mut(&arena_id) {
            if matches!(existing.state, WidgetRenderState::Mounted { .. }) {
                match existing.remount_preserving(
                    &mut self.host,
                    message_id,
                    widget_hash,
                    frame_bytes,
                    &fallback,
                    SubArenaQuota::SANDBOXED_DEFAULT,
                )? {
                    Ok(outcome) => {
                        self.host.acknowledge_and_bless(message_id, widget_hash);
                        return Ok(outcome);
                    }
                    Err(reason) => return Err(TuiSduiError::Quarantined(reason.to_owned())),
                }
            }
        }

        let mut region = WidgetRegion::new(SubArenaId(arena_id), message_id, widget_hash, fallback);
        let outcome = region.mount_skeleton_frame(
            &mut self.host,
            frame_bytes,
            SubArenaQuota::SANDBOXED_DEFAULT,
        )?;
        let quarantined = match &region.state {
            WidgetRenderState::FallbackQuarantined { reason } => Some(reason.clone()),
            _ => None,
        };
        self.widgets.insert(arena_id, region);
        if let Some(reason) = quarantined {
            return Err(TuiSduiError::Quarantined(reason));
        }
        self.host.acknowledge_and_bless(message_id, widget_hash);
        Ok(outcome)
    }

    /// Deliver one `FirstParty` (`X3RS`) binary frame into `arena_id`.
    pub fn deliver_remote_frame(
        &mut self,
        arena_id: u32,
        stream_id: u64,
        frame_bytes: &[u8],
    ) -> Result<Vec<String>, TuiSduiError> {
        let _ = self.ensure_remote(arena_id)?;
        let remote = self.remotes.get_mut(&arena_id).unwrap();
        let mut rev = self.remote_rev_counter;
        let res = remote.deliver_frame_with_rev(
            &mut self.host.session,
            &mut self.host.arenas,
            stream_id,
            frame_bytes,
            || {
                rev = rev.wrapping_add(1);
                if rev == 0 {
                    rev = 1;
                }
                rev
            },
        );
        self.remote_rev_counter = rev;
        let texts = res?;
        self.host.acknowledge_committed_revision();
        Ok(texts)
    }

    /// Deliver a finite length-prefixed `application/vnd.exact.x3rs+stream` response into `arena_id`.
    pub fn deliver_remote_stream(
        &mut self,
        arena_id: u32,
        stream_id: u64,
        stream_bytes: &[u8],
    ) -> Result<Vec<String>, TuiSduiError> {
        let _ = self.ensure_remote(arena_id)?;
        let remote = self.remotes.get_mut(&arena_id).unwrap();
        let mut rev = self.remote_rev_counter;
        let res = remote.feed_stream_bytes_with_rev(
            &mut self.host.session,
            &mut self.host.arenas,
            stream_id,
            stream_bytes,
            || {
                rev = rev.wrapping_add(1);
                if rev == 0 {
                    rev = 1;
                }
                rev
            },
        );
        self.remote_rev_counter = rev;
        let texts = res?;
        self.host.acknowledge_committed_revision();
        Ok(texts)
    }

    /// Begin a new persistent epoch-fenced push connection on `arena_id`.
    pub fn begin_push_connection(
        &mut self,
        arena_id: u32,
        stream_id: u64,
        epoch: u64,
    ) -> Result<(), TuiSduiError> {
        let remote = self.ensure_remote(arena_id)?;
        remote.begin_push_connection(stream_id, epoch)?;
        Ok(())
    }

    /// Feed raw bytes from a persistent `X3RS` push stream chunk into `arena_id`.
    /// Returns `(frames_applied, keepalive_pings)`.
    pub fn feed_push_chunk(
        &mut self,
        arena_id: u32,
        stream_id: u64,
        chunk: &[u8],
    ) -> Result<(usize, usize), TuiSduiError> {
        let _ = self.ensure_remote(arena_id)?;
        let remote = self.remotes.get_mut(&arena_id).unwrap();
        let mut applied = 0usize;
        let mut keepalives = 0usize;
        let mut rev = self.remote_rev_counter;
        let res = remote.feed_push_chunk_detailed(
            &mut self.host.session,
            &mut self.host.arenas,
            stream_id,
            chunk,
            &mut applied,
            &mut keepalives,
            || {
                rev = rev.wrapping_add(1);
                if rev == 0 {
                    rev = 1;
                }
                rev
            },
        );
        self.remote_rev_counter = rev;
        res?;
        if applied > 0 {
            self.host.acknowledge_committed_revision();
        }
        Ok((applied, keepalives))
    }

    /// Committed resumable `(has_skeleton, push_epoch, skeleton_id, last_seq)` cursor for `arena_id`.
    pub fn resume_cursor(&self, arena_id: u32) -> (bool, u64, u64, u64) {
        self.remotes
            .get(&arena_id)
            .map(RemoteRegion::resume_cursor)
            .unwrap_or((false, 0, 0, 0))
    }

    /// Update a numeric State Cell inside a `Sandboxed` widget (slider).
    pub fn set_widget_number_cell(
        &mut self,
        arena_id: u32,
        cell_idx: u16,
        value: f64,
    ) -> Result<WidgetStepOutcome, TuiSduiError> {
        let w = self
            .widgets
            .get_mut(&arena_id)
            .ok_or(TuiSduiError::UnknownArena(arena_id))?;
        let outcome = w.set_cell(&mut self.host, cell_idx, ScalarValue::Number(value))?;
        self.host.acknowledge_committed_revision();
        Ok(outcome)
    }

    /// Update a boolean State Cell inside a `Sandboxed` widget (switch).
    pub fn set_widget_bool_cell(
        &mut self,
        arena_id: u32,
        cell_idx: u16,
        value: bool,
    ) -> Result<WidgetStepOutcome, TuiSduiError> {
        let w = self
            .widgets
            .get_mut(&arena_id)
            .ok_or(TuiSduiError::UnknownArena(arena_id))?;
        let outcome = w.set_bool_cell(&mut self.host, cell_idx, value)?;
        self.host.acknowledge_committed_revision();
        Ok(outcome)
    }

    /// Update a bounded string State Cell inside a `Sandboxed` widget (text input).
    pub fn set_widget_string_cell(
        &mut self,
        arena_id: u32,
        cell_idx: u16,
        value: &str,
    ) -> Result<WidgetStepOutcome, TuiSduiError> {
        let w = self
            .widgets
            .get_mut(&arena_id)
            .ok_or(TuiSduiError::UnknownArena(arena_id))?;
        let outcome = w.set_string_cell(&mut self.host, cell_idx, value)?;
        self.host.acknowledge_committed_revision();
        Ok(outcome)
    }

    /// Press a button node inside a `Sandboxed` widget (requires `user_gesture = true` for `emit`).
    pub fn press_widget_button(
        &mut self,
        arena_id: u32,
        node_idx: u16,
        user_gesture: bool,
    ) -> Result<WidgetStepOutcome, TuiSduiError> {
        let w = self
            .widgets
            .get_mut(&arena_id)
            .ok_or(TuiSduiError::UnknownArena(arena_id))?;
        let outcome = w.press_node(&mut self.host, usize::from(node_idx), user_gesture)?;
        self.host.acknowledge_committed_revision();
        Ok(outcome)
    }

    /// Invoke and validate a `FirstParty` Server Action attached to `node_idx`.
    pub fn invoke_remote_action(
        &self,
        arena_id: u32,
        node_idx: u16,
    ) -> Result<DispatchedServerAction, TuiSduiError> {
        let remote = self
            .remotes
            .get(&arena_id)
            .ok_or(TuiSduiError::UnknownArena(arena_id))?;
        Ok(remote.invoke_server_action(usize::from(node_idx))?)
    }

    /// Cleanly unmount and evict an arena from `CoreSession` and `SubArenaTable`.
    pub fn unmount_arena(&mut self, arena_id: u32) {
        if let Some(mut w) = self.widgets.remove(&arena_id) {
            let _ = w.evict_saving_snapshot(&mut self.host);
            self.host.acknowledge_committed_revision();
        }
        if self.remotes.remove(&arena_id).is_some() {
            let _ = self.host.arenas.evict_checked(
                &mut self.host.session,
                SubArenaId(arena_id),
                SubArenaProfile::FirstParty,
            );
            self.host.acknowledge_committed_revision();
        }
    }

    /// Borrow the active scene or quarantine fallback state for `arena_id`.
    pub fn arena_view(&self, arena_id: u32) -> ArenaView<'_> {
        if let Some(w) = self.widgets.get(&arena_id) {
            match &w.state {
                WidgetRenderState::Mounted { .. } => ArenaView::Projected(&w.projected),
                WidgetRenderState::FallbackQuarantined { reason } => ArenaView::Fallback {
                    summary: &w.fallback_summary,
                    reason,
                },
                WidgetRenderState::Streaming => ArenaView::Empty,
            }
        } else if let Some(r) = self.remotes.get(&arena_id) {
            if r.has_skeleton {
                ArenaView::Projected(&r.projected)
            } else {
                ArenaView::Empty
            }
        } else {
            ArenaView::Empty
        }
    }

    /// Borrow the `ProjectedScene` for `arena_id`, verifying it matches `expected` profile
    /// and obeys its closed node ceiling and rendered-tag whitelist fail-closed.
    pub fn validated_scene(
        &self,
        arena_id: u32,
        expected: TuiProfile,
    ) -> Result<Option<&ProjectedScene>, TuiSduiError> {
        match self.arena_view(arena_id) {
            ArenaView::Empty | ArenaView::Fallback { .. } => Ok(None),
            ArenaView::Projected(scene) => {
                validate_projected_scene(scene, expected)?;
                Ok(Some(scene))
            }
        }
    }

    /// Lower all visible `<chart>` nodes in a widget arena for terminal rendering and scrubbing.
    pub fn lower_charts(
        &self,
        arena_id: u32,
        viewport_w: f32,
        viewport_h: f32,
    ) -> Result<Vec<ChartVectorLowering>, TuiSduiError> {
        let Some(w) = self.widgets.get(&arena_id) else {
            return Ok(Vec::new());
        };
        Ok(w.lower_charts(viewport_w, viewport_h)?)
    }

    /// Lower a `<math>` or `<diagram>` leaf node into its validated `LeafVectorScene` (`SDV1`).
    pub fn lower_leaf_scene(
        &self,
        arena_id: u32,
        node_idx: u16,
        font_size_pt: f32,
    ) -> Result<LeafVectorScene, TuiSduiError> {
        let node = self
            .widgets
            .get(&arena_id)
            .and_then(|w| w.nodes.get(usize::from(node_idx)))
            .or_else(|| {
                self.remotes
                    .get(&arena_id)
                    .and_then(|r| r.nodes.get(usize::from(node_idx)))
            })
            .ok_or(TuiSduiError::UnknownArena(arena_id))?;
        let bytes = lower_node_leaf_scene(node, font_size_pt)?;
        Ok(decode_sdv1(&bytes)?)
    }

    /// Decode the structural `MathBox` AST directly for 2D Unicode terminal math typesetting.
    pub fn raw_math_ast(&self, arena_id: u32, node_idx: u16) -> Option<MathBox> {
        let node = self
            .widgets
            .get(&arena_id)
            .and_then(|w| w.nodes.get(usize::from(node_idx)))
            .or_else(|| {
                self.remotes
                    .get(&arena_id)
                    .and_then(|r| r.nodes.get(usize::from(node_idx)))
            })?;
        if node.kind != NodeKind::Math {
            return None;
        }
        let bytes = node.attrs.iter().find_map(|a| match a {
            NodeAttr::MathAst(b) => Some(b.as_slice()),
            _ => None,
        })?;
        decode_math_ast(bytes).ok()
    }

    /// Optional URL hint projected on a `PreviewCard` node (`value` or `text` starting with http/https).
    pub fn preview_url(&self, arena_id: u32, node_idx: u16) -> Option<String> {
        let scene = match self.arena_view(arena_id) {
            ArenaView::Projected(s) => s,
            _ => return None,
        };
        let node = scene.nodes.iter().find(|n| n.node_idx == node_idx)?;
        for candidate in [
            node.value.as_deref(),
            Some(node.text.as_str()),
            node.label.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            if candidate.starts_with("http://") || candidate.starts_with("https://") {
                return Some(candidate.to_owned());
            }
        }
        None
    }

    /// Access underlying `RemoteRegion` (e.g. for offline `keep` snapshots or inspection).
    pub fn remote(&self, arena_id: u32) -> Option<&RemoteRegion> {
        self.remotes.get(&arena_id)
    }

    /// Access underlying `WidgetRegion`.
    pub fn widget(&self, arena_id: u32) -> Option<&WidgetRegion> {
        self.widgets.get(&arena_id)
    }
}

/// Fail-closed validation of a `ProjectedScene` against a [`TuiProfile`].
/// Enforces exact profile match, node ceiling (`512` sandboxed / `4096` first-party),
/// and refuses reserved unrendered node kinds (`Select`, `Tabs`, `TableView`, `Each`).
pub fn validate_projected_scene(
    scene: &ProjectedScene,
    expected: TuiProfile,
) -> Result<(), TuiSduiError> {
    if scene.profile != expected.profile_str() {
        return Err(TuiSduiError::ProfileMismatch);
    }
    if scene.nodes.len() > expected.max_nodes() {
        return Err(TuiSduiError::BudgetExceeded);
    }
    for node in &scene.nodes {
        match node.kind {
            NodeKind::Select | NodeKind::Tabs | NodeKind::TableView | NodeKind::Each => {
                return Err(TuiSduiError::InvalidData(format!(
                    "reserved unrendered node kind {:?}",
                    node.kind
                )));
            }
            NodeKind::ComponentIsland | NodeKind::DeferredSlot
                if expected == TuiProfile::Sandboxed =>
            {
                return Err(TuiSduiError::ProfileMismatch);
            }
            _ => {}
        }
    }
    Ok(())
}
