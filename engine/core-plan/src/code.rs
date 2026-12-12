#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::vocab::no_std_prelude::*;
use exact_plan::{bytes::Reader, Opcode, Stdlib, StrId};

pub(crate) struct Instruction {
    pub op: Opcode,
    pub operand: u64,
    #[cfg_attr(exact_core_no_std, allow(dead_code))]
    pub second: u64,
    pub third: u64,
    pub string: Option<StrId>,
    pub function: Option<Stdlib>,
}
#[derive(Default)]
pub(crate) struct Scan {
    #[cfg(test)]
    pub instructions: usize,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Value {
    Bool(bool),
    Number(f64),
    Str(StrId),
}

#[derive(Debug)]
pub(crate) enum ExpressionError {
    Opcode(Opcode),
    Shape,
}

impl Scan {
    pub fn walk(&mut self, bytes: &[u8], mut f: impl FnMut(Instruction)) {
        // Called only on a row range accepted by Plan::validate.
        let mut r = Reader::new(bytes);
        while !r.is_empty() {
            let (op, args) = exact_core_eval::instruction(&mut r).expect("validated instruction");
            let i = Instruction {
                op,
                operand: args[0],
                second: args[1],
                third: args[2],
                string: op
                    .operands()
                    .iter()
                    .position(|o| matches!(o, exact_plan::Operand::Str))
                    .map(|at| StrId(args[at] as u32)),
                function: (op == Opcode::Call).then(|| Stdlib::from_wire(args[0] as u8).unwrap()),
            };
            #[cfg(test)]
            {
                self.instructions += 1;
            }
            f(i);
        }
    }

    pub fn literal(&mut self, bytes: &[u8]) -> Result<Value, ExpressionError> {
        let (mut count, mut value, mut returned) = (0, None, false);
        let mut error = ExpressionError::Shape;
        self.walk(bytes, |i| {
            count += 1;
            returned = i.op == Opcode::Return;
            match i.op {
                Opcode::Bool => value = Some(Value::Bool(i.operand != 0)),
                Opcode::Str => value = i.string.map(Value::Str),
                Opcode::Number => value = Some(Value::Number(f64::from_bits(i.operand))),
                Opcode::Return => {}
                op => error = ExpressionError::Opcode(op),
            }
        });
        value.filter(|_| count == 2 && returned).ok_or(error)
    }
}

/// Rank settled roots once. A successor only enters the queue after every
/// referenced derive has had a chance to propagate its changed value. The same
/// scan identifies families whose join can wait for a derive or resource.
pub(super) fn derive_order<const DATA: bool, const SELECT: u32>(
    p: &exact_plan::Plan,
    track_joins: bool,
) -> Result<(Vec<usize>, Vec<usize>), &'static str> {
    let n = p.derives.len();
    let resources = if DATA { p.resources.len() } else { 0 };
    let mut order = exact_core::demand::bindings::DependencyOrder::new(n + resources);
    let mut dependencies = |i, body| {
        let mut reads_producer = false;
        Scan::default().walk(p.code(body), |s| {
            let source = match s.op {
                Opcode::LoadDerive => s.operand as usize,
                Opcode::LoadResource
                | Opcode::PendingResource
                | Opcode::FailedResource
                | Opcode::FailureResource
                | Opcode::CurrentResource
                | Opcode::HasMoreResource
                | Opcode::CappedResource
                | Opcode::PendingMoreResource
                | Opcode::FailedMoreResource
                | Opcode::FailureMoreResource
                    if DATA =>
                {
                    n + s.operand as usize
                }
                _ => return,
            };
            order.reads(i, source);
            reads_producer = true;
        });
        reads_producer
    };
    for (i, row) in p.derives.iter().enumerate() {
        dependencies(i, row.body);
    }
    let mut dependent_joins = Vec::new();
    if DATA {
        for (i, row) in p.resources.iter().enumerate() {
            for id in row.gate.iter().chain(row.args.iter()) {
                dependencies(n + i, p.arg(id).expr);
            }
            if SELECT & crate::PAGINATED != 0 {
                if let Some(pages) = p.pagination(exact_plan::ResourcesId(i as u32)) {
                    dependencies(n + i, pages.query_key_expr);
                    dependencies(n + i, pages.next_expr);
                }
            }
            let mut dependent = false;
            for id in row.each.iter() {
                dependent |= dependencies(n + i, p.arg(id).expr);
            }
            if track_joins && dependent {
                dependent_joins.push(i);
            }
        }
    }
    Ok((order.finish().ok_or("derives.cycle")?, dependent_joins))
}

mod domain {
    use super::Scan;
    use crate::direct;
    #[cfg(exact_core_no_std)]
    #[allow(unused_imports)]
    use crate::vocab::no_std_prelude::*;
    use alloc::collections::BTreeSet;
    use exact_plan::{BindingsRow, Opcode, Plan, SlotsId, Value};
    fn literal(p: &Plan, op: Opcode, arg: u64) -> Option<Value> {
        match op {
            Opcode::Number => Some(Value::Number(f64::from_bits(arg))),
            Opcode::None => Some(Value::Option(None)),
            Opcode::Str => Some(Value::str(p.str(exact_plan::StrId(arg as u32)))),
            _ => None,
        }
    }

    type Step = (u64, Opcode, u64);

    pub(super) fn decode(code: &[u8]) -> Option<(Vec<Step>, u64)> {
        let mut r = exact_plan::bytes::Reader::new(code);
        let mut steps = Vec::new();
        while !r.is_empty() {
            let pc = r.position() as u64;
            let (op, args) = exact_core_eval::instruction(&mut r).ok()?;
            steps.push((pc, op, args[0]));
        }
        let (ret, op, _) = steps.pop()?;
        (op == Opcode::Return).then_some((steps, ret))
    }

    fn display(b: &BindingsRow) -> bool {
        b.kind == exact_plan::BindingKind::Style && b.id == crate::vocab::StyleId::Display as u16
    }

    // The some arm discards the bound payload. The none arm pops the option
    // that JumpIfNone inspected. Both leave just their literal at Return.
    fn optional_display(p: &Plan, b: &BindingsRow, steps: &[Step], ret: u64) -> Option<[Value; 2]> {
        use Opcode::{BindLocal, DropLocal, Jump, JumpIfNone, LoadSlot, Pop, Str, Unwrap};
        let [(_, LoadSlot, slot), (_, JumpIfNone, other), (_, Unwrap, _), (_, BindLocal, _), ref arms @ ..] =
            *steps
        else {
            return None;
        };
        let [(_, Str, yes), (_, DropLocal, _), (_, Jump, end), (none, Pop, _), (_, Str, no)] =
            *arms
        else {
            return None;
        };
        let row = p.slot(SlotsId(slot as u32));
        let ty = p.type_(row.ty);
        if other != none
            || end != ret
            || row.owner.is_some()
            || row.late
            || ty.kind != exact_plan::TypeKind::Option
            || ty.elem.is_none()
        {
            return None;
        }
        // Region arms use a separate table of baked alternatives.
        if !p.regions.is_empty()
            && p.nodes
                .iter()
                .filter(|n| n.arm.is_some())
                .any(|n| n.bindings.iter().any(|id| p.binding(id) == *b))
        {
            return None;
        }
        let pair = [literal(p, Str, yes)?, literal(p, Str, no)?];
        (pair[0] != pair[1]).then_some(pair)
    }

    /// Select the option match only for a product whose display binding uses it.
    pub fn optional_displays(p: &Plan) -> u32 {
        if p.bindings.iter().any(|b| {
            display(&b)
                && decode(p.code(b.expr))
                    .and_then(|(steps, ret)| optional_display(p, &b, &steps, ret))
                    .is_some()
        }) {
            crate::OPTIONAL_DISPLAY
        } else {
            0
        }
    }

    fn branch<const SELECT: u32>(
        p: &Plan,
        row: &BindingsRow,
        steps: &[Step],
        join: u64,
        values: &mut Vec<Value>,
        seen: &mut BTreeSet<(u64, usize)>,
        depth: usize,
    ) -> Option<()> {
        if depth == 32 {
            return None;
        }
        // Inlined pure helper calls bind parameters before branching and drop
        // those locals at the join point without changing the returned value.
        let (mut steps, mut join) = (steps, join);
        while let [rest @ .., (pc, Opcode::DropLocal, _)] = steps {
            steps = rest;
            join = *pc;
        }
        if let [(_, Opcode::LoadDerive, derive_id)] = steps {
            // A shared arm adds its alternatives once. A longer path must still
            // respect the depth limit even if a shorter path reached it first.
            if !seen.insert((*derive_id, depth)) {
                return Some(());
            }
            let body = p.derives.get(*derive_id as usize)?.body;
            let (inner, ret) = decode(p.code(body))?;
            return branch::<SELECT>(p, row, &inner, ret, values, seen, depth + 1);
        }
        let value = match steps {
            [(_, op, arg)] => Some(literal(p, *op, *arg)?),
            // An authored negative number in a branch lowers to a negated literal; the
            // negation flips the sign bit, so a negated zero stays distinct from zero.
            [(_, Opcode::Number, bits), (_, Opcode::Neg, _)] => {
                Some(Value::Number(-f64::from_bits(*bits)))
            }
            _ => None,
        };
        if let Some(value) = value {
            if !values.iter().any(|held| match (held, &value) {
                (Value::Number(a), Value::Number(b)) => a.to_bits() == b.to_bits(),
                _ => held == &value,
            }) {
                values.push(value);
            }
            return Some(());
        }
        // Short-circuit guards may jump before the decision with a literal or derived arm.
        let conditional = steps
            .array_windows()
            .position(|&[test, (_, op, arg), skip, tail]| {
                test.1 == Opcode::JumpIfFalse
                    && test.2 == tail.0
                    && skip.1 == Opcode::Jump
                    && skip.2 == join
                    && (op == Opcode::LoadDerive || literal(p, op, arg).is_some())
            })
            .or_else(|| steps.iter().position(|s| s.1 == Opcode::JumpIfFalse))?;
        let (guard, tail) = steps.split_at(conditional);
        let ((decision, _, other), rest) = tail.split_first()?;
        // A predicate may compute local values and branch within itself. Every branch
        // must finish at the final decision before either literal arm can be read.
        if guard.is_empty()
            || !guard.iter().all(|&(at, op, arg)| {
                let jump = matches!(
                    op,
                    Opcode::Jump | Opcode::JumpIfFalse | Opcode::JumpIfNone | Opcode::Filter
                );
                matches!(
                    op,
                    Opcode::LoadSlot
                        | Opcode::LoadDerive
                        | Opcode::LoadResource
                        | Opcode::PendingResource
                        | Opcode::FailedResource
                        | Opcode::CurrentResource
                        | Opcode::HasMoreResource
                        | Opcode::CappedResource
                        | Opcode::PendingMoreResource
                        | Opcode::FailedMoreResource
                        | Opcode::FailureMoreResource
                        | Opcode::PendingMutation
                        | Opcode::FailedMutation
                        | Opcode::LoadItem
                        | Opcode::LoadIndex
                        | Opcode::LoadBound
                        | Opcode::LoadParam
                        | Opcode::Field
                        | Opcode::Str
                        | Opcode::Number
                        | Opcode::Bool
                        | Opcode::Some
                        | Opcode::None
                        | Opcode::Add
                        | Opcode::Sub
                        | Opcode::Mul
                        | Opcode::Div
                        | Opcode::Rem
                        | Opcode::Neg
                        | Opcode::Eq
                        | Opcode::Ne
                        | Opcode::Lt
                        | Opcode::Le
                        | Opcode::Gt
                        | Opcode::Ge
                        | Opcode::Not
                        | Opcode::LoadLocal
                        | Opcode::BindLocal
                        | Opcode::DropLocal
                        | Opcode::Unwrap
                        | Opcode::Pop
                        | Opcode::Concat
                        | Opcode::List
                        | Opcode::Record
                ) || (jump
                    && at < arg
                    && arg <= *decision
                    && (arg == *decision || guard.binary_search_by_key(&arg, |s| s.0).is_ok()))
                    || (p.surface == "terminal"
                        && (jump || op == Opcode::Map)
                        && (arg <= *decision || arg == *other))
                    || (const { SELECT & crate::GUARD_CALLS != 0 }
                        && super::guard_call(row, op, arg))
            })
        {
            return None;
        }
        if let [(_, Opcode::LoadSlot, slot)] = guard {
            if p.type_(p.slot(SlotsId(*slot as u32)).ty).kind != exact_plan::TypeKind::Bool {
                return None;
            }
        }
        let otherwise = rest.binary_search_by_key(other, |s| s.0).ok()?;
        let (yes, no) = rest.split_at(otherwise);
        let (&(skip, op, end), yes) = yes.split_last()?;
        if op != Opcode::Jump || end != join {
            return None;
        }
        branch::<SELECT>(p, row, yes, skip, values, seen, depth + 1)?;
        branch::<SELECT>(p, row, no, join, values, seen, depth + 1)
    }

    #[test]
    fn shared_derive_is_expanded_once_per_depth() {
        let p =
            contract::compile("component App:\n  derive label = \"a\"\n  view:\n    text label\n")
                .unwrap();
        let b = p.bindings.get(0).unwrap();
        let arm = [(0, Opcode::LoadDerive, 0)];
        let mut seen = BTreeSet::new();
        let mut visit = |depth| {
            let mut values = Vec::new();
            branch::<0>(&p, &b, &arm, 5, &mut values, &mut seen, depth)?;
            Some(values)
        };
        assert_eq!(visit(1).unwrap(), [Value::str("a")]);
        assert!(visit(1).unwrap().is_empty());
        assert!(visit(31).is_none());
    }

    pub(super) fn values<const SELECT: u32>(
        p: &Plan,
        b: &BindingsRow,
        allow_identical_arms: bool,
        mut add: impl FnMut(Value) -> Option<()>,
    ) -> Option<()> {
        let mut expr = b.expr;
        for _ in 0..8 {
            let Some(derive_id) = direct(p.code(expr), Opcode::LoadDerive) else {
                break;
            };
            expr = p.derives.get(derive_id as usize)?.body;
        }
        let Some(slot) = direct(p.code(expr), Opcode::LoadSlot).map(SlotsId) else {
            let (steps, ret) = decode(p.code(expr))?;
            if const { SELECT & crate::OPTIONAL_DISPLAY != 0 } && expr == b.expr && display(b) {
                if let Some(pair) = optional_display(p, b, &steps, ret) {
                    return pair.into_iter().try_for_each(add);
                }
            }
            let mut values = Vec::new();
            branch::<SELECT>(p, b, &steps, ret, &mut values, &mut BTreeSet::new(), 0)?;
            if values.len() < 2 && !allow_identical_arms {
                return None;
            }
            return values.into_iter().try_for_each(add);
        };
        if Some(slot) == p.router || p.slot(slot).owner.is_some() {
            return None;
        }
        let initial = Scan::default().literal(p.code(p.slot(slot).init)).ok()?;
        add(match initial {
            crate::code::Value::Number(n) => Value::Number(n),
            crate::code::Value::Str(s) => Value::str(p.str(s)),
            _ => return None,
        })?;
        'writers: for action in p
            .actions
            .iter()
            .filter(|r| r.writes.iter().any(|i| p.write(i).slot == slot))
        {
            let code = p.code(action.body);
            let mut r = exact_plan::bytes::Reader::new(code);
            let mut last = None;
            while !r.is_empty() {
                let (op, args) = exact_core_eval::instruction(&mut r).ok()?;
                if matches!(
                    op,
                    Opcode::Jump | Opcode::JumpIfFalse | Opcode::JumpIfNone | Opcode::Map
                ) {
                    if const { SELECT & crate::DISPLAY_TOGGLE != 0 }
                        && op == Opcode::JumpIfFalse
                        && b.expr == expr
                        && display(b)
                    {
                        for value in display_toggle(p, slot, code)? {
                            add(value)?;
                        }
                        continue 'writers;
                    }
                    return None;
                }
                if op == Opcode::StoreSlot && args[0] == u64::from(slot.0) {
                    add(last.take()?)?;
                }
                last = literal(p, op, args[0]);
            }
        }
        Some(())
    }

    /// Select the conditional store proof only where a display slot needs it.
    pub fn display_toggles(p: &Plan) -> u32 {
        if p.bindings.iter().any(|b| {
            display(&b)
                && direct(p.code(b.expr), Opcode::LoadSlot).is_some()
                && super::closed_values(p, &b, |_| Some(())).is_none()
                && super::guarded_values::<{ crate::DISPLAY_TOGGLE }>(p, &b, |_| Some(())).is_some()
        }) {
            crate::DISPLAY_TOGGLE
        } else {
            0
        }
    }

    fn display_toggle(p: &Plan, slot: SlotsId, code: &[u8]) -> Option<[Value; 2]> {
        use Opcode::{Eq, Jump, JumpIfFalse, LoadSlot, StoreSlot, Str};
        let row = p.slot(slot);
        // Persisted or host-supplied state can start outside the authored choices.
        if row.persist
            || row.late
            || p.surface == "terminal"
            || p.locale == Some(slot)
            || p.format == Some(slot)
            || p.type_(row.ty).kind != exact_plan::TypeKind::String
            || p.mutations.iter().any(|m| m.slot == slot)
        {
            return None;
        }
        // Region arms use a separate table of baked style alternatives.
        if !p.regions.is_empty()
            && p.nodes.iter().filter(|n| n.arm.is_some()).any(|n| {
                n.bindings.iter().any(|id| {
                    let b = p.binding(id);
                    display(&b) && direct(p.code(b.expr), LoadSlot) == Some(slot.0)
                })
            })
        {
            return None;
        }
        let (steps, _) = decode(code)?;
        let [(_, LoadSlot, read), (_, Str, _), (_, Eq, _), (_, JumpIfFalse, other), ref arms @ ..] =
            steps[..]
        else {
            return None;
        };
        let [(_, Str, yes), (_, Jump, join), (otherwise, Str, no), (store, StoreSlot, write)] =
            *arms
        else {
            return None;
        };
        if read != u64::from(slot.0) || write != read || other != otherwise || join != store {
            return None;
        }
        Some([literal(p, Str, yes)?, literal(p, Str, no)?])
    }
}

pub use domain::{display_toggles, optional_displays};

/// Both literal arms of a slot test in the binding or its settled derive,
/// with their string offsets. Admission prepares the arms with `guarded_values`.
pub(crate) fn string_choice<'a>(
    p: &'a exact_plan::Plan,
    b: &exact_plan::BindingsRow,
) -> Option<[(u32, &'a str); 2]> {
    let (expr, ty) = match crate::direct(p.code(b.expr), Opcode::LoadDerive) {
        // A component argument can replace the body of an at-read derive.
        Some(id) => {
            let row = p.derives.get(id as usize).filter(|row| !row.unsettled)?;
            (row.body, Some(row.ty))
        }
        None => (b.expr, None),
    };
    let (steps, ret) = domain::decode(p.code(expr))?;
    let [guard @ .., (_, Opcode::JumpIfFalse, target), (yes, Opcode::Str, left), (_, Opcode::Jump, end), (no, Opcode::Str, right)] =
        steps.as_slice()
    else {
        return None;
    };
    // A branch inside the guard could bypass these arms with a component prop.
    let (slot, kind) = match guard {
        [(_, Opcode::LoadSlot, slot)] => (slot, exact_plan::TypeKind::Bool),
        [(_, Opcode::LoadSlot, slot), (_, Opcode::Str, _), (_, Opcode::Eq | Opcode::Ne, _)]
        | [(_, Opcode::Str, _), (_, Opcode::LoadSlot, slot), (_, Opcode::Eq | Opcode::Ne, _)] => {
            (slot, exact_plan::TypeKind::String)
        }
        _ => return None,
    };
    let slot = p.slots.get(*slot as usize)?;
    // Settled derives run before late initialization and outside component instances.
    if ty.is_some() && (slot.late || slot.owner.is_some()) {
        return None;
    }
    if target != no || *end != ret || p.type_(slot.ty).kind != kind {
        return None;
    }
    let literal = |pc: u64, id: u64| {
        let word = p.str(StrId(id as u32));
        if ty.is_some_and(|ty| !exact_plan::Value::str(word).conforms(p, ty)) {
            return None;
        }
        let offset = expr.offset.checked_add(u32::try_from(pc).ok()?)?;
        Some((offset.checked_add(1)?, word))
    };
    Some([literal(*yes, *left)?, literal(*no, *right)?])
}

pub(crate) fn closed_values(
    p: &exact_plan::Plan,
    b: &exact_plan::BindingsRow,
    add: impl FnMut(exact_plan::Value) -> Option<()>,
) -> Option<()> {
    domain::values::<0>(p, b, false, add)
}

/// [`closed_values`] with the selected guard calls and display option matches.
pub(crate) fn guarded_values<const SELECT: u32>(
    p: &exact_plan::Plan,
    b: &exact_plan::BindingsRow,
    add: impl FnMut(exact_plan::Value) -> Option<()>,
) -> Option<()> {
    domain::values::<SELECT>(p, b, false, add)
}

/// Whether an instruction of a guard is a call the table's `guards` block admits for the
/// style the binding sets. A product whose links do not select the block holds none of
/// this.
#[inline(never)]
pub(crate) fn guard_call(b: &exact_plan::BindingsRow, op: Opcode, function: u64) -> bool {
    op == Opcode::Call
        && b.kind == exact_plan::BindingKind::Style
        && crate::support::GUARD_CALLS
            .iter()
            .any(|&(style, call)| style == b.id && Stdlib::from_wire(function as u8) == Some(call))
}

/// Visits the known strings and returns whether they exhaust the possible words.
pub fn closed_words(
    p: &exact_plan::Plan,
    b: &exact_plan::BindingsRow,
    mut word: impl FnMut(&str),
) -> bool {
    word_domain::<false>(p, b, |s| {
        word(s);
        true
    })
}

/// A numeric value coerces to text in a string column and cannot name a native keyword.
pub(crate) fn word_domain<const REJECT_NUMBERS: bool>(
    p: &exact_plan::Plan,
    b: &exact_plan::BindingsRow,
    mut valid: impl FnMut(&str) -> bool,
) -> bool {
    if let Ok(value) = Scan::default().literal(p.code(b.expr)) {
        return match value {
            Value::Str(id) => valid(p.str(id)),
            Value::Number(_) => !REJECT_NUMBERS,
            Value::Bool(_) => true,
        };
    }
    domain::values::<0>(p, b, true, |value| {
        let accepted = match value {
            exact_plan::Value::Number(_) => !REJECT_NUMBERS,
            _ => value.as_str().is_none_or(&mut valid),
        };
        accepted.then_some(())
    })
    .is_some()
}
