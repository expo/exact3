//! Refusal effects of the runner's standard calls, over admitted arguments
//! and linked capabilities. The plan roster supplies the exhaustive domain.

use exact_plan::bytecode::{stdlib_checks_string_extent, stdlib_list_stepped};
use exact_plan::Stdlib;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CallCheck {
    Total,
    Refuses,
    ListWork,
    StringExtent,
}

pub(crate) const fn check(function: Stdlib) -> CallCheck {
    use CallCheck::*;
    use Stdlib::*;
    if stdlib_checks_string_extent(function) {
        return StringExtent;
    }
    if stdlib_list_stepped(function) {
        return match function {
            Slice | Includes | IndexOf => ListWork,
            _ => Refuses,
        };
    }
    match function {
        SortBy | ToFixed | FormatNumber | FormatDecimal | Map | Filter | Frame | RangeFrame
        | Measure | ElementFromPoint | ElementsFromPoint | QuerySelectorAll => Refuses,
        // Route verbs return the previous value and report a declined move
        // through the router, separately from the expression evaluator.
        Open | Push | Replace | Back | Select | Go | Reset | SharedFiles | PerformanceNow
        | FormatTime | Length | IsEmpty | ToString | Floor | Max | Min | Stack | Top | Depth
        | Params | SearchParam | Trim | First | At | FormatDate | StartsWith | EndsWith
        | ParseNumber | Ceil | Round | CalendarDiff | FormatDay | Sin | Cos | Fragment => Total,
        // Handled by `stdlib_checks_string_extent` / `stdlib_list_stepped` above.
        Join | Concat | Flat | Sum | Split | Range | Slice | Includes | IndexOf
        | EncodeRouteSegment | EncodeURIComponent | ReplaceAll | ToLowerCase | ToUpperCase | T => {
            unreachable!()
        }
    }
}

pub(crate) fn can_refuse(function: Stdlib) -> bool {
    check(function) != CallCheck::Total
}

#[cfg(test)]
#[test]
fn runner_refusals_are_ordered_standard_calls() {
    use exact_plan::{asm::Asm, builder::PlanBuilder, Value};
    use exact_runner::vm::{self, Env, Trap, MAX_LIST_STEPS};

    let mut builder = PlanBuilder::new(exact_kernel::SCHEMA_DIGEST, 1);
    let programs = Stdlib::ALL.map(|function| {
        let mut code = Asm::new();
        for i in 0..function.arity() {
            code.load_param(i as u16);
        }
        code.call(function);
        (function, builder.code(code))
    });
    let plan = builder.finish().unwrap();
    let strings = vm::intern(&plan);
    let large = MAX_LIST_STEPS as usize + 1;
    let number = Value::Number(1.);
    let numbers = Value::list(vec![number.clone(); large]);
    let words = Value::list(vec![Value::str("a"); large]);
    let nested = Value::list(vec![numbers.clone()]);
    let text = Value::str(&"a".repeat(large));
    let variants = [&numbers, &words, &nested];
    let mut refuses = Vec::new();
    for (function, code) in programs {
        for (variant, list) in variants.into_iter().enumerate() {
            let mut args = function
                .params()
                .iter()
                .enumerate()
                .map(|(i, ty)| match *ty {
                    "any" | "list<number>" if i == 0 => list.clone(),
                    "any" if variant == 0 => Value::list(Vec::new()),
                    "any" => Value::str("missing"),
                    "number" => Value::Number(if i == 1 { 0. } else { large as f64 }),
                    "string" if i == 0 && variant == 0 => Value::str(""),
                    "string" if i == 0 => text.clone(),
                    _ => Value::str(""),
                })
                .collect::<Vec<_>>();
            if function.localized() {
                args.push(Value::str(""));
            }
            let env = Env {
                demand: None,
                plan: &plan,
                strings: &strings,
                router: None,
                lists: None,
                format: Some(exact_core_eval::formatting),
                geometry: None,
                slots: &[],
                derives: &[],
                resources: (&[]).into(),
                params: &args,
                frames: &[],
                now_ms: 0.,
                pending_resources: (&[]).into(),
                current_resources: (&[]).into(),
                failed_resources: (&[]).into(),
                failed_why: (&[]).into(),
                pending_mutations: &[],
                failed_mutations: &[],
                store_dependent_derives: &[],
                store_dependent_resources: (&[]).into(),
            };
            if matches!(vm::eval(plan.code(code), &env, &[]), Err(error) if !matches!(error, Trap::TypeMismatch { .. } | Trap::MissingCapability { .. }))
            {
                refuses.push(function);
                break;
            }
        }
    }
    let unordered = |classified: fn(Stdlib) -> bool| {
        refuses
            .iter()
            .copied()
            .filter(|f| !classified(*f))
            .collect::<Vec<_>>()
    };
    println!(
        "{} standard calls, {} observed runner refusals: {refuses:?}",
        Stdlib::ALL.len(),
        refuses.len()
    );
    assert!(refuses.len() >= 8);
    assert_eq!(unordered(can_refuse), []);
    assert_eq!(
        unordered(|f| f != Stdlib::EncodeRouteSegment && can_refuse(f)),
        [Stdlib::EncodeRouteSegment],
    );
}
