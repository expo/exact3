//! The sheet's checks against the account link's own sign-in: the authorization URL the OAuth
//! controller makes is the one a sheet opens, on the callback's scheme; a URL that returns
//! anywhere else is refused before launch; a closed sheet is `AccessDenied`. The login it
//! commits lives in the Keychain store, survives a relaunch, and a Keychain locked before first
//! unlock shows `locked`, never signed out.
use exact_apple_auth::{
    answer, exact_apple_auth_sheet_scheme, sheet_scheme, KeychainBackend, Refusal, SheetEnd,
};
use exact_auth_oauth::{
    callback_scheme, AccountState, AuthConfig, AuthError, AuthSessionController,
    LoopbackHttpTransport,
};
use exact_auth_test_idp::{IdpConfig, TestIdp};
use std::sync::atomic::Ordering;
use url::Url;

mod support;
use support::Double;

const CALLBACK: &str = "com.exact.notebook:/oauth";

fn config(idp: &TestIdp) -> AuthConfig {
    AuthConfig {
        issuer: idp.issuer().to_owned(),
        authorization_endpoint: format!("{}/oauth/authorize?fixture=1", idp.issuer()),
        token_endpoint: format!("{}/oauth/token", idp.issuer()),
        client_id: "notebook-ios".into(),
        scopes: vec!["profile".into()],
        callback_uri: CALLBACK.into(),
        access_secret: "auth.access_token".into(),
    }
}

/// Where the provider sends the person once `account` signs in at `url`.
fn signed_in_at(url: &str, account: &str) -> String {
    let mut url = Url::parse(url).unwrap();
    url.query_pairs_mut().append_pair("account", account);
    let agent = ureq::Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .build()
        .new_agent();
    let response = agent.get(url.as_str()).call().unwrap();
    assert_eq!(response.status(), 302);
    response.headers()["Location"].to_str().unwrap().to_owned()
}

/// `url` with its `redirect_uri` pairs replaced by `redirects`.
fn redirected(url: &str, redirects: &[&str]) -> String {
    let mut url = Url::parse(url).unwrap();
    let kept: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(name, _)| name != "redirect_uri")
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect();
    let mut query = url.query_pairs_mut();
    query.clear().extend_pairs(kept);
    for redirect in redirects {
        query.append_pair("redirect_uri", redirect);
    }
    drop(query);
    url.into()
}

type Check = fn(&str, &str) -> Result<String, Refusal>;

/// The launch check's law over a real authorization URL: it opens on the callback's scheme,
/// and refuses a URL that returns to another scheme, another path, twice or nowhere.
fn launch_check_holds(check: Check, url: &str) -> Result<(), String> {
    if check(CALLBACK, url) != Ok("com.exact.notebook".into()) {
        return Err(format!("the controller's own URL does not open: {url}"));
    }
    for redirects in [
        &["com.example.other:/oauth"][..],
        &["com.exact.notebook:/elsewhere"],
        &["com.exact.notebook:/oauth", "com.example.other:/oauth"],
        &[],
    ] {
        if check(CALLBACK, &redirected(url, redirects)) != Err(Refusal::Redirect) {
            return Err(format!("a sheet returning to {redirects:?} opens"));
        }
    }
    Ok(())
}

#[test]
fn a_sheet_opens_on_the_controllers_url_and_signs_in_through_the_keychain() {
    let idp = TestIdp::spawn(IdpConfig {
        allowed_callback_schemes: vec!["com.exact.notebook".into()],
        ..IdpConfig::default()
    })
    .unwrap();
    let (ops, dir) = (Double::default(), tempfile::tempdir().unwrap());
    let open = || {
        KeychainBackend::in_directory(
            ops.clone(),
            "com.exact.notebook",
            "exact.secrets",
            dir.path(),
        )
    };
    let keychain = open().unwrap();
    let mut controller =
        AuthSessionController::new(config(&idp), &keychain, LoopbackHttpTransport).unwrap();
    assert_eq!(
        controller.load_initial().unwrap().state,
        AccountState::SignedOut
    );
    let request = controller.begin_sign_in().unwrap();
    launch_check_holds(sheet_scheme, &request.authorize_url).unwrap();

    let returned = signed_in_at(&request.authorize_url, "alice");
    let callback = answer(SheetEnd::Callback, &returned).unwrap();
    let outcome = controller
        .complete_callback(request.nonce_generation, &callback)
        .unwrap();
    assert!(outcome.ok, "{outcome:?}");
    assert_eq!(controller.snapshot().subject, "alice");
    drop(controller);

    // A relaunch reads the login back; a Keychain locked before first unlock shows it locked.
    let relaunched = open().unwrap();
    let mut controller =
        AuthSessionController::new(config(&idp), &relaunched, LoopbackHttpTransport).unwrap();
    assert_eq!(controller.load_initial().unwrap().subject, "alice");
    ops.locked.store(true, Ordering::SeqCst);
    let mut locked =
        AuthSessionController::new(config(&idp), &relaunched, LoopbackHttpTransport).unwrap();
    assert_eq!(locked.load_initial().unwrap().state, AccountState::Locked);
    ops.locked.store(false, Ordering::SeqCst);
    let unlocked = locked.retry_unlock().unwrap();
    assert_eq!(
        (unlocked.state, unlocked.subject.as_str()),
        (AccountState::SignedIn, "alice")
    );
}

/// A wake before first unlock where data protection still refuses the lease: the store's mark
/// answers that the device is locked, and the account shows `locked`, never unavailable or
/// signed out. Once unlocked, a refusal to open the lease is an ordinary storage failure.
#[cfg(unix)]
#[test]
fn a_lease_refused_before_first_unlock_shows_the_account_locked() {
    use std::os::unix::fs::PermissionsExt;
    let idp = TestIdp::spawn(IdpConfig::default()).unwrap();
    let (ops, dir) = (Double::default(), tempfile::tempdir().unwrap());
    let keychain = KeychainBackend::in_directory(
        ops.clone(),
        "com.exact.notebook",
        "exact.secrets",
        dir.path(),
    )
    .unwrap();
    let load = || {
        let mut controller =
            AuthSessionController::new(config(&idp), &keychain, LoopbackHttpTransport).unwrap();
        let _ = controller.load_initial();
        controller.snapshot().state
    };
    // An earlier launch held the lease.
    assert_eq!(load(), AccountState::SignedOut);
    let mode = |mode| std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(mode));
    mode(0o000).unwrap();
    if std::fs::File::create(dir.path().join("probe")).is_ok() {
        eprintln!("this process ignores permissions; nothing refuses the lease");
        return;
    }
    ops.locked.store(true, Ordering::SeqCst);
    let locked = load();
    ops.locked.store(false, Ordering::SeqCst);
    let refused = load();
    mode(0o700).unwrap();
    assert_eq!(locked, AccountState::Locked);
    assert_eq!(refused, AccountState::Unavailable);
}

#[test]
fn seeded_d_a_sheet_that_takes_its_scheme_from_the_callback_alone_is_refused() {
    fn callback_only(callback: &str, _url: &str) -> Result<String, Refusal> {
        callback_scheme(callback).map_err(|_| Refusal::Callback)
    }
    let url = format!("https://idp.example/authorize?redirect_uri={CALLBACK}&state=s");
    launch_check_holds(sheet_scheme, &url).unwrap();
    let refused = launch_check_holds(callback_only, &url).unwrap_err();
    assert!(refused.contains("com.example.other"), "{refused}");
}

#[test]
fn a_callback_or_url_the_account_link_refuses_never_opens() {
    let url = |redirect: &str| format!("https://idp.example/authorize?redirect_uri={redirect}");
    for callback in [
        "https://app.example/oauth",
        "javascript:alert(1)",
        "notes:",
        " notes://x",
    ] {
        assert_eq!(
            sheet_scheme(callback, &url(callback)),
            Err(Refusal::Callback)
        );
    }
    for page in ["ftp://idp.example/?redirect_uri=notes://login", "not a url"] {
        assert_eq!(sheet_scheme("notes://login", page), Err(Refusal::Url));
    }
    assert_eq!(
        sheet_scheme("notes://login", &url("notes://login")).as_deref(),
        Ok("notes")
    );
}

#[test]
fn a_closed_sheet_is_access_denied_and_never_an_empty_callback() {
    assert_eq!(
        answer(SheetEnd::Cancelled, ""),
        Err(AuthError::AccessDenied)
    );
    assert_eq!(
        answer(SheetEnd::Cancelled, "com.exact.notebook:/oauth?code=c"),
        Err(AuthError::AccessDenied)
    );
    assert_eq!(
        answer(SheetEnd::Failed, ""),
        Err(AuthError::AuthorizationRefused)
    );
    assert_eq!(
        answer(SheetEnd::Callback, ""),
        Err(AuthError::AuthorizationRefused)
    );
    assert_eq!(answer(SheetEnd::Callback, "x:/y").as_deref(), Ok("x:/y"));
}

#[test]
fn the_c_entry_writes_the_scheme_or_its_refusal() {
    let call = |callback: &[u8], url: &[u8], cap: usize| {
        let mut out = vec![0u8; cap];
        // SAFETY: each slice is passed with its own length.
        let n = unsafe {
            exact_apple_auth_sheet_scheme(
                callback.as_ptr(),
                callback.len(),
                url.as_ptr(),
                url.len(),
                out.as_mut_ptr(),
                cap,
            )
        };
        (n, out)
    };
    let url = format!("https://idp.example/a?redirect_uri={CALLBACK}");
    let (n, out) = call(CALLBACK.as_bytes(), url.as_bytes(), 64);
    assert_eq!(&out[..n as usize], b"com.exact.notebook");
    assert_eq!(
        call(CALLBACK.as_bytes(), url.as_bytes(), 4).0,
        Refusal::Space as isize
    );
    assert_eq!(call(b"\xff", url.as_bytes(), 64).0, Refusal::Url as isize);
    assert_eq!(call(CALLBACK.as_bytes(), b"", 64).0, Refusal::Url as isize);
    assert_eq!(
        call(b"https://x/y", url.as_bytes(), 64).0,
        Refusal::Callback as isize
    );
    let other = url.replace("notebook", "other");
    assert_eq!(
        call(CALLBACK.as_bytes(), other.as_bytes(), 64).0,
        Refusal::Redirect as isize
    );
}
