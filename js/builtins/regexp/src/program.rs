use crate::{
    fold, heap,
    matcher::Budget,
    pattern::{Branch, ClassItem, Expr, Pattern, IGNORE_CASE, UNICODE},
};
use exact_js_vm_api::{Failure, Refusal};
use std::collections::BTreeMap;

const WORD: usize = 4;
const ROW: usize = 7 * WORD;
const HEADER: usize = 2 * WORD;
const NAMED: u32 = 1 << 31;
pub const MODIFIERS: u32 = 1 << 8;

/// One list declares the program's operations and their decoding.
macro_rules! operations {
    ($($op:ident),+ $(,)?) => {
        #[repr(u32)]
        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        pub enum Op {
            $($op),+
        }
        impl Op {
            fn decode(n: u32) -> Option<Self> {
                const OPS: &[Op] = &[$(Op::$op),+];
                OPS.get(n as usize).copied()
            }
        }
    };
}
operations! {
    Accept, Char, Any, Start, End, Boundary, Backref, Class, Range, Digit, Space, Word, Save,
    Split, Jump, Look, LookEnd, InitRepeat, Repeat, RepeatEnd, Clear, NamedBackref, RefSlot,
    Property, GreedyAtom,
}

pub struct Program<'a> {
    pub captures: u32,
    pub repeats: u32,
    code: &'a [u8],
    names: &'a [u8],
}

impl<'a> Program<'a> {
    pub fn read(bytes: &'a [u8]) -> Option<Self> {
        let (header, code) = bytes.split_at_checked(HEADER)?;
        let (captures, repeats) = header.split_at(WORD);
        let captures = u32::from_le_bytes(captures.try_into().ok()?);
        let (code, names) = if captures & NAMED != 0 {
            let (size, content) = code.split_at_checked(WORD)?;
            content.split_at_checked(u32::from_le_bytes(size.try_into().ok()?) as usize)?
        } else {
            (code, &[][..])
        };
        if code.is_empty() || !code.len().is_multiple_of(ROW) {
            return None;
        }
        Some(Self {
            captures: captures & !NAMED,
            repeats: u32::from_le_bytes(repeats.try_into().ok()?),
            code,
            names,
        })
    }

    pub fn names(&self) -> impl Iterator<Item = Option<(usize, &'a [u8])>> {
        let mut bytes = self.names;
        let captures = self.captures;
        std::iter::from_fn(move || {
            if bytes.is_empty() {
                return None;
            }
            let entry = (|| {
                let (header, rest) = bytes.split_at_checked(8)?;
                let group = u32::from_le_bytes(header[..4].try_into().ok()?);
                let len = u32::from_le_bytes(header[4..].try_into().ok()?) as usize;
                let (label, tail) = rest.split_at_checked(len.checked_mul(2)?)?;
                bytes = tail;
                (group > 0 && group <= captures && !label.is_empty())
                    .then_some((group as usize, label))
            })();
            if entry.is_none() {
                bytes = &[];
            }
            Some(entry)
        })
    }

    pub fn instruction(&self, pc: u32) -> Option<(Op, [u32; 6])> {
        let start = (pc as usize).checked_mul(ROW)?;
        let mut words = self
            .code
            .get(start..start.checked_add(ROW)?)?
            .chunks_exact(WORD)
            .map(|w| u32::from_le_bytes(w.try_into().unwrap()));
        let op = Op::decode(words.next()?)?;
        Some((op, std::array::from_fn(|_| words.next().unwrap())))
    }
}

struct Compiler<'p, 'b> {
    rows: Vec<[u32; 7]>,
    repeats: u32,
    flags: u8,
    outer_flags: u8,
    budget: &'b mut dyn Budget,
    names: &'p BTreeMap<&'p [u16], Vec<(u32, usize)>>,
    properties: Option<&'p crate::properties::Table>,
    temporary: usize,
}

pub fn compile(
    pattern: Pattern,
    flags: u8,
    properties: Option<&crate::properties::Table>,
    budget: &mut dyn Budget,
) -> Result<Vec<u8>, Failure> {
    let mut names: BTreeMap<&[u16], Vec<(u32, usize)>> = BTreeMap::new();
    let mut name_bytes = 0usize;
    for name in &pattern.names {
        let matches = names.entry(&name.label).or_default();
        for &(_, other) in matches.iter() {
            if !disjoint(&pattern.branches, name.branch, other, budget)? {
                return Err(Failure::Thrown(
                    "SyntaxError: duplicate regular expression group name".into(),
                ));
            }
        }
        matches.push((name.group, name.branch));
        name_bytes = name_bytes
            .checked_add(8 + name.label.len() * 2)
            .ok_or_else(heap)?;
    }
    let mut compiler = Compiler {
        rows: Vec::new(),
        repeats: 0,
        flags,
        outer_flags: flags,
        budget,
        names: &names,
        properties,
        temporary: 0,
    };
    compiler.emit(&pattern.expression, false)?;
    compiler.add(Op::Accept, &[])?;
    let rows = ROW * compiler.rows.len();
    let named = !pattern.names.is_empty();
    let output = HEADER
        .checked_add(rows)
        .and_then(|n| n.checked_add(name_bytes))
        .and_then(|n| n.checked_add(if named { WORD } else { 0 }))
        .ok_or_else(heap)?;
    compiler.budget.memory(
        output
            .checked_add(crate::requested(compiler.rows.len()) * ROW)
            .ok_or_else(heap)?,
    )?;
    let mut bytes = Vec::with_capacity(output);
    let captures = if named {
        pattern.captures | NAMED
    } else {
        pattern.captures
    };
    let mut emit = |word: u32| bytes.extend_from_slice(&word.to_le_bytes());
    emit(captures);
    emit(compiler.repeats);
    if named {
        emit(u32::try_from(rows).map_err(|_| heap())?);
    }
    for word in compiler.rows.into_iter().flatten() {
        emit(word);
    }
    for name in pattern.names {
        bytes.extend_from_slice(&name.group.to_le_bytes());
        bytes.extend_from_slice(&(name.label.len() as u32).to_le_bytes());
        for unit in name.label {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
    }
    Ok(bytes)
}

fn disjoint(
    branches: &[Branch],
    mut a: usize,
    mut b: usize,
    budget: &mut dyn Budget,
) -> Result<bool, Failure> {
    use std::cmp::Ordering;
    while a != usize::MAX && b != usize::MAX {
        budget.spend(1)?;
        let (left, right) = (&branches[a], &branches[b]);
        match left.region.cmp(&right.region) {
            Ordering::Greater => a = left.parent,
            Ordering::Less => b = right.parent,
            Ordering::Equal => return Ok(a != b),
        }
    }
    Ok(false)
}

// Canonicalize in the legacy grammar by the single-code-unit uppercase mapping.
pub fn canonical(c: u32, flags: u8) -> u32 {
    if flags & IGNORE_CASE == 0 {
        return c;
    }
    if flags & UNICODE != 0 {
        return fold::canonical(c);
    }
    let Some(ch) = char::from_u32(c) else {
        return c;
    };
    let mut upper = ch.to_uppercase();
    let first = upper.next().unwrap() as u32;
    if upper.next().is_none() && first <= 0xffff && (c < 128 || first >= 128) {
        first
    } else {
        c
    }
}

impl Compiler<'_, '_> {
    fn pc(&self) -> u32 {
        self.rows.len() as u32
    }

    fn add(&mut self, op: Op, args: &[u32]) -> Result<usize, Failure> {
        let pc = self.rows.len();
        let old = crate::requested(pc);
        let capacity = crate::requested(pc + 1);
        if capacity > old {
            let bytes = (capacity + old).checked_mul(ROW).ok_or_else(heap)?;
            self.budget
                .memory(bytes.checked_add(self.temporary).ok_or_else(heap)?)?;
            self.rows
                .try_reserve_exact(capacity - pc)
                .map_err(|_| heap())?;
        }
        let mut row = [0; 7];
        row[0] = op as u32;
        row[1..1 + args.len()].copy_from_slice(args);
        if self.flags != self.outer_flags {
            row[6] = MODIFIERS | u32::from(self.flags);
        }
        self.rows.push(row);
        Ok(pc)
    }

    fn emit(&mut self, node: &Expr, backward: bool) -> Result<(), Failure> {
        match node {
            Expr::Sequence(terms) => {
                for i in 0..terms.len() {
                    let index = if backward { terms.len() - i - 1 } else { i };
                    self.emit(&terms[index], backward)?;
                }
            }
            Expr::Alternate(alternatives) => {
                let (last, first) = alternatives.split_last().unwrap();
                let mut ends = Vec::with_capacity(first.len());
                for branch in first {
                    let split = self.add(Op::Split, &[0])?;
                    self.emit(branch, backward)?;
                    ends.push(self.add(Op::Jump, &[0])?);
                    self.rows[split][1] = self.pc();
                }
                self.emit(last, backward)?;
                for end in ends {
                    self.rows[end][1] = self.pc();
                }
            }
            Expr::Modifiers(set, clear, body) => {
                let outer = self.flags;
                self.flags = (outer | set) & !clear;
                let emitted = self.emit(body, backward);
                self.flags = outer;
                emitted?;
            }
            Expr::Capture(group, inner) => {
                let slot = 2 * (group - 1);
                self.add(Op::Save, &[slot + u32::from(backward)])?;
                self.emit(inner, backward)?;
                self.add(Op::Save, &[slot + u32::from(!backward)])?;
            }
            Expr::Look {
                positive,
                backward,
                body,
            } => {
                let entry = self.add(Op::Look, &[0, u32::from(*positive), u32::from(*backward)])?;
                self.emit(body, *backward)?;
                self.add(Op::LookEnd, &[])?;
                self.rows[entry][1] = self.pc();
            }
            Expr::Repeat {
                body,
                count,
                greedy: true,
                captures,
            } if captures.is_empty()
                && matches!(**body, Expr::Literal(_) | Expr::Any | Expr::Class(..)) =>
            {
                let entry = self.add(Op::GreedyAtom, &[count.start, count.end, 0])?;
                self.emit(body, backward)?;
                self.rows[entry][3] = self.pc();
            }
            Expr::Repeat {
                body,
                count,
                greedy,
                captures,
            } => {
                let id = self.repeats;
                self.repeats += 1;
                self.add(Op::InitRepeat, &[id])?;
                let entry = self.add(
                    Op::Repeat,
                    &[id, count.start, count.end, 0, u32::from(*greedy)],
                )?;
                if !captures.is_empty() {
                    self.add(
                        Op::Clear,
                        &[2 * (captures.start - 1), 2 * (captures.end - 1)],
                    )?;
                }
                self.emit(body, backward)?;
                self.add(Op::RepeatEnd, &[id, count.start, entry as u32])?;
                self.rows[entry][4] = self.pc();
            }
            Expr::Literal(_)
            | Expr::Class(..)
            | Expr::Any
            | Expr::Start
            | Expr::End
            | Expr::Boundary(_)
            | Expr::Backref(_)
            | Expr::NamedRef(_) => self.atom(node)?,
        }
        Ok(())
    }

    /// A term that holds no term. `emit` recurses once a level of nesting,
    /// and an unoptimized build would give these arms' slots to every level.
    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    fn atom(&mut self, node: &Expr) -> Result<(), Failure> {
        match node {
            Expr::Literal(ch) => {
                self.add(Op::Char, &[canonical(*ch, self.flags)])?;
            }
            Expr::Class(items, invert) => {
                let header = self.add(Op::Class, &[0, u32::from(*invert)])?;
                for item in items {
                    self.class_item(item)?;
                }
                self.rows[header][1] = self.pc();
            }
            Expr::Any => {
                self.add(Op::Any, &[])?;
            }
            Expr::Start => {
                self.add(Op::Start, &[])?;
            }
            Expr::End => {
                self.add(Op::End, &[])?;
            }
            Expr::Boundary(positive) => {
                self.add(Op::Boundary, &[u32::from(*positive)])?;
            }
            Expr::Backref(group) => {
                self.add(Op::Backref, &[2 * (group - 1)])?;
            }
            Expr::NamedRef(name) => {
                let names = self.names;
                let matches = names.get(name.as_slice()).ok_or_else(|| {
                    Failure::Thrown("SyntaxError: unknown regular expression group name".into())
                })?;
                if matches.len() == 1 {
                    self.add(Op::Backref, &[2 * (matches[0].0 - 1)])?;
                } else {
                    let header = self.add(Op::NamedBackref, &[0])?;
                    for &(group, _) in matches {
                        self.budget.spend(1)?;
                        self.add(Op::RefSlot, &[2 * (group - 1)])?;
                    }
                    self.rows[header][1] = self.pc();
                }
            }
            _ => unreachable!("a term that holds terms"),
        }
        Ok(())
    }

    fn class_item(&mut self, item: &ClassItem) -> Result<(), Failure> {
        match *item {
            ClassItem::Range(a, b) => {
                if a == b {
                    let ch = canonical(a, self.flags);
                    self.add(Op::Range, &[ch, ch])?;
                    return Ok(());
                }
                self.add(Op::Range, &[a, b])?;
                if self.flags & IGNORE_CASE == 0 {
                    return Ok(());
                }
                if self.flags & UNICODE != 0 {
                    for (first, last) in fold::extra_ranges(a, b) {
                        self.budget.spend(1)?;
                        if first < a || last > b {
                            self.add(Op::Range, &[first, last])?;
                        }
                    }
                } else {
                    self.budget.spend((b - a + 1) as usize)?;
                    let mut pending: Option<(u32, u32)> = None;
                    let flags = self.flags;
                    for point in (a..=b)
                        .map(|ch| canonical(ch, flags))
                        .filter(|ch| !(a..=b).contains(ch))
                    {
                        if let Some((first, last)) = pending {
                            if point == last + 1 {
                                pending = Some((first, point));
                                continue;
                            }
                            self.add(Op::Range, &[first, last])?;
                        }
                        pending = Some((point, point));
                    }
                    if let Some((first, last)) = pending {
                        self.add(Op::Range, &[first, last])?;
                    }
                }
            }
            ClassItem::Digit(positive) => {
                self.add(Op::Digit, &[u32::from(positive)])?;
            }
            ClassItem::Space(positive) => {
                self.add(Op::Space, &[u32::from(positive)])?;
            }
            ClassItem::Word(positive) => {
                self.add(Op::Word, &[u32::from(positive)])?;
            }
            ClassItem::Property(ref name, positive) => self.property(name, positive)?,
        }
        Ok(())
    }

    fn property(&mut self, name: &[u8], positive: bool) -> Result<(), Failure> {
        let table = self.properties.ok_or_else(|| {
            Refusal::new(
                "regexp.unicode-property",
                "link the Unicode regular expression property tier",
            )
        })?;
        let input = table
            .ranges(name)
            .ok_or_else(|| Failure::Thrown("SyntaxError: unknown Unicode property".into()))?;
        let ignore_case = self.flags & IGNORE_CASE != 0;
        let n = input.len() + 1;
        let capacity = if ignore_case {
            2 * n + fold::range_count()
        } else {
            n
        };
        self.temporary = capacity * 8;
        self.budget.memory(
            (crate::requested(self.rows.len()) * ROW)
                .checked_add(self.temporary)
                .ok_or_else(heap)?,
        )?;
        let mut ranges = Vec::with_capacity(capacity);
        let mut from = 0;
        for (lo, hi) in input {
            self.budget.spend(1)?;
            if positive {
                ranges.push((lo, hi));
            } else if from < lo {
                ranges.push((from, lo - 1));
            }
            from = hi + 1;
        }
        if !positive && from <= 0x10ffff {
            ranges.push((from, 0x10ffff));
        }
        if ignore_case {
            for i in 0..ranges.len() {
                let (lo, hi) = ranges[i];
                for interval in fold::extra_ranges(lo, hi) {
                    self.budget.spend(1)?;
                    ranges.push(interval);
                }
            }
            let count = ranges.len();
            self.budget
                .spend(count * (count.max(1).ilog2() as usize + 1))?;
            ranges.sort_unstable();
        }
        let header = self.add(Op::Property, &[0])?;
        let mut pending = None::<(u32, u32)>;
        for (lo, hi) in ranges {
            self.budget.spend(1)?;
            if let Some((first, last)) = pending {
                if lo <= last + 1 {
                    pending = Some((first, last.max(hi)));
                    continue;
                }
                self.add(Op::Range, &[first, last])?;
            }
            pending = Some((lo, hi));
        }
        if let Some((lo, hi)) = pending {
            self.add(Op::Range, &[lo, hi])?;
        }
        self.temporary = 0;
        self.rows[header][1] = self.pc();
        Ok(())
    }
}
