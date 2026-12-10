use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};
pub fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Case {
    pub name: String,
    pub subject: String,
    pub entry: String,
    pub steps: Vec<Value>,
    pub observe: Vec<String>,
}
pub fn case(name: &str, subject: &str, entry: &str, steps: Value, observe: &[&str]) -> Case {
    Case {
        name: name.into(),
        subject: subject.into(),
        entry: entry.into(),
        steps: serde_json::from_value(steps).unwrap(),
        observe: observe.iter().map(|s| (*s).into()).collect(),
    }
}
pub const FIXTURE: &str = "apps/web-fixture/routes";
pub const NOTES: &str = "apps/notes";
pub const GATES: &str = "apps/web-fixture/routes/gates";
/// The fixture with a declared resource placeholder: the placeholder dimension of the routed item.
pub const PLACEHOLDER: &str = "apps/web-fixture/routes+placeholder";
/// The app a label names: a checked-in subject, or the fixture written with its placeholder dimension.
pub fn app(label: &str, dir: &Path) -> String {
    if label != PLACEHOLDER {
        return label.into();
    }
    let source = std::fs::read_to_string(root().join(FIXTURE).join("app.contract")).unwrap();
    let declared = source.replace("else empty()", "else empty(title=\"Loading\")");
    assert_ne!(
        source, declared,
        "the fixture's item resource moved: update the placeholder dimension"
    );
    let app = dir.join("placeholder");
    std::fs::create_dir(&app).unwrap();
    std::fs::write(app.join("app.contract"), declared).unwrap();
    std::fs::copy(root().join(FIXTURE).join("app.json"), app.join("app.json")).unwrap();
    app.to_str().unwrap().into()
}
/// A route table with one literal route per punctuation character the compiler admits in a
/// segment, and each route's URL as written. The location table refuses every such table but
/// one with `-`, while the runner opens each URL, so the runner is these rows' reference.
pub fn punctuation(dir: &Path) -> (String, Vec<String>) {
    let shell = |routes: &str| {
        format!("routes nav\n  home \"/\"\n{routes}    item \"/items/:id\"\ncomponent P\n  view\n    column\n      text top(nav).url\n")
    };
    let admitted: Vec<char> = (b'!'..=b'~')
        .map(char::from)
        .filter(|c| c.is_ascii_punctuation() && !"\"\\/?#%".contains(*c))
        .filter(|c| contract::compile(&shell(&format!("    lit \"/a{c}b\"\n"))).is_ok())
        .collect();
    let routes: String = admitted
        .iter()
        .enumerate()
        .map(|(i, c)| format!("    l{i} \"/a{c}b\"\n"))
        .collect();
    let app = dir.join("punctuation");
    std::fs::create_dir(&app).unwrap();
    std::fs::write(app.join("app.contract"), shell(&routes)).unwrap();
    std::fs::write(
        app.join("app.json"),
        r#"{"name":"P","app":{"id":"dev.exact.punctuation","name":"P"}}"#,
    )
    .unwrap();
    let urls = admitted.iter().map(|c| format!("/a{c}b")).collect();
    (app.to_str().unwrap().into(), urls)
}
/// Named shapes that once failed, each on the list until its fix retires it.
pub fn shapes(label: &str, subject: &str) -> Vec<Case> {
    match label {
        FIXTURE => vec![
            case(
                "reload-root-history",
                subject,
                "/items/a",
                json!([{"op":"push","url":"/items/b"},{"op":"reload"},{"op":"back"}]),
                &[],
            ),
            case(
                "forward-after-replaced-root",
                subject,
                "/",
                json!([{"op":"push","url":"/items/a"},{"op":"reply","ticket":1},{"op":"back"},{"op":"open","url":"/?q=first"},{"op":"forward"}]),
                &[],
            ),
            case(
                "back-to-recreated-root",
                subject,
                "/items/a",
                json!([{"op":"open","url":"/"},{"op":"open","url":"/items/a"},{"op":"open","url":"/?q=first"},{"op":"back"}]),
                &[],
            ),
            case("fragment-entry", subject, "/items/a#end", json!([]), &[]),
            case(
                "abort-on-back",
                subject,
                "/items/a",
                json!([{"op":"back"}]),
                &[],
            ),
        ],
        NOTES => vec![case(
            "notes-notfound-entry",
            subject,
            "/unknown",
            json!([{"op":"reply","ticket":1}]),
            &[],
        )],
        PLACEHOLDER => vec![case(
            "placeholder-before-reply",
            subject,
            "/items/a",
            json!([{"op":"reply","ticket":1}]),
            &[],
        )],
        _ => vec![],
    }
}
// Read string tokens, not lines: a row may span lines or share a line with another.
// Raw Contract programs are inventoried separately, never treated as URL literals.
pub fn literals(source: &str) -> Vec<(usize, String)> {
    fn tokens(stream: proc_macro2::TokenStream, out: &mut Vec<(usize, String)>) {
        for t in stream {
            match t {
                proc_macro2::TokenTree::Group(g) => tokens(g.stream(), out),
                proc_macro2::TokenTree::Literal(l) => {
                    if let Ok(s) = syn::parse_str::<syn::LitStr>(&l.to_string()) {
                        out.push((l.span().start().line, s.value()));
                    }
                }
                _ => {}
            }
        }
    }
    let mut out = vec![];
    tokens(source.parse().expect("parse engine table tokens"), &mut out);
    out
}
fn domain(marker: &str) -> Vec<String> {
    let source =
        std::fs::read_to_string(root().join("engine/core-route/tests/url_tables.rs")).unwrap();
    let tail = source
        .split_once(marker)
        .expect("engine URL domain moved: update reader")
        .1;
    literals(&format!("[{}]", tail.split_once(']').unwrap().0))
        .into_iter()
        .map(|(_, v)| v)
        .collect()
}
fn prefixes() -> Vec<String> {
    let mut out = BTreeSet::new();
    out.insert("/missing/".to_owned());
    for subject in [FIXTURE, NOTES] {
        let plan = contract::compile_path(&root().join(subject).join("app.contract")).unwrap();
        for route in &plan.routes {
            let prefix = plan.str(route.pattern).split(':').next().unwrap();
            out.insert(prefix.to_owned());
            out.insert(format!("{prefix}/"));
        }
    }
    out.into_iter().collect()
}
fn template_urls(text: &str) -> Vec<String> {
    if text.contains('\n') {
        return vec![];
    }
    let mut rows = vec![text.to_owned()];
    for (key, values) in [
        ("prefix", prefixes()),
        ("capture", domain("for capture in [")),
        ("suffix", domain("let mut suffixes: Vec<String> = [")),
        ("name", vec!["q".into(), "sort".into()]),
        ("a", vec!["q".into()]),
        ("b", vec!["sort".into()]),
        (
            "path",
            vec![
                "/".into(),
                "/about".into(),
                "/items/a".into(),
                "/notes/1".into(),
            ],
        ),
    ] {
        let token = format!("{{{key}}}");
        if !text.contains(&token) {
            continue;
        }
        rows = rows
            .into_iter()
            .flat_map(|r| {
                values
                    .iter()
                    .map(|v| r.replace(&token, v))
                    .collect::<Vec<_>>()
            })
            .collect();
    }
    rows.into_iter()
        .filter(|r| !r.contains('{') && (r.starts_with('/') || r.starts_with('?')))
        .flat_map(|r| {
            if r.starts_with('?') {
                vec![format!("/{r}"), format!("/items/a{r}")]
            } else {
                vec![r]
            }
        })
        .collect()
}
pub fn url_rows() -> Vec<Value> {
    let sources = [
        "engine/core-route/tests/queries.rs",
        "engine/core-route/tests/urls.rs",
        "engine/core-route/tests/url_tables.rs",
        "location/src/root_tests.rs",
        "location/src/codec.rs",
        "location/src/trial/cases.rs",
    ];
    let mut out = vec![];
    for file in sources {
        for (line, text) in literals(&std::fs::read_to_string(root().join(file)).unwrap()) {
            let urls: Vec<String> = if text.contains('{') {
                template_urls(&text)
            } else if text.starts_with('/') && !text.contains(['{', '\n']) {
                vec![text
                    .replace("/products", "/items/a")
                    .replace("%63ategory", "%71")
                    .replace("category", "q")]
            } else if !text.contains(['{', '\n'])
                && (text.starts_with('?')
                    || !text.contains(' ') && !text.contains(':') && !text.contains('('))
            {
                ["/", "/about", "/items/a"]
                    .iter()
                    .map(|p| {
                        format!(
                            "{p}{}{}",
                            if text.starts_with('?') { "" } else { "?" },
                            text.replace("category", "q").replace("%63ategory", "%71")
                        )
                    })
                    .collect()
            } else {
                vec![]
            };
            let reason = if urls.is_empty() {
                "program, diagnostic or non-URL template token; capture/suffix domains are also expanded separately"
            } else {
                ""
            };
            out.push(
                json!({"source":file,"line":line,"token":text,"urls":urls,"inapplicable":reason}),
            );
        }
    }
    out
}
pub fn entries() -> Vec<String> {
    let mut out: BTreeSet<String> = url_rows()
        .iter()
        .flat_map(|r| {
            r["urls"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap().to_owned())
        })
        .collect();
    // The URL table's domains are read from that table, including future captures.
    let captures = domain("for capture in [");
    let suffixes = domain("let mut suffixes: Vec<String> = [");
    for prefix in prefixes() {
        for capture in &captures {
            for suffix in &suffixes {
                out.insert(format!("{prefix}{capture}{suffix}"));
            }
        }
    }
    for path in ["/", "/about", "/items/a", "/notes/1"] {
        for query in [
            "q=first",
            "q=a+b",
            "q=%2B",
            "q=%c3%a9+",
            "q=%63",
            "q=%26%3D",
            "q",
            "%71=first",
            "q=%ZZ",
            "unread=%ZZ",
            "unread",
            "unread=1&unread=2",
            "_campaign=1",
            "%5Fcampaign=1",
            "q=first&_campaign=1",
            "q=first&",
            "&q=first",
            "%ZZ=1",
            "id=other",
            "q=1&q=2",
            "q=1&%71=2",
            "q=first&unread=1",
        ] {
            out.insert(format!("{path}?{query}"));
        }
    }
    out.extend(["/items/%2e", "/items/..", "/items/.", "/items/a#end"].map(str::to_owned));
    out.into_iter().collect()
}
// These signatures are the router's own operation surface. There is no closed
// operation enum in that crate; the inventory test refuses an unclassified function.
pub fn alphabet() -> Vec<Value> {
    type Verb = fn(
        &exact_route::Table,
        exact_route::Router,
        &str,
    ) -> (exact_route::Router, Option<exact_route::Refusal>);
    let verbs: [(&str, Verb); 4] = [
        ("push", exact_route::push),
        ("replace", exact_route::replace),
        ("go", exact_route::go),
        ("open", exact_route::open),
    ];
    let mut out = vec![json!({"op":"back"}), json!({"op":"forward"})];
    for (op, _) in verbs {
        for url in ["/", "/?q=first", "/about", "/items/a", "/items/b"] {
            out.push(json!({"op":op,"url":url}));
        }
    }
    out.push(json!({"op":"open","url":"/items/a?q=%ZZ"}));
    out
}
pub fn sequences() -> Vec<Vec<Value>> {
    let mut out = vec![vec![]];
    let mut previous = vec![vec![]];
    for _ in 0..4 {
        let mut next = vec![];
        for p in previous {
            for op in alphabet() {
                let mut s = p.clone();
                s.push(op);
                next.push(s);
            }
        }
        out.extend(next.clone());
        previous = next;
    }
    out
}
pub fn witnesses() -> Vec<Case> {
    vec![
        case(
            "repeated-push",
            FIXTURE,
            "/",
            json!([{"op":"push","url":"/items/a"},{"op":"push","url":"/"}]),
            &["visits"],
        ),
        case(
            "replace-tail",
            FIXTURE,
            "/",
            json!([{"op":"push","url":"/items/a"},{"op":"push","url":"/items/b"},{"op":"back"},{"op":"replace","url":"/about"},{"op":"forward"}]),
            &["visits", "url"],
        ),
        case(
            "counter-back",
            FIXTURE,
            "/items/a",
            json!([{"op":"increment"},{"op":"push","url":"/about"},{"op":"back"}]),
            &["count"],
        ),
        case("plus", FIXTURE, "/?q=a+b", json!([]), &["url"]),
        case("reserved", FIXTURE, "/?_campaign=1", json!([]), &["entry"]),
        case(
            "return-A-old-first",
            FIXTURE,
            "/items/a",
            json!([{"op":"push","url":"/items/b"},{"op":"go","url":"/items/a"},{"op":"reply","ticket":1},{"op":"reply","ticket":3}]),
            &["deliveries"],
        ),
        case(
            "refused-live",
            FIXTURE,
            "/items/a",
            json!([{"op":"increment"},{"op":"open","url":"/items/a?q=%ZZ"},{"op":"reply","ticket":1}]),
            &["url", "count", "deliveries"],
        ),
        case(
            "gate-delivery",
            GATES,
            "/items/a",
            json!([{"op":"reply","ticket":1}]),
            &["requests", "cancelled"],
        ),
        case(
            "closed-refresh",
            FIXTURE,
            "/items/a",
            json!([{"op":"push","url":"/"},{"op":"refresh"},{"op":"go","url":"/items/a"}]),
            &["requests"],
        ),
        case(
            "newest-save",
            NOTES,
            "/notes/2",
            json!([{"op":"save"},{"op":"reply","ticket":2},{"op":"save"},{"op":"save"},{"op":"reply","ticket":3},{"op":"land"}]),
            &["requests"],
        ),
        case(
            "notes-draft",
            NOTES,
            "/notes/1",
            json!([{"op":"reply","ticket":1},{"op":"edit","value":"Draft one"},{"op":"push","url":"/notes/2"},{"op":"back"}]),
            &["value"],
        ),
        case(
            "overlay",
            FIXTURE,
            "/",
            json!([{"op":"push","url":"/about"}]),
            &["visible", "title"],
        ),
    ]
}
pub fn programs() -> Vec<Case> {
    let mut out = witnesses();
    out.extend(notes_cases());
    for (name, subject, steps) in [
        (
            "return-A-new-first",
            FIXTURE,
            json!([{"op":"push","url":"/items/b"},{"op":"go","url":"/items/a"},{"op":"reply","ticket":3},{"op":"reply","ticket":1}]),
        ),
        (
            "nearest-copy",
            FIXTURE,
            json!([{"op":"push","url":"/items/b"},{"op":"push","url":"/items/a"},{"op":"push","url":"/about"},{"op":"go","url":"/items/a"}]),
        ),
        (
            "mutation-left",
            FIXTURE,
            json!([{"op":"save"},{"op":"push","url":"/"},{"op":"reply","ticket":2},{"op":"land"},{"op":"go","url":"/items/a"}]),
        ),
        ("gate-cancel", GATES, json!([{"op":"cancelPrerequisite"}])),
        (
            "save-list-overlap",
            NOTES,
            json!([{"op":"reply","ticket":2},{"op":"save"},{"op":"reply","ticket":3},{"op":"land"},{"op":"reply","ticket":1}]),
        ),
        (
            "save-new-first",
            NOTES,
            json!([{"op":"reply","ticket":2},{"op":"save"},{"op":"save"},{"op":"reply","ticket":4},{"op":"land"},{"op":"reply","ticket":3}]),
        ),
    ] {
        out.push(case(
            name,
            subject,
            if subject == NOTES {
                "/notes/2"
            } else {
                "/items/a"
            },
            steps,
            &[],
        ));
    }
    out
}
const fn operations_classified(source: &[u8]) -> bool {
    let mut i = 0;
    while i + 7 < source.len() {
        if source[i] == b'p'
            && source[i + 1] == b'u'
            && source[i + 2] == b'b'
            && source[i + 3] == b' '
            && source[i + 4] == b'f'
            && source[i + 5] == b'n'
            && source[i + 6] == b' '
        {
            let mut end = i + 7;
            while end < source.len() && source[end] != b'(' && source[end] != b'<' {
                end += 1;
            }
            // Names are bounded by punctuation so a new prefix cannot match a read.
            // CheckedTable and TableWork helpers (`counts`, `new`, `observed`, `matches`,
            // `matches_pattern`, `index_named`) prepare and inspect tables without adding transition verbs.
            let known = b" launch( launch_rooted( root( stack( top( depth( params( open( push( replace( replace_entity( reset( back( dismiss( dismiss_group( select( go( validate_restored( counts( new( observed( matches( matches_pattern( index_named( ";
            let mut k = 0;
            let mut matched = false;
            while k < known.len() {
                let mut j = i + 7;
                let mut n = k;
                while j < end && n < known.len() && known[n] == source[j] {
                    j += 1;
                    n += 1;
                }
                if (k == 0 || known[k - 1] == b' ')
                    && j == end
                    && n < known.len()
                    && known[n] == b'('
                {
                    matched = true;
                    break;
                }
                k += 1;
            }
            if !matched {
                return false;
            }
        }
        i += 1;
    }
    true
}
const _: () = assert!(
    operations_classified(include_bytes!("../../../route/src/router.rs")),
    "classify the new router operation in the route product"
);
#[test]
fn seeded_operation_inventory_refuses_an_unused_verb() {
    assert!(operations_classified(b"pub fn push(table: Table) {}"));
    assert!(!operations_classified(b"pub fn teleport(table: Table) {}"));
}

pub fn notes_cases() -> Vec<Case> {
    let table: toml::Value =
        toml::from_str(&std::fs::read_to_string(root().join(NOTES).join("slice.toml")).unwrap())
            .unwrap();
    let rows = table["step"].as_array().unwrap();
    fn drive(rows: &[toml::Value], indices: &[usize]) -> Vec<Value> {
        let mut labels = std::collections::BTreeMap::new();
        let mut ticket = 0;
        let mut out = vec![];
        for &i in indices {
            let row = &rows[i];
            if let Some(url) = row.get("open").and_then(|v| v.as_str()) {
                if !out.is_empty() {
                    out.push(json!({"op":"open","url":url}));
                }
            }
            for event in row
                .get("events")
                .and_then(|v| v.as_array())
                .into_iter()
                .flatten()
            {
                out.push(if let Some(id) = event.get("press") {
                    json!({"op":"press","id":id.as_str().unwrap()})
                } else if let Some(text) = event.get("text") {
                    json!({"op":"edit","value":text[1].as_str().unwrap()})
                } else {
                    json!({"op":"back"})
                });
            }
            if let Some(reply) = row.get("reply") {
                let t = labels[reply["to"].as_str().unwrap()];
                out.push(if let Some(file)=reply.get("body"){json!({"op":"reply","ticket":t,"body":serde_json::from_str::<Value>(&std::fs::read_to_string(root().join(NOTES).join(file.as_str().unwrap())).unwrap()).unwrap()})}else{json!({"op":"reply","ticket":t,"status":0})});
            }
            for work in row
                .get("work")
                .and_then(|v| v.as_array())
                .into_iter()
                .flatten()
            {
                ticket += 1;
                labels.insert(work["label"].as_str().unwrap().to_owned(), ticket);
            }
        }
        out
    }
    let apple =
        std::fs::read_to_string(root().join("apple/tool/tests/simulator/notes.rs")).unwrap();
    let selected = apple
        .split_once("const STEPS: &[usize] = &[")
        .unwrap()
        .1
        .split_once(']')
        .unwrap()
        .0
        .split(',')
        .filter_map(|s| s.trim().parse::<usize>().ok())
        .collect::<Vec<_>>();
    let mut eleven = drive(rows, &selected);
    eleven.push(json!({"op":"quiet"}));
    vec![
        case("notes-eleven", NOTES, "/", json!(eleven), &[]),
        case(
            "notes-slice",
            NOTES,
            "/",
            json!(drive(rows, &(0..18).collect::<Vec<_>>())),
            &[],
        ),
        case(
            "notes-save-left",
            NOTES,
            "/",
            json!([{"op":"reply","ticket":1},{"op":"press","id":"row-2"},{"op":"reply","ticket":2},{"op":"edit","value":"Saved draft"},{"op":"save"},{"op":"back"},{"op":"reply","ticket":3},{"op":"reply","ticket":4},{"op":"press","id":"row-1"}]),
            &[],
        ),
        case(
            "notes-back-request",
            NOTES,
            "/",
            json!([{"op":"reply","ticket":1},{"op":"press","id":"row-2"},{"op":"back"},{"op":"reply","ticket":2}]),
            &[],
        ),
    ]
}
