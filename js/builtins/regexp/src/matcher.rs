use crate::pattern::{decode_pair, DOT_ALL, IGNORE_CASE, MULTILINE, STICKY, UNICODE};
use crate::program::{canonical, Op, Program, MODIFIERS};
use exact_js_vm_api::{Failure, LimitKind};
use std::ops::Range;

pub trait Budget {
    fn unit(&self, index: usize) -> Option<u16>;
    fn spend(&mut self, n: usize) -> Result<(), Failure>;
    fn memory(&mut self, bytes: usize) -> Result<(), Failure>;
}

const UNSET: u32 = u32::MAX;
const FRAME_BYTES: usize = 64;

fn invalid() -> Failure {
    Failure::Thrown("TypeError: invalid regular expression program".into())
}

fn heap() -> Failure {
    Failure::Limit(LimitKind::Heap)
}

struct State {
    pc: u32,
    position: u32,
    backward: bool,
    slots: Vec<u32>,
}

enum Frame {
    Choice(State),
    /// A greedy loop over one character without captures: `state` is where
    /// the loop stopped after `count` characters from `start`, and
    /// backtracking gives one back at a time down to `min`.
    Greedy {
        state: State,
        start: u32,
        count: u32,
        min: u32,
    },
    Assertion {
        old: State,
        after: u32,
        positive: bool,
    },
}

pub struct Match {
    pub whole: Range<usize>,
    slots: Vec<u32>,
    captures: usize,
}

impl Match {
    pub fn captures(&self) -> impl ExactSizeIterator<Item = Option<Range<usize>>> + '_ {
        self.slots[..self.captures * 2].chunks_exact(2).map(|pair| {
            (pair[0] != UNSET && pair[1] != UNSET).then_some(pair[0] as usize..pair[1] as usize)
        })
    }
}

struct Matcher<'p, 'b> {
    flags: u8,
    input_len: usize,
    program: Program<'p>,
    budget: &'b mut dyn Budget,
    stack: Vec<Frame>,
    state: State,
}

pub fn find(
    code: &[u8],
    flags: u8,
    input_len: usize,
    start: usize,
    budget: &mut dyn Budget,
) -> Result<Option<Match>, Failure> {
    let program = Program::read(code).ok_or_else(invalid)?;
    let slots = (program.captures as usize)
        .checked_add(program.repeats as usize)
        .and_then(|n| n.checked_mul(2))
        .ok_or_else(heap)?;
    let end = u32::try_from(input_len).map_err(|_| heap())?;
    let Ok(mut start) = u32::try_from(start) else {
        return Ok(None);
    };
    if start > end {
        return Ok(None);
    }
    let requested = start;
    if flags & UNICODE != 0 && start > 0 {
        if let Some((high, low)) = budget
            .unit(start as usize - 1)
            .zip(budget.unit(start as usize))
        {
            if decode_pair(high, low).is_some() {
                start -= 1;
            }
        }
    }
    budget.memory(slots.checked_mul(4).ok_or_else(heap)?)?;
    budget.spend(slots)?;
    let state = State {
        pc: 0,
        position: start,
        backward: false,
        slots: vec![UNSET; slots],
    };
    let mut matcher = Matcher {
        program,
        flags,
        input_len,
        budget,
        stack: Vec::new(),
        state,
    };
    loop {
        matcher.budget.spend(1)?;
        if matcher.run()? {
            drop(matcher.stack);
            matcher
                .budget
                .memory(slots.checked_mul(4).ok_or_else(heap)?)?;
            // In Unicode mode an index inside a surrogate pair is matched
            // from the pair's start and reported from the index (ECMA-262
            // RegExpBuiltinExec: the input index, then the match's start).
            return Ok(Some(Match {
                whole: requested.max(start) as usize..matcher.state.position as usize,
                slots: matcher.state.slots,
                captures: matcher.program.captures as usize,
            }));
        }
        if start == end || flags & STICKY != 0 {
            drop((matcher.stack, matcher.state.slots));
            matcher.budget.memory(0)?;
            return Ok(None);
        }
        start = matcher
            .point(start, false)
            .map_or(start + 1, |(_, next)| next);
        matcher.state.pc = 0;
        matcher.state.position = start;
        matcher.state.backward = false;
        matcher.budget.spend(slots)?;
        matcher.state.slots.fill(UNSET);
    }
}

impl Matcher<'_, '_> {
    fn fork(&mut self, pc: u32, make: impl FnOnce(State) -> Frame) -> Result<(), Failure> {
        let len = self.stack.len();
        let old = crate::requested(len);
        let capacity = crate::requested(len + 1);
        let words = self.state.slots.len();
        let charge = capacity
            .checked_mul(FRAME_BYTES)
            .and_then(|bytes| {
                (len + 2)
                    .checked_mul(words)?
                    .checked_mul(4)?
                    .checked_add(bytes)
            })
            .ok_or_else(heap)?;
        self.budget.memory(charge)?;
        self.budget.spend(words + 1)?;
        if capacity > old {
            let old = old.checked_mul(FRAME_BYTES).ok_or_else(heap)?;
            self.budget
                .memory(charge.checked_add(old).ok_or_else(heap)?)?;
            self.stack
                .try_reserve_exact(capacity - len)
                .map_err(|_| heap())?;
            self.budget.memory(charge)?;
        }
        self.stack.push(make(State {
            pc,
            position: self.state.position,
            backward: self.state.backward,
            slots: self.state.slots.clone(),
        }));
        Ok(())
    }

    fn pop(&mut self) -> Result<Option<Frame>, Failure> {
        if self.stack.is_empty() {
            return Ok(None);
        }
        self.budget.spend(1)?;
        Ok(self.stack.pop())
    }

    fn backtrack(&mut self) -> Result<bool, Failure> {
        loop {
            let greedy = |frame: &mut Frame| matches!(frame, Frame::Greedy { .. });
            if let Some(Frame::Greedy {
                mut state,
                start,
                count,
                min,
            }) = self.stack.pop_if(greedy)
            {
                // Give back one character; the loop keeps one frame.
                self.budget.spend(state.slots.len() + 1)?;
                let count = count - 1;
                state.position = match count {
                    0 => start,
                    _ => {
                        self.point(state.position, !state.backward)
                            .ok_or_else(invalid)?
                            .1
                    }
                };
                self.state = State {
                    slots: state.slots.clone(),
                    ..state
                };
                if count > min {
                    self.stack.push(Frame::Greedy {
                        state,
                        start,
                        count,
                        min,
                    });
                }
                return Ok(true);
            }
            let Some(frame) = self.pop()? else {
                return Ok(false);
            };
            match frame {
                Frame::Choice(state) => {
                    self.state = state;
                    return Ok(true);
                }
                Frame::Assertion {
                    old,
                    after,
                    positive: false,
                } => {
                    self.state = old;
                    self.state.pc = after;
                    return Ok(true);
                }
                Frame::Assertion { .. } | Frame::Greedy { .. } => {}
            }
        }
    }

    /// The flags a program row runs under.
    fn row_flags(&self, modified: u32) -> u8 {
        if modified & MODIFIERS != 0 {
            modified as u8
        } else {
            self.flags
        }
    }

    /// Whether the one-character atom matches at the current position, and
    /// the position after it; a class's items follow the current `pc`.
    fn atom(&mut self, op: Op, a: u32, b: u32, flags: u8) -> Result<Option<u32>, Failure> {
        let Some((ch, next)) = self.point(self.state.position, self.state.backward) else {
            return Ok(None);
        };
        let matches = match op {
            Op::Char => canonical(ch, flags) == a,
            Op::Any => flags & DOT_ALL != 0 || !line(ch),
            Op::Class => self.class(ch, a, flags)? != (b != 0),
            _ => return Err(invalid()),
        };
        Ok(matches.then_some(next))
    }

    /// A greedy loop over one character without captures: consume as many
    /// as allowed, then keep one frame that gives them back one at a time.
    fn greedy(&mut self, min: u32, max: u32, end: u32) -> Result<bool, Failure> {
        let (op, [a, b, .., modified]) = self
            .program
            .instruction(self.state.pc)
            .ok_or_else(invalid)?;
        let flags = self.row_flags(modified);
        self.state.pc += 1;
        let start = self.state.position;
        let mut count = 0;
        while count < max {
            self.budget.spend(1)?;
            let Some(next) = self.atom(op, a, b, flags)? else {
                break;
            };
            self.state.position = next;
            count += 1;
        }
        self.state.pc = end;
        if count < min {
            return Ok(false);
        }
        if count > min {
            self.fork(end, |state| Frame::Greedy {
                state,
                start,
                count,
                min,
            })?;
        }
        Ok(true)
    }

    fn close_assertion(&mut self) -> Result<bool, Failure> {
        while let Some(frame) = self.pop()? {
            if let Frame::Assertion {
                old,
                after,
                positive,
            } = frame
            {
                if positive {
                    self.state.pc = after;
                    self.state.position = old.position;
                    self.state.backward = old.backward;
                }
                return Ok(positive);
            }
        }
        Err(invalid())
    }

    fn slots(&mut self, offset: u32) -> Result<&mut [u32], Failure> {
        self.state
            .slots
            .get_mut(offset as usize..)
            .ok_or_else(invalid)
    }

    fn counter(&mut self, index: u32) -> Result<&mut [u32; 2], Failure> {
        let offset = self
            .program
            .captures
            .checked_add(index)
            .and_then(|n| n.checked_mul(2))
            .ok_or_else(invalid)?;
        self.slots(offset)?
            .get_mut(..2)
            .and_then(|s| s.try_into().ok())
            .ok_or_else(invalid)
    }

    fn point(&self, at: u32, backward: bool) -> Option<(u32, u32)> {
        let first_index = if backward { at.checked_sub(1)? } else { at };
        let first = self.budget.unit(first_index as usize)?;
        let next = if backward { at - 1 } else { at + 1 };
        if self.flags & UNICODE != 0 {
            let other_index = if backward {
                first_index.checked_sub(1)
            } else {
                Some(first_index + 1)
            };
            if let Some(second) = other_index.and_then(|i| self.budget.unit(i as usize)) {
                let pair = if backward {
                    decode_pair(second, first)
                } else {
                    decode_pair(first, second)
                };
                if let Some(pair) = pair {
                    return Some((pair, if backward { at - 2 } else { at + 2 }));
                }
            }
        }
        Some((first.into(), next))
    }

    fn run(&mut self) -> Result<bool, Failure> {
        loop {
            self.budget.spend(1)?;
            let (op, [a, b, c, d, e, modified]) = self
                .program
                .instruction(self.state.pc)
                .ok_or_else(invalid)?;
            let flags = self.row_flags(modified);
            let position = self.state.position;
            let index = position as usize;
            self.state.pc += 1;
            let forward = || self.point(position, false).map(|(ch, _)| ch);
            let prev = || self.point(position, true).map(|(ch, _)| ch);

            use Op::*;
            let passed = match op {
                Accept => return Ok(true),
                Char | Any | Class => {
                    let next = self.atom(op, a, b, flags)?;
                    if op == Class {
                        self.state.pc = a;
                    }
                    next.map(|at| self.state.position = at).is_some()
                }
                Start => index == 0 || flags & MULTILINE != 0 && prev().is_some_and(line),
                End => {
                    index == self.input_len || flags & MULTILINE != 0 && forward().is_some_and(line)
                }
                Boundary => {
                    (forward().is_some_and(|ch| word(ch, flags))
                        != prev().is_some_and(|ch| word(ch, flags)))
                        == (a != 0)
                }
                Backref => self.backref(a, flags)?,
                NamedBackref => self.named_backref(a, flags)?,
                Save => {
                    *self.slots(a)?.first_mut().ok_or_else(invalid)? = position;
                    true
                }
                Clear => {
                    let count = b.checked_sub(a).ok_or_else(invalid)? as usize;
                    self.budget.spend(count)?;
                    self.slots(a)?
                        .get_mut(..count)
                        .ok_or_else(invalid)?
                        .fill(UNSET);
                    true
                }
                Jump => {
                    self.state.pc = a;
                    true
                }
                Split => {
                    self.fork(a, Frame::Choice)?;
                    true
                }
                Look => {
                    self.fork(self.state.pc, |old| Frame::Assertion {
                        old,
                        after: a,
                        positive: b != 0,
                    })?;
                    self.state.backward = c != 0;
                    true
                }
                LookEnd => self.close_assertion()?,
                InitRepeat => {
                    *self.counter(a)? = [0, position];
                    true
                }
                Repeat => {
                    let [count, _] = *self.counter(a)?;
                    if count == c {
                        self.state.pc = d;
                    } else if count >= b && e == 0 {
                        self.fork(self.state.pc, Frame::Choice)?;
                        self.state.pc = d;
                    } else if count >= b {
                        self.fork(d, Frame::Choice)?;
                    }
                    true
                }
                RepeatEnd => {
                    let [count, before] = self.counter(a)?;
                    if *count >= b && *before == position {
                        false
                    } else {
                        *count = count.checked_add(1).ok_or_else(invalid)?;
                        *before = position;
                        self.state.pc = c;
                        true
                    }
                }
                GreedyAtom => self.greedy(a, b, c)?,
                Range | Digit | Space | Word | RefSlot | Property => return Err(invalid()),
            };
            if !passed && !self.backtrack()? {
                return Ok(false);
            }
        }
    }

    fn class(&mut self, ch: u32, end: u32, flags: u8) -> Result<bool, Failure> {
        let canonical = canonical(ch, flags);
        let mut at = self.state.pc;
        while at < end {
            self.budget.spend(1)?;
            let (op, [a, b, ..]) = self.program.instruction(at).ok_or_else(invalid)?;
            at += 1;
            if op == Op::Property {
                if a < at || a > end {
                    return Err(invalid());
                }
                if self.property_contains(at, a, canonical)? {
                    return Ok(true);
                }
                at = a;
                continue;
            }
            let matches = match op {
                Op::Range => (a..=b).contains(&canonical),
                Op::Digit => matches!(ch, 48..=57) == (a != 0),
                Op::Space => space(ch) == (a != 0),
                Op::Word => word(ch, flags) == (a != 0),
                _ => return Err(invalid()),
            };
            if matches {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn property_contains(&mut self, mut lo: u32, mut hi: u32, ch: u32) -> Result<bool, Failure> {
        while lo < hi {
            self.budget.spend(1)?;
            let mid = lo + (hi - lo) / 2;
            let (Op::Range, [first, last, ..]) =
                self.program.instruction(mid).ok_or_else(invalid)?
            else {
                return Err(invalid());
            };
            if ch < first {
                hi = mid;
            } else if ch > last {
                lo = mid + 1;
            } else {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn capture(&self, slot: u32) -> Result<Option<(u32, u32)>, Failure> {
        let &[start, end] = self
            .state
            .slots
            .get(slot as usize..)
            .and_then(|s| s.first_chunk::<2>())
            .ok_or_else(invalid)?;
        Ok((start != UNSET && end != UNSET).then_some((start, end)))
    }

    fn named_backref(&mut self, end: u32, flags: u8) -> Result<bool, Failure> {
        let body = self.state.pc;
        self.state.pc = end;
        for i in body..end {
            self.budget.spend(1)?;
            let (Op::RefSlot, [slot, ..]) = self.program.instruction(i).ok_or_else(invalid)? else {
                return Err(invalid());
            };
            if self.capture(slot)?.is_some() {
                return self.backref(slot, flags);
            }
        }
        Ok(true)
    }

    fn backref(&mut self, slot: u32, flags: u8) -> Result<bool, Failure> {
        let Some((start, end)) = self.capture(slot)? else {
            return Ok(true);
        };
        let backward = self.state.backward;
        let (mut from, stop) = if backward { (end, start) } else { (start, end) };
        let mut to = self.state.position;
        while from != stop {
            self.budget.spend(1)?;
            let (x, next_from) = self.point(from, backward).ok_or_else(invalid)?;
            let Some((y, next_to)) = self.point(to, backward) else {
                return Ok(false);
            };
            if canonical(x, flags) != canonical(y, flags) {
                return Ok(false);
            }
            from = next_from;
            to = next_to;
        }
        self.state.position = to;
        Ok(true)
    }
}

pub(crate) fn line(ch: u32) -> bool {
    matches!(ch, 10 | 13 | 0x2028 | 0x2029)
}
fn word(ch: u32, flags: u8) -> bool {
    let ascii_word = |ch| matches!(ch, 48..=57 | 65..=90 | 95 | 97..=122);
    ascii_word(ch)
        || flags & (UNICODE | IGNORE_CASE) == UNICODE | IGNORE_CASE
            && ascii_word(canonical(ch, flags))
}
fn space(ch: u32) -> bool {
    matches!(ch, 9..=13 | 32 | 0xa0 | 0x1680 | 0x2000..=0x200a | 0x2028 | 0x2029 | 0x202f | 0x205f | 0x3000 | 0xfeff)
}

#[cfg(test)]
#[path = "matcher_tests.rs"]
mod tests;
