use super::*;

const LABELS: &str = include_str!("../../apps/web-fixture/turn-startup/slots/app.contract");
const VISITS: &str = include_str!("../../apps/web-fixture/turn-startup/8/app.contract");

fn selected(source: &str) -> Shapes {
    let compiled = contract::compile(source).unwrap();
    let plan = Plan::new(&compiled);
    plan.facts.binding_graph.set(true);
    Shapes::select(&plan, &Census::default())
}

fn app(source: &str) -> tempfile::TempDir {
    let app = tempfile::tempdir().unwrap();
    std::fs::write(app.path().join("app.contract"), source).unwrap();
    std::fs::write(
        app.path().join("app.json"),
        r#"{"name":"Shapes","app":{"id":"dev.exact.shapes","name":"Shapes"}}"#,
    )
    .unwrap();
    app
}

fn document(app: &tempfile::TempDir, development: bool) -> String {
    let options = crate::Build {
        app: app.path().into(),
        out: app.path().join("unused"),
        development,
        fragment: None,
    };
    let mut built = crate::prepare(&options).unwrap();
    String::from_utf8(built.files.remove("index.html").unwrap()).unwrap()
}

#[test]
fn seeded_shared_table_follows_the_guard_and_precedes_activation() {
    let marker = r#"</script><script><script type=\"application/json\">"#;
    let source = format!("type Window = {{\n  width: number,\n}}\n{LABELS}")
        .replace("  state title", "  resource viewport = exactViewport() as shape Window\n  state title")
        .replace("      text `${summary}`", &format!("      text `${{summary}}`\n      text `${{viewport.width}}`\n      text \"{marker}\""))
        .replace("choose(\"North\")", &format!("choose(\"{marker}\")"));
    let app = app(&source);
    let table = "<script type=\"application/json\">";
    let guard = "<script>(()=>{const root=document.currentScript.parentElement,guard=";
    let acceptance = |html: &str| -> Result<(), &'static str> {
        let text = marker.replace("\\\"", "\"");
        if !html.contains(&crate::projection::escape(&text)) {
            return Err("authored text changed");
        }
        let (before, rest) = html.split_once(table).ok_or("missing shared table")?;
        if !before.contains(guard) {
            return Err("shared table must follow the guard");
        }
        let (data, after) = rest.split_once("</script>").ok_or("missing table end")?;
        if !after.starts_with("<script>") || !after.contains("JSON.parse(shapeData.textContent)") {
            return Err("shared table must precede activation");
        }
        let groups: Value = serde_json::from_str(data).map_err(|_| "invalid table JSON")?;
        if groups[0][0][6] != text {
            return Err("authored argument changed");
        }
        Ok(())
    };
    for development in [false, true] {
        let html = document(&app, development);
        assert_eq!(acceptance(&html), Ok(()));
        let (_, rest) = html.split_once(table).unwrap();
        let (data, _) = rest.split_once("</script>").unwrap();
        let record = format!("{table}{data}</script>");
        assert_eq!(html.matches(&record).count(), 1);
        assert_eq!(html.matches(guard).count(), 1);
        let seed = html
            .replace(&record, "")
            .replace(guard, &format!("{record}{guard}"));
        assert_eq!(acceptance(&seed), Err("shared table must follow the guard"));
    }
}

#[test]
fn shared_environment_layout_keeps_keyed_lists_on_ordinary_rows() {
    let (prefix, columns) = LABELS.split_once("      column:\n").unwrap();
    let columns = format!("      column:\n{columns}");
    let rows: String = columns.lines().map(|line| format!("  {line}\n")).collect();
    let source = format!("{prefix}      for item in [title] key=1:\n        text item\n{rows}");
    assert_eq!(selected(LABELS).sites.len(), 6);
    assert!(selected(&source).sites.is_empty());
    let shared = app(LABELS);
    let keyed = app(&source);
    for development in [false, true] {
        let html = document(&shared, development);
        assert_eq!(html.matches("(s,k,env){").count(), 4);
        assert!(html.contains("[s[5]],s,shapeEnv)"));
        assert!(html.contains("return env[0]"));
        let html = document(&keyed, development);
        assert!(!html.contains("shapeSites"));
        assert!(html.contains("data-testid=\"north\"") && html.contains("data-testid=\"south\""));
    }
}

#[test]
fn seeded_shared_inputs_repaint_when_the_site_and_key_stay_fixed() {
    let compiled = contract::compile(LABELS).unwrap();
    let plan = Plan::new(&compiled);
    plan.facts.binding_graph.set(true);
    plan.facts
        .shapes
        .get_or_init(|| Shapes::select(&plan, &Census::default()));
    for scoped in [false, true] {
        let bindings = kept(&plan, crate::bindings::runtime(scoped).unwrap(), scoped).unwrap();
        let scopes = arguments(&plan, include_str!("binding-scopes.js").into(), SCOPE).unwrap();
        let leaf = arguments(&plan, include_str!("leaf-updates.js").into(), LEAF).unwrap();
        let program = r#"
const site=['site'],key='fixed',version=()=>[slot];
let calls=0,slot=1;
function compute(s,k,env){
  calls++;
  return {value:[s[0],k,...(env||[])]};
}
function check(read,first,last){
  const before=read(['Before']),after=read(['After']),hit=read(['After']);
  if(JSON.stringify(before.value)!==JSON.stringify(first)||
     JSON.stringify(after.value)!==JSON.stringify(last))throw Error('shared environment did not repaint');
  if(hit!==after)throw Error('equal shared inputs missed the cache');
}
for(const retained of [8,64]){
  bindingCache.clear();
  leafClear();
  for(let i=0;i<retained;i++)kept('retained'+i,key,[i],compute,site);
  slot=1;
  calls=comparisons=0;
  const start=performance.now();
  check(env=>kept('root',key,env,compute,site),['site',key,'Before'],['site',key,'After']);
  if(calls!==2||comparisons>2)throw Error('kept environment work exceeded its bound');
  check(env=>leaf('leaf',key,version,compute,[0],site,env),['site',key,1,'Before'],['site',key,1,'After']);
  slot=2;
  if(JSON.stringify(leafNodes.get('leaf|fixed').refresh().value)!=='["site","fixed",2,"After"]')
    throw Error('leaf refresh dropped the environment');
  if(calls!==5||comparisons>7)throw Error('leaf environment work exceeded its bound');
  console.log(JSON.stringify({retained,calls,comparisons,ms:performance.now()-start}));
}
"#;
        let run = |bindings: &str, scopes: &str, leaf: &str| {
            let script = format!(
                "{}let comparisons=0;const measuredEqual=(a,b)=>{{comparisons++;return cacheEqual(a,b)}};{scopes}let routeSeen=scopeNew();{bindings}{leaf}{program}",
                crate::bindings::EQUALITY
            );
            std::process::Command::new("bun")
                .args(["-e", &script])
                .output()
                .unwrap()
        };
        let bindings = crate::active::events::replace_once(
            &bindings,
            "cacheEqual(a[i],b[i])",
            "measuredEqual(a[i],b[i])",
        )
        .unwrap();
        let result = run(&bindings, &scopes, &leaf);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        eprintln!(
            "shared environment scoped={scoped}\n{}",
            String::from_utf8_lossy(&result.stdout)
        );
        let drop_input = |source| {
            crate::active::events::replace_once(
                source,
                "compute(site,key,inputs)",
                "compute(site,key)",
            )
            .unwrap()
        };
        let seed = if scoped {
            run(&bindings, &drop_input(&scopes), &leaf)
        } else {
            run(&drop_input(&bindings), &scopes, &leaf)
        };
        let refused = |result: std::process::Output, why: &str| {
            let error = String::from_utf8_lossy(&result.stderr);
            assert!(!result.status.success() && error.contains(why), "{error}");
        };
        refused(seed, "shared environment did not repaint");
        let excess = crate::active::events::replace_once(
            &bindings,
            "measuredEqual(a[i],b[i])",
            "(measuredEqual(a[i],b[i]),measuredEqual(a[i],b[i]))",
        )
        .unwrap();
        refused(
            run(&excess, &scopes, &leaf),
            "kept environment work exceeded its bound",
        );
        for (from, to, why) in [
            (
                "if(env?.length)inputs.push(...env);",
                "",
                "shared environment did not repaint",
            ),
            (
                "refresh:()=>leaf(id,key,version,compute,slots,site,env)",
                "refresh:()=>leaf(id,key,version,compute,slots,site)",
                "leaf refresh dropped the environment",
            ),
        ] {
            let seed = crate::active::events::replace_once(&leaf, from, to).unwrap();
            refused(run(&bindings, &scopes, &seed), why);
        }
    }
}

#[test]
fn only_explicit_columns_with_matching_operations_and_constant_arguments_share() {
    let controls = selected(LABELS);
    assert_eq!(controls.sites.len(), 6);
    assert_ne!(controls.groups[0][0][5], controls.groups[0][1][5]);
    assert_eq!(selected(VISITS).sites.len(), 24);
    let (prefix, columns) = LABELS.split_once("      column:\n").unwrap();
    for source in [
        LABELS.replace("choose(\"South\")", "choose(label)"),
        LABELS.replace("choose(\"South\")", "rename(\"South\")"),
        LABELS.replace("          text label", "          text (label + title)"),
        format!(
            "{prefix}      for ix in [1] key=ix:\n{}",
            format!("      column:\n{columns}")
                .lines()
                .map(|line| format!("  {line}\n"))
                .collect::<String>()
        ),
        VISITS
            .replace("testId=\"activation-", "testId=`a-${e.name}-")
            .replace(
                "\":\n                  text `${count}`",
                "`:\n                  text `${count}`",
            ),
    ] {
        assert!(selected(&source).sites.is_empty());
    }
}

#[test]
fn seeded_visit_derive_ownership_controls_shape_admission() {
    let source = include_str!("../../apps/web-fixture/turn-startup/owned-visit/app.contract")
        .replace("derive selection = url +", "derive selection = label +")
        .replace("press=select(selection)", "press=select(\"Choose!\")");
    let mut compiled = contract::compile(&source).unwrap();
    let label = compiled
        .slots
        .iter()
        .position(|s| compiled.str(s.name) == "label")
        .unwrap();
    let derive = compiled
        .derives
        .iter()
        .position(|d| {
            d.owner.is_some()
                && exact_plan::bytecode::instructions(compiled.code(d.body))
                    .map(Result::unwrap)
                    .any(|op| op.op == Opcode::LoadSlot && op.args[0] == label as u64)
        })
        .unwrap();
    assert!(compiled.derives[derive].owner.is_some());
    let chosen = compiled
        .slots
        .iter()
        .position(|s| compiled.str(s.name) == "chosen")
        .unwrap();
    let action = compiled.handlers.last().unwrap().action;
    assert_eq!(
        compiled.handlers[compiled.handlers.len() - 2].action,
        action
    );
    // The compiler inlines derives in authored actions. Exercise the selector's
    // action-body guard with the typed plan in addition to the authored handler argument.
    let mut body = exact_plan::asm::Asm::new();
    body.load_derive(exact_plan::DerivesId(derive as u32))
        .store_slot(exact_plan::SlotsId(chosen as u32))
        .simple(Opcode::Return);
    let body = body.finish();
    compiled.actions[action.0 as usize].body = exact_plan::Code {
        offset: compiled.code.len() as u32,
        len: body.len() as u32,
    };
    compiled.code.to_mut().extend(body);
    let admitted = |compiled: &exact_plan::Plan| {
        let plan = Plan::new(compiled);
        plan.facts.binding_graph.set(true);
        Shapes::select(&plan, &Census::default()).sites.len()
    };
    assert_eq!(admitted(&compiled), 0);
    compiled.derives[derive].owner = None;
    assert_eq!(admitted(&compiled), 6);
}

#[test]
fn seeded_shared_cache_requires_once_per_selected_signature() {
    for (runtime, rows) in [
        (include_str!("binding-scopes.js"), SCOPE),
        (include_str!("leaf-updates.js"), LEAF),
        (include_str!("host-dev.js"), HOST),
    ] {
        assert!(hooks(runtime.into(), rows).is_ok());
        for (from, _) in rows {
            for seed in [String::new(), from.repeat(2)] {
                assert!(hooks(runtime.replace(from, &seed), rows).is_err());
            }
        }
    }
    let compiled = contract::compile(LABELS).unwrap();
    let plan = Plan::new(&compiled);
    plan.facts.binding_graph.set(true);
    plan.facts
        .shapes
        .get_or_init(|| Shapes::select(&plan, &Census::default()));
    for (scoped, compute) in [(false, COMPUTE), (true, COMPUTE_SCOPED)] {
        let runtime = crate::bindings::runtime(scoped).unwrap();
        assert!(kept(&plan, runtime.clone(), scoped).is_ok());
        for (from, _) in [KEPT, SAME_INPUTS, compute, (REGION, "")] {
            for seed in [String::new(), from.repeat(2)] {
                assert!(kept(&plan, runtime.replacen(from, &seed, 1), scoped).is_err());
            }
        }
    }
}
