use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use exact_auth_test_idp::{FaultConfig, IdpConfig, TestIdp};
use serde_json::Value;
use sha2::{Digest, Sha256};
use ureq::http::Response;
use ureq::{Agent, Body};
use url::Url;

const CALLBACK: &str = "notes://login/callback?from=fixture";
const VERIFIER: &str = "this_is_a_verifier_with_at_least_43_characters";
const CLIENT: &str = "notes client & fixture";

fn agent() -> Agent {
    Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .http_status_as_error(false)
        .build()
        .new_agent()
}

fn endpoint(idp: &TestIdp, path: &str) -> Url {
    Url::parse(idp.issuer()).unwrap().join(path).unwrap()
}

fn authorization(idp: &TestIdp) -> Url {
    let mut url = endpoint(idp, "/oauth/authorize");
    url.query_pairs_mut().extend_pairs([
        ("response_type", "code"),
        ("client_id", CLIENT),
        ("redirect_uri", CALLBACK),
        ("state", "state & value"),
        (
            "code_challenge",
            &URL_SAFE_NO_PAD.encode(Sha256::digest(VERIFIER)),
        ),
        ("code_challenge_method", "S256"),
    ]);
    url
}

fn get(url: &Url) -> Response<Body> {
    agent().get(url.as_str()).call().unwrap()
}

fn redirect(response: Response<Body>) -> Url {
    assert_eq!(response.status(), 302);
    Url::parse(response.headers()["Location"].to_str().unwrap()).unwrap()
}

fn token(idp: &TestIdp, fields: &[(&str, &str)]) -> (u16, Value) {
    let form: String = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(fields)
        .finish();
    let mut response = agent()
        .post(endpoint(idp, "/oauth/token").as_str())
        .header("Content-Type", "application/x-www-form-urlencoded")
        .send(form.as_bytes())
        .unwrap();
    (
        response.status().as_u16(),
        serde_json::from_slice(&response.body_mut().read_to_vec().unwrap()).unwrap(),
    )
}

fn code_exchange(
    idp: &TestIdp,
    code: &str,
    client: &str,
    uri: &str,
    verifier: &str,
) -> (u16, Value) {
    token(
        idp,
        &[
            ("grant_type", "authorization_code"),
            ("code", code),
            ("client_id", client),
            ("redirect_uri", uri),
            ("code_verifier", verifier),
        ],
    )
}

fn query(url: &Url, field: &str) -> String {
    url.query_pairs()
        .find(|(key, _)| key == field)
        .unwrap()
        .1
        .into_owned()
}

fn issue_code(idp: &TestIdp) -> String {
    let mut url = authorization(idp);
    url.query_pairs_mut().append_pair("account", "alice");
    query(&redirect(get(&url)), "code")
}

fn status(response: Response<Body>, expected: u16) -> Result<(), u16> {
    let actual = response.status().as_u16();
    if actual == expected {
        Ok(())
    } else {
        Err(actual)
    }
}

#[test]
fn interactive_accounts_and_denial() {
    let idp = TestIdp::spawn(IdpConfig::default()).unwrap();
    let url = authorization(&idp);
    let mut chooser = get(&url);
    assert_eq!(chooser.status(), 200);
    let html = chooser.body_mut().read_to_string().unwrap();
    for (account, label) in [
        ("alice", "Sign in as alice"),
        ("bob", "Sign in as bob"),
        ("deny", "Deny"),
    ] {
        let href = html
            .split("<a href=\"")
            .skip(1)
            .filter_map(|link| link.split_once("\">"))
            .find_map(|(href, tail)| tail.starts_with(label).then_some(href))
            .expect("choice link");
        let target = endpoint(&idp, &href.replace("&amp;", "&"));
        assert_eq!(query(&target, "account"), account);
        let callback = redirect(get(&target));
        assert_eq!(query(&callback, "from"), "fixture");
        assert_eq!(query(&callback, "state"), "state & value");
        assert_eq!(query(&callback, "iss"), idp.issuer());
        if account == "deny" {
            assert_eq!(query(&callback, "error"), "access_denied");
        } else {
            let (http, reply) =
                code_exchange(&idp, &query(&callback, "code"), CLIENT, CALLBACK, VERIFIER);
            assert_eq!(http, 200);
            assert_eq!(reply["subject"], account);
        }
    }
}

#[test]
fn bound_single_use_codes_and_rotating_tokens() {
    let idp = TestIdp::spawn(IdpConfig::default()).unwrap();
    for (client, uri, verifier) in [
        ("other", CALLBACK, VERIFIER),
        (CLIENT, "notes://login/other", VERIFIER),
        (
            CLIENT,
            CALLBACK,
            "incorrect_verifier_with_at_least_43_characters",
        ),
    ] {
        let code = issue_code(&idp);
        assert_invalid_grant(code_exchange(&idp, &code, client, uri, verifier));
        assert_invalid_grant(code_exchange(&idp, &code, CLIENT, CALLBACK, VERIFIER));
    }
    let code = issue_code(&idp);
    let (http, reply) = code_exchange(&idp, &code, CLIENT, CALLBACK, VERIFIER);
    assert_eq!(http, 200);
    assert_eq!(reply["token_type"], "Bearer");
    assert_eq!(reply["expires_in"], 3600);
    assert_eq!(reply["issuer"], idp.issuer());
    assert_invalid_grant(code_exchange(&idp, &code, CLIENT, CALLBACK, VERIFIER));
    let access = reply["access_token"].as_str().unwrap();
    let refresh = reply["refresh_token"].as_str().unwrap();
    let fields = [
        ("grant_type", "refresh_token"),
        ("client_id", CLIENT),
        ("refresh_token", refresh),
    ];
    let (http, rotated) = token(&idp, &fields);
    assert_eq!(http, 200);
    assert_eq!(rotated["subject"], "alice");
    assert!(rotated["access_token"]
        .as_str()
        .is_some_and(|value| value != access));
    assert!(rotated["refresh_token"]
        .as_str()
        .is_some_and(|value| value != refresh));
    assert_invalid_grant(token(&idp, &fields));

    let endpoint = endpoint(&idp, "/api/me");
    assert_eq!(get(&endpoint).status(), 401);
    let mut response = agent()
        .get(endpoint.as_str())
        .header("Authorization", &format!("Bearer {access}"))
        .call()
        .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(
        response.body_mut().read_to_string().unwrap(),
        r#"{"subject":"alice"}"#
    );

    let log = fixture_log(&idp);
    let secrets = [
        code.as_str(),
        VERIFIER,
        access,
        refresh,
        rotated["access_token"].as_str().unwrap(),
        rotated["refresh_token"].as_str().unwrap(),
    ];
    assert_log_redacted(&log, &secrets).unwrap();
    assert_eq!(
        log,
        serde_json::json!({
            "authorize_count": 4, "token_count": 10, "refresh_count": 2, "me_count": 2,
            "last_error": "invalid_token"
        })
    );
}

fn assert_invalid_grant((status, value): (u16, Value)) {
    assert_eq!(status, 400);
    assert_eq!(value, serde_json::json!({"error":"invalid_grant"}));
}

#[test]
fn authorization_refuses_plain_and_absent_challenges() {
    let idp = TestIdp::spawn(IdpConfig::default()).unwrap();
    let valid = authorization(&idp);
    for field in [
        "response_type",
        "client_id",
        "redirect_uri",
        "state",
        "code_challenge",
        "code_challenge_method",
    ] {
        let mut missing = valid.clone();
        missing
            .query_pairs_mut()
            .clear()
            .extend_pairs(valid.query_pairs().filter(|(name, _)| name != field));
        assert_eq!(status(get(&missing), 400), Ok(()), "{field}");
    }
    let mut plain = valid.clone();
    plain
        .query_pairs_mut()
        .clear()
        .extend_pairs(
            valid
                .query_pairs()
                .filter(|(name, _)| name != "code_challenge_method"),
        )
        .append_pair("code_challenge_method", "plain");
    assert_eq!(status(get(&plain), 400), Ok(()));
}

#[test]
fn seeded_authorization_refuses_noncanonical_s256_before_the_chooser_or_code() {
    let idp = TestIdp::spawn(IdpConfig::default()).unwrap();
    let valid = authorization(&idp);
    for (offset, bad_byte) in [(0, '!'), (42, 'B')] {
        let mut challenge = query(&valid, "code_challenge");
        challenge.replace_range(offset..=offset, &bad_byte.to_string());
        for account in [None, Some("alice")] {
            let mut url = valid.clone();
            let mut query = url.query_pairs_mut();
            query
                .clear()
                .extend_pairs(
                    valid
                        .query_pairs()
                        .filter(|(name, _)| name != "code_challenge"),
                )
                .append_pair("code_challenge", &challenge);
            if let Some(account) = account {
                query.append_pair("account", account);
            }
            drop(query);
            assert_eq!(status(get(&url), 400), Ok(()));
        }
    }
}

#[test]
fn authorization_refuses_external_redirects_before_the_chooser_or_code() {
    let idp = TestIdp::spawn(IdpConfig::default()).unwrap();
    let valid = authorization(&idp);
    for uri in [
        "https://external.test/callback",
        "http://external.test/callback",
        "http://127.1/callback",
        "http://2130706433/callback",
        "http://localhost.external.test/callback",
        "javascript:alert(1)",
        "data:text/plain,callback",
        "file:///callback",
        "mailto:user@example.com",
        "tel:+15555550100",
        "ftp://external.test/callback",
        "other://login/callback",
    ] {
        let mut url = valid.clone();
        url.query_pairs_mut()
            .clear()
            .extend_pairs(
                valid
                    .query_pairs()
                    .filter(|(name, _)| name != "redirect_uri"),
            )
            .append_pair("redirect_uri", uri);
        for account in [None, Some("alice")] {
            if let Some(account) = account {
                url.query_pairs_mut().append_pair("account", account);
            }
            let response = get(&url);
            assert_eq!(response.status(), 400, "{uri}");
            assert!(!response.headers().contains_key("Location"));
        }
    }
}

#[test]
fn authorization_accepts_only_the_configured_native_scheme() {
    let idp = TestIdp::spawn(IdpConfig {
        allowed_callback_schemes: ["com.example.notes", "mailto", "tel", "sms", "about", "blob"]
            .map(str::to_owned)
            .to_vec(),
        ..IdpConfig::default()
    })
    .unwrap();
    let valid = authorization(&idp);
    for (uri, expected) in [
        ("com.example.notes:/login/callback", 302),
        (CALLBACK, 400),
        ("mailto:user@example.com", 400),
        ("mailto://login/callback", 400),
        ("tel:/callback", 400),
        ("sms:/callback", 400),
        ("about:/callback", 400),
        ("blob:/callback", 400),
    ] {
        let mut url = valid.clone();
        url.query_pairs_mut()
            .clear()
            .extend_pairs(
                valid
                    .query_pairs()
                    .filter(|(name, _)| name != "redirect_uri"),
            )
            .append_pair("redirect_uri", uri)
            .append_pair("account", "alice");
        let response = get(&url);
        assert_eq!(response.status(), expected);
        if expected == 302 {
            let code = query(&redirect(response), "code");
            assert_eq!(code_exchange(&idp, &code, CLIENT, uri, VERIFIER).0, 200);
        } else {
            assert!(!response.headers().contains_key("Location"));
        }
    }
}

#[test]
fn authorization_accepts_explicit_http_loopback_redirects() {
    let idp = TestIdp::spawn(IdpConfig::default()).unwrap();
    let valid = authorization(&idp);
    for uri in [
        "http://127.0.0.1:1234/callback",
        "http://localhost:1234/callback",
        "http://[::1]:1234/callback",
    ] {
        let mut url = valid.clone();
        url.query_pairs_mut()
            .clear()
            .extend_pairs(
                valid
                    .query_pairs()
                    .filter(|(name, _)| name != "redirect_uri"),
            )
            .append_pair("redirect_uri", uri)
            .append_pair("account", "alice");
        let callback = redirect(get(&url));
        let mut base = callback.clone();
        base.set_query(None);
        assert_eq!(base.as_str(), uri);
        assert_eq!(
            code_exchange(&idp, &query(&callback, "code"), CLIENT, uri, VERIFIER).0,
            200
        );
    }
}

#[test]
fn configured_account_approves_and_expired_access_is_refused() {
    let idp = TestIdp::spawn(IdpConfig {
        accounts: vec!["alice".into(), "bob".into(), "fixture".into()],
        default_account: Some("fixture".into()),
        faults: FaultConfig {
            expired_token: true,
            ..FaultConfig::default()
        },
        ..IdpConfig::default()
    })
    .unwrap();
    let code = query(&redirect(get(&authorization(&idp))), "code");
    let (http, reply) = code_exchange(&idp, &code, CLIENT, CALLBACK, VERIFIER);
    assert_eq!(http, 200);
    assert_eq!(reply["subject"], "fixture");
    assert_eq!(reply["expires_in"], 0);
    let access = reply["access_token"].as_str().unwrap();
    let response = agent()
        .get(endpoint(&idp, "/api/me").as_str())
        .header("Authorization", &format!("Bearer {access}"))
        .call()
        .unwrap();
    assert_eq!(response.status(), 401);
}

fn fixture_log(idp: &TestIdp) -> Value {
    let mut response = get(&endpoint(idp, "/fixture/log"));
    serde_json::from_slice(&response.body_mut().read_to_vec().unwrap()).unwrap()
}

fn assert_log_redacted(log: &Value, secrets: &[&str]) -> Result<(), &'static str> {
    let text = log.to_string();
    if secrets.iter().any(|secret| text.contains(secret)) {
        return Err("diagnostic contains a credential");
    }
    Ok(())
}

#[test]
fn seeded_discloses_token_in_fixture_log() {
    let idp = TestIdp::spawn(IdpConfig {
        faults: FaultConfig {
            token_in_subject: true,
            ..FaultConfig::default()
        },
        ..IdpConfig::default()
    })
    .unwrap();
    let code = issue_code(&idp);
    let (status, reply) = code_exchange(&idp, &code, CLIENT, CALLBACK, VERIFIER);
    assert_eq!(status, 200);
    let refresh = reply["refresh_token"].as_str().unwrap();
    assert!(reply["subject"].as_str() == Some(refresh));
    let clean = fixture_log(&idp);
    assert_log_redacted(&clean, &[refresh]).unwrap();
    let mut disclosed = clean;
    disclosed["last_error"] = reply["subject"].clone();
    assert_eq!(
        assert_log_redacted(&disclosed, &[refresh]),
        Err("diagnostic contains a credential")
    );
}

#[test]
fn expired_authorization_codes_are_invalid_grants() {
    let idp = TestIdp::spawn(IdpConfig {
        code_ttl: Some(std::time::Duration::ZERO),
        ..IdpConfig::default()
    })
    .unwrap();
    let code = issue_code(&idp);
    assert_invalid_grant(code_exchange(&idp, &code, CLIENT, CALLBACK, VERIFIER));
}

/// A refresh grant for `refresh` on `idp`.
fn refresh_grant(idp: &TestIdp, refresh: &str) -> (u16, Value) {
    let fields = [
        ("grant_type", "refresh_token"),
        ("client_id", CLIENT),
        ("refresh_token", refresh),
    ];
    token(idp, &fields)
}

/// The bearer endpoint's status for `access`.
fn bearer_status(idp: &TestIdp, access: &str) -> u16 {
    let response = agent()
        .get(endpoint(idp, "/api/me").as_str())
        .header("Authorization", &format!("Bearer {access}"))
        .call()
        .unwrap();
    response.status().as_u16()
}

/// A refresh token, once its grant was decided, is spent: a second grant for it is refused
/// even while the first one's answer is still held.
fn spent_before_answered(reuse: (u16, Value)) -> Result<(), String> {
    match reuse {
        (400, value) if value == serde_json::json!({"error":"invalid_grant"}) => Ok(()),
        seen => Err(format!("a refresh token was granted twice: {seen:?}")),
    }
}

#[test]
fn seeded_a_held_refresh_answer_leaves_its_refresh_token_unspent() {
    let idp = TestIdp::spawn(IdpConfig {
        access_ttl: Some(std::time::Duration::from_secs(120)),
        ..IdpConfig::default()
    })
    .unwrap();
    let code = issue_code(&idp);
    let (_, reply) = code_exchange(&idp, &code, CLIENT, CALLBACK, VERIFIER);
    assert_eq!(reply["expires_in"], 120);
    let refresh = reply["refresh_token"].as_str().unwrap().to_owned();
    let access = reply["access_token"].as_str().unwrap().to_owned();

    // The link: the answer is held after its grant was decided; the refresh token it spent
    // is refused at once, and the held answer carries the rotated pair when released.
    idp.hold_refresh();
    let held = std::thread::scope(|scope| {
        let first = scope.spawn(|| refresh_grant(&idp, &refresh));
        assert!(idp.wait_refresh_held(std::time::Duration::from_secs(10)));
        spent_before_answered(refresh_grant(&idp, &refresh)).unwrap();
        idp.release_refresh();
        first.join().unwrap()
    });
    assert_eq!(held.0, 200);
    let rotated = held.1["refresh_token"].as_str().unwrap().to_owned();
    assert_ne!(rotated, refresh);
    assert_eq!(idp.refreshes(), 2);

    // The controls: an expired access token and a bearer refused whatever it is answer 401;
    // a revoked refresh token is an invalid grant.
    let current = held.1["access_token"].as_str().unwrap().to_owned();
    assert_eq!(bearer_status(&idp, &current), 200);
    idp.set_faults(FaultConfig {
        reject_bearer: true,
        ..FaultConfig::default()
    });
    assert_eq!(bearer_status(&idp, &current), 401);
    idp.set_faults(FaultConfig::default());
    idp.expire_access();
    assert_eq!(bearer_status(&idp, &current), 401);
    assert_eq!(bearer_status(&idp, &access), 401);
    idp.revoke_refresh();
    spent_before_answered(refresh_grant(&idp, &rotated)).unwrap();
    assert_eq!(idp.refreshes(), 3);

    // The seed: a refresh token whose grant has not been decided yet, as a provider that
    // held the request instead of its answer would leave it, is granted again.
    let code = issue_code(&idp);
    let (_, reply) = code_exchange(&idp, &code, CLIENT, CALLBACK, VERIFIER);
    let unspent = reply["refresh_token"].as_str().unwrap();
    assert!(spent_before_answered(refresh_grant(&idp, unspent)).is_err());
}

#[test]
fn the_requests_answered_are_served_in_order_with_their_status() {
    let idp = TestIdp::spawn(IdpConfig::default()).unwrap();
    let code = issue_code(&idp);
    let (_, reply) = code_exchange(&idp, &code, CLIENT, CALLBACK, VERIFIER);
    let access = reply["access_token"].as_str().unwrap().to_owned();
    let refresh = reply["refresh_token"].as_str().unwrap().to_owned();
    idp.expire_access();
    assert_eq!(bearer_status(&idp, &access), 401);
    let (_, rotated) = refresh_grant(&idp, &refresh);
    fixture_log(&idp);
    assert_eq!(
        bearer_status(&idp, rotated["access_token"].as_str().unwrap()),
        200
    );
    // The fixture log's own request is not among them.
    let served: Vec<_> = (idp.served().iter())
        .map(|served| format!("{} {} {}", served.method, served.path, served.status))
        .collect();
    assert_eq!(
        served,
        [
            "GET /oauth/authorize 302",
            "POST /oauth/token 200",
            "GET /api/me 401",
            "POST /oauth/token 200",
            "GET /api/me 200",
        ]
    );
}
