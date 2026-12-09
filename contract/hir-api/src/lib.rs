//! W3 leaf interface crate for the Format-7-only Contract Slate middle end
//! (`LLP 1226.000` D2.1, `LLP 1228.003` D2).
//!
//! Fixes non-positional identities (`ModuleId`, `DefId`, `LocalAnchor`), phase-typed
//! expression IDs (`HirExprId`), shared immutable types (`Ty`, `Resolution`), explicit
//! P12 design contexts (`DesignInput` / `DesignOutputs`), compositional accessibility
//! summaries (`ComponentA11ySummary`), content-addressed `ModuleInterface`, and the
//! SHA-256 `InputLedger` with zero `thread_local!` statics.

#![forbid(unsafe_code)]

use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// Dense index of a parsed `.contract` module inside a `CompilerSession`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ModuleId(pub u32);

/// Top-level declaration kind for line-independent [`DefId`] identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum DeclKind {
    Component = 0,
    Type = 1,
    Source = 2,
    Collection = 3,
    PureFn = 4,
    Style = 5,
    Context = 6,
    Operation = 7,
    Fragment = 8,
}

/// Line-independent declaration identity (`LLP 1226.000` D2.2).
///
/// Inserting or reordering unrelated declarations in a file never shifts any
/// existing declaration's `DefId`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DefId {
    pub module: ModuleId,
    pub kind: DeclKind,
    pub name: String,
}

impl DefId {
    pub fn new(module: ModuleId, kind: DeclKind, name: impl Into<String>) -> Self {
        Self {
            module,
            kind,
            name: name.into(),
        }
    }

    /// Deterministic non-positional 32-bit anchor derived from `(module, kind, name)`.
    pub fn stable_hash32(&self) -> u32 {
        let mut h = Sha256::new();
        h.update(self.module.0.to_le_bytes());
        h.update([self.kind as u8]);
        h.update((self.name.len() as u32).to_le_bytes());
        h.update(self.name.as_bytes());
        let d = h.finalize();
        u32::from_le_bytes([d[0], d[1], d[2], d[3]])
    }
}

/// Stable intra-component anchor identity (`LLP 1226.000` D2.2).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LocalAnchor {
    /// Declared member name (`state`, `derive`, `def`, `load`, `send`, `fragment`, `style`).
    Named(String),
    /// Explicit `#id` anchor on a view node or component call site.
    ExplicitId(String),
    /// Unique unnamed call site of `target_def` under `parent_anchor`.
    CallSite {
        parent_anchor: String,
        target_def: u32,
    },
}

impl LocalAnchor {
    /// Deterministic non-positional `u32` anchor ID for `ComponentUsesRow.anchor_id`.
    pub fn anchor_id(&self) -> u32 {
        let mut h = Sha256::new();
        match self {
            Self::Named(n) => {
                h.update([0]);
                h.update(n.as_bytes());
            }
            Self::ExplicitId(id) => {
                h.update([1]);
                h.update(id.as_bytes());
            }
            Self::CallSite {
                parent_anchor,
                target_def,
            } => {
                h.update([2]);
                h.update(parent_anchor.as_bytes());
                h.update([0]);
                h.update(target_def.to_le_bytes());
            }
        }
        let d = h.finalize();
        u32::from_le_bytes([d[0], d[1], d[2], d[3]])
    }
}

/// Source byte span inside a module (`UTF-8` byte offsets).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Span {
    pub module: ModuleId,
    pub start: u32,
    pub end: u32,
}

impl Span {
    pub const fn new(module: ModuleId, start: u32, end: u32) -> Self {
        Self { module, start, end }
    }
}

/// Dense phase-typed expression handle inside typed HIR (distinct from closed `DefIr`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct HirExprId(pub u32);

/// Checked Contract Slate static type (`LLP 1225.000` D4, D5, D7).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Ty {
    /// Checked `i53` integer (`±(2^53 - 1)`).
    Int,
    /// Quarantined finite binary64 float (`-0.0 -> +0.0`, banned from keys/URLs/scrutinees).
    Float,
    Bool,
    /// Unicode scalar string.
    Str,
    Unit,
    Null,
    /// Opaque view-only color value (unreadable from Behavioral IR).
    Color,
    /// Opaque view-only style handle (unreadable from Behavioral IR).
    Style,
    /// Allowlisted URL string (`https:`, `http:`, `mailto:`, `tel:`, relative).
    Url,
    /// Nominal branded scalarset identifier (`id` or `Id<Brand>`).
    Id(String),
    Option(Box<Ty>),
    List(Box<Ty>),
    Record(Vec<(String, Ty)>),
    Named(String),
    Event(Vec<Ty>),
    /// Typed async `load` handle carrying its payload type `T` (`LLP 1229.005` D1.2).
    Load(Box<Ty>),
    /// Typed async `send` handle carrying its parameter types and reply type `R` (`LLP 1229.005` D1.2).
    Send(Vec<Ty>, Box<Ty>),
    /// Dev-only bidirectional typed hole (`?`), refused at release lowering choke point.
    Hole,
}

impl Ty {
    /// Whether `self` is permitted as a `for ... key=...` key, URL param, or `match` scrutinee
    /// (`LLP 1225.000` D7: `float` is statically banned!).
    pub fn allowed_as_key(&self) -> bool {
        match self {
            Self::Int | Self::Bool | Self::Str | Self::Id(_) | Self::Named(_) => true,
            Self::Record(fields) => fields.iter().all(|(_, ty)| ty.allowed_as_key()),
            Self::Float
            | Self::Unit
            | Self::Null
            | Self::Color
            | Self::Style
            | Self::Url
            | Self::Option(_)
            | Self::List(_)
            | Self::Event(_)
            | Self::Load(_)
            | Self::Send(_, _)
            | Self::Hole => false,
        }
    }

    /// Encode this type deterministically into a SHA-256 hasher.
    pub fn hash_into(&self, h: &mut Sha256) {
        match self {
            Self::Int => h.update([1]),
            Self::Float => h.update([2]),
            Self::Bool => h.update([3]),
            Self::Str => h.update([4]),
            Self::Unit => h.update([5]),
            Self::Null => h.update([6]),
            Self::Color => h.update([7]),
            Self::Style => h.update([8]),
            Self::Url => h.update([9]),
            Self::Id(b) => {
                h.update([10]);
                hash_str(h, b);
            }
            Self::Option(inner) => {
                h.update([11]);
                inner.hash_into(h);
            }
            Self::List(inner) => {
                h.update([12]);
                inner.hash_into(h);
            }
            Self::Record(fields) => {
                h.update([13]);
                h.update((fields.len() as u32).to_le_bytes());
                for (k, v) in fields {
                    hash_str(h, k);
                    v.hash_into(h);
                }
            }
            Self::Named(n) => {
                h.update([14]);
                hash_str(h, n);
            }
            Self::Event(params) => {
                h.update([15]);
                h.update((params.len() as u32).to_le_bytes());
                for p in params {
                    p.hash_into(h);
                }
            }
            Self::Hole => h.update([16]),
            Self::Load(inner) => {
                h.update([17]);
                inner.hash_into(h);
            }
            Self::Send(params, reply) => {
                h.update([18]);
                h.update((params.len() as u32).to_le_bytes());
                for p in params {
                    p.hash_into(h);
                }
                reply.hash_into(h);
            }
        }
    }
}

/// Name resolution target for an expression identifier in typed HIR.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Resolution {
    State(u32),
    Derive(u32),
    Prop(u32),
    Param(u32),
    Local(u32),
    Load(u32),
    Send(u32),
    Action(u32),
    Event(u32),
    Context(u32),
    Def(u32),
    Builtin(String),
    Unresolved,
}

/// Guard-derivation polarity for a component event prop (`LLP 1225.000` D3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum GuardPolarity {
    None = 0,
    Disabled = 1,
    ReadOnly = 2,
}

/// Per-slot-outlet accessibility contract (`LLP 1226.000` D2.3, D6).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OutletA11yContract {
    /// Whether this outlet renders inside an interactive ancestor (e.g. `button`, `link`).
    pub inside_interactive: bool,
    /// Whether this outlet renders inside an `a11y-merge=true` container.
    pub inside_a11y_merge: bool,
    /// Whether this outlet refuses `for` (`Each`) loops inside any fill projected into it.
    pub rejects_each: bool,
    /// Whether text inside a fill projected into this outlet contributes to an enclosing control's label.
    pub contributes_label: bool,
}

/// Compositional accessibility summary for one `ComponentDef` (`LLP 1226.000` D6).
///
/// Computed once bottom-up per component in `O(|component|)` so `exact check` and
/// `exact build` enforce identical mandatory accessibility refusals with zero flattening.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ComponentA11ySummary {
    pub own_contains_interactive: bool,
    pub own_contains_each: bool,
    pub own_has_label: bool,
    pub outlets: BTreeMap<u16, OutletA11yContract>,
}

impl ComponentA11ySummary {
    pub fn hash_into(&self, h: &mut Sha256) {
        h.update([
            u8::from(self.own_contains_interactive),
            u8::from(self.own_contains_each),
            u8::from(self.own_has_label),
        ]);
        h.update((self.outlets.len() as u32).to_le_bytes());
        for (&ord, c) in &self.outlets {
            h.update(ord.to_le_bytes());
            h.update([
                u8::from(c.inside_interactive),
                u8::from(c.inside_a11y_merge),
                u8::from(c.rejects_each),
                u8::from(c.contributes_label),
            ]);
        }
    }
}

/// Interprocedural pure-function summary included in [`ModuleInterface`] (`LLP 1226.000` D2.3).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FnSummary {
    pub pure: bool,
    pub total: bool,
    pub param_count: u16,
    /// Bitset of parameters whose values may walk or depend on own list state.
    pub own_list_param_mask: u64,
    /// Optional statically proved integer bounds `(min, max)` on return value.
    pub int_range: Option<(i64, i64)>,
}

impl FnSummary {
    pub fn hash_into(&self, h: &mut Sha256) {
        h.update([u8::from(self.pure), u8::from(self.total)]);
        h.update(self.param_count.to_le_bytes());
        h.update(self.own_list_param_mask.to_le_bytes());
        match self.int_range {
            Some((lo, hi)) => {
                h.update([1]);
                h.update(lo.to_le_bytes());
                h.update(hi.to_le_bytes());
            }
            None => h.update([0]),
        }
    }
}

/// Public signature of one exported component inside [`ModuleInterface`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComponentInterface {
    pub name: String,
    pub exported: bool,
    pub props: Vec<(String, Ty)>,
    pub events: Vec<(String, Vec<Ty>, GuardPolarity)>,
    pub slots: Vec<(u16, Vec<Ty>)>,
    /// Bitset of prop ordinals whose value flows into a `load` gate or `load` argument
    /// (`LLP 1227.003` D2.3: enforces optimistic-slot-in-load refusal across component boundaries).
    pub prop_flows_to_load: u64,
    pub a11y: ComponentA11ySummary,
}

impl ComponentInterface {
    pub fn hash_into(&self, h: &mut Sha256) {
        hash_str(h, &self.name);
        h.update([u8::from(self.exported)]);
        h.update((self.props.len() as u32).to_le_bytes());
        for (pn, pt) in &self.props {
            hash_str(h, pn);
            pt.hash_into(h);
        }
        h.update((self.events.len() as u32).to_le_bytes());
        for (en, tys, pol) in &self.events {
            hash_str(h, en);
            h.update([*pol as u8]);
            h.update((tys.len() as u32).to_le_bytes());
            for t in tys {
                t.hash_into(h);
            }
        }
        h.update((self.slots.len() as u32).to_le_bytes());
        for (ord, tys) in &self.slots {
            h.update(ord.to_le_bytes());
            h.update((tys.len() as u32).to_le_bytes());
            for t in tys {
                t.hash_into(h);
            }
        }
        h.update(self.prop_flows_to_load.to_le_bytes());
        self.a11y.hash_into(h);
    }
}

/// Externally visible summary of a single compiled module (`LLP 1226.000` D2.3).
///
/// Two versions of a module with identical [`ModuleInterface::interface_hash`] never
/// force re-checking or re-lowering of importing modules!
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModuleInterface {
    pub module: ModuleId,
    pub types: BTreeMap<String, Ty>,
    pub components: BTreeMap<String, ComponentInterface>,
    pub pure_fns: BTreeMap<String, (Vec<Ty>, Ty, FnSummary)>,
    pub capabilities: BTreeSet<String>,
}

impl ModuleInterface {
    /// Content-addressed SHA-256 digest covering every externally visible fact
    /// (types, component signatures, `prop_flows_to_load`, `ComponentA11ySummary`,
    /// `FnSummary`, and transitive capabilities).
    pub fn interface_hash(&self) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(b"EXACT_SLATE_MOD_IFACE_V1");
        h.update((self.types.len() as u32).to_le_bytes());
        for (name, ty) in &self.types {
            hash_str(&mut h, name);
            ty.hash_into(&mut h);
        }
        h.update((self.components.len() as u32).to_le_bytes());
        for (name, comp) in &self.components {
            hash_str(&mut h, name);
            comp.hash_into(&mut h);
        }
        h.update((self.pure_fns.len() as u32).to_le_bytes());
        for (name, (params, ret, summary)) in &self.pure_fns {
            hash_str(&mut h, name);
            h.update((params.len() as u32).to_le_bytes());
            for p in params {
                p.hash_into(&mut h);
            }
            ret.hash_into(&mut h);
            summary.hash_into(&mut h);
        }
        h.update((self.capabilities.len() as u32).to_le_bytes());
        for cap in &self.capabilities {
            hash_str(&mut h, cap);
        }
        h.finalize().into()
    }
}

/// Explicit immutable Forma design inputs threaded through compilation (`P12`: zero `thread_local!`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DesignInput {
    pub tokens: BTreeMap<String, String>,
    pub styles: BTreeMap<String, BTreeMap<String, String>>,
    pub icons: BTreeMap<String, String>,
}

impl DesignInput {
    pub fn digest(&self) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(b"EXACT_SLATE_DESIGN_INPUT_V1");
        for (k, v) in &self.tokens {
            hash_str(&mut h, k);
            hash_str(&mut h, v);
        }
        for (s, props) in &self.styles {
            hash_str(&mut h, s);
            for (k, v) in props {
                hash_str(&mut h, k);
                hash_str(&mut h, v);
            }
        }
        for (k, v) in &self.icons {
            hash_str(&mut h, k);
            hash_str(&mut h, v);
        }
        h.finalize().into()
    }
}

/// Explicit mutable per-compile design accumulators (`P12`: zero `thread_local!`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DesignOutputs {
    pub used_tokens: BTreeSet<String>,
    pub used_icons: BTreeSet<String>,
    pub diagnostics: Vec<String>,
}

/// Recorded state of one input path in [`InputLedger`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputState {
    /// File existed with this exact SHA-256 content digest.
    Present([u8; 32]),
    /// File or directory entry was probed and did not exist (negative lookup!).
    Absent,
}

/// Content-addressed SHA-256 input ledger for race-free dev publication (`LLP 1226.000` D2.3).
///
/// Tracks every read `.contract`, `.forma`, locale table, asset, and negative lookup by
/// SHA-256 digest (never relying solely on file length or filesystem `mtime`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InputLedger {
    entries: BTreeMap<PathBuf, InputState>,
}

impl InputLedger {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record a file's raw UTF-8/binary bytes under `path`.
    pub fn record_bytes(&mut self, path: impl Into<PathBuf>, bytes: &[u8]) -> [u8; 32] {
        let digest: [u8; 32] = Sha256::digest(bytes).into();
        self.entries
            .insert(path.into(), InputState::Present(digest));
        digest
    }

    /// Record a negative lookup (e.g. absent `app.forma` or absent locale table).
    pub fn record_absent(&mut self, path: impl Into<PathBuf>) {
        self.entries.insert(path.into(), InputState::Absent);
    }

    /// Read a file from disk and record its presence or absence atomically.
    pub fn read_file(&mut self, path: &Path) -> Option<Vec<u8>> {
        match std::fs::read(path) {
            Ok(bytes) => {
                self.record_bytes(path, &bytes);
                Some(bytes)
            }
            Err(_) => {
                self.record_absent(path);
                None
            }
        }
    }

    /// All recorded paths and their states.
    pub fn entries(&self) -> &BTreeMap<PathBuf, InputState> {
        &self.entries
    }

    /// Deterministic check against an in-memory virtual filesystem snapshot (sleep-free!).
    /// Returns the first path whose presence or SHA-256 content changed, if any.
    pub fn first_changed_in_memory(
        &self,
        snapshot: &BTreeMap<PathBuf, Vec<u8>>,
    ) -> Option<PathBuf> {
        for (path, expected) in &self.entries {
            let current = match snapshot.get(path) {
                Some(bytes) => InputState::Present(Sha256::digest(bytes).into()),
                None => InputState::Absent,
            };
            if current != *expected {
                return Some(path.clone());
            }
        }
        None
    }

    /// Check against real disk at publication time (catching overlapping saves!).
    pub fn first_changed_on_disk(&self) -> Option<PathBuf> {
        for (path, expected) in &self.entries {
            let current = match std::fs::read(path) {
                Ok(bytes) => InputState::Present(Sha256::digest(&bytes).into()),
                Err(_) => InputState::Absent,
            };
            if current != *expected {
                return Some(path.clone());
            }
        }
        None
    }

    /// Combined SHA-256 over the entire ledger.
    pub fn combined_digest(&self) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(b"EXACT_SLATE_INPUT_LEDGER_V1");
        for (path, state) in &self.entries {
            hash_str(&mut h, &path.to_string_lossy());
            match state {
                InputState::Present(d) => {
                    h.update([1]);
                    h.update(d);
                }
                InputState::Absent => h.update([0]),
            }
        }
        h.finalize().into()
    }
}

fn hash_str(h: &mut Sha256, s: &str) {
    h.update((s.len() as u32).to_le_bytes());
    h.update(s.as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_positional_def_id_and_anchor_stability() {
        let a = DefId::new(ModuleId(0), DeclKind::Component, "Card");
        let b = DefId::new(ModuleId(0), DeclKind::Component, "Card");
        let other = DefId::new(ModuleId(0), DeclKind::Component, "Header");
        assert_eq!(a.stable_hash32(), b.stable_hash32());
        assert_ne!(a.stable_hash32(), other.stable_hash32());
        assert_ne!(
            LocalAnchor::ExplicitId("save".into()).anchor_id(),
            LocalAnchor::Named("save".into()).anchor_id()
        );
    }

    #[test]
    fn seeded_interface_hash_catches_fn_summary_a11y_and_prop_flows_to_load_changes() {
        let mut iface = ModuleInterface::default();
        iface.components.insert(
            "Card".into(),
            ComponentInterface {
                name: "Card".into(),
                exported: false,
                props: vec![("title".into(), Ty::Str)],
                events: vec![("save".into(), vec![], GuardPolarity::Disabled)],
                slots: vec![(0, vec![])],
                prop_flows_to_load: 0,
                a11y: ComponentA11ySummary {
                    own_contains_interactive: false,
                    own_contains_each: false,
                    own_has_label: true,
                    outlets: BTreeMap::new(),
                },
            },
        );
        iface.pure_fns.insert(
            "double".into(),
            (
                vec![Ty::Int],
                Ty::Int,
                FnSummary {
                    pure: true,
                    total: true,
                    param_count: 1,
                    own_list_param_mask: 0,
                    int_range: Some((0, 100)),
                },
            ),
        );
        let h0 = iface.interface_hash();

        // Seed 1: changing `prop_flows_to_load` MUST bust `interface_hash`.
        let mut s1 = iface.clone();
        s1.components.get_mut("Card").unwrap().prop_flows_to_load = 1;
        assert_ne!(h0, s1.interface_hash());

        // Seed 2: changing `ComponentA11ySummary` MUST bust `interface_hash`.
        let mut s2 = iface.clone();
        s2.components
            .get_mut("Card")
            .unwrap()
            .a11y
            .own_contains_interactive = true;
        assert_ne!(h0, s2.interface_hash());

        // Seed 3: changing `FnSummary` bounds MUST bust `interface_hash`.
        let mut s3 = iface.clone();
        s3.pure_fns.get_mut("double").unwrap().2.int_range = Some((0, 200));
        assert_ne!(h0, s3.interface_hash());
    }

    #[test]
    fn seeded_input_ledger_catches_overlapping_edits_and_added_locale_tables() {
        let mut ledger = InputLedger::new();
        let app = PathBuf::from("app.contract");
        let locale_fr = PathBuf::from("strings/fr.json");
        ledger.record_bytes(&app, b"component Hello:\n  view:\n    text \"Hi\"\n");
        ledger.record_absent(&locale_fr);

        let mut snap = BTreeMap::new();
        snap.insert(
            app.clone(),
            b"component Hello:\n  view:\n    text \"Hi\"\n".to_vec(),
        );
        assert_eq!(ledger.first_changed_in_memory(&snap), None);

        // Seed 1: same byte length overlapping edit ("Hi" -> "Yo") MUST be caught by SHA-256!
        let mut edited = snap.clone();
        edited.insert(
            app.clone(),
            b"component Hello:\n  view:\n    text \"Yo\"\n".to_vec(),
        );
        assert_eq!(ledger.first_changed_in_memory(&edited), Some(app.clone()));

        // Seed 2: adding previously absent locale table `strings/fr.json` MUST be caught!
        let mut with_locale = snap.clone();
        with_locale.insert(locale_fr.clone(), b"{\"hello\":\"Bonjour\"}".to_vec());
        assert_eq!(
            ledger.first_changed_in_memory(&with_locale),
            Some(locale_fr)
        );
    }

    #[test]
    fn seeded_float_key_refusal_and_zero_thread_local_gate() {
        assert!(!Ty::Float.allowed_as_key());
        assert!(Ty::Int.allowed_as_key());
        assert!(Ty::Str.allowed_as_key());
        assert!(Ty::Id("Note".into()).allowed_as_key());
        let src = include_str!("lib.rs");
        // Verify P12 invariant: zero thread_local macro invocations in production code.
        let needle = concat!("thread_local", "!");
        let has_tl = src.lines().any(|line| {
            let t = line.trim();
            !t.starts_with("//") && t.contains(needle)
        });
        assert!(
            !has_tl,
            "P12 violation: thread_local static found in contract/hir-api"
        );
    }
}
