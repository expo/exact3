//! Hostless E7 digest, trace-parity, codegen-conformance, and honest promotion-gate
//! verification harness for Beta Packages Slice 3:
//! `@exact/auth-session`, `@exact/oauth`, `@exact/sign-in`, `@exact/local-auth`, and
//! `@exact/media` (LLP 1209.003 D1, LLP 1172.008 E2/E3/E7/E12).
//!
//! Hostless tests never fabricate `baked_release_driven_externally: true` receipts or
//! synthetic release symbol tables; every supported cell remains `DeclaredOnly` until an
//! externally driven baked release run produces a signed qualification receipt.
#![forbid(unsafe_code)]

use exact_module_door::lease::HostCoordinatorRegistry;
use exact_module_door::streams::LossTolerantRecord;
use exact_module_door::{
    Binding, CallContext, CallOrigin, ModuleDoor, PermissionState, SessionGrants,
};
use exact_module_doubles::{compare_door_traces, L1SessionHost, ReducerInput};
use exact_module_receipts::{
    verify_b1_promotion, HourlyModuleEvidence, QualificationKey, RequiredSliceCell,
    SliceQualificationStatus, SliceReceipt,
};
use exact_module_schema::codegen::{
    generate_kotlin, generate_rust, generate_swift6, generate_typescript_dts,
};
use exact_module_schema::digest::{
    sha256_hex, target_impl_digest, target_schema_digest, TargetImplInputs,
};
use exact_module_schema::support::{DeclaredSupportStatus, HostSupportTable};
use exact_module_schema::{ModuleSchema, ReceiptClass, Target};
use exact_pkg_oauth::native::Origin;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

const BETA_TARGETS: [Target; 3] = [Target::Ios, Target::Android, Target::Web];

struct BetaSlice3Spec {
    package_id: &'static str,
    dir: &'static str,
    slice: &'static str,
    swift_protocol: Option<&'static str>,
    kotlin_package: &'static str,
    kotlin_interface: Option<&'static str>,
    rust_native_rel: &'static str,
    swift_rel: Option<&'static str>,
    kotlin_rel: Option<&'static str>,
    web_rel: &'static str,
    web_test_rel: &'static str,
    web_forbidden_symbol: Option<&'static str>,
    web_declared_refusal: Option<&'static str>,
}

const SLICE3_SPECS: &[BetaSlice3Spec] = &[
    BetaSlice3Spec {
        package_id: "@exact/auth-session",
        dir: "auth-session",
        slice: "core",
        swift_protocol: Some("ExactAuthSessionCoreSlice"),
        kotlin_package: "exact.modules.exact_auth_session",
        kotlin_interface: Some("ExactAuthSessionCoreSlice"),
        rust_native_rel: "src/native.rs",
        swift_rel: Some("swift/ExactAuthSession.swift"),
        kotlin_rel: Some("android/ExactAuthSession.kt"),
        web_rel: "web/auth-session.mjs",
        web_test_rel: "web/auth-session.test.mjs",
        web_forbidden_symbol: None,
        web_declared_refusal: None,
    },
    BetaSlice3Spec {
        package_id: "@exact/oauth",
        dir: "oauth",
        slice: "protocol",
        swift_protocol: Some("ExactOauthProtocolSlice"),
        kotlin_package: "exact.modules.exact_oauth",
        kotlin_interface: Some("ExactOauthProtocolSlice"),
        rust_native_rel: "src/native.rs",
        swift_rel: Some("swift/ExactOAuth.swift"),
        kotlin_rel: Some("android/ExactOAuth.kt"),
        web_rel: "web/oauth.mjs",
        web_test_rel: "web/oauth.test.mjs",
        web_forbidden_symbol: None,
        web_declared_refusal: None,
    },
    BetaSlice3Spec {
        package_id: "@exact/sign-in",
        dir: "sign-in",
        slice: "apple",
        swift_protocol: Some("ExactSignInAppleSlice"),
        kotlin_package: "exact.modules.exact_sign_in",
        kotlin_interface: None,
        rust_native_rel: "src/native.rs",
        swift_rel: Some("swift/ExactSignIn.swift"),
        kotlin_rel: None,
        web_rel: "web/apple.mjs",
        web_test_rel: "web/sign-in.test.mjs",
        web_forbidden_symbol: Some("signInWithGoogle"),
        web_declared_refusal: None,
    },
    BetaSlice3Spec {
        package_id: "@exact/sign-in",
        dir: "sign-in",
        slice: "google",
        swift_protocol: Some("ExactSignInGoogleSlice"),
        kotlin_package: "exact.modules.exact_sign_in",
        kotlin_interface: Some("ExactSignInGoogleSlice"),
        rust_native_rel: "src/native.rs",
        swift_rel: Some("swift/ExactSignInGoogle.swift"),
        kotlin_rel: Some("android/ExactSignIn.kt"),
        web_rel: "web/google.mjs",
        web_test_rel: "web/sign-in.test.mjs",
        web_forbidden_symbol: Some("signInWithApple"),
        web_declared_refusal: None,
    },
    BetaSlice3Spec {
        package_id: "@exact/local-auth",
        dir: "local-auth",
        slice: "core",
        swift_protocol: Some("ExactLocalAuthCoreSlice"),
        kotlin_package: "exact.modules.exact_local_auth",
        kotlin_interface: Some("ExactLocalAuthCoreSlice"),
        rust_native_rel: "src/native.rs",
        swift_rel: Some("swift/ExactLocalAuth.swift"),
        kotlin_rel: Some("android/ExactLocalAuth.kt"),
        web_rel: "web/local-auth.mjs",
        web_test_rel: "web/local-auth.test.mjs",
        web_forbidden_symbol: None,
        web_declared_refusal: Some("Use @exact/passkeys for browser user verification."),
    },
    BetaSlice3Spec {
        package_id: "@exact/media",
        dir: "media",
        slice: "audio",
        swift_protocol: Some("ExactMediaAudioSlice"),
        kotlin_package: "exact.modules.exact_media",
        kotlin_interface: Some("ExactMediaAudioSlice"),
        rust_native_rel: "src/native.rs",
        swift_rel: Some("swift/ExactMedia.swift"),
        kotlin_rel: Some("android/ExactMedia.kt"),
        web_rel: "web/audio.mjs",
        web_test_rel: "web/media.test.mjs",
        web_forbidden_symbol: Some("takePhoto"),
        web_declared_refusal: None,
    },
    BetaSlice3Spec {
        package_id: "@exact/media",
        dir: "media",
        slice: "camera",
        swift_protocol: Some("ExactMediaCameraSlice"),
        kotlin_package: "exact.modules.exact_media",
        kotlin_interface: Some("ExactMediaCameraSlice"),
        rust_native_rel: "src/native.rs",
        swift_rel: Some("swift/ExactMediaCamera.swift"),
        kotlin_rel: Some("android/ExactMediaCamera.kt"),
        web_rel: "web/camera.mjs",
        web_test_rel: "web/media.test.mjs",
        web_forbidden_symbol: Some("startAudioRecording"),
        web_declared_refusal: None,
    },
];

// ============================================================================
// Test-only harness edges (zero production simulator code in package crates)
// ============================================================================

struct QualAuthSessionEdge {
    core: exact_pkg_auth_session::AuthSessionCore,
    granted_callbacks: BTreeSet<String>,
    destroyed: bool,
}

impl QualAuthSessionEdge {
    fn new(granted_callbacks: BTreeSet<String>) -> Self {
        Self {
            core: exact_pkg_auth_session::AuthSessionCore::default(),
            granted_callbacks,
            destroyed: false,
        }
    }
}

impl exact_pkg_auth_session::native::AuthSessionEdge for QualAuthSessionEdge {
    fn launch_sheet(
        &mut self,
        request_id: u64,
        req: &exact_pkg_auth_session::AuthSessionRequest,
        ctx: &CallContext,
    ) -> Result<String, exact_pkg_auth_session::AuthSessionError> {
        if self.destroyed {
            return Err(exact_pkg_auth_session::AuthSessionError::Destroyed);
        }
        let (callback_url, _) =
            self.core
                .begin(request_id, req.clone(), &self.granted_callbacks, ctx, None)?;
        let redirect = format!("{callback_url}?code=qual-auth-code&state={}", req.state);
        let verified = self.core.complete_redirect(request_id, &redirect)?;
        Ok(verified.callback_url)
    }

    fn cancel_active(&mut self, request_id: u64) {
        let _ = self.core.cancel(request_id);
    }

    fn destroy(&mut self) {
        self.destroyed = true;
        self.core.destroy();
    }

    fn is_destroyed(&self) -> bool {
        self.destroyed
    }
}

struct QualOAuthEdge {
    issuer: String,
    counter: u64,
}

impl QualOAuthEdge {
    fn new(issuer: impl Into<String>) -> Self {
        Self {
            issuer: issuer.into(),
            counter: 0,
        }
    }
}

impl exact_pkg_oauth::native::OAuthEdge for QualOAuthEdge {
    fn exchange_code(
        &mut self,
        _authorize_url: &str,
        code_verifier: &str,
        expected_state: &str,
        now_unix_secs: i64,
    ) -> Result<(BTreeMap<String, String>, exact_pkg_oauth::TokenSet), exact_pkg_oauth::OAuthError>
    {
        let _ = exact_pkg_oauth::pkce_s256_challenge(code_verifier)?;
        self.counter += 1;
        let mut params = BTreeMap::new();
        params.insert("state".into(), expected_state.into());
        params.insert("code".into(), format!("qual-code-{}", self.counter));
        params.insert("iss".into(), self.issuer.clone());
        Ok((
            params,
            exact_pkg_oauth::TokenSet {
                access_token: format!("qual-access-{}", self.counter),
                refresh_token: Some(format!("qual-refresh-{}", self.counter)),
                id_token: None,
                expires_at_secs: now_unix_secs + 3600,
                rotation_epoch: 0,
            },
        ))
    }

    fn exchange_refresh(
        &mut self,
        _token_endpoint: &str,
        _refresh_token: &str,
        now_unix_secs: i64,
    ) -> Result<exact_pkg_oauth::TokenSet, exact_pkg_oauth::OAuthError> {
        self.counter += 1;
        Ok(exact_pkg_oauth::TokenSet {
            access_token: format!("qual-access-rot-{}", self.counter),
            refresh_token: Some(format!("qual-refresh-rot-{}", self.counter)),
            id_token: None,
            expires_at_secs: now_unix_secs + 3600,
            rotation_epoch: 0,
        })
    }

    fn revoke_token(
        &mut self,
        _revocation_endpoint: &str,
        _token: &str,
    ) -> Result<(), exact_pkg_oauth::OAuthError> {
        Ok(())
    }

    fn destroy(&mut self) {}
}

#[derive(Default)]
struct QualSignInEdge {
    destroyed: bool,
    revoked_users: BTreeSet<String>,
}

impl exact_pkg_sign_in::native::SignInEdge for QualSignInEdge {
    fn present_apple(
        &mut self,
        _client_id: &str,
        hashed_nonce: &str,
    ) -> Result<exact_pkg_sign_in::SignInAssertion, exact_pkg_sign_in::SignInError> {
        Ok(exact_pkg_sign_in::SignInAssertion {
            provider: exact_pkg_sign_in::SignInProvider::Apple,
            identity_token: "qual-apple-jwt".into(),
            authorization_code: Some("qual-apple-code".into()),
            user_id: "apple-user-001".into(),
            hashed_nonce: hashed_nonce.into(),
        })
    }

    fn apple_credential_state(&self, user_id: &str) -> exact_pkg_sign_in::AppleCredentialState {
        if self.revoked_users.contains(user_id) {
            exact_pkg_sign_in::AppleCredentialState::Revoked
        } else {
            exact_pkg_sign_in::AppleCredentialState::Authorized
        }
    }

    fn present_google(
        &mut self,
        _client_id: &str,
        hashed_nonce: &str,
    ) -> Result<exact_pkg_sign_in::SignInAssertion, exact_pkg_sign_in::SignInError> {
        Ok(exact_pkg_sign_in::SignInAssertion {
            provider: exact_pkg_sign_in::SignInProvider::Google,
            identity_token: "qual-google-jwt".into(),
            authorization_code: None,
            user_id: "google-user-001".into(),
            hashed_nonce: hashed_nonce.into(),
        })
    }

    fn revoke_user(&mut self, user_id: &str) {
        self.revoked_users.insert(user_id.into());
    }

    fn destroy(&mut self) {
        self.destroyed = true;
        self.revoked_users.clear();
    }

    fn is_destroyed(&self) -> bool {
        self.destroyed
    }
}

struct QualLocalAuthEdge {
    caps: exact_pkg_local_auth::LocalAuthCapabilities,
    invalidated: bool,
}

impl Default for QualLocalAuthEdge {
    fn default() -> Self {
        Self {
            caps: exact_pkg_local_auth::LocalAuthCapabilities::evaluate(
                exact_pkg_local_auth::BiometricStrength::StrongClass3,
                true,
                exact_pkg_local_auth::EvaluationEnvironment::Device,
            ),
            invalidated: false,
        }
    }
}

impl exact_pkg_local_auth::AuthEvaluator for QualLocalAuthEdge {
    fn capabilities(&self) -> exact_pkg_local_auth::LocalAuthCapabilities {
        self.caps.clone()
    }

    fn evaluate_prompt(
        &self,
        reason: &str,
        _require_strong_for_secret: bool,
        ctx: &CallContext,
    ) -> Result<(), exact_pkg_local_auth::LocalAuthError> {
        if self.invalidated || reason.trim().is_empty() {
            return Err(exact_pkg_local_auth::LocalAuthError::UserCancelled);
        }
        if !ctx.foreground {
            return Err(exact_pkg_local_auth::LocalAuthError::ForegroundRequired);
        }
        if !ctx.user_activation && ctx.origin != CallOrigin::UserGesture {
            return Err(exact_pkg_local_auth::LocalAuthError::UserActivationRequired);
        }
        Ok(())
    }
}

impl exact_pkg_local_auth::native::LocalAuthEdge for QualLocalAuthEdge {
    fn invalidate(&mut self) {
        self.invalidated = true;
    }

    fn is_invalidated(&self) -> bool {
        self.invalidated
    }
}

mod betapkg_s3_media_edge;
use betapkg_s3_media_edge::QualMediaEdge;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("modules/")
        .parent()
        .expect("repo root")
        .to_path_buf()
}

fn packages_root() -> PathBuf {
    repo_root().join("modules").join("packages")
}

fn unique_schemas() -> Vec<ModuleSchema> {
    vec![
        exact_pkg_auth_session::schema(),
        exact_pkg_oauth::schema(),
        exact_pkg_sign_in::schema(),
        exact_pkg_local_auth::schema(),
        exact_pkg_media::schema(),
    ]
}

fn schema_for(package_id: &str) -> ModuleSchema {
    match package_id {
        "@exact/auth-session" => exact_pkg_auth_session::schema(),
        "@exact/oauth" => exact_pkg_oauth::schema(),
        "@exact/sign-in" => exact_pkg_sign_in::schema(),
        "@exact/local-auth" => exact_pkg_local_auth::schema(),
        "@exact/media" => exact_pkg_media::schema(),
        other => panic!("unexpected package {other}"),
    }
}

fn spec_for(package_id: &str, slice: &str) -> &'static BetaSlice3Spec {
    SLICE3_SPECS
        .iter()
        .find(|s| s.package_id == package_id && s.slice == slice)
        .unwrap_or_else(|| panic!("missing BetaSlice3Spec for {package_id}:{slice}"))
}

/// Checks whether a `HostSupportTable` Supported row applies to `(package_id, slice, target)`.
/// For `@exact/sign-in`, `apple` is not supported on Android (verified against `authorize_request`).
fn slice_supported_on_target(package_id: &str, slice: &str, target: Target) -> bool {
    if package_id == "@exact/sign-in" {
        let provider = match slice {
            "apple" => exact_pkg_sign_in::SignInProvider::Apple,
            "google" => exact_pkg_sign_in::SignInProvider::Google,
            other => panic!("unexpected @exact/sign-in slice {other}"),
        };
        let granted = BTreeSet::from(["probe-client".to_string()]);
        return exact_pkg_sign_in::authorize_request(
            provider,
            target,
            "probe-client",
            "probe-nonce-0123456789",
            &granted,
        )
        .is_ok();
    }
    true
}

fn read_non_empty(path: &Path) -> Vec<u8> {
    let bytes = std::fs::read(path)
        .unwrap_or_else(|e| panic!("missing native package artifact {}: {e}", path.display()));
    assert!(
        !bytes.is_empty(),
        "native package artifact {} must not be empty",
        path.display()
    );
    bytes
}

fn build_impl_inputs(
    spec: &BetaSlice3Spec,
    schema: &ModuleSchema,
    target: Target,
) -> TargetImplInputs {
    let pkg_dir = packages_root().join(spec.dir);
    let mut inputs = TargetImplInputs::default();

    inputs.rust_core_files.insert(
        "src/lib.rs".into(),
        read_non_empty(&pkg_dir.join("src/lib.rs")),
    );
    inputs.rust_core_files.insert(
        spec.rust_native_rel.into(),
        read_non_empty(&pkg_dir.join(spec.rust_native_rel)),
    );
    inputs.vendor_lockfiles.insert(
        "Cargo.lock".into(),
        read_non_empty(&repo_root().join("Cargo.lock")),
    );

    match target {
        Target::Ios => {
            let swift_rel = spec.swift_rel.unwrap_or_else(|| {
                panic!(
                    "missing Swift adapter for {}:{}",
                    spec.package_id, spec.slice
                )
            });
            let swift_protocol = spec.swift_protocol.unwrap_or_else(|| {
                panic!(
                    "missing Swift protocol for {}:{}",
                    spec.package_id, spec.slice
                )
            });
            let swift_bytes = read_non_empty(&pkg_dir.join(swift_rel));
            let swift_src = String::from_utf8(swift_bytes.clone()).unwrap();
            assert!(
                swift_src.contains(swift_protocol),
                "{swift_rel} must conform to generated {swift_protocol}"
            );
            inputs.impl_files.insert(swift_rel.into(), swift_bytes);
            let gen = generate_swift6(schema, spec.slice, "ExactModules").unwrap();
            assert!(gen.content.contains(swift_protocol));
            inputs
                .generated_bindings
                .insert(gen.relative_path, gen.content.into_bytes());
            inputs.compiler_sdk_tuple = "swift6-ios-simulator".into();
        }
        Target::Android => {
            let kotlin_rel = spec.kotlin_rel.unwrap_or_else(|| {
                panic!(
                    "missing Kotlin adapter for {}:{}",
                    spec.package_id, spec.slice
                )
            });
            let kotlin_interface = spec.kotlin_interface.unwrap_or_else(|| {
                panic!(
                    "missing Kotlin interface for {}:{}",
                    spec.package_id, spec.slice
                )
            });
            let kt_bytes = read_non_empty(&pkg_dir.join(kotlin_rel));
            let kt_src = String::from_utf8(kt_bytes.clone()).unwrap();
            assert!(
                kt_src.contains(&format!("package {}", spec.kotlin_package)),
                "{kotlin_rel} must declare generated package {}",
                spec.kotlin_package
            );
            assert!(
                kt_src.contains(kotlin_interface),
                "{kotlin_rel} must implement generated interface {kotlin_interface}"
            );
            inputs.impl_files.insert(kotlin_rel.into(), kt_bytes);
            let gen = generate_kotlin(schema, spec.slice).unwrap();
            assert!(gen.content.contains(kotlin_interface));
            inputs
                .generated_bindings
                .insert(gen.relative_path, gen.content.into_bytes());
            inputs.compiler_sdk_tuple = "kotlin-android-api35".into();
        }
        Target::Web => {
            let web_bytes = read_non_empty(&pkg_dir.join(spec.web_rel));
            let web_src = String::from_utf8(web_bytes.clone()).unwrap();
            assert!(
                web_src.contains("export function implementation("),
                "{} must export web host `implementation` entrypoint",
                spec.web_rel
            );
            if let Some(forbidden) = spec.web_forbidden_symbol {
                assert!(
                    !web_src.contains(forbidden),
                    "P9 slice isolation violation: {} must not contain unrelated symbol {forbidden}",
                    spec.web_rel
                );
            }
            inputs.impl_files.insert(spec.web_rel.into(), web_bytes);
            let gen = generate_typescript_dts(schema);
            inputs
                .generated_bindings
                .insert(gen.relative_path, gen.content.into_bytes());
            inputs.compiler_sdk_tuple = "web-esmodule-v1".into();
        }
        other => panic!("unsupported beta matrix target {other:?}"),
    }

    let rust_gen = generate_rust(schema, spec.slice).unwrap();
    inputs
        .generated_bindings
        .insert(rust_gen.relative_path, rust_gen.content.into_bytes());
    inputs
}

/// Runs live hostless L1-vs-Real door-alphabet trace parity across all 5 Slice 3 packages,
/// including ordered `@exact/media` `pcmTap` overrun `Gap` record parity between `L1SessionHost`
/// and `MediaNativeHost`.
fn verify_all_five_trace_parities() {
    // 1. @exact/auth-session
    {
        let mut grants = SessionGrants::default();
        grants.capabilities.insert("auth.callback".into());
        let mut cd = HostCoordinatorRegistry::default();
        let mut dd = ModuleDoor::new(
            1,
            1,
            Target::Ios,
            vec![exact_pkg_auth_session::schema()],
            grants.clone(),
            false,
        )
        .unwrap();
        dd.bind_package(
            exact_pkg_auth_session::PACKAGE_ID,
            "default",
            Binding::Double,
            BTreeSet::from(["core".into()]),
            true,
            PermissionState::Granted,
        )
        .unwrap();
        let mut l1 = L1SessionHost::new(
            exact_pkg_auth_session::PACKAGE_ID,
            "default",
            Binding::Double,
            exact_pkg_auth_session::AuthSessionReducer,
        );
        l1.call(
            &mut dd,
            &mut cd,
            "openAuthSession",
            BTreeMap::from([
                ("url".into(), json!("https://auth.exact.example/authorize")),
                ("callback".into(), json!("exactapp://auth/callback")),
                ("state".into(), json!("csrf-state-canonical-01")),
                ("ephemeral".into(), json!(true)),
            ]),
            1,
            CallOrigin::UserGesture,
            true,
            true,
            None,
        )
        .unwrap();
        dd.destroy(&mut cd);

        let mut cr = HostCoordinatorRegistry::default();
        let mut dr = ModuleDoor::new(
            2,
            1,
            Target::Ios,
            vec![exact_pkg_auth_session::schema()],
            grants,
            false,
        )
        .unwrap();
        dr.bind_package(
            exact_pkg_auth_session::PACKAGE_ID,
            "default",
            Binding::Real,
            BTreeSet::from(["core".into()]),
            true,
            PermissionState::Granted,
        )
        .unwrap();
        let mut native = exact_pkg_auth_session::native::AuthSessionNativeHost::new(
            QualAuthSessionEdge::new(BTreeSet::from(["exactapp://auth/callback".into()])),
            BTreeSet::from(["exactapp://auth/callback".into()]),
        );
        native.run_canonical_scenario(&mut dr, &mut cr).unwrap();
        compare_door_traces(dd.trace(), dr.trace()).unwrap();
    }

    // 2. @exact/oauth
    {
        let origin = Origin::new("https", "idp.exact.example", 443);
        let mut grants = SessionGrants::default();
        grants
            .url_origins
            .insert("net.fetch".into(), vec![origin.clone()]);
        let mut cd = HostCoordinatorRegistry::default();
        let mut dd = ModuleDoor::new(
            3,
            1,
            Target::Ios,
            vec![exact_pkg_oauth::schema()],
            grants.clone(),
            false,
        )
        .unwrap();
        dd.bind_package(
            exact_pkg_oauth::PACKAGE_ID,
            "default",
            Binding::Double,
            BTreeSet::from(["protocol".into()]),
            true,
            PermissionState::Granted,
        )
        .unwrap();
        let mut l1 = L1SessionHost::new(
            exact_pkg_oauth::PACKAGE_ID,
            "default",
            Binding::Double,
            exact_pkg_oauth::OAuthReducer,
        );
        l1.call(
            &mut dd,
            &mut cd,
            "signIn",
            BTreeMap::from([("issuer".into(), json!("https://idp.exact.example"))]),
            1,
            CallOrigin::App,
            false,
            true,
            None,
        )
        .unwrap();
        l1.call(
            &mut dd,
            &mut cd,
            "refresh",
            BTreeMap::from([("issuer".into(), json!("https://idp.exact.example"))]),
            1,
            CallOrigin::App,
            false,
            true,
            None,
        )
        .unwrap();
        dd.destroy(&mut cd);

        let mut cr = HostCoordinatorRegistry::default();
        let mut dr = ModuleDoor::new(
            4,
            1,
            Target::Ios,
            vec![exact_pkg_oauth::schema()],
            grants,
            false,
        )
        .unwrap();
        dr.bind_package(
            exact_pkg_oauth::PACKAGE_ID,
            "default",
            Binding::Real,
            BTreeSet::from(["protocol".into()]),
            true,
            PermissionState::Granted,
        )
        .unwrap();
        let cfg = exact_pkg_oauth::ProviderConfig {
            issuer: "https://idp.exact.example".into(),
            authorization_endpoint: "https://idp.exact.example/authorize".into(),
            token_endpoint: "https://idp.exact.example/token".into(),
            revocation_endpoint: Some("https://idp.exact.example/revoke".into()),
            end_session_endpoint: None,
            client_id: "notes-app".into(),
            redirect_uri: "exactapp://cb".into(),
            require_rfc9207_iss: true,
            allow_lan_dev_http: false,
        };
        let mut native = exact_pkg_oauth::native::OAuthNativeHost::new(
            cfg.clone(),
            QualOAuthEdge::new(&cfg.issuer),
            BTreeSet::from([origin]),
            1_700_000_000,
        );
        native.run_canonical_scenario(&mut dr, &mut cr).unwrap();
        compare_door_traces(dd.trace(), dr.trace()).unwrap();
    }

    // 3. @exact/sign-in
    {
        let mut grants = SessionGrants::default();
        grants.capabilities.insert("signin.apple".into());
        grants.capabilities.insert("signin.google".into());
        let mut cd = HostCoordinatorRegistry::default();
        let mut dd = ModuleDoor::new(
            5,
            1,
            Target::Ios,
            vec![exact_pkg_sign_in::schema()],
            grants.clone(),
            false,
        )
        .unwrap();
        dd.bind_package(
            exact_pkg_sign_in::PACKAGE_ID,
            "default",
            Binding::Double,
            BTreeSet::from(["apple".into(), "google".into()]),
            true,
            PermissionState::Granted,
        )
        .unwrap();
        let mut l1 = L1SessionHost::new(
            exact_pkg_sign_in::PACKAGE_ID,
            "default",
            Binding::Double,
            exact_pkg_sign_in::SignInReducer,
        );
        l1.call(
            &mut dd,
            &mut cd,
            "signInWithApple",
            BTreeMap::from([("nonce".into(), json!("fresh-apple-nonce-0123456789"))]),
            1,
            CallOrigin::UserGesture,
            true,
            true,
            None,
        )
        .unwrap();
        l1.call(
            &mut dd,
            &mut cd,
            "getAppleCredentialState",
            BTreeMap::from([("userId".into(), json!("apple-user-001"))]),
            1,
            CallOrigin::App,
            false,
            true,
            None,
        )
        .unwrap();
        l1.call(
            &mut dd,
            &mut cd,
            "signInWithGoogle",
            BTreeMap::from([("nonce".into(), json!("fresh-google-nonce-0123456789"))]),
            1,
            CallOrigin::UserGesture,
            true,
            true,
            None,
        )
        .unwrap();
        dd.destroy(&mut cd);

        let mut cr = HostCoordinatorRegistry::default();
        let mut dr = ModuleDoor::new(
            6,
            1,
            Target::Ios,
            vec![exact_pkg_sign_in::schema()],
            grants,
            false,
        )
        .unwrap();
        dr.bind_package(
            exact_pkg_sign_in::PACKAGE_ID,
            "default",
            Binding::Real,
            BTreeSet::from(["apple".into(), "google".into()]),
            true,
            PermissionState::Granted,
        )
        .unwrap();
        let mut native = exact_pkg_sign_in::native::SignInNativeHost::new(
            QualSignInEdge::default(),
            "com.exact.notes",
            "google-srv-1",
            BTreeSet::from(["com.exact.notes".into(), "google-srv-1".into()]),
        );
        native.run_canonical_scenario(&mut dr, &mut cr).unwrap();
        compare_door_traces(dd.trace(), dr.trace()).unwrap();
    }

    // 4. @exact/local-auth
    {
        let mut grants = SessionGrants::default();
        grants.capabilities.insert("local-auth".into());
        let mut cd = HostCoordinatorRegistry::default();
        let mut dd = ModuleDoor::new(
            7,
            1,
            Target::Ios,
            vec![exact_pkg_local_auth::schema()],
            grants.clone(),
            false,
        )
        .unwrap();
        dd.bind_package(
            exact_pkg_local_auth::PACKAGE_ID,
            "default",
            Binding::Double,
            BTreeSet::from(["core".into()]),
            true,
            PermissionState::Granted,
        )
        .unwrap();
        let mut l1 = L1SessionHost::new(
            exact_pkg_local_auth::PACKAGE_ID,
            "default",
            Binding::Double,
            exact_pkg_local_auth::LocalAuthReducer,
        );
        l1.call(
            &mut dd,
            &mut cd,
            "canAuthenticate",
            BTreeMap::new(),
            1,
            CallOrigin::App,
            false,
            true,
            None,
        )
        .unwrap();
        l1.call(
            &mut dd,
            &mut cd,
            "authenticate",
            BTreeMap::from([("reason".into(), json!("Unlock your notes"))]),
            1,
            CallOrigin::UserGesture,
            true,
            true,
            None,
        )
        .unwrap();
        dd.destroy(&mut cd);

        let mut cr = HostCoordinatorRegistry::default();
        let mut dr = ModuleDoor::new(
            8,
            1,
            Target::Ios,
            vec![exact_pkg_local_auth::schema()],
            grants,
            false,
        )
        .unwrap();
        dr.bind_package(
            exact_pkg_local_auth::PACKAGE_ID,
            "default",
            Binding::Real,
            BTreeSet::from(["core".into()]),
            true,
            PermissionState::Granted,
        )
        .unwrap();
        let mut native =
            exact_pkg_local_auth::native::LocalAuthNativeHost::new(QualLocalAuthEdge::default());
        native.run_canonical_scenario(&mut dr, &mut cr).unwrap();
        compare_door_traces(dd.trace(), dr.trace()).unwrap();
    }

    // 5. @exact/media (door trace parity + ordered `pcmTap` overrun `Gap` parity between L1 & Real)
    {
        let mut grants = SessionGrants::default();
        grants.capabilities.insert("media.microphone".into());
        grants.capabilities.insert("media.camera".into());
        let mut cd = HostCoordinatorRegistry::default();
        let mut dd = ModuleDoor::new(
            9,
            1,
            Target::Ios,
            vec![exact_pkg_media::schema()],
            grants.clone(),
            false,
        )
        .unwrap();
        dd.bind_package(
            exact_pkg_media::PACKAGE_ID,
            "default",
            Binding::Double,
            BTreeSet::from(["audio".into(), "camera".into()]),
            true,
            PermissionState::Granted,
        )
        .unwrap();
        let mut l1 = L1SessionHost::new(
            exact_pkg_media::PACKAGE_ID,
            "default",
            Binding::Double,
            exact_pkg_media::MediaReducer,
        );
        l1.call(
            &mut dd,
            &mut cd,
            "startAudioRecording",
            BTreeMap::new(),
            1,
            CallOrigin::App,
            false,
            true,
            None,
        )
        .unwrap();

        let chunks: Vec<exact_pkg_media::PcmChunk> = (1..=5)
            .map(|seq| exact_pkg_media::PcmChunk {
                seq,
                sample_rate_hz: 48_000,
                channels: 1,
                duration_ms: 20,
                peak_permille: 500,
            })
            .collect();

        // Feed the exact same 5-chunk ring-capacity-2 overrun sequence through L1SessionHost.
        l1.apply_input(
            &mut dd,
            &mut cd,
            ReducerInput::Stimulus {
                kind: "configurePcmRing".into(),
                payload: json!({ "capacity": 2 }),
            },
        )
        .unwrap();
        for chunk in &chunks {
            l1.apply_input(
                &mut dd,
                &mut cd,
                ReducerInput::Stimulus {
                    kind: "pcmChunk".into(),
                    payload: serde_json::to_value(chunk).unwrap(),
                },
            )
            .unwrap();
        }
        l1.apply_input(
            &mut dd,
            &mut cd,
            ReducerInput::StreamTick {
                stream_name: "pcmTap".into(),
            },
        )
        .unwrap();
        let l1_records: Vec<LossTolerantRecord<exact_pkg_media::PcmChunk>> = l1
            .emitted_stream_items
            .get("pcmTap")
            .expect("L1 pcmTap emitted records")
            .iter()
            .map(|v| serde_json::from_value(v.clone()).expect("valid LossTolerantRecord"))
            .collect();

        l1.call(
            &mut dd,
            &mut cd,
            "stopAudioRecording",
            BTreeMap::new(),
            1,
            CallOrigin::App,
            false,
            true,
            None,
        )
        .unwrap();
        l1.call(
            &mut dd,
            &mut cd,
            "takePhoto",
            BTreeMap::new(),
            1,
            CallOrigin::App,
            false,
            true,
            None,
        )
        .unwrap();
        dd.destroy(&mut cd);

        let mut cr = HostCoordinatorRegistry::default();
        let mut dr = ModuleDoor::new(
            10,
            1,
            Target::Ios,
            vec![exact_pkg_media::schema()],
            grants,
            false,
        )
        .unwrap();
        dr.bind_package(
            exact_pkg_media::PACKAGE_ID,
            "default",
            Binding::Real,
            BTreeSet::from(["audio".into(), "camera".into()]),
            true,
            PermissionState::Granted,
        )
        .unwrap();
        let temp_dir = std::env::temp_dir().join(format!("exact-e7-media-{}", std::process::id()));
        let mut native =
            exact_pkg_media::native::MediaNativeHost::new(QualMediaEdge::new(temp_dir.clone(), 2));
        native.set_clock(100);
        native.start_audio_recording(&mut dr, &mut cr, 1).unwrap();
        for chunk in &chunks {
            native.push_pcm_chunk(chunk.clone()).unwrap();
        }
        let native_records = native.drain_pcm_tap(8);
        assert_eq!(
            l1_records, native_records,
            "L1SessionHost and MediaNativeHost must emit identical ordered pcmTap Gap + Item records"
        );
        assert_eq!(native_records.len(), 3);
        assert_eq!(
            native_records[0],
            LossTolerantRecord::Gap {
                dropped_count: 3,
                first_lost_seq: 1,
                last_lost_seq: 3,
                delivery_seq: 1,
            }
        );

        let _ = native
            .stop_audio_recording(&mut dr, &mut cr, 1, 500)
            .unwrap();
        let _ = native.take_photo(&mut dr, &mut cr, 1, true).unwrap();
        let _ = native.destroy(&mut dr, &mut cr);
        let _ = std::fs::remove_dir_all(&temp_dir);
        compare_door_traces(dd.trace(), dr.trace()).unwrap();
    }
}

#[test]
fn betapkg_slice3_hostless_digests_parity_codegen_and_honest_declared_only_gate() {
    verify_all_five_trace_parities();

    let schemas = unique_schemas();
    let refs: Vec<&ModuleSchema> = schemas.iter().collect();
    let support_table = HostSupportTable::generate(&refs).unwrap();

    // Verify web test files exist and DeclaredRefusal web adapters mirror schema reasons.
    for spec in SLICE3_SPECS {
        let pkg_dir = packages_root().join(spec.dir);
        let _ = read_non_empty(&pkg_dir.join(spec.web_test_rel));

        if let Some(expected_reason) = spec.web_declared_refusal {
            let web_row = support_table
                .lookup(spec.package_id, "default", spec.slice, Target::Web)
                .expect("web support row");
            assert_eq!(
                web_row.status,
                DeclaredSupportStatus::DeclaredRefusal {
                    reason: expected_reason.into(),
                }
            );
            let web_js = String::from_utf8(read_non_empty(&pkg_dir.join(spec.web_rel))).unwrap();
            assert!(
                web_js.contains(expected_reason),
                "{} web adapter must mirror schema DeclaredRefusal reason",
                spec.package_id
            );
        }
    }

    // Derive ALL required Beta qualification cells directly from `HostSupportTable`!
    let mut required_cells = Vec::new();
    let mut hostless_non_baked_unattended = Vec::new();
    let mut hostless_non_baked_attended = Vec::new();

    for row in &support_table.rows {
        if !BETA_TARGETS.contains(&row.target) {
            continue;
        }
        if !matches!(row.status, DeclaredSupportStatus::Supported { .. }) {
            continue;
        }
        if !slice_supported_on_target(&row.package_id, &row.slice, row.target) {
            continue;
        }

        let spec = spec_for(&row.package_id, &row.slice);
        let schema = schema_for(&row.package_id);
        let schema_digest =
            target_schema_digest(&schema, &row.provider, &row.slice, row.target).unwrap();
        assert_eq!(schema_digest, row.target_schema_digest);

        let inputs = build_impl_inputs(spec, &schema, row.target);
        let impl_digest = target_impl_digest(&inputs);
        // Determinism check: identical inputs produce identical 64-hex digest.
        assert_eq!(impl_digest.len(), 64);
        assert_eq!(impl_digest, target_impl_digest(&inputs));

        // Sensitivity check: mutating Cargo.lock changes target_impl_digest.
        let mut mutated = inputs.clone();
        mutated
            .vendor_lockfiles
            .get_mut("Cargo.lock")
            .unwrap()
            .push(b'\n');
        assert_ne!(impl_digest, target_impl_digest(&mutated));

        required_cells.push(RequiredSliceCell {
            package_id: row.package_id.clone(),
            provider: row.provider.clone(),
            slice: row.slice.clone(),
            target: row.target,
            expected_impl_digest: impl_digest.clone(),
        });

        // Hostless test run truthfully reports `baked_release_driven_externally: false`.
        let hostless_receipt = SliceReceipt {
            package_id: row.package_id.clone(),
            key: QualificationKey {
                target_schema_digest: schema_digest,
                target_impl_digest: impl_digest,
                provider: row.provider.clone(),
                capability_slice: row.slice.clone(),
                target: row.target,
                os_version: "hostless".into(),
                suite_version: "1".into(),
                receipt_class: row.receipt_class,
            },
            passed: true,
            baked_release_driven_externally: false,
            destroy_verified: true,
            two_session_isolated: true,
            trace_parity_passed: true,
        };
        match row.receipt_class {
            ReceiptClass::Unattended => hostless_non_baked_unattended.push(hostless_receipt),
            ReceiptClass::Attended | ReceiptClass::PeripheralRig => {
                hostless_non_baked_attended.push(hostless_receipt)
            }
        }
    }

    assert_eq!(
        required_cells.len(),
        19,
        "3+3+2+3+2+3+3 = 19 supported Slice 3 cells derived from HostSupportTable (including @exact/sign-in google on iOS + Web and split P9 web slices)"
    );

    // Explicitly assert `@exact/sign-in:google` is present on all 3 targets (iOS, Android, Web).
    for expected_target in BETA_TARGETS {
        assert!(
            required_cells.iter().any(|c| {
                c.package_id == "@exact/sign-in"
                    && c.slice == "google"
                    && c.target == expected_target
            }),
            "missing @exact/sign-in:google cell for {expected_target:?}"
        );
    }

    // 1. With no external signed device receipts, every supported cell stays DeclaredOnly.
    let empty_evidence = HourlyModuleEvidence {
        commit: "betapkg-s3".into(),
        record_sha256: sha256_hex(b"hostless-no-external-receipts"),
        single_signer_verified: true,
        unattended_receipts: vec![],
        verified_attestations: vec![],
    };
    let empty_verdict = verify_b1_promotion(&support_table, &required_cells, &empty_evidence);
    assert!(!empty_verdict.admit_head_advance);
    for status in empty_verdict.statuses.values() {
        assert!(matches!(
            status,
            SliceQualificationStatus::DeclaredOnly { .. }
        ));
    }

    // 2. Hostless receipts (`baked_release_driven_externally: false`) MUST NOT promote cells!
    let hostless_evidence = HourlyModuleEvidence {
        commit: "betapkg-s3".into(),
        record_sha256: sha256_hex(b"hostless-non-baked"),
        single_signer_verified: true,
        unattended_receipts: hostless_non_baked_unattended,
        verified_attestations: hostless_non_baked_attended,
    };
    let hostless_verdict = verify_b1_promotion(&support_table, &required_cells, &hostless_evidence);
    assert!(!hostless_verdict.admit_head_advance);
    for status in hostless_verdict.statuses.values() {
        assert!(matches!(
            status,
            SliceQualificationStatus::DeclaredOnly { .. }
        ));
    }
}

#[test]
fn seeded_web_local_auth_reports_declared_refusal_and_impl_mutation_changes_digest() {
    let schema = exact_pkg_local_auth::schema();
    let support_table = HostSupportTable::generate(&[&schema]).unwrap();
    let spec = spec_for("@exact/local-auth", "core");

    // Seed 1: mutating a single byte of the Swift implementation invalidates target_impl_digest.
    let inputs = build_impl_inputs(spec, &schema, Target::Ios);
    let baseline = target_impl_digest(&inputs);
    let mut mutated = inputs.clone();
    mutated
        .impl_files
        .get_mut(spec.swift_rel.unwrap())
        .unwrap()
        .push(b' ');
    assert_ne!(baseline, target_impl_digest(&mutated));

    // Seed 2: requesting Target::Web for @exact/local-auth reports DeclaredRefusal.
    let web_required = vec![RequiredSliceCell {
        package_id: spec.package_id.into(),
        provider: "default".into(),
        slice: spec.slice.into(),
        target: Target::Web,
        expected_impl_digest: sha256_hex(b"web"),
    }];
    let evidence = HourlyModuleEvidence {
        commit: "betapkg-s3".into(),
        record_sha256: sha256_hex(b"record"),
        single_signer_verified: true,
        unattended_receipts: vec![],
        verified_attestations: vec![],
    };
    let web_verdict = verify_b1_promotion(&support_table, &web_required, &evidence);
    assert!(!web_verdict.admit_head_advance);
    assert!(matches!(
        web_verdict.statuses["@exact/local-auth:default:core:web"],
        SliceQualificationStatus::DeclaredRefusal { .. }
    ));
}

#[cfg(target_os = "macos")]
#[test]
fn swift6_slice3_adapters_typecheck_against_live_generated_protocols_with_warnings_as_errors() {
    use std::process::Command;

    let sdk_out = Command::new("xcrun")
        .args(["--sdk", "iphonesimulator", "--show-sdk-path"])
        .output();
    let Ok(sdk_out) = sdk_out else { return };
    if !sdk_out.status.success() {
        return;
    }

    let tmp = std::env::temp_dir().join(format!("exact-s3-swift6-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();

    let runtime_swift = repo_root().join("modules/apple-runtime/ExactModules.swift");
    let build_rt = Command::new("xcrun")
        .args([
            "--sdk",
            "iphonesimulator",
            "swiftc",
            "-swift-version",
            "6",
            "-enable-library-evolution",
            "-parse-as-library",
            "-target",
            "arm64-apple-ios17.0-simulator",
            "-emit-module",
            "-module-name",
            "ExactModules",
            "-emit-module-path",
        ])
        .arg(tmp.join("ExactModules.swiftmodule"))
        .arg(&runtime_swift)
        .output()
        .unwrap();
    assert!(
        build_rt.status.success(),
        "ExactModules build failed:\n{}",
        String::from_utf8_lossy(&build_rt.stderr)
    );

    let pairs: &[(&str, &str, &str)] = &[
        (
            "@exact/auth-session",
            "core",
            "auth-session/swift/ExactAuthSession.swift",
        ),
        ("@exact/oauth", "protocol", "oauth/swift/ExactOAuth.swift"),
        ("@exact/sign-in", "apple", "sign-in/swift/ExactSignIn.swift"),
        (
            "@exact/sign-in",
            "google",
            "sign-in/swift/ExactSignInGoogle.swift",
        ),
        (
            "@exact/local-auth",
            "core",
            "local-auth/swift/ExactLocalAuth.swift",
        ),
        ("@exact/media", "audio", "media/swift/ExactMedia.swift"),
        (
            "@exact/media",
            "camera",
            "media/swift/ExactMediaCamera.swift",
        ),
    ];

    for &(pkg, slice, impl_rel) in pairs {
        let schema = schema_for(pkg);
        let gen = generate_swift6(&schema, slice, "ExactModules").unwrap();
        let gen_path = tmp.join(format!(
            "{}_{slice}.swift",
            pkg.replace(['@', '/', '-'], "_")
        ));
        std::fs::write(&gen_path, &gen.content).unwrap();
        let impl_path = packages_root().join(impl_rel);

        let check = Command::new("xcrun")
            .args([
                "--sdk",
                "iphonesimulator",
                "swiftc",
                "-typecheck",
                "-swift-version",
                "6",
                "-warnings-as-errors",
                "-target",
                "arm64-apple-ios17.0-simulator",
                "-I",
            ])
            .arg(&tmp)
            .arg(&gen_path)
            .arg(&impl_path)
            .output()
            .unwrap();
        assert!(
            check.status.success(),
            "Swift 6 typecheck failed for {pkg}:{slice} ({impl_rel}):\n{}",
            String::from_utf8_lossy(&check.stderr)
        );
    }

    let _ = std::fs::remove_dir_all(&tmp);
}
