const _: &str = include_str!("../../ratchets/requests_wire.toml");
const _: &str = include_str!("../../ratchets/requests_arguments.toml");
const _: &str = include_str!("../../ratchets/requests_state.toml");
const _: &str = include_str!("../../ratchets/requests_status.toml");
const _: &str = include_str!("../../ratchets/source_turn.toml");
use super::*;
use crate::recorded;
use std::io::Write;
#[test]
#[ignore = "hourly: requests number product matches declared engine requests"]
fn requests_number_product_matches_declared_engine_requests() {
    let mut plan = contract::compile(include_str!(
        "../../../apps/web-fixture/requests/app.contract"
    ))
    .unwrap();
    let signature = &plan.sources[plan.fetches[1].source.0 as usize];
    let payload = plan.source_params[signature.params.start as usize + 1].ty;
    let field = plan.type_(payload).fields.iter().next().unwrap();
    let field_name = exact_plan::StrId(plan.strings.len() as u32);
    plan.strings.push("z<\n");
    plan.fields[field.0 as usize].name = field_name;
    let param_name = exact_plan::StrId(plan.strings.len() as u32);
    plan.strings.push("a<\n");
    plan.fetch_parts[plan.fetches[1].params.start as usize + 2].name = param_name;
    let mut numbers = vec![
        0.,
        -0.,
        1.,
        1.5,
        1e-5,
        1e-6,
        1e15,
        1e16,
        1e20,
        1e21,
        1e23,
        1000000000000000100.,
        f64::MIN_POSITIVE,
        f64::MAX,
        f64::from_bits(1),
    ];
    let mut seed = 715u64;
    for _ in 0..4096 {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        let n = f64::from_bits(seed);
        if n.is_finite() {
            numbers.push(n)
        }
    }
    assert!(numbers.len() >= 4096, "generated acceptance floor");
    let values = numbers
        .iter()
        .copied()
        .map(exact_plan::Value::Number)
        .collect();
    let args = vec![
        exact_plan::Value::str("a{alpha} !'()*é"),
        exact_plan::Value::record(vec![
            exact_plan::Value::str("nested"),
            exact_plan::Value::list(values),
            exact_plan::Value::NONE,
            exact_plan::Value::some(exact_plan::Value::str("yes")),
        ]),
        exact_plan::Value::Number(1.),
    ];
    let expected = exact_data_seam::declared_request(&plan, "write", &args, |_| None).unwrap();
    let mut child=std::process::Command::new("bun").args(["-e","const {code,args}=JSON.parse(await Bun.stdin.text());console.log(JSON.stringify(Function('return '+code)()(args)))"])
            .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).spawn().unwrap();
    let input = serde_json::json!({"code":format!("(()=>{{{REQUEST_HELPERS}return {}}})()",request(&crate::plan::Plan::new(&plan),&plan.fetches[1]).unwrap()),"args":["a{alpha} !'()*é",["nested",numbers,null,"yes"],1.]});
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.to_string().as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let seen: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        seen["body"].as_str().unwrap(),
        String::from_utf8(expected.body).unwrap()
    );
    assert_eq!(seen["url"], expected.url);
    assert_eq!(seen["headers"], serde_json::json!(expected.headers));
    println!(
        "{} generated finite numbers accepted and compared; one-pass URL templates",
        numbers.len()
    );
}
#[test]
fn seeded_source_hooks_refuse_duplicate_and_missing_anchors() {
    let plan = contract::compile(include_str!(
        "../../../apps/web-fixture/requests/app.contract"
    ))
    .unwrap();
    let plan = crate::plan::Plan::new(&plan);
    let runtime = crate::mutation::full_transaction();
    let emit = |runtime| wire(&plan, runtime, &Default::default(), false, false);
    for hook in [
        "release();scan(true);verdict='Accepted';",
        "forced.clear();scan(false);verdict=",
        "}schedule();return verdict;",
        "turn(apply({failure:['error',turn.error.message,'']}))",
        "function scalar(",
        "function snapshot(",
        "row.decode(parsed)",
    ] {
        assert_eq!(runtime.matches(hook).count(), 1);
        assert!(emit(runtime.replace(hook, "")).is_err(), "missing {hook}");
        assert!(
            emit(runtime.replace(hook, &format!("{hook}{hook}"))).is_err(),
            "duplicate {hook}"
        );
    }
}

#[test]
fn seeded_graphql_reply_hook_requires_exactly_one_anchor() {
    let plain = include_str!("../../../apps/web-fixture/requests/resource.contract");
    let source = plain.replace("  method \"POST\"\n", "").replace(
        "  body json",
        "  graphql \"query($payload: Payload!) { answer(payload: $payload) { title } }\"",
    );
    let runtime = crate::mutation::full_transaction();
    let hook = "try{return {value:row.decode(";
    let envelope = r#"if(["read"].includes(source)&&Array.isArray(parsed?.errors)"#;
    for (source, graphql) in [(plain, false), (source.as_str(), true)] {
        let plan = contract::compile(source).unwrap();
        let plan = crate::plan::Plan::new(&plan);
        // A GraphQL read alone selects the turn whose failures carry the service's message.
        assert_eq!(crate::resource::transactional(&plan), graphql);
        let emit = |runtime| wire(&plan, runtime, &Default::default(), false, false);
        let wired = emit(runtime.clone()).unwrap();
        assert_eq!(wired.matches(envelope).count(), graphql as usize);
        if graphql {
            assert!(emit(runtime.replace(hook, "try{return {value:decode(")).is_err());
            assert!(emit(runtime.replace(hook, &format!("{hook}{hook}"))).is_err());
        }
    }
}

#[test]
fn requests_carriers_follow_engine_admission() {
    let original = include_str!("../../../apps/web-fixture/requests/app.contract");
    for body in ["", "json", "graphql", "unknown"] {
        let mut plan = contract::compile(original).unwrap();
        let id = plan.strings.iter().position(|s| s == body);
        let id = match id {
            Some(i) => exact_plan::StrId(i as u32),
            None => {
                plan.strings.push(body);
                exact_plan::StrId((plan.strings.len() - 1) as u32)
            }
        };
        plan.fetches[1].body = id;
        let lowered = request(&crate::plan::Plan::new(&plan), &plan.fetches[1]);
        assert_eq!(lowered.is_ok(), body != "unknown", "{body}");
    }
    for (text, why) in [
        ("Bearer {secret:token}", "source secret header"),
        ("{zeta} {alpha}", ""),
    ] {
        let source = original.replace(
            "header \"X-Schema\" \"one\"",
            &format!("header \"X-Schema\" \"{text}\""),
        );
        let plan = contract::compile(&source).unwrap();
        let plan = crate::plan::Plan::new(&plan);
        let result = request(&plan, &plan.fetches[1]);
        if why.is_empty() {
            assert!(result.is_ok());
        } else {
            assert!(result.unwrap_err().contains(why));
        }
    }
}

fn cost(bytes: &[u8]) -> (usize, usize) {
    let mut child=std::process::Command::new("bun").args(["-e","const {brotliCompressSync,constants:c}=require('node:zlib');const bytes=await Bun.stdin.arrayBuffer();console.log(brotliCompressSync(Buffer.from(bytes),{params:{[c.BROTLI_PARAM_QUALITY]:11,[c.BROTLI_PARAM_LGWIN]:22}}).length)"])
        .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(bytes).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    (
        bytes.len(),
        std::str::from_utf8(&out.stdout)
            .unwrap()
            .trim()
            .parse()
            .unwrap(),
    )
}

fn growth(name: &str, raw: usize, brotli: usize) -> Vec<String> {
    let limits: toml::Value = recorded::ratchets();
    [("raw", raw), ("brotli", brotli)]
        .into_iter()
        .filter_map(|(k, n)| {
            let limit = limits[name][k].as_integer().unwrap() as usize;
            (n > limit).then(|| format!("{name}.{k}: {n}>{limit}"))
        })
        .collect()
}
#[test]
#[ignore = "hourly: requests mechanism costs"]
fn requests_mechanism_costs() {
    let plan = contract::compile(include_str!(
        "../../../apps/web-fixture/requests/app.contract"
    ))
    .unwrap();
    let plan = crate::plan::Plan::new(&plan);
    let args = plan
        .fetches
        .iter()
        .map(|f| request(&plan, f).unwrap())
        .collect::<Vec<_>>()
        .join(",");
    let state = crate::expr::expr(&plan, plan.slots[0].init).unwrap();
    let status = plan
        .derives
        .iter()
        .map(|d| crate::expr::expr(&plan, d.body).unwrap())
        .collect::<Vec<_>>()
        .join(",");
    let mut failures = vec![];
    for (name, bytes) in [
        ("requests_wire", REQUEST_HELPERS),
        ("requests_arguments", args.as_str()),
        ("requests_state", state.as_str()),
        ("requests_status", status.as_str()),
    ] {
        let (raw, brotli) = cost(bytes.as_bytes());
        println!("REQUESTS_COST={name} raw={raw} brotli={brotli}");
        failures.extend(growth(name, raw, brotli));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
#[test]
fn seeded_requests_mechanism_growth_is_refused() {
    let limits: toml::Value = recorded::ratchets();
    for name in [
        "requests_wire",
        "requests_arguments",
        "requests_state",
        "requests_status",
        "requests",
        "requests_branches",
        "requests_index",
        "requests_resource",
    ] {
        assert!(growth(name, 0, 0).is_empty());
        let raw = limits[name]["raw"].as_integer().unwrap() as usize;
        let brotli = limits[name]["brotli"].as_integer().unwrap() as usize;
        assert_eq!(growth(name, raw + 1, 0).len(), 1);
        assert_eq!(growth(name, 0, brotli + 1).len(), 1);
    }
}

#[test]
#[ignore = "hourly: requests scalar spent once cost"]
fn requests_scalar_spent_once_cost() {
    let selection = std::env::var_os("EXACT_REQUESTS_SPENT_RECORD").unwrap_or_default();
    let selected = selection
        .to_str()
        .expect("name the source spend records as UTF-8 paths")
        .split_terminator(',')
        .collect::<Vec<_>>();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .find(|p| p.join("web/tests/sources-spent").is_dir())
        .expect("repository root")
        .join("web/tests/sources-spent");
    let mut baseline: serde_json::Value = serde_json::to_value(recorded::read(&path)).unwrap();
    let mut count = 0;
    let mut visited = std::collections::BTreeSet::new();
    let mut failures = vec![];
    for app in [
        "apps/notes",
        "apps/web-fixture/saves",
        "apps/web-fixture/routes",
        "apps/web-fixture/tabs",
        "apps/web-fixture/clock",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("site");
        let result = crate::build(&crate::Build {
            app: std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .ancestors()
                .find(|p| p.join("apps/hello/app.contract").is_file())
                .expect("repository root")
                .join(app),
            out: out.clone(),
            development: false,
            fragment: None,
        });
        assert_eq!(result.exit_code, 0);
        for file in result.result["files"].as_array().unwrap() {
            let name = file["file"].as_str().unwrap();
            let key = format!("{app}/{name}");
            let Some(row) = baseline.get_mut(&key) else {
                if name.ends_with(".html")
                    && std::fs::read_to_string(out.join(name))
                        .unwrap()
                        .contains("<script>")
                {
                    failures.push(format!("missing record for known key {key}"));
                }
                continue;
            };
            visited.insert(key.clone());
            let html = std::fs::read_to_string(out.join(name)).unwrap();
            assert!(!html.contains("turn(apply({failure:['error',turn.error.message,'']}))"));
            let raw = html.len();
            let brotli = file["brotli"].as_u64().unwrap() as usize;
            let before = row["before_brotli"].as_u64().unwrap() as usize;
            let script = recorded::inline_scripts(&html);
            let (script_raw, script_brotli) = cost(script.as_bytes());
            if spent_growth(
                before
                    + row["derive_brotli"].as_u64().unwrap_or(0) as usize
                    + row["bindings_brotli"].as_u64().unwrap_or(0) as usize
                    + row["turn_fixes_brotli"].as_u64().unwrap_or(0) as usize
                    + row["turn_cost_brotli"].as_u64().unwrap_or(0) as usize
                    + row["layout_defaults_brotli"].as_u64().unwrap_or(0) as usize,
                brotli,
            ) {
                failures.push(format!(
                    "{key}: {} Brotli bytes of growth",
                    brotli as isize - before as isize
                ));
            }
            if selected.contains(&key.as_str()) {
                row["after_raw"] = serde_json::json!(raw);
                row["after_brotli"] = serde_json::json!(brotli);
                row["after_script"] = serde_json::json!(script_raw);
                row["after_script_brotli"] = serde_json::json!(script_brotli);
            } else {
                if raw > row["after_raw"].as_u64().unwrap() as usize
                    || brotli > row["after_brotli"].as_u64().unwrap() as usize
                {
                    failures.push(format!("{key}: measured byte ceiling exceeded"));
                }
            }
            count += 1;
            println!(
                "REQUESTS_SPENT={key}: {before}->{brotli} Brotli ({:+}), {raw} raw",
                brotli as isize - before as isize
            );
        }
    }
    failures.extend(recorded::key_failures(
        visited.iter().map(String::as_str),
        baseline.as_object().unwrap().keys().map(String::as_str),
    ));
    for &key in &selected {
        if !visited.contains(key) {
            failures.push(format!(
                "EXACT_REQUESTS_SPENT_RECORD names no publication: {key}"
            ));
        }
    }
    assert_eq!(count, 17);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    for key in selected {
        recorded::write_at(&path, key, &baseline[key]);
    }
}

#[test]
fn requests_resource_features_are_refused_by_name() {
    let plan = contract::compile(include_str!(
        "../../../apps/web-fixture/requests/resource.contract"
    ))
    .unwrap();
    let plan = crate::plan::Plan::new(&plan);
    let plain = resource(&plan, &plan.resources[0]);
    assert!(plain.is_ok());
    // A declared source's `keep` is a native host's kept image (LLP 1162.000 D2): the page
    // lowers it as it lowers the resource without it.
    let mut kept = plan.resources[0].clone();
    kept.keep = true;
    assert_eq!(resource(&plan, &kept), plain);
    for (feature, why) in [
        (1, "resource placeholder source"),
        (2, "resource reader"),
        (4, "resource initial"),
    ] {
        let mut row = plan.resources[0].clone();
        match feature {
            1 => row.placeholder = Some(exact_plan::ResourcesId(0)),
            2 => row.reader = true,
            4 => row.initial = exact_plan::Bytes { offset: 0, len: 1 },
            _ => unreachable!(),
        }
        assert!(resource(&plan, &row).unwrap_err().starts_with(why));
    }
    let mut slot = plan.slots[0].clone();
    slot.persist = true;
    slot.owner = Some(exact_plan::ArmsId(0));
    assert!(state(&plan, &slot)
        .unwrap_err()
        .starts_with("source persisted state"));
}

#[test]
fn changing_a_standalone_read_argument_selects_its_identity() {
    let constant = include_str!("../../../apps/web-fixture/requests/resource.contract");
    let changing = constant
        .replace(
            "  view:",
            "  action change:\n    draft = Payload(values=[2], absent=none)\n  view:",
        )
        .replace(
            "    column:",
            "    column:\n      button press=change:\n        text \"Change\"",
        );
    let paginated = changing.replace(
        "  action change:",
        r#"  resource feed = batch(cursor)
    pages cursor: string
    next page => some(page)
    limit 2
    as shape string
  action change:"#,
    );
    // The page runtime already tracks the scalar request's input identity.
    for (source, needs_family) in [(constant, false), (&changing, true), (&paginated, false)] {
        let plan = contract::compile(source).unwrap();
        let plan = crate::plan::Plan::new(&plan);
        assert_eq!(keyed(&plan), needs_family);
        assert!(arguments(&plan, &plan.resources[0]).is_ok());
    }
}

fn spent_growth(before: usize, after: usize) -> bool {
    let rows: toml::Value = recorded::ratchets();
    after
        > before
            + rows["source_turn"]["max_brotli_growth"]
                .as_integer()
                .unwrap() as usize
}
#[test]
fn seeded_requests_spent_growth_is_refused() {
    assert!(!spent_growth(1000, 0));
    assert!(!spent_growth(1000, 1059));
    assert!(spent_growth(1000, 1060));
}

#[test]
fn seeded_requests_clock_release_hook_is_required_once() {
    let plan =
        contract::compile(include_str!("../../../apps/web-fixture/clock/app.contract")).unwrap();
    let plan = crate::plan::Plan::new(&plan);
    let runtime = crate::mutation::full_transaction();
    let emit = |runtime| wire(&plan, runtime, &Default::default(), false, false);
    assert!(emit(runtime.clone()).is_ok());
    let hook = "/*clock.release*/release();scan(true);verdict='Accepted';";
    assert_eq!(runtime.matches(hook).count(), 1);
    for replacement in ["".to_string(), format!("{hook}{hook}")] {
        let refusal = emit(runtime.replace(hook, &replacement)).unwrap_err();
        assert!(refusal.contains(hook), "{refusal}");
    }
}

#[test]
fn seeded_source_initializers_admit_earlier_state_and_refuse_unavailable_inputs() {
    let original = include_str!("../../../apps/web-fixture/src3-constructors/app.contract");
    let source = original
        .replace(
            "  state draft =",
            "  state other = Draft(title=\"other\", tags=[])\n  state draft =",
        )
        .replace(
            "Draft(title=\"seed\", tags=[\"one\"]) with { title: \"record\" }",
            "other with { title: \"record\" }",
        );
    let plan = contract::compile(&source).unwrap();
    let plan = crate::plan::Plan::new(&plan);
    let slot = plan
        .slots
        .iter()
        .find(|s| plan.str(s.name) == "draft")
        .unwrap();
    state(&plan, slot).unwrap();
    let mut seeded = plan.clone();
    seeded.slots.swap(0, 1);
    let slot = seeded
        .slots
        .iter()
        .find(|s| seeded.str(s.name) == "draft")
        .unwrap();
    let refusal = state(&crate::plan::Plan::new(&seeded), slot).unwrap_err();
    assert!(
        refusal.contains("initializer `draft`") && refusal.contains("reads state `draft`"),
        "{refusal}"
    );
    let source = original.replace(
        "component App:",
        "source read() -> Draft:\n  url \"https://constructors.example/read\"\n\ncomponent App:\n  resource answer = read() as shape Draft",
    );
    let error = contract::compile(&source.replace(
        "Draft(title=\"seed\", tags=[\"one\"]) with { title: \"record\" }",
        "answer with { title: \"record\" }",
    ))
    .unwrap_err();
    assert_eq!(error.id, "type-initializer-scope");
    assert!(error.message.contains("`answer` is a resource"));
    // Check the emitter's boundary even when an authored source cannot reach it.
    let mut plan = contract::compile(&source).unwrap();
    let mut body = exact_plan::asm::Asm::new();
    body.load_resource(exact_plan::ResourcesId(0));
    let bytes = body.finish();
    let mut slot = plan
        .slots
        .iter()
        .find(|s| plan.str(s.name) == "draft")
        .unwrap()
        .clone();
    slot.init = exact_plan::Code {
        offset: plan.code.len() as u32,
        len: bytes.len() as u32,
    };
    plan.code.to_mut().extend(bytes);
    let refusal = state(&crate::plan::Plan::new(&plan), &slot).unwrap_err();
    assert!(
        refusal.contains("initializer `draft`") && refusal.contains("reads source `read`"),
        "{refusal}"
    );
}
