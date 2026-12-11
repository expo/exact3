//! `@exact/oauth`: Instance-scoped OAuth 2.0 / OIDC PKCE (S256), RFC 9207 `iss`,
//! rotating refresh token, and logout-after-revocation protocol core layered above
//! `@exact/auth-session` (LLP 1172.008.000 §3.3, LLP 1172.008 E3).
#![forbid(unsafe_code)]

pub mod native;

#[cfg(test)]
mod tests;

use exact_grants::Origin;
use exact_module_doubles::{L1Reducer, ReducerEffect, ReducerInput, ReducerState, StepEnv};
use exact_module_schema::*;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value as Json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

pub const PACKAGE_ID: &str = "@exact/oauth";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OAuthError {
    InvalidPkce(String),
    UngrantedOrigin(String),
    StateMismatch,
    IssuerMismatch {
        expected: String,
        actual: Option<String>,
    },
    MissingCode,
    TokenExpired {
        exp: i64,
        now: i64,
    },
    InvalidIdToken(String),
    NoRefreshToken,
    AuthEpochStale,
    SessionChanged,
    SignedOut,
    Unavailable(String),
    RevocationRequiredBeforeLogout,
    RevocationFailed(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderConfig {
    pub issuer: String,
    pub authorization_endpoint: String,
    pub token_endpoint: String,
    pub revocation_endpoint: Option<String>,
    pub end_session_endpoint: Option<String>,
    pub client_id: String,
    pub redirect_uri: String,
    pub require_rfc9207_iss: bool,
    pub allow_lan_dev_http: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenSet {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub id_token: Option<String>,
    pub expires_at_secs: i64,
    pub rotation_epoch: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingAuthorization {
    pub state: String,
    pub code_verifier: String,
    pub code_challenge: String,
    pub nonce: Option<String>,
    pub authorize_url: String,
}

/// Computes RFC 7636 S256 PKCE code challenge (`BASE64URL-ENCODE(SHA256(ASCII(verifier)))`).
pub fn pkce_s256_challenge(verifier: &str) -> Result<String, OAuthError> {
    if !(43..=128).contains(&verifier.len())
        || !verifier
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~'))
    {
        return Err(OAuthError::InvalidPkce(
            "PKCE verifier must be 43..=128 RFC 7636 unreserved ASCII chars".into(),
        ));
    }
    let digest = Sha256::digest(verifier.as_bytes());
    Ok(base64url_encode(&digest))
}

pub fn base64url_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 0x3f) as usize] as char);
        }
    }
    out
}

pub fn base64url_decode(input: &str) -> Result<Vec<u8>, OAuthError> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf: u32 = 0;
    let mut bits: u32 = 0;
    for b in input.bytes() {
        if b == b'=' {
            continue;
        }
        let val = match b {
            b'A'..=b'Z' => (b - b'A') as u32,
            b'a'..=b'z' => (b - b'a' + 26) as u32,
            b'0'..=b'9' => (b - b'0' + 52) as u32,
            b'-' => 62,
            b'_' => 63,
            _ => {
                return Err(OAuthError::InvalidIdToken(
                    "invalid base64url character".into(),
                ))
            }
        };
        buf = (buf << 6) | val;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xff) as u8);
        }
    }
    Ok(out)
}

/// Validates that an OAuth endpoint URL matches granted `net.fetch` origins (supports
/// arbitrary `https:` grants, strict loopback `http:` when granted, and explicit non-loopback
/// LAN dev mode when opted in).
pub fn validate_endpoint_origin(
    url: &str,
    granted_origins: &BTreeSet<Origin>,
    allow_lan_dev_http: bool,
) -> Result<Origin, OAuthError> {
    let (scheme, rest) = url
        .split_once("://")
        .ok_or_else(|| OAuthError::UngrantedOrigin(url.into()))?;
    let scheme_lc = scheme.to_ascii_lowercase();
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty()
        || authority.contains('@')
        || authority
            .chars()
            .any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(OAuthError::UngrantedOrigin(url.into()));
    }
    let (host, port) = if let Some(after_bracket) = authority.strip_prefix('[') {
        let (ipv6, tail) = after_bracket
            .split_once(']')
            .ok_or_else(|| OAuthError::UngrantedOrigin(url.into()))?;
        let port = if tail.is_empty() {
            if scheme_lc == "https" {
                443
            } else {
                80
            }
        } else {
            let p = tail
                .strip_prefix(':')
                .ok_or_else(|| OAuthError::UngrantedOrigin(url.into()))?;
            p.parse::<u16>()
                .map_err(|_| OAuthError::UngrantedOrigin(url.into()))?
        };
        (format!("[{ipv6}]"), port)
    } else {
        match authority.rsplit_once(':') {
            Some((h, p)) => (
                h.to_string(),
                p.parse::<u16>()
                    .map_err(|_| OAuthError::UngrantedOrigin(url.into()))?,
            ),
            None => (
                authority.to_string(),
                if scheme_lc == "https" { 443 } else { 80 },
            ),
        }
    };
    let is_loopback = matches!(
        host.to_ascii_lowercase().as_str(),
        "127.0.0.1" | "localhost" | "[::1]"
    );
    if scheme_lc != "https" && !(scheme_lc == "http" && (allow_lan_dev_http || is_loopback)) {
        return Err(OAuthError::UngrantedOrigin(format!(
            "scheme {scheme_lc} refused for {url}"
        )));
    }
    let origin = Origin::new(&scheme_lc, &host, port);
    if !granted_origins.contains(&origin) {
        return Err(OAuthError::UngrantedOrigin(url.into()));
    }
    Ok(origin)
}

fn append_query_before_fragment(base_url: &str, encoded_query: &str) -> Result<String, OAuthError> {
    if encoded_query.is_empty() {
        return Ok(base_url.to_string());
    }
    let (without_frag, frag) = match base_url.split_once('#') {
        Some((before, after)) => (before, Some(after)),
        None => (base_url, None),
    };
    let sep = if without_frag.contains('?') { '&' } else { '?' };
    match frag {
        Some(f) => Ok(format!("{without_frag}{sep}{encoded_query}#{f}")),
        None => Ok(format!("{without_frag}{sep}{encoded_query}")),
    }
}

const RESERVED_OAUTH_AUTHORIZE_PARAMS: &[&str] = &[
    "response_type",
    "client_id",
    "redirect_uri",
    "state",
    "code_challenge",
    "code_challenge_method",
    "nonce",
];

fn percent_encode_query_component(input: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0f) as usize] as char);
        }
    }
    out
}

/// Verifies an ID token's `iss`, `aud`, `nonce`, and `exp` against an EXPLICIT clock
/// timestamp (`now_unix_secs`), never skipping `exp` when HTTP `Date` is absent.
pub fn validate_id_token_claims(
    id_token: &str,
    expected_issuer: &str,
    expected_client_id: &str,
    expected_nonce: Option<&str>,
    now_unix_secs: i64,
    leeway_secs: i64,
) -> Result<Json, OAuthError> {
    let mut parts = id_token.split('.');
    let (_hdr, payload_b64, _sig) = match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some(h), Some(p), Some(s), None) if !h.is_empty() && !p.is_empty() && !s.is_empty() => {
            (h, p, s)
        }
        _ => {
            return Err(OAuthError::InvalidIdToken(
                "ID token must be a three-segment compact JWS".into(),
            ))
        }
    };
    let payload_bytes = base64url_decode(payload_b64)?;
    let claims: Json = serde_json::from_slice(&payload_bytes)
        .map_err(|e| OAuthError::InvalidIdToken(e.to_string()))?;
    let iss = claims["iss"].as_str();
    if iss != Some(expected_issuer) {
        return Err(OAuthError::IssuerMismatch {
            expected: expected_issuer.into(),
            actual: iss.map(str::to_string),
        });
    }
    let aud_ok = claims["aud"].as_str() == Some(expected_client_id)
        || claims["aud"]
            .as_array()
            .is_some_and(|arr| arr.iter().any(|v| v.as_str() == Some(expected_client_id)));
    if !aud_ok {
        return Err(OAuthError::InvalidIdToken("aud mismatch".into()));
    }
    if let Some(nonce) = expected_nonce {
        if claims["nonce"].as_str() != Some(nonce) {
            return Err(OAuthError::InvalidIdToken("nonce mismatch".into()));
        }
    }
    let exp = claims["exp"]
        .as_i64()
        .ok_or_else(|| OAuthError::InvalidIdToken("missing numeric exp claim".into()))?;
    if now_unix_secs > exp.saturating_add(leeway_secs) {
        return Err(OAuthError::TokenExpired {
            exp,
            now: now_unix_secs,
        });
    }
    Ok(claims)
}

/// Instance-scoped OAuth client (zero realm/process globals; LLP 1172.008.000 §3.3, P12).
pub struct OAuthClient {
    config: ProviderConfig,
    pending: BTreeMap<String, PendingAuthorization>,
    tokens: Option<TokenSet>,
    revoked_before_logout: bool,
}

impl OAuthClient {
    pub fn new(config: ProviderConfig) -> Self {
        Self {
            config,
            pending: BTreeMap::new(),
            tokens: None,
            revoked_before_logout: false,
        }
    }

    pub fn begin_authorize(
        &mut self,
        state: &str,
        code_verifier: &str,
        nonce: Option<&str>,
        extra_params: &BTreeMap<String, String>,
        granted_origins: &BTreeSet<Origin>,
    ) -> Result<PendingAuthorization, OAuthError> {
        validate_endpoint_origin(
            &self.config.authorization_endpoint,
            granted_origins,
            self.config.allow_lan_dev_http,
        )?;
        let challenge = pkce_s256_challenge(code_verifier)?;
        let mut query = vec![
            ("response_type".to_string(), "code".to_string()),
            ("client_id".to_string(), self.config.client_id.clone()),
            ("redirect_uri".to_string(), self.config.redirect_uri.clone()),
            ("state".to_string(), state.to_string()),
            ("code_challenge".to_string(), challenge.clone()),
            ("code_challenge_method".to_string(), "S256".to_string()),
        ];
        if let Some(n) = nonce {
            query.push(("nonce".to_string(), n.to_string()));
        }
        for (k, v) in extra_params {
            if RESERVED_OAUTH_AUTHORIZE_PARAMS
                .iter()
                .any(|reserved| reserved.eq_ignore_ascii_case(k))
            {
                return Err(OAuthError::InvalidPkce(format!(
                    "extra_params may not override reserved OAuth parameter `{k}`"
                )));
            }
            query.push((k.clone(), v.clone()));
        }
        let encoded_q = query
            .into_iter()
            .map(|(k, v)| {
                format!(
                    "{}={}",
                    percent_encode_query_component(&k),
                    percent_encode_query_component(&v)
                )
            })
            .collect::<Vec<_>>()
            .join("&");
        let authorize_url =
            append_query_before_fragment(&self.config.authorization_endpoint, &encoded_q)?;
        let auth = PendingAuthorization {
            state: state.into(),
            code_verifier: code_verifier.into(),
            code_challenge: challenge,
            nonce: nonce.map(str::to_string),
            authorize_url,
        };
        self.pending.insert(state.into(), auth.clone());
        Ok(auth)
    }

    /// Consumes a callback redirect, enforcing state matching and RFC 9207 `iss` verification.
    pub fn verify_callback(
        &mut self,
        callback_params: &BTreeMap<String, String>,
    ) -> Result<(String, PendingAuthorization), OAuthError> {
        let state = callback_params
            .get("state")
            .ok_or(OAuthError::StateMismatch)?;
        let pending = self
            .pending
            .remove(state)
            .ok_or(OAuthError::StateMismatch)?;
        if self.config.require_rfc9207_iss {
            let iss = callback_params.get("iss").cloned();
            if iss.as_deref() != Some(self.config.issuer.as_str()) {
                return Err(OAuthError::IssuerMismatch {
                    expected: self.config.issuer.clone(),
                    actual: iss,
                });
            }
        }
        let code = callback_params
            .get("code")
            .filter(|c| !c.is_empty())
            .cloned()
            .ok_or(OAuthError::MissingCode)?;
        Ok((code, pending))
    }

    /// Accepts a fresh token set, validating any ID token against explicit `now_unix_secs`
    /// and advancing the rotation epoch for rotating refresh tokens.
    pub fn store_tokens(
        &mut self,
        mut tokens: TokenSet,
        expected_nonce: Option<&str>,
        now_unix_secs: i64,
    ) -> Result<&TokenSet, OAuthError> {
        if let Some(id_token) = tokens.id_token.as_deref() {
            validate_id_token_claims(
                id_token,
                &self.config.issuer,
                &self.config.client_id,
                expected_nonce,
                now_unix_secs,
                60,
            )?;
        }
        let prev_epoch = self.tokens.as_ref().map_or(0, |t| t.rotation_epoch);
        tokens.rotation_epoch = prev_epoch + 1;
        self.revoked_before_logout = false;
        self.tokens = Some(tokens);
        Ok(self.tokens.as_ref().unwrap())
    }

    /// Prepares a rotating refresh request from stored tokens (explicit `provider.refresh(store)`).
    pub fn prepare_refresh(
        &self,
        granted_origins: &BTreeSet<Origin>,
    ) -> Result<(String, String), OAuthError> {
        validate_endpoint_origin(
            &self.config.token_endpoint,
            granted_origins,
            self.config.allow_lan_dev_http,
        )?;
        let rt = self
            .tokens
            .as_ref()
            .and_then(|t| t.refresh_token.clone())
            .ok_or(OAuthError::NoRefreshToken)?;
        Ok((self.config.token_endpoint.clone(), rt))
    }

    /// Marks token revocation completed and clears stored credentials before allowing logout UI.
    pub fn complete_revocation(&mut self, revocation_succeeded: bool) -> Result<(), OAuthError> {
        if !revocation_succeeded {
            return Err(OAuthError::RevocationFailed(
                "token revocation did not complete".into(),
            ));
        }
        self.tokens = None;
        self.revoked_before_logout = true;
        Ok(())
    }

    /// Returns the RP-initiated logout URL (OpenID Connect RP-Initiated Logout 1.0 §2) ONLY after
    /// revocation finished when a `revocation_endpoint` is configured, validating
    /// `end_session_endpoint` against `granted_origins` (HTTPS / strict loopback / LAN dev policy)
    /// and carrying `id_token_hint`, `client_id`, `post_logout_redirect_uri`, and CSRF `state`
    /// (LLP 1172.008.000 §3.3).
    pub fn build_logout_url(
        &self,
        post_logout_redirect_uri: &str,
        id_token_hint: Option<&str>,
        state: &str,
        granted_origins: &BTreeSet<Origin>,
    ) -> Result<Option<String>, OAuthError> {
        if self.config.revocation_endpoint.is_some() && !self.revoked_before_logout {
            return Err(OAuthError::RevocationRequiredBeforeLogout);
        }
        let Some(ep) = self.config.end_session_endpoint.as_deref() else {
            return Ok(None);
        };
        validate_endpoint_origin(ep, granted_origins, self.config.allow_lan_dev_http)?;
        let mut query = Vec::with_capacity(4);
        if let Some(hint) = id_token_hint.filter(|h| !h.is_empty()) {
            query.push(format!(
                "id_token_hint={}",
                percent_encode_query_component(hint)
            ));
        }
        query.push(format!(
            "client_id={}",
            percent_encode_query_component(&self.config.client_id)
        ));
        if !post_logout_redirect_uri.is_empty() {
            query.push(format!(
                "post_logout_redirect_uri={}",
                percent_encode_query_component(post_logout_redirect_uri)
            ));
        }
        if !state.is_empty() {
            query.push(format!("state={}", percent_encode_query_component(state)));
        }
        Ok(Some(append_query_before_fragment(ep, &query.join("&"))?))
    }

    pub fn tokens(&self) -> Option<&TokenSet> {
        self.tokens.as_ref()
    }
}

pub fn schema() -> ModuleSchema {
    ModuleSchema {
        package_id: PACKAGE_ID.into(),
        kind: ModuleKind::FirstParty,
        version: "0.1.0".into(),
        doc: "OAuth 2.0 / OIDC PKCE (S256), RFC 9207 issuer verification, and rotating refresh."
            .into(),
        allowed_profiles: vec![],
        coordinators: vec![],
        shapes: vec![ShapeDecl {
            name: "TokenBundle".into(),
            fields: vec![
                FieldDecl {
                    name: "accessToken".into(),
                    ty: TypeRef::String {
                        max_bytes: Some(8192),
                    },
                    optional: false,
                    doc: "OAuth access token.".into(),
                },
                FieldDecl {
                    name: "expiresAtSecs".into(),
                    ty: TypeRef::Int {
                        min: Some(0),
                        max: None,
                    },
                    optional: false,
                    doc: "Unix epoch expiration seconds checked against explicit clock.".into(),
                },
            ],
            doc: "Verified OAuth token bundle.".into(),
        }],
        enums: vec![],
        slices: vec![SliceDecl {
            name: "protocol".into(),
            link_unit: "exact_pkg_oauth_protocol".into(),
            shared_rust_core: Some("exact-pkg-oauth".into()),
            host_services: vec![],
            grants: vec![GrantSpec::UrlOrigin {
                capability: "net.fetch".into(),
                arg: "issuer".into(),
            }],
            contributions: vec![],
            required_config_keys: vec![],
            doc: "PKCE S256 and RFC 9207 OAuth protocol slice.".into(),
        }],
        providers: vec![ProviderDecl {
            name: "default".into(),
            default_for_targets: Target::ALL.to_vec(),
            targets: Target::ALL
                .iter()
                .map(|&target| TargetSupport {
                    target,
                    supported: true,
                    min_os: None,
                    refusal_reason: None,
                    binding: Some("OAuthProtocolCore".into()),
                    predicates: vec![],
                    receipt_class: ReceiptClass::Unattended,
                })
                .collect(),
            contributions: vec![],
            required_config_keys: vec![],
        }],
        operations: vec![
            OperationDecl {
                name: "signIn".into(),
                slice: "protocol".into(),
                affinity: ExecutionAffinity::Pool,
                sync_from_owner: false,
                args: vec![FieldDecl {
                    name: "issuer".into(),
                    ty: TypeRef::String {
                        max_bytes: Some(1024),
                    },
                    optional: false,
                    doc: "OIDC issuer URL.".into(),
                }],
                result: TypeRef::Named {
                    name: "TokenBundle".into(),
                },
                errors: vec![
                    "StateMismatch".into(),
                    "IssuerMismatch".into(),
                    "TokenExpired".into(),
                ],
                resources: vec![ResourceKey::new(PACKAGE_ID, "session")],
                coordinators: vec![],
                contention: ContentionPolicy::Queue,
                retain_lease_across_callbacks: false,
                callbacks: vec![],
                durable: None,
                grants: vec![GrantSpec::UrlOrigin {
                    capability: "net.fetch".into(),
                    arg: "issuer".into(),
                }],
                requires_user_activation: false,
                requires_foreground: false,
                doc: "Run PKCE S256 sign-in flow and store verified tokens.".into(),
            },
            OperationDecl {
                name: "refresh".into(),
                slice: "protocol".into(),
                affinity: ExecutionAffinity::Pool,
                sync_from_owner: false,
                args: vec![],
                result: TypeRef::Named {
                    name: "TokenBundle".into(),
                },
                errors: vec!["NoRefreshToken".into(), "TokenExpired".into()],
                resources: vec![ResourceKey::new(PACKAGE_ID, "session")],
                coordinators: vec![],
                contention: ContentionPolicy::Queue,
                retain_lease_across_callbacks: false,
                callbacks: vec![],
                durable: None,
                grants: vec![],
                requires_user_activation: false,
                requires_foreground: false,
                doc: "Rotate refresh token and return updated access token.".into(),
            },
        ],
        published_values: vec![],
        streams: vec![],
        views: vec![],
        activation_roots: vec![],
    }
}

#[derive(Clone, Default)]
pub struct OAuthReducer;

impl L1Reducer for OAuthReducer {
    fn initial_state(&self) -> ReducerState {
        ReducerState {
            session: json!({ "epoch": 0 }),
            durable: json!({ "hasRefresh": false }),
        }
    }

    fn step(
        &self,
        state: &ReducerState,
        input: &ReducerInput,
        env: &StepEnv,
    ) -> (ReducerState, Vec<ReducerEffect>) {
        let mut next = state.clone();
        match input {
            ReducerInput::Call {
                request_id,
                operation,
                ..
            } if operation == "signIn" => {
                let epoch = next.session["epoch"].as_u64().unwrap_or(0) + 1;
                next.session["epoch"] = json!(epoch);
                next.durable["hasRefresh"] = json!(true);
                (
                    next,
                    vec![ReducerEffect::Reply {
                        request_id: *request_id,
                        result: Ok(json!({
                            "accessToken": format!("double-access-{epoch}"),
                            "expiresAtSecs": (env.now_ms / 1000) + 3600,
                        })),
                    }],
                )
            }
            ReducerInput::Call {
                request_id,
                operation,
                ..
            } if operation == "refresh" => {
                if !next.durable["hasRefresh"].as_bool().unwrap_or(false) {
                    return (
                        next,
                        vec![ReducerEffect::Reply {
                            request_id: *request_id,
                            result: Err("NoRefreshToken".into()),
                        }],
                    );
                }
                let epoch = next.session["epoch"].as_u64().unwrap_or(0) + 1;
                next.session["epoch"] = json!(epoch);
                (
                    next,
                    vec![ReducerEffect::Reply {
                        request_id: *request_id,
                        result: Ok(json!({
                            "accessToken": format!("double-access-{epoch}"),
                            "expiresAtSecs": (env.now_ms / 1000) + 3600,
                        })),
                    }],
                )
            }
            _ => (next, vec![]),
        }
    }
}
