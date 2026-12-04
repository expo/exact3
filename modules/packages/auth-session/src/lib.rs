//! `@exact/auth-session`: System-browser authentication sessions extracted from core
//! runner globals (LLP 1172.008.000 §1.2, §3.3).
//!
//! Covers Apple `ASWebAuthenticationSession`, Android Auth Tab / Custom Tabs with
//! `ephemeral` + loopback, and Web popup callback flows.
#![forbid(unsafe_code)]

#[cfg(test)]
mod tests;

use exact_module_door::{CallContext, CallOrigin};
use exact_module_doubles::{L1Reducer, ReducerEffect, ReducerInput, ReducerState, StepEnv};
use exact_module_schema::*;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};

pub const PACKAGE_ID: &str = "@exact/auth-session";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthSessionRequest {
    pub auth_url: String,
    pub callback_url: String,
    pub state: String,
    pub ephemeral: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthSessionResult {
    pub callback_url: String,
    pub code: Option<String>,
    pub state: String,
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuthSessionError {
    Destroyed,
    Busy,
    GrantDenied(String),
    InvalidUrl(String),
    UserActivationRequired,
    StateMismatch { expected: String, actual: String },
    CallbackMismatch { expected: String, actual: String },
    Cancelled,
    Loopback(String),
}

/// Validates that `auth_url` uses HTTPS (or localhost HTTP for dev) and `callback_url`
/// matches one of the session's granted `auth.callback` URIs.
pub fn validate_request(
    req: &AuthSessionRequest,
    granted_callbacks: &BTreeSet<String>,
    ctx: &CallContext,
) -> Result<(), AuthSessionError> {
    if !ctx.user_activation && ctx.origin != CallOrigin::UserGesture {
        return Err(AuthSessionError::UserActivationRequired);
    }
    if req.state.trim().is_empty() || req.state.len() > 512 {
        return Err(AuthSessionError::InvalidUrl(
            "auth session requires non-empty state <= 512 bytes".into(),
        ));
    }
    let url_lc = req.auth_url.to_ascii_lowercase();
    let allowed_auth_scheme = url_lc.starts_with("https://")
        || url_lc.starts_with("http://127.0.0.1:")
        || url_lc.starts_with("http://localhost:")
        || url_lc.starts_with("http://[::1]:");
    if !allowed_auth_scheme {
        return Err(AuthSessionError::InvalidUrl(format!(
            "auth URL must use https or loopback http: {}",
            req.auth_url
        )));
    }
    let matched = granted_callbacks
        .iter()
        .any(|grant| callback_matches_grant(&req.callback_url, grant));
    if !matched {
        return Err(AuthSessionError::GrantDenied(format!(
            "auth.callback grant missing for {}",
            req.callback_url
        )));
    }
    Ok(())
}

/// Exact scheme + authority + path prefix match for an `auth.callback` grant, supporting
/// dynamic loopback ports (`http://127.0.0.1:<port>/...`).
pub fn callback_matches_grant(callback: &str, grant: &str) -> bool {
    if callback == grant {
        return true;
    }
    if let Some(grant_path) = grant.strip_prefix("http://127.0.0.1") {
        if let Some(rest) = callback.strip_prefix("http://127.0.0.1:") {
            if let Some((port_str, cb_path)) = rest.split_once('/') {
                if port_str.parse::<u16>().is_ok() {
                    let normalized = format!("/{cb_path}");
                    return normalized == grant_path
                        || (grant_path.is_empty() && normalized == "/");
                }
            }
        }
    }
    false
}

/// Parses a returned redirect URL and verifies callback base and CSRF `state` match.
pub fn verify_callback_redirect(
    expected_callback: &str,
    expected_state: &str,
    redirect_url: &str,
) -> Result<AuthSessionResult, AuthSessionError> {
    let base = redirect_url
        .split(['?', '#'])
        .next()
        .unwrap_or(redirect_url);
    if base != expected_callback {
        return Err(AuthSessionError::CallbackMismatch {
            expected: expected_callback.into(),
            actual: base.into(),
        });
    }
    let query = redirect_url
        .split_once('?')
        .map(|(_, q)| q.split('#').next().unwrap_or(q))
        .unwrap_or("");
    let params = parse_query(query);
    let actual_state = params.get("state").cloned().unwrap_or_default();
    if actual_state != expected_state {
        return Err(AuthSessionError::StateMismatch {
            expected: expected_state.into(),
            actual: actual_state,
        });
    }
    Ok(AuthSessionResult {
        callback_url: redirect_url.into(),
        code: params.get("code").cloned(),
        state: actual_state,
        error: params.get("error").cloned(),
    })
}

fn parse_query(query: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        map.insert(percent_decode(k), percent_decode(v));
    }
    map
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(if bytes[i] == b'+' { b' ' } else { bytes[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Active single-flight auth session handle paired with an optional local
/// loopback callback listener (Android loopback / dev flow).
#[derive(Default)]
pub struct AuthSessionCore {
    destroyed: bool,
    active_request: Option<ActiveAuth>,
}

struct ActiveAuth {
    request_id: u64,
    callback_url: String,
    state: String,
    ephemeral: bool,
    loopback: Option<(TcpListener, SocketAddr)>,
}

impl AuthSessionCore {
    /// Starts a single-flight auth session; binds a real loopback TCP listener
    /// on `127.0.0.1:0` when `bind_loopback_path` is provided.
    pub fn begin(
        &mut self,
        request_id: u64,
        mut req: AuthSessionRequest,
        granted_callbacks: &BTreeSet<String>,
        ctx: &CallContext,
        bind_loopback_path: Option<&str>,
    ) -> Result<(String, Option<SocketAddr>), AuthSessionError> {
        if self.destroyed {
            return Err(AuthSessionError::Destroyed);
        }
        if self.active_request.is_some() {
            return Err(AuthSessionError::Busy);
        }
        let mut loopback = None;
        let mut loopback_addr = None;
        if let Some(path) = bind_loopback_path {
            let listener = TcpListener::bind(("127.0.0.1", 0))
                .map_err(|e| AuthSessionError::Loopback(e.to_string()))?;
            let addr = listener
                .local_addr()
                .map_err(|e| AuthSessionError::Loopback(e.to_string()))?;
            let normalized = if path.starts_with('/') {
                path.to_string()
            } else {
                format!("/{path}")
            };
            req.callback_url = format!("http://127.0.0.1:{}{}", addr.port(), normalized);
            loopback = Some((listener, addr));
            loopback_addr = Some(addr);
        }
        if let Err(err) = validate_request(&req, granted_callbacks, ctx) {
            drop(loopback);
            return Err(err);
        }
        let callback_url = req.callback_url.clone();
        self.active_request = Some(ActiveAuth {
            request_id,
            callback_url: req.callback_url,
            state: req.state,
            ephemeral: req.ephemeral,
            loopback,
        });
        Ok((callback_url, loopback_addr))
    }

    pub fn is_ephemeral_active(&self) -> Option<bool> {
        self.active_request.as_ref().map(|a| a.ephemeral)
    }

    /// Accepts one real HTTP callback over the bound loopback socket,
    /// returns an HTML completion response to the browser, closes the listener, and verifies state.
    pub fn accept_loopback_callback(&mut self) -> Result<AuthSessionResult, AuthSessionError> {
        let active = self
            .active_request
            .take()
            .ok_or(AuthSessionError::Cancelled)?;
        let Some((listener, addr)) = active.loopback else {
            return Err(AuthSessionError::InvalidUrl(
                "active session has no loopback listener".into(),
            ));
        };
        let (mut stream, _) = listener
            .accept()
            .map_err(|e| AuthSessionError::Loopback(e.to_string()))?;
        let mut buf = [0u8; 8192];
        let n = stream
            .read(&mut buf)
            .map_err(|e| AuthSessionError::Loopback(e.to_string()))?;
        let head = std::str::from_utf8(&buf[..n])
            .map_err(|e| AuthSessionError::Loopback(e.to_string()))?;
        let target = head
            .lines()
            .next()
            .and_then(|line| line.split_whitespace().nth(1))
            .ok_or_else(|| AuthSessionError::Loopback("malformed HTTP request line".into()))?;
        let body = b"Authentication complete. You may close this window.";
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        stream
            .write_all(response.as_bytes())
            .and_then(|()| stream.write_all(body))
            .map_err(|e| AuthSessionError::Loopback(e.to_string()))?;
        drop(stream);
        drop(listener);
        let full_url = format!("http://127.0.0.1:{}{}", addr.port(), target);
        verify_callback_redirect(&active.callback_url, &active.state, &full_url)
    }

    /// Completes a non-loopback (custom scheme / universal link / popup) session with `redirect_url`.
    pub fn complete_redirect(
        &mut self,
        request_id: u64,
        redirect_url: &str,
    ) -> Result<AuthSessionResult, AuthSessionError> {
        let Some(active) = self.active_request.as_ref() else {
            return Err(AuthSessionError::Cancelled);
        };
        if active.request_id != request_id {
            return Err(AuthSessionError::Cancelled);
        }
        let active = self.active_request.take().unwrap();
        drop(active.loopback);
        verify_callback_redirect(&active.callback_url, &active.state, redirect_url)
    }

    pub fn cancel(&mut self, request_id: u64) -> bool {
        if self
            .active_request
            .as_ref()
            .is_some_and(|a| a.request_id == request_id)
        {
            self.active_request.take();
            true
        } else {
            false
        }
    }

    /// Deterministic teardown cancelling active auth and closing loopback sockets (LLP 1172.008 E9).
    pub fn destroy(&mut self) {
        self.destroyed = true;
        self.active_request.take();
    }
}

pub fn schema() -> ModuleSchema {
    ModuleSchema {
        package_id: PACKAGE_ID.into(),
        kind: ModuleKind::FirstParty,
        version: "0.1.0".into(),
        doc: "System-browser authentication sessions with custom-scheme, popup, and loopback callbacks."
            .into(),
        allowed_profiles: vec![],
        coordinators: vec![],
        shapes: vec![ShapeDecl {
            name: "AuthResult".into(),
            fields: vec![
                FieldDecl {
                    name: "callbackUrl".into(),
                    ty: TypeRef::String {
                        max_bytes: Some(4096),
                    },
                    optional: false,
                    doc: "Returned callback URL carrying authorization parameters.".into(),
                },
                FieldDecl {
                    name: "ephemeral".into(),
                    ty: TypeRef::Bool,
                    optional: false,
                    doc: "Whether ephemeral browser session storage was requested.".into(),
                },
            ],
            doc: "Completed auth session redirect.".into(),
        }],
        enums: vec![],
        slices: vec![SliceDecl {
            name: "core".into(),
            link_unit: "exact_pkg_auth_session_core".into(),
            shared_rust_core: Some("exact-pkg-auth-session".into()),
            host_services: vec![],
            grants: vec![GrantSpec::Capability {
                name: "auth.callback".into(),
            }],
            contributions: vec![],
            required_config_keys: vec![],
            doc: "System-browser authentication sessions.".into(),
        }],
        providers: vec![ProviderDecl {
            name: "default".into(),
            default_for_targets: vec![
                Target::Ios,
                Target::Macos,
                Target::Android,
                Target::Web,
                Target::Linux,
                Target::Windows,
            ],
            targets: vec![
                supported_target(Target::Ios, "ASWebAuthenticationSession", ReceiptClass::Attended),
                supported_target(Target::Macos, "ASWebAuthenticationSession", ReceiptClass::Attended),
                refused_target(Target::Tvos, "tvOS has no interactive system authentication browser."),
                supported_target(Target::Android, "AuthTabCustomTabs", ReceiptClass::Attended),
                supported_target(Target::Web, "BrowserAuthPopup", ReceiptClass::Attended),
                supported_target(Target::Linux, "SystemBrowserLoopback", ReceiptClass::Attended),
                supported_target(Target::Windows, "SystemBrowserLoopback", ReceiptClass::Attended),
            ],
            contributions: vec![],
            required_config_keys: vec![],
        }],
        operations: vec![OperationDecl {
            name: "openAuthSession".into(),
            slice: "core".into(),
            affinity: ExecutionAffinity::Main,
            sync_from_owner: false,
            args: vec![
                FieldDecl {
                    name: "url".into(),
                    ty: TypeRef::String {
                        max_bytes: Some(4096),
                    },
                    optional: false,
                    doc: "Authorization endpoint URL.".into(),
                },
                FieldDecl {
                    name: "callback".into(),
                    ty: TypeRef::String {
                        max_bytes: Some(1024),
                    },
                    optional: false,
                    doc: "Expected callback URL or loopback path.".into(),
                },
                FieldDecl {
                    name: "state".into(),
                    ty: TypeRef::String {
                        max_bytes: Some(512),
                    },
                    optional: false,
                    doc: "CSRF state token.".into(),
                },
                FieldDecl {
                    name: "ephemeral".into(),
                    ty: TypeRef::Bool,
                    optional: true,
                    doc: "Prefer ephemeral cookies on Apple and Android Auth Tab.".into(),
                },
            ],
            result: TypeRef::Named {
                name: "AuthResult".into(),
            },
            errors: vec![
                "Busy".into(),
                "Cancelled".into(),
                "GrantDenied".into(),
                "StateMismatch".into(),
            ],
            resources: vec![ResourceKey::new(PACKAGE_ID, "auth-sheet")],
            coordinators: vec![],
            contention: ContentionPolicy::Busy,
            retain_lease_across_callbacks: false,
            callbacks: vec![],
            durable: None,
            grants: vec![GrantSpec::Capability {
                name: "auth.callback".into(),
            }],
            requires_user_activation: true,
            requires_foreground: true,
            doc: "Open system browser authentication session and return verified callback URL."
                .into(),
        }],
        published_values: vec![],
        streams: vec![],
        views: vec![],
        activation_roots: vec![],
    }
}

fn supported_target(target: Target, binding: &str, receipt_class: ReceiptClass) -> TargetSupport {
    TargetSupport {
        target,
        supported: true,
        min_os: None,
        refusal_reason: None,
        binding: Some(binding.into()),
        predicates: vec![],
        receipt_class,
    }
}

fn refused_target(target: Target, reason: &str) -> TargetSupport {
    TargetSupport {
        target,
        supported: false,
        min_os: None,
        refusal_reason: Some(reason.into()),
        binding: None,
        predicates: vec![],
        receipt_class: ReceiptClass::Attended,
    }
}

/// Package-owned L1 double reducer for `@exact/auth-session` (LLP 1172.008 E12).
#[derive(Clone, Default)]
pub struct AuthSessionReducer;

impl L1Reducer for AuthSessionReducer {
    fn initial_state(&self) -> ReducerState {
        ReducerState {
            session: json!({ "inFlight": null }),
            durable: json!({}),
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
                args,
            } if operation == "openAuthSession" => {
                if !next.session["inFlight"].is_null() {
                    return (
                        next,
                        vec![ReducerEffect::Reply {
                            request_id: *request_id,
                            result: Err("Busy".into()),
                        }],
                    );
                }
                let callback = args.get("callback").and_then(|v| v.as_str()).unwrap_or("");
                let st = args.get("state").and_then(|v| v.as_str()).unwrap_or("");
                let ephemeral = args
                    .get("ephemeral")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let redirect = format!("{callback}?code=double-auth-code&state={st}");
                next.session["inFlight"] = json!(null);
                (
                    next,
                    vec![ReducerEffect::Reply {
                        request_id: *request_id,
                        result: Ok(json!({
                            "callbackUrl": redirect,
                            "ephemeral": ephemeral,
                        })),
                    }],
                )
            }
            ReducerInput::Cancel { .. } => {
                next.session = json!({ "inFlight": null });
                (next, vec![])
            }
            _ => (next, vec![]),
        }
    }
}
