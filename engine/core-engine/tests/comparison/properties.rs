//! Every property of the kernel schema, on each node kind the core mounts, through the
//! core and the current engine (LLP 1190 C4).
//!
//! The properties are `PropId::ALL` and their kinds; none is named here. Each case adds one
//! binding to one node of a compiled plan: the property set by a literal of its kind, or
//! bound to a state cell of its kind that an edit changes twice. A string property is drawn
//! with a word no property knows and with the literal values the app plans give it, read
//! from their compiled plans. After the boot and after each input (a press and a typed
//! text at the node, and each edit) the two applied scenes are compared whole, with `Find`,
//! the turn journal and the released work, and each node's carried columns are compared
//! with the properties the current engine's kernel holds for it. A case the core's
//! admission refuses is counted with its keys. Each case that runs is also run without
//! its property, and the table counts the cases in which a host was given the property:
//! those whose scene or `Find` answers the property changed, for each engine's host.
//!
//! The subjects are the six node kinds and, each in a plan of its own, the nodes on which
//! the current engine's publisher writes what it writes on none of the six: a heading and
//! a progress bar (`SHOWN`). For every case the core refuses, the reference is run
//! alone, with and without the property, and the table counts those in which its host is
//! given the property. The table is recorded for the default catalogue; in every
//! catalogue an admitted case that differs fails, and a property the app plans use must be
//! admitted and agree in every case that runs or have its own admission key.
use super::*;
use contract_difftest::script::Event as Input;
use exact_kernel::{PropId, PropKind};
use exact_plan::{asm::Asm, builder::PlanBuilder, BindingKind, BindingsRow, SlotsId, Value};

/// One node of each kind the core mounts, each found by its test identifier, and the
/// edit that changes the three cells a bound property reads. The editing driver has
/// a fixed height so its independent text measurement does not contribute to the
/// geometry of the subject. The number takes a fraction at the first edit and a whole value at the second, so a bound integer is given a value
/// of another kind and then one of its own.
const SOURCE: &str = "component App\n  state v = \"a\"\n  state f = false\n  state n = 1\n  action edit(t: string)\n    v = t\n    f = !f\n    n = n + 0.5\n  action go\n    v = v\n  view\n    column\n      input value=v input=edit height=24 aria-label=\"Edit\" testId=\"edit\"\n      view testId=\"box\"\n        text \"in\"\n      text \"label\" testId=\"text\"\n      button press=go appearance=\"none\" testId=\"press\"\n        text \"go\"\n      button \"Go\" press=go testId=\"native\"\n      input value=v input=edit aria-label=\"Field\" testId=\"field\"\n      scroll height=40 testId=\"scroll\"\n        text \"more\"\n";
/// The node kinds the core mounts, each a subject of every property. The subjects the
/// publisher's own conditions add are `SHOWN`.
const SUBJECTS: [&str; 6] = ["box", "text", "press", "native", "field", "scroll"];

pub(super) fn subject(plan: &Plan, name: &str) -> usize {
    let named = |b: BindingsRow| {
        b.kind == BindingKind::Prop
            && b.id == PropId::TestId as u16
            && exact_core_plan::direct(plan.code(b.expr), exact_plan::Opcode::Str)
                .is_some_and(|s| plan.str(exact_plan::StrId(s)) == name)
    };
    let found = plan
        .nodes
        .iter()
        .position(|n| n.bindings.iter().any(|id| named(plan.binding(id))));
    found.unwrap_or_else(|| panic!("the plan names {name}"))
}

fn sets(plan: &Plan, node: usize, prop: PropId) -> bool {
    let n = plan.nodes.get(node).unwrap();
    n.bindings.iter().any(|id| {
        let b = plan.binding(id);
        b.kind == BindingKind::Prop && b.id == prop as u16
    })
}

/// How a case gives the property its value.
#[derive(Clone)]
enum Form {
    /// A literal of the property's kind; a string property's word is given.
    Literal(Option<String>),
    /// A literal `false`, for a boolean property.
    Off,
    /// Bound to the cell of the property's kind.
    Bound,
    /// A literal number, for a string property: the current engine's rule shows it as
    /// its text.
    Count,
    /// A valid whole count for the virtual window at boot.
    InitialCount,
}

/// The plan with one more binding on `node`: `prop` in the given form.
fn drawn(base: &Plan, node: usize, prop: PropId, form: &Form) -> Plan {
    let mut b = PlanBuilder::from_plan(Plan::decode(&base.encode()).unwrap());
    let cell = |name: &str| {
        let at = (base.slots.iter()).position(|s| base.str(s.name) == name);
        SlotsId(at.unwrap() as u32)
    };
    let word = match form {
        Form::Literal(Some(word)) => word.as_str(),
        _ => "a",
    };
    let (slot, literal) = match prop.kind() {
        PropKind::Str => (cell("v"), Value::str(word)),
        PropKind::Bool => (cell("f"), Value::Bool(!matches!(form, Form::Off))),
        PropKind::Int => (cell("n"), Value::Number(2.)),
        PropKind::Float => (cell("n"), Value::Number(2.5)),
    };
    let expr = match form {
        Form::Bound => {
            let mut asm = Asm::new();
            asm.load_slot(slot);
            b.code(asm)
        }
        Form::Count => b.constant(&Value::Number(1.5e21)),
        Form::InitialCount => b.constant(&Value::Number(3.)),
        _ => b.constant(&literal),
    };
    bound(b, node, prop, expr)
}

/// The built plan with one more binding on `node`: `prop` given by `expr`, in place of
/// one the node has for the property.
pub(super) fn bound(b: PlanBuilder, node: usize, prop: PropId, expr: exact_plan::Code) -> Plan {
    replace_binding(b.finish().unwrap(), node, prop, Some(expr))
}

fn replace_binding(plan: Plan, node: usize, prop: PropId, expr: Option<exact_plan::Code>) -> Plan {
    with_binding(plan, node, BindingKind::Prop, prop as u16, expr)
}

pub(super) fn with_binding(
    mut plan: Plan,
    node: usize,
    kind: BindingKind,
    id: u16,
    expr: Option<exact_plan::Code>,
) -> Plan {
    let mut bindings = Vec::new();
    for (i, n) in plan.nodes.to_mut().iter_mut().enumerate() {
        let start = bindings.len() as u32;
        let held = (n.bindings.iter()).map(|id| plan.bindings.get(id.0 as usize).unwrap());
        // The drawn binding takes the place of one the node has for the property.
        let own = |b: &BindingsRow| i == node && b.kind == kind && b.id == id;
        bindings.extend(held.filter(|b| !own(b)));
        if let Some(expr) = expr.filter(|_| i == node) {
            bindings.push(BindingsRow {
                kind,
                id,
                expr,
                written: true,
            });
        }
        n.bindings = exact_plan::BindingsRange {
            start,
            len: bindings.len() as u32 - start,
        };
    }
    *plan.bindings.to_mut() = bindings;
    Plan::decode(&plan.encode()).unwrap()
}

/// The identity a host's scene gives the node `Find` resolves for a name; none is 0.
fn found<E: Engine + Deadlines>(host: &mut Host<E>, name: &str) -> u32 {
    let find = Question::Find {
        test_id: name.into(),
    };
    match host.engine.sync(find) {
        Ok(Answered::Node(Some(node))) => host.identities.get(node),
        _ => 0,
    }
}

/// A subject's place: the identity both hosts' scenes give its node, which every plan
/// drawn from the same base keeps, whatever the node is named.
fn place(base: &Plan, name: &str) -> u32 {
    let mut run = Run::default();
    let (mut core, mut interim) = hosts(base, false).unwrap();
    open(&mut run, &mut core, &mut interim);
    let at = found(&mut core, name);
    assert!(at != 0 && at == found(&mut interim, name), "{name}");
    at
}

/// An input at the node a host holds at a place, for a case whose subject has no name.
fn placed_input<E: Engine + Deadlines>(
    host: &mut Host<E>,
    at: u32,
    input: &Input,
) -> Result<(Verdict, Verdict), Verdict> {
    let node = (host.identities.map().into_iter()).find(|(_, place)| *place == at);
    let Some((node, _)) = node else {
        return Err(Verdict::Dropped);
    };
    Ok(host.send(match input {
        Input::Type(_, text) => Event::Text {
            node,
            text: text.clone(),
        },
        _ => Event::Press { node },
    }))
}

#[path = "properties/numbers.rs"]
mod numbers;
#[path = "properties/words.rs"]
mod words;
pub(super) use words::authored;

/// Dedicated string fields that a host may leave out of its scene.
const RETAINED: [(PropId, exact_core::scene_delta::StringProperty); 7] = {
    use exact_core::scene_delta::StringProperty as S;
    [
        (PropId::NavigationBar, S::NavigationBar),
        (PropId::Href, S::Href),
        (PropId::Placeholder, S::Placeholder),
        (PropId::Id, S::Id),
        (PropId::NavigationKey, S::NavigationKey),
        (PropId::NavigationBack, S::NavigationBack),
        (PropId::NavigationScroll, S::NavigationScroll),
    ]
};

/// Each node's carried columns in the core against the properties the current engine's
/// kernel holds for the same node, for every property the core carries as a column.
pub(super) fn carried(core: &Host<CoreEngine>, interim: &Host<Interim>) -> Option<String> {
    let mut held = [BTreeMap::new(), BTreeMap::new()];
    for item in core.scene.tables().items {
        let mut columns = core.engine.carried(item.node.node);
        let strings = match core
            .engine
            .retained_strings(item.node.node, &RETAINED.map(|(_, f)| f))
        {
            Ok(values) => values,
            Err(e) => return Some(format!("read retained fields: {e:?}")),
        };
        columns.extend(
            RETAINED
                .iter()
                .zip(strings)
                .filter_map(|((id, _), v)| Some((*id as u16, v?))),
        );
        columns.sort();
        if !columns.is_empty() {
            held[0].insert(core.identities.get(item.node.node), columns);
        }
    }
    let kernel = interim.engine.kernel()?;
    for item in interim.scene.tables().items {
        let Some(node) = kernel.node(item.node.node) else {
            continue;
        };
        let shown = |value: &exact_kernel::PropValue| match value {
            exact_kernel::PropValue::Str(s) => s.to_string(),
            exact_kernel::PropValue::Bool(b) => b.to_string(),
            exact_kernel::PropValue::Int(n) => n.to_string(),
            exact_kernel::PropValue::Float(n) => format!("{n:?}"),
        };
        let mut columns: Vec<(u16, String)> = (node.props.iter())
            .filter(|(id, _)| {
                exact_core_plan::carried_kind(*id as u16).is_some()
                    || RETAINED.iter().any(|(prop, _)| prop == id)
            })
            .map(|(id, value)| (id as u16, shown(value)))
            .collect();
        columns.sort();
        if !columns.is_empty() {
            held[1].insert(interim.identities.get(item.node.node), columns);
        }
    }
    let [core, interim] = held;
    (core != interim).then(|| format!("carried columns: core {core:?}, interim {interim:?}"))
}

enum Case {
    Refused(Vec<String>),
    Ran(Run),
}

/// The comparison's hosts, the core's with every link and, where one is given, a column
/// link in place of the product's.
fn linked(
    plan: &Plan,
    columns: Option<Columns>,
) -> Result<(Host<CoreEngine>, Host<Interim>), String> {
    let Some(columns) = columns else {
        return hosts(plan, false);
    };
    let links = exact_core_plan::Links {
        columns: Some(Box::leak(Box::new(columns))),
        ..exact_core_link::DYNAMIC
    };
    let core = CoreEngine::selected(plan, 7, measured(), links)
        .map_err(|e| format!("core constructor: {e}"))?;
    Ok((Host::new(core, plan), reference_host(plan)?))
}

fn case(plan: &Plan, name: &str, edits: [&str; 2], columns: Option<Columns>) -> Case {
    case_at(plan, name, None, edits, columns)
}

/// A case whose subject takes its inputs by name, or at its place where the case draws
/// its test identifier.
fn case_at(
    plan: &Plan,
    subject: &str,
    placed: Option<u32>,
    edits: [&str; 2],
    columns: Option<Columns>,
) -> Case {
    match exact_core_link::admit(plan) {
        Ok(a) if a.missing.is_empty() => {}
        Ok(a) => return Case::Refused(a.missing.keys().cloned().collect()),
        Err(e) => return Case::Refused(vec![e]),
    }
    let mut run = Run::default();
    let (mut core, mut interim) = match linked(plan, columns) {
        Ok(pair) => pair,
        Err(e) => {
            run.difference("construct", e);
            return Case::Ran(run);
        }
    };
    open(&mut run, &mut core, &mut interim);
    if let Some(d) = carried(&core, &interim) {
        run.difference("open", d);
    }
    let name = || subject.to_owned();
    let inputs = [
        (true, Input::Tap(name())),
        (false, Input::Type("edit".into(), edits[0].into())),
        (true, Input::Tap(name())),
        (true, Input::Type(name(), "bb".into())),
        (false, Input::Type("edit".into(), edits[1].into())),
    ];
    for (i, (own, input)) in inputs.iter().enumerate() {
        let step = format!("{i} {}", input.label());
        let verdicts = match placed.filter(|_| *own) {
            Some(at) => (
                placed_input(&mut core, at, input),
                placed_input(&mut interim, at, input),
            ),
            None => (
                case_input(&mut core, input),
                case_input(&mut interim, input),
            ),
        };
        run.compare(&step, "input verdicts", verdicts.0, verdicts.1);
        run.checkpoint(&step, &mut core, &mut interim);
        if let Some(d) = carried(&core, &interim) {
            run.difference(&step, d);
        }
    }
    Case::Ran(run)
}

#[derive(Default)]
struct Row {
    /// Equal, unit, differs, refused by both at boot, refused by the core's admission.
    counts: [usize; 5],
    keys: std::collections::BTreeSet<String>,
    detail: Option<String>,
    stacks: Vec<String>,
    /// The cases in which the core's host, and the reference's, was given the property.
    given: [usize; 2],
    /// The cases the core's admission refuses in which the reference's host is given the
    /// property.
    refused_given: usize,
    /// The cases on a subject whose plan the core's admission refuses without the
    /// property too: the subject's refusal, not the property's.
    subject_refused: usize,
}

type Columns = exact_core_plan::ColumnLink;

/// The subjects on which the current engine's publisher writes what it writes on no node
/// kind above, each in a plan of its own, read from the publisher's conditions: it writes
/// a level only for a node whose role is `heading`, and reads `value` over `max` as a
/// progress value only for a `progress` node. The core admits the progress bar and
/// refuses a timed one (`start` or `end`) by name, and the table counts the cases in
/// which the reference's host is given a refused property.
const SHOWN: [(&str, &str); 2] = [
    (
        "heading",
        "text \"Heading\" role=\"heading\" testId=\"heading\"",
    ),
    (
        "progress",
        "progress value=\"25\" max=\"100\" testId=\"progress\"",
    ),
];

/// A plan of one such subject beside the field whose edits change the three cells.
fn shown_source(row: &str) -> String {
    format!(
        "component App\n  state v = \"a\"\n  state f = false\n  state n = 1\n  action edit(t: string)\n    v = t\n    f = !f\n    n = n + 0.5\n  view\n    column\n      input value=v input=edit height=24 aria-label=\"Edit\" testId=\"edit\"\n      {row}\n"
    )
}

/// What the reference's host is given at each checkpoint of a case, with no core beside
/// it: for a plan the core's admission refuses.
fn reference_alone(
    plan: &Plan,
    subject: &str,
    placed: Option<u32>,
    edits: [&str; 2],
) -> Option<Vec<u64>> {
    let mut host = reference_host(plan).ok()?;
    host.engine.open("/").ok()?;
    let mut seen = vec![];
    let mut checkpoint = |host: &mut Host<Interim>| {
        let published = matches!(host.receive(), Ok(Some(_)));
        seen.push(given(&observe(host, published)));
    };
    checkpoint(&mut host);
    let name = || subject.to_owned();
    let inputs = [
        (true, Input::Tap(name())),
        (false, Input::Type("edit".into(), edits[0].into())),
        (true, Input::Tap(name())),
        (true, Input::Type(name(), "bb".into())),
        (false, Input::Type("edit".into(), edits[1].into())),
    ];
    for (own, input) in &inputs {
        let _ = match placed.filter(|_| *own) {
            Some(at) => placed_input(&mut host, at, input),
            None => case_input(&mut host, input),
        };
        checkpoint(&mut host);
    }
    Some(seen)
}

/// Each property's cases, run with the product's column link or with the one given.
fn drawn_rows(
    props: &[PropId],
    authored: &BTreeMap<u16, Vec<String>>,
    columns: Option<Columns>,
) -> Vec<(PropId, Row)> {
    let compile = |source: &str| {
        let plan = contract::compile(source).ok()?;
        Some(Plan::decode(&plan.encode()).unwrap())
    };
    let admitted = |plan: &Plan| exact_core_link::admit(plan).is_ok_and(|a| a.missing.is_empty());
    // Each subject: its name, its plan's source, its node and, where the plan is
    // admitted, its place.
    let mut subjects = vec![];
    let kinds = SUBJECTS.map(|name| (name, SOURCE.to_owned()));
    let shown = SHOWN
        .into_iter()
        .chain([
            (
                "image",
                "image \"/asset.png\" width=20 height=20 alt=\"Image\" testId=\"image\"",
            ),
            ("list", "list listStyle=\"none\" virtualized=true height=96 width=160 testId=\"list\"\n        for i in range(24) key=i\n          view height=24"),
            (
                "menu",
                "column id=\"options\" role=\"menu\" testId=\"menu\"\n        text \"Choice\"",
            ),
        ])
        .map(|(name, row)| (name, shown_source(row)));
    for (name, source) in kinds.into_iter().chain(shown) {
        let base = compile(&source)
            .unwrap_or_else(|| panic!("{name}: {:?}", contract::compile(&source).err()));
        let at = admitted(&base).then(|| place(&base, name));
        subjects.push((name, source, subject(&base, name), at, base));
    }
    let mut rows = Vec::new();
    let mut plain_runs = BTreeMap::new();
    let mut plain_alone = BTreeMap::new();
    let mut worded = BTreeMap::new();
    for &prop in props {
        let mut row = Row::default();
        let mut differing_forms = std::collections::BTreeSet::new();
        let words = authored.get(&(prop as u16)).cloned().unwrap_or_default();
        let words = if prop.kind() == PropKind::Str {
            words
        } else {
            vec![]
        };
        // The forms: the unknown word literal and bound, each authored word literal,
        // the authored words bound in turn, and a boolean set off.
        let plain = || ["b".to_owned(), "c".to_owned()];
        let mut forms: Vec<(Form, Option<String>, [String; 2], bool)> = vec![
            (Form::Literal(None), None, plain(), false),
            (Form::Bound, None, plain(), false),
        ];
        for word in &words {
            forms.push((Form::Literal(Some(word.clone())), None, plain(), true));
        }
        if let Some(first) = words.first() {
            let next = |i: usize| words[i % words.len()].clone();
            forms.push((Form::Bound, Some(first.clone()), [next(1), next(2)], true));
        }
        if prop == PropId::InitialItemCount {
            forms.push((Form::InitialCount, None, plain(), false));
        }
        if prop.kind() == PropKind::Bool {
            forms.push((Form::Off, None, plain(), false));
        }
        if prop.kind() == PropKind::Str {
            forms.push((Form::Count, None, plain(), false));
        }
        for (name, source, node, at, base) in &subjects {
            let (name, node) = (*name, *node);
            if name == "menu" && prop != PropId::Popover
                || name == "image" && prop != PropId::ImageSource
                || name == "list"
                    && !matches!(
                        prop,
                        PropId::Virtualized | PropId::ReachMargin | PropId::InitialItemCount
                    )
            {
                continue;
            }
            // A subject whose identifier is the property drawn takes its inputs at its
            // place; a property the subject has already is replaced.
            let placed = at.filter(|_| prop == PropId::TestId);
            for (form, word, edits, real) in &forms {
                // A form bound to the authored words starts its cell at the first.
                let own = match word {
                    Some(word) => {
                        let key = (source.clone(), word.clone());
                        let plan = worded.entry(key).or_insert_with(|| {
                            let cell = format!("state v = {word:?}");
                            compile(&source.replacen("state v = \"a\"", &cell, 1))
                        });
                        match plan {
                            Some(plan) => Some(&*plan),
                            None => continue,
                        }
                    }
                    None => None,
                };
                let without = own.unwrap_or(base);
                let plan = drawn(without, node, prop, form);
                let edits = [edits[0].as_str(), edits[1].as_str()];
                let ran = std::panic::catch_unwind(|| case_at(&plan, name, placed, edits, columns));
                let key = || (name, without.encode(), edits.map(str::to_owned));
                if let Ok(Case::Ran(run)) = &ran {
                    // The same inputs on the plan without the property; a subject whose
                    // plan is refused without it has no such run.
                    let plain = plain_runs.entry(key()).or_insert_with(|| {
                        match case(without, name, edits, columns) {
                            Case::Ran(run) => Some(run.given),
                            Case::Refused(_) => None,
                        }
                    });
                    for host in 0..2 {
                        let at = |given: &Vec<[u64; 2]>| -> Vec<u64> {
                            given.iter().map(|step| step[host]).collect()
                        };
                        let changed = plain.as_ref().is_some_and(|p| at(&run.given) != at(p));
                        row.given[host] += usize::from(changed);
                    }
                }
                if let Ok(Case::Refused(_)) = &ran {
                    // What the reference's host is given of a property the core refuses.
                    let alone = |plan: &Plan| {
                        let plan = Plan::decode(&plan.encode()).unwrap();
                        let ran = std::panic::catch_unwind(move || {
                            reference_alone(&plan, name, placed, edits)
                        });
                        ran.ok().flatten()
                    };
                    let plain = plain_alone.entry(key()).or_insert_with(|| alone(without));
                    let with = alone(&plan);
                    row.refused_given += usize::from(with.is_some() && with != *plain);
                }
                let shape = match form {
                    Form::Literal(None) => "literal".to_owned(),
                    Form::Literal(Some(word)) => format!("literal {word:?}"),
                    Form::Off => "off".into(),
                    Form::Count => "literal number".into(),
                    Form::InitialCount => "initial row count".into(),
                    Form::Bound if *real => "bound to authored words".into(),
                    Form::Bound => "bound".into(),
                };
                let mut differs = |detail: String| {
                    row.counts[2] += 1;
                    // Every differing case is held whole in the sums' record, keyed by
                    // the digest of its form.
                    let form = contract::plan_digest(shape.as_bytes());
                    row.stacks
                        .push(format!("{name}\t{}\t{form}\t{detail}", prop.name()));
                    if differing_forms.insert(shape.clone()) {
                        println!("difference {} {name} {shape}: {detail}", prop.name());
                    }
                    if row.detail.as_deref().is_none_or(|d| d == words::INTRINSIC) {
                        row.detail = Some(format!("{name} {shape}: {detail}"));
                    }
                };
                match ran {
                    Ok(Case::Refused(_)) if at.is_none() => row.subject_refused += 1,
                    Ok(Case::Refused(keys)) => {
                        row.counts[4] += 1;
                        row.keys.extend(keys);
                    }
                    Ok(Case::Ran(run))
                        if matches!(
                            (name, prop, form),
                            ("text", PropId::Text, Form::Literal(_))
                                | ("field", PropId::SemanticTag, Form::Literal(_))
                        ) && run.summed.is_some()
                            && run.other.is_none() =>
                    {
                        let Form::Literal(word) = form else {
                            unreachable!()
                        };
                        row.stacks
                            .push(words::stack_line("fixed", prop, word.as_deref(), &run));
                        words::checked_stack(&plan);
                        row.counts[2] += 1;
                        row.detail.get_or_insert_with(|| words::INTRINSIC.into());
                    }
                    Ok(Case::Ran(run)) if run.class() == 2 => differs(run.past_detail().unwrap()),
                    Ok(Case::Ran(run)) => row.counts[run.class()] += 1,
                    Err(_) => differs("an engine panicked".into()),
                }
            }
        }
        rows.push((prop, row));
    }
    rows
}

fn table() -> (String, Vec<(PropId, Row)>) {
    let used: std::collections::BTreeSet<&str> = ledger::plan_census()
        .lines()
        .filter_map(|l| l.strip_prefix("used\tprop."))
        .filter_map(|l| l.split('\t').next())
        .collect();
    let words = authored();
    for p in PropId::ALL {
        if let Some(words) = words.get(&(p as u16)) {
            println!("draws {} {} words", p.name(), words.len());
        }
    }
    let mut rows = drawn_rows(&PropId::ALL, &words, None);
    for (prop, row) in &mut rows {
        if matches!(prop.kind(), PropKind::Int | PropKind::Float) {
            numbers::draw(*prop, row);
        }
    }
    let mut stacks = words::intrinsic(&words[&(PropId::Text as u16)], |prop, class, given| {
        let (_, row) = rows.iter_mut().find(|(p, _)| *p == prop).unwrap();
        row.counts[class] += 1;
        if class == 2 {
            row.detail.get_or_insert_with(|| words::INTRINSIC.into());
        }
        for (total, observed) in row.given.iter_mut().zip(given) {
            *total += usize::from(observed);
        }
    });
    for (_, row) in &mut rows {
        stacks.append(&mut row.stacks);
    }
    stacks.sort_unstable();
    for pair in stacks.windows(2) {
        assert!(
            pair[0].split('\t').take(3).ne(pair[1].split('\t').take(3)),
            "two property draws have the same layout, property and literal: {}",
            pair[0]
        );
    }
    let sums = format!("# Layout, property, SHA-256 of the literal (or default; of the form for a case outside a summed stack), and each step and coordinate past the unit.\n{}\n", stacks.join("\n"));
    if let Some(dir) = std::env::var_os("EXACT_CORE_GENERATED_OUTPUT") {
        std::fs::write(Path::new(&dir).join("property-column-sums.tsv"), &sums).unwrap();
    }
    let mut out = String::from(
        "property\tkind\tused\tequal\tunit\tdiffers\tjoint_refusal\tkey_refusal\t\
         subject_refusal\thost\treference_host\trefused_host\tdetail\twords\n",
    );
    for (prop, row) in &rows {
        let [equal, unit, differs, joint, key] = row.counts;
        let keys: Vec<_> = row.keys.iter().map(String::as_str).collect();
        let detail = match &row.detail {
            Some(d) => d.replace(['\t', '\n'], " "),
            None => keys.join(" "),
        };
        writeln!(
            out,
            "{}\t{:?}\t{}\t{equal}\t{unit}\t{differs}\t{joint}\t{key}\t{}\t{}\t{}\t{}\t{detail}\t{}",
            prop.name(),
            prop.kind(),
            u8::from(used.contains(prop.name())),
            row.subject_refused,
            row.given[0],
            row.given[1],
            row.refused_given,
            words.get(&(*prop as u16)).map_or(0, Vec::len),
        )
        .unwrap();
    }
    if let Some(path) = std::env::var_os("EXACT_CORE_PROPERTIES_OUTPUT") {
        std::fs::write(path, &out).unwrap();
    }
    ledger::check_ledger(&sums, include_str!("../property-column-sums.tsv")).unwrap();
    (out, rows)
}

#[test]
fn the_window_properties_run_on_their_list_owner() {
    let owned = [
        PropId::Virtualized,
        PropId::InitialItemCount,
        PropId::ReachMargin,
    ];
    for (prop, row) in drawn_rows(&owned, &authored(), None) {
        assert!(
            row.counts[0] + row.counts[1] > 0,
            "{}: {:?}",
            prop.name(),
            row.keys
        );
        assert_eq!(row.counts[2], 0, "{}: {:?}", prop.name(), row.detail);
    }
}

#[cfg(exact_native)]
#[test]
fn native_keyword_columns_refuse_numbers_at_admission() {
    let base = contract::compile(SOURCE).unwrap();
    for (name, prop, word) in [
        ("box", PropId::ViewportFit, "cover"),
        ("field", PropId::InputMode, "numeric"),
        ("field", PropId::Autocapitalize, "words"),
        ("field", PropId::EnterKeyHint, "next"),
        ("field", PropId::Autocomplete, "email"),
    ] {
        let node = subject(&base, name);
        let keyword = drawn(&base, node, prop, &Form::Literal(Some(word.into())));
        assert!(exact_core_link::admit(&keyword).unwrap().missing.is_empty());

        let number = drawn(&base, node, prop, &Form::Count);
        assert_eq!(
            exact_core_link::admit(&number).unwrap().missing,
            BTreeMap::from([(format!("value.prop.{}", prop.name()), 1)])
        );
    }
}

#[test]
fn every_schema_property_agrees_on_each_node_kind() {
    let (actual, rows) = std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(table)
        .unwrap()
        .join()
        .unwrap();
    let used: Vec<&str> = (actual.lines().skip(1))
        .filter(|l| l.split('\t').nth(2) == Some("1"))
        .filter_map(|l| l.split('\t').next())
        .collect();
    let mut owed = vec![];
    let mut wrong = vec![];
    // A property agrees only with a case that ran: the used properties that agree in
    // every case that ran, those of them no case of which is refused, and those of them
    // a host was given in a case.
    let (mut agree, mut carried, mut given) = (0, 0, vec![]);
    for (prop, row) in &rows {
        let [equal, unit, differs, _, key] = row.counts;
        let ran = equal + unit;
        let name = prop.name();
        if differs != 0 && row.detail.as_deref() != Some(words::INTRINSIC) {
            wrong.push(format!(
                "{name}: {}",
                row.detail.clone().unwrap_or_default()
            ));
        }
        if used.contains(&name) {
            if differs == 0 && ran > 0 {
                agree += 1;
                if row.given[0] > 0 {
                    given.push(name);
                }
            }
            if differs == 0 && key == 0 && ran > 0 {
                carried += 1;
            }
            if ran == 0
                && (key == 0
                    || !row.keys.contains(&format!("prop.{name}"))
                        && !row.keys.contains(&format!("value.prop.{name}")))
            {
                owed.push(name);
            }
        }
    }
    let all = |f: &dyn Fn(&Row) -> bool| rows.iter().filter(|(_, r)| f(r)).count();
    let ran = |r: &Row| r.counts[0] + r.counts[1] > 0;
    println!(
        "properties: of {} used, {agree} agree in every case that ran, each with at least \
         one, {carried} of them with no case refused, and a host is given {} of them: \
         {given:?}; of the schema's {}, {} agree in every case, {} differ in a case and {} \
         have a case the core refuses",
        used.len(),
        given.len(),
        rows.len(),
        all(&|r| r.counts[2] == 0 && r.counts[4] == 0 && ran(r)),
        all(&|r| r.counts[2] != 0),
        all(&|r| r.counts[2] == 0 && r.counts[4] != 0),
    );
    // The recount over the used properties: given to a host and agreeing, held and
    // given to no host, differing, and refused in every case; and of the held, those the
    // reference's host is given only on a subject the core's admission refuses.
    let mut recount: [Vec<&str>; 4] = Default::default();
    let mut refused_where_given = vec![];
    for (prop, row) in rows.iter().filter(|(prop, _)| used.contains(&prop.name())) {
        let [equal, unit, differs, ..] = row.counts;
        let class = match (differs, equal + unit, row.given[0]) {
            (1.., ..) => 2,
            (0, 0, _) => 3,
            (0, _, 1..) => 0,
            _ => 1,
        };
        recount[class].push(prop.name());
        if class == 1 && row.refused_given > 0 {
            refused_where_given.push(prop.name());
        }
    }
    println!(
        "recount: of {} used, {} are given to a host and agree: {:?}; {} are held and \
         given to no host; {} differ: {:?}; {} are refused in every case: {:?}; of the \
         held, the reference's host is given {} on a subject the core refuses: {:?}",
        used.len(),
        recount[0].len(),
        recount[0],
        recount[1].len(),
        recount[2].len(),
        recount[2],
        recount[3].len(),
        recount[3],
        refused_where_given.len(),
        refused_where_given,
    );
    assert!(wrong.is_empty(), "admitted properties differ: {wrong:#?}");
    // A property that agrees in every case is given to both hosts in the same cases.
    let uneven = |(prop, row): &&(PropId, Row)| {
        (row.counts[2] == 0 && row.given[0] != row.given[1]).then(|| prop.name())
    };
    let uneven: Vec<_> = rows.iter().filter_map(|row| uneven(&row)).collect();
    assert!(uneven.is_empty(), "given to one host only: {uneven:?}");
    assert!(
        owed.is_empty(),
        "{} used properties have no agreeing case or admission refusal by name: {owed:?}",
        owed.len()
    );
    if exact_core_plan::CATALOGUE.is_empty() {
        ledger::check_ledger(&actual, include_str!("../properties.tsv")).unwrap();
    }
}

/// A property counts as agreeing only with generated cases that exercise it: every row
/// of the recorded table has a case, and a row no case of which ran or was refused is
/// not a property that agrees.
#[test]
fn a_property_agrees_only_with_cases_that_ran() {
    for line in include_str!("../properties.tsv").lines().skip(1) {
        let fields: Vec<_> = line.split('\t').collect();
        let cases: usize = (fields[3..8].iter())
            .map(|count| count.parse::<usize>().unwrap())
            .sum();
        assert!(cases > 0, "{}: no generated case", fields[0]);
    }
}

/// A subject's test identifier replaced by a drawn one: on both hosts `Find` loses the old
/// name and resolves the new one at the subject's place, and a bound one follows its
/// cell from the first word to the next.
#[test]
fn a_replaced_test_identifier_is_found_by_its_new_name_alone() {
    let base = contract::compile(SOURCE).unwrap();
    let base = Plan::decode(&base.encode()).unwrap();
    for name in SUBJECTS {
        let at = place(&base, name);
        for (form, next) in [(Form::Literal(None), "a"), (Form::Bound, "b")] {
            let plan = drawn(&base, subject(&base, name), PropId::TestId, &form);
            let mut run = Run::default();
            let (mut core, mut interim) = hosts(&plan, false).unwrap();
            open(&mut run, &mut core, &mut interim);
            let names = |core: &mut Host<CoreEngine>, interim: &mut Host<Interim>| {
                [name, "a", "b"].map(|word| (found(core, word), found(interim, word)))
            };
            assert_eq!(names(&mut core, &mut interim), [(0, 0), (at, at), (0, 0)]);
            let input = Input::Type("edit".into(), "b".into());
            let verdicts = (
                case_input(&mut core, &input),
                case_input(&mut interim, &input),
            );
            run.compare("edit", "input verdicts", verdicts.0, verdicts.1);
            run.checkpoint("edit", &mut core, &mut interim);
            let after = names(&mut core, &mut interim);
            let expected = if next == "a" {
                [(0, 0), (at, at), (0, 0)]
            } else {
                [(0, 0), (0, 0), (at, at)]
            };
            assert_eq!(after, expected, "{name} {next}");
            assert!(run.other.is_none(), "{name}: {:?}", run.other);
        }
    }
}

/// The first property of the schema the core carries as a column of `kind`.
fn first_carried(kind: PropKind) -> PropId {
    let carried = |p: &PropId| exact_core_plan::carried_kind(*p as u16).is_some();
    let found = PropId::ALL
        .into_iter()
        .find(|p| p.kind() == kind && carried(p));
    found.expect("a carried property of each kind")
}

/// Each rule of the carried columns against a link seeded with its defect: the comparison
/// that passes on the product's link refuses each, by the scene or by the columns
/// themselves, and by nothing else on a property the seed does not reach.
#[test]
fn the_comparison_refuses_each_seeded_column_link() {
    use exact_core::scene_delta::columns::Link as Store;
    use exact_core::scene_delta::columns::{Kind, Set, Value as Held};
    use std::rc::Rc;
    const WHOLE: Columns = exact_core_plan::COLUMNS;
    const REAL: Store = *WHOLE.store;
    let over = |store: Store| Columns {
        store: Box::leak(Box::new(store)),
        ..WHOLE
    };
    // A boolean column holds the other value.
    fn inverted(
        link: &Store,
        kind: Kind,
        operand: exact_core::scene_delta::Operand<'_>,
        intern: exact_core::scene_delta::columns::Intern<'_>,
    ) -> Result<Held, exact_core::CoreFault> {
        match (REAL.value)(link, kind, operand, intern)? {
            Held::Bool(b) => Ok(Held::Bool(!b)),
            held => Ok(held),
        }
    }
    // A column keeps the first value it was given.
    fn first(
        current: &mut Option<Rc<dyn Set>>,
        column: u16,
        value: Option<&Held>,
    ) -> Result<(), exact_core::CoreFault> {
        if current
            .as_ref()
            .is_some_and(|set| set.get(column).is_some())
        {
            return Ok(());
        }
        (REAL.write)(current, column, value)
    }
    // A node never holds `disabled`.
    fn enabled(
        current: &mut Option<Rc<dyn Set>>,
        column: u16,
        value: Option<&Held>,
    ) -> Result<(), exact_core::CoreFault> {
        if column == PropId::Disabled as u16 {
            return Ok(());
        }
        (REAL.write)(current, column, value)
    }
    // A node never holds `focusable`.
    fn unfocused(
        current: &mut Option<Rc<dyn Set>>,
        column: u16,
        value: Option<&Held>,
    ) -> Result<(), exact_core::CoreFault> {
        if column == PropId::Focusable as u16 {
            return Ok(());
        }
        (REAL.write)(current, column, value)
    }
    // An integer column takes a fraction.
    fn truncated(
        link: &Store,
        kind: Kind,
        operand: exact_core::scene_delta::Operand<'_>,
        intern: exact_core::scene_delta::columns::Intern<'_>,
    ) -> Result<Held, exact_core::CoreFault> {
        match (kind, operand) {
            (Kind::Int, exact_core::scene_delta::Operand::Number(n)) => Ok(Held::Int(n as i64)),
            _ => (REAL.value)(link, kind, operand, intern),
        }
    }
    let seeds: [(&str, Columns, PropId, &str); 8] = [
        (
            "an integer column takes a fraction",
            over(Store {
                value: truncated,
                ..REAL
            }),
            first_carried(PropKind::Int),
            "carried columns",
        ),
        (
            "a node's accessibility state is not presented",
            Columns {
                state: |_| (0, 0),
                ..WHOLE
            },
            PropId::AccessibilityBusy,
            "Authored",
        ),
        (
            "a boolean column holds the other value",
            over(Store {
                value: inverted,
                ..REAL
            }),
            first_carried(PropKind::Bool),
            "carried columns",
        ),
        (
            "a column keeps its first value",
            over(Store {
                write: first,
                ..REAL
            }),
            first_carried(PropKind::Str),
            "carried columns",
        ),
        (
            "a number keeps its first value",
            over(Store {
                write: first,
                ..REAL
            }),
            first_carried(PropKind::Float),
            "carried columns",
        ),
        (
            "a string column shows a number as the formatter of floats does",
            over(Store {
                number: |n, out| out.push_str(&format!("{n:?}")),
                ..REAL
            }),
            first_carried(PropKind::Str),
            "carried columns",
        ),
        (
            "a node never holds disabled",
            over(Store {
                write: enabled,
                ..REAL
            }),
            PropId::Disabled,
            "flags",
        ),
        (
            "a node never holds focusable",
            over(Store {
                write: unfocused,
                ..REAL
            }),
            PropId::Focusable,
            "flags",
        ),
    ];
    let authored = BTreeMap::new();
    for (name, link, prop, sign) in seeds {
        let kept = &drawn_rows(&[prop], &authored, Some(WHOLE))[0].1;
        assert_eq!(kept.counts[2], 0, "{name}: {:?}", kept.detail);
        assert!(kept.counts[0] + kept.counts[1] > 0, "{name}: nothing ran");
        let seeded = &drawn_rows(&[prop], &authored, Some(link))[0].1;
        let detail = seeded.detail.clone().unwrap_or_default();
        assert!(
            seeded.counts[2] > 0 && detail.contains(sign),
            "{name}: {detail}"
        );
        println!("SEED {name}: {} of {} cases refuse it", seeded.counts[2], {
            seeded.counts.iter().sum::<usize>()
        });
    }
}

/// A binding's value, where its body is one literal.
fn literal(plan: &Plan, b: &BindingsRow) -> Option<Value> {
    use exact_plan::Opcode::{Bool, Number, Return, Str};
    Some(match *plan.code(b.expr) {
        [op, a, b, c, d, r] if (op, r) == (Str as u8, Return as u8) => {
            Value::str(plan.str(exact_plan::StrId(u32::from_le_bytes([a, b, c, d]))))
        }
        [op, v, r] if (op, r) == (Bool as u8, Return as u8) => Value::Bool(v != 0),
        [op, ref n @ .., r] if (op, r) == (Number as u8, Return as u8) && n.len() == 8 => {
            Value::Number(f64::from_le_bytes(n.try_into().unwrap()))
        }
        _ => return None,
    })
}

/// The literal properties a node of an app plan sets together, each distinct set once,
/// where the set holds a property the core carries as a column and at least one other.
fn authored_sets() -> Vec<Vec<(u16, Value)>> {
    let apps = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps");
    let own = [PropId::Text, PropId::TestId, PropId::ImageSource].map(|p| p as u16);
    let mut sets = BTreeMap::new();
    for row in ledger::plan_census().lines() {
        let fields: Vec<_> = row.split('\t').collect();
        if fields.first() != Some(&"plan") {
            continue;
        }
        let plan = ledger::compile_entry(&apps, fields[1], fields[2]);
        for node in plan.nodes.iter() {
            let set: Vec<(u16, Value)> = (node.bindings.iter())
                .map(|id| plan.binding(id))
                .filter(|b| b.kind == BindingKind::Prop && !own.contains(&b.id))
                .filter_map(|b| Some((b.id, literal(&plan, &b)?)))
                .collect();
            let carried = |p: &(u16, Value)| exact_core_plan::carried_kind(p.0).is_some();
            if set.len() > 1 && set.iter().any(carried) {
                sets.insert(format!("{set:?}"), set);
            }
        }
    }
    sets.into_values().collect()
}

/// The plan with each property of `set` the node does not set already, as a literal.
fn transplanted(base: &Plan, node: usize, set: &[(u16, Value)]) -> Plan {
    let mut b = PlanBuilder::from_plan(Plan::decode(&base.encode()).unwrap());
    let added: Vec<BindingsRow> = (set.iter())
        .filter(|(id, _)| PropId::from_wire(*id).is_some_and(|p| !sets(base, node, p)))
        .map(|(id, value)| BindingsRow {
            kind: BindingKind::Prop,
            id: *id,
            expr: b.constant(value),
            written: true,
        })
        .collect();
    let mut plan = b.finish().unwrap();
    let mut bindings = Vec::new();
    for (i, n) in plan.nodes.to_mut().iter_mut().enumerate() {
        let start = bindings.len() as u32;
        bindings.extend((n.bindings.iter()).map(|id| plan.bindings.get(id.0 as usize).unwrap()));
        if i == node {
            bindings.extend(added.iter().copied());
        }
        n.bindings = exact_plan::BindingsRange {
            start,
            len: bindings.len() as u32 - start,
        };
    }
    *plan.bindings.to_mut() = bindings;
    Plan::decode(&plan.encode()).unwrap()
}

/// One set on one node: agree (0), differ only as the same node without its carried
/// properties differs (1), refused by both at boot (2), refused by the core's admission
/// (3), or each difference the carried properties add to the ones the node has without
/// them. Both runs are compared whole: a difference of the node's own excuses itself and
/// no other.
fn set_outcome(
    base: &Plan,
    node: usize,
    name: &str,
    set: &[(u16, Value)],
    columns: Option<Columns>,
) -> Result<usize, String> {
    let differs =
        |plan: &Plan| match std::panic::catch_unwind(|| case(plan, name, ["b", "c"], columns)) {
            Ok(Case::Refused(_)) => Err(3),
            Ok(Case::Ran(run)) if run.class() < 2 => Err(0),
            Ok(Case::Ran(run)) if run.class() == 3 => Err(2),
            Ok(Case::Ran(run)) => Ok(run.past_unit()),
            Err(_) => Ok(vec!["an engine panicked".to_owned()]),
        };
    match differs(&transplanted(base, node, set)) {
        Err(class) => Ok(class),
        Ok(found) => {
            // What the node's other properties do alone is theirs.
            let carried = |p: &&(u16, Value)| exact_core_plan::carried_kind(p.0).is_none();
            let rest: Vec<_> = set.iter().filter(carried).cloned().collect();
            let alone = differs(&transplanted(base, node, &rest)).unwrap_or_default();
            let added: Vec<_> = (found.iter().filter(|d| !alone.contains(d))).collect();
            if added.is_empty() {
                Ok(1)
            } else {
                Err(format!("{added:?}"))
            }
        }
    }
}

/// The properties app plans set together on one node, set together on each node kind:
/// what one property does beside another is compared as the single properties are.
#[test]
fn the_property_sets_of_app_nodes_agree_on_each_node_kind() {
    let run = || {
        let base = contract::compile(SOURCE).unwrap();
        let base = Plan::decode(&base.encode()).unwrap();
        let nodes = SUBJECTS.map(|name| (name, subject(&base, name)));
        let sets = authored_sets();
        // Agree, differ without the carried properties too, refused by both at boot,
        // refused by the core's admission.
        let (mut counts, mut differing) = ([0usize; 4], vec![]);
        for set in &sets {
            for (name, node) in nodes {
                match set_outcome(&base, node, name, set, None) {
                    Ok(class) => counts[class] += 1,
                    Err(detail) => differing.push(format!("{name} {set:?}: {detail}")),
                }
            }
        }
        (sets.len(), counts, differing)
    };
    let (sets, counts, differing) = std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(run)
        .unwrap()
        .join()
        .unwrap();
    println!(
        "property sets {sets}: agree, differ without the columns too, refused by both, \
         refused by key {counts:?}"
    );
    assert!(differing.is_empty(), "{differing:#?}");
    assert!(sets > 20 && counts[0] > 100, "{sets} sets, {counts:?}");
}

/// A right-to-left flex root narrower than the viewport has different origins. That
/// independent layout difference cannot excuse a link losing its child's busy state.
#[test]
fn a_set_that_differs_alone_does_not_excuse_a_lost_column() {
    use exact_core::scene_delta::columns::{Link as Store, Set, Value as Held};
    const WHOLE: Columns = exact_core_plan::COLUMNS;
    const REAL: Store = *WHOLE.store;
    fn lost(
        current: &mut Option<std::rc::Rc<dyn Set>>,
        column: u16,
        value: Option<&Held>,
    ) -> Result<(), exact_core::CoreFault> {
        if column == PropId::AccessibilityBusy as u16 {
            return Ok(());
        }
        (REAL.write)(current, column, value)
    }
    let run = || {
        let source = "component App\n  view\n    column width=200 height=120 direction=\"rtl\" align-items=\"start\"\n      view width=30 height=20 testId=\"box\"\n";
        let base = contract::compile(source).unwrap();
        let base = Plan::decode(&base.encode()).unwrap();
        let node = subject(&base, "box");
        let set = [
            (PropId::SemanticTag as u16, Value::str("article")),
            (PropId::AccessibilityBusy as u16, Value::Bool(true)),
        ];
        let whole = set_outcome(&base, node, "box", &set, Some(WHOLE));
        let seeded = Columns {
            store: Box::leak(Box::new(Store {
                write: lost,
                ..REAL
            })),
            ..WHOLE
        };
        (whole, set_outcome(&base, node, "box", &set, Some(seeded)))
    };
    let (whole, seeded) = std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(run)
        .unwrap()
        .join()
        .unwrap();
    assert_eq!(whole, Ok(1), "the root layout is the only difference");
    let detail = seeded.expect_err("the lost column is excused");
    assert!(detail.contains("carried columns"), "{detail}");
}

/// A region's arm carries its columns as the current engine holds them: literal and bound
/// to cells outside the arm, across the arm's mount, an edit, its removal and its return.
#[test]
fn a_region_arm_carries_its_columns_as_the_current_engine_does() {
    let source = "component App\n  state on = false\n  state v = \"a\"\n  action flip\n    on = not on\n  action edit(t: string)\n    v = t\n  view\n    column\n      button \"Flip\" press=flip testId=\"flip\"\n      input value=v input=edit height=24 aria-label=\"Edit\" testId=\"edit\"\n      if on\n        text \"shown\" aria-keyshortcuts=v aria-busy=on testId=\"row\"\n      else\n        text \"hidden\" aria-keyshortcuts=\"K\" aria-busy=false testId=\"row\"\n";
    let plan = contract::compile(source).unwrap();
    let plan = Plan::decode(&plan.encode()).unwrap();
    let missing = exact_core_link::admit(&plan).unwrap().missing;
    assert!(missing.is_empty(), "{missing:?}");
    let mut run = Run::default();
    let (mut core, mut interim) = hosts(&plan, false).unwrap();
    open(&mut run, &mut core, &mut interim);
    let mut held = vec![format!("{:?}", core.engine.carried(core.target().node))];
    let inputs = [
        Input::Tap("flip".into()),
        Input::Type("edit".into(), "b".into()),
        Input::Tap("flip".into()),
        Input::Type("edit".into(), "c".into()),
        Input::Tap("flip".into()),
    ];
    for (i, input) in inputs.iter().enumerate() {
        let step = format!("{i} {}", input.label());
        let verdicts = (
            case_input(&mut core, input),
            case_input(&mut interim, input),
        );
        run.compare(&step, "input verdicts", verdicts.0, verdicts.1);
        run.checkpoint(&step, &mut core, &mut interim);
        if let Some(d) = carried(&core, &interim) {
            run.difference(&step, d);
        }
        let row = core.engine.sync(Question::Find {
            test_id: "row".into(),
        });
        let Ok(Answered::Node(Some(row))) = row else {
            panic!("{step}: the row is not shown");
        };
        held.push(format!("{:?}", core.engine.carried(row)));
    }
    assert!(run.other.is_none(), "{:?}", run.other);
    // The row's columns followed its arm and the cell: the comparison compared values.
    let keys = exact_kernel::PropId::AccessibilityKeyShortcuts as u16;
    let busy = exact_kernel::PropId::AccessibilityBusy as u16;
    let shown = |word: &str| {
        format!("{:?}", {
            let mut columns = vec![(busy, "true".to_owned()), (keys, word.to_owned())];
            columns.sort();
            columns
        })
    };
    assert_eq!(held[1], shown("a"), "{held:?}");
    assert_eq!(held[2], shown("b"), "{held:?}");
    assert_eq!(held[5], shown("c"), "{held:?}");
    assert!(
        held[3].contains("\"K\"") && held[3].contains("false"),
        "{held:?}"
    );
}

/// A bound integer column given a fraction refuses its own write and nothing else in the
/// turn: the column is unset, as the current engine unsets the property, the label the
/// same action writes is shown, and the next whole number is held again.
#[test]
fn a_column_value_of_another_kind_refuses_only_its_own_write() {
    use exact_scene::Side;
    let source = "component App\n  state n = 200\n  state label = \"old\"\n  action change\n    n = 200.5\n    label = \"new\"\n  action back\n    n = 404\n  view\n    column\n      button \"Go\" press=change testId=\"go\"\n      button \"Back\" press=back testId=\"back\"\n      text label testId=\"label\"\n      text \"row\" testId=\"text\"\n";
    let base = contract::compile(source).unwrap();
    let base = Plan::decode(&base.encode()).unwrap();
    let status = PropId::HeadStatus;
    let plan = drawn(&base, subject(&base, "text"), status, &Form::Bound);
    let missing = exact_core_link::admit(&plan).unwrap().missing;
    assert!(missing.is_empty(), "{missing:?}");
    let mut run = Run::default();
    let (mut core, mut interim) = hosts(&plan, false).unwrap();
    open(&mut run, &mut core, &mut interim);
    let node = |core: &mut Host<CoreEngine>, name: &str| {
        let find = Question::Find {
            test_id: name.into(),
        };
        match core.engine.sync(find) {
            Ok(Answered::Node(Some(node))) => node,
            _ => panic!("{name} is shown"),
        }
    };
    let (row, label) = (node(&mut core, "text"), node(&mut core, "label"));
    let shown = |core: &Host<CoreEngine>| {
        let sides = core.scene.tables().sides;
        let text = exact_scene::Text::of(&sides).get(&u64::from(label));
        text.map(|(_, text)| text.clone()).unwrap_or_default()
    };
    let held = |value: &str| vec![(status as u16, value.to_owned())];
    assert_eq!(core.engine.carried(row), held("200"));
    for (press, columns, text) in [("go", vec![], "new"), ("back", held("404"), "new")] {
        let input = Input::Tap(press.into());
        let verdicts = (
            case_input(&mut core, &input),
            case_input(&mut interim, &input),
        );
        run.compare(press, "input verdicts", verdicts.0, verdicts.1);
        run.checkpoint(press, &mut core, &mut interim);
        if let Some(d) = carried(&core, &interim) {
            run.difference(press, d);
        }
        assert_eq!(core.engine.carried(row), columns, "{press}");
        assert_eq!(shown(&core), text, "{press}");
    }
    assert!(run.other.is_none(), "{:?}", run.other);
}

#[path = "properties/used.rs"]
mod used;
