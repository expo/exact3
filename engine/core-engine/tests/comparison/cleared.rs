//! A value the current engine clears is cleared by the core too, and journalled where
//! the current engine journals it (LLP 1190 C4).
//!
//! The kinds are the current runner's own: its rule for a property value refuses a value
//! that is not of the property's kind (a string property takes a string or a number, a
//! boolean a boolean, an integer a finite whole number its 64 bits hold, a float a
//! number), and the runner then clears the property, journals the refusal and commits the
//! rest of the turn. Each case binds one property to a value of its kind that one action
//! replaces with another value, in the action that also writes a sibling label, and
//! replaces back: the two hosts' scenes, the carried columns against the kernel's
//! properties, and the invalid-value lines of the two journals are compared after each.
use super::properties::{bound, carried, subject};
use super::*;
use contract_difftest::script::Event as Input;
use exact_plan::{asm::Asm, builder::PlanBuilder, Opcode, SlotsId};
use exact_scene_schema::{PropId, PropKind};

/// What one branch of a binding leaves as its value.
#[derive(Clone, Copy, Debug)]
enum Push {
    Bool(bool),
    Number(f64),
    Word(&'static str),
    None,
    Unit,
    List,
}

/// Every value a case replaces a property's own with: one of each kind the plan's
/// values have, and each number the runner's integer rule tells apart.
const PUSHES: [Push; 10] = [
    Push::Bool(false),
    Push::Number(3.),
    Push::Number(3.5),
    Push::Number(1e300),
    Push::Number(-4.),
    Push::Word("b"),
    Push::Word(""),
    Push::None,
    Push::Unit,
    Push::List,
];

fn source(row: &str) -> String {
    format!(
        "component App\n  state f = false\n  state label = \"old\"\n  action go\n    f = not f\n    label = \"new\"\n  view\n    column\n      button \"Go\" press=go testId=\"go\"\n      text label testId=\"label\"\n      {row} testId=\"row\"\n"
    )
}

/// The plan with `prop` on the row: `first` while `f` is false, `second` while it is true.
fn switched(row: &str, prop: PropId, first: Push, second: Push) -> Plan {
    let base = contract::compile(&source(row)).unwrap();
    let base = Plan::decode(&base.encode()).unwrap();
    let node = subject(&base, "row");
    let mut b = PlanBuilder::from_plan(Plan::decode(&base.encode()).unwrap());
    let f = (base.slots.iter()).position(|s| base.str(s.name) == "f");
    let mut asm = Asm::new();
    let (other, end) = (asm.label(), asm.label());
    let mut push = |asm: &mut Asm, value: Push| match value {
        Push::Bool(on) => drop(asm.bool(on)),
        Push::Number(n) => drop(asm.number(n)),
        Push::Word(word) => drop(asm.str(b.str(word))),
        Push::None => drop(asm.simple(Opcode::None)),
        Push::Unit => drop(asm.simple(Opcode::Unit)),
        Push::List => drop(asm.list(0)),
    };
    asm.load_slot(SlotsId(f.unwrap() as u32))
        .jump_if_false(other);
    push(&mut asm, second);
    asm.jump(end).place(other);
    push(&mut asm, first);
    asm.place(end);
    let expr = b.code(asm);
    bound(b, node, prop, expr)
}

/// The properties an invalid-value line of a journal names, in order.
fn invalid(lines: Vec<String>) -> Vec<String> {
    let named = |line: &String| {
        let rest = line.split_once("invalid ")?.1;
        line.ends_with("; unset")
            .then(|| rest.split(' ').next().unwrap_or_default().to_owned())
    };
    lines.iter().filter_map(named).collect()
}

/// One case: the row's property given `first`, then `second` by the action that also
/// writes the label, then `first` again. Every difference between the two hosts, and
/// the label the core's host shows after the first press.
fn case(row: &str, prop: PropId, first: Push, second: Push) -> Result<Vec<String>, String> {
    use exact_scene::Side;
    let plan = switched(row, prop, first, second);
    match exact_core_link::admit(&plan) {
        Ok(a) if a.missing.is_empty() => {}
        Ok(a) => return Err(format!("refused: {:?}", a.missing.keys())),
        Err(e) => return Err(format!("refused: {e}")),
    }
    let mut run = Run::default();
    let (mut core, mut interim) = hosts(&plan, false)?;
    open(&mut run, &mut core, &mut interim);
    let mut found = vec![];
    found.extend(carried(&core, &interim).map(|d| format!("open\t{d}")));
    for press in 0..2 {
        let step = format!("press {press}");
        let input = Input::Tap("go".into());
        let verdicts = (
            case_input(&mut core, &input),
            case_input(&mut interim, &input),
        );
        run.compare(&step, "input verdicts", verdicts.0, verdicts.1);
        run.checkpoint(&step, &mut core, &mut interim);
        found.extend(carried(&core, &interim).map(|d| format!("{step}\t{d}")));
        let lines = [
            invalid(core.engine.journal_lines()),
            invalid(interim.engine.journal_lines()),
        ];
        if lines[0] != lines[1] {
            found.push(format!(
                "{step}\tjournal: core {:?}, interim {:?}",
                lines[0], lines[1]
            ));
        }
        let label = core.engine.sync(Question::Find {
            test_id: "label".into(),
        });
        let Ok(Answered::Node(Some(label))) = label else {
            return Err("the label is not shown".into());
        };
        let sides = core.scene.tables().sides;
        let text = exact_scene::Text::of(&sides).get(&u64::from(label));
        if text.map(|(_, text)| text.as_str()) != Some("new") {
            found.push(format!("{step}\tthe core's label is {text:?}"));
        }
    }
    found.extend(run.past_unit());
    Ok(found)
}

/// A value of the property's own kind, which the case starts from and returns to.
fn own(kind: PropKind) -> Push {
    match kind {
        PropKind::Str => Push::Word("a"),
        PropKind::Bool => Push::Bool(true),
        PropKind::Int => Push::Number(2.),
        PropKind::Float => Push::Number(2.5),
    }
}

/// The first property of each kind the core carries as a column, and the heading level,
/// which has a field of its own, each given every value in one action that also changes
/// a sibling label: the core clears what the current engine clears, journals what it
/// journals, holds what it holds, and the label is shown either way.
#[test]
fn a_value_the_current_engine_clears_is_cleared_and_journalled() {
    let first = |kind: PropKind| {
        let carried =
            |p: &PropId| p.kind() == kind && exact_core_plan::carried_kind(*p as u16).is_some();
        PropId::ALL.into_iter().find(carried).unwrap()
    };
    let kinds = [
        PropKind::Str,
        PropKind::Bool,
        PropKind::Int,
        PropKind::Float,
    ];
    let mut subjects: Vec<(&str, PropId)> = kinds
        .into_iter()
        .map(|kind| ("text \"row\"", first(kind)))
        .collect();
    subjects.push((
        "text \"row\" role=\"heading\"",
        PropId::AccessibilityHeadingLevel,
    ));
    // A string property with a field of its own takes the same rule as a carried one.
    for own in [PropId::AccessibilityLabel, PropId::Placeholder, PropId::Id] {
        subjects.push(("text \"row\"", own));
    }
    let mut wrong = vec![];
    let mut cases = 0;
    for (row, prop) in subjects {
        for second in PUSHES {
            // A whole level outside the scene's range is not cleared: the test that
            // follows states what each engine does with it.
            let held = matches!(second, Push::Number(n) if n.fract() == 0. && n < 1.);
            if prop == PropId::AccessibilityHeadingLevel && held {
                continue;
            }
            // A number given to a string property with a field of its own refuses its
            // turn, where the current engine shows its text: the formatter of numbers
            // is the columns' link's, and a product without columns does not hold it.
            let field = exact_core_plan::carried_kind(prop as u16).is_none();
            if field && prop.kind() == PropKind::Str && matches!(second, Push::Number(_)) {
                continue;
            }
            cases += 1;
            let ran = std::panic::catch_unwind(|| case(row, prop, own(prop.kind()), second));
            match ran {
                Ok(Ok(found)) if found.is_empty() => {}
                Ok(Ok(found)) => wrong.push(format!("{} {second:?}: {}", prop.name(), found[0])),
                Ok(Err(e)) => wrong.push(format!("{} {second:?}: {e}", prop.name())),
                Err(_) => wrong.push(format!("{} {second:?}: an engine panicked", prop.name())),
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {cases} cases differ: {wrong:#?}",
        wrong.len()
    );
}

/// A heading bound to a level one action sets to 7, 0 or -4 while it writes the label.
/// The current engine holds a whole level its integer rule takes and commits the turn,
/// and its publisher then refuses the scene, whose row has no such level: its host is
/// given neither the level nor the new label. The core refuses the turn, so its host
/// keeps a scene it was given, and no host is given the level.
#[test]
fn a_whole_heading_level_outside_one_to_six_reaches_no_host() {
    let row = "text \"row\" role=\"heading\"";
    let level = PropId::AccessibilityHeadingLevel;
    for outside in [7., 0., -4.] {
        let plan = switched(row, level, Push::Number(2.), Push::Number(outside));
        let mut run = Run::default();
        let (mut core, mut interim) = hosts(&plan, false).unwrap();
        open(&mut run, &mut core, &mut interim);
        let past = run.past_unit();
        assert!(past.is_empty(), "level {outside}: {past:?}");
        let input = Input::Tap("go".into());
        let verdicts = (
            case_input(&mut core, &input),
            case_input(&mut interim, &input),
        );
        assert_eq!(verdicts.0, Ok((Verdict::Queued, Verdict::CommitRefused)));
        assert_eq!(verdicts.1, Ok((Verdict::Queued, Verdict::Accepted)));
        assert_eq!(core.receive(), Ok(None), "level {outside}");
        let refused = interim.receive();
        assert!(refused.is_err(), "level {outside}: {refused:?}");
        let lines = (
            invalid(core.engine.journal_lines()),
            invalid(interim.engine.journal_lines()),
        );
        assert_eq!(lines, (vec![], vec![]), "level {outside}: nothing is unset");
    }
}

/// `aria-busy` bound to `true` on one branch and to none on the other. The switch clears
/// the state and commits the label the same action writes.
#[test]
fn a_binding_that_evaluates_to_none_clears_its_column() {
    let busy = PropId::AccessibilityBusy;
    let found = case("text \"row\"", busy, Push::Bool(true), Push::None);
    assert_eq!(found, Ok(vec![]));
}
