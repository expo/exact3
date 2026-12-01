//! A data module reaches no further than a declared source (LLP 1189
//! §5.12 H3): each drawn request, a header of every class the rule names,
//! a URL with userinfo, a scheme, a method and a body, is written as a
//! declared source and posted to the host, and the two answers are equal:
//! both send it, or both refuse it in the same words.
use exact_js_vm_api::platform::Operation;
use exact_js_vm_api::{Completion, Host, HostArg, RequestId, Shape, Value};
use exact_runner_js_host::{Bounds, ModuleHost, Work};

const GRANTS: &str =
    "net.fetch https://api.test\nnet.fetch http://api.test\nnet.websocket wss://feed.test";

/// A request as both roads write it.
#[derive(Debug)]
struct Drawn {
    method: &'static str,
    url: &'static str,
    header: Option<&'static str>,
    body: bool,
}

/// What the road answered: sent, or refused with these words.
#[derive(Debug, PartialEq)]
enum Answer {
    Sent,
    Refused(String),
}

/// The words of a refusal, without the subject a road names: a declared
/// source's name, which the module's refusal has no need of.
fn words(message: &str) -> String {
    message
        .strip_prefix("`source probe` ")
        .unwrap_or(message)
        .to_owned()
}

/// `drawn` declared as a source and compiled.
fn declared(drawn: &Drawn) -> Answer {
    let mut lines = vec![format!("  url \"{}\"", drawn.url)];
    lines.push(format!("  method \"{}\"", drawn.method));
    if let Some(name) = drawn.header {
        lines.push(format!("  header \"{name}\" \"v\""));
    }
    if drawn.body {
        lines.push("  body json".into());
    }
    let source = format!(
        "shape Ack\n  id: string\n\nsource probe(title: string) as shape Ack\n{}\n\ncomponent App\n  mutation saved as shape Ack\n  action add\n    send saved = probe(\"t\")\n  view\n    text \"x\"\n",
        lines.join("\n")
    );
    match contract::compile(&source) {
        Ok(_) => Answer::Sent,
        Err(error) => Answer::Refused(words(&error.message)),
    }
}

/// `drawn` posted to the host as a module's `fetch` posts it.
fn module(drawn: &Drawn) -> Answer {
    let mut host = ModuleHost::new(GRANTS, Bounds::default(), 1).unwrap();
    let headers = drawn
        .header
        .map(|name| Value::list(vec![Value::str(name), Value::str("v")]));
    let pairs = Shape::List(Box::new(Shape::List(Box::new(Shape::String))));
    let args = vec![
        HostArg::String(drawn.method.into()),
        HostArg::String(drawn.url.into()),
        HostArg::Plan(Value::list(headers.into_iter().collect()), pairs),
        match drawn.body {
            true => HostArg::String("{}".into()),
            false => HostArg::Null,
        },
    ];
    host.post(RequestId(1), Operation::Fetch as u32, args);
    let work = host.take_work();
    match host.next() {
        Some((_, _, Completion::Err { message, .. })) => Answer::Refused(message),
        None if matches!(work[..], [Work::Run { .. }]) => Answer::Sent,
        other => panic!("{drawn:?}: {other:?} {work:?}"),
    }
}

/// The header names the rule draws from: every one it forbids, its two
/// prefixes, names that are not a token, and ordinary names in two cases.
const HEADERS: [&str; 36] = [
    "Accept-Charset",
    "accept-encoding",
    "Access-Control-Request-Headers",
    "access-control-request-method",
    "Connection",
    "content-length",
    "Cookie",
    "cookie2",
    "Date",
    "DNT",
    "expect",
    "Host",
    "keep-alive",
    "Origin",
    "referer",
    "Set-Cookie",
    "TE",
    "trailer",
    "Transfer-Encoding",
    "upgrade",
    "Via",
    "Proxy-Authorization",
    "proxy-x",
    "Sec-Fetch-Site",
    "sec-x",
    "a b",
    "a:b",
    "",
    "é",
    "X-Api-Key",
    "authorization",
    "Accept",
    "content-type",
    "If-None-Match",
    "x-request-id",
    "User-Agent",
];

const URLS: [&str; 9] = [
    "https://api.test/items",
    "https://user:pass@api.test/items",
    "https://user@api.test/items",
    "https://:pass@api.test/items",
    "http://api.test/items",
    "ftp://api.test/items",
    "ws://api.test/items",
    "file:///etc/hosts",
    "data:text/plain,x",
];

const METHODS: [&str; 10] = [
    "GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS", "CONNECT", "TRACE", "patch",
];

fn drawn() -> Vec<Drawn> {
    let mut all = Vec::new();
    for header in HEADERS {
        let (method, url, body) = ("GET", URLS[0], false);
        let header = Some(header);
        all.push(Drawn {
            method,
            url,
            header,
            body,
        });
    }
    for url in URLS {
        all.push(Drawn {
            method: "GET",
            url,
            header: None,
            body: false,
        });
    }
    for method in METHODS {
        for body in [false, true] {
            all.push(Drawn {
                method,
                url: URLS[0],
                header: None,
                body,
            });
        }
    }
    all
}

#[test]
fn every_drawn_request_is_answered_alike_by_a_declared_source_and_a_module() {
    let (mut sent, mut refused, mut differ) = (0, 0, Vec::new());
    for drawn in drawn() {
        let (declared, module) = (declared(&drawn), module(&drawn));
        match &declared {
            Answer::Sent => sent += 1,
            Answer::Refused(_) => refused += 1,
        }
        if declared != module {
            differ.push(format!(
                "{drawn:?}: declared {declared:?}, module {module:?}"
            ));
        }
    }
    println!("{sent} sent, {refused} refused, {} differ", differ.len());
    assert!(differ.is_empty(), "{}", differ.join("\n"));
    assert!(
        sent >= 10 && refused >= 40,
        "{sent} sent, {refused} refused"
    );
}

/// A socket's URL is held to the same rule for userinfo.
#[test]
fn a_socket_with_userinfo_is_refused_in_the_rules_words() {
    let mut host = ModuleHost::new(GRANTS, Bounds::default(), 1).unwrap();
    let args = |url: &str| vec![HostArg::Number(1.), HostArg::String(url.into())];
    host.post(
        RequestId(1),
        Operation::SocketOpen as u32,
        args("wss://user:pass@feed.test/live"),
    );
    assert!(host.take_work().is_empty());
    let Some((_, _, Completion::Err { message, .. })) = host.next() else {
        panic!("a socket with userinfo was not refused")
    };
    assert_eq!(message, "the URL has no user or password");
}

/// A grant set with a line that does not parse admits nothing, as the
/// executor reads it.
#[test]
fn a_malformed_grant_set_admits_nothing() {
    let grants = format!("{GRANTS}\nnet.fetch not a grant");
    let refused = ModuleHost::new(&grants, Bounds::default(), 1).map(|_| ());
    assert_eq!(
        refused,
        Err(
            "the app's grants did not parse: line 4: bad origin `not`: relative URL without a base"
                .into()
        )
    );
}
