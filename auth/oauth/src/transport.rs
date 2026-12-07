use crate::{config::parse_endpoint, AuthError};
use serde::de::{Error as _, MapAccess, Visitor};
use serde::{Deserialize, Deserializer};
use std::{fmt, time::Duration};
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
        Ok(Self(response, None))
    }

    /// The access token's lifetime in seconds, as the provider gave it.
    pub fn expires_in(&self) -> Option<u64> {
        self.0.expires_in
    }

    /// This reply, whose answer arrived at `at` (since the Unix epoch) on the host's thread:
    /// the token's lifetime counts from then, not from when the controller reads it.
    pub fn received_at(self, at: Option<Duration>) -> Self {
        Self(self.0, at)
    }

    /// The error of a token request answered `status`, with `body`: the provider's refusal
    /// of the grant itself, which no retry mends, only when a 400 or 401 names
    /// `invalid_grant` as the one `error` of an OAuth error object. Any other status or body
    /// (an array, a string, text, an object naming `error` twice) is the endpoint's, whatever
    /// it says.
    pub fn refusal(status: u16, body: &[u8]) -> AuthError {
        let grant = body.len() <= BODY_LIMIT as usize
            && serde_json::from_slice::<InvalidGrant>(body).is_ok();
        match (status, grant) {
            (400 | 401, true) => AuthError::InvalidGrant,
            _ => AuthError::TokenHttp(status),
        }
    }
}

/// An OAuth error object whose one `error` member is the string `invalid_grant`; nothing
/// else deserializes as one.
struct InvalidGrant;

impl<'de> Deserialize<'de> for InvalidGrant {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_map(InvalidGrant)
    }
}

impl<'de> Visitor<'de> for InvalidGrant {
    type Value = InvalidGrant;

    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("an OAuth error object naming invalid_grant")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut fields: A) -> Result<Self, A::Error> {
        let mut error = None;
        while let Some(key) = fields.next_key::<String>()? {
            if key != "error" {
                fields.next_value::<serde_json::Value>()?;
            } else if error.replace(fields.next_value::<String>()?).is_some() {
                return Err(A::Error::custom("error named twice"));
            }
        }
        match error.as_deref() {
            Some("invalid_grant") => Ok(self),
            _ => Err(A::Error::custom("not invalid_grant")),
        }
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
    let status = response.status().as_u16();
    let body = response
        .body_mut()
        .with_config()
        .limit(BODY_LIMIT)
        .read_to_vec();
    match (response.status().is_success(), body) {
        (true, Ok(body)) => TokenResponse::from_json(&body),
        (true, Err(_)) => Err(AuthError::InvalidTokenResponse),
        (false, body) => Err(TokenResponse::refusal(status, &body.unwrap_or_default())),
    }
}
