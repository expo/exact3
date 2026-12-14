use super::{Bound, Input};
use exact_plan::{Plan, StrId, TypeKind, TypesId};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

pub(super) type Quantity = usize;

#[derive(Clone, Copy)]
pub(super) enum Op {
    Sum,
    Product,
    NumberSum,
    NumberProduct,
    Maximum,
    Minimum,
}

#[derive(Clone, Copy)]
pub(super) enum Remedy {
    List = 1,
    Range = 2,
    Split = 4,
    Flat = 8,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct Remedies(u8);

impl Remedies {
    fn including(self, remedy: Remedy) -> Self {
        Self(self.0 | remedy as u8)
    }

    fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub(super) fn contains(self, remedy: Remedy) -> bool {
        self.0 & remedy as u8 != 0
    }
}

type Source = usize;

#[derive(Clone, Copy)]
pub(super) enum Cause {
    Input(Input),
    Both(Source, Source),
}

/// Input provenance shared by every site pointing to the same subexpression.
#[derive(Clone)]
pub struct Inputs {
    causes: Arc<[Cause]>,
    root: Source,
}

impl Inputs {
    /// The cause root's index within one analysis.
    pub(super) fn root(&self) -> usize {
        self.root
    }

    /// Inputs in dependency order, each listed once.
    pub fn values(&self) -> Vec<Input> {
        self.values_counted(&mut Visits::default())
    }

    pub(super) fn values_counted(&self, visits: &mut Visits) -> Vec<Input> {
        let mut pending = vec![self.root];
        let mut visited = HashSet::new();
        let mut seen = HashSet::new();
        let mut values = Vec::new();
        while let Some(source) = pending.pop() {
            visits.count(1);
            if !visited.insert(source) {
                continue;
            }
            match self.causes[source] {
                Cause::Input(input) if seen.insert(input) => values.push(input),
                Cause::Input(_) => {}
                Cause::Both(a, b) => pending.extend([b, a]),
            }
        }
        values
    }
}

impl PartialEq for Inputs {
    fn eq(&self, other: &Self) -> bool {
        self.values() == other.values()
    }
}

impl Eq for Inputs {}

impl std::fmt::Debug for Inputs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.values()).finish()
    }
}

#[derive(Clone, Copy)]
enum Estimate {
    AtMost(u64),
    Missing(Source),
}

#[derive(Clone, Copy)]
enum Term {
    Bound(Estimate),
    Pair(Op, Quantity, Quantity),
    Link(Quantity, Input),
    Project(Quantity, Input),
    Charged(Quantity, Remedy),
    Rows(Quantity, Remedy),
    RangeSize(Quantity),
}

impl Term {
    fn inputs(self) -> [Option<Quantity>; 2] {
        match self {
            Self::Bound(_) => [None, None],
            Self::Pair(_, a, b) => [Some(a), Some(b)],
            Self::Link(q, _)
            | Self::Project(q, _)
            | Self::Charged(q, _)
            | Self::Rows(q, _)
            | Self::RangeSize(q) => [Some(q), None],
        }
    }

    fn missing(self) -> Input {
        match self {
            Self::Link(_, input) => input,
            _ => Input::PlanValue,
        }
    }
}

#[derive(Clone, Copy)]
enum Visit {
    New,
    Active,
    Done(Estimate),
}

pub(super) const ZERO: Quantity = 0;
pub(super) const ONE: Quantity = 1;

#[derive(Default)]
pub(super) struct Visits {
    #[cfg(test)]
    pub(super) total: usize,
}

impl Visits {
    #[inline]
    pub(super) fn count(&mut self, _n: usize) {
        #[cfg(test)]
        {
            self.total += _n;
        }
    }
}

pub(super) struct Graph {
    terms: Vec<Term>,
    visits: Vec<Visit>,
    remedies: Vec<Remedies>,
    causes: Vec<Cause>,
    leaves: HashMap<Input, Source>,
    pub(super) work: Visits,
}

impl Graph {
    pub(super) fn new() -> Self {
        Self {
            terms: vec![
                Term::Bound(Estimate::AtMost(0)),
                Term::Bound(Estimate::AtMost(1)),
            ],
            visits: Vec::new(),
            remedies: Vec::new(),
            causes: Vec::new(),
            leaves: HashMap::new(),
            work: Visits::default(),
        }
    }

    #[inline]
    pub(super) fn count(&mut self, n: usize) {
        self.work.count(n);
    }

    fn add(&mut self, term: Term) -> Quantity {
        self.count(1);
        let id = self.terms.len();
        self.terms.push(term);
        id
    }

    pub(super) fn number(&mut self, n: u64) -> Quantity {
        match n {
            0 => ZERO,
            1 => ONE,
            _ => self.add(Term::Bound(Estimate::AtMost(n))),
        }
    }

    pub(super) fn input(&mut self, input: Input) -> Quantity {
        let leaf = self.leaf(input);
        self.add(Term::Bound(Estimate::Missing(leaf)))
    }

    fn leaf(&mut self, input: Input) -> Source {
        self.count(1);
        *self.leaves.entry(input).or_insert_with(|| {
            let at = self.causes.len();
            self.causes.push(Cause::Input(input));
            at
        })
    }

    fn both(&mut self, a: Source, b: Source) -> Source {
        self.count(1);
        match (self.causes[a], self.causes[b]) {
            (Cause::Input(Input::PlanValue), _) => b,
            (_, Cause::Input(Input::PlanValue)) => a,
            _ if a == b => a,
            _ => {
                let at = self.causes.len();
                self.causes.push(Cause::Both(a, b));
                at
            }
        }
    }

    pub(super) fn project(&mut self, of: Quantity, input: Input) -> Quantity {
        self.add(Term::Project(of, input))
    }

    pub(super) fn charge(&mut self, q: Quantity, remedy: Remedy) -> Quantity {
        if q == ZERO {
            q
        } else {
            self.add(Term::Charged(q, remedy))
        }
    }

    pub(super) fn range_size(&mut self, q: Quantity) -> Quantity {
        self.add(Term::RangeSize(q))
    }

    pub(super) fn rows(&mut self, q: Quantity) -> Quantity {
        let remedy = match self.terms[q] {
            Term::RangeSize(_) => Remedy::Range,
            _ => Remedy::List,
        };
        match q {
            ZERO | ONE => q,
            _ => self.add(Term::Rows(q, remedy)),
        }
    }

    pub(super) fn link(&mut self, from: Quantity, to: Quantity, fallback: Input) {
        self.count(1);
        self.terms[from] = Term::Link(to, fallback);
    }

    pub(super) fn pair(&mut self, op: Op, a: Quantity, b: Quantity) -> Quantity {
        match (op, a, b) {
            (Op::Product, ZERO, _)
            | (Op::Product, _, ZERO)
            | (Op::Minimum, ZERO, _)
            | (Op::Minimum, _, ZERO) => ZERO,
            (Op::Sum | Op::Maximum, ZERO, q)
            | (Op::Product, ONE, q)
            | (Op::Sum | Op::Maximum, q, ZERO)
            | (Op::Product, q, ONE) => q,
            (Op::Minimum | Op::Maximum, a, b) if a == b => a,
            _ => self.add(Term::Pair(op, a, b)),
        }
    }

    pub(super) fn solve(&mut self) -> Arc<[Cause]> {
        self.visits.resize(self.terms.len(), Visit::New);
        self.remedies.resize(self.terms.len(), Remedies::default());
        let mut stack = Vec::new();
        for root in 0..self.terms.len() {
            self.count(1);
            if !matches!(self.visits[root], Visit::New) {
                continue;
            }
            self.visits[root] = Visit::Active;
            stack.push((root, 0));
            while let Some((id, next)) = stack.last_mut() {
                self.count(1);
                let term = self.terms[*id];
                let inputs = term.inputs();
                if let Some(&child) = inputs.get(*next) {
                    *next += 1;
                    if let Some(child) = child.filter(|c| matches!(self.visits[*c], Visit::New)) {
                        self.visits[child] = Visit::Active;
                        stack.push((child, 0));
                    }
                    continue;
                }
                let estimate = match term {
                    Term::Bound(bound) => bound,
                    Term::Pair(op, a, b) => {
                        let a = self.estimate(a);
                        let b = self.estimate(b);
                        self.combine(op, a, b)
                    }
                    Term::Link(to, _)
                    | Term::Charged(to, _)
                    | Term::Rows(to, _)
                    | Term::RangeSize(to) => self.estimate(to),
                    Term::Project(of, fallback) => match self.estimate(of) {
                        Estimate::Missing(source) => match self.causes[source] {
                            Cause::Input(input) => {
                                Estimate::Missing(self.leaf(prefer(input, fallback)))
                            }
                            Cause::Both(..) => Estimate::Missing(source),
                        },
                        Estimate::AtMost(_) => Estimate::Missing(self.leaf(fallback)),
                    },
                };
                if !matches!(estimate, Estimate::AtMost(0)) {
                    self.remedies[*id] = match term {
                        Term::Charged(q, remedy) => self.remedies[q].including(remedy),
                        Term::Rows(q, remedy) if matches!(estimate, Estimate::Missing(_)) => {
                            self.remedies[q].including(remedy)
                        }
                        Term::Rows(q, _) => self.remedies[q],
                        Term::Pair(_, a, b) => self.remedies[a].union(self.remedies[b]),
                        Term::Link(q, _) | Term::RangeSize(q) => self.remedies[q],
                        Term::Bound(_) | Term::Project(_, _) => Remedies::default(),
                    };
                }
                self.visits[*id] = Visit::Done(estimate);
                stack.pop();
            }
        }
        self.count(self.causes.len());
        std::mem::take(&mut self.causes).into()
    }

    pub(super) fn remedies(&self, q: Quantity) -> Remedies {
        self.remedies[q]
    }

    pub(super) fn bound(&self, q: Quantity, causes: &Arc<[Cause]>) -> Bound {
        match self.visits[q] {
            Visit::Done(Estimate::AtMost(n)) => Bound::AtMost(n),
            Visit::Done(Estimate::Missing(root)) => match causes[root] {
                Cause::Input(input) => Bound::FromInput(input),
                Cause::Both(..) => Bound::FromInputs(Inputs {
                    causes: causes.clone(),
                    root,
                }),
            },
            _ => unreachable!("quantity has not been visited"),
        }
    }

    fn estimate(&mut self, q: Quantity) -> Estimate {
        match self.visits[q] {
            Visit::Done(bound) => bound,
            Visit::Active => Estimate::Missing(self.leaf(self.terms[q].missing())),
            Visit::New => unreachable!("quantity has not been visited"),
        }
    }

    fn combine(&mut self, op: Op, a: Estimate, b: Estimate) -> Estimate {
        use Estimate::{AtMost, Missing};
        match (op, a, b) {
            (Op::Product | Op::Minimum, AtMost(0), _)
            | (Op::Product | Op::Minimum, _, AtMost(0)) => AtMost(0),
            (Op::NumberSum | Op::NumberProduct, AtMost(a), AtMost(b)) => {
                // Above this grid an integer ceiling may round down when
                // the VM converts it to a double for a subsequent operation.
                const MAX_EXACT_INTEGER: u64 = 1 << 53;
                let result = match op {
                    Op::NumberSum => a.checked_add(b),
                    _ => a.checked_mul(b),
                };
                match result.filter(|&n| n <= MAX_EXACT_INTEGER) {
                    Some(n) => AtMost(n),
                    None => Missing(self.leaf(Input::PlanValue)),
                }
            }
            (_, AtMost(a), AtMost(b)) => AtMost(match op {
                Op::Sum => a.saturating_add(b),
                Op::Product => a.saturating_mul(b),
                Op::Maximum => a.max(b),
                Op::Minimum => a.min(b),
                Op::NumberSum | Op::NumberProduct => unreachable!(),
            }),
            (Op::Minimum, bound @ AtMost(_), _) | (Op::Minimum, _, bound @ AtMost(_)) => bound,
            (_, Missing(a), Missing(b)) => Missing(self.both(a, b)),
            (_, unknown @ Missing(_), _) | (_, _, unknown @ Missing(_)) => unknown,
        }
    }
}

pub(super) fn prefer(a: Input, b: Input) -> Input {
    match (a, b) {
        (Input::PlanValue, _) => b,
        (
            Input::Row(_),
            Input::Reply(_)
            | Input::Mutation(_)
            | Input::Route
            | Input::RouteStack
            | Input::RouteParameter(_)
            | Input::Query(_),
        ) => b,
        _ => a,
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Form {
    Typed(TypesId),
    List(usize),
    EmptyItem,
    Absent,
    Option(usize),
    Record(usize, usize),
    Number,
    Nonnegative,
    Text,
    Other,
    Unknown,
}

#[derive(Clone, Copy)]
pub(super) enum Literal {
    Number(f64),
    Text(StrId),
    Other,
}

impl PartialEq for Literal {
    fn eq(&self, other: &Self) -> bool {
        match (*self, *other) {
            (Self::Number(a), Self::Number(b)) => a.to_bits() == b.to_bits(),
            (Self::Text(a), Self::Text(b)) => a == b,
            (Self::Other, Self::Other) => true,
            _ => false,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Value {
    pub(super) size: Quantity,
    pub(super) form: Form,
    pub(super) input: Input,
    pub(super) literal: Literal,
}

impl Value {
    pub(super) fn measured(size: Quantity, form: Form, input: Input) -> Self {
        Self {
            size,
            form,
            input,
            literal: Literal::Other,
        }
    }

    pub(super) fn uses_list(self, plan: &Plan) -> bool {
        match self.form {
            Form::Typed(ty) => plan.type_(ty).kind == TypeKind::List,
            Form::List(_) | Form::Unknown => true,
            _ => false,
        }
    }

    pub(super) fn number(self) -> Option<f64> {
        match self.literal {
            Literal::Number(n) => Some(n),
            _ => None,
        }
    }

    pub(super) fn nonnegative(self) -> bool {
        self.form == Form::Nonnegative || self.number().is_some_and(|n| n >= 0.0)
    }
}
