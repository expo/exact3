//! `@exact/local-auth`: Biometric / local device authentication cleanly paired with
//! `secret.keep` over immutable `CallContext` (LLP 1172.008.000 §3.3).
//!
//! Eliminates Apple's `context.origin` race, keeps simulator SecAccessControl workarounds
//! isolated from real device evaluation, and aligns Android Class-3 biometry reporting
//! with `protectSecret` / `unprotectSecret`.
#![forbid(unsafe_code)]

#[cfg(test)]
mod tests;

use exact_module_door::{CallContext, CallOrigin};
use exact_module_doubles::{L1Reducer, ReducerEffect, ReducerInput, ReducerState, StepEnv};
use exact_module_schema::*;
use serde::{Deserialize, Serialize};
use serde_json::json;

pub const PACKAGE_ID: &str = "@exact/local-auth";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BiometricStrength {
    None,
    /// Android Class 2 / convenience biometry — cannot gate Keystore crypto keys.
    WeakClass2,
    /// Android Class 3 Strong / Apple Secure Enclave Face ID & Touch ID / Windows Hello.
    StrongClass3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EvaluationEnvironment {
    Device,
    Simulator,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalAuthCapabilities {
    pub biometry: BiometricStrength,
    pub device_passcode_set: bool,
    pub can_protect_secrets: bool,
    pub environment: EvaluationEnvironment,
}

impl LocalAuthCapabilities {
    /// Aligns `can_protect_secrets` strictly with Class-3 strong biometry or passcode-backed
    /// Secure Enclave / Keystore access (never advertising protection on Class-2-only hardware).
    pub fn evaluate(
        biometry: BiometricStrength,
        device_passcode_set: bool,
        environment: EvaluationEnvironment,
    ) -> Self {
        let can_protect_secrets = biometry == BiometricStrength::StrongClass3
            || (environment == EvaluationEnvironment::Device && device_passcode_set);
        Self {
            biometry,
            device_passcode_set,
            can_protect_secrets,
            environment,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LocalAuthError {
    ForegroundRequired,
    UserActivationRequired,
    WeakBiometryRefused,
    UserCancelled,
    BiometryLockedOut,
    SecretUnavailable(String),
    NotFound,
}

/// Platform biometric prompt evaluator trait (real OS prompt or deterministic test evaluator).
pub trait AuthEvaluator {
    fn capabilities(&self) -> LocalAuthCapabilities;
    fn evaluate_prompt(
        &self,
        reason: &str,
        require_strong_for_secret: bool,
        ctx: &CallContext,
    ) -> Result<(), LocalAuthError>;
}

/// Host-backed protected secret store trait (Secure Enclave / Keychain / Android Keystore).
pub trait ProtectedSecretStore {
    fn read_secret(&self, key: &str) -> Result<Option<String>, String>;
    fn write_secret(&self, key: &str, value: Option<&str>) -> Result<(), String>;
}

/// Pairs local biometric authentication with `secret.keep` without host inversion
/// (LLP 1172.008.000 §3.3).
pub struct LocalAuthService<E: AuthEvaluator, S: ProtectedSecretStore> {
    evaluator: E,
    secrets: S,
}

impl<E: AuthEvaluator, S: ProtectedSecretStore> LocalAuthService<E, S> {
    pub fn new(evaluator: E, secrets: S) -> Self {
        Self { evaluator, secrets }
    }

    pub fn capabilities(&self) -> LocalAuthCapabilities {
        self.evaluator.capabilities()
    }

    fn verify_call_context(ctx: &CallContext) -> Result<(), LocalAuthError> {
        if !ctx.foreground {
            return Err(LocalAuthError::ForegroundRequired);
        }
        if !ctx.user_activation && ctx.origin != CallOrigin::UserGesture {
            return Err(LocalAuthError::UserActivationRequired);
        }
        Ok(())
    }

    pub fn authenticate(&self, reason: &str, ctx: &CallContext) -> Result<(), LocalAuthError> {
        Self::verify_call_context(ctx)?;
        self.evaluator.evaluate_prompt(reason, false, ctx)
    }

    /// Stores a secret gated behind Class-3 / Secure Enclave local auth.
    pub fn protect_secret(
        &self,
        key: &str,
        value: &str,
        reason: &str,
        ctx: &CallContext,
    ) -> Result<(), LocalAuthError> {
        Self::verify_call_context(ctx)?;
        let caps = self.evaluator.capabilities();
        if !caps.can_protect_secrets {
            return Err(LocalAuthError::WeakBiometryRefused);
        }
        self.evaluator.evaluate_prompt(reason, true, ctx)?;
        self.secrets
            .write_secret(key, Some(value))
            .map_err(LocalAuthError::SecretUnavailable)
    }

    /// Evaluates local auth using immutable `CallContext` before releasing a protected secret.
    pub fn unprotect_secret(
        &self,
        key: &str,
        reason: &str,
        ctx: &CallContext,
    ) -> Result<String, LocalAuthError> {
        Self::verify_call_context(ctx)?;
        let caps = self.evaluator.capabilities();
        if !caps.can_protect_secrets {
            return Err(LocalAuthError::WeakBiometryRefused);
        }
        self.evaluator.evaluate_prompt(reason, true, ctx)?;
        match self
            .secrets
            .read_secret(key)
            .map_err(LocalAuthError::SecretUnavailable)?
        {
            Some(v) => Ok(v),
            None => Err(LocalAuthError::NotFound),
        }
    }
}

pub fn schema() -> ModuleSchema {
    ModuleSchema {
        package_id: PACKAGE_ID.into(),
        kind: ModuleKind::FirstParty,
        version: "0.1.0".into(),
        doc: "Biometric and passcode local authentication paired cleanly with secret.keep.".into(),
        allowed_profiles: vec![],
        coordinators: vec![],
        shapes: vec![ShapeDecl {
            name: "LocalAuthCapabilities".into(),
            fields: vec![
                FieldDecl {
                    name: "biometry".into(),
                    ty: TypeRef::Named {
                        name: "BiometricStrength".into(),
                    },
                    optional: false,
                    doc: "Strongest available biometric tier.".into(),
                },
                FieldDecl {
                    name: "canProtectSecrets".into(),
                    ty: TypeRef::Bool,
                    optional: false,
                    doc: "Whether hardware-backed secret protection is available.".into(),
                },
            ],
            doc: "Hardware local authentication capabilities.".into(),
        }],
        enums: vec![EnumDecl {
            name: "BiometricStrength".into(),
            members: vec!["none".into(), "weak-class2".into(), "strong-class3".into()],
            doc: "Biometric authentication strength tier.".into(),
        }],
        slices: vec![SliceDecl {
            name: "core".into(),
            link_unit: "exact_pkg_local_auth_core".into(),
            shared_rust_core: Some("exact-pkg-local-auth".into()),
            host_services: vec![],
            grants: vec![GrantSpec::Capability {
                name: "local-auth".into(),
            }],
            contributions: vec![
                BundleContribution::InfoPlist {
                    key: "NSFaceIDUsageDescription".into(),
                    value: "Authenticate to protect sensitive data.".into(),
                },
                BundleContribution::AndroidPermission {
                    name: "android.permission.USE_BIOMETRIC".into(),
                },
            ],
            required_config_keys: vec![],
            doc: "Local biometric and passcode authentication.".into(),
        }],
        providers: vec![ProviderDecl {
            name: "default".into(),
            default_for_targets: vec![Target::Ios, Target::Macos, Target::Android, Target::Windows],
            targets: vec![
                TargetSupport {
                    target: Target::Ios,
                    supported: true,
                    min_os: None,
                    refusal_reason: None,
                    binding: Some("LocalAuthentication".into()),
                    predicates: vec![],
                    receipt_class: ReceiptClass::Attended,
                },
                TargetSupport {
                    target: Target::Macos,
                    supported: true,
                    min_os: None,
                    refusal_reason: None,
                    binding: Some("LocalAuthentication".into()),
                    predicates: vec![],
                    receipt_class: ReceiptClass::Attended,
                },
                TargetSupport {
                    target: Target::Android,
                    supported: true,
                    min_os: None,
                    refusal_reason: None,
                    binding: Some("AndroidXBiometricPrompt".into()),
                    predicates: vec![],
                    receipt_class: ReceiptClass::Attended,
                },
                TargetSupport {
                    target: Target::Windows,
                    supported: true,
                    min_os: None,
                    refusal_reason: None,
                    binding: Some("WindowsHelloUserConsentVerifier".into()),
                    predicates: vec![],
                    receipt_class: ReceiptClass::Attended,
                },
                TargetSupport {
                    target: Target::Web,
                    supported: false,
                    min_os: None,
                    refusal_reason: Some(
                        "Use @exact/passkeys for browser user verification.".into(),
                    ),
                    binding: None,
                    predicates: vec![],
                    receipt_class: ReceiptClass::Attended,
                },
                TargetSupport {
                    target: Target::Tvos,
                    supported: false,
                    min_os: None,
                    refusal_reason: Some("tvOS has no local biometric authentication.".into()),
                    binding: None,
                    predicates: vec![],
                    receipt_class: ReceiptClass::Attended,
                },
                TargetSupport {
                    target: Target::Linux,
                    supported: false,
                    min_os: None,
                    refusal_reason: Some("No uniform Linux biometric prompt API.".into()),
                    binding: None,
                    predicates: vec![],
                    receipt_class: ReceiptClass::Attended,
                },
            ],
            contributions: vec![],
            required_config_keys: vec![],
        }],
        operations: vec![
            OperationDecl {
                name: "canAuthenticate".into(),
                slice: "core".into(),
                affinity: ExecutionAffinity::Pool,
                sync_from_owner: false,
                args: vec![],
                result: TypeRef::Named {
                    name: "LocalAuthCapabilities".into(),
                },
                errors: vec![],
                resources: vec![],
                coordinators: vec![],
                contention: ContentionPolicy::Queue,
                retain_lease_across_callbacks: false,
                callbacks: vec![],
                durable: None,
                grants: vec![],
                requires_user_activation: false,
                requires_foreground: false,
                doc: "Inspect available biometric strength and secret protection support.".into(),
            },
            OperationDecl {
                name: "authenticate".into(),
                slice: "core".into(),
                affinity: ExecutionAffinity::Main,
                sync_from_owner: false,
                args: vec![FieldDecl {
                    name: "reason".into(),
                    ty: TypeRef::String {
                        max_bytes: Some(256),
                    },
                    optional: false,
                    doc: "Localized prompt message explaining why authentication is requested."
                        .into(),
                }],
                result: TypeRef::Bool,
                errors: vec!["UserCancelled".into(), "BiometryLockedOut".into()],
                resources: vec![ResourceKey::new(PACKAGE_ID, "prompt")],
                coordinators: vec![],
                contention: ContentionPolicy::Busy,
                retain_lease_across_callbacks: false,
                callbacks: vec![],
                durable: None,
                grants: vec![GrantSpec::Capability {
                    name: "local-auth".into(),
                }],
                requires_user_activation: true,
                requires_foreground: true,
                doc: "Prompt user for local biometric or passcode verification.".into(),
            },
        ],
        published_values: vec![],
        streams: vec![],
        views: vec![],
        activation_roots: vec![],
    }
}

#[derive(Clone, Default)]
pub struct LocalAuthReducer;

impl L1Reducer for LocalAuthReducer {
    fn initial_state(&self) -> ReducerState {
        ReducerState {
            session: json!({ "authenticatedCount": 0 }),
            durable: json!({ "biometry": "strong-class3" }),
        }
    }

    fn step(
        &self,
        state: &ReducerState,
        input: &ReducerInput,
        _env: &StepEnv,
    ) -> (ReducerState, Vec<ReducerEffect>) {
        let mut next = state.clone();
        match input {
            ReducerInput::Call {
                request_id,
                operation,
                ..
            } if operation == "canAuthenticate" => {
                let bio = state.durable["biometry"]
                    .as_str()
                    .unwrap_or("strong-class3")
                    .to_string();
                (
                    next,
                    vec![ReducerEffect::Reply {
                        request_id: *request_id,
                        result: Ok(json!({
                            "biometry": bio,
                            "canProtectSecrets": bio == "strong-class3",
                        })),
                    }],
                )
            }
            ReducerInput::Call {
                request_id,
                operation,
                ..
            } if operation == "authenticate" => {
                let count = next.session["authenticatedCount"].as_u64().unwrap_or(0) + 1;
                next.session["authenticatedCount"] = json!(count);
                (
                    next,
                    vec![ReducerEffect::Reply {
                        request_id: *request_id,
                        result: Ok(json!(true)),
                    }],
                )
            }
            _ => (next, vec![]),
        }
    }
}
