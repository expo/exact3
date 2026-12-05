//! The standard library by function (LLP 1190 C7, C10). Each of the plan format's
//! roster entries has forms: expressions that call it over six state cells. A form is
//! compiled once for each draw of the cells' values and runs through `Engine` on the core
//! and on the current engine. A form any binding may hold makes two programs. In one it is
//! a slot's initializer, the derive a text shows at boot and an action's write: that
//! document opens only when the expression holds on the boot cells. In the other the
//! initializer always holds, and the expression is an action's write, before and after an
//! edit of the cells, and a derive that edit arms.
//!
//! A case is a program whose document opens, and a program's open status is kept apart
//! from what else it came to: one the core refuses at admission opens nothing and is no
//! case. A function counts when it has a case and every one of its programs agrees:
//! values in the turn journal, texts, verdicts and refusals. Each event must reach its
//! handler, and each refusal must be of the kind the model expects (`calls/model.rs`): at
//! boot or of a turn the trap the current engine's VM gives for the same body on the same
//! values, and of a turn else the slot whose type refuses a write, else the location
//! table's refusal of the router it would commit. A document both engines refuse alike
//! is compared and is not a case. `calls.tsv` records each function's cases, its
//! documents that never open and the first program that does not agree, with the cases
//! that expect a refusal of each kind and the functions not counted, and is asserted line
//! for line.
//!
//! Each counted function has a seed: the core with that function's step exchanged for
//! another roster function's of the same arity must lose it from the count.
use super::*;
use contract_difftest::{rng::Rng, script};
use exact_plan::{Opcode, Stdlib};
use std::cell::Cell;

#[path = "calls/forms.rs"]
mod forms;
#[path = "calls/model.rs"]
mod model;
#[path = "calls/router.rs"]
mod router;
use forms::{Form, World, ROSTER};
use model::Refusal;

/// Draws of the cells' values for each form.
const DRAWS: u64 = 16;

fn quoted(s: &str) -> String {
    assert!(!s.contains(['"', '\\', '\n']), "{s:?} needs escaping");
    format!("\"{s}\"")
}

/// The values of the six cells, as source text.
fn cells(rng: &mut Rng, row: &forms::Row, plain: bool) -> [String; 6] {
    let number = |rng: &mut Rng| {
        let pool = if plain {
            forms::NUMBERS_PLAIN
        } else {
            forms::NUMBERS
        };
        rng.pick(pool).to_string()
    };
    let text =
        |rng: &mut Rng, pool: &[&str]| quoted(rng.pick(if plain { &pool[..2] } else { pool }));
    [
        number(rng),
        number(rng),
        text(rng, row.s),
        text(rng, row.u),
        rng.pick(forms::NUMBER_LISTS).to_string(),
        rng.pick(forms::TEXT_LISTS).to_string(),
    ]
}

const NAMES: [&str; 6] = ["n", "m", "s", "u", "xs", "ws"];

/// Where a form any binding may hold is evaluated.
#[derive(Clone, Copy, PartialEq)]
enum Site {
    /// A slot's initializer, the derive shown at boot and an action's write.
    Boot,
    /// An action's write and a derive an action arms, behind an initializer that holds.
    Turn,
}

/// The programs a form makes on each draw.
fn sites(form: &Form) -> &'static [Site] {
    match form {
        Form::Show(_) => &[Site::Boot, Site::Turn],
        Form::Act(_) | Form::Verb(_) => &[Site::Boot],
    }
}

fn source(row: &forms::Row, form: &Form, draw: u64, site: Site) -> String {
    let mut rng = Rng::new(
        draw.wrapping_mul(0x9e37_79b9)
            .wrapping_add(row.name.len() as u64),
    );
    let boot = cells(&mut rng, row, draw % 2 == 0);
    let edit = cells(&mut rng, row, false);
    let (init, derive, take) = match (form, site) {
        (Form::Show(e), Site::Boot) => (e.to_string(), e.to_string(), format!("answer = {e}")),
        (Form::Show(e), Site::Turn) => (
            "\"\"".into(),
            format!("armed ? ({e}) : \"\""),
            format!("answer = {e}"),
        ),
        (Form::Act(e), _) => ("\"\"".into(), "answer".into(), format!("answer = {e}")),
        (Form::Verb(e), _) => (
            "\"\"".into(),
            "`${top(nav).url} ${stack(nav).length}`".into(),
            format!("nav = {e}"),
        ),
    };
    let mut out = String::from(row.world.prelude());
    out += "fn on(v: option<number>): string = match v { case some(x) => x.toString(), case none => \"none\" }\n";
    out +=
        "fn os(v: option<string>): string = match v { case some(x) => x, case none => \"none\" }\n";
    out += "component App\n";
    for (name, value) in NAMES.iter().zip(&boot) {
        out += &format!("  state {name} = {value}\n");
    }
    out += "  state armed = false\n";
    out += &format!("  state answer = {init}\n  derive live = {derive}\n");
    out += "  action poke(v: string)\n";
    for (name, value) in NAMES.iter().zip(&edit) {
        out += &format!("    {name} = {value}\n");
    }
    out += "    armed = true\n";
    out += &format!("  action take(v: string)\n    {take}\n");
    out += "  view\n    column\n      text live input=poke testId=\"poke\" id=\"poke\"\n      text answer input=take testId=\"take\"\n";
    out
}

fn case(row: &forms::Row, at: usize, draw: u64, site: Site, project: &Path) -> script::Case {
    let form = &row.forms[at];
    let event = |id: &str| script::Event::Type(id.into(), String::new());
    // Behind a valid initializer the action runs on the boot cells before the edit.
    let mut events = match site {
        Site::Boot => vec![event("poke"), event("take")],
        Site::Turn => vec![event("take"), event("poke"), event("take")],
    };
    if row.name == "performanceNow" {
        events.insert(0, script::Event::Clock(250.));
        events.push(script::Event::Clock(1.5));
        events.push(event("take"));
    }
    let suffix = if site == Site::Turn { "/turn" } else { "" };
    script::Case {
        seed: None,
        name: format!("{}/{at}/{draw}{suffix}", row.name),
        source: source(row, form, draw, site),
        events,
        path: (row.world == World::Strings).then(|| project.join("app.contract")),
        stored: false,
        prerendered: false,
        launch: Default::default(),
    }
}

thread_local! {
    /// The seeded exchange: the wire instruction to find and the step that replaces it.
    static EXCHANGE: Cell<Option<(Opcode, u64, exact_core_eval::Step)>> = const { Cell::new(None) };
}

thread_local! {
    /// The seeded report: the route link's refusal of a turn reaches the comparison as a
    /// refusal of the router slot's type.
    static MISREPORTED: Cell<bool> = const { Cell::new(false) };
}

/// The dynamic lowering, with the seeded instruction's step exchanged.
fn exchanged(bytes: &[u8]) -> Result<Vec<exact_core_eval::Step>, String> {
    let mut steps = exact_core_eval::lower(bytes)?;
    let Some((op, operand, with)) = EXCHANGE.with(|e| {
        let kept = e.take();
        e.set(kept.clone());
        kept
    }) else {
        return Ok(steps);
    };
    let mut r = exact_plan::bytes::Reader::new(bytes);
    for step in &mut steps {
        let (found, args) = exact_core_eval::instruction(&mut r).map_err(|e| format!("{e:?}"))?;
        if found == op && (op != Opcode::Call || args[0] == operand) {
            step.run = with.run;
            if op == Opcode::Call && with.operand != u64::MAX {
                step.operand = with.operand;
            }
        }
    }
    Ok(steps)
}

/// Both engines on one plan, the core on the dynamic links with the seeded lowering.
fn engines(plan: &Plan) -> Result<(Host<CoreEngine>, Host<CoreEngine>), String> {
    let links = exact_core_plan::Links {
        body: exchanged,
        ..exact_core_link::DYNAMIC
    };
    let core = CoreEngine::selected(plan, 7, measured(), links)
        .map_err(|e| format!("core constructor: {e}"))?;
    Ok((Host::new(core, plan), reference_host(plan)?))
}

/// What one program came to on both engines.
#[derive(Debug, Default, PartialEq)]
struct Judged {
    /// Whether the document opened.
    opened: bool,
    /// The differences at all checkpoints, or the admission key.
    failure: Option<String>,
    /// A comparison of two running engines has checkpointed evidence.
    compared: bool,
    /// The kinds of refusal the model expected of the program's turns (`Refusal::KINDS`).
    expected: [bool; 3],
}

impl Judged {
    /// Whether the document opened, of a program that agrees; else its failure.
    fn verdict(&self) -> Result<bool, String> {
        self.failure.clone().map_or(Ok(self.opened), Err)
    }
}

/// One program on both engines.
fn judge(case: &script::Case) -> Judged {
    let compiled = contract_difftest::compile(case)
        .unwrap_or_else(|e| panic!("{}: {e}\n{}", case.name, case.source));
    let plan = Plan::decode(&compiled.encode()).unwrap();
    let admission = exact_core_link::admit(&plan).unwrap();
    let failed = |failure: String| Judged {
        failure: Some(failure),
        ..Judged::default()
    };
    if let Some((key, _)) = admission.missing.first_key_value() {
        return failed(format!("refused {key}"));
    }
    let mut run = Run::default();
    let (mut a, mut b) = match engines(&plan) {
        Ok(engines) => engines,
        Err(refusal) => return failed(refusal),
    };
    let mut kinds = [false; 3];
    let expected = model::Model::boot(&plan);
    open(&mut run, &mut a, &mut b);
    let found = run.boot.as_deref().map(|d| model::boot_refused(&plan, d));
    let mut model = match (expected, found) {
        (Ok(model), None) => Some(model),
        (expected, found) => {
            let expected = expected.err();
            if found != expected {
                run.difference(
                    "open",
                    format!("boot refusal: core {found:?}, expected {expected:?}"),
                );
            }
            None
        }
    };
    // A document that did not open has no handler to reach: its events are not sent.
    let events = if model.is_some() {
        &case.events[..]
    } else {
        &[]
    };
    for event in events {
        let label = event.label();
        let turn = a.engine.turns(0).len() as u64;
        let verdicts = (case_input(&mut a, event), case_input(&mut b, event));
        run.compare(&label, "input verdicts", verdicts.0, verdicts.1);
        run.checkpoint(&label, &mut a, &mut b);
        let (script::Event::Type(id, text), Some(model)) = (event, &mut model) else {
            continue;
        };
        match reached(&plan, &a.engine, model, id, text, turn, verdicts.0) {
            Ok(Some(kind)) => kinds[kind] = true,
            Ok(None) => {}
            Err(detail) => run.difference(&label, detail),
        }
    }
    // `EXACT_CORE_CALLS_CASE=push/0/5` prints that case's program and what was found.
    if std::env::var("EXACT_CORE_CALLS_CASE").is_ok_and(|n| n == case.name) {
        println!("{}\n{:?}\n{:?}", case.source, run.other, run.geometry);
        println!(
            "core {:#?}\ninterim {:#?}",
            a.engine.turns(0),
            b.engine.turns(0)
        );
    }
    Judged {
        opened: model.is_some(),
        failure: run.past_detail(),
        compared: true,
        expected: kinds,
    }
}

/// An input reached the handler its test id names, and its turn committed or was refused
/// as the model expects: by a refusal of the same kind, a trap the same trap of the same
/// body. Answers the kind of an expected refusal.
fn reached(
    plan: &Plan,
    core: &CoreEngine,
    model: &mut model::Model<'_>,
    id: &str,
    text: &str,
    turn: u64,
    verdict: Result<(Verdict, Verdict), Verdict>,
) -> Result<Option<usize>, String> {
    let action = plan.actions.iter().position(|r| plan.str(r.name) == id);
    let action = exact_plan::ActionsId(action.ok_or("no action of that name")? as u32);
    let expected = model.act(action, text);
    let found = match verdict {
        Ok((Verdict::Queued, Verdict::Accepted)) => None,
        Ok((Verdict::Queued, Verdict::CommitRefused)) => match core.action_refusal(turn) {
            Some(refusal) if refusal.action == Some(action) => {
                match model::refused(plan, refusal) {
                    Refusal::Location if MISREPORTED.get() => {
                        let router = plan.slot(plan.router.ok_or("no router")?);
                        Some(Refusal::SlotType(plan.str(router.name).into()))
                    }
                    found => Some(found),
                }
            }
            _ => return Err(format!("the refused turn does not name handler `{id}`")),
        },
        other => return Err(format!("did not reach handler `{id}`: {other:?}")),
    };
    match (found, expected) {
        (None, Ok(next)) => {
            model.commit(next);
            Ok(None)
        }
        (Some(found), Err(expected)) if found == expected => Ok(expected.kind()),
        (found, expected) => {
            let words = |r: Option<Refusal>| r.map_or("a commit".into(), |r| format!("{r:?}"));
            let (found, expected) = (words(found), words(expected.err()));
            Err(format!("refusal: core {found}, expected {expected}"))
        }
    }
}

/// What a function's programs came to.
#[derive(Default)]
struct Tally {
    /// Programs whose document opens.
    cases: usize,
    /// Cases on which the engines agree.
    agree: usize,
    /// Programs whose document does not open, and so are not cases: both engines refuse
    /// it alike at boot, the core refuses its plan at admission, or the engines differ
    /// at its open.
    closed: usize,
    /// The first program that does not agree, with its difference or admission refusal.
    first: Option<String>,
    differences: Vec<String>,
    /// Agreeing cases that carry an expected refusal of each kind (`Refusal::KINDS`).
    expected: [usize; 3],
}

/// A function's programs in order, each judged. Whether a program is a case is its
/// document's open status alone, whatever else the program came to.
fn function(row: &forms::Row, project: &Path, first_only: bool) -> Tally {
    let mut tally = Tally::default();
    for at in 0..row.forms.len() {
        for draw in 0..DRAWS {
            for site in sites(&row.forms[at]) {
                let case = case(row, at, draw, *site, project);
                let judged = judge(&case);
                if judged.opened {
                    tally.cases += 1;
                } else {
                    tally.closed += 1;
                }
                match judged.failure {
                    None if judged.opened => {
                        tally.agree += 1;
                        for (count, carried) in tally.expected.iter_mut().zip(judged.expected) {
                            *count += usize::from(carried);
                        }
                    }
                    None => {}
                    Some(detail) => {
                        if judged.compared {
                            tally
                                .differences
                                .push(format!("case\t{}\t{detail}", case.name));
                        }
                        if tally.first.is_none() {
                            tally.first = Some(format!("{}: {detail}", case.name));
                        }
                        if first_only {
                            return tally;
                        }
                    }
                }
            }
        }
    }
    tally
}

fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("strings")).unwrap();
    std::fs::write(dir.path().join("strings/en.json"), forms::STRINGS).unwrap();
    dir
}

fn shortened(detail: &str) -> String {
    let mut out: String = detail.chars().take(220).collect();
    if out.len() < detail.len() {
        out.push('…');
    }
    out
}

fn ledger() -> String {
    let project = project();
    let mut rows = String::new();
    let (mut counted, mut open, mut closed) = (0, 0, 0);
    let mut expected = [0; 3];
    // A function with no case is never counted: it is listed here with every other
    // function that is not.
    let mut uncounted = Vec::new();
    for row in ROSTER {
        let tally = function(row, project.path(), false);
        let agrees = tally.first.is_none() && tally.agree > 0;
        let verdict = match &tally.first {
            None if agrees => "agrees",
            None => "never opens",
            Some(d) if d.contains(": refused ") && tally.cases == 0 => "refused",
            Some(_) => "differs",
        };
        counted += usize::from(agrees);
        if !agrees {
            uncounted.push(row.name);
        }
        if agrees {
            open += tally.agree;
            closed += tally.closed;
            for (sum, count) in expected.iter_mut().zip(tally.expected) {
                *sum += count;
            }
        }
        let detail = tally.first.as_deref().map(shortened).unwrap_or_default();
        writeln!(
            rows,
            "{}\t{}\t{}\t{}\t{verdict}\t{detail}",
            row.name, tally.cases, tally.agree, tally.closed
        )
        .unwrap();
        for difference in tally.differences {
            writeln!(rows, "{difference}").unwrap();
        }
    }
    let kinds: Vec<_> = Refusal::KINDS.iter().zip(expected).collect();
    let kinds: Vec<_> = kinds.iter().map(|(k, n)| format!("{k}\t{n}")).collect();
    format!(
        "function\tcases\tagree\tclosed\tverdict\tfirst\ncounted\t{counted}\tof\t{}\tcases\t{open}\tclosed\t{closed}\ncases expecting a refusal\t{}\nnot counted\t{}\t{}\n{rows}",
        ROSTER.len(),
        kinds.join("\t"),
        uncounted.len(),
        uncounted.join("\t")
    )
}

/// The roster's rows are the plan format's, in its order.
#[test]
fn every_roster_function_has_forms() {
    let names: Vec<_> = ROSTER.iter().map(|r| r.name).collect();
    let roster: Vec<_> = Stdlib::ALL.iter().map(|f| f.name()).collect();
    assert_eq!(names, roster);
    assert!(ROSTER.iter().all(|r| !r.forms.is_empty()));
}

/// Every form compiles on every draw, so no function's count rests on fewer cases than
/// its row states.
#[test]
fn every_form_compiles() {
    let project = project();
    let mut errors = Vec::new();
    for row in ROSTER {
        for at in 0..row.forms.len() {
            for (draw, site) in
                (0..DRAWS).flat_map(|d| sites(&row.forms[at]).iter().map(move |s| (d, *s)))
            {
                let case = case(row, at, draw, site, project.path());
                if let Err(e) = contract_difftest::compile(&case) {
                    errors.push(format!("{}: {}", case.name, e.lines().next().unwrap_or("")));
                    break;
                }
            }
        }
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

#[test]
fn each_function_agrees_with_the_current_engine_as_recorded() {
    let actual = std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(ledger)
        .unwrap()
        .join()
        .unwrap();
    if let Some(path) = std::env::var_os("EXACT_CORE_CALLS_OUTPUT") {
        std::fs::write(path, &actual).unwrap();
    }
    super::ledger::check_ledger(&actual, include_str!("../calls.tsv")).unwrap();
}

/// The step a seed exchanges a function's for: the next roster function of its arity the
/// core evaluates (of fewer arguments where it is alone in its arity), the other callback
/// opcode for `map` and `filter`, and a constant for the one function of no argument.
fn exchange(f: Stdlib) -> (Opcode, u64, exact_core_eval::Step) {
    let wire = Stdlib::ALL.iter().position(|g| *g == f).unwrap() as u64;
    let step = |run, operand| exact_core_eval::Step {
        run,
        pc: 0,
        operand,
    };
    match f {
        Stdlib::Map => {
            let run = exact_core_eval::handler(Opcode::Filter).unwrap();
            return (Opcode::Map, 0, step(run, u64::MAX));
        }
        Stdlib::Filter => {
            let run = exact_core_eval::handler(Opcode::Map).unwrap();
            return (Opcode::Filter, 0, step(run, u64::MAX));
        }
        Stdlib::PerformanceNow => {
            let run = exact_core_eval::handler(Opcode::Number).unwrap();
            return (Opcode::Call, wire, step(run, 7f64.to_bits()));
        }
        _ => {}
    }
    let all = Stdlib::ALL;
    let at = wire as usize;
    let others = || {
        (1..all.len())
            .map(|i| all[(at + i) % all.len()])
            .filter(|g| exact_core_eval::calls::handler(*g).is_some())
    };
    // A function alone in its arity takes one of fewer arguments, which leaves the rest
    // of its own on the stack.
    let other = others()
        .find(|g| g.arity() == f.arity())
        .or_else(|| others().find(|g| g.arity() < f.arity()))
        .unwrap_or_else(|| panic!("{} has no function to exchange", f.name()));
    let run = exact_core_eval::calls::handler(other).unwrap();
    (Opcode::Call, wire, step(run, u64::MAX))
}

/// Every counted function loses its count when another function's step stands in for
/// its own, so no row of the ledger agrees without its function being evaluated.
#[test]
fn a_function_exchanged_for_another_is_refused() {
    let recorded = include_str!("../calls.tsv");
    let project = project();
    let mut missed = Vec::new();
    let mut seeded = 0;
    for row in ROSTER {
        let counted = recorded
            .lines()
            .any(|l| l.starts_with(&format!("{}\t", row.name)) && l.contains("\tagrees\t"));
        if !counted {
            continue;
        }
        let f = Stdlib::from_name(row.name).unwrap();
        EXCHANGE.with(|e| e.set(Some(exchange(f))));
        let first = function(row, project.path(), true).first;
        EXCHANGE.with(|e| e.set(None));
        seeded += 1;
        match first {
            Some(detail) => println!("SEED {} refused: {}", row.name, shortened(&detail)),
            None => missed.push(row.name),
        }
    }
    assert!(missed.is_empty(), "exchanged and still counted: {missed:?}");
    assert!(seeded > 0, "no counted function was seeded");
    println!("SEED functions exchanged and refused: {seeded}");
}

/// The rule the route verbs' count rests on, against the session without it: the hostless
/// session's own router link accepts a written router whose visit repeats a query
/// parameter or encodes a separator in a path parameter, and both engines refuse that
/// turn by their location table and keep the router they had.
#[test]
fn an_engine_refuses_a_written_router_its_location_table_refuses() {
    for url in ["/p/3?q=x&q=y", "/p/a%2Fb", "/p/2#frag"] {
        let source = format!(
            "{}component App\n  action take(v: string)\n    nav = push(nav, \"{url}\")\n  view\n    text top(nav).url input=take testId=\"take\"\n",
            World::Routes.prelude()
        );
        let plan = Plan::decode(&contract::compile(&source).unwrap().encode()).unwrap();
        let mut session = exact_core_link::boot(
            &plan,
            1,
            Default::default(),
            exact_core_plan::StyleColumn::Web,
        )
        .unwrap();
        let target = session.target("take").unwrap();
        let alone = session.dispatch(
            target,
            exact_plan::EventKind::Input,
            Some(exact_plan::Value::str("")),
        );
        assert!(alone.is_ok(), "{url}: the session alone: {alone:?}");
        let (mut core, mut interim) = engines(&plan).unwrap();
        let mut run = Run::default();
        open(&mut run, &mut core, &mut interim);
        let event = script::Event::Type("take".into(), String::new());
        let verdicts = (
            case_input(&mut core, &event),
            case_input(&mut interim, &event),
        );
        assert_eq!(
            verdicts.0,
            Ok((Verdict::Queued, Verdict::CommitRefused)),
            "{url}"
        );
        assert_eq!(verdicts.0, verdicts.1, "{url}");
        run.checkpoint("take", &mut core, &mut interim);
        assert!(run.other.is_none(), "{url}: {:?}", run.other);
        assert_eq!(core.engine.url(), "/", "{url}");
    }
}

/// A case counts only when its document opens. This form's initializer traps on every
/// draw: that program is compared and is no case, and the program with a valid initializer
/// opens, reaches both handlers and is refused in them by `range`'s trap. With `range`'s
/// step exchanged for one that traps otherwise, both programs still refuse where the
/// current engine does, and neither agrees.
#[test]
fn a_case_counts_only_when_its_document_opens() {
    let project = project();
    let row = ROSTER.iter().find(|r| r.name == "range").unwrap();
    let at = row
        .forms
        .iter()
        .position(|f| matches!(f, Form::Show(e) if e.starts_with("range(65537)")))
        .unwrap();
    let upper = exact_core_eval::calls::handler(Stdlib::ToUpperCase).unwrap();
    let wire = Stdlib::ALL
        .iter()
        .position(|f| *f == Stdlib::Range)
        .unwrap() as u64;
    let other = exact_core_eval::Step {
        run: upper,
        pc: 0,
        operand: u64::MAX,
    };
    for draw in 0..DRAWS {
        let boot = case(row, at, draw, Site::Boot, project.path());
        let turn = case(row, at, draw, Site::Turn, project.path());
        assert_eq!(judge(&boot).verdict(), Ok(false), "{}", boot.name);
        assert_eq!(judge(&turn).verdict(), Ok(true), "{}", turn.name);
        EXCHANGE.with(|e| e.set(Some((Opcode::Call, wire, other.clone()))));
        let seeded = [judge(&boot).verdict(), judge(&turn).verdict()];
        EXCHANGE.with(|e| e.set(None));
        for found in seeded {
            let detail = found.unwrap_err();
            assert!(
                detail.contains("expected") && detail.contains("IterationLimit"),
                "{detail}"
            );
        }
    }
    let tally = function(row, project.path(), false);
    assert_eq!(tally.first, None);
    assert_eq!(tally.cases, tally.agree);
    assert!(tally.closed >= DRAWS as usize);
    assert_eq!(
        tally.cases + tally.closed,
        row.forms.len() * 2 * DRAWS as usize
    );
}

/// A refusal is compared by its kind. In this program the action writes a router whose
/// visit repeats a query parameter: the current engine's VM produces the router, and the
/// location table refuses it. With the core's refusal reported as one of the slot's type,
/// the turn is still refused on both engines, and the program no longer agrees.
#[test]
fn a_refusal_of_another_kind_does_not_agree() {
    let project = project();
    let row = ROSTER.iter().find(|r| r.name == "push").unwrap();
    let case = case(row, 0, 5, Site::Boot, project.path());
    assert_eq!(case.name, "push/0/5");
    let judged = judge(&case);
    assert_eq!(judged.verdict(), Ok(true));
    assert_eq!(judged.expected, [false, true, false]);
    MISREPORTED.set(true);
    let seeded = judge(&case);
    MISREPORTED.set(false);
    let detail = seeded.failure.unwrap();
    assert!(
        detail.contains("core SlotType(\"nav\"), expected Location"),
        "{detail}"
    );
}

/// A program the core refuses at admission opens no document, so it is no case. Every
/// program of `frame` is refused by that function's admission key before either engine
/// opens: the function has no case, keeps its refusal and is not counted.
#[test]
fn a_program_refused_at_admission_is_no_case() {
    let project = project();
    let row = ROSTER.iter().find(|r| r.name == "frame").unwrap();
    let tally = function(row, project.path(), false);
    assert_eq!(tally.cases, 0);
    assert_eq!(tally.agree, 0);
    assert_eq!(tally.closed, DRAWS as usize);
    let refusal = "frame/0/0: refused stdlib.frame";
    assert_eq!(tally.first.as_deref(), Some(refusal));
    let recorded = include_str!("../calls.tsv");
    let line = format!("frame\t0\t0\t{DRAWS}\trefused\t{refusal}");
    assert!(recorded.lines().any(|l| l == line), "{line}");
    let uncounted = recorded.lines().find(|l| l.starts_with("not counted\t"));
    let uncounted = uncounted.expect("the functions not counted are listed");
    assert!(uncounted.split('\t').any(|name| name == "frame"));
}
