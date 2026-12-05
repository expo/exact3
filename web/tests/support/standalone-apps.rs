use super::{drive_browser, observe_text, read_case, Case};
use exact_engine_api::host_seams::web_runtime::WebEvent as Event;
use exact_plan::{Opcode, SlotsId, Stdlib};
use serde_json::json;

const SEED: u64 = 0x6a09e667f3bcc909;
const LARGE: usize = (1 << 25) + 1;

#[derive(Clone, Copy)]
enum Door {
    Input,
    Submit,
    Press,
}

#[derive(Clone, Copy)]
enum Gesture {
    Key,
    Paste,
    Compose,
    Cancel,
    Activate,
}

impl Gesture {
    fn event(self, door: Door, word: &str) -> (Option<Event>, serde_json::Value) {
        match self {
            Self::Key => (
                Some(Event::Input(word.into())),
                json!({"kind":"edit","value":word}),
            ),
            Self::Paste => (
                Some(Event::Input("a".repeat(LARGE).into())),
                json!({"kind":"longEdit","length":LARGE}),
            ),
            Self::Compose => (Some(Event::Input("候".into())), json!({"kind":"compose"})),
            // An `input` reader hears the marked text and then what the cancel left.
            Self::Cancel => (
                None,
                json!({"kind":"cancel","edits":[word],"heard":["候",""]}),
            ),
            Self::Activate => match door {
                Door::Submit => (Some(Event::Submit), json!({"kind":"submit"})),
                Door::Press => (Some(Event::Press), json!({"kind":"press"})),
                Door::Input => unreachable!(),
            },
        }
    }
}

#[derive(Clone, Copy)]
enum Field {
    Unbound,
    Bound,
    Pair,
}

#[derive(Clone, Copy)]
enum Argument {
    None,
    Text,
    Number,
    Option,
}

struct Program<'a> {
    family: &'a str,
    initial: &'a str,
    derive: &'a str,
    action: &'a str,
    door: Door,
    argument: Argument,
    field: Field,
    gesture: Gesture,
    general: bool,
    button: bool,
}

impl Program<'_> {
    fn source(&self) -> (String, Vec<&'static str>) {
        let (params, call) = match (self.door, self.argument) {
            (_, Argument::None) => ("", ""),
            (Door::Input, Argument::Text) => ("(v: string)", ""),
            (_, Argument::Text) => ("(v: string)", "(s)"),
            (_, Argument::Number) => ("(v: number)", "(1 / n)"),
            (_, Argument::Option) => ("(v: option<number>)", "(some(1 / n))"),
        };
        let model = match self.field {
            Field::Unbound => "",
            Field::Bound | Field::Pair => "value=s ",
        };
        let (door, control) = match self.door {
            Door::Input => (
                "input",
                format!("input {model}input=run{call} aria-label=\"Run\" testId=\"run\""),
            ),
            Door::Submit => (
                "submit",
                format!("input {model}submit=run{call} aria-label=\"Run\" testId=\"run\""),
            ),
            Door::Press => (
                "press",
                format!("button press=run{call} testId=\"run\"\n        text \"Run\""),
            ),
        };
        let mut source = format!(
            "fn twice(x: string): string = x + x\ncomponent App\n{}{}  state mark = 0\n  action run{params}\n    mark = mark + 1\n{}",
            self.initial, self.derive, self.action,
        );
        if self.button {
            source.push_str("  action other\n    mark = mark + 1\n");
        }
        source.push_str(&format!(
            "  view\n    main\n      {control}\n      text s testId=\"s\"\n      text n.toString() testId=\"n\"\n      text mark.toString() testId=\"mark\"\n",
        ));
        let mut reads = vec!["s", "n", "mark"];
        if door != "press" {
            reads.push("run");
        }
        if matches!(self.field, Field::Pair) {
            source.push_str("      input value=s aria-label=\"Mirror\" testId=\"mirror\"\n");
            reads.push("mirror");
        }
        if self.button {
            source.push_str("      button press=other testId=\"other\"\n        text \"Other\"\n");
        }
        if self.general {
            source.push_str(
                "      input type=\"checkbox\" checked=(mark == 0) aria-label=\"Writer control\"\n",
            );
        }
        if self.derive.starts_with("  derive display = ") {
            source.push_str("      text display.toString() testId=\"derive\"\n");
            reads.push("derive");
        }
        (source, reads)
    }
}

const INITIAL: &str = "  state s = \"\"\n  state n = 1\n";

#[test]
#[ignore = "Chrome compares generated apps with the runner through both standalone publications."]
fn standalone_action_generated_apps_match_the_runner() {
    let root = tempfile::tempdir().unwrap();
    let mut records = Vec::new();
    let mut random = SEED;
    let mut add = |sample: Program<'_>| {
        let (source, reads) = sample.source();
        let name = format!("{}-{}-{SEED:x}", sample.family, records.len());
        random ^= random << 13;
        random ^= random >> 7;
        random ^= random << 17;
        let word = ["a", "z", "é"][(random % 3) as usize];
        let (event, mut browser_event) = sample.gesture.event(sample.door, word);
        if matches!(sample.door, Door::Input) && matches!(sample.field, Field::Unbound) {
            let native = match sample.gesture {
                Gesture::Key => json!(word),
                Gesture::Paste => observe_text(&"a".repeat(LARGE)),
                Gesture::Compose => json!("候"),
                _ => json!(""),
            };
            browser_event["native"] = native;
        }
        let mut record = read_case(
            root.path(),
            Case {
                name: &name,
                source: &source,
                control: "run",
                event,
                plan: None,
                browser_event,
                reads: &reads,
            },
        );
        if !sample.general && sample.derive == "  derive limit = floor(n)\n" {
            record["compact"] = json!(true);
        }
        if !sample.general
            && !sample.button
            && matches!(sample.door, Door::Input)
            && matches!(sample.field, Field::Bound | Field::Pair)
        {
            record["boundOnly"] = json!(true);
        }
        records.push(record);
    };
    for general in [false, true] {
        let default = Program {
            family: "arithmetic",
            initial: INITIAL,
            derive: "",
            action: "",
            door: Door::Input,
            argument: Argument::Text,
            field: Field::Unbound,
            gesture: Gesture::Key,
            general,
            button: false,
        };
        for field in [Field::Unbound, Field::Bound, Field::Pair] {
            for (gesture, button) in [
                (Gesture::Key, false),
                (Gesture::Compose, false),
                (Gesture::Cancel, false),
                (Gesture::Cancel, true),
            ] {
                add(Program {
                    family: "field",
                    action: "    s = v\n",
                    field,
                    gesture,
                    button,
                    ..default
                });
            }
            add(Program {
                family: "finite-store",
                action: "    s = v\n    n = 1 / (n - n)\n",
                field,
                ..default
            });
        }
        for action in [
            "    n = (v + v).length\n",
            "    n = [v + v].length\n",
            "    let joined = twice(v)\n    n = joined.length\n",
        ] {
            add(Program {
                family: "extent",
                action,
                gesture: Gesture::Paste,
                ..default
            });
        }
        for (action, initial) in [
            (
                "    s = s == \" a \" ? twice(s.trim()) + \"!\" : \"\"\n",
                "  state s = \" a \"\n  state n = 1\n",
            ),
            ("    s = twice(s.trim())\n", INITIAL),
        ] {
            add(Program {
                family: "local",
                initial,
                action,
                door: Door::Submit,
                argument: Argument::None,
                gesture: Gesture::Activate,
                ..default
            });
        }
        for (derive, action) in [
            (
                "  derive limit = range(1 / n)\n",
                "    n = n == 1 ? 0 : 1\n",
            ),
            (
                "  derive limit = range(n).length\n",
                "    n = n == 1 ? -1 : 1\n",
            ),
            ("  derive limit = floor(n)\n", "    n = n == 1 ? 0 : 1\n"),
            ("  derive display = 1 / n\n", "    n = n == 1 ? 0 : 1\n"),
        ] {
            add(Program {
                family: "derive",
                derive,
                action,
                door: Door::Submit,
                argument: Argument::None,
                gesture: Gesture::Activate,
                ..default
            });
        }
        for door in [Door::Press, Door::Submit] {
            for (argument, action) in [
                (Argument::Text, "    s = v.trim()\n"),
                (Argument::Number, "    s = v.toString()\n"),
                (Argument::Option, "    s = (v == some(1)).toString()\n"),
            ] {
                for initial in [INITIAL, "  state s = \"\"\n  state n = 0\n"] {
                    add(Program {
                        family: "argument",
                        argument,
                        action,
                        initial,
                        door,
                        gesture: Gesture::Activate,
                        ..default
                    });
                }
            }
        }
    }
    for (index, (display, child_action, authored, zero, shared, general)) in [
        (false, true, false, false, false, false),
        (false, true, true, false, false, false),
        (true, false, false, true, false, false),
        (false, true, false, true, true, false),
        (true, true, true, false, false, false),
        (true, false, false, true, false, true),
        (false, true, false, true, true, true),
    ]
    .into_iter()
    .enumerate()
    {
        let initial = if zero { 1 } else { 0 };
        let derive = if shared {
            "  derive limit = 1 / d\n"
        } else {
            ""
        };
        let child = if child_action {
            let (arg, value) = if authored {
                ("(x: number)", "x")
            } else {
                ("", "p")
            };
            let bind = if authored { "(p)" } else { "" };
            format!(
                "  state out = \"\"\n  action run{arg}\n    out = {value}.toString()\n  view\n    column\n      input submit=run{bind} aria-label=\"Run\" testId=\"run\"\n      text out testId=\"out\"\n",
            )
        } else {
            "  view\n    column\n      text \"Child\" testId=\"out\"\n".to_string()
        };
        let selector = if general {
            "      input type=\"checkbox\" checked=(d == 1) aria-label=\"Writer control\"\n"
        } else {
            ""
        };
        let mut source = format!(
            "component App\n  state d = {initial}\n{derive}  action zero\n    d = d == 1 ? 0 : 1\n  view\n    main\n      input submit=zero aria-label=\"Zero\" testId=\"zero\"\n      text d.toString() testId=\"d\"\n{selector}      Child(p=1 / d)\ncomponent Child\n  props\n    p: number\n{child}",
        );
        let mut reads = vec!["zero", "d", "out"];
        if child_action {
            reads.push("run");
        }
        if display {
            source.push_str("      text p.toString() testId=\"capture\"\n");
            reads.push("capture");
        }
        let name = format!("capture-{index}-{SEED:x}");
        records.push(read_case(
            root.path(),
            Case {
                name: &name,
                source: &source,
                control: if zero { "zero" } else { "run" },
                event: Some(Event::Submit),
                plan: None,
                browser_event: json!({"kind":"submit"}),
                reads: &reads,
            },
        ));
    }
    // Contract refuses the authored read after assignment. The same plan form
    // can arrive from the bytecode interface, where the runner reads a snapshot.
    let source = "component App\n  state s = \"\"\n  state n = 0\n  action run(v: string)\n    s = v\n    n = (v + v).length\n  view\n    main\n      input input=run aria-label=\"Run\" testId=\"run\"\n      text s testId=\"s\"\n      text n.toString() testId=\"n\"\n";
    let authored = source.replace("(v + v)", "(s + s)");
    assert_eq!(
        contract::compile(&authored).unwrap_err().id,
        "analyze-read-after-assign"
    );
    records.push(read_case(
        root.path(),
        Case {
            name: "concat-after-write-plan",
            source,
            control: "run",
            event: Some(Event::Input("a".into())),
            plan: Some(|_| {
                let mut code = exact_plan::asm::Asm::new();
                code.load_param(0)
                    .store_slot(SlotsId(0))
                    .load_slot(SlotsId(0))
                    .load_slot(SlotsId(0))
                    .simple(Opcode::Concat)
                    .call(Stdlib::Length)
                    .store_slot(SlotsId(1));
                code
            }),
            browser_event: json!({"kind":"edit","value":"a","native":"a"}),
            reads: &["run", "s", "n"],
        },
    ));
    let mut readers = reader_cases(root.path());
    readers.extend(refusal_order_cases(root.path()));
    let count = |mode: usize, name: &str| {
        records
            .iter()
            .chain(&readers)
            .filter(|record| record["publications"][mode]["writer"] == name)
            .count()
    };
    let small = count(0, "small");
    let general = count(0, "general");
    let development = count(1, "general");
    println!(
        "generated app seed {SEED:#018x}, {} apps, release {small} small and {general} general, development {development} general",
        records.len() + readers.len(),
    );
    assert!(
        records.len() + readers.len() >= 64 && small >= 20 && general >= 30 && development >= 64
    );
    let mut seed = records[0].clone();
    seed["name"] = json!("missing-input-seed");
    seed["dropInput"] = json!(true);
    seed["publications"].as_array_mut().unwrap().truncate(1);
    let mut startup = seed.clone();
    let html = &mut startup["publications"][0]["html"];
    let anchor = "const r=document.currentScript.parentElement;";
    *html = json!(crate::events::replace_once(
        html.as_str().unwrap(),
        anchor,
        &format!("{anchor}throw Error('SeededStartup');")
    )
    .unwrap());
    let allowances = include_str!("standalone-app-differences.txt")
        .lines()
        .filter(|line| line.starts_with("missing-input-seed "))
        .collect::<Vec<_>>();
    let refused = super::browser_command(
        root.path(),
        &json!({"records":[startup],"awaited":allowances}),
    )
    .output()
    .unwrap();
    assert!(!refused.status.success());
    let reason = String::from_utf8(refused.stderr).unwrap();
    assert!(
        reason.contains("Unexpected: missing-input-seed release startup"),
        "{reason}"
    );
    assert!(reason.contains("SeededStartup"), "{reason}");
    assert!(!reason.contains("Stale expected difference"), "{reason}");
    println!("The missing-input seed cannot excuse an unexpected startup error.");
    records.push(seed);
    let awaited: Vec<_> = include_str!("standalone-app-differences.txt")
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let (name, key) = line.split_once(' ').unwrap();
            if name.ends_with("-seed")
                || !name
                    .rsplit_once('-')
                    .is_some_and(|(_, suffix)| suffix.parse::<usize>().is_ok())
            {
                line.to_owned()
            } else {
                format!("{name}-{SEED:x} {key}")
            }
        })
        .collect();
    for (case, name, anchor, replacement, live) in [
        (
            "extent-16",
            "unchecked-concat-seed",
            "if(!$fits(a,b,limit))throw Error('StringTooLong');",
            "",
            json!(["", "1", "1", observe_text(&"a".repeat(LARGE))]),
        ),
        (
            "capture-1",
            "unchecked-argument-seed",
            "if(typeof value==='number'&&!Number.isFinite(value))",
            "if(name!=='x'&&typeof value==='number'&&!Number.isFinite(value))",
            json!(["", "0", "Infinity", ""]),
        ),
        (
            "derive-21",
            "unchecked-range-seed",
            "validateRanges();prepared=view()",
            "prepared=view()",
            json!(["", "-1", "1", ""]),
        ),
        (
            "discarded-join",
            "unchecked-join-seed",
            "function $checkedJoin(items,sep,limit){",
            "function $checkedJoin(items,sep,limit){limit=Infinity;",
            json!(["2"]),
        ),
        (
            "discarded-list",
            "unchecked-list-seed",
            "function $checkedList(value,maxBytes,maxNodes,maxDepth){",
            "function $checkedList(value,maxBytes,maxNodes,maxDepth){maxBytes=Infinity;",
            json!(["2"]),
        ),
        (
            "discarded-replacement",
            "unchecked-replacement-seed",
            "const $checkedText=(v,limit)=>{",
            "const $checkedText=(v,limit)=>{limit=Infinity;",
            json!(["2"]),
        ),
        (
            "derived-extent",
            "unchecked-derive-seed",
            "}d0();",
            "}",
            json!(vec![observe_text(&"a".repeat(LARGE)); 2]),
        ),
        (
            "deferred-store-check",
            "early-store-check-seed",
            "const $stores=[];",
            "const $stores=[];if(p0.length>1)finite(Infinity,'n');",
            json!(["1"]),
        ),
    ] {
        let original = format!("{case}-{SEED:x}");
        let mut seed = records
            .iter()
            .chain(&readers)
            .find(|r| r["name"] == original || r["name"] == case)
            .unwrap()
            .clone();
        seed["name"] = json!(name);
        seed["seedLive"] = live;
        seed["publications"].as_array_mut().unwrap().truncate(1);
        let html = &mut seed["publications"][0]["html"];
        *html = json!(
            crate::events::replace_once(html.as_str().unwrap(), anchor, replacement,).unwrap()
        );
        if name == "unchecked-derive-seed" {
            let allowances: Vec<_> = awaited
                .iter()
                .filter(|line| line.starts_with(name))
                .collect();
            for (unit, length) in [(&*format!("<{LARGE} characters>"), 1), ("b", LARGE)] {
                let mut changed = seed.clone();
                changed["seedText"] = json!({"unit":unit,"length":length});
                let result = super::browser_command(
                    root.path(),
                    &json!({"records":[changed],"awaited":allowances}),
                )
                .output()
                .unwrap();
                let reason = String::from_utf8(result.stderr).unwrap();
                assert!(
                    !result.status.success(),
                    "a different field value matched the pasted text: {reason}"
                );
                for id in ["run", "out"] {
                    assert!(
                        reason.contains(&format!("Unexpected: {name} release seed [\"{id}\"")),
                        "{reason}"
                    );
                }
            }
        }
        if name == "unchecked-derive-seed" {
            println!("The paste comparison distinguishes both the literal summary and an equal-length replacement.");
        }
        records.push(seed);
    }
    let mut batches = [Vec::new(), Vec::new()];
    for (i, record) in readers.into_iter().chain(records).enumerate() {
        batches[i % batches.len()].push(record);
    }
    let case_name = |line: &str| line.split_once(' ').unwrap().0.to_owned();
    for line in &awaited {
        let name = case_name(line);
        assert!(
            batches
                .iter()
                .flatten()
                .any(|record| record["name"] == name),
            "stale expected difference {line}"
        );
    }
    let run = |records: Vec<serde_json::Value>| {
        let allowances = awaited
            .iter()
            .filter(|line| {
                let name = case_name(line);
                records.iter().any(|record| record["name"] == name)
            })
            .collect::<Vec<_>>();
        let scratch = tempfile::tempdir().unwrap();
        drive_browser(
            scratch.path(),
            &json!({"records":records,"awaited":allowances}),
        );
    };
    let started = std::time::Instant::now();
    let [first, second] = batches;
    std::thread::scope(|workers| {
        let left = workers.spawn(|| run(first));
        run(second);
        left.join().unwrap();
    });
    let elapsed = started.elapsed();
    println!("The complete app comparison took {elapsed:.2?}.");
    assert!(elapsed <= std::time::Duration::from_secs(300));
}

fn refusal_order_cases(root: &std::path::Path) -> Vec<serde_json::Value> {
    let mut records = Vec::new();
    let derives = "  state n = 0\n  derive first = range(-n).length + second\n  derive second = range(n).length\n";
    for (name, declarations, assignment, output, retained) in [
        (
            "route-encoding-order",
            "  state out = \"\"\n",
            "out = encodeRouteSegment(out) + range(out.length - 1).length.toString()",
            "out",
            0,
        ),
        (
            "unread-derive-order",
            derives,
            "n = 65537",
            "n.toString()",
            0,
        ),
        (
            "unread-derive-order-with-checked-action",
            derives,
            "n = 65537 + range(n).length",
            "n.toString()",
            8,
        ),
        (
            "unread-derive-order-with-retained-rows",
            derives,
            "n = 65537 + range(n).length",
            "n.toString()",
            64,
        ),
    ] {
        let initial = if name == "route-encoding-order" {
            "out == \"\""
        } else {
            "n == 0"
        };
        let rows = "      text \"Retained\" testId=\"retained\"\n".repeat(retained);
        let source = format!(
            r#"routes nav
  home "/" render=build

component App
{declarations}  action run
    {assignment}
  view
    main
      head title=({initial} ? "Before" : "After")
      input value="draft" submit=run aria-label="Run" aria-invalid=({initial}) testId="run"
      text {output} testId="out"
      text top(nav).url
{rows}"#
        );
        let selection = json!([1, 3, "backward"]);
        let mut record = read_case(
            root,
            Case {
                name,
                source: &source,
                control: "run",
                event: Some(Event::Submit),
                plan: None,
                browser_event: json!({"kind":"submit","selection":selection,"settledSelection":selection,"checkPresentation":true}),
                reads: &["out"],
            },
        );
        if retained > 0 {
            record["deriveWork"] = json!({"retained":retained,"counts":[1,0]});
        }
        records.push(record);
    }
    for (name, initial, selection, marked, left) in [
        ("timer-composition-cancellation", "A", [1, 1], "A候", "A"),
        ("timer-selection-cancellation", "ABCD", [1, 3], "A候D", "AD"),
    ] {
        let source = format!(
            r#"component App
  state s = "{initial}"
  action edit(v: string)
    s = v
  action tick
    s = "B"
  task once mount
    after(1000, tick)
  view
    main
      head title="Composition"
      input value=s input=edit aria-label="Run" aria-invalid=false testId="run"
      text s testId="out"
"#
        );
        records.push(read_case(root, Case {
            name,
            source: &source,
            control: "run",
            event: None,
            plan: None,
            browser_event: json!({"kind":"cancel","selection":selection,"marked":marked,"heard":[marked,left],"timer":1000,"timerShows":"B",
            "settledSelection":[1,1,"forward"],"checkPresentation":true}),
            reads: &["run", "out"],
        }));
    }
    for record in &records {
        for publication in record["publications"].as_array().unwrap() {
            assert_eq!(
                publication["writer"], "general",
                "{}: {}",
                record["name"], publication["refusal"]
            );
        }
    }
    records
}

#[test]
#[ignore = "Chrome drives the two publication profiles and an open native composition."]
fn standalone_action_reader_refusal_order() {
    let root = tempfile::tempdir().unwrap();
    let records = refusal_order_cases(root.path());
    super::compare_records(root.path(), &records);
    for (name, anchor, replacement, refusal) in [
        (
            "unread-derive-order-with-checked-action",
            "derived(0,k,[s0],",
            "derived(0,k,[d1('')],",
            r#"turn ["refusals",[{"name":"first","reason":"RangeCount"}],[{"name":"second","reason":"IterationLimit"}]]"#,
        ),
        // A reader that is deaf while composing misses the marked text and what the cancel
        // left, so the timer's postponed write lands instead.
        (
            "timer-composition-cancellation",
            "if(n.composing)n._heard=p.value;",
            "if(n.composing)return;",
            r#"turn ["out","A","B"]"#,
        ),
        (
            "timer-selection-cancellation",
            "if(n.composing)n._heard=p.value;",
            "if(n.composing)return;",
            r#"turn ["out","AD","B"]"#,
        ),
    ] {
        let mut seed = records.iter().find(|r| r["name"] == name).unwrap().clone();
        for publication in seed["publications"].as_array_mut().unwrap() {
            publication["html"] = json!(crate::events::replace_once(
                publication["html"].as_str().unwrap(),
                anchor,
                replacement,
            )
            .unwrap());
        }
        let result = super::browser_command(root.path(), &json!([seed]))
            .output()
            .unwrap();
        let reason = String::from_utf8(result.stderr).unwrap();
        assert!(!result.status.success(), "{name} seed passed");
        for profile in ["release", "development"] {
            assert!(
                reason.contains(&format!("Unexpected: {name} {profile} {refusal}")),
                "{reason}"
            );
        }
        if name.starts_with("unread") {
            assert!(
                reason.contains(r#"derive-work counts ["counts",[1,0],[0,1]]"#),
                "{reason}"
            );
        }
    }
}

fn reader_cases(root: &std::path::Path) -> Vec<serde_json::Value> {
    use super::press;
    use exact_plan::asm::Asm;

    let bound = ["run", "out"];
    let edit = |name, source, value: &str| Case {
        name,
        source,
        control: "run",
        event: Some(Event::Input(value.into())),
        plan: None,
        browser_event: json!({"kind":"edit","value":value}),
        reads: &bound,
    };
    fn submit<'a>(name: &'a str, source: &'a str) -> Case<'a> {
        Case {
            name,
            source,
            control: "run",
            event: Some(Event::Submit),
            plan: None,
            browser_event: json!({"kind":"submit"}),
            reads: &["out"],
        }
    }
    let mut records = Vec::new();
    let extent = r#"component App
  state n = 0
  action run(v: string)
    let doubled = v + v
    n = 1
  view
    main
      input input=run aria-label="Run" testId="run"
      text n.toString() testId="out"
"#;
    for (name, extra) in [("utf8-at-ceiling", 0), ("utf8-over-ceiling", 1)] {
        let unit = "é";
        let length = exact_plan::strings::MAX_STRING / (2 * unit.len()) + extra;
        records.push(read_case(
            root,
            Case {
                name,
                source: extent,
                control: "run",
                plan: None,
                event: Some(Event::Input(unit.repeat(length).into())),
                browser_event: json!({"kind":"longEdit","length":length,"unit":unit}),
                reads: &["out"],
            },
        ));
    }
    let mut compact = read_case(
        root,
        edit(
            "staged-derive",
            r#"component App
  state s = ""
  derive suffix = s + "?"
  action run(v: string)
    s = (v + "!") == "a!" ? suffix : ""
  view
    main
      input value=s input=run aria-label="Run" testId="run"
      text s testId="out"
"#,
            "a",
        ),
    );
    compact["compact"] = json!(true);
    records.push(compact);
    records.push(read_case(
        root,
        Case {
            plan: Some(|builder| {
                let mut body = Asm::new();
                let no = body.label();
                let end = body.label();
                body.bool(true)
                    .jump_if_false(no)
                    .str(builder.str("a"))
                    .str(builder.str("!"))
                    .simple(Opcode::Concat)
                    .bind_local()
                    .jump(end)
                    .place(no)
                    .str(builder.str("?"))
                    .bind_local()
                    .place(end)
                    .load_local(0)
                    .drop_local()
                    .store_slot(SlotsId(0));
                body
            }),
            ..press(
                "arm-local",
                r#"component App
  state out = ""
  action run
    out = "?"
  view
    button press=run testId="run"
      text out testId="out"
"#,
                &["out"],
            )
        },
    ));
    records.push(read_case(
        root,
        Case {
            name: "discarded-conditional",
            source: r#"component App
  state done = false
  action run(v: string)
    done = true
    let unused = v == "" ? "" : v + v
  action toggle(v: bool)
    done = v
  view
    main
      input input=run aria-label="Run" testId="run"
      input type="checkbox" checked=done change=toggle aria-label="Done" testId="check"
      text done.toString() testId="out"
"#,
            control: "run",
            event: Some(Event::Input("a".repeat(LARGE).into())),
            plan: None,
            browser_event: json!({"kind":"longEdit","length":LARGE,"checkbox":"check"}),
            reads: &["out"],
        },
    ));
    records.push(read_case(
        root,
        submit(
            "argument-order",
            r#"component App
  state n = 0
  action run(x: number, y: number)
    n = x + y
  view
    main
      input submit=run(1 / n, range(n - 1).length) aria-label="Run" testId="run"
      text n.toString() testId="out"
      input type="checkbox" checked=(n == 0) aria-label="Writer control"
"#,
        ),
    ));
    for (name, expression) in [
        ("discarded-join", r#"[v, ""].join(v)"#),
        ("discarded-list-before-join", r#"[v, v].join("")"#),
        ("discarded-list", "[v, v]"),
        ("discarded-replacement", r#"v.replaceAll("a", "aa")"#),
        ("discarded-template", "`${v}${v}`"),
        ("deferred-store-check", "v + v"),
    ] {
        let store = if name == "deferred-store-check" {
            "    n = 1 / (v == \"a\" ? 1 : 0)"
        } else {
            "    n = 2"
        };
        let source = format!(
            r#"component App
  state n = 1
  action run(v: string)
{store}
    let discarded = {expression}
  view
    main
      input input=run aria-label="Run" testId="run"
      text n.toString() testId="out"
      input type="checkbox" checked=(n == 1) aria-label="Writer control"
"#
        );
        records.push(read_case(
            root,
            Case {
                name,
                source: &source,
                control: "run",
                event: Some(Event::Input("a".repeat(LARGE).into())),
                plan: None,
                browser_event: json!({"kind":"longEdit","length":LARGE}),
                reads: &["out"],
            },
        ));
    }
    records.push(read_case(
        root,
        Case {
            name: "derived-extent",
            source: r#"component App
  state s = ""
  derive doubled = s + s
  action run(v: string)
    s = v
  view
    main
      input value=s input=run aria-label="Run" testId="run"
      text s testId="out"
"#,
            control: "run",
            event: Some(Event::Input("a".repeat(LARGE).into())),
            plan: None,
            browser_event: json!({"kind":"longEdit","length":LARGE}),
            reads: &["run", "out"],
        },
    ));
    let cancellation = r#"component App
  state s = "ABCD"
  action edit(v: string)
    s = v
  view
    main
      input value=s input=edit change=edit aria-label="Run" testId="run"
      text s testId="out"
"#;
    records.push(read_case(root, Case {
        browser_event: json!({"kind":"cancel","selection":[1,3],"marked":"A候D","edits":["again"]}),
        ..edit("selected-cancellation", cancellation, "AD")
    }));
    let single = cancellation.replace("input=edit change=edit", "input=edit");
    records.push(read_case(root, Case {
        browser_event: json!({"kind":"cancel","selection":[1,3],"marked":"A候D","edits":["again"]}),
        ..edit("selected-cancellation-single", &single, "AD")
    }));
    for (name, value, gesture) in [
        ("literal-model", "\"A\"", true),
        ("handlerless-model", "s", false),
    ] {
        let buttons = if gesture {
            "      button \"Run\" press=bump testId=\"run\"
"
        } else {
            ""
        };
        let id = if gesture { "model" } else { "run" };
        let source = format!(
            "component App
  state s = \"hi\"
  state n = 0
  action bump
    n = n + 1
  view
    main
      input value={value} aria-label=\"Name\" testId=\"{id}\"
{buttons}      text n.toString() testId=\"out\"
"
        );
        let mut record = read_case(
            root,
            if gesture {
                press(name, &source, &["model", "out"])
            } else {
                Case {
                    name,
                    source: &source,
                    control: "run",
                    event: None,
                    plan: None,
                    browser_event: json!({"kind":"cancel","selection":[2,2],"marked":"hi候"}),
                    reads: &["run", "out"],
                }
            },
        );
        record["boundOnly"] = json!(true);
        records.push(record);
    }
    for (name, derives) in [
        (
            "range-first",
            "  derive count = range(n).length
  derive ratio = 1 / (n + 1)
",
        ),
        (
            "numeric-first",
            "  derive ratio = 1 / (n + 1)
  derive count = range(n).length
",
        ),
    ] {
        let source = format!(
            "component App
  state n = 1
{derives}  action run
    n = -1
  view
    main
      input submit=run aria-label=\"Run\" testId=\"run\"
      text n.toString() testId=\"out\"
      input type=\"checkbox\" checked=(n == 1) aria-label=\"Writer control\"
"
        );
        records.push(read_case(root, submit(name, &source)));
    }
    for (name, writes) in [
        ("boot-unread-range", ""),
        (
            "boot-unread-writable-range",
            "  action setN
    n = 1
",
        ),
    ] {
        let button = if writes.is_empty() {
            ""
        } else {
            "      button \"Set\" press=setN
"
        };
        let source = format!(
            "component App
  state n = -1
  state mark = 0
  derive rows = range(n)
  derive shown = mark + 1
  action run
    mark = mark + 1
{writes}  view
    main
      button \"Run\" press=run testId=\"run\"
      text shown.toString() testId=\"out\"
{button}"
        );
        let mut case = press(name, &source, &["out"]);
        case.browser_event["directBoot"] = json!(true);
        case.browser_event["extraBootButton"] = json!(!writes.is_empty());
        records.push(super::read_case_with(root, case, |plan| {
            let mut builder = exact_plan::builder::PlanBuilder::from_plan(plan);
            let mut init = Asm::new();
            init.number(-1.0);
            let init = builder.code(init);
            builder.set_slot_init(SlotsId(0), init);
            builder.finish().unwrap()
        }));
        if writes.is_empty() {
            let safe = source.replacen("state n = -1", "state n = 1", 1);
            records.push(read_case(root, press("unrelated-write", &safe, &["out"])));
        }
    }
    records.push(read_case(
        root,
        Case {
            plan: Some(|builder| {
                let mut body = Asm::new();
                body.str(builder.str("a"))
                    .store_slot(SlotsId(0))
                    .str(builder.str("b"))
                    .store_slot(SlotsId(0));
                body
            }),
            ..press(
                "duplicate-write",
                r#"component App
  state out = ""
  action run
    out = "?"
  view
    main
      button "Run" press=run testId="run"
      text out testId="out"
"#,
                &["out"],
            )
        },
    ));
    records.push(read_case(
        root,
        Case {
            plan: Some(|builder| {
                let mut body = Asm::new();
                body.simple(Opcode::None)
                    .simple(Opcode::Unwrap)
                    .simple(Opcode::Pop)
                    .str(builder.str("changed"))
                    .store_slot(SlotsId(0));
                body
            }),
            ..press(
                "discarded-unwrap",
                r#"component App
  state out = ""
  action run
    out = "changed"
  view
    main
      button "Run" press=run testId="run"
      text out testId="out"
      input type="checkbox" checked=(out != "") aria-label="Writer control"
"#,
                &["out"],
            )
        },
    ));
    for (name, entry) in [
        ("two-hop-capture", "      Bridge(p=1 / n)"),
        (
            "row-capture",
            "      for i in [0] key=i
        Bridge(p=1 / (n + i))",
        ),
    ] {
        let source = format!(
            r#"component App
  state n = 0
  view
    main
{entry}
component Bridge
  props
    p: number
  view
    Child(p=p)
component Child
  props
    p: number
  state out = ""
  action run
    out = p.toString()
  view
    column
      input submit=run aria-label="Run" testId="run"
      text out testId="out"
"#
        );
        let mut case = submit(name, &source);
        if name == "row-capture" {
            case.browser_event["localRead"] = json!("out");
        }
        records.push(read_case(root, case));
    }
    records
}

#[test]
#[ignore = "Chrome counts range validation over the writes that reached the turn."]
fn standalone_action_range_validation_follows_written_slots() {
    use std::fmt::Write;

    let root = tempfile::tempdir().unwrap();
    let mut records = Vec::new();
    for retained in [8, 64] {
        let mut source = String::from("component App\n");
        for n in 0..retained {
            writeln!(
                source,
                "  state n{n} = 1\n  derive limit{n} = range(n{n}).length"
            )
            .unwrap();
        }
        source.push_str("  action run\n    n1 = n1 == 1 ? 2 : -1\n    n0 = n0 == 1 ? 2 : -1\n    n1 = 3\n  action changeOthers\n");
        for n in 1..retained {
            writeln!(source, "    n{n} = n{n} == 1 ? -1 : 1").unwrap();
        }
        source.push_str(
            "  view\n    main\n      button \"Run\" press=run testId=\"run\"\n      button \"Other\" press=changeOthers\n      text n0.toString() testId=\"out\"\n",
        );
        for (suffix, control) in [
            ("", ""),
            (
                "-control",
                "      input type=\"checkbox\" checked=(n0 == 1) aria-label=\"Extra\"\n",
            ),
        ] {
            let page = source.clone() + control;
            let mut record = read_case(
                root.path(),
                super::press(&format!("ranges-{retained}{suffix}"), &page, &["out"]),
            );
            record["rangeWork"] = json!({ "edges": 2, "checks": 2, "order": 1 });
            if retained == 64 && suffix.is_empty() {
                let mut seed = record.clone();
                seed["name"] = json!("repeat-range-validation");
                let publication = &mut seed["publications"][1]["html"];
                let anchor = "validateRanges();prepared=view()";
                *publication = json!(crate::events::replace_once(
                    publication.as_str().unwrap(),
                    anchor,
                    "validateRanges();validateRanges();prepared=view()",
                )
                .unwrap());
                records.push(seed);
            }
            records.push(record);
        }
    }
    let source = format!(
        "component App\n  state n = 1\n  derive limit = range(n).length\n  action run\n    n = n == 1 ? {} : 1\n  view\n    main\n      button \"Run\" press=run testId=\"run\"\n      text n.toString() testId=\"out\"\n",
        u64::from(exact_engine_api::host_seams::vm::MAX_LIST_STEPS) + 1
    );
    records.push(read_case(
        root.path(),
        super::press("range-over-budget", &source, &["out"]),
    ));
    drive_browser(
        root.path(),
        &json!({
            "records": records, "awaited": [
                r#"repeat-range-validation development range-work ["work",{"checks":2,"edges":2,"order":1},{"checks":4,"edges":4,"order":2}]"#
            ]
        }),
    );
}

#[test]
#[ignore = "Chrome compares refusal on both routed publications with the runner."]
fn standalone_action_checks_routed_arguments_and_values() {
    let root = tempfile::tempdir().unwrap();
    let argument = read_case(
        root.path(),
        Case {
            name: "routed-argument",
            source: r#"routes nav
  home "/" render=build
  away "/away" render=build
component App
  state n = 0
  action run(x: number, y: number)
    n = 1
  action follow(url: string)
    nav = go(nav, url)
  view
    main navigationKey=`${top(nav).id}` navigate=follow
      if top(nav).name == "home"
        input submit=run(1 / n, 2) aria-label="Run" testId="run"
      text n.toString() testId="out"
      link href="/away"
        text "Away"
"#,
            control: "run",
            event: Some(Event::Submit),
            plan: None,
            browser_event: json!({"kind":"submit"}),
            reads: &["out"],
        },
    );
    let source = r#"routes nav
  home "/" render=build
  away "/away" render=build
component App
  state s = ""
  action run(v: string)
    s = v + v
  action follow(url: string)
    nav = go(nav, url)
  view
    main navigationKey=`${top(nav).id}` navigate=follow
      if top(nav).name == "home"
        input value=s input=run aria-label="Run" testId="run"
      text s.length.toString() testId="out"
      link href="/away"
        text "Away"
"#;
    let value = read_case(
        root.path(),
        Case {
            name: "routed-concat",
            source,
            control: "run",
            event: Some(Event::Input("a".repeat(LARGE).into())),
            plan: None,
            browser_event: json!({"kind":"longEdit","length":LARGE}),
            reads: &["out"],
        },
    );
    let cancellation = source
        .replace("state s = \"\"", "state s = \"ABCD\"")
        .replace("text s.length.toString()", "text s");
    let selection = read_case(
        root.path(),
        Case {
            name: "routed-cancellation",
            source: &cancellation,
            control: "run",
            event: Some(Event::Input("AD".into())),
            plan: None,
            browser_event: json!({"kind":"cancel","selection":[1,3],"marked":"A候D"}),
            reads: &["run", "out"],
        },
    );
    drive_browser(
        root.path(),
        &json!({"records":[argument,value,selection],"awaited":[]}),
    );
}

#[test]
#[ignore = "Chrome counts the checked operations at their authored bytecode positions."]
fn standalone_action_counts_materialized_values() {
    let root = tempfile::tempdir().unwrap();
    let mut records = Vec::new();
    for retained in [8, 64] {
        let siblings = "      text \"Retained\"\n".repeat(retained);
        let source = format!(
            r#"component App
  state n = 0
  action run(v: string)
    let joined = [v + v, ""].join(v)
    let expanded = v.replaceAll("a", "aa")
    n = joined.length + expanded.length
  view
    main
      input input=run aria-label="Run" testId="run"
      input type="checkbox" checked=(n == 0) aria-label="Writer control"
      text n.toString() testId="out"
{siblings}
"#
        );
        let mut record = read_case(
            root.path(),
            Case {
                name: &format!("value-checks-{retained}"),
                source: &source,
                control: "run",
                event: Some(Event::Input("a".repeat(retained).into())),
                plan: None,
                browser_event: json!({"kind":"edit","value":"a".repeat(retained)}),
                reads: &["out"],
            },
        );
        let actual = record.clone();
        record["name"] = json!(format!("value-checks-{retained}-instrumented"));
        assert!(
            record["publications"][1]["html"].is_string(),
            "{}",
            record["publications"][1]["refusal"]
        );
        let html = &mut record["publications"][1]["html"];
        let mut instrumented = html.as_str().unwrap().to_owned();
        let concat = "const $concat=(a,b,limit)=>{";
        for (kind, anchor) in [
            ("concat", concat),
            ("replacement", "const $checkedText=(v,limit)=>{"),
            (
                "list",
                "function $checkedList(value,maxBytes,maxNodes,maxDepth){",
            ),
            ("join", "function $checkedJoin(items,sep,limit){"),
        ] {
            instrumented = crate::events::replace_once(
                &instrumented,
                anchor,
                &format!("{anchor}window.valueChecks.{kind}++;"),
            )
            .unwrap();
        }
        *html = json!(instrumented);
        record["valueWork"] = json!({"concat":1,"list":1,"join":1,"replacement":1});
        if retained == 64 {
            let mut seed = record.clone();
            seed["name"] = json!("repeat-concat-seed");
            let html = &mut seed["publications"][1]["html"];
            *html = json!(crate::events::replace_once(
                html.as_str().unwrap(),
                concat,
                "const $concat=(a,b,limit)=>{$concatOnce(a,b,limit);return $concatOnce(a,b,limit)};const $concatOnce=(a,b,limit)=>{",
            ).unwrap());
            records.push(seed);
        }
        records.push(actual);
        records.push(record);
    }
    drive_browser(
        root.path(),
        &json!({
            "records": records, "awaited": [
                r#"repeat-concat-seed development value-work ["checks",{"concat":1,"join":1,"list":1,"replacement":1},{"concat":2,"join":1,"list":1,"replacement":1}]"#
            ]
        }),
    );
}
