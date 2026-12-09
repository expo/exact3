//! `@exact/sign-in`: Explicit native Sign in with Apple and Sign in with Google
//! providers decoupled from passkey/FedCM members (LLP 1172.008.000 §3.3).
//!
//! Exposes separate removable capability slices (`apple` and `google`) so an app
//! using only Sign in with Apple links zero Google provider code or grants (P9).
#![forbid(unsafe_code)]

pub mod native;

#[cfg(test)]
mod tests;

use exact_module_doubles::{L1Reducer, ReducerEffect, ReducerInput, ReducerState, StepEnv};
use exact_module_schema::*;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

pub const PACKAGE_ID: &str = "@exact/sign-in";

/// Required by the `google` slice: the server (web) OAuth client the slice's grant names.
pub const GOOGLE_SERVER_CLIENT_ID_KEY: &str = "google.serverClientId";

/// Optional `google` slice key: the iOS OAuth client the default iOS presenter runs
/// `ASWebAuthenticationSession` under, through its reversed-client-id redirect. The schema
/// lists required keys only, so this key stays out of `required_config_keys`; without it the
/// default iOS presenter refuses the call and an injected bridge is unaffected.
pub const GOOGLE_IOS_CLIENT_ID_KEY: &str = "google.iosClientId";

/// The optional config keys each slice reads, beside its `required_config_keys`.
pub const OPTIONAL_CONFIG_KEYS: &[(&str, &str)] = &[("google", GOOGLE_IOS_CLIENT_ID_KEY)];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SignInProvider {
    Apple,
    Google,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AppleCredentialState {
    Authorized,
    Revoked,
    NotFound,
    Transferred,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignInAssertion {
    pub provider: SignInProvider,
    pub identity_token: String,
    pub authorization_code: Option<String>,
    pub user_id: String,
    pub hashed_nonce: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignInError {
    ClientIdGrantDenied {
        provider: SignInProvider,
        client_id: String,
    },
    NonceMismatch,
    InvalidNonce,
    Unavailable(String),
    UnsupportedOnTarget(Target),
}

/// Computes lowercase hex SHA-256 nonce digest expected by Apple (`ASAuthorizationAppleIDRequest`)
/// and Android Google `GetGoogleIdOption`.
pub fn hash_nonce_sha256_hex(raw_nonce: &str) -> Result<String, SignInError> {
    if raw_nonce.len() < 16 || raw_nonce.len() > 256 {
        return Err(SignInError::InvalidNonce);
    }
    let digest = Sha256::digest(raw_nonce.as_bytes());
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    Ok(out)
}

/// Authorizes a Sign in with Apple or Google request against per-provider client-ID grants.
pub fn authorize_request(
    provider: SignInProvider,
    target: Target,
    client_id: &str,
    raw_nonce: &str,
    granted_client_ids: &BTreeSet<String>,
) -> Result<String, SignInError> {
    match (provider, target) {
        (SignInProvider::Apple, Target::Ios | Target::Macos | Target::Tvos | Target::Web) => {}
        (SignInProvider::Google, Target::Android | Target::Ios | Target::Web) => {}
        _ => return Err(SignInError::UnsupportedOnTarget(target)),
    }
    if client_id.is_empty() || !granted_client_ids.contains(client_id) {
        return Err(SignInError::ClientIdGrantDenied {
            provider,
            client_id: client_id.into(),
        });
    }
    hash_nonce_sha256_hex(raw_nonce)
}

/// Verifies that the returned assertion's hashed nonce matches the raw nonce generated for the flow.
pub fn verify_assertion_nonce(
    raw_nonce: &str,
    assertion: &SignInAssertion,
) -> Result<(), SignInError> {
    let expected = hash_nonce_sha256_hex(raw_nonce)?;
    if assertion.hashed_nonce != expected {
        return Err(SignInError::NonceMismatch);
    }
    Ok(())
}

pub fn schema() -> ModuleSchema {
    ModuleSchema {
        package_id: PACKAGE_ID.into(),
        kind: ModuleKind::FirstParty,
        version: "0.1.0".into(),
        doc: "Explicit native Sign in with Apple and Sign in with Google providers.".into(),
        allowed_profiles: vec![],
        coordinators: vec![],
        shapes: vec![ShapeDecl {
            name: "SignInCredential".into(),
            fields: vec![
                FieldDecl {
                    name: "provider".into(),
                    ty: TypeRef::Named {
                        name: "SignInProvider".into(),
                    },
                    optional: false,
                    doc: "Identity provider that issued the credential.".into(),
                },
                FieldDecl {
                    name: "identityToken".into(),
                    ty: TypeRef::String {
                        max_bytes: Some(16384),
                    },
                    optional: false,
                    doc: "Signed OIDC identity JWT.".into(),
                },
                FieldDecl {
                    name: "userId".into(),
                    ty: TypeRef::String {
                        max_bytes: Some(256),
                    },
                    optional: false,
                    doc: "Stable provider subject identifier.".into(),
                },
            ],
            doc: "Verified native sign-in assertion.".into(),
        }],
        enums: vec![
            EnumDecl {
                name: "SignInProvider".into(),
                members: vec!["apple".into(), "google".into()],
                doc: "Explicit native sign-in providers (never coupled to passkeys).".into(),
            },
            EnumDecl {
                name: "AppleCredentialState".into(),
                members: vec![
                    "authorized".into(),
                    "revoked".into(),
                    "not-found".into(),
                    "transferred".into(),
                ],
                doc: "ASAuthorizationAppleIDProvider credential state.".into(),
            },
        ],
        slices: vec![
            SliceDecl {
                name: "apple".into(),
                link_unit: "exact_pkg_sign_in_apple".into(),
                shared_rust_core: Some("exact-pkg-sign-in".into()),
                host_services: vec![],
                grants: vec![GrantSpec::Capability {
                    name: "signin.apple".into(),
                }],
                contributions: vec![BundleContribution::Entitlement {
                    key: "com.apple.developer.applesignin".into(),
                    value: "Default".into(),
                    privileged: false,
                }],
                required_config_keys: vec!["apple.clientId".into()],
                doc: "Native Sign in with Apple capability slice.".into(),
            },
            SliceDecl {
                name: "google".into(),
                link_unit: "exact_pkg_sign_in_google".into(),
                shared_rust_core: Some("exact-pkg-sign-in".into()),
                host_services: vec![],
                grants: vec![GrantSpec::Capability {
                    name: "signin.google".into(),
                }],
                contributions: vec![],
                required_config_keys: vec![GOOGLE_SERVER_CLIENT_ID_KEY.into()],
                doc: "Native Sign in with Google capability slice. Optional config key \
                      google.iosClientId names the iOS OAuth client the default iOS \
                      presenter needs."
                    .into(),
            },
        ],
        providers: vec![ProviderDecl {
            name: "default".into(),
            default_for_targets: vec![
                Target::Ios,
                Target::Macos,
                Target::Tvos,
                Target::Android,
                Target::Web,
            ],
            targets: vec![
                TargetSupport {
                    target: Target::Ios,
                    supported: true,
                    min_os: None,
                    refusal_reason: None,
                    binding: Some("AppleAndGoogleSignIn".into()),
                    predicates: vec![],
                    receipt_class: ReceiptClass::Attended,
                },
                TargetSupport {
                    target: Target::Macos,
                    supported: true,
                    min_os: None,
                    refusal_reason: None,
                    binding: Some("AppleSignIn".into()),
                    predicates: vec![],
                    receipt_class: ReceiptClass::Attended,
                },
                TargetSupport {
                    target: Target::Tvos,
                    supported: true,
                    min_os: None,
                    refusal_reason: None,
                    binding: Some("AppleSignIn".into()),
                    predicates: vec![],
                    receipt_class: ReceiptClass::Attended,
                },
                TargetSupport {
                    target: Target::Android,
                    supported: true,
                    min_os: None,
                    refusal_reason: Some(
                        "Sign in with Apple is not offered on Android; Android serves the google slice.".into(),
                    ),
                    binding: Some("GoogleCredentialManager".into()),
                    predicates: vec![SupportPredicate {
                        field: SLICE_PREDICATE.into(),
                        allowed_values: vec!["google".into()],
                    }],
                    receipt_class: ReceiptClass::Attended,
                },
                TargetSupport {
                    target: Target::Web,
                    supported: true,
                    min_os: None,
                    refusal_reason: None,
                    binding: Some("WebSignIn".into()),
                    predicates: vec![],
                    receipt_class: ReceiptClass::Attended,
                },
                TargetSupport {
                    target: Target::Linux,
                    supported: false,
                    min_os: None,
                    refusal_reason: Some("Use @exact/oauth on Linux.".into()),
                    binding: None,
                    predicates: vec![],
                    receipt_class: ReceiptClass::Attended,
                },
                TargetSupport {
                    target: Target::Windows,
                    supported: false,
                    min_os: None,
                    refusal_reason: Some("Use @exact/oauth on Windows.".into()),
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
                name: "signInWithApple".into(),
                slice: "apple".into(),
                affinity: ExecutionAffinity::Main,
                sync_from_owner: false,
                args: vec![FieldDecl {
                    name: "nonce".into(),
                    ty: TypeRef::String {
                        max_bytes: Some(256),
                    },
                    optional: false,
                    doc: "Fresh single-use nonce.".into(),
                }],
                result: TypeRef::Named {
                    name: "SignInCredential".into(),
                },
                errors: vec!["Cancelled".into(), "NonceMismatch".into()],
                resources: vec![ResourceKey::new(PACKAGE_ID, "apple-sheet")],
                coordinators: vec![],
                contention: ContentionPolicy::Busy,
                retain_lease_across_callbacks: false,
                callbacks: vec![],
                durable: None,
                grants: vec![GrantSpec::Capability {
                    name: "signin.apple".into(),
                }],
                requires_user_activation: true,
                requires_foreground: true,
                doc: "Present native Sign in with Apple sheet.".into(),
            },
            OperationDecl {
                name: "getAppleCredentialState".into(),
                slice: "apple".into(),
                affinity: ExecutionAffinity::Pool,
                sync_from_owner: false,
                args: vec![FieldDecl {
                    name: "userId".into(),
                    ty: TypeRef::String {
                        max_bytes: Some(256),
                    },
                    optional: false,
                    doc: "Previously returned Apple user identifier.".into(),
                }],
                result: TypeRef::Named {
                    name: "AppleCredentialState".into(),
                },
                errors: vec![],
                resources: vec![],
                coordinators: vec![],
                contention: ContentionPolicy::Queue,
                retain_lease_across_callbacks: false,
                callbacks: vec![],
                durable: None,
                grants: vec![GrantSpec::Capability {
                    name: "signin.apple".into(),
                }],
                requires_user_activation: false,
                requires_foreground: false,
                doc: "Query ASAuthorizationAppleIDProvider credential state.".into(),
            },
            OperationDecl {
                name: "signInWithGoogle".into(),
                slice: "google".into(),
                affinity: ExecutionAffinity::Main,
                sync_from_owner: false,
                args: vec![FieldDecl {
                    name: "nonce".into(),
                    ty: TypeRef::String {
                        max_bytes: Some(256),
                    },
                    optional: false,
                    doc: "Fresh single-use nonce.".into(),
                }],
                result: TypeRef::Named {
                    name: "SignInCredential".into(),
                },
                errors: vec!["Cancelled".into(), "NonceMismatch".into()],
                resources: vec![ResourceKey::new(PACKAGE_ID, "google-sheet")],
                coordinators: vec![],
                contention: ContentionPolicy::Busy,
                retain_lease_across_callbacks: false,
                callbacks: vec![],
                durable: None,
                grants: vec![GrantSpec::Capability {
                    name: "signin.google".into(),
                }],
                requires_user_activation: true,
                requires_foreground: true,
                doc: "Present native Google CredentialManager / Sign-In sheet.".into(),
            },
        ],
        published_values: vec![],
        streams: vec![],
        views: vec![],
        activation_roots: vec![],
    }
}

#[derive(Clone, Default)]
pub struct SignInReducer;

impl L1Reducer for SignInReducer {
    fn initial_state(&self) -> ReducerState {
        ReducerState {
            session: json!({}),
            durable: json!({ "appleState": "authorized" }),
        }
    }

    fn step(
        &self,
        state: &ReducerState,
        input: &ReducerInput,
        _env: &StepEnv,
    ) -> (ReducerState, Vec<ReducerEffect>) {
        let next = state.clone();
        match input {
            ReducerInput::Call {
                request_id,
                operation,
                ..
            } if operation == "signInWithApple" => (
                next,
                vec![ReducerEffect::Reply {
                    request_id: *request_id,
                    result: Ok(json!({
                        "provider": "apple",
                        "identityToken": "double-apple-jwt",
                        "userId": "apple-user-001",
                    })),
                }],
            ),
            ReducerInput::Call {
                request_id,
                operation,
                ..
            } if operation == "getAppleCredentialState" => (
                next,
                vec![ReducerEffect::Reply {
                    request_id: *request_id,
                    result: Ok(state.durable["appleState"].clone()),
                }],
            ),
            ReducerInput::Call {
                request_id,
                operation,
                ..
            } if operation == "signInWithGoogle" => (
                next,
                vec![ReducerEffect::Reply {
                    request_id: *request_id,
                    result: Ok(json!({
                        "provider": "google",
                        "identityToken": "double-google-jwt",
                        "userId": "google-user-001",
                    })),
                }],
            ),
            _ => (next, vec![]),
        }
    }
}
