use serde::{Deserialize, Serialize};

// Test data only: the dimensions and order follow the engine differential
// schedule matrix, crossed with web observations.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Scenario {
    pub name: String,
    pub mode: String,
    pub count: usize,
    pub sends: usize,
    pub trap: bool,
    pub reverse: bool,
    pub outcomes: [u16; 2],
    pub assign: bool,
    pub deferred: bool,
    pub gap: bool,
    pub refresh: u8,
    pub input: u8,
    pub hide: bool,
    pub bound: usize,
    pub separate: bool,
    pub continuation: bool,
    pub automatic: bool,
    pub case: String,
}
pub const PROGRAMS: &[&str] = &[
    "send-order",
    "equal-record",
    "equal-list",
    "equal-option",
    "derive-stall",
];
pub const NEW_CASES: &[&str] = &[
    "composition",
    "composition-counted",
    "composition-fixed",
    "composition-arithmetic",
    "composition-cancel",
    "removed-row",
    "json-array",
    "json-object",
    "json-word",
    "json-trailing",
    "json-top",
    "equal-depth-0",
    "equal-depth-1",
    "equal-depth-2",
    "equal-depth-3",
    "unhandled-input",
];
pub const CASES: &[&str] = &[
    "action-status",
    "parallel",
    "parallel-bound",
    "reply-refused",
    "assignment-refused",
    "head-refused",
    "gate-slot",
    "gate-pending",
    "gate-not-pending",
    "then-state",
    "queue-batch",
    "refresh-recovery",
    "arguments",
    "201",
    "204",
    "shape",
    "json",
    "timeout",
    "refused",
    "clock",
    "hide-waiting",
    "hide-armed",
    "repeat-key",
];
pub fn product() -> Vec<Scenario> {
    let table: serde_json::Value = serde_json::from_str(include_str!(
        "../../../apps/web-fixture/saves/histories.json"
    ))
    .unwrap();
    let rows = candidates();
    assert_eq!(rows.len(), table["candidates"].as_u64().unwrap() as usize);
    let ranges: Vec<[usize; 2]> = serde_json::from_value(table["ranges"].clone()).unwrap();
    rows.into_iter()
        .enumerate()
        .filter(|(i, _)| {
            ranges
                .get(ranges.partition_point(|r| r[1] <= *i))
                .is_some_and(|r| r[0] <= *i)
        })
        .map(|(_, s)| s)
        .collect()
}
pub fn candidates() -> Vec<Scenario> {
    let base = Scenario {
        name: String::new(),
        mode: "queue".into(),
        count: 1,
        sends: 1,
        trap: false,
        reverse: false,
        outcomes: [200, 200],
        assign: false,
        deferred: false,
        gap: false,
        refresh: 0,
        input: 0,
        hide: false,
        bound: 0,
        separate: false,
        continuation: true,
        automatic: false,
        case: String::new(),
    };
    let mut engine = vec![];
    for mode in ["newest", "queue", "parallel"] {
        for (count, sends) in [(1, 1), (1, 2), (2, 1)] {
            if mode == "newest" && sends == 2 {
                continue;
            }
            for trap in [false, true] {
                for reverse in [false, true] {
                    for first in [200, 0, 500] {
                        for second in [200, 0, 500] {
                            for assign in [false, true] {
                                for deferred in [false, true] {
                                    for gap in [false, true] {
                                        engine.push(Scenario {
                                            mode: mode.into(),
                                            count,
                                            sends,
                                            trap,
                                            reverse,
                                            outcomes: [first, second],
                                            assign,
                                            deferred,
                                            gap,
                                            ..base.clone()
                                        });
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    for mode in ["parallel", "queue"] {
        for separate in [false, true] {
            for bound in [
                exact_engine_api::host_seams::QUEUE_BOUND - 1,
                exact_engine_api::host_seams::QUEUE_BOUND,
                exact_engine_api::host_seams::QUEUE_BOUND + 1,
            ] {
                engine.push(Scenario {
                    mode: mode.into(),
                    bound,
                    separate,
                    sends: if separate {
                        1
                    } else {
                        bound + usize::from(mode == "queue")
                    },
                    ..base.clone()
                });
            }
        }
    }
    assert_eq!(engine.len(), 2316);
    let mut out = vec![];
    for row in engine {
        if row.mode == "queue" && row.count == 1 && row.reverse {
            continue;
        }
        for continuation in [false, true] {
            if row.mode == "parallel" && continuation {
                continue;
            }
            if !continuation && row.trap {
                continue;
            }
            for refresh in 0..3 {
                for input in 0..3 {
                    for hide in [false, true] {
                        let mut row = Scenario {
                            refresh,
                            continuation,
                            input,
                            hide,
                            ..row.clone()
                        };
                        row.name = format!("{}-{}x{}-trap{}-rev{}-{:?}-assign{}-defer{}-gap{}-refresh{}-input{}-hide{}-bound{}-separate{}",
            row.mode,row.count,row.sends,row.trap,row.reverse,row.outcomes,row.assign,
            row.deferred,row.gap,refresh,input,hide,row.bound,row.separate);
                        row.name.push_str(&format!("-then{continuation}"));
                        out.push(row);
                    }
                }
            }
        }
    }
    for case in CASES.iter().chain(PROGRAMS).chain(NEW_CASES) {
        for automatic in [false, true] {
            if *case == "derive-stall" && automatic {
                continue;
            }
            out.push(Scenario {
                name: format!("{case}-auto{automatic}"),
                case: (*case).into(),
                automatic,
                ..base.clone()
            });
        }
    }
    out
}
pub fn app() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .find(|p| p.join("apps/web-fixture/saves/app.json").is_file())
        .expect("repository root")
        .join("apps/web-fixture/saves")
}
pub fn source(s: &Scenario) -> String {
    let mut source = std::fs::read_to_string(app().join("app.contract")).unwrap();
    let mode = if s.case.starts_with("parallel") {
        "parallel"
    } else if s.case == "assignment-refused" {
        "newest"
    } else {
        &s.mode
    };
    let continuation = s.continuation && mode != "parallel";
    let count =
        if ["head-refused", "clock", "send-order", "derive-stall"].contains(&s.case.as_str()) {
            2
        } else {
            s.count
        };
    let declaration = source
        .split_once("  mutation saved0")
        .unwrap()
        .1
        .split_once("  action changeId")
        .unwrap()
        .0;
    let declaration = format!("  mutation saved0{declaration}");
    let rows: String = (0..count)
        .map(|i| {
            declaration
                .replace("saved0", &format!("saved{i}"))
                .replace("follow0", &format!("follow{i}"))
                .replace("assign0", &format!("assign{i}"))
                .replace(
                    " queue",
                    match mode {
                        "newest" => "",
                        "parallel" => " parallel",
                        _ => " queue",
                    },
                )
                .replace(
                    &format!(" then follow{i}"),
                    if continuation {
                        format!(" then follow{i}")
                    } else {
                        String::new()
                    }
                    .as_str(),
                )
                .replace(
                    "1 / 1",
                    if (s.trap || s.case == "clock") && i == 0 {
                        "1 / 0"
                    } else {
                        "1 / 1"
                    },
                )
        })
        .collect();
    let send_count = if s.case == "parallel-bound" {
        65
    } else {
        s.sends
    };
    let sends: String = (0..count)
        .flat_map(|i| {
            (0..send_count).map(move |j| {
                let between = if s.assign && i * send_count + j > 0 {
                    "    saved0 = some(Note(id=\"a\", title=\"Assigned\"))\n"
                } else {
                    ""
                };
                format!("{between}    send saved{i} = rename(currentId, title)\n")
            })
        })
        .collect();
    let status = source
        .split_once("      text `${pending(saved0)}`")
        .unwrap()
        .1;
    let status = format!("      text `${{pending(saved0)}}`{status}");
    let statuses: String = (0..count)
        .map(|i| status.replace("saved0", &format!("saved{i}")))
        .collect();
    source = source
        .replace(&declaration, &rows)
        .replace(
            "  action save\n    send saved0 = rename(currentId, title)\n",
            &format!("  action save\n{sends}"),
        )
        .replace(&status, &statuses);
    let gate = match s.case.as_str() {
        "gate-slot" => " when enabled",
        "gate-pending" => " when pending(saved0)",
        "gate-not-pending" => " when not pending(saved0)",
        _ => "",
    };
    source = source.replace(
        "notes() as shape Note[] else",
        &format!("notes(){gate} as shape Note[] else"),
    );
    if s.case == "reply-refused" {
        source=source.replace("  view", "  derive witness = match saved0 { case some(n) => n.title == \"Saved 2\" ? 1 / 0 : 1, case none => 1 }\n  view")
          .replace("      text `${landed}`", "      text `${witness}` testId=\"witness\"\n      text `${landed}`");
    }
    if s.case == "head-refused" {
        source = source
            .replace(
                "  view",
                "  derive witness = failed(saved0) ? 1 : 1 / divisor\n  view",
            )
            .replace(
                "      text `${landed}`",
                "      text `${witness}` testId=\"witness\"\n      text `${landed}`",
            );
    }
    if mode == "newest" {
        source = source.replace(
            "    send saved0 = rename(currentId, title)\n    send saved0 = rename(currentId, title)",
            "    send saved0 = rename(currentId, title)",
        );
    }
    if s.case == "arguments" {
        source=source.replace("  action pair\n    send saved0 = rename(currentId, title)\n    send saved0 = rename(currentId, title)\n    writes = writes + 1", "  action pair\n    send saved0 = rename(currentId, title)\n    send saved0 = rename(currentId, title)\n    title = \"say \\\"hi\\\"\"\n    currentId = \"a/b ?\"");
    }
    if s.case == "action-status" {
        source = source.replace(
            "  action save\n    send saved0 = rename(currentId, title)\n",
            "  action save\n    send saved0 = rename(currentId, title)\n    captured = `${failed(saved0)}`\n",
        );
    }
    if s.hide {
        source=source.replace("  action changeId", "  mutation departing as shape Note refreshes list\n  action leaveSave\n    send departing = rename(currentId, title)\n  action changeId").replace("      text captured", "      button press=leaveSave testId=\"leaveSave\"\n        text \"Save before leaving\" testId=\"leave-label\"\n      text captured");
    }
    if s.case == "send-order" {
        source = source.replace(
            "    send saved0 = rename(currentId, title)\n    send saved1 = rename(currentId, title)",
            "    send saved1 = rename(currentId, title)\n    send saved0 = rename(currentId, title)",
        );
    }
    if s.case.starts_with("equal-") {
        let value = match s.case.as_str() {
            "equal-record" => {
                "Note(id=\"a\", title=\"Assigned\") == Note(id=\"a\", title=\"Assigned\")"
            }
            "equal-list" => {
                "[Note(id=\"a\", title=\"Assigned\")] == [Note(id=\"a\", title=\"Assigned\")]"
            }
            name if name.starts_with("equal-depth-") => {
                let depth: usize = name.rsplit('-').next().unwrap().parse().unwrap();
                let value = (0..depth).fold("none".to_owned(), |v, _| format!("some({v})"));
                return source
                    .replace(
                        "  view",
                        &format!("  derive witness = [{value}] == [none]\n  view"),
                    )
                    .replace(
                        "      text `${landed}`",
                        "      text `${witness}` testId=\"witness\"\n      text `${landed}`",
                    );
            }
            _ => "saved0 == some(Note(id=\"a\", title=\"Assigned\"))",
        };
        source = source
            .replace("  view", &format!("  derive witness = {value}\n  view"))
            .replace(
                "      text `${landed}`",
                "      text `${witness}` testId=\"witness\"\n      text `${landed}`",
            );
    }
    if s.case == "derive-stall" {
        source = source.replace("  view", "  derive ready = failed(saved0) ? true : failed(saved1)\n  derive witness = ready ? 1 : 1 / divisor\n  view").replace("      text `${landed}`", "      text `${witness}` testId=\"witness\"\n      text `${landed}`");
    }
    if s.case.starts_with("composition") {
        let body = match s.case.as_str() {
            "composition-fixed" => "    title = \"fixed\"",
            "composition-arithmetic" => "    title = \"fi\" + \"xed\"\n    writes = writes + 1",
            _ => "    title = value\n    writes = writes + 1",
        };
        source = source.replace("    title = value", body);
    }
    if s.case == "removed-row" {
        source = source.replace("          text note.title testId=`row-${note.id}`", "          button press=save testId=`button-${note.id}`\n            text note.title testId=`row-${note.id}`");
    }
    source
}

#[allow(dead_code)]
pub fn refusal(s: &Scenario) -> Option<&'static str> {
    if s.case.starts_with("equal-depth-")
        && s.case.rsplit('-').next().unwrap().parse::<usize>().unwrap() >= 1
    {
        Some("`option<option<?>>` holds")
    } else if s.case.is_empty() && s.assign && s.count * s.sends > 1 {
        Some("mutation actions cannot mix sends and mutation assignments;")
    } else {
        None
    }
}
