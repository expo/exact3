#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use crate::{CalcExpression, CalcId, CalcTable, LayoutUnit};

/// A length expression is linear or a bounded calculation tree (CSS Values 4 §10.2).
/// It is built by a style adapter and stored with `CalcTable::insert_value`.
#[derive(Clone, Debug, PartialEq)]
pub enum CalcValue {
    Linear(CalcExpression),
    Number(f64),
    Compare(CalcComparison),
}

impl From<CalcExpression> for CalcValue {
    #[inline]
    fn from(expression: CalcExpression) -> Self {
        Self::Linear(expression)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalcFunction {
    Min,
    Max,
    Clamp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalcOperator {
    Add,
    Subtract,
    Multiply,
    Divide,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Operation {
    Function(CalcFunction),
    Binary(CalcOperator),
}

#[derive(Clone, Debug, PartialEq)]
pub struct CalcComparison {
    operation: Operation,
    length_power: i8,
    arguments: Vec<CalcValue>,
    nodes: usize,
}

/// The most nodes a comparison tree holds.
const MAX_NODES: usize = 64;

impl CalcValue {
    #[inline]
    pub fn compare(function: CalcFunction, arguments: Vec<Self>) -> Result<Self, &'static str> {
        let power = arguments.first().ok_or("calc")?.length_power();
        if arguments.iter().any(|a| a.length_power() != power)
            || (function == CalcFunction::Clamp && arguments.len() != 3)
        {
            return Err("calc");
        }
        Self::operation(Operation::Function(function), power, arguments)
    }

    /// Percentages are lengths in a length context. Products and quotients
    /// can cancel units before the result is installed as a length.
    pub fn binary(op: CalcOperator, left: Self, right: Self) -> Result<Self, &'static str> {
        let (a, b) = (left.length_power(), right.length_power());
        let power = match op {
            CalcOperator::Multiply => a + b,
            CalcOperator::Divide => a - b,
            _ if a == b => a,
            _ => return Err("calc-type"),
        };
        Self::operation(Operation::Binary(op), power, vec![left, right])
    }
    fn length_power(&self) -> i8 {
        match self {
            Self::Linear(_) => 1,
            Self::Number(_) => 0,
            Self::Compare(c) => c.length_power,
        }
    }
    fn operation(
        operation: Operation,
        length_power: i8,
        arguments: Vec<Self>,
    ) -> Result<Self, &'static str> {
        let nodes = arguments
            .iter()
            .fold(1usize, |n, arg| n.saturating_add(arg.nodes()));
        if nodes > MAX_NODES {
            return Err("calc");
        }
        Ok(Self::Compare(CalcComparison {
            operation,
            length_power,
            arguments,
            nodes,
        }))
    }

    #[inline]
    fn nodes(&self) -> usize {
        match self {
            Self::Linear(_) | Self::Number(_) => 1,
            Self::Compare(value) => value.nodes,
        }
    }

    #[inline]
    pub fn reads_basis(&self) -> bool {
        match self {
            Self::Linear(value) => value.reads_basis(),
            Self::Number(_) => false,
            Self::Compare(value) => value.arguments.iter().any(Self::reads_basis),
        }
    }

    #[inline]
    fn invalid(&self) -> bool {
        match self {
            Self::Number(_) => false,
            Self::Linear(value) => value.has_nan() || value.fraction.is_infinite(),
            Self::Compare(value) => value.arguments.iter().any(Self::invalid),
        }
    }

    /// Append the tree in prefix order: a node is a header entry, its
    /// arguments follow it.
    #[inline]
    fn flatten(&self, into: &mut Vec<CalcExpression>) {
        match self {
            Self::Linear(value) => into.push(*value),
            Self::Number(px) => into.push(CalcExpression {
                px: *px,
                ..Default::default()
            }),
            Self::Compare(value) => {
                into.push(header(value.operation, value.arguments.len()));
                for argument in &value.arguments {
                    argument.flatten(into);
                }
            }
        }
    }
}

/// A comparison node's entry: its fraction is infinite, which no linear
/// expression the table resolves has, and its pixels name the function and
/// argument count (never zero, so the entry is not read as a percentage).
#[inline]
fn header(operation: Operation, arguments: usize) -> CalcExpression {
    let tag = match operation {
        Operation::Function(f) => f as usize + 1,
        Operation::Binary(op) => op as usize + 4,
    };
    CalcExpression {
        px: (tag + 8 * arguments) as f64,
        fraction: f64::INFINITY,
        ..Default::default()
    }
}

#[inline]
fn is_header(entry: &CalcExpression) -> bool {
    entry.fraction.is_infinite() && entry.px >= 1.
}

/// Walk prefix entries once. Comparisons use the captured precision of
/// their terms. Arithmetic outside a comparison keeps the authored fraction.
fn walk<V: Copy>(
    entries: &[CalcExpression],
    at: usize,
    comparison: bool,
    leaf: &mut impl FnMut(CalcExpression, bool) -> V,
    apply: &impl Fn(u8, V, V) -> V,
) -> (V, usize) {
    let entry = entries[at];
    if !is_header(&entry) {
        return (leaf(entry, comparison), at + 1);
    }
    let code = entry.px as usize;
    let (tag, count) = ((code % 8) as u8, code / 8);
    let comparison = comparison || tag <= 3;
    let (first, mut next) = walk(entries, at + 1, comparison, leaf, apply);
    let mut value = first;
    for i in 1..count {
        let (arg, after) = walk(entries, next, comparison, leaf, apply);
        next = after;
        value = match (tag, i) {
            (3, 1) => arg,
            (3, 2) => apply(2, first, apply(1, value, arg)),
            _ => apply(tag, value, arg),
        };
    }
    (value, next)
}
fn scalar(tag: u8, a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        return f64::NAN;
    }
    match tag {
        1 => a.min(b),
        2 => a.max(b),
        4 => a + b,
        5 => a - b,
        6 => a * b,
        7 => a / b,
        _ => unreachable!("invalid calculation tag"),
    }
}
// CSS Values 4 §10.9: constrain the result only after the whole calculation.
fn calculation_result(px: f64) -> f64 {
    if px.is_nan() {
        0.
    } else {
        px.clamp(LayoutUnit::MIN.to_f64(), LayoutUnit::MAX.to_f64())
    }
}
fn evaluate(
    entries: &[CalcExpression],
    at: usize,
    linear: &mut impl FnMut(CalcExpression) -> f64,
) -> (f64, usize) {
    walk(entries, at, false, &mut |v, _| linear(v), &scalar)
}

impl CalcTable {
    /// Install a calculation only if its final dimension is a length.
    pub fn insert_length(&mut self, value: CalcValue) -> Result<CalcId, &'static str> {
        if value.length_power() != 1 {
            return Err("calc-type");
        }
        Ok(self.insert_value(value))
    }

    /// Store a length expression. A comparison that reads no basis is folded
    /// to its pixels; an invalid one is stored as a not-a-number expression,
    /// refused as any is. Only this function selects the comparison evaluator.
    #[inline]
    pub fn insert_value(&mut self, value: CalcValue) -> CalcId {
        match value {
            value if value.length_power() != 1 || value.invalid() => self.insert(CalcExpression {
                px: f64::NAN,
                ..Default::default()
            }),
            CalcValue::Linear(expression) => self.insert(expression),
            value if !value.reads_basis() => {
                let mut entries = Vec::new();
                value.flatten(&mut entries);
                let px = calculation_result(evaluate(&entries, 0, &mut |term| term.px).0);
                self.insert(CalcExpression {
                    px,
                    ..Default::default()
                })
            }
            value => {
                let id = CalcId(
                    self.expressions
                        .len()
                        .try_into()
                        .expect("calc table exhausted"),
                );
                // The entries go in directly: `insert` refuses a header.
                value.flatten(&mut self.expressions);
                self.compare = Some(resolve_comparison);
                id
            }
        }
    }

    /// The pixels of the comparison `id` against `basis`. The pinned
    /// browser evaluates each term of a comparison in single precision, as
    /// `pixels + percent / 100 * basis`, and compares those values.
    #[inline]
    fn at(&self, id: CalcId, basis: LayoutUnit) -> f64 {
        let term = |term: CalcExpression, comparison: bool| {
            if !comparison {
                return if term.reads_basis() {
                    term.at(basis)
                } else {
                    term.px
                };
            }
            // Adding an absent percentage would turn a negative zero divisor positive.
            if !term.reads_basis() {
                return f64::from(term.px as f32);
            }
            let basis = basis.to_f64() as f32;
            let percent = term.percent.fraction() * 100.;
            f64::from(term.px as f32 + percent as f32 / 100. * basis + term.fraction as f32 * basis)
        };
        walk(
            &self.expressions,
            id.0 as usize,
            false,
            &mut { term },
            &scalar,
        )
        .0
    }

    /// An upper bound of the expression `id` over nonnegative containing
    /// sizes up to `largest`.
    #[inline]
    pub fn upper_bound(&self, id: CalcId, largest: f64) -> f64 {
        let limits = |term: CalcExpression, _: bool| {
            let end = term.px + (term.fraction + term.percent.fraction()) * largest;
            [term.px.min(end), term.px.max(end)]
        };
        let combine = |tag, a: [f64; 2], b: [f64; 2]| {
            if tag == 7 && b[0] <= 0. && b[1] >= 0. {
                return [f64::NEG_INFINITY, f64::INFINITY];
            }
            let corners = [
                scalar(tag, a[0], b[0]),
                scalar(tag, a[0], b[1]),
                scalar(tag, a[1], b[0]),
                scalar(tag, a[1], b[1]),
            ];
            if corners.iter().any(|v| v.is_nan()) {
                return [f64::NEG_INFINITY, f64::INFINITY];
            }
            [
                corners.into_iter().fold(f64::INFINITY, f64::min),
                corners.into_iter().fold(f64::NEG_INFINITY, f64::max),
            ]
        };
        walk(
            &self.expressions,
            id.0 as usize,
            false,
            &mut { limits },
            &combine,
        )
        .0[1]
    }
}

/// The pixels of the comparison `id` against `basis`, rounded once by the
/// caller; not a number for an entry that is not a comparison.
#[inline]
fn resolve_comparison(table: &CalcTable, id: CalcId, basis: LayoutUnit) -> f64 {
    if !is_header(&table.expressions[id.0 as usize]) {
        return f64::NAN;
    }
    calculation_result(table.at(id, basis))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{resolve_length, CalcTable, LengthValue};
    use crate::{Rounding, UnitDiagnostic};

    fn px(px: f64) -> CalcValue {
        CalcExpression {
            px,
            ..Default::default()
        }
        .into()
    }

    #[test]
    fn comparisons_resolve_once_and_keep_indefinite_percentages_unresolved() {
        let value = CalcValue::compare(
            CalcFunction::Clamp,
            vec![
                px(40.),
                CalcExpression {
                    percent: "50".parse().unwrap(),
                    px: 1.03125,
                    ..Default::default()
                }
                .into(),
                px(70.),
            ],
        )
        .unwrap();
        let mut table = CalcTable::default();
        let length = LengthValue::Calc(table.insert_value(value));
        let against = |basis| resolve_length(length, basis, &table).unwrap();
        let basis = |px| Some(LayoutUnit::from_raw(px * 64));
        assert_eq!(against(None), None);
        assert_eq!(against(basis(40)), basis(40));
        assert_eq!(against(basis(99)), Some(LayoutUnit::from_raw(3234)));
        assert_eq!(against(basis(200)), basis(70));

        let crossed =
            CalcValue::compare(CalcFunction::Clamp, vec![px(10.), px(5.), px(3.)]).unwrap();
        let crossed = LengthValue::Calc(table.insert_value(crossed));
        assert_eq!(
            resolve_length(crossed, None, &table).unwrap(),
            Some(LayoutUnit::from_raw(640)),
            "a comparison without a basis folds to its pixels"
        );
    }

    #[test]
    fn nested_comparisons_resolve_and_a_table_without_one_links_no_evaluator() {
        let half = CalcExpression {
            percent: "50".parse().unwrap(),
            ..Default::default()
        };
        let inner = CalcValue::compare(CalcFunction::Max, vec![px(10.), half.into()]).unwrap();
        let outer = CalcValue::compare(CalcFunction::Min, vec![inner, px(30.)]).unwrap();
        let mut table = CalcTable::default();
        let plain = LengthValue::Calc(table.insert(half));
        assert!(
            table.compare.is_none(),
            "a linear expression selects nothing"
        );
        let length = LengthValue::Calc(table.insert_value(outer));
        assert!(table.compare.is_some());
        let at = |px: i32, length| {
            resolve_length(length, Some(LayoutUnit::from_raw(px * 64)), &table).unwrap()
        };
        assert_eq!(at(10, length), Some(LayoutUnit::from_raw(640)));
        assert_eq!(at(40, length), Some(LayoutUnit::from_raw(1280)));
        assert_eq!(at(100, length), Some(LayoutUnit::from_raw(1920)));
        assert_eq!(at(40, plain), Some(LayoutUnit::from_raw(1280)));

        // A comparison entry in a table that selected no evaluator is refused.
        let mut bare = CalcTable::default();
        let marked =
            LengthValue::Calc(bare.insert(header(Operation::Function(CalcFunction::Min), 1)));
        bare.insert(half);
        assert_eq!(
            resolve_length(marked, Some(LayoutUnit::ZERO), &bare),
            Err(UnitDiagnostic::NanInput)
        );
        // An invalid comparison is refused as a not-a-number expression is.
        let nan = CalcValue::compare(CalcFunction::Max, vec![px(f64::NAN), px(1.)]).unwrap();
        let mut table = CalcTable::default();
        let nan = LengthValue::Calc(table.insert_value(nan));
        assert_eq!(
            resolve_length(nan, Some(LayoutUnit::ZERO), &table),
            Err(UnitDiagnostic::NanInput)
        );
    }

    /// Hostile lengths through the public table: a linear entry shaped like
    /// a comparison's header, non-finite and enormous terms, and comparison
    /// nesting at the node cap and one past it. Each resolves, saturates or
    /// is refused by a diagnostic; none is read as a header.
    #[test]
    fn hostile_lengths_are_refused_or_saturated_and_never_read_as_a_header() {
        let mut table = CalcTable::default();
        // Selects the comparison evaluator for this table.
        let real = CalcValue::compare(
            CalcFunction::Max,
            vec![
                px(2.),
                CalcExpression {
                    fraction: 0.5,
                    ..Default::default()
                }
                .into(),
            ],
        )
        .unwrap();
        let real = LengthValue::Calc(table.insert_value(real));
        // A linear expression with an infinite fraction and header pixels,
        // followed by entries a header would read as its arguments.
        let forged =
            LengthValue::Calc(table.insert(header(Operation::Function(CalcFunction::Max), 2)));
        table.insert(px_expression(1e9));
        table.insert(px_expression(7.));
        let basis = Some(LayoutUnit::from_raw(6400));
        assert_eq!(
            resolve_length(forged, basis, &table),
            Err(UnitDiagnostic::NanInput)
        );
        assert_eq!(
            table.resolve(
                match forged {
                    LengthValue::Calc(id) => id,
                    _ => unreachable!(),
                },
                LayoutUnit::from_raw(6400),
                Rounding::Trunc
            ),
            Err(UnitDiagnostic::NanInput)
        );
        assert_eq!(
            resolve_length(real, basis, &table),
            Ok(Some(LayoutUnit::from_raw(3200)))
        );
        for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 1e300, -1e300] {
            let px = LengthValue::Calc(table.insert(px_expression(value)));
            let fraction = LengthValue::Calc(table.insert(CalcExpression {
                fraction: value,
                ..Default::default()
            }));
            for length in [px, fraction] {
                match resolve_length(length, basis, &table) {
                    Ok(Some(_)) | Err(_) => (),
                    other => panic!("{value}: {other:?}"),
                }
            }
        }
        // Nesting: one leaf under 63 single-argument comparisons is 64 nodes.
        let nest = |depth: usize| {
            let mut value = px(1.);
            for _ in 0..depth {
                value = CalcValue::compare(CalcFunction::Min, vec![value])?;
            }
            Ok::<_, &str>(value)
        };
        assert!(nest(63).is_ok());
        assert_eq!(nest(64).unwrap_err(), "calc");
    }

    fn px_expression(px: f64) -> CalcExpression {
        CalcExpression {
            px,
            ..Default::default()
        }
    }

    #[test]
    fn comparison_visits_each_term_once_and_refuses_excess_work() {
        for count in [7, 63] {
            let value = CalcValue::compare(
                CalcFunction::Max,
                (0..count).map(|i| px(f64::from(i))).collect(),
            )
            .unwrap();
            let admissible = |work| work == count;
            let start = std::time::Instant::now();
            let mut visits = 0;
            let mut term = |expr: CalcExpression| {
                visits += 1;
                expr.px
            };
            let mut entries = Vec::new();
            value.flatten(&mut entries);
            assert_eq!(evaluate(&entries, 0, &mut term).0, f64::from(count - 1));
            assert!(admissible(visits));
            println!("{count} terms: {visits} visits in {:?}", start.elapsed());
            let mut visits = 0;
            evaluate(&entries, 0, &mut |expr| {
                // A duplicate evaluation of each leaf.
                visits += 1;
                core::hint::black_box(expr.at(LayoutUnit::ZERO));
                visits += 1;
                expr.at(LayoutUnit::ZERO)
            });
            assert!(!admissible(visits));
        }
        assert_eq!(
            CalcValue::compare(CalcFunction::Min, vec![px(0.); 64]),
            Err("calc")
        );
    }
}
