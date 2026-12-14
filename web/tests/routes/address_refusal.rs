use exact_static_web::{build, Build};
use std::{fs, path::Path};

const REFUSAL: &str = "web.credential-in-address";
const MANIFEST: &str = include_str!("history-app.json");
const PATH: &str = r#"    nav = push(nav, path("item", draft))"#;
const QUERY: &str = r#"    nav = push(nav, path("item", "ordinary") + `?q=${draft}`)"#;
const FORM: &str = r#"      input type="password" value=draft input=edit aria-label="Credential""#;

fn route(declarations: &str, edit: &str, action: &str, view: &str) -> String {
    format!(
        r#"routes nav:
  home "/":
    item "/items/:id"
component App:
  state draft = ""
{declarations}  action edit(value: string):
{edit}
  action next:
{action}
  view:
    column:
      text top(nav).url
{view}
      button press=next:
        text "Next"
"#
    )
}

fn field(action: &str, properties: &str) -> String {
    route(
        "",
        "    draft = value",
        action,
        &format!(r#"      input {properties} value=draft input=edit aria-label="Credential""#),
    )
}

fn mutation(url: &str) -> String {
    let source = route(
        r#"  mutation reply as shape Reply then finish
  action finish:
    nav = push(nav, path("item", match reply { case some(answer) => answer.id, case none => "none" }))
"#,
        "    draft = value",
        "    send reply = write(draft)",
        FORM,
    );
    let (routes, app) = source.split_once("component App:").unwrap();
    format!(
        r#"{}type Reply = {{ id: string }}
source write(value: string) -> Reply:
  url "{url}"
  method "POST"
  body json
component App:{app}"#,
        routes
            .replace("  home \"/\":", "  tab home \"/\":")
            .replace(
                "    item \"/items/:id\"\n",
                "    item \"/items/:id\"\n  tab other \"/other\"\n"
            ),
    )
}

fn form(shared: bool) -> String {
    if shared {
        let source = route(
            r#"  state account = Account(email="", password="")
  action editEmail(value: string):
    account = Account(email=value, password=account.password)
"#,
            "    account = Account(email=account.email, password=value)",
            r#"    nav = push(nav, path("item", account.email))"#,
            &format!(
                "{}\n{}",
                FORM.replace("value=draft", "value=account.password"),
                r#"      input type="email" value=account.email input=editEmail aria-label="Email""#
            ),
        );
        let (routes, app) = source.split_once("component App:").unwrap();
        format!("{routes}type Account = {{ email: string, password: string }}\ncomponent App:{app}")
    } else {
        route(
            "  state email = \"\"\n  action editEmail(value: string):\n    email = value\n",
            "    draft = value",
            r#"    nav = push(nav, path("item", email))"#,
            &format!(
                "{FORM}\n{}",
                r#"      input type="email" value=email input=editEmail aria-label="Email""#
            ),
        )
    }
}

fn publication(source: &str, mut check: impl FnMut(&exact_op::Envelope, &Path, bool)) {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    fs::create_dir(&app).unwrap();
    fs::write(app.join("app.json"), MANIFEST).unwrap();
    fs::write(app.join("app.contract"), source).unwrap();
    for (mode, development) in [("development", true), ("release", false)] {
        let out = temp.path().join(mode);
        let result = build(&Build {
            app: app.clone(),
            out: out.clone(),
            development,
            fragment: None,
        });
        check(&result, &out, development);
    }
}

fn refuses(name: &str, source: &str, sinks: &[&str], label: &str) {
    publication(source, |built, out, _| {
        let findings = built
            .findings
            .iter()
            .filter(|finding| finding.id == REFUSAL)
            .collect::<Vec<_>>();
        assert_eq!(findings.len(), sinks.len(), "{name}: {:?}", built.findings);
        for sink in sinks {
            let finding = findings
                .iter()
                .find(|finding| finding.message.contains(&format!("`{sink}`")))
                .unwrap_or_else(|| panic!("{name}: expected {sink}, got {findings:?}"));
            assert!(finding.fixes.iter().any(|fix| {
                fix.title.contains("request body")
                    && fix.title.contains("its own action")
                    && fix.title.contains("slot of its own")
            }));

            let at = finding.range.as_ref().expect("the address range");
            assert_eq!(at.file, "app/app.contract");
            let text = &source[at.start..at.end];
            let before = &source[..at.start];
            if finding.message.contains("router's address") {
                assert!(text.starts_with("nav = "), "{name}: {text:?}");
                let action = before
                    .lines()
                    .rev()
                    .find(|line| line.trim_start().starts_with("action "))
                    .unwrap()
                    .trim_start();
                assert_eq!(
                    action["action ".len()..].split(['(', ' ', ':']).next(),
                    Some(*sink)
                );
            } else if finding.message.contains("request URL") {
                let declaration = if finding.message.contains("of resource") {
                    "resource"
                } else {
                    "mutation"
                };
                assert_eq!(text, declaration);
                assert!(source[at.start..].starts_with(&format!("{declaration} {sink} ")));
            } else if *sink == "href" {
                assert!(text.starts_with("link href="), "{name}: {text:?}");
            } else {
                assert_eq!(*sink, "imageSource");
                assert!(text.starts_with("image "), "{name}: {text:?}");
            }

            assert_eq!(finding.related.len(), 1, "{name}: {finding:?}");
            let field = &finding.related[0].range;
            assert_eq!(field.file, "app/app.contract");
            let field = &source[field.start..field.end];
            assert!(field.starts_with("input "), "{name}: {field:?}");
            assert!(
                field.contains(&format!("aria-label=\"{label}\"")),
                "{name}: {field:?}"
            );
        }
        assert_ne!(built.exit_code, 0);
        assert!(!out.exists());
    });
}

#[test]
fn seeded_path() {
    refuses(
        "path",
        &field(PATH, r#"type="password""#),
        &["next"],
        "Credential",
    );
}

#[test]
fn seeded_query() {
    refuses(
        "query",
        &field(QUERY, r#"type="password""#),
        &["next"],
        "Credential",
    );
}

#[test]
fn seeded_fragment() {
    let fragment = QUERY.replace("?q=", "#");
    refuses(
        "fragment",
        &field(&fragment, r#"type="password""#),
        &["next"],
        "Credential",
    );
}

#[test]
fn seeded_derive_and_second_action() {
    let source = route(
        "  state saved = \"\"\n  derive token = `t-${draft}`\n  action save:\n    saved = token\n",
        "    draft = value",
        &PATH.replace("draft", "saved"),
        &format!("{FORM}\n      button press=save:\n        text \"Save\""),
    );
    refuses("derive", &source, &["next"], "Credential");
}

#[test]
fn seeded_resource_url() {
    refuses(
        "resource",
        include_str!("visit-resource.contract"),
        &["answer"],
        "Password",
    );
}

#[test]
fn seeded_mutation_url() {
    refuses(
        "mutation",
        &mutation("https://requests.example/write/{value}"),
        &["reply"],
        "Credential",
    );
}

fn property(name: &str, node: &str, sink: &str) {
    let source = route(
        "",
        "    draft = value",
        r#"    nav = push(nav, "/items/ordinary")"#,
        &format!("{FORM}\n{node}"),
    );
    refuses(name, &source, &[sink], "Credential");
}

#[test]
fn seeded_link() {
    property(
        "link",
        "      link href=`/items/ordinary#${draft}`:\n        text \"Open\"",
        "href",
    );
}

#[test]
fn seeded_image() {
    property(
        "image",
        "      image `https://routes.example/${draft}`",
        "imageSource",
    );
}

#[test]
fn seeded_one_time_code() {
    refuses(
        "one-time-code",
        &field(QUERY, r#"autocomplete="one-time-code""#),
        &["next"],
        "Credential",
    );
}

#[test]
fn seeded_card() {
    refuses(
        "cc-number",
        &field(QUERY, r#"autocomplete="cc-number""#),
        &["next"],
        "Credential",
    );
}

#[test]
fn seeded_password_toggle() {
    let source = route(
        "  state visible = false\n  action toggle:\n    visible = !visible\n",
        "    draft = value",
        PATH,
        &format!(
            "{}\n      button press=toggle:\n        text \"Toggle\"",
            FORM.replace(
                r#"type="password""#,
                r#"type=(visible ? "text" : "password")"#
            ),
        ),
    );
    refuses("toggle", &source, &["next"], "Credential");
}

#[test]
fn seeded_record_slot_is_carried_whole() {
    refuses("record", &form(true), &["next"], "Credential");
}

const RECORDER: &str = "r._log=[]";
const DRAIN: &str = "function drain(";

fn continuation(built: &exact_op::Envelope) -> Option<&str> {
    built.result["regions"]["continuation"]
        .as_str()
        .map(|path| path.strip_prefix('/').unwrap())
}

/// An admitted page records edits inline and delivers them on activation.
/// The drain can live in the continuation imported by that page.
fn verdict_failures(
    name: &str,
    class: &str,
    built: &exact_op::Envelope,
    out: &Path,
) -> Vec<String> {
    let mut failures = Vec::new();
    if built.exit_code != 0 || !built.findings.is_empty() {
        failures.push(format!(
            "{name}: exit {}, {:?}",
            built.exit_code, built.findings
        ));
    }
    let replay = continuation(built).map(|path| {
        let module = fs::read_to_string(out.join(path)).unwrap();
        (format!(r#"import("{path}")"#), module.contains(DRAIN))
    });
    let documents = built.result["control_needs"].as_object();
    for (file, needs) in documents.into_iter().flatten() {
        let verdict = &needs["early_input"];
        if verdict["class"] != class {
            failures.push(format!("{name}/{file}: verdict {verdict} is not {class}"));
        }
        let admitted = verdict.get("awaited").is_none();
        let html = fs::read_to_string(out.join(file)).unwrap();
        let script = super::recorded::inline_scripts(&html);
        let drains = script.contains(DRAIN)
            || replay
                .as_ref()
                .is_some_and(|(load, drains)| *drains && script.contains(load.as_str()));
        for (part, present) in [(RECORDER, script.contains(RECORDER)), (DRAIN, drains)] {
            if present != admitted {
                failures.push(format!(
                    "{name}/{file}: admitted {admitted}, carries `{part}` {present}"
                ));
            }
        }
    }
    if documents.is_none_or(|documents| documents.is_empty()) {
        failures.push(format!("{name}: no document has an admission verdict"));
    }
    failures
}

#[test]
fn ordinary_addresses_publish() {
    // Each case publishes without a finding. Only `body` is admitted to ordered early input
    // (`editors`): its press sends a request, and the reply's action, not the press, moves the
    // route. In every other case a press moves the route, so the route around the field reads
    // state a replay changes (`dependent-presence`); in `unknown-autocomplete` the field's
    // autocomplete reads the state its toggle changes, the clause checked first
    // (`dependent-attribute`). The browser rows of `web/tests/adoption/` drive admitted pages.
    let constant = r#"    nav = push(nav, "/items/ordinary")"#;
    let cases = [
        (
            "comparison",
            "dependent-presence",
            route(
                "  state confirm = \"\"\n",
                "    draft = value",
                &format!("    if draft == confirm:\n  {constant}"),
                FORM,
            ),
        ),
        (
            "count",
            "dependent-presence",
            route(
                "  derive valid = draft.length >= 8\n",
                "    draft = value",
                r#"    nav = push(nav, valid ? "/items/a" : "/items/b")"#,
                FORM,
            ),
        ),
        // Both mutation doors check the live mount and return the original reply verdict.
        ("body", "editors", mutation("https://requests.example/write")),
        ("off", "dependent-presence", field(QUERY, r#"autocomplete="off""#)),
        (
            "amount",
            "dependent-presence",
            field(QUERY, r#"autocomplete="transaction-amount""#),
        ),
        (
            "unknown-autocomplete",
            "dependent-attribute",
            route(
                "  state kind = \"name\"\n  action toggle:\n    kind = kind == \"name\" ? \"email\" : \"name\"\n",
                "    draft = value",
                QUERY,
                &format!(
                    "{}\n      button press=toggle:\n        text \"Toggle\"",
                    FORM.replace(r#"type="password""#, "autocomplete=kind"),
                ),
            ),
        ),
        ("separate-fields", "dependent-presence", form(false)),
    ];
    let mut failures = Vec::new();
    for (name, class, source) in cases {
        publication(&source, |built, out, development| {
            failures.extend(verdict_failures(
                &format!("{name}/{development}"),
                class,
                built,
                out,
            ));
        });
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn seeded_ordinary_publication_checks() {
    // A bound field without a reader publishes with a warning.
    let constant = r#"    nav = push(nav, "/items/ordinary")"#;
    let unread = route(
        "",
        "    draft = value",
        constant,
        r#"      input value=draft aria-label="Note""#,
    );
    publication(&unread, |built, out, _| {
        assert_eq!(built.exit_code, 0);
        let failures = verdict_failures("finding", "foreign-writer", built, out);
        assert_eq!(failures.len(), 1, "{failures:?}");
        assert!(failures[0].contains("web.control-readonly"), "{failures:?}");
    });
    publication(
        &mutation("https://requests.example/write"),
        |built, out, _| {
            assert_eq!(
                verdict_failures("body", "editors", built, out),
                Vec::<String>::new()
            );
            let swapped = verdict_failures("swapped", "dependent-presence", built, out);
            assert_eq!(swapped.len(), 3, "{swapped:?}");
            assert!(
                swapped
                    .iter()
                    .all(|f| f.contains("is not dependent-presence")),
                "{swapped:?}"
            );
            let page = out.join("index.html");
            let html = fs::read_to_string(&page).unwrap();
            let (activate, skip) = match continuation(built) {
                Some(path) => (format!(r#"import("{path}")"#), "Promise.resolve({})"),
                None => (DRAIN.to_owned(), "function skipped("),
            };
            for (anchor, replace, missing) in [
                (RECORDER, "r._log=null", RECORDER),
                (activate.as_str(), skip, DRAIN),
            ] {
                assert_eq!(html.matches(anchor).count(), 1);
                fs::write(&page, html.replace(anchor, replace)).unwrap();
                let failures = verdict_failures("missing", "editors", built, out);
                assert_eq!(
                    failures,
                    [format!(
                        "missing/index.html: admitted true, carries `{missing}` false"
                    )]
                );
            }
            if let Some(path) = continuation(built) {
                fs::write(&page, html).unwrap();
                let file = out.join(path);
                let module = fs::read_to_string(&file).unwrap();
                assert_eq!(module.matches(DRAIN).count(), 1);
                fs::write(file, module.replace(DRAIN, "function skipped(")).unwrap();
                let failures = verdict_failures("missing", "editors", built, out);
                assert_eq!(failures.len(), 3, "{failures:?}");
                assert!(failures
                    .iter()
                    .all(|f| f.ends_with("carries `function drain(` false")));
            }
        },
    );
}

#[test]
fn seeded_known_alternative_with_an_unenumerable_peer() {
    let source = route(
        "  state hint = \"name\"\n  state visible = false\n  action toggle:\n    visible = !visible\n",
        "    draft = value",
        QUERY,
        &format!(
            "{}\n      button press=toggle:\n        text \"Toggle\"",
            FORM.replace(
                r#"type="password""#,
                r#"autocomplete=(visible ? hint : "one-time-code")"#,
            ),
        ),
    );
    refuses("known alternative", &source, &["next"], "Credential");
}

#[test]
fn authored_handler_argument_is_separate_from_typed_value() {
    let source = r#"routes nav:
  tab home "/":
    item "/items/:id"
  tab other "/other"
component App:
  state draft = ""
  action edit(id: string, value: string):
    draft = value
    nav = push(nav, path("item", id))
  view:
    main:
      text top(nav).url
      input type="password" value=draft input=edit("ordinary") aria-label="Credential"
"#;
    publication(source, |built, _, _| {
        assert_eq!(built.exit_code, 0, "{:?}", built.findings);
    });
    refuses(
        "typed argument",
        &source.replace(r#"path("item", id)"#, r#"path("item", value)"#),
        &["edit"],
        "Credential",
    );
}

#[test]
fn a_carried_condition_leaves_the_selected_values_clean() {
    let source = r#"routes nav:
  home "/":
    item "/items/:id"
type Account = {
  credential: string,
  allowed: bool,
}
component App:
  state account = Account(credential="", allowed=true)
  state chosen = "ordinary"
  action edit(value: string):
    account = Account(credential=value, allowed=account.allowed)
  action choose:
    if account.allowed:
      chosen = "a"
  action next:
    nav = push(nav, path("item", account.allowed ? chosen : "b"))
  view:
    column:
      text top(nav).url
      input type="password" value=account.credential input=edit aria-label="Credential"
      button press=choose:
        text "Choose"
      button press=next:
        text "Next"
"#;
    publication(source, |built, _, _| {
        assert_eq!(built.exit_code, 0, "{:?}", built.findings);
    });
    refuses(
        "selected value",
        &replace_once(
            source,
            "account.allowed ? chosen",
            "account.allowed ? account.credential",
        ),
        &["next"],
        "Credential",
    );
}

#[test]
fn a_body_argument_stays_separate_from_a_url_argument() {
    let source = mutation("https://requests.example/write/{item}")
        .replace(
            "source write(value: string)",
            "source write(item: string, value: string)",
        )
        .replace("write(draft)", r#"write("ordinary", draft)"#);
    publication(&source, |built, _, _| {
        assert_eq!(built.exit_code, 0, "{:?}", built.findings);
    });
    refuses(
        "URL argument",
        &source.replace(r#"write("ordinary", draft)"#, r#"write(draft, "ordinary")"#),
        &["reply"],
        "Credential",
    );
}

#[test]
fn seeded_visit_urls_report_each_address() {
    let source = include_str!("history-commits-scalar-password.contract");
    let edits = [
        (
            r#"nav = push(nav, "/items/b")"#,
            r#"nav = push(nav, path("item", draft))"#,
        ),
        (
            "  action refuse:\n    divisor = 1 / divisor",
            "  action refuse:\n    nav = push(nav, path(\"item\", \"b\") + `?q=${draft}`)",
        ),
        (
            r#"      text top(nav).url testId="route""#,
            "      text top(nav).url testId=\"route\"\n      text searchParam(top(nav), \"q\") testId=\"query\"",
        ),
    ];
    let source = edits
        .into_iter()
        .fold(source.to_owned(), |source, (from, to)| {
            assert_eq!(source.matches(from).count(), 1);
            source.replacen(from, to, 1)
        });
    refuses("visit URLs", &source, &["next", "refuse"], "Password");
}

fn replace_once(source: &str, from: &str, to: &str) -> String {
    assert_eq!(source.matches(from).count(), 1, "{from}");
    source.replacen(from, to, 1)
}

#[test]
fn seeded_delegated_change_payload() {
    let source = replace_once(
        include_str!("private-change-value-row.contract"),
        "    carried = value",
        "    carried = value\n    nav = push(nav, path(\"detail\") + `?q=${value}`)",
    );
    refuses("delegated change", &source, &["carry"], "Password");
}

#[test]
fn seeded_input_reaches_outer_ancestor() {
    let source = route(
        r#"  action search(value: string):
    nav = push(nav, path("item", "search") + `?q=${value}`)
  action focusSearch:
    draft = ""
"#,
        "    draft = value",
        r#"    nav = push(nav, path("item", "ordinary"))"#,
        r#"      column input=search focus=focusSearch:
        column input=edit:
          input type="password" aria-label="Password""#,
    );
    refuses("outer input handler", &source, &["search"], "Password");
}

#[test]
fn seeded_delegated_range_limit() {
    let source = route(
        r#"  state limit = 10
  action slide(value: string):
    nav = push(nav, path("item", "range") + `?q=${value}`)
"#,
        "    limit = match parseNumber(value) { case some(number) => number, case none => 10 }",
        r#"    nav = push(nav, path("item", "ordinary"))"#,
        r#"      input autocomplete="one-time-code" input=edit aria-label="Code"
      column change=slide:
        input type="range" value=2 min=0 max=limit step=1 aria-label="Range""#,
    );
    publishes(&replace_once(&source, "max=limit", "max=10"));
    refuses("delegated range", &source, &["slide"], "Code");
}

#[test]
fn seeded_bound_control_payload() {
    let source = replace_once(
        include_str!("history-commits-scalar-password.contract"),
        "  action editAlternate(value: string):\n    draft = value",
        "  action editAlternate(value: string):\n    nav = push(nav, path(\"item\", \"b\") + `?q=${value}`)",
    );
    refuses("bound control", &source, &["editAlternate"], "Password");
}

#[test]
fn seeded_window_scroll_payload() {
    let source = replace_once(
        include_str!("private-scroll-key-row.contract"),
        "        carried = key",
        "        carried = key\n        nav = push(nav, path(\"detail\") + `?q=${key}`)",
    );
    refuses("window scroll", &source, &["carry"], "Password");
}

#[test]
fn ordinary_payloads_publish() {
    let isolated = r#"routes nav:
  home "/":
    item "/items/:id"
component App:
  state draft = ""
  action edit(value: string):
    draft = value
  action search(value: string):
    nav = push(nav, path("item", "search") + `?q=${value}`)
  view:
    main:
      text top(nav).url
      column change=search:
        input type="search" aria-label="Search"
      column:
        input type="password" value=draft input=edit aria-label="Password"
"#;
    let ordinary = replace_once(
        include_str!("history-commits-scalar-password.contract"),
        "  action editAlternate(value: string):\n    draft = value",
        "  action editAlternate(value: string):\n    nav = push(nav, path(\"item\", \"b\") + `?q=${value}`)",
    )
    .replace("value=draft\n        input=editAlternate", "value=ordinary\n        input=editAlternate");
    for source in [isolated, &ordinary] {
        publication(source, |built, _, _| {
            assert_eq!(built.exit_code, 0, "{:?}", built.findings);
        });
    }
}

#[test]
fn seeded_delegated_key_payload() {
    let source = include_str!("private-change-value-row.contract")
        .replace("column change=carry:", "column keydown=carry:")
        .replace(
            "    carried = value",
            "    carried = value\n    nav = push(nav, path(\"detail\") + `?q=${value}`)",
        );
    refuses("delegated key", &source, &["carry"], "Password");
}

#[test]
fn seeded_navigate_payload_from_link() {
    let source = r#"routes nav:
  home "/":
    item "/items/:id"
component App:
  state draft = ""
  action edit(value: string):
    draft = value
  action follow(url: string):
    nav = go(nav, url)
  view:
    main navigationKey=`${top(nav).id}` navigate=follow:
      text top(nav).url
      input type="password" value=draft input=edit aria-label="Password"
      link href=(path("item", "search") + `?q=${draft}`):
        text "Follow"
"#;
    refuses(
        "navigation payload",
        source,
        &["href", "follow"],
        "Password",
    );
}

#[test]
fn seeded_select_option_payload() {
    let source = route(
        "",
        "    draft = value",
        r#"    nav = push(nav, path("item", "ordinary"))"#,
        &format!(
            r#"{FORM}
      select change=choose aria-label="Choice":
        option "First" value="ordinary"
        option "Second" value=draft"#
        ),
    )
    .replace(
        "  action next:",
        "  action choose(value: string):\n    nav = push(nav, path(\"item\", \"ordinary\") + `?q=${value}`)\n  action next:",
    );
    refuses("select option payload", &source, &["choose"], "Credential");
}

fn computed_autocomplete(value: &str) -> String {
    route(
        "  state kind = \"name\"\n  state visible = false\n  action toggle:\n    kind = visible ? \"email\" : \"name\"\n    visible = !visible\n",
        "    draft = value",
        QUERY,
        &format!(
            "{}\n      button press=toggle:\n        text \"Toggle\"",
            FORM.replace(r#"type="password""#, &format!("autocomplete=({value})")),
        ),
    )
}

#[test]
fn seeded_finite_credential_concatenation() {
    let source = computed_autocomplete(r#"(visible ? "one-time-" : "ordinary-") + "code""#);
    refuses("concatenated token", &source, &["next"], "Credential");
}

#[test]
fn over_limit_credential_classification_uses_whole_literal_parts() {
    let source = |token: &str, choices: usize| {
        let expression = (0..choices).fold(token.to_owned(), |expression, index| {
            format!(r#"{expression} + (flag{index} ? "a" : "b")"#)
        });
        let flags = (0..choices)
            .map(|index| format!("  state flag{index} = false\n"))
            .collect::<String>();
        replace_once(
            &computed_autocomplete(&expression),
            "  state kind",
            &format!("{flags}  state kind"),
        )
    };
    let assembled = r#"(visible ? "one-time-" : "ordinary-") + "code ""#;
    refuses(
        "64 alternatives",
        &source(assembled, 5),
        &["next"],
        "Credential",
    );
    publishes(&source(assembled, 6));
    refuses(
        "literal token over the limit",
        &source(r#""one-time-code ""#, 7),
        &["next"],
        "Credential",
    );
}

#[test]
fn seeded_credential_template_literal_part() {
    let source = computed_autocomplete("`section-${kind} cc-number`");
    refuses("template token", &source, &["next"], "Credential");
}

#[test]
fn seeded_credential_constant_record_field() {
    let source = route(
        "",
        "    draft = value",
        QUERY,
        &format!(
            "      for f in [Field(auto=\"cc-number\"), Field(auto=\"name\")] key=f.auto:\n  {}",
            FORM.replace(r#"type="password""#, "autocomplete=f.auto"),
        ),
    )
    .replace(
        "component App:",
        "type Field = { auto: string }\ncomponent App:",
    );
    refuses("record field token", &source, &["next"], "Credential");
}

#[test]
fn seeded_credential_folded_library_choice() {
    let source = computed_autocomplete(r#"(visible ? " CC-NUMBER " : " NAME ").trim()"#);
    refuses("library token", &source, &["next"], "Credential");
}

#[test]
fn unenumerable_ordinary_template_publishes() {
    let source = computed_autocomplete("`section-${kind} name`");
    publication(&source, |built, _, _| {
        assert_eq!(built.exit_code, 0, "{:?}", built.findings);
    });
}

fn publishes(source: &str) {
    publication(source, |built, _, _| {
        assert_eq!(built.exit_code, 0, "{:?}", built.findings);
    });
}

#[test]
fn one_router_address_has_one_finding() {
    let clean = route(
        r#"  resource answer = read(top(nav).params.id) as shape Reply else empty()
  action previous:
    nav = back(nav)
  action constant:
    nav = push(nav, path("item", "fixed"))
"#,
        "    draft = value",
        r#"    nav = push(nav, path("item", "ordinary"))"#,
        &format!(
            r#"{FORM}
      text answer.id
      link href=top(nav).url:
        text "Current"
      button press=previous:
        text "Back"
      button press=constant:
        text "Fixed""#
        ),
    )
    .replace(
        "component App:",
        "type Reply = { id: string }\nsource read(id: string) -> Reply:\n  url \"https://requests.example/{id}\"\ncomponent App:",
    );
    publishes(&clean);
    refuses(
        "router address",
        &clean.replace(r#"path("item", "ordinary")"#, r#"path("item", draft)"#),
        &["next"],
        "Credential",
    );
}

#[test]
fn clean_region_bindings_publish() {
    let cases = [
        (
            r#"      for field, i in [draft] key=i:
        link href=(path("item", `${i}`)):
          text field"#,
            "path(\"item\", `${i}`)",
            r#"path("item", field)"#,
        ),
        (
            r#"      match some(draft):
        case some(credential):
          for clean in ["fixed"] key=clean:
            link href=path("item", clean):
              text credential
        case none:
          text "Empty""#,
            r#"path("item", clean)"#,
            r#"path("item", credential)"#,
        ),
        (
            r#"      for outer in ["fixed"] key=outer:
        for inner in [draft] key=inner:
          link href=path("item", outer):
            text inner"#,
            r#"path("item", outer)"#,
            r#"path("item", inner)"#,
        ),
    ];
    for (view, clean, carried) in cases {
        let source = route(
            "",
            "    draft = value",
            r#"    nav = push(nav, path("item", "ordinary"))"#,
            &format!("{FORM}\n{view}"),
        );
        publishes(&source);
        refuses(
            "region binding",
            &replace_once(&source, clean, carried),
            &["href"],
            "Credential",
        );
    }
}

#[test]
fn map_result_and_index_follow_only_the_values_they_return() {
    let cases = [
        (
            r#"[draft, confirmation].map(value => `${value.length}`).join(",")"#,
            r#"["clean"].map(value => draft).join(",")"#,
        ),
        (
            r#"[draft, confirmation].map((value, i) => `${i}`).join(",")"#,
            r#"[draft, confirmation].map((value, i) => value).join(",")"#,
        ),
    ];
    for (clean, carried) in cases {
        let source = route(
            "  state confirmation = \"\"\n",
            "    draft = value",
            &format!("    nav = push(nav, path(\"item\", \"ordinary\") + `?q=${{{clean}}}`)"),
            FORM,
        );
        publishes(&source);
        refuses(
            "map callback",
            &replace_once(&source, clean, carried),
            &["next"],
            "Credential",
        );
    }
}

#[test]
fn filter_result_carries_only_its_list() {
    let clean = "[\"clean\"].filter(value => account.allowed).join(\",\")";
    let source = route(
        "  state account = Account(credential=\"\", allowed=true)\n",
        "    account = Account(credential=value, allowed=account.allowed)",
        &format!("    nav = push(nav, path(\"item\", \"ordinary\") + `?q=${{{clean}}}`)"),
        &FORM.replace("value=draft", "value=account.credential"),
    )
    .replace(
        "component App:",
        "type Account = { credential: string, allowed: bool }\ncomponent App:",
    );
    publishes(&source);
    refuses(
        "filter list",
        &replace_once(
            &source,
            clean,
            "[account.credential].filter(value => true).join(\",\")",
        ),
        &["next"],
        "Credential",
    );
}

#[test]
fn short_circuit_booleans_publish() {
    for op in ["&&", "||"] {
        let condition = format!("account.allowed {op} other");
        let source = route(
            "  state account = Account(credential=\"\", allowed=true)\n  state other = false\n",
            "    account = Account(credential=value, allowed=account.allowed)",
            &format!("    nav = push(nav, path(\"item\", \"ordinary\") + `?q=${{{condition}}}`)"),
            &FORM.replace("value=draft", "value=account.credential"),
        )
        .replace(
            "component App:",
            "type Account = { credential: string, allowed: bool }\ncomponent App:",
        );
        publishes(&source);
        refuses(
            "short circuit twin",
            &replace_once(&source, &condition, "account.credential"),
            &["next"],
            "Credential",
        );
    }
}

#[test]
fn mutation_status_is_clean_but_a_stored_result_carries() {
    let source = mutation("https://requests.example/write").replace(
        "    draft = value",
        "    draft = value\n    reply = some(Reply(id=value))",
    );
    let result = r#"match reply { case some(answer) => answer.id, case none => "none" }"#;
    for status in [
        "`${pending(reply)}`",
        "`${failed(reply)}`",
        r#"match failure(reply) { case some(error) => error.code, case none => "none" }"#,
    ] {
        publishes(&replace_once(&source, result, status));
    }
    refuses("stored mutation result", &source, &["finish"], "Credential");
}

#[test]
fn two_sends_to_one_mutation_have_one_finding() {
    let source = mutation("https://requests.example/write/{value}").replace(
        "    send reply = write(draft)",
        "    if draft == \"\":\n      send reply = write(draft)\n    else:\n      send reply = write(draft + \"other\")",
    );
    publishes(&source.replace(
        "https://requests.example/write/{value}",
        "https://requests.example/write",
    ));
    refuses("repeated mutation", &source, &["reply"], "Credential");
    let extra = "  action another:\n    send reply = write(draft)\n  view:\n";
    let two_actions = replace_once(&source, "  view:\n", extra);
    refuses("shared mutation", &two_actions, &["reply"], "Credential");
}

#[test]
fn a_shared_action_has_one_carried_parameter() {
    let source = route(
        "  state ordinary = \"\"\n",
        "    if sendValue:\n      nav = push(nav, path(\"item\", \"ordinary\") + `?q=${value}`)\n    else:\n      draft = value",
        r#"    nav = push(nav, path("item", "ordinary"))"#,
        &format!("{}\n      input value=ordinary input=edit(true) aria-label=\"Search\"", FORM.replace("input=edit", "input=edit(false)")),
    )
    .replace("action edit(value: string):", "action edit(sendValue: bool, value: string):");
    refuses("shared action", &source, &["edit"], "Credential");
}

#[test]
fn seeded_declined_control_input_payload() {
    let source = include_str!("private-change-value-row.contract")
        .replace("column change=carry:", "column input=carry:")
        .replace(
            "  action carry(value: string):",
            "  action edit(value: string):\n    draft = value\n  action carry(value: string):",
        )
        .replace(
            "input type=\"password\"",
            "input type=\"password\" value=draft input=edit",
        )
        .replace(
            "    carried = value",
            "    carried = value\n    nav = push(nav, path(\"detail\") + `?q=${value}`)",
        );
    refuses("declined input", &source, &["carry"], "Password");
    let unbound = replace_once(&source, "value=draft input=edit", "input=edit");
    refuses("declined unbound input", &unbound, &["carry"], "Password");
}

#[test]
fn a_key_payload_does_not_read_the_control_value() {
    let source = include_str!("history-commits-scalar-password.contract")
        .replace("value=draft\n        input=editAlternate", "value=draft\n        keydown=editAlternate")
        .replace(
            "  action editAlternate(value: string):\n    draft = value",
            "  action editAlternate(value: string):\n    nav = push(nav, path(\"item\", \"b\") + `?q=${value}`)",
        );
    publishes(&source);
}
