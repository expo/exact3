//! Plan bytes are untrusted. Every table operand of every opcode the evaluator
//! lowers, one past and far past its table, traps as malformed at its own
//! position when a body lowered without a plan runs against another plan.
use exact_core_eval::{linked_body, lower, run, supported_opcode, Frame, Scope, Step, Trap};
use exact_plan::{Opcode, Operand, Plan, SlotsId, Value};
use std::panic::{catch_unwind, AssertUnwindSafe};

/// The wire an opcode needs before it. Exhaustive, so an opcode added to the
/// format table does not compile until it has a case here.
fn before(op: Opcode) -> &'static [u8] {
    use Opcode::*;
    match op {
        StoreSlot | Some | Field | Concat | Eq | Map | Send | Command => &[Unit as u8, Unit as u8],
        Number | Bool | Str | None | Unit | LoadSlot | LoadDerive | LoadResource | LoadParam
        | LoadItem | LoadBound | Record | List | Add | Sub | Mul | Div | Rem | Neg | Ne | Lt
        | Le | Gt | Ge | Not | Jump | JumpIfFalse | JumpIfNone | Unwrap | Call | Pop
        | BindLocal | LoadLocal | DropLocal | Return | Refresh | PendingResource
        | PendingMutation | FailedResource | NativeProps | LoadIndex | Filter | FailureResource
        | FailedMutation | FailureMutation | CurrentResource | HasMoreResource | CappedResource
        | PendingMoreResource | FailedMoreResource | FailureMoreResource | MoreResource
        | RetryResource => &[],
    }
}

fn table(p: &Plan, operand: Operand) -> Option<usize> {
    Some(match operand {
        Operand::Str => p.strings.len(),
        Operand::Idx("slots") => p.slots.len(),
        Operand::Idx("derives") => p.derives.len(),
        Operand::Idx("types") => p.types.len(),
        Operand::Idx("resources") => p.resources.len(),
        Operand::Idx("mutations") => p.mutations.len(),
        Operand::Idx(other) => panic!("declare the length of table {other}"),
        _ => return Option::None,
    })
}

struct Snapshot;
impl Scope for Snapshot {
    fn executable(&self, _: u32) -> Option<std::rc::Rc<[exact_core_eval::Step]>> {
        None
    }
    fn cut(&self, region: Option<u32>) -> Option<u16> {
        region.is_none().then_some(0)
    }
    fn slot(&mut self, _: SlotsId, _: usize) -> Result<Value, Trap> {
        Ok(Value::Unit)
    }
    fn derive(&mut self, _: u32, _: usize) -> Result<Value, Trap> {
        Ok(Value::Unit)
    }
    fn store(&mut self, _: SlotsId, _: Value, _: usize) -> Result<(), Trap> {
        Ok(())
    }
}

fn plan() -> Plan {
    contract::compile(
        "type Pair = {\n  a: number,\n  b: number,\n}\n\ncomponent App:\n  state n = 1\n  state pair = Pair(a=1, b=2)\n  derive d = n\n  view:\n    text \"x\"\n",
    )
    .unwrap()
}

/// Every failure in one run, and the number of table cases that trapped.
fn failures(lowering: impl Fn(&[u8]) -> Result<Vec<Step>, String>) -> (Vec<String>, usize) {
    let p = plan();
    let mut failures = Vec::new();
    let mut trapped = 0;
    for op in Opcode::ALL.into_iter().filter(|op| supported_opcode(*op)) {
        let operands = op.operands();
        for (at, operand) in operands.iter().enumerate() {
            let len = table(&p, *operand);
            let indices = match len {
                Some(len) => vec![len as u32, len as u32 + 1, u32::MAX],
                Option::None => vec![u32::MAX],
            };
            for index in indices {
                let prelude = before(op);
                let mut wire = prelude.to_vec();
                wire.push(op as u8);
                for (i, operand) in operands.iter().enumerate() {
                    let value = if i == at { index } else { 0 };
                    match operand {
                        Operand::U8 | Operand::Enum(_) => wire.push(value as u8),
                        Operand::U16 => wire.extend((value as u16).to_le_bytes()),
                        Operand::F64 => wire.extend(0f64.to_le_bytes()),
                        _ => wire.extend(value.to_le_bytes()),
                    }
                }
                wire.push(Opcode::Return as u8);
                let case = format!("{op:?} operand {at} = {index}");
                let outcome = catch_unwind(AssertUnwindSafe(|| {
                    let _ = linked_body(&wire);
                    lowering(&wire).map(|steps| run(&steps, &p, &mut Snapshot))
                }));
                match (outcome, len) {
                    (Err(_), _) => failures.push(format!("{case}: panicked")),
                    (Ok(Err(reason)), Some(_))
                        if op == Opcode::Send
                            && at < 2
                            && index >= 1 << 24
                            && reason == "send.operand-range" =>
                    {
                        trapped += 1;
                    }
                    (Ok(Ok(Err(Trap::Malformed { pc }))), Some(_)) if pc == prelude.len() => {
                        trapped += 1
                    }
                    (Ok(result), Some(_)) => failures.push(format!(
                        "{case}: {result:?}, not malformed at {}",
                        prelude.len()
                    )),
                    (Ok(_), Option::None) => {}
                }
            }
        }
    }
    (failures, trapped)
}

#[test]
fn every_table_operand_traps_as_malformed_at_its_position() {
    let (failures, trapped) = failures(lower);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    // Three invalid values per indexed operand.
    assert_eq!(trapped, 24 * 3);
}

/// The accessor this check replaced indexed the strings table directly.
#[test]
fn seeded_unchecked_string_lookup_is_refused() {
    fn unchecked(f: &mut Frame<'_>, s: &Step) -> Result<(), Trap> {
        let _ = f.plan.str(exact_plan::StrId(s.operand as u32));
        Err(Trap::NoResult)
    }
    let (failures, _) = failures(|wire| {
        let mut steps = lower(wire)?;
        if wire[0] == Opcode::Str as u8 {
            steps[0].run = unchecked;
        }
        Ok(steps)
    });
    assert_eq!(failures.len(), 3, "{failures:?}");
    assert!(failures
        .iter()
        .all(|f| f.starts_with("Str ") && f.ends_with("panicked")));
}

#[test]
fn multiplication_and_negation_preserve_signed_zero_and_trap_at_the_operator() {
    let p = plan();
    let eval = |bytes: &[u8]| run(&lower(bytes).unwrap(), &p, &mut Snapshot);
    let n = |v: f64| [vec![Opcode::Number as u8], v.to_le_bytes().to_vec()].concat();
    for (op, before, pc) in [
        (Opcode::Neg, vec![Opcode::Unit as u8], 1),
        (Opcode::Mul, [n(3.), vec![Opcode::Unit as u8]].concat(), 10),
    ] {
        assert_eq!(
            eval(&[before, vec![op as u8, Opcode::Return as u8]].concat()),
            Err(Trap::TypeMismatch { pc, op })
        );
    }
    let value = eval(
        &[
            n(0.),
            n(3.),
            vec![Opcode::Mul as u8, Opcode::Neg as u8, Opcode::Return as u8],
        ]
        .concat(),
    )
    .unwrap();
    assert_eq!(value.as_number().unwrap().to_bits(), (-0.0f64).to_bits());
}

#[test]
fn conditions_and_options_preserve_operands_and_trap_at_the_failed_instruction() {
    use Opcode::*;
    let p = plan();
    let eval = |mut bytes: Vec<u8>| {
        bytes.push(Return as u8);
        run(&lower(&bytes).unwrap(), &p, &mut Snapshot)
    };
    for op in [Gt, Lt, Not, JumpIfNone, Pop, Unwrap] {
        let tail = if op == JumpIfNone {
            vec![5, 0, 0, 0]
        } else {
            vec![]
        };
        assert_eq!(
            eval([vec![op as u8], tail].concat()),
            Err(Trap::StackUnderflow { pc: 0 })
        );
    }
    for op in [Gt, Lt, Not, JumpIfNone, Unwrap] {
        let tail = if op == JumpIfNone {
            vec![7, 0, 0, 0]
        } else {
            vec![]
        };
        assert_eq!(
            eval([vec![Unit as u8, Unit as u8, op as u8], tail].concat()),
            Err(Trap::TypeMismatch { pc: 2, op })
        );
    }
    assert_eq!(
        eval(vec![None as u8, Unwrap as u8]),
        Err(Trap::UnwrapNone { pc: 1 })
    );
    assert_eq!(
        eval(vec![
            Bool as u8,
            1,
            Some as u8,
            JumpIfNone as u8,
            9,
            0,
            0,
            0,
            Unwrap as u8,
            Not as u8
        ]),
        Ok(Value::Bool(false))
    );
    assert_eq!(
        eval(vec![
            None as u8,
            JumpIfNone as u8,
            7,
            0,
            0,
            0,
            Unwrap as u8,
            Pop as u8
        ]),
        Ok(Value::Unit)
    );
}

#[cfg(debug_assertions)]
#[test]
fn filtering_reads_the_predicate_once_per_original_item() {
    struct Inputs {
        items: Value,
        reads: usize,
    }
    impl Scope for Inputs {
        fn slot(&mut self, id: SlotsId, _: usize) -> Result<Value, Trap> {
            match id.0 {
                0 => Ok(self.items.clone()),
                1 => {
                    self.reads += 1;
                    Ok(Value::Number(0.))
                }
                _ => panic!("unrelated slot"),
            }
        }
        fn executable(&self, _: u32) -> Option<std::rc::Rc<[Step]>> {
            None
        }
        fn cut(&self, region: Option<u32>) -> Option<u16> {
            region.is_none().then_some(0)
        }
    }

    let plan = contract::compile(
        "component App:\n  state items = [0]\n  state skip = 0\n  derive kept = items.filter((item, index) => item != skip && item == index)\n  view:\n    text `${kept.length}`\n",
    ).unwrap();
    let steps = lower(plan.code(plan.derives[0].body)).unwrap();
    for n in [8, 64] {
        let mut inputs = Inputs {
            items: Value::list((0..n).map(|i| Value::Number(i as f64)).collect()),
            reads: 0,
        };
        let bound = |reads| (reads == n).then_some(()).ok_or((reads, n));
        let start = std::time::Instant::now();
        let value = run(&steps, &plan, &mut inputs).unwrap();
        println!(
            "{n} items, {} predicate reads in {:?}",
            inputs.reads,
            start.elapsed()
        );
        assert_eq!(
            value,
            Value::list((1..n).map(|i| Value::Number(i as f64)).collect())
        );
        assert_eq!(bound(inputs.reads), Ok(()));
        assert_eq!(run(&steps, &plan, &mut inputs).unwrap(), value);
        assert_eq!(bound(inputs.reads), Err((2 * n, n)));
    }
}

#[test]
fn an_invariant_operand_runs_once_for_the_whole_map() {
    use exact_plan::{asm::Asm, Stdlib};

    struct Reads(usize);
    impl Scope for Reads {
        fn slot(&mut self, _: SlotsId, _: usize) -> Result<Value, Trap> {
            self.0 += 1;
            Ok(Value::Number(0.))
        }
        fn executable(&self, _: u32) -> Option<std::rc::Rc<[Step]>> {
            None
        }
        fn cut(&self, region: Option<u32>) -> Option<u16> {
            region.is_none().then_some(0)
        }
    }

    let mut body = Asm::new();
    let end = body.label();
    body.number(128.)
        .call(Stdlib::Range)
        .each_item(Opcode::Map, end)
        .number(0.)
        .load_local(0)
        .simple(Opcode::Add)
        .place(end);
    let plan = plan();
    let mut steps = lower(&body.finish()).unwrap();
    // Count dispatches by replacing the lowered zero with a read of the same value.
    steps[3].run = exact_core_eval::op::load_slot;
    let mut reads = Reads(0);
    let projected = run(&steps, &plan, &mut reads).unwrap();
    assert_eq!(reads.0, 1);

    steps[2].run = exact_core_eval::op::map;
    reads.0 = 0;
    assert_eq!(run(&steps, &plan, &mut reads).unwrap(), projected);
    assert_eq!(reads.0, 128);
}

#[test]
fn consecutive_expressions_never_share_operands() {
    let p = plan();
    let mut stack = exact_core_eval::OperandStack::default();
    let mut eval = |wire: &[u8]| stack.run(&lower(wire).unwrap(), &p, &mut Snapshot);
    let number = [vec![Opcode::Number as u8], 7_f64.to_le_bytes().to_vec()].concat();
    for end in [Opcode::Neg, Opcode::Return] {
        let mut wire = number.clone();
        wire.extend([Opcode::Unit as u8, end as u8]);
        assert_eq!(eval(&wire), run(&lower(&wire).unwrap(), &p, &mut Snapshot));
        assert_eq!(eval(&[Opcode::Return as u8]), Ok(Value::Unit));
    }
}
