use contract_difftest::{
    self as diff, gen, leanrun,
    script::{Case, Scripted},
};
use exact_plan::Plan;
use std::{collections::BTreeMap, fmt::Write, path::Path};

fn fixture(name: &str, source: &str) -> Case {
    Case {
        seed: None,
        name: name.into(),
        source: source.into(),
        events: vec![],
        path: None,
        stored: false,
        prerendered: false,
        launch: Default::default(),
    }
}

const CHANGE: &str = r#"type Label = {
  name: string,
}

component App:
  state model = Label(name="live")
  state label = "cold"
  action change(value: string):
    label = model.name == "live" ? model.name + value : "other"
  view:
    text label testId="label"
"#;

#[path = "fixtures/corpus.rs"]
mod corpus;
#[path = "fixtures/operators.rs"]
mod operators;
#[path = "../../core-plan/tests/fixtures/row_slots.rs"]
mod row_slots;

#[allow(dead_code)]
pub fn oracle_programs() -> (tempfile::TempDir, Vec<(String, Case)>) {
    let project = tempfile::tempdir().unwrap();
    corpus::install(project.path());
    let mut cases: Vec<_> = programs(project.path())
        .into_iter()
        .map(|(f, s)| (f, s.case))
        .collect();
    for (name, source, _) in TURNS {
        let mut case = fixture(name, source);
        case.events = vec![diff::script::Event::Type(
            if name.contains("row") { "row" } else { "seg" }.into(),
            String::new(),
        )];
        cases.push(("turns".into(), case));
    }
    (project, cases)
}

fn programs(root: &Path) -> Vec<(String, Scripted)> {
    let mut programs = corpus::cases(root);
    programs.extend((0..32).map(|seed| {
        let case = gen::case(seed, &gen::Size::default());
        ("generated".into(), scripted(case))
    }));
    for (name, source) in [
        ("hello", include_str!("../../../apps/hello/app.contract")),
        (
            "string-slot",
            "component App\n  state label = \"hi\"\n  view\n    text label\n",
        ),
        (
            "number-slot",
            "component App\n  state amount = 2.5\n  view\n    text \"number\"\n",
        ),
        (
            "bool-slot",
            "component App\n  state visible = true\n  view\n    text \"visible\"\n",
        ),
    ] {
        programs.push(("controls".into(), scripted(fixture(name, source))));
    }
    programs.extend(
        departures()
            .into_iter()
            .map(|c| ("departures".into(), scripted(c))),
    );
    programs.push((
        "expression".into(),
        scripted(fixture("change-label", CHANGE)),
    ));
    for (name, source) in [
        (
            "each",
            include_str!("../../core-plan/tests/fixtures/each.contract"),
        ),
        (
            "nested",
            include_str!("../../core-plan/tests/fixtures/nested.contract"),
        ),
        (
            "when",
            include_str!("../../core-plan/tests/fixtures/when.contract"),
        ),
    ] {
        programs.push(("regions".into(), scripted(fixture(name, source))));
    }
    for (name, expression) in [
        ("multiply-negative", "-(a * b)"),
        ("multiply-overflow", "a * b * 1e308"),
    ] {
        let source = format!("component App\n  state a = 3\n  state b = 4\n  state out = 0\n  action edit(value: string)\n    out = {expression}\n  view\n    text out.toString() input=edit testId=\"out\"\n");
        let mut case = fixture(name, &source);
        case.events
            .push(diff::script::Event::Type("out".into(), String::new()));
        programs.push(("arithmetic".into(), scripted(case)));
    }
    for (name, source) in [
        ("shadow-button", include_str!("../../../apps/web-fixture/shadow/app.contract").to_owned()),
        ("font-and-box", "component App:\n  state on = false\n  action change:\n    on = !on\n  view:\n    button press=change testId=\"shadow\":\n      text \"value\" font-style=(on ? \"italic\" : \"normal\")\n        line-height=\"24px\"\n        text-align=\"start\"\n        box-sizing=(on ? \"border-box\" : \"content-box\")\n".to_owned()),
    ] {
        let mut case = fixture(name, &source);
        case.events = vec![diff::script::Event::Tap("shadow".into()); 2];
        programs.push(("style-turns".into(), scripted(case)));
    }
    let mut change = fixture(
        "text-input",
        r#"component App
  state label = "old"
  action edit(value: string)
    label = value
  view
    text label input=edit testId="label"
"#,
    );
    change.events = vec![
        diff::script::Event::Type("label".into(), "new".into()),
        diff::script::Event::Tap("missing".into()),
    ];
    programs.push(("events".into(), scripted(change)));
    let mut arguments = fixture(
        "bound-argument-trap",
        include_str!("../../core-plan/tests/fixtures/bound-input.contract"),
    );
    arguments.events = vec![diff::script::Event::Type("go".into(), "!".into()); 2];
    programs.push(("events".into(), scripted(arguments)));
    let mut different = fixture(
        "not-equal",
        r#"component App
  state label = "before"
  action edit(value: string)
    label = value
  view
    text (label != "after" ? "different" : "same") input=edit testId="label"
"#,
    );
    different
        .events
        .push(diff::script::Event::Type("label".into(), "after".into()));
    programs.push(("expression".into(), scripted(different)));
    let mut owner = fixture(
        "row-owner",
        include_str!("../../core-plan/tests/fixtures/owner/app.contract"),
    );
    owner.path = Some(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../core-plan/tests/fixtures/owner/app.contract"),
    );
    owner.events = ["a", "reverse", "remove", "reverse"]
        .map(|site| diff::script::Event::Type(site.into(), "A!".into()))
        .to_vec();
    programs.push(("regions".into(), scripted(owner)));
    programs.extend(action_programs().map(|c| ("generated/actions".into(), scripted(c))));
    for (name, source, events) in operators::cases() {
        let mut case = fixture(&name, &source);
        case.events = events;
        programs.push(("operators".into(), scripted(case)));
    }
    for (name, source, presses) in row_slots::cases() {
        let mut case = fixture(&name, &source);
        case.events = vec![diff::script::Event::Tap("more".into()); presses];
        programs.push(("row-slots".into(), scripted(case)));
    }
    programs.extend(roster().into_iter().map(|(f, c)| (f, scripted(c))));
    for seed in 0..32 {
        let mut rng = diff::rng::Rng::new(seed);
        let n = rng.range(1, 16);
        let pick = rng.range(0, n);
        let tail = rng.pick(&["😀", "ß", "/", ".", " spaces ", ""]);
        let expr = rng.pick(&[
            "n.toFixed(2)",
            "i == n ? word : n.toString()",
            r#"word.replaceAll("/", "%2F")"#,
            "range(n).slice(0, i).join(word)",
        ]);
        let source=format!("component App\n  state n = {n}\n  state i = {pick}\n  state xs = range(n)\n  state word = \"{tail}\"\n  state answer = {expr}\n  view\n    text answer testId=\"answer\"\n");
        programs.push((
            "generated/state".into(),
            scripted(fixture(&format!("state-{seed}"), &source)),
        ));
    }
    programs
}

/// Vary the snapshot and the statements that consume it, then repeat a refusal between sends.
fn action_programs() -> impl Iterator<Item = Case> {
    (0..16).map(|seed| {
        let mut rng = diff::rng::Rng::new(seed);
        let start = rng.range(1, 30);
        let amount = rng.range(2, 10);
        let src = include_str!("fixtures/action.contract")
            .replace("count = 0", &format!("count = {start}"))
            .replace("count + 1", &format!("count + {amount}"));
        let mut case = fixture(&format!("action-{seed}"), &src);
        case.events = ["ask", "bad", "ask", "clear", "bad", "ask"]
            .map(|name| diff::script::Event::Tap(name.into()))
            .to_vec();
        case
    })
}

/// Programs on which an earlier core departed from the reference.
fn departures() -> Vec<Case> {
    let routes = "routes nav\n  tab home \"/\"\n\n";
    let long = format!("0.{}1e655360", "0".repeat(65_535));
    let mut out = vec![
        fixture(
            "refused-text-binding",
            &format!("{routes}component App\n  state label = \"\"\n  view\n    text encodeRouteSegment(label) testId=\"seg\"\n"),
        ),
        fixture(
            "long-decimal",
            &format!("component App\n  state answer = parseNumber(\"{long}\")\n  view\n    text \"x\"\n"),
        ),
        fixture(
            "empty-arm-key",
            &format!("{routes}component App\n  state rows = [\"\"]\n  view\n    view\n      for item in rows key=encodeRouteSegment(item)\n"),
        ),
    ];
    for (name, source) in [
        (
            "clock-limit-stateless",
            include_str!("../../../apps/hello/app.contract"),
        ),
        (
            "clock-limit-state",
            "component App\n  state n = 1\n  view\n    text \"x\"\n",
        ),
    ] {
        let mut case = fixture(name, source);
        case.launch.clock = Some(9_007_199_254_740_991.);
        case.events = vec![diff::script::Event::Clock(1.)];
        out.push(case);
    }
    out
}

/// The admission key a roster probe must use: its call, or the opcode `map` and `filter`
/// compile to.
fn roster_key(name: &str) -> String {
    match name {
        "map" => "opcode.Map".into(),
        "filter" => "opcode.Filter".into(),
        name => format!("stdlib.{name}"),
    }
}

fn roster() -> Vec<(String, Case)> {
    let mut programs = Vec::new();
    for row in include_str!("fixtures/calls.tsv").lines() {
        let (name, expression) = row.split_once('\t').unwrap();
        let routes = if matches!(
            name,
            "top"
                | "push"
                | "go"
                | "select"
                | "stack"
                | "open"
                | "back"
                | "searchParam"
                | "replace"
                | "encodeRouteSegment"
                | "depth"
                | "params"
                | "fragment"
                | "sharedFiles"
        ) {
            "routes nav\n  tab home \"/\"\n    post \"/p/:id\"\n\n"
        } else {
            ""
        };
        let source=format!("{routes}component App\n  state n = 3\n  state numeral = \" 2.5e2 \"\n  state word = \" 😀zΣ \"\n  state xs = [3, 1]\n  state answer = {expression}\n  view\n    text \"result\"\n");
        programs.push(("roster".into(), fixture(name, &source)));
    }
    programs
}

#[path = "subject/compare.rs"]
mod compare;
#[path = "subject/mirror.rs"]
mod mirror;
#[path = "subject/observe.rs"]
mod observe;
use compare::Disposition;
use observe::Seed;

const PRELUDE: &str = "import Contract.Observe\nimport Contract.OracleText\nopen Contract\n\n\
         set_option maxRecDepth 100000\nset_option maxHeartbeats 0\n\n\
         partial def coreTexts : List VNode → List String\n\
         \x20 | [] => []\n\
         \x20 | n :: rest =>\n\
         \x20   (match n.text with | .some t => [\"text \" ++ Observe.quote t] | .none => []) ++\n\
         \x20   (if n.windowed then [] else coreTexts n.children) ++ coreTexts rest\n\n\
         def coreScript (p : Program) (o : Oracle) (events : List Observe.ScriptEvent) : List String := Id.run do\n\
         \x20 let (c, out) := boot p o\n\
         \x20 match out with\n\
         \x20 | .ok => pure ()\n\
         \x20 | _ => return [\"== boot\", Observe.outcome out]\n\
         \x20 let mut acc := Observe.lines p \"boot\" c out 0 ++ coreTexts c.view\n\
         \x20 let mut c := c\n\
         \x20 for e in events do\n\
         \x20   let before := c.commands.length\n\
         \x20   let (label, result, twin, ran) := match e.event with\n\
         \x20     | .some ev =>\n\
         \x20       let (twin, ran) := Observe.stepTrace p o c ev\n\
         \x20       (ev.label, Observe.step p o c ev, twin, ran)\n\
         \x20     | .none =>\n\
         \x20       let (result, ran) := Observe.land p o c\n\
         \x20       (e.label, result, result, ran)\n\
         \x20   acc := acc ++ Observe.checkedLines p label result twin before ran ++ coreTexts result.1.view\n\
         \x20   c := result.1\n\
         \x20 return acc\n\n\
     def coreTurns (p : Program) (o : Oracle) (actions : List String) : List String := Id.run do\n\
     \x20 let (c, out) := boot p o\n\
     \x20 match out with\n\
     \x20 | .ok => pure ()\n\
     \x20 | _ => return [\"== boot\", Observe.outcome out]\n\
     \x20 let mut acc := Observe.lines p \"boot\" c out 0 ++ coreTexts c.view\n\
     \x20 let mut c := c\n\
     \x20 for a in actions do\n\
     \x20   let (d, r) := runAction p o c a [.str \"\"] []\n\
     \x20   acc := acc ++ Observe.lines p \"action\" d r c.commands.length ++ coreTexts d.view\n\
     \x20   c := d\n\
     \x20 return acc\n\n";

/// Turns the subject drives through the session's action entry point, because
/// no admitted program can deliver them as host events yet.
const TURNS: [(&str, &str, &[&str]); 2] = [
    (
        "refused-text-binding-turn",
        "routes nav\n  tab home \"/\"\n\ncomponent App\n  state label = \"ok\"\n  action clear(v:string)\n    label = \"\"\n  view\n    text encodeRouteSegment(label) input=clear testId=\"seg\"\n",
        &["clear"],
    ),
    (
        "refused-row-binding-turn",
        "routes nav\n  tab home \"/\"\n\ncomponent App\n  state rows = [\"a\"]\n  action blank(v:string)\n    rows = [\"a\", \"\"]\n  view\n    view\n      for item in rows key=item\n        text encodeRouteSegment(item) input=blank testId=\"row\"\n",
        &["blank"],
    ),
];

fn turns() -> Vec<(String, String, Disposition)> {
    TURNS
        .iter()
        .map(|(name, source, actions)| {
            let case = fixture(name, source);
            let plan = diff::compile(&case).unwrap();
            let missing = exact_core_link::admit(&plan).unwrap().missing;
            assert!(missing.is_empty(), "{name}: {missing:?}");
            let lean = diff::prepare(&case, 0).unwrap().lean;
            let quoted: Vec<_> = actions.iter().map(|a| format!("\"{a}\"")).collect();
            let module = format!(
                "{PRELUDE}{}\ndef main : IO Unit := do\n  for l in coreTurns {n} {{}} [{}] do IO.println l\n",
                lean.program,
                quoted.join(", "),
                n = lean.name
            );
            let reference = leanrun::run_module(&module, &diff::work_dir(), "core-turns").unwrap();
            let observation = observe::turns(&plan, actions);
            let disposition = compare::compare(&observation, &reference, || Ok(()));
            ("turns".to_string(), diff::observe::quote(name), disposition)
        })
        .collect()
}

// Parallel comparisons share Lake's build directory.
fn build_oracle() {
    static BUILD: std::sync::OnceLock<Result<(), String>> = std::sync::OnceLock::new();
    BUILD
        .get_or_init(|| leanrun::build_targets(&["Contract.Observe", "Contract.OracleText"]))
        .as_ref()
        .unwrap();
}

/// The reference's observation followed by every text node of each step's
/// view in preorder: what the core publishes, not only what carries a testId.
fn lean_module(cases: &[&leanrun::LeanCase]) -> String {
    let mut s = String::from(PRELUDE);
    for c in cases {
        s.push_str(&c.program);
        writeln!(
            s,
            "\ndef {n}_oracle : Oracle := OracleText.parse! {}\n\ndef {n}_events : List Observe.ScriptEvent := [{}]\n",
            contract::lean::string(&c.oracle),
            c.events.join(", "),
            n = c.name
        )
        .unwrap();
    }
    s.push_str("def main : IO Unit := do\n");
    for (i, c) in cases.iter().enumerate() {
        writeln!(
            s,
            "  IO.println \"#case {i}\"\n  for l in coreScript {n} {n}_oracle {n}_events do IO.println l",
            n = c.name
        )
        .unwrap();
    }
    s
}

fn reference(cases: &[&leanrun::LeanCase], tag: &str) -> Vec<Vec<String>> {
    let text = leanrun::run_module(&lean_module(cases), &diff::work_dir(), tag).unwrap();
    let mut out: Vec<Vec<String>> = Vec::new();
    for line in text {
        if line.starts_with("#case ") {
            out.push(Vec::new());
        } else {
            out.last_mut().expect("a case header").push(line);
        }
    }
    assert_eq!(out.len(), cases.len(), "{tag}: one observation per case");
    out
}

struct Pending {
    family: String,
    scripted: Scripted,
    plan: Plan,
    lean: leanrun::LeanCase,
}

fn judge(p: &Pending, reference: &[String], seed: Seed) -> Disposition {
    let observation = observe::observe(&p.plan, &p.scripted.case, seed);
    compare::compare(&observation, reference, || {
        if p.scripted.items.is_empty() {
            return Ok(());
        }
        diff::expectations_on(&p.scripted, &p.plan, &observation.lines)
    })
}

fn prepare(family: String, scripted: Scripted, index: usize) -> Result<Pending, Disposition> {
    let case = &scripted.case;
    let compiled = diff::compile(case).unwrap_or_else(|e| panic!("{}: {e}", case.name));
    let plan = Plan::decode(&compiled.encode()).unwrap();
    let admission = exact_core_link::admit(&plan).unwrap();
    if family == "roster" {
        assert!(
            admission.used.contains_key(&roster_key(&case.name)),
            "{} did not emit its call",
            case.name
        );
    }
    if let Some((key, _)) = admission.missing.first_key_value() {
        return Err(Disposition::Refused(key.clone()));
    }
    if !plan.fetches.is_empty() {
        return Err(Disposition::Refused("oracle.http".into()));
    }
    if case.prerendered {
        return Err(Disposition::Unverified("launch.prerendered".into()));
    }
    let lean = diff::prepare(case, index).unwrap().lean;
    Ok(Pending {
        family,
        scripted,
        plan,
        lean,
    })
}

fn scripted(case: Case) -> Scripted {
    Scripted {
        case,
        items: Vec::new(),
        delivery: Default::default(),
    }
}

/// One line per case by its stable name, then the family totals derived from them.
fn ledger(cases: &[(String, String, Disposition)]) -> String {
    let mut totals = BTreeMap::<&str, [usize; 4]>::new();
    for (family, _, disposition) in cases {
        totals.entry(family).or_default()[disposition.column()] += 1;
    }
    // The semantic reference compares discrete observations and has no geometric unit cases.
    let mut ledger = String::from("family\tequal\tunit\tdiffers\tunverified\trefused\n");
    for (family, [equal, differ, unverified, refused]) in totals {
        writeln!(
            ledger,
            "{family}\t{equal}\t0\t{differ}\t{unverified}\t{refused}"
        )
        .unwrap();
    }
    for (family, name, disposition) in cases {
        writeln!(ledger, "case\t{family}\t{name}\t{disposition}").unwrap();
    }
    ledger
}

fn compare_programs() {
    let project = tempfile::tempdir().unwrap();
    corpus::install(project.path());
    let mut names = std::collections::BTreeSet::new();
    let mut cases = Vec::new();
    let mut pending = Vec::new();
    for (family, scripted) in programs(project.path()) {
        let name = diff::observe::quote(&scripted.case.name);
        assert!(names.insert(name.clone()), "two cases are named {name}");
        match prepare(family.clone(), scripted, pending.len()) {
            Err(disposition) => cases.push((family, name, disposition)),
            Ok(p) => {
                cases.push((family, name, Disposition::Equal));
                pending.push((cases.len() - 1, p));
            }
        }
    }
    assert_eq!(
        pending
            .iter()
            .filter(|p| p.1.family == "generated/state")
            .count(),
        32,
        "all generated state programs must reach the reference"
    );
    assert_eq!(
        pending
            .iter()
            .filter(|p| p.1.family == "generated/actions")
            .count(),
        16,
        "all generated action programs must reach the reference"
    );
    assert!(
        !pending.is_empty(),
        "no program reached the semantics comparison"
    );
    build_oracle();
    for chunk in pending.chunks(16) {
        let terms: Vec<_> = chunk.iter().map(|p| &p.1.lean).collect();
        for ((at, p), answer) in chunk.iter().zip(reference(&terms, "core")) {
            cases[*at].2 = judge(p, &answer, Seed::default());
        }
    }
    cases.extend(turns());
    let ledger = ledger(&cases);
    if let Some(path) = std::env::var_os("EXACT_CORE_ORACLE_OUTPUT") {
        let stored = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/programs.tsv");
        assert_ne!(
            Path::new(&path).canonicalize().ok(),
            stored.canonicalize().ok()
        );
        std::fs::write(path, &ledger).unwrap();
    }
    assert_eq!(ledger, include_str!("programs.tsv"));
}

#[test]
fn an_admitted_prerendered_launch_is_unverified() {
    let mut case = fixture(
        "prerendered",
        include_str!("../../../apps/hello/app.contract"),
    );
    case.prerendered = true;
    let Err(disposition) = prepare("fixtures".into(), scripted(case), 0) else {
        panic!("prerendered case reached the executable oracle");
    };
    assert_eq!(
        disposition,
        Disposition::Unverified("launch.prerendered".into())
    );
}

/// Each seed corrupts what the core hands the subject in the way a disputed
/// reading says the comparison would miss, and moves the case off `equal`.
#[test]
fn seeded_observation() {
    let project = tempfile::tempdir().unwrap();
    corpus::install(project.path());
    let both_refuse = departures()
        .into_iter()
        .find(|c| c.name == "empty-arm-key")
        .unwrap();
    let hello = || fixture("hello", include_str!("../../../apps/hello/app.contract"));
    let mut tap = hello();
    tap.name = "hello-tap".into();
    tap.events = vec![diff::script::Event::Tap("missing".into())];
    let pending: Vec<_> = [
        ("controls".to_string(), scripted(hello())),
        ("controls".to_string(), scripted(tap)),
        ("departures".to_string(), scripted(both_refuse)),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (family, s))| prepare(family, s, i).unwrap())
    .collect();
    build_oracle();
    let terms: Vec<_> = pending.iter().map(|p| &p.lean).collect();
    let answers = reference(&terms, "core-seeds");
    let (hello, tap, refusing) = (
        (&pending[0], &answers[0]),
        (&pending[1], &answers[1]),
        (&pending[2], &answers[2]),
    );
    let none = Seed::default();
    assert_eq!(judge(hello.0, hello.1, none), Disposition::Equal);
    let wrong_text = Seed {
        text: Some(("Hello world", "Hello wurld")),
        ..none
    };
    let effect = Seed {
        effect: true,
        ..none
    };
    let boot = Seed {
        boot: Some("seeded boot refusal"),
        ..none
    };
    let moved = [
        ("text", judge(hello.0, hello.1, wrong_text)),
        ("effect", judge(hello.0, hello.1, effect)),
        (
            "tap",
            judge(
                tap.0,
                tap.1,
                Seed {
                    skip_delivery: true,
                    ..none
                },
            ),
        ),
        ("boot", judge(refusing.0, refusing.1, boot)),
        ("hello boot", judge(hello.0, hello.1, boot)),
    ];
    let shown: Vec<_> = moved
        .iter()
        .map(|(seed, d)| format!("{seed}: {d}"))
        .collect();
    let [text, effect, tap, boot, hello_boot] = moved.map(|(_, d)| d);
    assert!(
        matches!(&text, Disposition::Differ(d) if d.contains("Hello wurld")),
        "{shown:?}"
    );
    assert!(
        matches!(&effect, Disposition::Differ(d) if d.contains("command")),
        "{shown:?}"
    );
    assert!(
        matches!(&tap, Disposition::Unverified(d) if d.starts_with("delivery")),
        "{shown:?}"
    );
    assert!(
        matches!(&boot, Disposition::Unverified(d) if d.starts_with("refusal-reason") && d.contains("seeded boot refusal")),
        "{shown:?}"
    );
    assert!(
        matches!(&hello_boot, Disposition::Differ(d) if d.contains("outcome refused")),
        "{shown:?}"
    );
    assert!(matches!(
        judge(refusing.0, refusing.1, none),
        Disposition::Unverified(d) if d.starts_with("refusal-reason")
    ));
}

/// The comparison counts a case equal only when the reference's reason is
/// stated and the authored expectations hold; the rule the subject replaced
/// dropped every `#` line, so two refusals for different causes were equal.
#[test]
fn reasons_and_expectations_take_part_in_equality() {
    let lines = |v: &[&str]| v.iter().map(|l| l.to_string()).collect::<Vec<_>>();
    let refused = observe::Observation {
        lines: lines(&["== boot", "outcome refused", "#! slot 0: TypeMismatch"]),
        gap: None,
    };
    let reference = lines(&[
        "== boot",
        "outcome refused\n# refused: a row key that is not finite",
    ]);
    let dropped: Vec<_> = reference
        .iter()
        .flat_map(|l| l.lines())
        .filter(|l| !l.starts_with('#'))
        .collect();
    let core: Vec<_> = refused
        .lines
        .iter()
        .filter(|l| !l.starts_with('#'))
        .collect();
    assert_eq!(core, dropped, "the replaced rule counted these equal");
    assert!(matches!(
        compare::compare(&refused, &reference, || Ok(())),
        Disposition::Unverified(d) if d.starts_with("refusal-reason")
    ));
    let ok = observe::Observation {
        lines: lines(&["== boot", "outcome ok"]),
        gap: None,
    };
    let reference = lines(&["== boot", "outcome ok"]);
    assert_eq!(
        compare::compare(&ok, &reference, || Ok(())),
        Disposition::Equal
    );
    assert!(matches!(
        compare::compare(&ok, &reference, || Err("expect state u1 does not hold".into())),
        Disposition::Differ(d) if d.starts_with("authored expectation")
    ));
}

/// Offsetting changes inside one family change the ledger.
#[test]
fn the_ledger_names_each_case() {
    let family = || "corpus/views".to_string();
    let before = [
        (family(), "a".to_string(), Disposition::Equal),
        (
            family(),
            "b".to_string(),
            Disposition::Refused("handlers".into()),
        ),
    ];
    let after = [
        (
            family(),
            "a".to_string(),
            Disposition::Refused("handlers".into()),
        ),
        (family(), "b".to_string(), Disposition::Equal),
    ];
    let totals = |l: &str| l.lines().take(2).collect::<Vec<_>>().join("\n");
    assert_eq!(totals(&ledger(&before)), totals(&ledger(&after)));
    assert_ne!(ledger(&before), ledger(&after));
}

/// The first unequal line; a refusal reason the core states in its own
/// words is not a difference here, and `walk` reports it separately.
fn first_difference(subject: &[String], reference: &[String]) -> Option<String> {
    let lines: Vec<&str> = reference.iter().flat_map(|s| s.lines()).collect();
    compare::walk(subject, &lines).0
}

#[test]
fn programs_match_ledger() {
    std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(compare_programs)
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn a_direct_action_matches_lean_after_commit_and_after_refusal() {
    let case = fixture("change-label", CHANGE);
    let p = diff::compile(&case).unwrap();
    let prepared = diff::prepare(&case, 0).unwrap().lean;
    let observe_action = |suffix: &str| {
        let mut core =
            exact_core_link::boot(&p, 1, Default::default(), exact_core_plan::StyleColumn::Web)
                .unwrap();
        let mut mirror = mirror::Mirror::default();
        observe::publish_now(&mut core, &mut mirror);
        let mut observed = Vec::new();
        for value in [
            exact_plan::Value::str(suffix),
            exact_plan::Value::Bool(true),
        ] {
            let result = core.action(exact_plan::ActionsId(0), &[value]);
            observed.push("== action".into());
            match result {
                Ok(()) => observed.push("outcome ok".into()),
                Err(e) => observed.extend(["outcome refused".into(), format!("#! {e:?}")]),
            }
            observe::publish_now(&mut core, &mut mirror);
            observe::state(&p, &core, &mirror, &mut 0, None, &mut observed).unwrap();
        }
        observed
    };
    let module=format!("import Contract.Observe\nopen Contract\n{}\ndef main : IO Unit := do\n  let (c, _) := boot p0 {{}}\n  let (d, o) := runAction p0 {{}} c \"change\" [.str \"!\"] []\n  for l in Observe.lines p0 \"action\" d o 0 do IO.println l\n  let (e, r) := runAction p0 {{}} d \"change\" [.bool true] []\n  for l in Observe.lines p0 \"action\" e r 0 do IO.println l\n",prepared.program);
    build_oracle();
    let reference = leanrun::run_module(&module, &diff::work_dir(), "core-action").unwrap();
    assert_eq!(first_difference(&observe_action("!"), &reference), None);
    let diff = first_difference(&observe_action("?"), &reference).unwrap();
    assert!(
        diff.contains("slot label") && diff.contains("live?") && diff.contains("live!"),
        "{diff}"
    );
}

#[test]
fn roster_probes_compile_the_named_calls() {
    let mut errors = Vec::new();
    for (_, case) in roster() {
        match diff::compile(&case) {
            Err(e) => errors.push(format!("{}: {e}", case.name)),
            Ok(p)
                if !exact_core_link::admit(&p)
                    .unwrap()
                    .used
                    .contains_key(&roster_key(&case.name)) =>
            {
                errors.push(format!("{}: call absent", case.name))
            }
            Ok(_) => {}
        }
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

#[test]
fn switching_arms_reordering_and_repeating_keys_match_lean_turns() {
    use exact_plan::ActionsId;
    for (name, source, actions) in [
        (
            "when",
            include_str!("../../core-plan/tests/fixtures/when.contract"),
            &["show"][..],
        ),
        (
            "each",
            include_str!("../../core-plan/tests/fixtures/each.contract"),
            &["reorder", "duplicate"][..],
        ),
    ] {
        let case = fixture(name, source);
        let p = diff::compile(&case).unwrap();
        let lean = diff::prepare(&case, 0).unwrap().lean;
        let mut core =
            exact_core_link::boot(&p, 1, Default::default(), exact_core_plan::StyleColumn::Web)
                .unwrap();
        let mut mirror = mirror::Mirror::default();
        observe::publish_now(&mut core, &mut mirror);
        let mut observed = Vec::new();
        let mut module=format!("import Contract.Observe\nopen Contract\n{}\ndef main : IO Unit := do\n  let (c0, _) := boot p0 {{}}\n",lean.program);
        for (i, action) in actions.iter().enumerate() {
            core.action(ActionsId(i as u32), &[]).unwrap();
            observed.extend(["== action".into(), "outcome ok".into()]);
            observe::publish_now(&mut core, &mut mirror);
            observe::state(&p, &core, &mirror, &mut 0, None, &mut observed).unwrap();
            let next = i + 1;
            writeln!(module,"  let (c{next}, o) := runAction p0 {{}} c{i} \"{action}\" [] []\n  for l in Observe.lines p0 \"action\" c{next} o 0 do IO.println l").unwrap();
        }
        build_oracle();
        let expected =
            leanrun::run_module(&module, &diff::work_dir(), &format!("core-{name}")).unwrap();
        assert_eq!(first_difference(&observed, &expected), None, "{name}");
    }
}

#[test]
fn encoded_style_choices_require_distinct_fields_in_order() {
    let plan = contract::compile(
        r#"component App
  state on = false
  view
    view background-color=(on ? "red" : "blue") border-top-left-radius=(on ? "3px" : "4px")
"#,
    )
    .unwrap();
    let mut session = exact_core_link::boot(
        &plan,
        1,
        Default::default(),
        exact_core_plan::StyleColumn::Web,
    )
    .unwrap();
    let delta = session.take_revision().unwrap().delta;
    let mut bytes = delta.encode().unwrap();
    mirror::Mirror::default().apply(&bytes).unwrap();
    let mut choices = BTreeMap::new();
    for (edit, _) in delta.records() {
        if let exact_core::scene_delta::NodeEdit::Created(node) = edit {
            for binding in plan.bindings.iter() {
                if let Some(choice) = node.properties.style_choice(binding.id) {
                    choices.insert(binding.id, choice);
                }
            }
        }
    }
    assert_eq!(choices.len(), 2);
    let mut expected = 2u32.to_le_bytes().to_vec();
    for (id, choice) in choices {
        expected.extend(id.to_le_bytes());
        expected.extend(choice.to_le_bytes());
    }
    let offset = bytes
        .windows(expected.len())
        .position(|w| w == expected)
        .unwrap();
    bytes.copy_within(offset + 4..offset + 6, offset + 10);
    assert_eq!(
        mirror::Mirror::default().apply(&bytes),
        Err("unordered style choices".into())
    );
}

#[test]
fn encoded_relative_font_refuses_a_nonfinite_point_size() {
    let plan = contract::compile(
        r#"component App
  view
    view font-size=13.125
      text "word" font-size="0.8125em"
"#,
    )
    .unwrap();
    let mut session = exact_core_link::boot(
        &plan,
        1,
        Default::default(),
        exact_core_plan::StyleColumn::Web,
    )
    .unwrap();
    let mut bytes = session.take_revision().unwrap().delta.encode().unwrap();
    mirror::Mirror::default().apply(&bytes).unwrap();
    let expected = (13.125_f32 * 0.8125).to_le_bytes();
    let offsets: Vec<_> = bytes
        .windows(4)
        .enumerate()
        .filter_map(|(i, b)| (b == expected).then_some(i))
        .collect();
    assert_eq!(offsets.len(), 1, "one fractional font in this revision");
    let at = offsets[0];
    bytes[at..at + 4].copy_from_slice(&f32::NAN.to_le_bytes());
    assert_eq!(
        mirror::Mirror::default().apply(&bytes),
        Err("invalid point font size".into())
    );
}

/// A laid-out record under typography carries its first line's baseline after the frame and
/// before what follows it; the reader takes it there, so a laid-out root with no border,
/// scroll bounds or properties has its root index read as its root index.
#[test]
fn a_laid_out_root_with_nothing_beside_its_frame_is_read_whole() {
    let plan = contract::compile("component App\n  view\n    text \"word\"\n").unwrap();
    let mut session = exact_core_link::boot(
        &plan,
        1,
        Default::default(),
        exact_core_plan::StyleColumn::Web,
    )
    .unwrap();
    let bytes = session.take_revision().unwrap().delta.encode().unwrap();
    let mut mirror = mirror::Mirror::default();
    mirror.apply(&bytes).unwrap();
    let order = mirror.preorder().unwrap();
    assert_eq!(order.iter().map(|n| n.1).collect::<Vec<_>>(), ["word"]);
}

#[cfg(exact_native)]
#[test]
fn native_field_handlers_and_missing_handlers_match_lean_dispatch() {
    use exact_plan::EventKind;
    let mut kinds = vec![EventKind::Submit];
    if cfg!(exact_canvas_field_events) {
        kinds.extend([EventKind::Focus, EventKind::Blur]);
    }
    for kind in kinds {
        let name = kind.name();
        let src = format!("component App\n  state count = 0\n  action change\n    count = count + 1\n  view\n    column\n      input {name}=change aria-label=\"Name\" testId=\"field\"\n      text count.toString() testId=\"counter\"\n");
        let case = fixture(name, &src);
        let p = diff::compile(&case).unwrap();
        let program = diff::prepare(&case, 0).unwrap().lean.program;
        let mut module = format!("import Contract.Observe\nopen Contract\n{program}\ndef main : IO Unit := do\n  let (c, _) := boot p0 {{}}\n");
        let mut core =
            exact_core_link::boot(&p, 1, Default::default(), exact_core_plan::StyleColumn::Web)
                .unwrap();
        let mut mirror = mirror::Mirror::default();
        observe::publish_now(&mut core, &mut mirror);
        let mut subject = Vec::new();
        for target in ["field", "counter", "field"] {
            writeln!(module,"  let (c, o) := dispatch p0 {{}} c \"{target}\" \"{name}\" none\n  for line in Observe.lines p0 \"{name}\" c o 0 do IO.println line").unwrap();
            let id = core.target(target).unwrap();
            let result = core.dispatch(id, kind, None);
            if target == "field" {
                assert!(result.is_ok(), "{result:?}");
            } else {
                assert!(
                    matches!(&result,Err(exact_core_plan::ActionError::Event(exact_core_regions::mounted::EventError::MissingHandler(event))) if *event==kind),
                    "{result:?}"
                );
            }
            subject.push(format!("== {name}"));
            // The refusal is stated in the reference's words, so its reason is compared.
            match result {
                Ok(()) => subject.push("outcome ok".into()),
                Err(exact_core_plan::ActionError::Event(
                    exact_core_regions::mounted::EventError::MissingHandler(missing),
                )) => subject.extend([
                    "outcome refused".into(),
                    format!("# refused: `{target}` has no {} handler", missing.name()),
                ]),
                Err(e) => subject.extend(["outcome refused".into(), format!("#! {e:?}")]),
            }
            observe::publish_now(&mut core, &mut mirror);
            observe::state(&p, &core, &mirror, &mut 0, None, &mut subject).unwrap();
        }
        build_oracle();
        let expected =
            leanrun::run_module(&module, &diff::work_dir(), &format!("core-field-{name}")).unwrap();
        assert!(
            expected
                .iter()
                .flat_map(|s| s.lines())
                .any(|s| s.contains(&format!("has no {name} handler"))),
            "{expected:?}"
        );
        let lines: Vec<&str> = expected.iter().flat_map(|s| s.lines()).collect();
        assert_eq!(compare::walk(&subject, &lines), (None, None));
        assert_eq!(
            core.slot(exact_plan::SlotsId(0)),
            Some(&exact_plan::Value::Number(2.))
        );
    }
}

#[test]
fn review_mirror_reads_typography_and_pointer_events_before_the_next_row() {
    let plan = contract::compile(
        r#"component App
  view
    column
      text "spaced" letter-spacing=2 testId="spaced"
      text "quiet" pointer-events="none" testId="quiet"
      text "both" letter-spacing=2 pointer-events="none" testId="both"
      scroll height=60 scrollbar-width="none" pointer-events="none" testId="scroll"
      text "next" testId="next"
"#,
    )
    .unwrap();
    let mut session = exact_core_link::boot(
        &plan,
        1,
        Default::default(),
        exact_core_plan::StyleColumn::Web,
    )
    .unwrap();
    let mut mirror = mirror::Mirror::default();
    mirror
        .apply(&session.take_revision().unwrap().delta.encode().unwrap())
        .unwrap();
    let order = mirror.preorder().unwrap();
    assert_eq!(
        order.iter().map(|n| n.1).collect::<Vec<_>>(),
        ["", "spaced", "quiet", "both", "", "next"]
    );
    assert_eq!(mirror.test_id(order[1].0), Some("spaced"));
    assert_eq!(mirror.test_id(order[2].0), Some("quiet"));
    assert_eq!(mirror.test_id(order[3].0), Some("both"));
    assert_eq!(mirror.test_id(order[4].0), Some("scroll"));
    assert_eq!(mirror.test_id(order[5].0), Some("next"));
}
