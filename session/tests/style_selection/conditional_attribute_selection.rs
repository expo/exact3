//! Compare the development winner with the mounted release plan and the source.
use super::support::Scratch;
use contract_lower::CaptureSites;
use exact_engine_api::Engine;
use exact_kernel::{Kernel, StyleId};
use exact_plan::{Code, Plan, Value};
use exact_runner::{vm, DataError, DataSource, Runner};
use exact_style::StyleRead;
use serde_json::{json, Value as Json};
use std::{fs, path::Path};

fn capture(path: &Path) -> (Plan, Vec<u8>, Json) {
    let (plan, map) =
        contract::SourceMap::compile_path_capturing(path, CaptureSites::Selection).unwrap();
    let map = map.unwrap();
    let bytes = plan.encode();
    assert!(
        bytes == contract::compile_path(path).unwrap().encode(),
        "selection changed plan bytes"
    );
    let table = map.selection_table(&bytes, path.parent().unwrap()).unwrap();
    assert_eq!(&table[..4], b"XST\x02");
    let start = 40 + u32::from_le_bytes(table[36..40].try_into().unwrap()) as usize;
    let payload = serde_json::from_slice(&table[start..table.len() - 32]).unwrap();
    (plan, table, payload)
}

fn arm_key<S: DataSource>(runner: &Runner<S>, node: u32, row: StyleId) -> String {
    let site = runner.site_of(node).unwrap().0 .0;
    ((u64::from(site) << 32) | row as u64).to_string()
}

fn winner<S: DataSource>(
    runner: &Runner<S>,
    node: u32,
    plan: &Plan,
    payload: &Json,
    arm: &Json,
) -> usize {
    let mut evaluator = payload.get("program").map_or_else(
        || plan.clone(),
        |bytes| Plan::decode(&serde_json::from_value::<Vec<u8>>(bytes.clone()).unwrap()).unwrap(),
    );
    let hex = payload["arm_program"]["code"].as_str().unwrap();
    evaluator.code.to_mut().extend(
        (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()),
    );
    let [offset, len] = serde_json::from_value(arm["winner"].clone()).unwrap();
    let body = evaluator.code(Code { offset, len });
    let strings = vm::Strings::new(&evaluator);
    let value = runner
        .read_at(node, |frame| {
            let env = vm::Env {
                plan: &evaluator,
                strings: &strings,
                demand: None,
                ..*frame
            };
            vm::eval(body, &env, &[]).unwrap().value
        })
        .unwrap();
    match value.as_number() {
        Some(0.0) => 0,
        Some(1.0) => 1,
        _ => panic!("winner must select one of the two arms: {value:?}"),
    }
}

fn check_arm(
    arm: &Json,
    actual: usize,
    expected: usize,
    ranges: [[usize; 2]; 2],
) -> Result<(), &'static str> {
    if actual != expected {
        return Err("winner disagrees with the painted arm");
    }
    let leaf = &arm["leaves"][actual];
    if leaf["range"] != json!(ranges[expected]) || leaf["literal"] != true {
        return Err("winner range misses the authored literal");
    }
    Ok(())
}

fn assert_painted_copies(
    kind: &str,
    condition: &str,
    (attribute, row): (&str, StyleId),
    [yes, no]: [&str; 2],
) {
    let (declarations, argument) = match kind {
        "property" => ("", ", flag=label == \"first\""),
        "state" => ("  state flag = name == \"first\"\n", ""),
        "derive" => ("  derive flag = name == \"first\"\n", ""),
        _ => unreachable!(),
    };
    let prop = if kind == "property" {
        "    flag: bool\n"
    } else {
        ""
    };
    let legacy = kind == "derive";
    let class = if legacy {
        " class=(flag ? Left : Right)"
    } else {
        ""
    };
    let styles = if legacy {
        "style Left\n  opacity=0.6\nstyle Right\n  opacity=0.9\n"
    } else {
        ""
    };
    let source = format!(
        "{styles}component App\n  view\n    column\n      for label in [\"first\", \"second\"] key=label\n        Copy(name=label{argument})\ncomponent Copy\n  props\n    name: string\n{prop}{declarations}  view\n    column\n      text \"é\" testId=name {attribute}=(({condition} ? {yes} : {no})){class}\n"
    );
    let tmp = Scratch::new(&format!("painted-{kind}-{attribute}"));
    let path = tmp.0.join("app.contract");
    fs::write(&path, &source).unwrap();
    let (plan, table, payload) = capture(&path);
    assert_eq!(payload.get("program").is_some(), legacy);
    let prefix = format!("{attribute}=(({condition} ? ");
    let yes_start = source.rfind(&prefix).unwrap() + prefix.len();
    let no_start = yes_start + yes.len() + 3;
    let ranges = [
        [yes_start, yes_start + yes.len()],
        [no_start, no_start + no.len()],
    ];
    let mut engine = exact_core_engine::CoreEngine::from_app(&path, 1).unwrap();
    engine.open("/").unwrap();
    for (id, flag) in [("first", true), ("second", false)] {
        let (node, arm, actual) = engine
            .read_snapshot_runner(|runner, _, _, runner_to_core| {
                let node = runner
                    .kernel()
                    .node_by_key(runner.kernel().find_by_test_id(id)[0])
                    .unwrap()
                    .id;
                let key = arm_key(runner, node, row);
                let arm = &payload["attribute_rows"][key]["arms"][0];
                assert_eq!(arm["attribute"], attribute);
                assert_eq!(arm["winner"][1], 34);
                let core_node = runner_to_core.get(&node).copied().unwrap_or(node);
                Ok((core_node, arm, winner(runner, node, &plan, &payload, arm)))
            })
            .unwrap();
        let style = json!(engine.style_trace_from(node, row.name(), &table).unwrap());
        let expected = usize::from(flag == condition.starts_with("not "));
        let painted = if expected == 0 { yes } else { no };
        let painted = painted.replace(' ', "");
        assert_eq!(
            style[0]["value"],
            format!("{painted}px"),
            "{kind} {condition} {id}"
        );
        assert_eq!(style[0]["origin"]["kind"], "authored");
        check_arm(arm, actual, expected, ranges).unwrap();
    }
}

#[test]
#[ignore = "mounted attribute selection acceptance runs hourly"]
fn winners_follow_each_mounted_state_property_and_derive() {
    for kind in ["state", "property", "derive"] {
        for condition in ["flag", "not flag"] {
            assert_painted_copies(kind, condition, ("gap", StyleId::RowGap), ["0", "12"]);
        }
    }
}

#[test]
#[ignore = "mounted attribute selection acceptance runs hourly"]
fn signed_winner_keeps_the_whole_literal_range() {
    assert_painted_copies(
        "state",
        "flag",
        ("margin-top", StyleId::MarginTop),
        ["-12", "- 9"],
    );
}

struct NoData;
impl DataSource for NoData {
    fn query(&mut self, name: &str, _: &[Value]) -> Result<Value, DataError> {
        Err(DataError::UnknownSource(name.into()))
    }
}

#[test]
#[ignore = "mounted attribute selection acceptance runs hourly"]
fn a_wrong_winner_and_range_are_refused_against_the_mounted_plan() {
    let source = "component App\n  state flag = true\n  view\n    column\n      column gap=(flag ? 0 : 12) testId=\"first\"\n      column gap=(not flag ? 0 : 12) testId=\"second\"\n";
    let tmp = Scratch::new("painted-winner-range");
    let path = tmp.0.join("app.contract");
    fs::write(&path, source).unwrap();
    let (plan, _, payload) = capture(&path);
    let runner = Runner::boot(
        plan.clone(),
        NoData,
        Kernel::with_monospace(),
        Default::default(),
        "/",
    )
    .unwrap();
    let node = |id| {
        runner
            .kernel()
            .node_by_key(runner.kernel().find_by_test_id(id)[0])
            .unwrap()
            .id
    };
    let arm =
        |id| &payload["attribute_rows"][arm_key(&runner, node(id), StyleId::RowGap)]["arms"][0];
    let first = arm("first");
    let start = source.find(" ? 0 : 12").unwrap() + 3;
    let ranges = [[start, start + 1], [start + 4, start + 6]];
    let check = |arm: &Json| {
        check_arm(
            arm,
            winner(&runner, node("first"), &plan, &payload, arm),
            0,
            ranges,
        )
    };
    check(first).unwrap();

    let mut wrong = first.clone();
    wrong["winner"] = arm("second")["winner"].clone();
    let error = check(&wrong).unwrap_err();
    assert_eq!(error, "winner disagrees with the painted arm");
    println!("other mounted winner refused: {error}");

    let mut wrong = first.clone();
    wrong["leaves"][0]["range"] = json!(ranges[1]);
    let error = check(&wrong).unwrap_err();
    assert_eq!(error, "winner range misses the authored literal");
    println!("other literal range refused: {error}");
}

#[test]
#[ignore = "mounted attribute selection acceptance runs hourly"]
fn the_style_reader_checks_the_delivered_selection_envelope() {
    let tmp = Scratch::new("selection-envelope");
    let path = tmp.0.join("app.contract");
    fs::write(&path, "component App\n  state flag = false\n  view\n    column gap=(flag ? 0 : 12) testId=\"subject\"\n").unwrap();
    let (_, mut table, _) = capture(&path);
    let mut engine = exact_core_engine::CoreEngine::from_app(&path, 1).unwrap();
    engine.open("/").unwrap();
    let node = engine
        .read_snapshot_runner(|runner, _, _, runner_to_core| {
            let id = runner
                .kernel()
                .node_by_key(runner.kernel().find_by_test_id("subject")[0])
                .unwrap()
                .id;
            Ok(runner_to_core.get(&id).copied().unwrap_or(id))
        })
        .unwrap();
    let read = |engine: &mut exact_core_engine::CoreEngine, bytes: &[u8]| {
        engine.style_trace_from(node, StyleId::RowGap.name(), bytes)
    };
    assert_eq!(
        json!(read(&mut engine, &table).unwrap())[0]["value"],
        "12px"
    );
    *table.last_mut().unwrap() ^= 1;
    let error = read(&mut engine, &table).unwrap_err();
    assert!(error.contains("corrupt table"), "{error}");
    println!("corrupt arm envelope refused: {error}");
}

#[test]
#[ignore = "mounted attribute selection acceptance runs hourly"]
fn an_aborted_action_keeps_the_committed_arm() {
    let tmp = Scratch::new("aborted-arm");
    let path = tmp.0.join("app.contract");
    fs::write(
        &path,
        r#"component App
  state flag = true
  state n = -1
  state count = 0
  action change
    flag = false
    count = range(n).length
  view
    column gap=(flag ? 0 : 12) testId="subject"
"#,
    )
    .unwrap();
    let (plan, _, payload) = capture(&path);
    let mut runner = Runner::boot(
        plan.clone(),
        NoData,
        Kernel::with_monospace(),
        Default::default(),
        "/",
    )
    .unwrap();
    let node = runner
        .kernel()
        .node_by_key(runner.kernel().find_by_test_id("subject")[0])
        .unwrap()
        .id;
    let arm = &payload["attribute_rows"][arm_key(&runner, node, StyleId::RowGap)]["arms"][0];
    let evaluate = |runner: &Runner<NoData>| winner(runner, node, &plan, &payload, arm);
    assert_eq!(evaluate(&runner), 0);
    let abort = runner.act("change", Vec::new()).unwrap_err();
    assert!(format!("{abort:?}").contains("RangeCount"), "{abort:?}");
    assert_eq!(runner.slot("flag"), Some(&Value::Bool(true)));
    assert_eq!(evaluate(&runner), 0);
}

#[test]
#[ignore = "mounted attribute selection acceptance runs hourly"]
fn corpus_sites_include_each_authored_literal_and_match_mounted_styles() {
    use std::collections::BTreeSet;

    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps");
    let cases: &[(&str, &[&str], &[(&str, usize, &str, StyleId)])] = &[
        (
            "apple-appearance",
            &["/"],
            &[("app.contract", 28, "opacity", StyleId::Opacity)],
        ),
        (
            "caltrain",
            &[],
            &[
                ("app.contract", 216, "font-size", StyleId::FontSize),
                ("app.contract", 313, "gap", StyleId::RowGap),
                ("app.contract", 313, "max-width", StyleId::MaxWidth),
                ("app.contract", 361, "gap", StyleId::RowGap),
                ("app.contract", 373, "gap", StyleId::RowGap),
            ],
        ),
        (
            "duo-lab",
            &[],
            &[("arrangement.contract", 31, "gap", StyleId::RowGap)],
        ),
        (
            "web-fixture/finite-values",
            &["/"],
            &[("app.contract", 15, "font-weight", StyleId::FontWeight)],
        ),
    ];
    for (app, urls, expected) in cases {
        let dir = root.join(app);
        let path = dir.join("app.contract");
        let (plan, table, payload) = capture(&path);
        let sources = expected
            .iter()
            .map(|(file, ..)| (*file, fs::read_to_string(dir.join(file)).unwrap()))
            .collect::<std::collections::BTreeMap<_, _>>();
        let authored = |arm: &Json, row: StyleId, selected: usize| {
            let file = arm["file"].as_str().unwrap();
            let source = &sources[file];
            let name = arm["attribute"].as_str().unwrap();
            let [start, end] =
                serde_json::from_value::<[usize; 2]>(arm["leaves"][selected]["range"].clone())
                    .unwrap();
            let line = source[..start]
                .bytes()
                .filter(|&byte| byte == b'\n')
                .count()
                + 1;
            (
                (file.to_owned(), line, name.to_owned(), row),
                &source[start..end],
            )
        };
        let records = payload["attribute_rows"].as_object().unwrap();
        let expected = expected
            .iter()
            .map(|&(file, line, name, row)| (file.to_owned(), line, name.to_owned(), row))
            .collect::<BTreeSet<_>>();
        let compile_sites = records
            .iter()
            .map(|(key, record)| {
                let row = key.parse::<u64>().unwrap() as u16;
                let row = StyleId::ALL
                    .into_iter()
                    .find(|id| *id as u16 == row)
                    .unwrap();
                authored(&record["arms"][0], row, 0).0
            })
            .collect::<BTreeSet<_>>();
        assert_eq!(
            compile_sites, expected,
            "{app}: authored attribute coverage"
        );
        // Apps with a custom data backend are also mounted through their own carrier.
        if urls.is_empty() {
            continue;
        }
        let mut engine = exact_core_engine::CoreEngine::from_app(&path, 1).unwrap();
        let mut found = BTreeSet::new();
        for url in *urls {
            engine
                .open(url)
                .unwrap_or_else(|e| panic!("{app} {url}: {e:?}"));
            let mounted = engine
                .read_snapshot_runner(|runner, _, _, runner_to_core| {
                    let mut rows = Vec::new();
                    for (node, _, _) in runner.sites_all() {
                        let core_node = runner_to_core.get(&node).copied().unwrap_or(node);
                        for row in expected
                            .iter()
                            .map(|&(_, _, _, row)| row)
                            .collect::<BTreeSet<_>>()
                        {
                            let key = arm_key(runner, node, row);
                            let Some(arm) = payload["attribute_rows"][key]["arms"].get(0) else {
                                continue;
                            };
                            let selected = winner(runner, node, &plan, &payload, arm);
                            let (site, number) = authored(arm, row, selected);
                            rows.push((core_node, site, selected, number));
                        }
                    }
                    Ok(rows)
                })
                .unwrap();
            for (node, site, selected, number) in mounted {
                if !found.insert(site.clone()) {
                    continue;
                }
                let (file, line, name, row) = site;
                let style = json!(engine.style_trace_from(node, row.name(), &table).unwrap());
                let value = style[0]["value"].as_str().unwrap();
                let computed = value
                    .strip_suffix("px")
                    .unwrap_or(value)
                    .parse::<f32>()
                    .unwrap();
                assert_eq!(
                    computed,
                    number.parse::<f32>().unwrap(),
                    "{app} {url} {file}:{line} {name}"
                );
                println!("{app} {file}:{line} {name} {url}: leaf {selected} paints {value}");
            }
        }
        assert_eq!(found, expected, "{app}: mounted attribute coverage");
    }
}
