use crate::wire::{Request, Response};
use crate::{FaultConfig, IdpConfig, Served};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use serde::Serialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io;
use std::time::{Duration, Instant};
use url::{form_urlencoded, Url};

type Fields = BTreeMap<String, String>;

const PRUNE_PER_REQUEST: usize = 8;

#[derive(Eq, Ord, PartialEq, PartialOrd)]
enum Grant {
    Code(String),
    Access(String),
}

struct Code {
    client: String,
    redirect: String,
    challenge: String,
    subject: String,
    issued: Instant,
}

#[derive(Serialize, Default)]
struct Log {
    authorize_count: u64,
    token_count: u64,
    refresh_count: u64,
    me_count: u64,
    last_error: Option<&'static str>,
}

#[derive(Default)]
pub struct Provider {
    issuer: String,
    accounts: HashSet<String>,
    default_account: Option<String>,
    allowed_callback_schemes: Vec<String>,
    codes: HashMap<String, Code>,
    refresh: HashMap<String, (String, String)>,
    access: HashMap<String, (String, Instant)>,
    expires: BTreeSet<(Instant, Grant)>,
    log: Log,
    served: Vec<Served>,
    code_ttl: Duration,
    access_ttl: Duration,
    #[cfg(test)]
    inspected: usize,
    #[cfg(test)]
    scan_past_live: bool,
}

impl Provider {
    pub fn new(config: IdpConfig, issuer: String) -> io::Result<Self> {
        let mut accounts: HashSet<_> = config.accounts.into_iter().collect();
        accounts.extend(["alice".into(), "bob".into()]);
        let default_account = config.default_account;
        let unknown = default_account
            .as_ref()
            .is_some_and(|name| !accounts.contains(name));
        if unknown || accounts.contains("") || accounts.contains("deny") {
            return Err(io::Error::other("configure a known fixture account"));
        }
        Ok(Self {
            issuer,
            accounts,
            default_account,
            allowed_callback_schemes: config.allowed_callback_schemes,
            code_ttl: config.code_ttl.unwrap_or(Duration::from_secs(60)),
            access_ttl: config.access_ttl.unwrap_or(Duration::from_secs(3600)),
            ..Self::default()
        })
    }

    pub fn respond(&mut self, request: Request, faults: FaultConfig) -> Response {
        self.prune(Instant::now());
        let target = request.target.as_str();
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let (method, served) = (request.method.clone(), path.to_owned());
        let response = match (request.method.as_str(), path) {
            ("GET", "/oauth/authorize") => self.authorize(query, faults),
            ("POST", "/oauth/token") => self.token(request.form, faults),
            ("GET", "/api/me") => {
                self.log.me_count += 1;
                let access = request.bearer.and_then(|token| self.access.get(&token));
                access
                    .filter(|_| !faults.reject_bearer)
                    .filter(|(_, expires)| Instant::now() < *expires)
                    .map(|(subject, _)| Response::json("200 OK", json!({"subject":subject})))
                    .unwrap_or_else(|| self.error("401 Unauthorized", "invalid_token"))
            }
            ("GET", "/fixture/log") => return Response::json("200 OK", &self.log),
            _ => self.error("404 Not Found", "not_found"),
        };
        self.served.push(Served {
            method,
            path: served,
            status: response.code(),
        });
        response
    }

    pub fn served(&self) -> &[Served] {
        &self.served
    }

    pub fn refreshes(&self) -> u64 {
        self.log.refresh_count
    }

    /// Every access token issued so far is refused from now on.
    pub fn expire_access(&mut self) {
        self.access.clear();
    }

    /// Every refresh token issued so far is an invalid grant from now on.
    pub fn revoke_refresh(&mut self) {
        self.refresh.clear();
    }

    fn prune(&mut self, now: Instant) {
        let expired = self
            .expires
            .iter()
            .map_while(|(deadline, _)| {
                let expired = *deadline <= now;
                #[cfg(test)]
                {
                    self.inspected += 1;
                    if self.scan_past_live {
                        return Some(expired);
                    }
                }
                expired.then_some(true)
            })
            .filter(|expired| *expired)
            .take(PRUNE_PER_REQUEST)
            .count();
        for _ in 0..expired {
            match self
                .expires
                .pop_first()
                .expect("counted an expired grant")
                .1
            {
                Grant::Code(code) => {
                    self.codes.remove(&code);
                }
                Grant::Access(token) => {
                    self.access.remove(&token);
                }
            }
        }
    }

    fn error(&mut self, status: &'static str, message: &'static str) -> Response {
        self.log.last_error = Some(message);
        Response::json(status, json!({ "error": message }))
    }

    fn authorize(&mut self, query: &str, faults: FaultConfig) -> Response {
        self.log.authorize_count += 1;
        let Some(params) = fields(query.as_bytes()) else {
            return self.error("400 Bad Request", "invalid_request");
        };
        let get = |key| value(&params, key);
        let uri = get("redirect_uri");
        let Some(mut redirect) = redirect_url(uri, &self.allowed_callback_schemes) else {
            return self.error("400 Bad Request", "invalid_request");
        };
        let challenge = get("code_challenge");
        if get("response_type") != "code"
            || get("client_id").is_empty()
            || get("state").is_empty()
            || get("code_challenge_method") != "S256"
            || challenge.len() != 43
            || !URL_SAFE_NO_PAD
                .decode_slice(challenge, &mut [0; 32])
                .is_ok_and(|len| len == 32)
        {
            return self.error("400 Bad Request", "invalid_request");
        }
        let account = faults
            .access_denied
            .then_some("deny")
            .or_else(|| params.get("account").map(String::as_str))
            .or(self.default_account.as_deref());
        let Some(account) = account else {
            return chooser(&params);
        };
        let (name, answer) = if account == "deny" {
            self.log.last_error = Some("access_denied");
            ("error", "access_denied".to_owned())
        } else {
            if !self.accounts.contains(account) {
                return self.error("400 Bad Request", "invalid_request");
            }
            let Ok(code) = opaque() else {
                return self.error("500 Internal Server Error", "server_error");
            };
            let record = Code {
                client: get("client_id").into(),
                redirect: uri.into(),
                challenge: challenge.into(),
                subject: account.into(),
                issued: Instant::now(),
            };
            self.insert_code(code.clone(), record);
            ("code", code)
        };
        let state = if faults.wrong_state {
            "incorrect-state"
        } else {
            get("state")
        };
        let mut issuer = self.issuer.as_str();
        if faults.wrong_iss {
            issuer = "https://wrong-issuer.test";
        }
        let pairs = [(name, answer.as_str()), ("state", state), ("iss", issuer)];
        redirect.query_pairs_mut().extend_pairs(pairs);
        Response::Redirect(redirect.into())
    }

    fn token(&mut self, form: Option<Vec<u8>>, faults: FaultConfig) -> Response {
        self.log.token_count += 1;
        let Some(params) = form.as_deref().and_then(fields) else {
            return self.error("400 Bad Request", "invalid_request");
        };
        let grant = value(&params, "grant_type");
        if grant == "refresh_token" {
            self.log.refresh_count += 1;
        }
        match faults.token_status {
            Some(status) if status.starts_with("302") => {
                return Response::Redirect(format!("{}/oauth/moved", self.issuer));
            }
            Some(status) => match faults.token_body {
                Some(body) => return Response::Content(status, "application/json", body.into()),
                None => return self.error(status, "invalid_grant"),
            },
            None => {}
        }
        let Some((client, subject)) = (match grant {
            "authorization_code" => self.redeem(&params),
            "refresh_token" => self
                .refresh
                .get(value(&params, "refresh_token"))
                .filter(|(client, _)| params.get("client_id").is_none_or(|sent| client == sent))
                .cloned(),
            _ => return self.error("400 Bad Request", "unsupported_grant_type"),
        }) else {
            return self.error("400 Bad Request", "invalid_grant");
        };
        if faults.http_500_token {
            return self.error("500 Internal Server Error", "server_error");
        }
        if faults.malformed_token_json {
            self.log.last_error = Some("malformed_token_json");
            return Response::Content("200 OK", "application/json", "{".into());
        }
        let (Ok(access), Ok(refresh)) = (opaque(), opaque()) else {
            return self.error("500 Internal Server Error", "server_error");
        };
        let expires = match faults.expired_token {
            true => 0,
            false => self.access_ttl.as_secs(),
        };
        if grant == "refresh_token" {
            self.refresh.remove(value(&params, "refresh_token"));
        }
        let identity = if faults.token_in_subject {
            &refresh
        } else {
            &subject
        };
        let body = json!({
            "access_token": access, "token_type": "Bearer", "expires_in": expires,
            "refresh_token": refresh, "subject": identity, "issuer": self.issuer,
        });
        let until = Instant::now() + Duration::from_secs(expires);
        self.expires.insert((until, Grant::Access(access.clone())));
        self.access.insert(access, (subject.clone(), until));
        self.refresh.insert(refresh, (client, subject));
        Response::json("200 OK", body)
    }

    fn insert_code(&mut self, code: String, record: Code) {
        if let Some(expires) = record.issued.checked_add(self.code_ttl) {
            self.expires.insert((expires, Grant::Code(code.clone())));
        }
        self.codes.insert(code, record);
    }

    fn redeem(&mut self, params: &Fields) -> Option<(String, String)> {
        let name = value(params, "code");
        if self.codes.get(name)?.issued.elapsed() >= self.code_ttl {
            return None;
        }
        let code = self.codes.remove(name)?;
        if let Some(expires) = code.issued.checked_add(self.code_ttl) {
            self.expires.remove(&(expires, Grant::Code(name.into())));
        }
        let verifier = value(params, "code_verifier");
        let valid_verifier = (43..=128).contains(&verifier.len())
            && verifier
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-._~".contains(&byte));
        (valid_verifier
            && value(params, "client_id") == code.client
            && value(params, "redirect_uri") == code.redirect
            && URL_SAFE_NO_PAD.encode(Sha256::digest(verifier)) == code.challenge)
            .then_some((code.client, code.subject))
    }
}

/// Whether `request` asks the token endpoint for a `refresh_token` grant.
pub fn is_refresh(request: &Request) -> bool {
    let grant = request.form.as_deref().and_then(fields);
    request.method == "POST"
        && request.target.split('?').next() == Some("/oauth/token")
        && grant.is_some_and(|fields| value(&fields, "grant_type") == "refresh_token")
}

fn redirect_url(raw: &str, native_schemes: &[String]) -> Option<Url> {
    let url = Url::parse(raw).ok()?;
    let allowed_scheme = match url.scheme() {
        "http" => {
            let host = url.host_str().unwrap_or_default();
            let origin = format!("http://{host}");
            matches!(host, "localhost" | "127.0.0.1" | "[::1]")
                && raw
                    .get(..origin.len())
                    .is_some_and(|prefix| prefix.eq_ignore_ascii_case(&origin))
        }
        "https" | "javascript" | "data" | "file" | "ftp" | "ws" | "wss" | "about" | "blob"
        | "mailto" | "tel" | "sms" => false,
        "notes" if native_schemes.is_empty() => true,
        scheme => native_schemes
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(scheme)),
    };
    (allowed_scheme
        && raw.trim() == raw
        && !raw.contains(|c: char| c.is_ascii_control() || c == '\\')
        && url.fragment().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && !url
            .query_pairs()
            .any(|(name, _)| matches!(name.as_ref(), "code" | "state" | "iss" | "error")))
    .then_some(url)
}

fn fields(bytes: &[u8]) -> Option<Fields> {
    form_urlencoded::parse(bytes).try_fold(Fields::new(), |mut fields, (name, value)| {
        let previous = fields.insert(name.into_owned(), value.into_owned());
        previous.is_none().then_some(fields)
    })
}

fn value<'a>(fields: &'a Fields, key: &str) -> &'a str {
    fields.get(key).map_or("", String::as_str)
}

fn chooser(params: &Fields) -> Response {
    let mut html = "<!doctype html><meta charset=utf-8><title>Sign in</title>".to_owned();
    let query = form_urlencoded::Serializer::new(String::new())
        .extend_pairs(params)
        .finish()
        .replace('&', "&amp;");
    for (account, label) in [
        ("alice", "Sign in as alice"),
        ("bob", "Sign in as bob"),
        ("deny", "Deny"),
    ] {
        let href = format!("/oauth/authorize?{query}&amp;account={account}");
        html.push_str(&format!("<p><a href=\"{href}\">{label}</a></p>"));
    }
    Response::Content("200 OK", "text/html; charset=utf-8", html)
}

fn opaque() -> Result<String, getrandom::Error> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

#[cfg(test)]
#[test]
fn seeded_maintenance_reclaims_expired_codes_and_superseded_access() {
    for retained in [64, 512] {
        assert_eq!(maintenance_count(retained, false), [8, 4]);
        let seeded = maintenance_count(retained, true);
        assert!(seeded[1] > PRUNE_PER_REQUEST);
        assert_eq!(seeded, [8, retained + 4]);
    }
}

#[cfg(test)]
fn maintenance_count(retained: usize, scan_past_live: bool) -> [usize; 2] {
    let mut provider = Provider::new(IdpConfig::default(), "http://localhost".into()).unwrap();
    let now = Instant::now();
    for index in 0..retained + 10 {
        let issued = if index < retained {
            now
        } else {
            now - Duration::from_secs(61)
        };
        provider.insert_code(
            format!("code-{index}"),
            Code {
                client: "fixture".into(),
                redirect: "notes://login/callback".into(),
                challenge: "challenge".into(),
                subject: "alice".into(),
                issued,
            },
        );
    }
    provider
        .refresh
        .insert("fixture".into(), ("client".into(), "alice".into()));
    let rotate = |provider: &mut Provider, refresh: &str, expired_token| {
        let body = format!("grant_type=refresh_token&refresh_token={refresh}").into_bytes();
        let response = provider.token(
            Some(body),
            FaultConfig {
                expired_token,
                ..Default::default()
            },
        );
        let Response::Content("200 OK", _, body) = response else {
            panic!("refresh was refused")
        };
        serde_json::from_str::<serde_json::Value>(&body).unwrap()
    };
    let old = rotate(&mut provider, "fixture", true);
    let current = rotate(&mut provider, old["refresh_token"].as_str().unwrap(), false);
    let old = old["access_token"].as_str().unwrap();
    let current = current["access_token"].as_str().unwrap();
    assert!(provider.access.contains_key(old));
    provider.scan_past_live = scan_past_live;
    let counts = [8, 3].map(|expected| {
            let before = provider.expires.len();
            provider.inspected = 0;
            let started = Instant::now();
            let response = provider.respond(
                Request {
                    method: "GET".into(),
                    target: "/api/me".into(),
                    bearer: Some(current.into()),
                    form: None,
                },
                FaultConfig::default(),
            );
            let removed = before - provider.expires.len();
            println!(
                "{retained} retained codes, inspected {} entries and pruned {removed} grants in {:?}",
                provider.inspected,
                started.elapsed()
            );
            assert_eq!(removed, expected);
            assert!(
                matches!(response, Response::Content("200 OK", _, body) if body == r#"{"subject":"alice"}"#)
            );
            provider.inspected
        });
    assert_eq!(provider.codes.len(), retained);
    assert!((0..retained).all(|index| provider.codes.contains_key(&format!("code-{index}"))));
    assert_eq!(provider.access.len(), 1);
    assert!(provider.access.contains_key(current));
    assert!(!provider.access.contains_key(old));
    assert_eq!(provider.expires.len(), retained + 1);
    counts
}

#[cfg(test)]
#[test]
fn seeded_expired_code_redemption_leaves_the_ninth_grant_for_maintenance() {
    let mut provider = Provider {
        code_ttl: Duration::from_secs(60),
        ..Provider::default()
    };
    let issued = Instant::now() - Duration::from_secs(61);
    for index in 0..9 {
        provider.insert_code(
            format!("code-{index}"),
            Code {
                client: "fixture".into(),
                redirect: "notes://login/callback".into(),
                challenge: "challenge".into(),
                subject: "alice".into(),
                issued,
            },
        );
    }
    let request = |target, form| Request {
        method: "POST".into(),
        target: String::from(target),
        bearer: None,
        form,
    };
    let response = provider.respond(
        request(
            "/oauth/token",
            Some(b"grant_type=authorization_code&code=code-8".to_vec()),
        ),
        FaultConfig::default(),
    );
    assert!(
        matches!(response, Response::Content("400 Bad Request", _, body)
        if body == r#"{"error":"invalid_grant"}"#)
    );
    assert_eq!(provider.codes.len(), 1);
    assert!(provider.codes.contains_key("code-8"));
    assert_eq!(provider.expires.len(), 1);
    provider.respond(request("/oauth/token", None), FaultConfig::default());
    assert!(provider.codes.is_empty());
    assert!(provider.expires.is_empty());
}

#[cfg(test)]
#[test]
fn a_token_status_fault_answers_its_status_and_spends_nothing() {
    let mut provider = Provider::default();
    provider
        .refresh
        .insert("fixture".into(), ("client".into(), "alice".into()));
    let mut grant = |status| {
        let faults = FaultConfig {
            token_status: status,
            ..FaultConfig::default()
        };
        let form = b"grant_type=refresh_token&refresh_token=fixture".to_vec();
        provider.token(Some(form), faults)
    };
    let refusal = r#"{"error":"invalid_grant"}"#;
    for status in [
        "408 Request Timeout",
        "404 Not Found",
        "503 Service Unavailable",
    ] {
        let answered = grant(Some(status));
        assert!(
            matches!(answered, Response::Content(s, _, body) if s == status && body == refusal)
        );
    }
    assert!(
        matches!(grant(Some("302 Found")), Response::Redirect(to) if to.ends_with("/oauth/moved"))
    );
    // The refresh token was never spent: the same grant is answered once the fault clears.
    assert!(matches!(grant(None), Response::Content("200 OK", ..)));
    assert!(matches!(
        grant(None),
        Response::Content("400 Bad Request", ..)
    ));
    // A chosen body is answered as it is, under the chosen status.
    let faults = FaultConfig {
        token_status: Some("400 Bad Request"),
        token_body: Some(r#"["invalid_grant"]"#),
        ..FaultConfig::default()
    };
    let form = b"grant_type=refresh_token&refresh_token=fixture".to_vec();
    let answered = provider.token(Some(form), faults);
    assert!(
        matches!(answered, Response::Content("400 Bad Request", _, body)
        if body == r#"["invalid_grant"]"#)
    );
}
