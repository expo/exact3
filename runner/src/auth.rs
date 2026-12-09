//! `openAuthSession` (LLP 1069.006): runner session state over [`exact_data_seam::auth`].

pub use exact_data_seam::auth::*;

use crate::{DataSource, Outcome, RequestOut, Response, Runner};

/// A live session: its ticket, target and request, and whether a loopback
/// receiver waits for it instead of a sheet or popup.
#[derive(Clone, Debug)]
struct Live {
    ticket: u64,
    target: String,
    session: Session,
    listened: bool,
}

impl Live {
    /// D3's match, and for a loopback receiver its further check.
    fn accept(&self, got: &str) -> Result<(), String> {
        accept(&self.session, got)?;
        if self.listened {
            one_code_or_error(got)?;
        }
        Ok(())
    }

    /// The address a loopback receiver binds for it: its host and port, since
    /// `127.0.0.1:N` and `[::1]:N` bind independently.
    fn address(&self) -> Option<(&'static str, u16)> {
        let address = loopback_callback(&self.session.callback).map(|(host, port, _)| (host, port));
        address.filter(|_| self.listened)
    }
}

/// The live sessions and the answers settled for them, kept by the runner.
#[derive(Debug, Default)]
pub struct Sessions {
    live: Vec<Live>,
    settled: Vec<(u64, Outcome)>,
    /// Tickets whose session a host opened and must cancel once forgotten.
    opened: Vec<u64>,
}

/// What a host does with an `exact-auth:` request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Arm {
    /// Answered now (a refusal); the host delivers the settled outcome.
    Settled,
    /// Held for the agent: nothing is shown.
    Held,
    /// Open the platform's surface for this session.
    Present(Session),
}

/// How a host reaches a system browser.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Browser {
    /// An authentication session (Apple).
    Native,
    /// A Custom Tab or the default browser, returning by a custom-scheme intent.
    Android,
    /// A popup to the app's callback page, on this origin (the web).
    Web,
    /// None (Linux, D5).
    None,
}

fn response(status: u16, body: &str) -> Outcome {
    Outcome::Response(Response {
        status,
        headers: vec![("content-type".into(), "text/plain".into())],
        body: body.as_bytes().to_vec(),
    })
}

/// Settle `ticket` with `status` and `body` (a host's report, a refusal, or
/// the agent's answer), for the host's next delivery. The live session ends.
pub fn settle<D: DataSource>(runner: &mut Runner<D>, ticket: u64, status: u16, body: &str) {
    let auth = runner.auth_mut();
    auth.live.retain(|l| l.ticket != ticket);
    auth.opened.retain(|t| *t != ticket);
    auth.settled.push((ticket, response(status, body)));
    let line = match status {
        200 => "callback accepted".to_string(),
        499 => "cancelled".to_string(),
        // A refusal's body is its reason, which never carries the URL (D3).
        other if !body.is_empty() => format!("answered {other}: {body}"),
        other => format!("answered {other}"),
    };
    runner.log(format!("auth {ticket}: {line}"));
}

/// A host's report of how the session for `ticket` ended (D3, D4):
/// `Ok(url)` a callback (accepted here, or 502 with the failed check),
/// `Err((status, message))` a cancellation (499) or a failure. Nothing
/// happens for a ticket with no live session (superseded, or answered).
pub fn complete<D: DataSource>(
    runner: &mut Runner<D>,
    ticket: u64,
    result: Result<&str, (u16, &str)>,
) {
    let Some(live) = runner.auth_mut().find(ticket).cloned() else {
        runner.log(format!("auth {ticket}: a late completion, dropped"));
        return;
    };
    match result {
        Ok(url) => match live.accept(url) {
            Ok(()) => settle(runner, ticket, 200, url),
            Err(why) => settle(runner, ticket, 502, &why),
        },
        Err((status, message)) => settle(runner, ticket, status, message),
    }
}

/// Consume a declared Android callback endpoint before navigation, including
/// stale and cold callbacks. Only a matching state selects a live session;
/// its remaining checks can settle 502 without ending another sign-in.
pub fn receive_callback<D: DataSource>(runner: &mut Runner<D>, url: &str) -> bool {
    // A malformed response query still belongs to this endpoint, never to navigation.
    let endpoint = url.split(['?', '#']).next().unwrap_or(url);
    let Some(got) = Url::parse(endpoint) else {
        return false;
    };
    // Recognize the endpoint even with userinfo, then reject it in `complete`.
    let endpoint_matches = |callback: &str| {
        Url::parse(callback).is_some_and(|want| {
            !matches!(want.scheme.as_str(), "http" | "https")
                && want.scheme == got.scheme
                && want.authority.map(str::to_ascii_lowercase)
                    == got
                        .authority
                        .map(|a| a.rsplit('@').next().unwrap_or(a).to_ascii_lowercase())
                && want.path == got.path
        })
    };
    if !callbacks(runner.data().grants())
        .iter()
        .any(|callback| endpoint_matches(callback))
    {
        return false;
    }
    // Read state even if another part of the response is malformed: `complete`
    // must reject that response rather than leave the matching sign-in waiting.
    let query = url
        .split('#')
        .next()
        .unwrap_or(url)
        .split_once('?')
        .map_or("", |(_, q)| q);
    let states: Vec<_> = query_pairs(query)
        .filter_map(|(name, value)| (name == "state").then_some(value))
        .collect();
    let tickets: Vec<_> = runner
        .auth_mut()
        .live
        .iter()
        .filter(|live| {
            endpoint_matches(&live.session.callback)
                && states.iter().any(|state| same(state, &live.session.state))
        })
        .map(|live| live.ticket)
        .collect();
    if let Some(ticket) = tickets.into_iter().find(|t| runner.holds(*t)) {
        complete(runner, ticket, Ok(url));
    }
    true
}

impl Sessions {
    fn find(&self, ticket: u64) -> Option<&Live> {
        self.live.iter().find(|l| l.ticket == ticket)
    }

    /// Whether an outcome waits for delivery on a ticket still `held`.
    pub fn has_settled_for(&self, held: impl Fn(u64) -> bool) -> bool {
        self.settled.iter().any(|(t, _)| held(*t))
    }

    /// The live session for `ticket`, as the agent's answer is checked.
    pub fn live(&self, ticket: u64) -> Option<&Session> {
        self.find(ticket).map(|l| &l.session)
    }
}

/// D1–D3 and D7 for one request, on every host: refuse what the grants or
/// the host can't admit (settled now), hold it under the agent, or hand the
/// host the session to open. `web_origin` is the page's origin on the web.
pub fn arm<D: DataSource>(
    runner: &mut Runner<D>,
    out: &RequestOut,
    agent: bool,
    browser: Browser,
    web_origin: Option<&str>,
) -> Arm {
    let ticket = out.ticket;
    if out.request.reach.origin == crate::CallOrigin::Action {
        settle(
            runner,
            ticket,
            403,
            "auth sessions are refused during a background action",
        );
        return Arm::Settled;
    }
    let body = String::from_utf8_lossy(&out.request.body).into_owned();
    let session = match Session::from_json(&body) {
        Ok(s) => s,
        Err(why) => {
            settle(runner, ticket, 502, &why);
            return Arm::Settled;
        }
    };
    let admitted = runner.data().grants().to_string();
    if let Err(why) = check_grants(
        &session,
        &admitted,
        out.request.grants.as_deref(),
        web_origin,
    ) {
        settle(runner, ticket, 403, &why);
        return Arm::Settled;
    }
    // A loopback callback (LLP 1133.005 D9) other than the page's own: a
    // receiver listens for it, which a page cannot.
    let page = web_origin.map(|o| format!("{}{WEB_CALLBACK_PATH}", o.trim_end_matches('/')));
    let listened = loopback_callback(&session.callback).is_some()
        && page.as_deref() != Some(session.callback.as_str());
    if browser == Browser::Web && listened {
        settle(runner, ticket, 501, "a page cannot listen");
        return Arm::Settled;
    }
    // A request for the same target superseded its predecessor (the runner
    // forgot that ticket).
    let still: Vec<u64> = runner.auth_mut().live.iter().map(|l| l.ticket).collect();
    for t in still {
        if !runner.holds(t) {
            let auth = runner.auth_mut();
            auth.live.retain(|l| l.ticket != t);
            auth.opened.retain(|x| *x != t);
        }
    }
    let live = Live {
        ticket,
        target: out.target.clone(),
        session: session.clone(),
        listened,
    };
    // One sheet per window: another target's sheet or popup refuses this
    // one (D3). A loopback sign-in shows none, so several wait at once, each
    // on its own address; a second on one address fails as its bind would.
    let auth = runner.auth_mut();
    if live.address().is_some() && auth.live.iter().any(|l| l.address() == live.address()) {
        settle(runner, ticket, 502, "port in use");
        return Arm::Settled;
    }
    if !listened
        && auth
            .live
            .iter()
            .any(|l| !l.listened && l.target != out.target)
    {
        settle(runner, ticket, 409, "already open");
        return Arm::Settled;
    }
    runner.auth_mut().live.push(live);
    // Under the agent the hold comes first, on every host: a fixture sign-in
    // needs no browser, so a headless Linux drive can complete one (LLP 1146 D4).
    if agent {
        runner.hold_request(ticket, "auth", &out.target, &session.summary());
        return Arm::Held;
    }
    if browser == Browser::Android
        && Url::parse(&session.callback)
            .is_some_and(|u| matches!(u.scheme.as_str(), "http" | "https"))
    {
        settle(runner, ticket, 501, "Android auth requires a custom-scheme callback; App Links and loopback callbacks are not supported");
        return Arm::Settled;
    }
    if browser == Browser::None {
        runner.auth_mut().live.retain(|l| l.ticket != ticket);
        settle(runner, ticket, 501, "no system browser on this host");
        return Arm::Settled;
    }
    runner.auth_mut().opened.push(ticket);
    runner.log(format!("auth {ticket}: opened"));
    Arm::Present(session)
}

/// A host that decides agent mode itself (the Apple session, as for
/// `share`) holds a session it was handed instead of opening it (D7).
pub fn hold_opened<D: DataSource>(runner: &mut Runner<D>, ticket: u64) {
    let auth = runner.auth_mut();
    let Some(at) = auth.opened.iter().position(|t| *t == ticket) else {
        return;
    };
    auth.opened.remove(at);
    let Some(live) = auth.find(ticket).cloned() else {
        return;
    };
    runner.hold_request(ticket, "auth", &live.target, &live.session.summary());
}

/// The outcome settled for `ticket`, taken for delivery (the web's path).
pub fn take_settled<D: DataSource>(runner: &mut Runner<D>, ticket: u64) -> Option<Outcome> {
    let auth = runner.auth_mut();
    let at = auth.settled.iter().position(|(t, _)| *t == ticket)?;
    Some(auth.settled.remove(at).1)
}

/// Any settled outcome still wanted, for a host that delivers through its
/// admission path (Apple, Linux); settled outcomes for forgotten tickets are
/// dropped.
pub fn take_any_settled<D: DataSource>(runner: &mut Runner<D>) -> Option<(u64, Outcome)> {
    let tickets: Vec<u64> = runner.auth_mut().settled.iter().map(|(t, _)| *t).collect();
    let held: Vec<u64> = tickets.into_iter().filter(|t| runner.holds(*t)).collect();
    let auth = runner.auth_mut();
    auth.settled.retain(|(t, _)| held.contains(t));
    (!auth.settled.is_empty()).then(|| auth.settled.remove(0))
}

/// Sessions a host opened whose tickets the runner no longer holds
/// (superseded, the resource gone, a reload): the host cancels each and
/// drops its late completion (D3). Asked after every commit.
pub fn forgotten<D: DataSource>(runner: &mut Runner<D>) -> Vec<u64> {
    let opened = std::mem::take(&mut runner.auth_mut().opened);
    let (keep, gone): (Vec<u64>, Vec<u64>) = opened.into_iter().partition(|t| runner.holds(*t));
    let auth = runner.auth_mut();
    auth.opened = keep;
    auth.live.retain(|l| !gone.contains(&l.ticket));
    for t in &gone {
        runner.log(format!("auth {t}: cancelled by supersession"));
    }
    gone
}

/// The agent's answer to an auth hold (D7): `type @t <callback URL>` is
/// checked as a host checks a completion, before the hold is spent, so a
/// wrong URL can be corrected; `tap @t cancel` is 499.
pub(crate) fn check_answer<D: DataSource>(
    runner: &mut Runner<D>,
    ticket: u64,
    url: &str,
) -> Result<(), String> {
    let live = runner
        .auth_mut()
        .find(ticket)
        .cloned()
        .ok_or_else(|| format!("not pending: @{ticket}"))?;
    live.accept(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(callback: &str) -> Session {
        Session {
            url: "https://bsky.social/oauth/authorize?client_id=https%3A%2F%2Fapp.example%2Fc.json&request_uri=urn%3Ax&id_token_hint=secret".into(),
            callback: callback.into(),
            state: "s1".into(),
            ephemeral: false,
            message: None,
        }
    }

    #[test]
    fn session_origins_use_effective_ports_and_wildcard_ports() {
        for (grant, url, expected) in [
            (
                "https://login.example:443",
                "https://login.example/authorize",
                true,
            ),
            (
                "https://login.example",
                "https://login.example:443/authorize",
                true,
            ),
            (
                "https://*.example.com:8443",
                "https://login.example.com:8443/authorize",
                true,
            ),
            (
                "https://*.example.com:8443",
                "https://login.example.com/authorize",
                false,
            ),
            (
                "https://*.example.com:8443",
                "https://example.com:8443/authorize",
                false,
            ),
            (
                "https://*.example.com:8443",
                "https://notexample.com:8443/authorize",
                false,
            ),
        ] {
            assert_eq!(
                origin_admits(grant, &Url::parse(url).unwrap()),
                expected,
                "{grant}: {url}"
            );
        }
    }

    /// A held sign-in to the drive's declared fixture shows its URL whole,
    /// for `authorize`; any other keeps D7's redaction, a loopback one
    /// included, and only a loopback origin under the agent is a fixture
    /// (LLP 1146 D4).
    #[test]
    fn a_declared_fixture_s_sign_in_shows_its_url_whole_and_no_other_does() {
        let at = |url: &str| Session {
            url: url.into(),
            callback: "app.test:/cb".into(),
            state: "s".into(),
            ephemeral: false,
            message: None,
        };
        let fixture = "http://127.0.0.1:4400";
        let own = at("http://127.0.0.1:4400/p/spec/authorize?client_id=c&code_challenge=x");
        assert!(
            own.summary_with(Some(fixture)).contains(
                r#""url":"http://127.0.0.1:4400/p/spec/authorize?client_id=c&code_challenge=x""#
            ),
            "{}",
            own.summary_with(Some(fixture))
        );
        let other = at("http://127.0.0.1:4401/authorize?client_id=c&code_challenge=x");
        assert!(!other.summary_with(Some(fixture)).contains("\"url\""));
        assert!(!own.summary_with(None).contains("\"url\""));
        assert_eq!(
            declared_fixture(Some(fixture.into()), true).as_deref(),
            Some(fixture)
        );
        assert_eq!(declared_fixture(Some(fixture.into()), false), None);
        assert_eq!(
            declared_fixture(Some("https://login.example".into()), true),
            None
        );
        assert_eq!(declared_fixture(None, true), None);
    }

    #[test]
    fn an_auth_session_grant_is_an_origin() {
        for good in [
            "auth.session https://login.example",
            "auth.session http://127.0.0.1:4400/",
            "auth.session https://*.okta.com",
        ] {
            assert_eq!(
                session_grant_refusal(&format!("net.fetch https://a.test\n{good}")),
                None,
                "{good}"
            );
        }
        assert_eq!(
            session_grant_refusal("auth.session http://127.0.0.1:4540/p/salesforce").as_deref(),
            Some("grants: `auth.session http://127.0.0.1:4540/p/salesforce` is not an origin. An auth.session grant names a scheme, host and port, and admits every sign-in page there; write `auth.session http://127.0.0.1:4540`")
        );
        let refusal = session_grant_refusal("auth.session login.example").unwrap();
        assert!(
            refusal.ends_with("admits every sign-in page there"),
            "{refusal}"
        );
        // A bare grant names no origin, and another word is not this grant.
        let bare = session_grant_refusal(
            "net.fetch https://a.test
  auth.session  ",
        )
        .unwrap();
        assert!(
            bare.starts_with("grants: `auth.session` names no origin"),
            "{bare}"
        );
        assert_eq!(
            session_grant_refusal("auth.sessions https://x.test/a"),
            None
        );
    }

    #[test]
    fn a_callback_matches_scheme_host_path_and_one_state() {
        let s = session("social.exact.bluesky:/oauth");
        assert!(accept(&s, "social.exact.bluesky:/oauth?code=c&state=s1&iss=x").is_ok());
        for (bad, why) in [
            ("social.exact.bluesky:/other?state=s1", "path"),
            ("social.exact.other:/oauth?state=s1", "scheme"),
            ("social.exact.bluesky:/oauth?code=c", "no state"),
            ("social.exact.bluesky:/oauth?state=s2", "not the request's"),
            (
                "social.exact.bluesky:/oauth?state=s1&state=s1",
                "more than once",
            ),
            ("social.exact.bluesky://evil/oauth?state=s1", "host"),
        ] {
            let e = accept(&s, bad).unwrap_err();
            assert!(e.contains(why), "{bad}: {e}");
            assert!(!e.contains("code="), "never the URL");
        }
        let https = session("https://app.example/.exact/auth/callback");
        assert!(accept(&https, "https://APP.example/.exact/auth/callback?state=s1").is_ok());
        assert!(accept(
            &https,
            "https://u@app.example/.exact/auth/callback?state=s1"
        )
        .is_err());
        assert!(accept(
            &https,
            "https://app.example:444/.exact/auth/callback?state=s1"
        )
        .is_err());
        assert!(accept(&https, "http://app.example/.exact/auth/callback?state=s1").is_err());
        assert!(accept(&https, "https://app.example/.exact/auth/callback/?state=s1").is_err());
    }

    /// A loopback receiver's callback is an authorization response: one
    /// non-empty `code` or one non-empty `error`, never both.
    #[test]
    fn a_loopback_callback_carries_exactly_one_code_or_error() {
        let cb = "http://127.0.0.1:4332/cb";
        for good in [
            "?code=c&state=s1",
            "?state=s1&error=access_denied&iss=x",
            "?code=c&state=s1#x",
        ] {
            assert!(one_code_or_error(&format!("{cb}{good}")).is_ok(), "{good}");
        }
        for bad in [
            "?state=s1",
            "?code=&state=s1",
            "?code=a&code=b&state=s1",
            "?code=c&error=e&state=s1",
            "?error=&state=s1",
            // A fragment is not the query; the receiver drops it too.
            "?state=s1&#&code=c",
        ] {
            let e = one_code_or_error(&format!("{cb}{bad}")).unwrap_err();
            assert!(e.contains("exactly one code or error"), "{bad}: {e}");
        }
    }

    #[test]
    fn grants_admit_the_session_origin_and_the_exact_callback() {
        let grants = "net.fetch https://bsky.social\nauth.session https://bsky.social\nauth.callback social.exact.bluesky:/oauth\nauth.callback https://app.example/.exact/auth/callback";
        let s = session("social.exact.bluesky:/oauth");
        assert!(check_grants(&s, grants, None, None).is_ok());
        let mut other = s.clone();
        other.url = "https://evil.example/authorize".into();
        assert!(check_grants(&other, grants, None, None)
            .unwrap_err()
            .contains("auth.session https://evil.example"));
        let wild = "auth.session https://*.host.bsky.network\nauth.callback x.y:/cb";
        let mut pds = session("x.y:/cb");
        pds.url = "https://morel.us-east.host.bsky.network/oauth/authorize".into();
        assert!(check_grants(&pds, wild, None, None).is_ok());
        let mut unknown = s.clone();
        unknown.callback = "social.exact.bluesky:/other".into();
        assert!(check_grants(&unknown, grants, None, None).is_err());
        // A narrowed source is checked against its own lines.
        assert!(check_grants(&s, grants, Some("auth.session https://bsky.social"), None).is_err());
        // The web: the page's own callback, granted, or implicit on loopback.
        let web = session("https://app.example/.exact/auth/callback");
        assert!(check_grants(&web, grants, None, Some("https://app.example")).is_ok());
        let dev = session("http://127.0.0.1:4173/.exact/auth/callback");
        assert!(check_grants(&dev, grants, None, Some("http://127.0.0.1:4173")).is_ok());
        let far = session("https://other.example/.exact/auth/callback");
        assert!(check_grants(&far, grants, None, Some("https://other.example")).is_err());
    }

    #[test]
    fn a_loopback_callback_is_granted_at_any_port_on_its_ip_literal() {
        let grants =
            "auth.session https://auth.example.test\nauth.callback http://127.0.0.1/auth/callback";
        let mut s = session("http://127.0.0.1:1455/auth/callback");
        s.url = "https://auth.example.test/oauth/authorize?state=s1".into();
        assert!(check_grants(&s, grants, None, None).is_ok());
        assert_eq!(
            loopback_callback(&s.callback),
            Some(("127.0.0.1", 1455, "/auth/callback".into()))
        );
        s.callback = "http://127.0.0.1:2/auth/callback".into();
        assert!(check_grants(&s, grants, None, None).is_ok(), "any port");
        for bad in [
            "http://127.0.0.1:1455/auth/other",
            "http://[::1]:1455/auth/callback",
            "http://localhost:1455/auth/callback",
            "http://127.0.0.1/auth/callback",
            "http://127.0.0.1:0/auth/callback",
            "http://127.0.0.1:80/auth/callback",
            "http://127.0.0.1:01455/auth/callback",
            "http://127.0.0.1:+1455/auth/callback",
            "http://127.0.0.1:1455/auth/callback?x=1",
        ] {
            s.callback = bad.into();
            assert!(check_grants(&s, grants, None, None).is_err(), "{bad}");
        }
        s.callback = "http://localhost:1455/auth/callback".into();
        assert!(check_grants(&s, grants, None, None)
            .unwrap_err()
            .contains("RFC 8252"));
        let s = session("http://127.0.0.1:1455/auth/callback");
        assert!(accept(&s, "http://127.0.0.1:1455/auth/callback?code=c&state=s1").is_ok());
        assert!(accept(&s, "http://127.0.0.1:1456/auth/callback?state=s1").is_err());
        // The receiver's rule: a name is decoded too, a trailing escape
        // decodes, a signed one does not.
        let mut t = session("http://127.0.0.1:1455/auth/callback");
        t.state = "s A".into();
        assert!(accept(&t, "http://127.0.0.1:1455/auth/callback?st%61te=s+%41").is_ok());
        assert_eq!(decode("%+4"), "% 4");
        assert_eq!(
            carrier_callback("auth.callback http://127.0.0.1/cb", None),
            None
        );
    }

    #[test]
    fn the_carrier_callback_and_the_summary() {
        let grants = "auth.callback https://app.example/.exact/auth/callback\nauth.callback social.exact.bluesky:/oauth";
        assert_eq!(
            carrier_callback(grants, None).as_deref(),
            Some("social.exact.bluesky:/oauth")
        );
        assert_eq!(
            carrier_callback(grants, Some("http://127.0.0.1:9/")).as_deref(),
            Some("http://127.0.0.1:9/.exact/auth/callback")
        );
        assert_eq!(carrier_callback("net.fetch https://x", None), None);
        let summary = session("social.exact.bluesky:/oauth").summary();
        assert!(summary.starts_with(r#"{"origin":"https://bsky.social","path":"/oauth/authorize","params":["client_id","request_uri","id_token_hint"],"client_id":"https://app.example/c.json","request_uri":"urn:x""#), "{summary}");
        assert!(
            !summary.contains("secret"),
            "never another parameter's value"
        );
        // A loopback URL is redacted unless the drive declared it its fixture.
        let mut local = session("a.b:/c");
        local.url = "http://127.0.0.1:4400/authorize?client_id=c&code_challenge=x".into();
        assert!(!local.summary().contains(r#""url""#), "{}", local.summary());
        assert!(!summary.contains(r#""url""#));
        let body = session("a.b:/c").to_json();
        assert_eq!(Session::from_json(&body).unwrap(), session("a.b:/c"));
        assert!(
            Session::from_json(r#"{"url":"https://x/","callback":"a.b:/c","state":""}"#).is_err()
        );
        assert!(
            Session::from_json(r#"{"url":"ftp://x/","callback":"a.b:/c","state":"s"}"#).is_err()
        );
        assert!(
            Session::from_json(r#"{"url":"https://x/","callback":"a.b://c","state":"s"}"#).is_ok()
        );
        assert!(
            Session::from_json(r#"{"url":"https://x/","callback":"a.b:c","state":"s"}"#).is_err()
        );
    }

    /// A loopback callback's page says the app's sentence when it gives one
    /// (LLP 1133.005 D9): one line of plain text.
    #[test]
    fn a_session_carries_the_callback_page_s_message() {
        let mut given = session("http://127.0.0.1:1455/auth/callback");
        given.message =
            Some("Your sign-in response has been received. You can close this tab.".into());
        assert_eq!(Session::from_json(&given.to_json()).unwrap(), given);
        for bad in ["", "two\nlines", &"x".repeat(MESSAGE_CHARS + 1)] {
            let mut body = given.clone();
            body.message = Some(bad.into());
            assert!(Session::from_json(&body.to_json()).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn authorization_userinfo_is_refused_without_disclosure() {
        let body = r#"{"url":"https://user:review-secret@login.example.com/authorize?code=hidden","callback":"a.b:/cb","state":"s"}"#;
        let error = Session::from_json(body).unwrap_err();
        assert!(error.contains("userinfo"), "{error}");
        assert!(!error.contains("review-secret"), "{error}");
        let body = r#"{"url":"https://login.example.com/authorize","callback":"https://user:review-secret@app.example/cb","state":"s"}"#;
        let error = Session::from_json(body).unwrap_err();
        assert!(error.contains("userinfo"), "{error}");
        assert!(!error.contains("review-secret"), "{error}");
        let mut direct = session("a.b:/cb");
        direct.url = "https://user:review-secret@login.example.com/authorize".into();
        let summary = direct.summary();
        assert!(summary.contains("https://login.example.com"), "{summary}");
        assert!(!summary.contains("review-secret"), "{summary}");
        let error =
            check_grants(&direct, "auth.session https://*.example.com", None, None).unwrap_err();
        assert!(
            error.contains("userinfo") && !error.contains("review-secret"),
            "{error}"
        );
        direct.url = "https://login.example.com/authorize".into();
        direct.callback = "https://user:review-secret@app.example/cb".into();
        assert!(!direct.summary().contains("review-secret"));
        let error = check_grants(
            &direct,
            "auth.session https://login.example.com",
            None,
            None,
        )
        .unwrap_err();
        assert!(
            error.contains("userinfo") && !error.contains("review-secret"),
            "{error}"
        );
    }

    #[test]
    fn backslashed_https_urls_never_reach_a_grant_refusal() {
        for callback in [
            r"https:\/user:review-secret@app.example/cb",
            r"https://\/user:review-secret@app.example/cb",
            "https://app.example/c\tb@user:review-secret",
        ] {
            let body = format!(
                r#"{{"url":"https://login.example.com/authorize","callback":{callback:?},"state":"s"}}"#
            );
            let error = Session::from_json(&body).unwrap_err();
            assert!(!error.contains("review-secret"), "{error}");
            let mut direct = session(callback);
            direct.url = "https://login.example.com/authorize".into();
            let error = check_grants(
                &direct,
                "auth.session https://login.example.com",
                None,
                None,
            )
            .unwrap_err();
            assert!(!error.contains("review-secret"), "{error}");
        }
    }

    #[test]
    fn single_slash_https_callback_never_reaches_a_grant_refusal() {
        let body = r#"{"url":"https://login.example.com/authorize","callback":"https:/user:review-secret@app.example/cb","state":"s"}"#;
        let error = Session::from_json(body).unwrap_err();
        assert!(!error.contains("review-secret"), "{error}");
        let mut direct = session("https:/user:review-secret@app.example/cb");
        direct.url = "https://login.example.com/authorize".into();
        assert!(!direct.summary().contains("review-secret"));
        let error = check_grants(
            &direct,
            "auth.session https://login.example.com",
            None,
            None,
        )
        .unwrap_err();
        assert!(!error.contains("review-secret"), "{error}");
    }
}
