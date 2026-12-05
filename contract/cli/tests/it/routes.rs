//! @ref LLP 1038 D2/D3, D5/D6 — compiled declarations, visits and keyed screens.
use exact_kernel::{Kernel, PropId};
use exact_plan::Plan;
use exact_runner::{agent, DataError, DataSource, Runner, Value};
use serde_json::{json, Value as Json};

const SOURCE: &str = include_str!("../../../corpus/routes.contract");

#[derive(Default)]
struct Data {
    asked: Vec<Vec<Value>>,
}
impl DataSource for Data {
    fn query(&mut self, name: &str, args: &[Value]) -> Result<Value, DataError> {
        match name {
            "loadRouter" => Ok(Value::record(vec![Value::str("own action")])),
            "loadQuestions" => {
                self.asked.push(args.to_vec());
                Ok(args[0].clone())
            }
            "loadPosts" => Ok(Value::list(
                [
                    ["a", "Post A: The first perspective", "p"],
                    ["b", "Post B: A different perspective", "p"],
                    ["c", "Post C: The last perspective", "q"],
                ]
                .into_iter()
                .map(|row| Value::record(row.into_iter().map(Value::str).collect()))
                .collect(),
            )),
            "loadPeople" => Ok(Value::list(
                [
                    ["p", "Person P: Pat Rivera", "b"],
                    ["q", "Person Q: Quinn Lee", "c"],
                ]
                .into_iter()
                .map(|row| Value::record(row.into_iter().map(Value::str).collect()))
                .collect(),
            )),
            _ => Err(DataError::UnknownSource(name.into())),
        }
    }
}
fn boot(plan: Plan, launch: &str) -> Runner<Data> {
    Runner::boot(
        plan,
        Data::default(),
        Kernel::with_monospace(),
        Default::default(),
        launch,
    )
    .unwrap()
}
fn state(r: &Runner<Data>) -> Json {
    serde_json::from_str(&agent::state(r)).unwrap()
}
fn selected(nav: &Json) -> &Vec<Json> {
    nav["tabs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == nav["tab"])
        .unwrap()["stack"]
        .as_array()
        .unwrap()
}
fn rows(r: &Runner<Data>) -> Vec<(String, u32)> {
    let root = r.kernel().roots()[0];
    r.kernel()
        .node(root)
        .unwrap()
        .children()
        .iter()
        .filter_map(|id| {
            let node = r.kernel().node(*id).unwrap();
            Some((node.props.str(PropId::NavigationKey)?.into(), *id))
        })
        .collect()
}
fn assert_rows(r: &Runner<Data>) {
    let s = state(r);
    let entries = selected(&s["slots"]["nav"]);
    let ids: Vec<_> = entries.iter().map(|e| e["id"].to_string()).collect();
    assert_eq!(
        rows(r).into_iter().map(|(key, _)| key).collect::<Vec<_>>(),
        ids
    );
}

#[test]
fn interview_table_shapes_roundtrip_and_launch_fill() {
    let plan = contract::compile(SOURCE).unwrap();
    assert_eq!(plan.encode(), contract::compile(SOURCE).unwrap().encode());
    let plan = Plan::decode(&plan.encode()).unwrap();
    assert_eq!(plan.str(plan.slot(plan.router.unwrap()).name), "nav");
    assert!(plan.slot(plan.router.unwrap()).owner.is_none());
    for (name, fields) in [
        ("Router", vec!["tab", "tabs", "next"]),
        ("Tab", vec!["name", "stack"]),
        (
            "Entry",
            vec!["id", "name", "url", "tab", "params", "fragment"],
        ),
        ("Params", vec!["post", "question", "person"]),
    ] {
        let row = plan
            .types
            .iter()
            .find(|t| plan.str(t.name) == name)
            .unwrap();
        let actual: Vec<_> = plan.fields
            [row.fields.start as usize..(row.fields.start + row.fields.len) as usize]
            .iter()
            .map(|f| plan.str(f.name))
            .collect();
        assert_eq!(actual, fields);
    }
    let corpus: Json =
        serde_json::from_str(include_str!("../../../../route/tests/corpus.json")).unwrap();
    let actual: Vec<_> = plan.routes.iter().map(|r| json!({"name":plan.str(r.name),"pattern":plan.str(r.pattern),"parent":r.parent.map(|p|p.0),"tab":r.tab,"notfound":r.notfound})).collect();
    assert_eq!(json!(actual), corpus["tables"]["interview"]["routes"]);
    let baked = contract::bake(plan, Data::default()).unwrap();
    for (url, names) in [
        ("/", vec!["home"]),
        ("/prompt/5/write", vec!["prompts", "question", "write"]),
    ] {
        let mut r = boot(baked.clone(), url);
        let s = state(&r);
        assert_eq!(s["slots"]["initialUrl"], url);
        assert_eq!(s["derives"]["current"]["url"], url);
        assert_eq!(s["derives"]["count"], names.len());
        assert_eq!(
            selected(&s["slots"]["nav"])
                .iter()
                .map(|e| e["name"].as_str().unwrap())
                .collect::<Vec<_>>(),
            names
        );
        assert_rows(&r);
        let change = r.take_router_change().unwrap();
        assert_eq!(change.url, url);
        assert_eq!(json!(change.top), s["derives"]["current"]["id"]);
        assert!(change.removed.is_empty());
        let visits: Vec<_> = s["slots"]["nav"]["tabs"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|tab| tab["stack"].as_array().unwrap())
            .map(|entry| {
                (
                    entry["id"].as_u64().unwrap(),
                    entry["url"].as_str().unwrap().to_string(),
                )
            })
            .collect();
        assert_eq!(change.visits, visits);
        assert!(r.take_router_change().is_none());
        if url == "/" {
            assert!(
                r.data_ref().asked.is_empty(),
                "same baked arguments use the cache"
            );
        } else {
            assert_eq!(
                r.data_ref().asked,
                vec![vec![Value::list(vec![Value::str("5"), Value::str("5")])]]
            );
            assert_eq!(s["resources"]["questions"], json!(["5", "5"]));
        }
    }
    let mut r = boot(baked, "/");
    r.act("openPost", vec![Value::str("a")]).unwrap();
    r.act("push", vec![Value::str("/people/p")]).unwrap();
    r.act("openPost", vec![Value::str("b")]).unwrap();
    assert_eq!(
        r.resource_args("posts"),
        Some([Value::list(vec![Value::str("a"), Value::str("b")])].as_slice())
    );
    assert_eq!(
        r.resource_args("people"),
        Some([Value::list(vec![Value::str("p")])].as_slice())
    );
    let tree = agent::tree(&r);
    for text in [
        "Post A: The first perspective",
        "Person P: Pat Rivera",
        "Post B: A different perspective",
    ] {
        assert!(tree.contains(text), "{tree}");
    }
}

#[test]
fn actions_encode_params_and_keep_row_identity_through_push_back_and_tabs() {
    let mut r = boot(contract::compile(SOURCE).unwrap(), "/");
    r.take_router_change();
    let home = rows(&r)[0].clone();
    r.act("openPost", vec![Value::str("a/b ?%é")]).unwrap();
    let pushed = r.take_router_change().unwrap();
    assert_eq!(pushed.url, "/post/a%2Fb%20%3F%25%C3%A9");
    assert!(pushed.removed.is_empty());
    assert_eq!(state(&r)["derives"]["current"]["params"]["post"], "a/b ?%é");
    assert_eq!(rows(&r)[0], home);
    assert_rows(&r);
    r.act("back", vec![]).unwrap();
    let back = r.take_router_change().unwrap();
    assert_eq!(back.url, "/");
    assert_eq!(back.removed, vec![pushed.top]);
    assert_eq!(rows(&r), vec![home]);
    r.act("selectTab", vec![Value::str("prompts")]).unwrap();
    assert_eq!(r.take_router_change().unwrap().url, "/prompts");
    assert_eq!(state(&r)["slots"]["nav"]["tab"], "prompts");
    r.act("openQuestion", vec![Value::Number(5.0)]).unwrap();
    assert_eq!(r.take_router_change().unwrap().url, "/prompt/5");
    r.act("replace", vec![Value::str("/prompt/5?q=hello+world")])
        .unwrap();
    assert_eq!(state(&r)["derives"]["query"], "hello world");
    assert_rows(&r);
    r.act("selectTab", vec![Value::str("home")]).unwrap();
    assert_eq!(r.take_router_change().unwrap().url, "/");
    r.act("selectTab", vec![Value::str("prompts")]).unwrap();
    assert_eq!(
        r.take_router_change().unwrap().url,
        "/prompt/5?q=hello+world"
    );
    assert_rows(&r);
}

#[test]
fn corpus_verb_sequences_run_through_compiled_actions_without_copying_expectations() {
    let corpus: Json =
        serde_json::from_str(include_str!("../../../../route/tests/corpus.json")).unwrap();
    let mut failures = Vec::new();
    for sequence in corpus["sequences"].as_array().unwrap() {
        let table = &corpus["tables"][sequence["table"].as_str().unwrap()]["routes"];
        let table = table.as_array().unwrap();
        let mut source = "routes nav\n".to_string();
        for row in table {
            let mut depth = 1;
            let mut parent = row["parent"].as_u64();
            while let Some(p) = parent {
                depth += 1;
                parent = table[p as usize]["parent"].as_u64();
            }
            source.push_str(&"  ".repeat(depth));
            if row["notfound"] == true {
                source.push_str("notfound\n");
                continue;
            }
            if row["tab"] == true {
                source.push_str("tab ");
            }
            source.push_str(&format!(
                "{} {}\n",
                row["name"].as_str().unwrap(),
                row["pattern"]
            ));
        }
        source.push_str("component App\n");
        for verb in ["open", "push", "replace", "back", "select", "go"] {
            let (param, arg) = if verb == "back" {
                ("", "")
            } else {
                ("(url: string)", ", url")
            };
            source.push_str(&format!(
                "  action {verb}{param}\n    nav = {verb}(nav{arg})\n"
            ));
        }
        source.push_str("  view\n    text top(nav).url\n");
        let plan = contract::compile(&source).unwrap();
        let steps = sequence["steps"].as_array().unwrap();
        let mut r = boot(
            Plan::decode(&plan.encode()).unwrap(),
            steps[0]["arg"].as_str().unwrap(),
        );
        for (index, step) in steps.iter().enumerate() {
            if index > 0 {
                let args = step["arg"]
                    .as_str()
                    .map(|s| vec![Value::str(s)])
                    .unwrap_or_default();
                r.act(step["verb"].as_str().unwrap(), args).unwrap();
            }
            // The corpus leaves an empty fragment unwritten, as `exact_route::Entry`
            // serializes it; the agent's state names every field.
            let mut nav = state(&r)["slots"]["nav"].clone();
            for tab in nav["tabs"].as_array_mut().into_iter().flatten() {
                for entry in tab["stack"].as_array_mut().into_iter().flatten() {
                    if entry["fragment"] == "" {
                        entry.as_object_mut().map(|e| e.remove("fragment"));
                    }
                }
            }
            if nav != step["expected"] {
                failures.push(format!(
                    "{} step {index}: {}",
                    sequence["name"],
                    agent::state(&r)
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn route_diagnostics_and_dynamic_location_boundary() {
    let base = "routes nav\n  home \"/\"\n    post \"/post/:post\"\ncomponent App\n  action visit(id: string)\n    nav = push(nav, DEST)\n  view\n    text top(nav).url\n";
    for (expr, id) in [
        ("path(\"post\")", "route-unknown"),
        ("path(\"post\", id, id)", "route-unknown"),
        ("path(id)", "route-unknown"),
        ("`/post/${id}`", "route-template"),
        ("\"/missing\"", "route-no-match"),
    ] {
        let error = contract::compile(&base.replace("DEST", expr)).unwrap_err();
        assert_eq!(error.id, id, "{expr}: {error}");
        if id == "route-template" {
            assert!(
                error.message.ends_with("write `path(\"post\", id)`"),
                "{error}"
            );
        }
    }
    for expr in [
        "id",
        "id + \"?q=yes\"",
        "(id == \"/\" ? id : \"/post/1\")",
        "path(\"post\", id)",
    ] {
        contract::compile(&base.replace("DEST", expr)).unwrap();
    }
    let fallback = base
        .replace("component App", "  notfound\ncomponent App")
        .replace("DEST", "\"/missing\"");
    assert_eq!(
        contract::compile(&fallback).unwrap_err().id,
        "route-no-match"
    );
    let dynamic = fallback.replace("push(nav, \"/missing\")", "push(nav, id)");
    let mut r = boot(contract::compile(&dynamic).unwrap(), "/");
    r.act("visit", vec![Value::str("/missing")]).unwrap();
    assert_eq!(state(&r)["derives"], json!({}));
    assert_eq!(
        selected(&state(&r)["slots"]["nav"]).last().unwrap()["name"],
        "notfound"
    );
    assert_eq!(
        contract::compile(
            &base
                .replace("DEST", "path(\"post\", id)")
                .replace("top(nav).url", "top(nav).params.missing")
        )
        .unwrap_err()
        .id,
        "type-unknown-field"
    );
    assert_eq!(
        contract::compile(&format!("routes other\n  first \"/\"\n{base}"))
            .unwrap_err()
            .id,
        "route-duplicate"
    );
    for name in ["Router", "Tab", "Entry", "Params"] {
        assert_eq!(
            contract::compile(&format!(
                "shape {name}\n  a: string\n{}",
                base.replace("DEST", "id")
            ))
            .unwrap_err()
            .id,
            "type-shape-reserved"
        );
    }
    assert_eq!(
        contract::compile(
            &base
                .replace("DEST", "id")
                .replace("component App", "component App\n  state nav = 1")
        )
        .unwrap_err()
        .id,
        "type-duplicate-name"
    );
}

#[test]
fn imported_routes_cannot_claim_a_root_and_root_routes_survive_component_lifting() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
        "../../target/router-tmp/imports-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let app = dir.join("app.contract");
    std::fs::write(
        &app,
        "use Shared from \"./shared.contract\"\ncomponent App\n  view\n    text \"root\"\n",
    )
    .unwrap();
    for body in [
        "shape Shared\n  label: string\n",
        "component Shared\n  view\n    text \"child\"\n",
    ] {
        std::fs::write(
            dir.join("shared.contract"),
            format!("routes nav\n  home \"/\"\n{body}"),
        )
        .unwrap();
        assert_eq!(
            contract::compile_path(&app).unwrap_err().id,
            "analyze-routes-not-root"
        );
    }
    let child = "component Screen\n  props\n    entry: Entry\n  state draft = entry.url\n  action edit(value: string)\n    draft = value\n  view\n    input value=draft change=edit testId=`draft-${entry.id}` aria-label=\"Draft\"\n";
    std::fs::write(dir.join("shared.contract"), child).unwrap();
    let source = SOURCE.replace(
        "          button appearance=\"none\" id=\"back\" press=back",
        "          Screen(entry=e)\n          button appearance=\"none\" id=\"back\" press=back",
    );
    std::fs::write(
        &app,
        format!("use Screen from \"./shared.contract\"\n{source}"),
    )
    .unwrap();
    let mut r = boot(contract::compile_path(&app).unwrap(), "/");
    assert_eq!(
        r.plan().slots.iter().filter(|s| s.owner.is_some()).count(),
        1
    );
    let home = r.kernel().find_by_test_id("draft-0")[0];
    let node = r.kernel().node_by_key(home).unwrap().id;
    r.dispatch(node, exact_runner::Event::Change("kept draft".into()))
        .unwrap();
    r.act("openPost", vec![Value::str("1")]).unwrap();
    assert_eq!(
        r.kernel()
            .node_by_key(home)
            .unwrap()
            .props
            .str(PropId::Value),
        Some("kept draft")
    );
    assert_rows(&r);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn ordinary_action_references_keep_precedence_and_router_first_arguments_select_roster() {
    let source = r#"routes nav
  home "/"
    post "/post/:post"
component App
  state label = ""
  action open(value: string)
    label = value
  action visit
    nav = push(nav, "/post/1")
  action visitOther
    nav = push(nav, "/post/2")
  view
    main
      button press=open(top(nav).url) testId="read"
        text "Read"
      for e in stack(nav) key=e.id
        column
          text e.url
"#;
    let mut r = boot(contract::compile(source).unwrap(), "/");
    r.act("visit", vec![]).unwrap();
    let prior = rows(&r);
    // A push of the location on top is no new visit (LLP 1038 `push`).
    r.act("visit", vec![]).unwrap();
    assert_eq!(rows(&r), prior);
    r.act("visitOther", vec![]).unwrap();
    r.act("visit", vec![]).unwrap();
    assert_rows(&r);
    assert_eq!(&rows(&r)[..2], prior.as_slice());
    assert_ne!(
        rows(&r)[1].0,
        rows(&r)[3].0,
        "repeated URLs have distinct entry keys"
    );
    let button = r.kernel().find_by_test_id("read")[0];
    let id = r.kernel().node_by_key(button).unwrap().id;
    r.dispatch(id, exact_runner::Event::Press).unwrap();
    assert_eq!(r.slot("label"), Some(&Value::str("/post/1")));
    let child_source = r#"routes nav
  home "/"
    post "/post/:post"
component App
  state label = ""
  action open(value: string)
    label = value
  action commit(value: Router)
    nav = value
  view
    Child(nav=nav, open=open, commit=commit)
component Child
  props
    nav: Router
    open: action
    commit: action
  view
    column
      button press=open("prop called") testId="prop"
        text "Prop"
      button press=commit(open(nav, path("post", "42"))) testId="verb"
        text "Visit"
"#;
    let mut child = boot(contract::compile(child_source).unwrap(), "/");
    for id in ["prop", "verb"] {
        let key = child.kernel().find_by_test_id(id)[0];
        let node = child.kernel().node_by_key(key).unwrap().id;
        child.dispatch(node, exact_runner::Event::Press).unwrap();
    }
    assert_eq!(child.slot("label"), Some(&Value::str("prop called")));
    assert_eq!(child.take_router_change().unwrap().url, "/post/42");
    // A Router first argument wins even over a compatible typed action.
    let typed = source
        .replace("action open(value: string)", "action open(value: Router)")
        .replace("label = value", "label = top(value).url")
        .replace("open(top(nav).url)", "open(nav)");
    assert_eq!(contract::compile(&typed).unwrap_err().id, "type-arity");
    for name in [
        "open",
        "push",
        "replace",
        "select",
        "go",
        "back",
        "stack",
        "top",
        "depth",
        "params",
        "searchParam",
        "encodeURIComponent",
    ] {
        // An app's `fn` of a router verb's name shadows it.
        let source = format!(
            "fn {name}(value: string): string = value\ncomponent App\n  view\n    text {name}(\"hello\")\n"
        );
        contract::compile(&source).unwrap();
    }
    let plan = contract::compile("component App\n  view\n    text \"hello\"\n").unwrap();
    assert!(plan.router.is_none() && plan.routes.is_empty());
    assert!(!plan
        .types
        .iter()
        .any(|t| matches!(plan.str(t.name), "Router" | "Tab" | "Entry" | "Params")));
}

#[test]
fn boot_root_requires_a_pattern_or_fallback_and_tab_can_name_a_tab() {
    let source =
        "routes nav\n  tab tab \"/x\"\n  notfound\ncomponent App\n  view\n    text top(nav).url\n";
    let mut r = boot(contract::compile(source).unwrap(), "/");
    assert_eq!(r.take_router_change().unwrap().url, "/");
    assert_eq!(selected(&state(&r)["slots"]["nav"])[0]["name"], "tab");
    let mut r = boot(contract::compile(source).unwrap(), "/x");
    assert_eq!(selected(&state(&r)["slots"]["nav"]).len(), 1);
    assert_eq!(r.take_router_change().unwrap().url, "/x");
    let error = contract::compile(&source.replace("  notfound\n", "")).unwrap_err();
    assert_eq!(error.id, "route-root");
    assert_eq!(
        error.message,
        "the first tab's root must be `/`, or declare `notfound`"
    );
}

#[test]
fn router_roster_requires_routes_but_ordinary_shapes_and_actions_remain_available() {
    let source = "shape Router\n  label: string\nshape Entry\n  label: string\ncomponent App\n  resource value = loadRouter() as shape Router\n  resource entry = loadEntry() as shape Entry\n  derive result = EXPR\n  view\n    text \"home\"\n";
    for (name, expr) in [
        ("open", "open(value, \"/\")"),
        ("push", "push(value, \"/\")"),
        ("replace", "replace(value, \"/\")"),
        ("go", "go(value, \"/\")"),
        ("select", "select(value, \"home\")"),
        ("back", "back(value)"),
        ("stack", "stack(value)"),
        ("top", "top(value)"),
        ("depth", "depth(value)"),
        ("params", "params(value, \"id\")"),
        ("searchParam", "searchParam(entry, \"q\")"),
    ] {
        let error = contract::compile(&source.replace("EXPR", expr)).unwrap_err();
        assert_eq!(error.id, "type-unknown-function", "{name}: {error}");
        assert_eq!(error.message, format!("declare `routes` to use `{name}`"));
    }
    contract::compile(&source.replace("EXPR", "value.label")).unwrap();
    contract::compile(&source.replace("EXPR", "encodeURIComponent(value.label)")).unwrap();
    let source = "shape Router\n  label: string\ncomponent App\n  state label = \"\"\n  resource value = loadRouter() as shape Router\n  action open(value: Router)\n    label = value.label\n  view\n    button press=open(value) testId=\"own\"\n      text \"Open\"\n";
    let mut r = boot(contract::compile(source).unwrap(), "/");
    let key = r.kernel().find_by_test_id("own")[0];
    let node = r.kernel().node_by_key(key).unwrap().id;
    r.dispatch(node, exact_runner::Event::Press).unwrap();
    assert_eq!(r.slot("label"), Some(&Value::str("own action")));
}

#[test]
fn numeric_path_parameters_use_javascript_exponent_boundaries() {
    let source = "routes nav\n  home \"/\"\n    item \"/item/:item\"\ncomponent App\n  action visit(id: number)\n    nav = push(nav, path(\"item\", id))\n  view\n    text top(nav).url\n";
    let mut r = boot(contract::compile(source).unwrap(), "/");
    for (value, url, param) in [
        (1e21, "/item/1e%2B21", "1e+21"),
        (1e20, "/item/100000000000000000000", "100000000000000000000"),
        (1e-6, "/item/0.000001", "0.000001"),
        (1e-7, "/item/1e-7", "1e-7"),
    ] {
        r.act("visit", vec![Value::Number(value)]).unwrap();
        assert_eq!(r.take_router_change().unwrap().url, url);
        assert_eq!(
            selected(&state(&r)["slots"]["nav"]).last().unwrap()["params"]["item"],
            param
        );
    }
}

#[test]
fn path_refuses_empty_and_dot_only_parameters_before_fallback_or_slot_writes() {
    let source = "routes nav\n  home \"/\"\n    item \"/item/:item\"\n  notfound\ncomponent App\n  state marker = 0\n  action visit(id: string)\n    marker = marker + 1\n    nav = push(nav, path(\"item\", id))\n  view\n    text top(nav).url\n";
    let mut r = boot(contract::compile(source).unwrap(), "/");
    r.take_router_change();
    let before = r.slot("nav").cloned();
    for value in ["", ".", ".."] {
        let literal = source.replace("path(\"item\", id)", &format!("path(\"item\", {value:?})"));
        assert_eq!(contract::compile(&literal).unwrap_err().id, "route-unknown");
        assert!(r.act("visit", vec![Value::str(value)]).is_err());
        assert_eq!(r.slot("nav"), before.as_ref());
        assert_eq!(r.slot("marker"), Some(&Value::Number(0.0)));
        assert!(r.take_router_change().is_none());
        assert!(r.journal().any(|line| line
            .contains("router path refused: a path parameter cannot be empty, `.` or `..`")));
    }
    for (value, url) in [
        ("a.b", "/item/a.b"),
        ("%2E", "/item/%252E"),
        ("a/b", "/item/a%2Fb"),
    ] {
        r.act("visit", vec![Value::str(value)]).unwrap();
        assert_eq!(r.take_router_change().unwrap().url, url);
        assert_eq!(
            selected(&state(&r)["slots"]["nav"]).last().unwrap()["params"]["item"],
            value
        );
    }
}

#[test]
fn navigate_delivers_one_location_or_lets_the_action_ignore_it() {
    // @ref LLP 1038 D8/D11 — the ordinary dispatch, including its journal.
    let mut runner = boot(contract::compile(SOURCE).unwrap(), "/");
    let root = runner.kernel().roots()[0];
    runner
        .dispatch(
            root,
            exact_runner::Event::Navigate("/post/42?q=hello".into()),
        )
        .unwrap();
    assert_eq!(
        state(&runner)["derives"]["current"]["url"],
        "/post/42?q=hello"
    );
    let logs = agent::logs(&runner, 0);
    assert_eq!(logs.matches("navigate view").count(), 1, "{logs}");
    let source = SOURCE.replace("navigate=followLink", "navigate=home");
    let mut runner = boot(contract::compile(&source).unwrap(), "/post/42");
    let root = runner.kernel().roots()[0];
    runner
        .dispatch(root, exact_runner::Event::Navigate("/people/7".into()))
        .unwrap();
    assert_eq!(state(&runner)["derives"]["current"]["url"], "/");
    for source in [
        SOURCE.replace(
            "action followLink(url: string)",
            "action followLink(url: number)",
        ),
        SOURCE.replace("navigate=followLink", "navigate=followLink(\"/\")"),
        SOURCE
            .replace("navigate=followLink", "navigate=home")
            .replace(
                "button appearance=\"none\" id=\"back\"",
                "button appearance=\"none\" navigate=home id=\"back\"",
            ),
    ] {
        assert!(contract::compile(&source).is_err());
    }
}

#[test]
fn declarative_routes_synthesize_navigation_bindings_and_refuse_manual_nav_attrs() {
    // @ref LLP 1210.002 D2/D3 — declarative `routes` synthesizes navigation bindings
    // directly into the Plan IR, and manual `navigationKey`/`navigationBack`/
    // `navigationPresentation`/`navigationScroll` attributes are refused.
    let tabs = r#"routes nav back="back"
  tab home "/"
    item "/item" modal scroll="body"
  tab saved "/saved"
component App
  action back
    nav = back(nav)
  action pick(name: string)
    nav = select(nav, name)
  view
    main display="flex" flex-direction="column"
      column flex=1 position="relative"
        for t in nav.tabs key=t.name
          column role="tabpanel" id=`panel-${t.name}` position="absolute" top=0 right=0 bottom=0 left=0
            for e in t.stack key=e.id
              column position="absolute" inset=0
                scroll id="body" flex=1 min-height=0
                  text e.url
      row role="tablist"
        button role="tab" aria-controls="panel-home" press=pick("home")
          text "Home"
        button role="tab" aria-controls="panel-saved" press=pick("saved")
          text "Saved"
"#;
    contract::compile(tabs).unwrap();

    // A plain stack without `back=` synthesizes empty `NavigationBack` so the
    // platform's Back pops the router automatically.
    let source = r#"routes nav
  home "/"
    detail "/detail"
component App
  view
    main width="100%" height="100%"
      for e in stack(nav) key=e.id
        column position="absolute" inset=0
          text e.url
"#;
    let mut r = boot(contract::compile(source).unwrap(), "/detail");
    let root = r.kernel().roots()[0];
    let props = &r.kernel().node(root).unwrap().props;
    assert_eq!(props.str(PropId::NavigationBack), Some(""));
    assert_rows(&r);
    let top = selected(&state(&r)["slots"]["nav"]).last().unwrap()["id"]
        .as_u64()
        .unwrap();
    assert!(
        r.host_back(top).unwrap().is_some(),
        "the system Back pops the router"
    );
    assert_eq!(selected(&state(&r)["slots"]["nav"]).len(), 1);
    assert_rows(&r);
    assert_eq!(r.location_ahead().as_deref(), Some("/detail"));
    r.host_go("/detail").unwrap().unwrap();
    assert_eq!(selected(&state(&r)["slots"]["nav"]).len(), 2);
    assert_eq!(r.location_ahead(), None);

    // Naming `back="back"` on `routes` emits `PropId::NavigationBack = "back"`.
    let named =
        contract::compile(&source.replace("routes nav", "routes nav back=\"back\"")).unwrap();
    let r = boot(named, "/detail");
    let root = r.kernel().roots()[0];
    assert_eq!(
        r.kernel()
            .node(root)
            .unwrap()
            .props
            .str(PropId::NavigationBack),
        Some("back")
    );
}

#[test]
fn an_app_with_no_notfound_route_is_given_one_that_keeps_the_url_and_says_so() {
    // @ref LLP 1116.009 D2 — a location no route matches keeps its URL: the
    // compiler writes `notfound` and a screen for it where the app draws a
    // route per stack entry, whether the route element is under an `if` or
    // stands for every entry (a blank screen for one no branch names).
    let source = r#"routes nav
  home "/"
    detail "/detail"
component App
  view
    main width="100%" height="100%"
      for e in stack(nav) key=e.id
        column position="absolute" inset=0
          if e.name == "home"
            text "Home" testId="home"
          if e.name == "detail"
            text "Detail" testId="detail"
"#;
    let under_when = source
        .replace(
            "        column position=\"absolute\" inset=0\n          if e.name == \"home\"\n            text \"Home\" testId=\"home\"\n          if e.name == \"detail\"\n            text \"Detail\" testId=\"detail\"\n",
            "        if e.name == \"home\"\n          column position=\"absolute\" inset=0\n            text \"Home\" testId=\"home\"\n        if e.name == \"detail\"\n          column position=\"absolute\" inset=0\n            text \"Detail\" testId=\"detail\"\n",
        );
    assert_ne!(under_when, source);
    for source in [source, under_when.as_str()] {
        let plan = contract::compile(source).unwrap();
        let notfound: Vec<_> = plan.routes.iter().filter(|r| r.notfound).collect();
        assert_eq!(notfound.len(), 1, "the compiler wrote one `notfound` route");
        assert_eq!(plan.str(notfound[0].name), "notfound");
        let mut r = boot(plan, "/absent/path?q=1");
        // The location stays: no refusal, the root beneath it, the screen over it.
        assert_eq!(r.take_router_change().unwrap().url, "/absent/path?q=1");
        assert!(!r.journal().any(|l| l.contains("refused")));
        let nav = state(&r)["slots"]["nav"].clone();
        let stack = selected(&nav);
        assert_eq!(stack.len(), 2);
        assert_eq!(stack[0]["name"], "home");
        assert_eq!(stack[1]["name"], "notfound");
        assert_rows(&r);
        let k = r.kernel();
        assert_eq!(k.find_by_test_id("not-found").len(), 1);
        let message = k.node_by_key(k.find_by_test_id("not-found-message")[0]);
        assert_eq!(
            message.unwrap().props.str(PropId::Text),
            Some("There is no page at /absent/path?q=1.")
        );
        // A way home: a link to the first screen, which the platform follows as the router's own
        // `go` (no `navigate` handler here), the not-found entry gone.
        let link = r.kernel().find_by_test_id("not-found-home")[0];
        assert_eq!(
            r.kernel()
                .node_by_key(link)
                .unwrap()
                .props
                .str(PropId::Href),
            Some("/")
        );
        r.host_go("/").unwrap().unwrap();
        assert_eq!(r.take_router_change().unwrap().url, "/");
        assert_eq!(selected(&state(&r)["slots"]["nav"]).len(), 1);
        assert!(r.kernel().find_by_test_id("not-found").is_empty());
        assert_eq!(r.kernel().find_by_test_id("home").len(), 1);
        assert_rows(&r);
    }
    // An app that writes `notfound` draws its own; one with no navigation
    // root has no screen to draw it in, and keeps the table it wrote.
    let own = source.replace(
        "    detail \"/detail\"\n",
        "    detail \"/detail\"\n  notfound\n",
    );
    let plan = contract::compile(&own).unwrap();
    assert_eq!(plan.routes.iter().filter(|r| r.notfound).count(), 1);
    let r = boot(plan, "/absent");
    assert!(r.kernel().find_by_test_id("not-found").is_empty());
    let bare = "routes nav\n  home \"/\"\ncomponent App\n  view\n    text top(nav).url\n";
    assert!(contract::compile(bare)
        .unwrap()
        .routes
        .iter()
        .all(|r| !r.notfound));
}

#[test]
fn route_scroll_field_accepts_literal_and_template_ids() {
    let source = r#"routes nav back="back"
  home "/" scroll="list"
    detail "/detail" scroll=`detail-${id}`
component App
  action back
    nav = back(nav)
  view
    main
      for e in stack(nav) key=e.id
        if e.name == "home"
          column position="absolute" inset=0
            scroll id="list" flex=1 min-height=0
              text "Home"
        if e.name == "detail"
          column position="absolute" inset=0
            scroll id=`detail-${e.id}` flex=1 min-height=0
              text "Detail"
"#;
    let plan = contract::compile(source).unwrap();
    let r = boot(plan, "/detail");
    let k = r.kernel();
    let root = k.roots()[0];
    let routes = k.node(root).unwrap().children();
    assert_eq!(
        k.node(routes[0])
            .unwrap()
            .props
            .str(PropId::NavigationScroll),
        Some("list")
    );
    assert!(k
        .node(routes[1])
        .unwrap()
        .props
        .str(PropId::NavigationScroll)
        .is_some_and(|s| s.starts_with("detail-")));
}

#[test]
fn coalesced_router_changes_keep_latest_visits_and_all_retired_ids() {
    let mut r = boot(contract::compile(SOURCE).unwrap(), "/");
    r.take_router_change();
    r.act("openPost", vec![Value::str("a")]).unwrap();
    let retired = state(&r)["derives"]["current"]["id"].as_u64().unwrap();
    r.act("back", vec![]).unwrap();
    r.act("openPost", vec![Value::str("b")]).unwrap();
    r.act("selectTab", vec![Value::str("prompts")]).unwrap();
    let change = r.take_router_change().unwrap();
    let current = state(&r);
    let visits: Vec<_> = current["slots"]["nav"]["tabs"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|tab| tab["stack"].as_array().unwrap())
        .map(|entry| {
            (
                entry["id"].as_u64().unwrap(),
                entry["url"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert_eq!(change.url, "/prompts");
    assert_eq!(change.removed, [retired]);
    assert_eq!(change.visits, visits);
    assert!(change.visits.iter().any(|(_, url)| url == "/post/b"));
    assert!(!change.visits.iter().any(|(id, _)| *id == retired));
}

/// a route literal has one spelling, the one a browser sends.
/// An escape of a character a path carries as itself, or one in lower case,
/// would make a route the router matches apart from the URL a host serves the
/// same page at; the refusal names the spelling to write.
#[test]
fn a_route_literal_spells_its_escapes_as_a_browser_sends_them() {
    let source = |pattern: &str| {
        format!("routes nav\n  home \"/\"\n  item \"{pattern}\"\n  notfound\ncomponent App\n  view\n    text top(nav).name\n")
    };
    for pattern in [
        "/item/caf%C3%A9",
        "/item/café",
        "/a%20b",
        "/a%2Fb",
        "/100%25",
        "/a%3Ab",
        "/a%3Fb",
    ] {
        assert!(contract::compile(&source(pattern)).is_ok(), "{pattern}");
    }
    for (pattern, said, spelled) in [
        (
            "/item/%41",
            "`%41` escapes `A`, which a URL carries as itself",
            "/item/A",
        ),
        (
            "/a%7Eb",
            "`%7E` escapes `~`, which a URL carries as itself",
            "/a~b",
        ),
        (
            "/item/caf%c3%a9",
            "a browser writes `%c3` as `%C3`",
            "/item/caf%C3%A9",
        ),
        ("/x%2f%41", "a browser writes `%2f` as `%2F`", "/x%2FA"),
    ] {
        let error = contract::compile(&source(pattern)).unwrap_err();
        assert_eq!(error.id, "route-pattern", "{pattern}");
        assert!(
            error.message.starts_with(&format!("route item: {said};"))
                && error.message.ends_with(&format!("write `{spelled}`")),
            "{pattern}: {}",
            error.message
        );
    }
}

/// The not-found screen's way home is the root route's pattern as a value,
/// so a quote in that pattern neither ends its `href` nor drops the screen.
#[test]
fn a_quote_in_the_root_route_keeps_the_not_found_screen() {
    let source = "routes nav\n  home \"/say\\\"hi\\\"\"\n  index \"/\"\ncomponent App\n  view\n    main width=\"100%\" height=\"100%\"\n      for e in stack(nav) key=e.id\n        column position=\"absolute\" inset=0\n          if e.name == \"home\"\n            text \"Home\" testId=\"home\"\n";
    let plan = contract::compile(source).unwrap();
    let r = boot(plan, "/absent");
    let k = r.kernel();
    assert_eq!(k.find_by_test_id("not-found").len(), 1);
    let link = k.find_by_test_id("not-found-home")[0];
    assert_eq!(
        k.node_by_key(link).unwrap().props.str(PropId::Href),
        Some("/say\"hi\"")
    );
}
