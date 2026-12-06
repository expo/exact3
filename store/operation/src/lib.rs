#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod agent;
pub mod form;
mod sha256;

pub use agent::{
    authorize_and_evaluate, authorize_and_evaluate_with_nonce, dry_run, dry_run_authorized,
    dry_run_authorized_with_nonce, dry_run_with_nonce, probe_affordances,
    probe_affordances_with_nonce, verify_receipt, verify_receipt_with_nonce, Affordance, Candidate,
    CommitReceipt, DelegationDenial, DelegationPolicy, DryRun, EffectCeiling, EffectClass,
    Footprint, ProbeEntry, ReceiptCheck,
};

use form::{
    Compare, Form, Instruction, Type, MAX_FIELDS, MAX_KEY_ARITY, MAX_READS, MAX_SETS, MAX_STACK,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Value<'a> {
    Text(&'a str),
    Int(i64),
    Bool(bool),
}

impl Value<'_> {
    fn ty(self) -> Type {
        match self {
            Self::Text(_) => Type::Text,
            Self::Int(_) => Type::Int,
            Self::Bool(_) => Type::Bool,
        }
    }

    fn boolean<E>(self) -> Result<bool, Stop<E>> {
        match self {
            Self::Bool(value) => Ok(value),
            _ => Err(Stop::Invalid),
        }
    }

    fn compare<E>(self, other: Self, comparison: Compare) -> Result<bool, Stop<E>> {
        match comparison {
            Compare::Eq | Compare::Ne if self.ty() == other.ty() => {
                Ok((self == other) == (comparison == Compare::Eq))
            }
            _ => {
                let (Self::Int(left), Self::Int(right)) = (self, other) else {
                    return Err(Stop::Invalid);
                };
                Ok(match comparison {
                    Compare::Lt => left < right,
                    Compare::Le => left <= right,
                    Compare::Gt => left > right,
                    Compare::Ge => left >= right,
                    Compare::Eq | Compare::Ne => return Err(Stop::Invalid),
                })
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Held<T> {
    Yes(T),
    NotHeld,
}

/// An immutable snapshot for one decision.
///
/// Each row answers only to its declared primary key.
pub trait Reads<'a> {
    type Row: Copy;
    type Error;

    fn key(
        &self,
        collection: u16,
        key: &[Value<'a>],
    ) -> Result<Held<Option<Self::Row>>, Self::Error>;
    /// Return None when the field has no representable value.
    fn field(&self, row: Self::Row, field: u32) -> Option<Value<'a>>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Changed,
    Unchanged,
    Refused(u8),
    NotHeld,
    Arguments,
    Stored { slot: u8, field: u32 },
    Fault,
}

pub struct Read<'view, 'a, Row> {
    pub collection: u16,
    pub key: &'view [Value<'a>],
    pub found: Held<Option<Row>>,
}

pub struct Change<'view, 'a, Row> {
    pub collection: u16,
    pub key: &'view [Value<'a>],
    pub row: Row,
    group: usize,
    proposals: &'view [Proposal<'a>],
}

impl<'a, Row: Copy> Change<'_, 'a, Row> {
    pub fn fields(&self) -> impl Iterator<Item = (u32, Value<'a>)> + '_ {
        self.proposals.iter().filter_map(|proposal| {
            (proposal.group == self.group && proposal.changed)
                .then_some((proposal.field, proposal.value))
        })
    }

    /// Yield `(field, before, after)` for each net changed field against the immutable snapshot
    /// (LLP 1213.000 D2).
    pub fn diffs<'r, R: Reads<'a, Row = Row>>(
        &'r self,
        reads: &'r R,
    ) -> impl Iterator<Item = (u32, Option<Value<'a>>, Value<'a>)> + 'r {
        self.fields()
            .map(move |(field, after)| (field, reads.field(self.row, field), after))
    }
}

const EMPTY_VALUE: Value<'static> = Value::Bool(false);

#[derive(Clone, Copy)]
struct KeyRead<'a, Row> {
    collection: u16,
    key: [Value<'a>; MAX_KEY_ARITY],
    arity: usize,
    found: Held<Option<Row>>,
}

impl<'a, Row> KeyRead<'a, Row> {
    const EMPTY: Self = Self {
        collection: 0,
        key: [EMPTY_VALUE; MAX_KEY_ARITY],
        arity: 0,
        found: Held::NotHeld,
    };

    fn terms(&self) -> &[Value<'a>] {
        &self.key[..self.arity]
    }
}

#[derive(Clone, Copy)]
struct Proposal<'a> {
    group: usize,
    field: u32,
    value: Value<'a>,
    changed: bool,
}

impl Proposal<'_> {
    const EMPTY: Self = Self {
        group: 0,
        field: 0,
        value: EMPTY_VALUE,
        changed: false,
    };
}

pub struct Evaluation<'a, Row> {
    verdict: Option<Verdict>,
    reads: [KeyRead<'a, Row>; MAX_READS],
    read_count: usize,
    groups: [usize; MAX_SETS],
    group_count: usize,
    proposals: [Proposal<'a>; MAX_SETS * MAX_FIELDS],
    proposal_count: usize,
    #[cfg(test)]
    steps: usize,
}

impl<'a, Row: Copy> Evaluation<'a, Row> {
    pub fn new() -> Self {
        Self {
            verdict: None,
            reads: [KeyRead::EMPTY; MAX_READS],
            read_count: 0,
            groups: [0; MAX_SETS],
            group_count: 0,
            proposals: [Proposal::EMPTY; MAX_SETS * MAX_FIELDS],
            proposal_count: 0,
            #[cfg(test)]
            steps: 0,
        }
    }

    pub fn verdict(&self) -> Option<Verdict> {
        self.verdict
    }

    pub fn reads(&self) -> impl Iterator<Item = Read<'_, 'a, Row>> {
        self.reads[..self.read_count].iter().map(|read| Read {
            collection: read.collection,
            key: read.terms(),
            found: read.found,
        })
    }

    pub fn changes(&self) -> impl Iterator<Item = Change<'_, 'a, Row>> {
        let proposals = &self.proposals[..self.proposal_count];
        self.groups[..self.group_count]
            .iter()
            .enumerate()
            .filter_map(move |(group, &index)| {
                if !proposals
                    .iter()
                    .any(|entry| entry.group == group && entry.changed)
                {
                    return None;
                }
                let read = &self.reads[index];
                let Held::Yes(Some(row)) = read.found else {
                    return None;
                };
                Some(Change {
                    collection: read.collection,
                    key: read.terms(),
                    row,
                    group,
                    proposals,
                })
            })
    }

    pub(crate) fn reset(&mut self) {
        self.verdict = None;
        self.read_count = 0;
        self.group_count = 0;
        self.proposal_count = 0;
        #[cfg(test)]
        {
            self.steps = 0;
        }
    }

    pub(crate) fn clear_changes(&mut self) {
        self.group_count = 0;
        self.proposal_count = 0;
    }

    fn record_key<E>(
        &mut self,
        collection: u16,
        key: &[Value<'a>],
        found: Held<Option<Row>>,
    ) -> Result<(), Stop<E>> {
        let index = self.read_count;
        let entry = self.reads.get_mut(index).ok_or(Stop::Invalid)?;
        entry
            .key
            .get_mut(..key.len())
            .ok_or(Stop::Invalid)?
            .copy_from_slice(key);
        entry.arity = key.len();
        entry.collection = collection;
        entry.found = found;
        self.read_count += 1;
        Ok(())
    }

    fn row<E>(&self, index: usize) -> Result<Row, Stop<E>> {
        let read = self.reads[..self.read_count]
            .get(index)
            .ok_or(Stop::Invalid)?;
        match read.found {
            Held::Yes(Some(row)) => Ok(row),
            _ => Err(Stop::Invalid),
        }
    }

    fn group<E>(&mut self, index: usize) -> Result<usize, Stop<E>> {
        let read = &self.reads[index];
        for (group, &existing) in self.groups[..self.group_count].iter().enumerate() {
            if index == existing {
                return Ok(group);
            }
            let other = &self.reads[existing];
            if read.collection == other.collection && read.terms() == other.terms() {
                return Ok(group);
            }
        }
        let group = self.group_count;
        *self.groups.get_mut(group).ok_or(Stop::Invalid)? = index;
        self.group_count += 1;
        Ok(group)
    }

    fn propose<E>(&mut self, proposal: Proposal<'a>) -> Result<(), Stop<E>> {
        let index = self.proposals[..self.proposal_count]
            .iter()
            .position(|entry| entry.group == proposal.group && entry.field == proposal.field);
        let index = match index {
            Some(index) => index,
            None => {
                let index = self.proposal_count;
                if index == self.proposals.len() {
                    return Err(Stop::Invalid);
                }
                self.proposal_count += 1;
                index
            }
        };
        self.proposals[index] = proposal;
        Ok(())
    }
}

impl<Row: Copy> Default for Evaluation<'_, Row> {
    fn default() -> Self {
        Self::new()
    }
}

struct Stack<T> {
    values: [T; MAX_STACK],
    len: usize,
}

impl<T: Copy> Stack<T> {
    fn new(empty: T) -> Self {
        Self {
            values: [empty; MAX_STACK],
            len: 0,
        }
    }

    fn len(&self) -> usize {
        self.len
    }

    fn push(&mut self, value: T) -> Option<()> {
        *self.values.get_mut(self.len)? = value;
        self.len += 1;
        Some(())
    }

    fn take(&mut self, count: usize) -> Option<&[T]> {
        let end = self.len;
        self.len = end.checked_sub(count)?;
        Some(&self.values[self.len..end])
    }

    fn one(&mut self) -> Option<T> {
        let &[value] = self.take(1)? else { return None };
        Some(value)
    }

    fn two(&mut self) -> Option<(T, T)> {
        let &[left, right] = self.take(2)? else {
            return None;
        };
        Some((left, right))
    }
}

enum Stop<E> {
    Invalid,
    Verdict(Verdict),
    Key(E),
}

pub fn evaluate<'a, R: Reads<'a>>(
    form: &Form<'a>,
    arguments: &[Value<'a>],
    reads: &R,
    out: &mut Evaluation<'a, R::Row>,
) -> Result<Verdict, R::Error> {
    evaluate_observed(form, arguments, reads, out, None)
}

pub(crate) fn evaluate_observed<'a, R: Reads<'a>>(
    form: &Form<'a>,
    arguments: &[Value<'a>],
    reads: &R,
    out: &mut Evaluation<'a, R::Row>,
    observer: Option<&mut sha256::Sha256>,
) -> Result<Verdict, R::Error> {
    out.reset();
    let verdict = match run(form, arguments, reads, out, observer) {
        Ok(()) => {
            if out.proposals[..out.proposal_count]
                .iter()
                .any(|entry| entry.changed)
            {
                Verdict::Changed
            } else {
                Verdict::Unchanged
            }
        }
        Err(stop) => {
            out.clear_changes();
            match stop {
                Stop::Verdict(verdict) => verdict,
                Stop::Invalid => Verdict::Fault,
                Stop::Key(error) => {
                    out.read_count = 0;
                    return Err(error);
                }
            }
        }
    };
    out.verdict = Some(verdict);
    Ok(verdict)
}

fn run<'a, R: Reads<'a>>(
    form: &Form<'a>,
    arguments: &[Value<'a>],
    reads: &R,
    out: &mut Evaluation<'a, R::Row>,
    mut observer: Option<&mut sha256::Sha256>,
) -> Result<(), Stop<R::Error>> {
    let params = form.params();
    if arguments.len() != params.count()
        || !form
            .params()
            .zip(arguments)
            .all(|(param, &arg)| param == arg.ty())
    {
        return Err(Stop::Verdict(Verdict::Arguments));
    }

    let mut stack = Stack::new(EMPTY_VALUE);
    for op in form.instructions() {
        #[cfg(test)]
        {
            out.steps += 1;
        }
        let value = match op {
            Instruction::Param(index) => *arguments.get(usize::from(index)).ok_or(Stop::Invalid)?,
            Instruction::Text(text) => Value::Text(text),
            Instruction::Int(int) => Value::Int(int),
            Instruction::Bool(bool) => Value::Bool(bool),
            Instruction::Field { slot, field, ty } => {
                let row = out.row(usize::from(slot))?;
                match stored(reads, row, slot, field, ty) {
                    Ok(value) => {
                        if let Some(hasher) = observer.as_deref_mut() {
                            agent::hash_field_read(hasher, slot, field, Some(value));
                        }
                        value
                    }
                    Err(err) => {
                        if let Some(hasher) = observer.as_deref_mut() {
                            agent::hash_field_read(hasher, slot, field, None);
                        }
                        return Err(err);
                    }
                }
            }
            Instruction::Bytes => {
                let Value::Text(text) = stack.one().ok_or(Stop::Invalid)? else {
                    return Err(Stop::Invalid);
                };
                Value::Int(text.len() as i64)
            }
            Instruction::Compare(comparison) => {
                let (left, right) = stack.two().ok_or(Stop::Invalid)?;
                Value::Bool(left.compare(right, comparison)?)
            }
            Instruction::And | Instruction::Or => {
                let (left, right) = stack.two().ok_or(Stop::Invalid)?;
                let (left, right) = (left.boolean()?, right.boolean()?);
                Value::Bool(if op == Instruction::And {
                    left && right
                } else {
                    left || right
                })
            }
            Instruction::Not => Value::Bool(!stack.one().ok_or(Stop::Invalid)?.boolean()?),
            Instruction::Require { code } => {
                let passed = stack.one().ok_or(Stop::Invalid)?.boolean()?;
                empty(&stack)?;
                if !passed {
                    return Err(Stop::Verdict(Verdict::Refused(code)));
                }
                continue;
            }
            Instruction::Key {
                collection,
                arity,
                slot,
                absent,
            } => {
                let key = statement(&mut stack, usize::from(arity))?;
                if usize::from(slot) != out.read_count {
                    return Err(Stop::Invalid);
                }
                let found = reads.key(collection, key).map_err(Stop::Key)?;
                out.record_key(collection, key, found)?;
                if let Some(hasher) = observer.as_deref_mut() {
                    agent::hash_key_read(hasher, collection, key, found);
                }
                match found {
                    Held::Yes(Some(_)) => {}
                    Held::Yes(None) => return Err(Stop::Verdict(Verdict::Refused(absent))),
                    Held::NotHeld => return Err(Stop::Verdict(Verdict::NotHeld)),
                }
                continue;
            }
            Instruction::Set {
                collection,
                slot,
                fields,
            } => {
                let values = statement(&mut stack, fields.len())?;
                let index = usize::from(slot);
                let row = out.row(index)?;
                if out.reads[index].collection != collection {
                    return Err(Stop::Invalid);
                }
                let group = out.group(index)?;
                for (field, &value) in fields.iter().zip(values) {
                    let old = match stored(reads, row, slot, field, value.ty()) {
                        Ok(old) => {
                            if let Some(hasher) = observer.as_deref_mut() {
                                agent::hash_set_precheck(
                                    hasher,
                                    collection,
                                    slot,
                                    field,
                                    Some(old),
                                );
                            }
                            old
                        }
                        Err(err) => {
                            if let Some(hasher) = observer.as_deref_mut() {
                                agent::hash_set_precheck(hasher, collection, slot, field, None);
                            }
                            return Err(err);
                        }
                    };
                    out.propose(Proposal {
                        group,
                        field,
                        value,
                        changed: old != value,
                    })?;
                }
                continue;
            }
        };
        stack.push(value).ok_or(Stop::Invalid)?;
    }
    empty(&stack)
}

fn empty<E>(stack: &Stack<Value<'_>>) -> Result<(), Stop<E>> {
    if stack.len() != 0 {
        return Err(Stop::Invalid);
    }
    Ok(())
}

fn statement<'stack, 'a, E>(
    stack: &'stack mut Stack<Value<'a>>,
    arity: usize,
) -> Result<&'stack [Value<'a>], Stop<E>> {
    if stack.len() != arity {
        return Err(Stop::Invalid);
    }
    stack.take(arity).ok_or(Stop::Invalid)
}

fn stored<'a, R: Reads<'a>>(
    reads: &R,
    row: R::Row,
    slot: u8,
    field: u32,
    ty: Type,
) -> Result<Value<'a>, Stop<R::Error>> {
    reads
        .field(row, field)
        .filter(|value| value.ty() == ty)
        .ok_or(Stop::Verdict(Verdict::Stored { slot, field }))
}

#[cfg(test)]
#[path = "../tests/checks/work.rs"]
mod tests;
