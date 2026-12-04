//! Symmetric target provenance and universal fail-closed transfer law (LLP 1201 S5).
//!
//! Enforces `target_evidence = min(walk_evidence, transfer_evidence)` across
//! Rust artifacts, JS engines, storage models, and geometry oracles.
use serde::Serialize;

/// Strength of the transfer relation from the verified artifact/engine to shipped targets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum TransferEvidence {
    None,
    SampledParity,
    Exact,
}

/// UI runtime engine used during verification.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case", tag = "kind")]
pub enum UiEngineKind {
    Interim,
    Core { version: String },
}

/// Rust artifact actually executed during verification.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum RustArtifactKind {
    None,
    NativeAudited,
    WebBakeWasm,
    NativeUnqualified,
    WasmiStandIn,
}

/// Rust artifact shipped to a deployment target.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum RustTarget {
    Native,
    WebBakeWasm,
}

/// JavaScript runtime used during verification.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case", tag = "kind")]
pub enum JsEngineKind {
    None,
    ShippedNative { name: String, deterministic_envelope: bool },
    BrowserWorker { name: String, deterministic_envelope: bool },
    ExactJsSim { ledger_digest: String },
}

/// JavaScript engine shipped to a deployment target.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum JsTarget {
    NativeShipped,
    WebBrowser,
    ExactJs,
}

/// Storage durability model used during verification.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum StorageModelKind {
    None,
    DurabilityHonestDouble,
    UnqualifiedMemory,
}

/// Geometry and text-layout oracle used during verification.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case", tag = "kind")]
pub enum GeometryOracle {
    InterimMonospace,
    CoreLayoutBox { shaper: String },
    BrowserDomPixels,
    NativeHostAx,
}

/// Declared effect tier of a reached data source or actor (LLP 1201 D2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum EffectTier {
    Pure,
    DeterministicActor,
    External,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ActorLanguage {
    Rust,
    TypeScript,
}

/// Per-actor provenance recorded on a receipt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ActorProvenance {
    pub name: String,
    pub tier: EffectTier,
    pub language: ActorLanguage,
    pub qualified_determinism: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assumed_protocols: Vec<String>,
}

/// Result of assessing whether verification evidence transfers cleanly to shipped targets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransferAssessment {
    pub evidence: TransferEvidence,
    pub gaps: Vec<String>,
}

/// Provenance reported by a pluggable external backend simulator (LLP 1203 D5).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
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

/// Symmetric provenance across UI engine, Rust, JS, storage, geometry, and external sims
/// (LLP 1201 D5, LLP 1203 D5).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Provenance {
    pub ui_engine: UiEngineKind,
    pub rust_verified_on: RustArtifactKind,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rust_shipped_targets: Vec<RustTarget>,
    pub js_verified_on: JsEngineKind,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub js_shipped_targets: Vec<JsTarget>,
    pub storage_model: StorageModelKind,
    pub geometry_oracle: GeometryOracle,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actors: Vec<ActorProvenance>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_sim: Option<ExternalSimProvenance>,
    /// True when a sampled differential parity suite passed against the shipped targets.
    /// Admits an accelerator as `Tested`, never lifting `Exhaustive` across targets.
    pub sampled_parity_held: bool,
    /// True only when every explored path in the bounded domain was replayed on shipped targets.
    pub all_paths_replayed_on_targets: bool,
}

impl Provenance {
    /// Evaluates transfer strength and collects every unmet target or determinism gap.
    pub fn transfer_assessment(&self) -> TransferAssessment {
        let mut engine_gaps = Vec::new();
        let mut soundness_gaps = Vec::new();

        for target in &self.rust_shipped_targets {
            match (target, self.rust_verified_on) {
                (RustTarget::Native, RustArtifactKind::NativeAudited) => {}
                (RustTarget::WebBakeWasm, RustArtifactKind::WebBakeWasm) => {}
                (RustTarget::Native, RustArtifactKind::NativeUnqualified) => {
                    soundness_gaps.push("native Rust crate lacks closed determinism audit".into());
                }
                (RustTarget::Native, RustArtifactKind::WasmiStandIn) => {
                    engine_gaps.push("native Rust target verified only via wasmi stand-in".into());
                }
                (RustTarget::Native, _) => {
                    engine_gaps
                        .push("native Rust target not verified on native audited crate".into());
                }
                (RustTarget::WebBakeWasm, _) => {
                    engine_gaps
                        .push("web-bake wasm target not verified on shipped wasm module".into());
                }
            }
        }

        for target in &self.js_shipped_targets {
            match (target, &self.js_verified_on) {
                (
                    JsTarget::NativeShipped,
                    JsEngineKind::ShippedNative { deterministic_envelope: true, .. },
                ) => {}
                (
                    JsTarget::WebBrowser,
                    JsEngineKind::BrowserWorker { deterministic_envelope: true, .. },
                ) => {}
                (JsTarget::ExactJs, JsEngineKind::ExactJsSim { .. }) => {}
                (
                    JsTarget::NativeShipped,
                    JsEngineKind::ShippedNative { deterministic_envelope: false, .. },
                ) => {
                    soundness_gaps
                        .push("shipped native JS engine lacks determinism envelope".into());
                }
                (
                    JsTarget::WebBrowser,
                    JsEngineKind::BrowserWorker { deterministic_envelope: false, .. },
                ) => {
                    soundness_gaps
                        .push("browser worker JS engine lacks determinism envelope".into());
                }
                (JsTarget::NativeShipped, JsEngineKind::ExactJsSim { .. }) => {
                    engine_gaps.push("native JS target verified only on exact-js simulator".into());
                }
                (JsTarget::WebBrowser, JsEngineKind::ExactJsSim { .. }) => {
                    engine_gaps
                        .push("browser JS target verified only on exact-js simulator".into());
                }
                (JsTarget::NativeShipped, _) => {
                    engine_gaps
                        .push("native JS target not verified on shipped native JS engine".into());
                }
                (JsTarget::WebBrowser, _) => {
                    engine_gaps
                        .push("browser JS target not verified on browser worker engine".into());
                }
                (JsTarget::ExactJs, _) => {
                    engine_gaps.push("exact-js target not verified on exact-js engine".into());
                }
            }
        }

        if self.storage_model == StorageModelKind::UnqualifiedMemory {
            soundness_gaps.push("unqualified memory store ignores Durability".into());
        }

        for actor in &self.actors {
            if actor.tier == EffectTier::DeterministicActor && !actor.qualified_determinism {
                soundness_gaps.push(format!("actor `{}` lacks qualified determinism", actor.name));
            }
            if actor.tier == EffectTier::External && actor.assumed_protocols.is_empty() {
                soundness_gaps.push(format!(
                    "external boundary `{}` has no qualified protocol double",
                    actor.name
                ));
            }
        }

        if let Some(ext) = &self.external_sim {
            if ext.name.trim().is_empty() {
                soundness_gaps.push("external simulator provenance is missing a name".into());
            }
            if !ext.frozen_clock {
                soundness_gaps.push(format!(
                    "external simulator `{}` does not guarantee a strictly frozen virtual clock",
                    ext.name
                ));
            }
        }

        let mut gaps = soundness_gaps.clone();
        if !self.all_paths_replayed_on_targets {
            gaps.extend(engine_gaps.iter().cloned());
        }

        let evidence = if gaps.is_empty() {
            TransferEvidence::Exact
        } else if self.sampled_parity_held && soundness_gaps.is_empty() {
            TransferEvidence::SampledParity
        } else {
            TransferEvidence::None
        };

        TransferAssessment { evidence, gaps }
    }
}
