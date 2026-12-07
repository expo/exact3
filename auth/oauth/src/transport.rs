use crate::{config::parse_endpoint, AuthError};
use serde::Deserialize;
use std::time::Duration;
use ureq::tls::{RootCerts, TlsConfig};
use url::Url;

const BODY_LIMIT: u64 = 32 * 1024;

/// Opaque token endpoint reply. Account projections and diagnostics never carry it.
pub struct TokenResponse(pub(crate) TokenFields, pub(crate) Option<Duration>);

#[derive(Deserialize)]
pub(crate) struct TokenFields {
    pub(crate) access_token: String,
    pub(crate) refresh_token: Option<String>,
    pub(crate) subject: String,
    pub(crate) issuer: String,
    pub(crate) expires_in: Option<u64>,
    token_type: String,
}

impl TokenResponse {
    pub fn from_json(body: &[u8]) -> Result<Self, AuthError> {
        if body.len() > BODY_LIMIT as usize {
            return Err(AuthError::InvalidTokenResponse);
        }
        let response: TokenFields =
            serde_json::from_slice(body).map_err(|_| AuthError::InvalidTokenResponse)?;
        let bearer = response.access_token.trim_end_matches('=');
        if !response.token_type.eq_ignore_ascii_case("Bearer")
            || bearer.is_empty()
            || !bearer
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-._~+/".contains(&byte))
            || response
                .refresh_token
                .as_ref()
                .is_some_and(String::is_empty)
            || response.subject.is_empty()
            || response.issuer.is_empty()
            || contains_credential(
                &response.issuer,
                &response.subject,
                &response.access_token,
                response.refresh_token.as_deref(),
            )
        {
            return Err(AuthError::InvalidTokenResponse);
        }
        if response.expires_in == Some(0) {
            return Err(AuthError::ExpiredToken);
        }
        Ok(Self(response, None))
    }

    /// This reply, whose answer arrived at `at` (since the Unix epoch) on the host's thread:
    /// the token's lifetime counts from then, not from when the controller reads it.
    pub fn received_at(self, at: Option<Duration>) -> Self {
        Self(self.0, at)
    }
}

pub(crate) fn contains_credential(
    issuer: &str,
    subject: &str,
    access: &str,
    refresh: Option<&str>,
) -> bool {
    let contains = |identity: &str| {
        identity.contains(access) || refresh.is_some_and(|token| identity.contains(token))
    };
    contains(subject) || contains(issuer) || contains(&crate::account_key(issuer, subject))
}

/// A trusted transport posts a form containing the one-use code and its verifier.
pub trait TokenTransport {
    fn exchange(&self, endpoint: &Url, form: &str) -> Result<TokenResponse, AuthError>;
}

/// Plain HTTP over a direct TCP stream to the development fixture.
#[derive(Clone, Copy, Default)]
pub struct LoopbackHttpTransport;

impl TokenTransport for LoopbackHttpTransport {
    fn exchange(&self, endpoint: &Url, form: &str) -> Result<TokenResponse, AuthError> {
        let mut endpoint = parse_endpoint(endpoint.as_str())
            .filter(|url| url.scheme() == "http")
            .ok_or(AuthError::InvalidConfig(
                "Use a loopback HTTP token URL for the fixture.",
            ))?;
        let host = endpoint.authority().to_owned();
        endpoint
            .set_host(Some("127.0.0.1"))
            .map_err(|_| AuthError::TokenTransport)?;
        post(&endpoint, form, Some(&host))
    }
}

/// HTTPS with platform trust verification and direct connections.
#[derive(Clone, Copy, Default)]
pub struct HttpsTokenTransport;

impl TokenTransport for HttpsTokenTransport {
    fn exchange(&self, endpoint: &Url, form: &str) -> Result<TokenResponse, AuthError> {
        let endpoint = parse_endpoint(endpoint.as_str())
            .filter(|url| url.scheme() == "https")
            .ok_or(AuthError::InvalidConfig("Use an HTTPS token URL."))?;
        post(&endpoint, form, None)
    }
}

fn post(endpoint: &Url, form: &str, host: Option<&str>) -> Result<TokenResponse, AuthError> {
    let tls = TlsConfig::builder()
        .root_certs(RootCerts::PlatformVerifier)
        .build();
    let agent = ureq::Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(10)))
        .max_response_header_size(16 * 1024)
        .tls_config(tls)
        .build()
        .new_agent();
    let mut request = agent
        .post(endpoint.as_str())
        .header("Content-Type", "application/x-www-form-urlencoded")
        .header("Accept", "application/json");
    if let Some(host) = host {
        request = request.header("Host", host);
    }
    let mut response = request
        .send(form.as_bytes())
        .map_err(|_| AuthError::TokenTransport)?;
    if !response.status().is_success() {
        return Err(AuthError::TokenHttp(response.status().as_u16()));
    }
    let body = response
        .body_mut()
        .with_config()
        .limit(BODY_LIMIT)
        .read_to_vec()
        .map_err(|_| AuthError::InvalidTokenResponse)?;
    TokenResponse::from_json(&body)
}
