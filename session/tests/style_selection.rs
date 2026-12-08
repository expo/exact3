//! Selection acceptance runs through the mounted engine and the real browser.
//! Equal values on opposing declarations require the decision, not a value comparison.
#[path = "style_selection/conditional_attribute_selection.rs"]
mod conditional_attribute_selection;
mod support;
use exact_core_engine::{Compiled, CoreEngine};
use exact_engine_api::{Answered, Engine, Event, Question, Verdict};
use exact_style::StyleRead;
use serde_json::{json, Value};
use std::path::Path;

const CASES: [(&str, &str, [u64; 2], &str); 3] = [
    ("conditional", "opacity", [5, 2], "condition"),
    ("folded", "opacity", [15, 17], "state"),
    ("mode", "row_gap", [9, 10], "mode"),
];
const TAG_DEFAULT_SOURCE: &str = "style Written\n  color=\"LinkText\"\nstyle Empty\n  opacity=0.4\ncomponent App\n  state on = false\n  action flip\n    on = not on\n  view\n    column\n      link href=\"/\" disabled=on testId=\"state-link\"\n        :disabled\n          color=\"LinkText\"\n        text \"go\"\n      link href=\"/\" class=(on ? Written : Empty) testId=\"class-link\"\n        text \"go\"\n      button \"flip\" press=flip testId=\"flip\"\n";
fn fixture(app: &Path) {
    std::fs::create_dir_all(app).unwrap();
    std::fs::write(
        app.join("app.contract"),
        include_str!("style_origins/selection.contract"),
    )
    .unwrap();
    std::fs::write(
        app.join("app.forma"),
        include_str!("style_origins/selection.forma"),
    )
    .unwrap();
    std::fs::write(
        app.join("app.json"),
        r#"{"name":"Selection","app":{"id":"dev.exact.selection","name":"Selection"}}"#,
    )
    .unwrap();
}
fn accepts(trace: &Value, line: u64, reason: &str, revision: usize) -> Result<(), String> {
    let record = &trace[0]["selection"];
    let winner = record["winner"]
        .as_u64()
        .ok_or("missing selected declaration")? as usize;
    let range = &record["candidates"][winner];
    if *range != declaration_range(line, reason) {
        return Err("wrong winning range".into());
    }
    let input = &record["inputs"][0];
    if input["kind"] != reason {
        return Err("missing decision input".into());
    }
    if reason == "mode" {
        if input["axis"] != "density" || input["value"] != ["compact", "roomy"][revision] {
            return Err("wrong effective mode".into());
        }
    } else if input["value"] != (revision == 1)
        || input["reads"] != json!(["on"])
        || reason == "state" && input["name"] != "disabled"
    {
        return Err("wrong condition or state path".into());
    }
    Ok(())
}
fn declaration_range(line: u64, reason: &str) -> Value {
    let (file, source, declaration) = if reason == "mode" {
        (
            "app.forma",
            include_str!("style_origins/selection.forma"),
            if line == 9 {
                "space = small"
            } else {
                "when density=roomy: large"
            },
        )
    } else {
        (
            "app.contract",
            include_str!("style_origins/selection.contract"),
            "opacity=0.4",
        )
    };
    let lines = source.split_inclusive('\n').collect::<Vec<_>>();
    let col = lines[line as usize - 1].find(declaration).unwrap();
    let start = lines[..line as usize - 1]
        .iter()
        .map(|s| s.len())
        .sum::<usize>()
        + col;
    json!({"file":file,"start":start,"end":start+declaration.len(),"line":line,"col":col+1,"end_line":line,"end_col":col+1+declaration.len()})
}
fn node(e: &mut CoreEngine, id: &str) -> u32 {
    let Answered::Node(Some(n)) = e.sync(Question::Find { test_id: id.into() }).unwrap() else {
        panic!("missing {id}")
    };
    n
}
#[test]
fn selected_declarations_follow_each_engine_revision() {
    let scratch = support::Scratch::new("selection-engine");
    fixture(&scratch.0);
    let mut e = CoreEngine::from_app(&scratch.0.join("app.contract"), 1).unwrap();
    e.open("/").unwrap();

    for revision in 0..2 {
        for (id, property, lines, reason) in CASES {
            let n = node(&mut e, id);
            let before = std::time::Instant::now();
            let trace = serde_json::to_value(e.style_trace(n, property).unwrap()).unwrap();
            println!(
                "WHY_READ {id}/{revision} {} us",
                before.elapsed().as_micros()
            );
            accepts(&trace, lines[revision], reason, revision)
                .unwrap_or_else(|e| panic!("{id}/{revision}: {e}: {trace}"));
        }
        if revision == 0 {
            let n = node(&mut e, "flip");
            assert_eq!(e.post(Event::Press { node: n }), Verdict::Queued);
            assert_eq!(e.run(), Verdict::Accepted);
        }
    }
}
#[test]
fn seeded_losing_declaration_is_refused_through_the_real_reader() {
    let scratch = support::Scratch::new("selection-loser");
    fixture(&scratch.0);
    let path = scratch.0.join("app.contract");
    let mut engine = CoreEngine::from_app(&path, 1).unwrap();
    engine.open("/").unwrap();
    let n = node(&mut engine, "conditional");
    let (plan, map) = contract::compile_path_mapped(&path).unwrap();
    let table = map.selection_table(&plan.encode(), &scratch.0).unwrap();
    let trace =
        serde_json::to_value(engine.style_trace_from(n, "opacity", &table).unwrap()).unwrap();
    accepts(&trace, 5, "condition", 0).unwrap();
    let source = include_str!("style_origins/selection.contract");
    assert_eq!(source.matches("class=(on ? Yes : No)").count(), 1);
    std::fs::write(
        &path,
        source.replace("class=(on ? Yes : No)", "class=(not on ? Yes : No)"),
    )
    .unwrap();
    let (seeded, map) = contract::compile_path_mapped(&path).unwrap();
    assert_eq!(
        plan.encode(),
        seeded.encode(),
        "equal values hide the wrong branch from the release plan"
    );
    let seeded = map.selection_table(&seeded.encode(), &scratch.0).unwrap();
    let trace =
        serde_json::to_value(engine.style_trace_from(n, "opacity", &seeded).unwrap()).unwrap();
    assert_eq!(
        accepts(&trace, 5, "condition", 0),
        Err("wrong winning range".into())
    );
}
#[test]
fn development_table_bytes_for_the_three_workloads() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    for app in ["apps/notes", "apps/web-fixture/feed", "apps/duo-lab"] {
        let app = root.join(app);
        let (plan, map) = contract::compile_path_mapped(&app.join("app.contract")).unwrap();
        let bytes = map.selection_table(&plan.encode(), &app).unwrap();
        println!(
            "DEVELOPMENT_TABLE {} {} bytes",
            app.file_name().unwrap().to_string_lossy(),
            bytes.len()
        );
    }
}

fn cli_selection(web: bool) {
    use std::sync::Arc;
    let scratch = support::Scratch::new(if web {
        "selection-web"
    } else {
        "selection-cli"
    });
    fixture(&scratch.0);
    let app = scratch.0.clone();
    let dir = exact_session::default_dir(&app).unwrap();
    let hosts = exact_session::Hosts::default().carrier(
        "web",
        Arc::new(|app, dir| Ok(Box::new(exact_session_web::Web::launch_at(app, dir)?))),
    );
    let make = exact_session::core_engine_for(&app, &dir);
    exact_session::start_for(Some(&app), &dir, make, hosts).unwrap();
    let result = std::panic::catch_unwind(|| {
        let words = |verb: &str, rest: &[&str]| {
            let args = support::walk::aimed(web.then_some("web"), &[&[verb], rest].concat());
            support::exact(&app, &args).unwrap()
        };
        let opened = words("open", &["/"]);
        assert_eq!(opened["verdict"], "pass", "{opened}");
        for (step, revision) in [0, 1, 0].into_iter().enumerate() {
            for (id, property, lines, reason) in CASES {
                let named = words("why", &[id, property]);
                assert_eq!(named["verdict"], "pass", "{named}");
                let trace = &named["result"]["why"]["style"];
                accepts(trace, lines[revision], reason, revision)
                    .unwrap_or_else(|e| panic!("{id}/{revision}: {e}: {named}"));
                if web && reason == "mode" {
                    assert_eq!(trace[0]["value"], ["4px", "8px"][revision], "{named}");
                }
                eprintln!("WHY {id}/{revision}: {}", named["result"]["text"]);
                let n = trace[0]["node"].as_u64().unwrap();
                for number in [n.to_string(), format!("node {n}")] {
                    let numbered = words("why", &[&number, property]);
                    assert_eq!(&numbered["result"]["why"]["style"], trace, "{numbered}");
                }
            }
            if step < 2 {
                assert_eq!(words("press", &["flip"])["verdict"], "pass");
            }
        }
    });
    exact_session::close(&dir).unwrap();
    if let Err(e) = result {
        std::panic::resume_unwind(e);
    }
}
#[test]
fn selected_declarations_reach_cli_by_id_and_number() {
    cli_selection(false);
}
#[test]
#[ignore = "real browser selection acceptance runs hourly"]
fn hourly_selected_declarations_reach_web_by_id_and_number() {
    cli_selection(true);
    let scratch = support::Scratch::new("selection-release");
    let mut sites = Vec::new();
    for (state, value) in [("false", "4px"), ("true", "8px")] {
        let app = scratch.0.join(state);
        fixture(&app);
        if state == "true" {
            let path = app.join("app.contract");
            let source = std::fs::read_to_string(&path).unwrap();
            assert_eq!(source.matches("state on = false").count(), 1);
            std::fs::write(
                path,
                source.replacen("state on = false", "state on = true", 1),
            )
            .unwrap();
        }
        let out = scratch.0.join(format!("{state}-site"));
        let build = std::process::Command::new(support::exact_binary())
            .args(["--static-web", "build"])
            .arg(&app)
            .arg("--out")
            .arg(&out)
            .output()
            .unwrap();
        assert!(build.status.success(), "{build:?}");
        sites.push((out.join("index.html"), value));
    }

    let probe = std::process::Command::new("bun")
        .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join(".."))
        .args(["-e", r#"
            import { pathToFileURL } from 'node:url';
            import { suiteBrowser } from './tools/browser/launch.mjs';
            const [compact, roomy] = process.argv.slice(-2).map(p => pathToFileURL(p).href);
            const suite = await suiteBrowser('chromium', { timeout: 10000 });
            try {
              const cold = await suite.newPage({ javaScriptEnabled: false });
              const live = await suite.newPage();
              for (const page of [cold, live]) page.setDefaultTimeout(10000);
              const gap = page => page.getByTestId('mode').evaluate(node => getComputedStyle(node).rowGap);
              await cold.goto(compact);
              await live.goto(compact);
              const values = [await gap(cold), await gap(live)];
              const flip = live.getByTestId('flip');
              await flip.click();
              await cold.goto(roomy);
              values.push(await gap(cold), await gap(live));
              await flip.click();
              values.push(await gap(live));
              console.log(JSON.stringify(values));
            } finally {
              await suite.browser.close();
            }
        "#])
        .args(sites.iter().map(|(file, _)| file))
        .output()
        .unwrap();
    assert!(probe.status.success(), "{probe:?}");
    let values: Vec<String> = serde_json::from_slice(&probe.stdout).unwrap();
    let (compact, roomy) = (sites[0].1, sites[1].1);
    assert_eq!(values, [compact, compact, roomy, roomy, compact]);
    println!("release mode gaps {values:?}");
}

#[test]
fn selections_use_row_frames_and_leave_an_absent_class_at_its_default() {
    let scratch = support::Scratch::new("selection-frames");
    let source="style Yes\n  opacity=0.4\nstyle No\n  opacity=0.4\nstyle Empty\n  direction=\"ltr\"\ncomponent App\n  state items = [false, true]\n  view\n    column\n      for item in items key=item\n        text \"same\" class=(item ? Yes : No) testId=`row-${item}`\n        text \"fallback\" class=(item ? Yes : Empty) testId=`fallback-${item}`\n";
    std::fs::write(scratch.0.join("app.contract"), source).unwrap();
    let mut engine = CoreEngine::from_app(&scratch.0.join("app.contract"), 1).unwrap();
    engine.open("/").unwrap();
    for flag in [false, true] {
        for prefix in ["row", "fallback"] {
            let n = node(&mut engine, &format!("{prefix}-{flag}"));
            let trace = engine.style_trace(n, "opacity").unwrap();
            let selection = trace[0].selection.as_ref().unwrap();
            if prefix == "fallback" && !flag {
                assert_eq!(
                    selection.candidates.len(),
                    1,
                    "an absent arm invents no declaration: {trace:?}"
                );
                assert!(selection.winner.is_none(), "{trace:?}");
                assert!(matches!(
                    trace[0].origin,
                    exact_style_api::StyleOrigin::Default { .. }
                ));
            } else {
                let at = &selection.candidates[selection.winner.unwrap()];
                assert_eq!(at.line, if flag { 2 } else { 4 }, "{trace:?}");
            }
            assert!(
                matches!(&selection.inputs[0],exact_style_api::SelectionInput::Condition {value,..} if *value==flag)
            );
        }
    }
}

#[test]
fn development_choices_keep_condition_and_mode_setting_ranges_out_of_the_plan() {
    let scratch = support::Scratch::new("selection-ranges");
    fixture(&scratch.0);
    let path = scratch.0.join("app.contract");
    let (plan, map) = contract::compile_path_mapped(&path).unwrap();
    assert_eq!(
        plan.encode(),
        contract::compile_path(&path).unwrap().encode()
    );
    let bytes = map.selection_table(&plan.encode(), &scratch.0).unwrap();
    let table = exact_style::SelectionTable::read(&bytes, &plan.encode()).unwrap();
    let locations = map.development_table(&plan.encode(), &scratch.0).unwrap();
    let legacy = contract::SourceMap::read_development_table(&locations, &plan.encode()).unwrap();
    assert_eq!(legacy.get(0, 0), table.get(0, 0));
    assert!(contract::SourceMap::read_development_table(&bytes, &plan.encode()).is_err());
    for at in [4, 36, bytes.len() - 33, bytes.len() - 1] {
        let mut corrupt = bytes.clone();
        corrupt[at] ^= 1;
        assert!(exact_style::SelectionTable::read(&corrupt, &plan.encode()).is_err());
    }
    assert!(exact_style::SelectionTable::read(&bytes, b"another plan").is_err());
    let source = include_str!("style_origins/selection.contract");
    let mut conditions = 0;
    let mut pins = 0;
    for site in 0..plan.nodes.len() {
        let key = ((site as u64) << 32) | exact_kernel::StyleId::Opacity as u64;
        if let Some(record) = table.selection(key) {
            let range = &record["inputs"][0]["range"];
            assert_eq!(
                &source[range["start"].as_u64().unwrap() as usize
                    ..range["end"].as_u64().unwrap() as usize],
                "on"
            );
            conditions += 1;
        }
        let key = ((site as u64) << 32) | exact_kernel::StyleId::Mode as u64;
        if let Some(range) = table.get(3, key) {
            assert_eq!(
                &source[range.range[0] as usize..range.range[1] as usize],
                "-exact-mode=(on ? \"density=roomy\" : \"density=compact\")"
            );
            pins += 1;
        }
    }
    assert_eq!((conditions, pins), (2, 1));
    let locations = u32::from_le_bytes(bytes[36..40].try_into().unwrap()) as usize;
    let old_bytes = 68 + locations;
    let payload: Value = serde_json::from_slice(&bytes[40 + locations..bytes.len() - 32]).unwrap();
    println!("SELECTION_TABLE {old_bytes} -> {} bytes (+{}); row metadata {}, token metadata {}, shared program {} JSON bytes",bytes.len(),bytes.len()-old_bytes,serde_json::to_vec(&payload["rows"]).unwrap().len(),serde_json::to_vec(&payload["tokens"]).unwrap().len(),serde_json::to_vec(&payload["program"]).unwrap().len());
}

#[test]
fn wall_cost_of_one_notes_why_read() {
    let app = Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/notes/app.contract");
    let compiled = Compiled::new(&app).unwrap();
    let mut samples = vec![];
    for _ in 0..7 {
        let mut engine = CoreEngine::compiled(&compiled, 1).unwrap();
        engine.open("/").unwrap();
        let node = engine.scene()[0].node.unwrap();
        let start = std::time::Instant::now();
        assert!(!engine.style_trace(node, "row_gap").unwrap().is_empty());
        samples.push(start.elapsed().as_nanos());
    }
    println!("WHY_READ notes row_gap wall_ns={}; minimum of seven single reads, including source compilation",samples.into_iter().min().unwrap());
}

#[test]
fn every_mounted_style_writer_in_the_selection_trace_has_a_record() {
    use exact_plan::BindingKind;
    let scratch = support::Scratch::new("selection-writers");
    fixture(&scratch.0);
    let (plan, map) = contract::compile_path_mapped(&scratch.0.join("app.contract")).unwrap();
    let bytes = map.selection_table(&plan.encode(), &scratch.0).unwrap();
    let mut engine = CoreEngine::from_app(&scratch.0.join("app.contract"), 1).unwrap();
    engine.open("/").unwrap();
    let (mut writes, mut selections) = (0, 0);
    for revision in 0..2 {
        let writers = engine
            .read_snapshot_runner(|runner, plan, _, runner_to_core| {
                let mut writers = std::collections::BTreeSet::new();
                for (node, site, _) in runner.sites_all() {
                    let core_node = runner_to_core.get(&node).copied().unwrap_or(node);
                    for b in plan.node(site).bindings.iter().map(|b| plan.binding(b)) {
                        if b.kind == BindingKind::Style {
                            writers.insert((core_node, b.id));
                        }
                    }
                }
                Ok(writers)
            })
            .unwrap();
        for (node, id) in writers {
            let row = exact_kernel::StyleId::from_bit(id as u32).unwrap();
            let trace = engine.style_trace_from(node, row.name(), &bytes).unwrap();
            assert_eq!(trace[0].node, node);
            assert_eq!(trace[0].property, row.name());
            writes += 1;
            selections += usize::from(trace[0].selection.is_some());
        }
        if revision == 0 {
            let flip = node(&mut engine, "flip");
            engine.post(Event::Press { node: flip });
            assert_eq!(engine.run(), Verdict::Accepted);
        }
    }
    let expected = plan
        .nodes
        .iter()
        .flat_map(|n| n.bindings.iter())
        .filter(|b| plan.binding(*b).kind == BindingKind::Style)
        .count();
    assert!(
        expected >= 12,
        "the fixture must exercise at least twelve live writers"
    );
    assert_eq!(
        writes,
        2 * expected,
        "visit every planned writer at both revisions"
    );
    assert_eq!(
        selections, 8,
        "two class, two state and four mode-selected gap reads"
    );
    println!("RUNTIME_WRITERS states=2 writes={writes} selections={selections}");
}

#[test]
fn mode_selection_uses_the_nodes_effective_colour_scheme() {
    let scratch = support::Scratch::new("selection-scheme");
    std::fs::write(scratch.0.join("app.contract"),"component App\n  view\n    column -exact-mode=\"tone=hard\"\n      text \"light\" color-scheme=\"light\" color=\"ink\" testId=\"light\"\n      text \"dark\" color-scheme=\"dark\" color=\"ink\" testId=\"dark\"\n").unwrap();
    std::fs::write(scratch.0.join("app.forma"),"forma selection\n\naxes\n  tone = soft | hard under scheme=dark\n\ntheme\n  ink = #111111\n    when tone=hard: light-dark(#111111, #222222)\n").unwrap();
    let mut engine = CoreEngine::from_app(&scratch.0.join("app.contract"), 1).unwrap();
    engine.open("/").unwrap();
    for (id, line) in [("light", 7), ("dark", 8)] {
        let n = node(&mut engine, id);
        let trace = engine.style_trace(n, "text_color").unwrap();
        let selection = trace[0].selection.as_ref().unwrap();
        assert_eq!(
            selection.candidates[selection.winner.unwrap()].line,
            line,
            "{trace:?}"
        );
    }
}

#[test]
#[ignore = "runtime writer census on workload plans runs hourly"]
fn hourly_runtime_style_writers_on_notes_and_feed() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut failures = vec![];
    let mut count = 0;
    for name in ["apps/notes", "apps/web-fixture/feed"] {
        let app = root.join(name);
        let (plan, map) = contract::compile_path_mapped(&app.join("app.contract")).unwrap();
        let bytes = map.selection_table(&plan.encode(), &app).unwrap();
        let mut engine = CoreEngine::from_app(&app.join("app.contract"), 1).unwrap();
        engine.open("/").unwrap();
        let writers = engine
            .read_snapshot_runner(|runner, plan, _, runner_to_core| {
                let mut writers = std::collections::BTreeSet::new();
                for (node, site, _) in runner.sites_all() {
                    let core_node = runner_to_core.get(&node).copied().unwrap_or(node);
                    for b in plan.node(site).bindings.iter().map(|b| plan.binding(b)) {
                        if b.kind == exact_plan::BindingKind::Style {
                            writers.insert((core_node, b.id));
                        }
                    }
                }
                Ok(writers)
            })
            .unwrap();
        assert!(
            !writers.is_empty(),
            "{name}: census accepted no live writers"
        );
        let planned = writers.len();
        let mut read = 0;
        for (node, id) in writers {
            let row = exact_kernel::StyleId::from_bit(id as u32).unwrap();
            match engine.style_trace_from(node, row.name(), &bytes) {
                Ok(trace)
                    if trace
                        .first()
                        .is_some_and(|v| v.node == node && v.property == row.name()) =>
                {
                    read += 1
                }
                other => failures.push(format!("{name} node={node} {}: {other:?}", row.name())),
            }
        }
        assert_eq!(
            read, planned,
            "{name}: generator floor is every mounted binding"
        );
        println!(
            "RUNTIME_WRITERS {name} nodes={} accepted={read}/{planned}",
            engine.scene().len()
        );
        count += read;
    }
    assert!(count > 0);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn seeded_losing_declaration_is_refused_by_the_real_reader() {
    use exact_plan::{asm::Asm, builder::PlanBuilder};
    let scratch = support::Scratch::new("selection-reader-loser");
    fixture(&scratch.0);
    let path = scratch.0.join("app.contract");
    let (plan, map) = contract::compile_path_mapped(&path).unwrap();
    let bytes = map.selection_table(&plan.encode(), &scratch.0).unwrap();
    let mut engine = CoreEngine::from_app(&path, 1).unwrap();
    engine.open("/").unwrap();
    let start = 40 + u32::from_le_bytes(bytes[36..40].try_into().unwrap()) as usize;
    for revision in 0..2 {
        for (id, property, lines, reason) in CASES {
            let n = node(&mut engine, id);
            let good = engine.style_trace_from(n, property, &bytes).unwrap();
            accepts(
                &serde_json::to_value(&good).unwrap(),
                lines[revision],
                reason,
                revision,
            )
            .unwrap();
            let loser = 1 - good[0].selection.as_ref().unwrap().winner.unwrap();
            let mut payload: Value =
                serde_json::from_slice(&bytes[start..bytes.len() - 32]).unwrap();
            if id == "mode" {
                let tuple = engine
                    .read_snapshot_runner(|runner, _, core_to_runner, _| {
                        let mapped = core_to_runner.get(&n).copied().unwrap_or(n);
                        Ok(runner.tuple_at(mapped) as usize)
                    })
                    .unwrap();
                let token = plan
                    .theme
                    .iter()
                    .position(|t| plan.str(t.name) == "space")
                    .unwrap()
                    .to_string();
                payload["tokens"][&token]["tuples"][tuple][0]["winner"] = json!(loser);
            } else {
                let key = engine
                    .read_snapshot_runner(|runner, _, core_to_runner, _| {
                        let mapped = core_to_runner.get(&n).copied().unwrap_or(n);
                        Ok(((runner.site_of(mapped).unwrap().0 .0 as u64) << 32)
                            | exact_kernel::StyleId::Opacity as u64)
                    })
                    .unwrap()
                    .to_string();
                let program: Vec<u8> = serde_json::from_value(payload["program"].clone()).unwrap();
                let mut builder =
                    PlanBuilder::from_plan(exact_plan::Plan::decode(&program).unwrap());
                let mut constant = Asm::new();
                constant.number(loser as f64);
                let losing = builder.code(constant);
                payload["rows"][&key]["winner"] = json!([losing.offset, losing.len]);
                payload["program"] = json!(builder.finish().unwrap().encode());
            }
            let mut seeded = bytes[..start].to_vec();
            seeded.extend(serde_json::to_vec(&payload).unwrap());
            let digest = contract::plan_digest(&seeded);
            seeded.extend(
                (0..digest.len())
                    .step_by(2)
                    .map(|i| u8::from_str_radix(&digest[i..i + 2], 16).unwrap()),
            );
            let turns = engine.turns(0).len();
            let error = engine
                .style_trace_from(n, property, &seeded)
                .expect_err("reader accepted the losing declaration");
            assert!(
                error.contains("losing declaration"),
                "{id}/{revision}: {error}"
            );
            assert_eq!(
                engine.turns(0).len(),
                turns,
                "a refused read advances no revision"
            );
        }
        if revision == 0 {
            let flip = node(&mut engine, "flip");
            engine.post(Event::Press { node: flip });
            assert_eq!(engine.run(), Verdict::Accepted);
        }
    }
}

#[test]
fn a_tag_default_is_not_attributed_to_a_class_or_state_that_did_not_apply() {
    let scratch = support::Scratch::new("selection-tag-default");
    let source = TAG_DEFAULT_SOURCE;
    std::fs::write(scratch.0.join("app.contract"), source).unwrap();
    let mut engine = CoreEngine::from_app(&scratch.0.join("app.contract"), 1).unwrap();
    engine.open("/").unwrap();
    for revision in 0..2 {
        for id in ["state-link", "class-link"] {
            let n = node(&mut engine, id);
            let trace = engine.style_trace(n, "text_color").unwrap();
            let selected = trace[0].selection.as_ref().unwrap();
            assert_eq!(
                trace[0].value, "LinkText",
                "equal values must still name the selected declaration"
            );
            assert_eq!(selected.candidates.len(), 1, "{trace:?}");
            assert_eq!(selected.winner.is_some(), revision == 1, "{trace:?}");
            if revision == 0 {
                let line = source
                    .lines()
                    .position(|l| l.contains(&format!("testId=\"{id}\"")))
                    .unwrap() as u32
                    + 1;
                assert!(
                    matches!(&trace[0].origin,exact_style_api::StyleOrigin::ComponentDefault {range} if range.line==line),
                    "{trace:?}"
                );
            }
        }
        if revision == 0 {
            let flip = node(&mut engine, "flip");
            engine.post(Event::Press { node: flip });
            assert_eq!(engine.run(), Verdict::Accepted);
        }
    }
}

#[test]
#[ignore = "real browser omitted provenance acceptance runs hourly"]
fn omitted_accent_reaches_style_and_why_on_both_readers() {
    use std::sync::Arc;
    let scratch = support::Scratch::new("omitted-verbs");
    for (name, text) in [
        (
            "app.contract",
            concat!(
                include_str!("../../apps/forma-starter/app.contract"),
                "      column color=\"#123456\"\n",
                "        text \"Child\" testId=\"child\" color=\"control.accent\"\n",
            ),
        ),
        (
            "app.forma",
            include_str!("../../apps/forma-starter/app.forma"),
        ),
        (
            "app.json",
            include_str!("../../apps/forma-starter/app.json"),
        ),
    ] {
        std::fs::write(scratch.0.join(name), text).unwrap();
    }
    let dir = exact_session::default_dir(&scratch.0).unwrap();
    let hosts = exact_session::Hosts::default().carrier(
        "web",
        Arc::new(|app, dir| Ok(Box::new(exact_session_web::Web::launch_at(app, dir)?))),
    );
    exact_session::start_for(
        Some(&scratch.0),
        &dir,
        exact_session::core_engine_for(&scratch.0, &dir),
        hosts,
    )
    .unwrap();
    let result = std::panic::catch_unwind(|| {
        let mut reference = None;
        let mut inherited_text = None;
        for web in [false, true] {
            let words = |verb: &str, rest: &[&str]| {
                let args = support::walk::aimed(web.then_some("web"), &[&[verb], rest].concat());
                support::exact(&scratch.0, &args).unwrap()
            };
            assert_eq!(words("open", &["/"])["verdict"], "pass");
            let styled = words("style", &["starter-primary", "text_color"]);
            assert_eq!(styled["verdict"], "pass", "{styled}");
            let origin = &styled["result"]["origin"];
            assert_eq!(origin["kind"], "omitted", "{styled}");
            assert_eq!(origin["record"]["token"], "control.accent");
            assert_eq!(origin["record"]["dial"], "accent");
            assert_eq!(origin["default"], json!({"kind":"default","owner":"css"}));
            if let Some(reference) = &reference {
                assert_eq!(origin, reference);
            } else {
                reference = Some(origin.clone());
            }
            let why = words("why", &["starter-primary", "text_color"]);
            assert_eq!(why["result"]["why"]["style"], styled["result"]["chain"]);
            let text = why["result"]["text"].as_str().unwrap();
            for expected in [
                "omitted control.accent",
                "alias control.accent",
                "dial accent: color = inherit",
                "CSS default",
            ] {
                assert!(text.contains(expected), "{text}");
            }
            let styled = words("style", &["child", "text_color"]);
            assert_eq!(styled["verdict"], "pass", "{styled}");
            let chain = &styled["result"]["chain"];
            assert_eq!(chain[0]["origin"]["kind"], "inherited");
            assert_eq!(chain[0]["origin"]["node"], chain[1]["node"]);
            assert_eq!(chain[1]["origin"]["kind"], "authored");
            let why = words("why", &["child", "text_color"]);
            assert_eq!(why["result"]["why"]["style"], *chain);
            let text = why["result"]["text"].as_str().unwrap();
            let child = chain[0]["node"].as_u64().unwrap();
            let parent = chain[1]["node"].as_u64().unwrap();
            let text = text
                .replace(&format!("node {child} text_color"), "node child text_color")
                .replace(
                    &format!("node {parent} text_color"),
                    "node parent text_color",
                );
            assert!(text.contains("inherited from node parent text_color"));
            assert!(text.contains("authored at app.contract:"));
            if let Some(reference) = &inherited_text {
                assert_eq!(&text, reference);
            } else {
                inherited_text = Some(text);
            }
        }
    });
    exact_session::close(&dir).unwrap();
    if let Err(error) = result {
        std::panic::resume_unwind(error);
    }
}
