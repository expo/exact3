//! A row's slot at the state boundary (LLP 1190 C10): what a row's initializer may leave
//! in its slot, drawn over every kind a row slot declares, each value a number of that
//! kind can be, where the row stands in the turn that makes it, and how the core holds
//! the rows. The core's refusal is the current engine's: its kind, the slot it names and
//! what the turn keeps.
use exact_core::layout_seam::Constraints;
use exact_core_link::{admit, boot};
use exact_plan::{ActionsId, Opcode, Plan, SlotsId, Value};

#[path = "fixtures/row_slots.rs"]
mod family;
use family::{presses, source, KINDS, PLACES, SHAPES, VALUES};

fn compile(source: &str) -> Plan {
    let p = contract::compile(source).unwrap_or_else(|e| panic!("{e:?}\n{source}"));
    let p = Plan::decode(&p.encode()).unwrap();
    let missing = admit(&p).unwrap().missing;
    assert!(missing.is_empty(), "{missing:?}\n{source}");
    p
}

fn slot(p: &Plan, name: &str) -> usize {
    p.slots
        .iter()
        .position(|s| p.str(s.name) == name)
        .unwrap_or_else(|| panic!("no slot {name}"))
}

/// Make the drawn row's initializer leave a value of no declared kind: the arm its
/// condition selects is replaced by instructions of the same length that leave unit,
/// or an option of unit, so no jump moves.
fn another_kind(p: &mut Plan) {
    let init = p.slots[slot(p, "held#1")].init;
    let (start, len) = (init.offset as usize, init.len as usize);
    let mut r = exact_plan::bytes::Reader::new(&p.code[start..start + len]);
    let mut arm = None;
    let mut previous = (0, Opcode::Return);
    while !r.is_empty() {
        let pc = r.position();
        let (op, args) = exact_core_eval::instruction(&mut r).unwrap();
        match arm {
            None if op == Opcode::JumpIfFalse => arm = Some((r.position(), args[0] as usize)),
            Some((_, otherwise)) if pc == otherwise => break,
            _ => {}
        }
        previous = (pc, op);
    }
    let (from, _) = arm.expect("the initializer chooses by its row");
    let (to, op) = previous;
    assert_eq!(
        op,
        Opcode::Jump,
        "the chosen arm ends by leaving the choice"
    );
    let mut filler = vec![Opcode::Unit as u8];
    if (to - from) % 2 == 0 {
        filler.push(Opcode::Some as u8);
    }
    while filler.len() < to - from {
        filler.splice(0..0, [Opcode::Unit as u8, Opcode::Pop as u8]);
    }
    p.code.to_mut()[start + from..start + to].copy_from_slice(&filler);
}

/// What one engine made of a script: each press's refusal, then the root slots and the
/// texts it shows.
#[derive(Debug, PartialEq)]
struct Outcome {
    refusals: Vec<Option<String>>,
    count: Value,
    seen: Value,
    texts: Vec<String>,
}

/// A refused boot holds nothing: its one refusal, in the current engine's words.
fn unbooted(refusal: String) -> Outcome {
    Outcome {
        refusals: vec![Some(refusal)],
        count: Value::Unit,
        seen: Value::Unit,
        texts: Vec::new(),
    }
}

fn core(p: &Plan, presses: usize) -> Outcome {
    core_in(p, presses, Default::default()).0
}

/// [`core`] in a viewport, with whether the booted core keeps the plan's rows one
/// occurrence at a time or renders its region whole.
fn core_in(p: &Plan, presses: usize, space: Constraints) -> (Outcome, Option<bool>) {
    let mut s = match boot(p, 1, space, exact_core_plan::StyleColumn::Web) {
        Ok(s) => s,
        // The boot's refusal is the reference's sentence; the turn's is the current
        // engine's name for the same two cases.
        Err(cause) => {
            let (slot, held) = cause
                .strip_prefix("slot `")
                .and_then(|rest| rest.split_once("` initialized with "))
                .unwrap_or_else(|| panic!("the boot refused with {cause:?}"));
            let refusal = match held {
                "a number that is not finite" => format!("NonFiniteValue {{ name: {slot:?} }}"),
                "a value of the wrong type" => format!("SlotType {{ slot: {slot:?} }}"),
                other => panic!("the boot refused with {other:?}"),
            };
            return (unbooted(refusal), None);
        }
    };
    let kept = s.keeps_rows();
    let refusals = (0..presses)
        .map(|_| {
            let before = s.reader().epoch();
            let refusal = s.action(ActionsId(0), &[]).err().map(|e| format!("{e:?}"));
            if refusal.is_some() {
                assert_eq!(
                    s.reader().epoch(),
                    before,
                    "a refused turn publishes nothing"
                );
            }
            refusal
        })
        .collect();
    let scene = s.reader();
    let mut texts: Vec<_> = (0..)
        .map_while(|i| scene.node_at(i))
        .filter_map(|node| node.text.try_string().ok())
        .filter(|text| !text.is_empty())
        .collect();
    texts.sort();
    let outcome = Outcome {
        refusals,
        count: s.slot(SlotsId(slot(p, "count") as u32)).unwrap().clone(),
        seen: s.slot(SlotsId(slot(p, "seen") as u32)).unwrap().clone(),
        texts,
    };
    (outcome, kept)
}

fn current(p: &Plan, presses: usize) -> Outcome {
    let mut runner = match exact_runner::Runner::boot(
        p.clone(),
        (),
        exact_kernel::Kernel::with_monospace(),
        Default::default(),
        "/",
    ) {
        Ok(runner) => runner,
        Err(e) => return unbooted(format!("{e:?}")),
    };
    let view = *runner.handlers().keys().next().unwrap();
    let refusals = (0..presses)
        .map(|_| {
            runner
                .dispatch(view, exact_runner::Event::Press)
                .err()
                .map(|e| format!("{e:?}"))
        })
        .collect();
    let kernel = runner.kernel();
    let mut texts: Vec<_> = kernel
        .rows(None)
        .unwrap_or_default()
        .iter()
        .filter_map(|row| kernel.node(row.id)?.props.str(exact_kernel::PropId::Text))
        .filter(|text| !text.is_empty())
        .map(String::from)
        .collect();
    texts.sort();
    Outcome {
        refusals,
        count: runner.slot("count").unwrap().clone(),
        seen: runner.slot("seen").unwrap().clone(),
        texts,
    }
}

/// The corpus case `row-init-nonfinite`, through the row's initializer: the slot is a
/// number that is not finite, and the refusal names it.
#[test]
fn a_row_initializer_that_is_not_finite_names_its_slot() {
    let p = compile(&source(&KINDS[0], VALUES[1].1, &PLACES[0], false));
    let core = core(&p, 1);
    assert_eq!(core, current(&p, 1));
    assert_eq!(
        core.refusals,
        [Some("NonFiniteValue { name: \"held#1\" }".to_owned())]
    );
}

/// Every cell of the family on both engines. A number that is not finite in a slot
/// whose kind holds a number is the refusal naming the slot; a value of no declared
/// kind is the slot's type refusal; a slot whose kind holds no number takes what its
/// initializer makes of one. A refused turn keeps the root slots and every row it had,
/// and none of the rows it prepared.
#[test]
fn every_row_slot_value_is_refused_or_kept_as_the_current_engine_has_it() {
    let mut counts = [0usize; 3];
    // The sessions that booted with their region rendered whole, and with their rows kept.
    let mut paths = [0usize; 2];
    let mut failures = Vec::new();
    for kind in &KINDS {
        for (value, expression) in VALUES.iter().copied().chain([("another kind", "2.5")]) {
            for place in &PLACES {
                for (shape, sole) in SHAPES {
                    let name = format!("{} holding {value}, {}, {shape}", kind.0, place.0);
                    let mut p = compile(&source(kind, expression, place, sole));
                    let wrong = value == "another kind";
                    if wrong {
                        another_kind(&mut p);
                    }
                    let expected = if wrong {
                        Some("SlotType { slot: \"held#1\" }")
                    } else if kind.3 && value != VALUES[0].0 {
                        Some("NonFiniteValue { name: \"held#1\" }")
                    } else {
                        None
                    };
                    counts[match expected {
                        None => 0,
                        Some(_) if wrong => 2,
                        Some(_) => 1,
                    }] += 1;
                    let presses = presses(place);
                    let (core, kept) = core_in(&p, presses, Default::default());
                    // Each shape takes the path its name states, wherever a session boots.
                    if kept.is_some_and(|kept| kept != sole) {
                        failures.push(format!("{name}: the rows are kept is {kept:?}"));
                    }
                    paths[usize::from(sole)] += usize::from(kept.is_some());
                    let last = core.refusals.last().and_then(|r| r.as_deref());
                    if last != expected {
                        failures.push(format!("{name}: core {last:?}, expected {expected:?}"));
                    }
                    // A refused turn keeps the rows it had; a refused boot holds none.
                    let rows = core.texts.iter().filter(|t| t.starts_with("row ")).count();
                    let held = match expected {
                        None => 2,
                        Some(_) if presses == 0 => 0,
                        Some(_) => 2 - place.2,
                    };
                    let count = match (expected, presses) {
                        (Some(_), 0) => Value::Unit,
                        _ => Value::Number(held as f64),
                    };
                    if rows != held || core.count != count {
                        failures.push(format!("{name}: core keeps {core:?}, not {held} rows"));
                    }
                    let current = current(&p, presses);
                    if core != current {
                        failures.push(format!("{name}: core {core:?}, current {current:?}"));
                    }
                }
            }
        }
    }
    println!(
        "row slots: {} kept, {} refused as not finite, {} refused as another kind",
        counts[0], counts[1], counts[2]
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!(counts, [104, 120, 56], "state the family's size");
    assert!(
        paths[0] > 0 && paths[0] == paths[1],
        "each shape boots as often as the other: {paths:?}"
    );
    // The reference runs the same programs, less the cells no source can state.
    assert_eq!(family::cases().len(), counts[0] + counts[1]);
}

/// How the core holds a turn's new rows, as a view over the keyed loop `L` and its rows
/// `R`, with whether the rows are kept one occurrence at a time.
const HELD: [(&str, &str, bool); 6] = [
    (
        "kept rows",
        "    button press=more testId=\"more\"\n      L\n        R\n",
        true,
    ),
    (
        "a region rendered whole",
        "    view\n      button \"more\" press=more testId=\"more\"\n      view\n        L\n          R\n        if seen == \"never\"\n          text \"beside\"\n",
        false,
    ),
    (
        "a list mounted whole",
        "    column\n      button \"more\" press=more testId=\"more\"\n      list listStyle=\"none\" height=96 width=120\n        L\n          R\n",
        true,
    ),
    (
        "a list mounted whole beside a row of its own",
        "    column\n      button \"more\" press=more testId=\"more\"\n      list listStyle=\"none\" height=96 width=120\n        view height=24\n        L\n          R\n",
        true,
    ),
    (
        "a list mounted whole beside a second region",
        "    column\n      button \"more\" press=more testId=\"more\"\n      list listStyle=\"none\" height=96 width=120\n        L\n          R\n        if seen == \"never\"\n          view height=24\n",
        false,
    ),
    (
        "a windowed list",
        "    column\n      button \"more\" press=more testId=\"more\"\n      list listStyle=\"none\" virtualized=true estimated-item-height=24 height=96 width=120\n        L\n          R\n",
        true,
    ),
];

/// A turn's keys are all validated before any of its rows is initialized, as the current
/// engine validates them. The turn makes two rows: the first's initializer leaves a
/// number that is not finite, and the second's key is not finite. The refusal is the
/// key's on both engines, however the core holds the rows, and the turn keeps what it had.
#[test]
fn every_key_of_a_turn_is_validated_before_any_row_is_initialized() {
    let mut failures = Vec::new();
    for (name, view, kept) in HELD {
        let view = view
            .replace('L', "for n in range(count) key=(1 / (1 - n))")
            .replace('R', "Row(n=n)");
        let source = format!("component App\n  state count = 0\n  state seen = \"kept\"\n  action more\n    seen = `moved ${{count}}`\n    count = count + 2\n  view\n{view}\ncomponent Row\n  props\n    n: number\n  state held = 1 / n\n  view\n    text `row ${{held}}` height=24 testId=`row-${{n}}`\n");
        let p = compile(&source);
        let (core, path) = core_in(&p, 1, Constraints::new(120 * 64, 240 * 64));
        let current = current(&p, 1);
        if path != Some(kept) {
            failures.push(format!("{name}: the rows are kept is {path:?}"));
        }
        let key = |refusals: &[Option<String>], word: &str| matches!(refusals, [Some(refusal)] if refusal.contains(word));
        if !key(&current.refusals, "KeyKind") {
            failures.push(format!("{name}: the current engine {:?}", current.refusals));
        }
        if !key(&core.refusals, "NonFiniteKey") {
            failures.push(format!("{name}: the core {:?}", core.refusals));
        }
        let kept = |o: &Outcome| (o.count.clone(), o.seen.clone(), o.texts.clone());
        if kept(&core) != kept(&current) || core.count != Value::Number(0.) {
            failures.push(format!("{name}: core {core:?}, current {current:?}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
