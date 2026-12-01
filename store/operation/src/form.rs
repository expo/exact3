mod wire;

use crate::Stack;
use alloc::string::String;
use alloc::vec::Vec;
use core::{fmt, mem::size_of, ops::Range};
use wire::{Reader, Writer};

include!(concat!(env!("OUT_DIR"), "/operation.rs"));

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub at: Option<u16>,
    pub kind: Kind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Limit {
    Params,
    Instructions,
    Stack,
    Slots,
    Reads,
    Sets,
    Fields,
    LiteralBytes,
    KeyArity,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Magic,
    Digest,
    Header,
    Encoding,
    TrailingBytes,
    Limit {
        what: Limit,
        found: usize,
        bound: usize,
    },
    Param,
    Code,
    UnboundSlot,
    Collection,
    Arity,
    EmptySet,
    FieldOrder,
    SlotOrder,
    ReadAfterSet,
    StackUnderflow,
    StackNotEmpty,
    Operand {
        expected: Type,
        found: Type,
    },
}

impl Kind {
    fn at(self, index: u16) -> Refusal {
        Refusal {
            at: Some(index),
            kind: self,
        }
    }

    fn header(self) -> Refusal {
        Refusal {
            at: None,
            kind: self,
        }
    }
}

fn limit(what: Limit, found: usize, bound: usize) -> Result<(), Kind> {
    if found > bound {
        return Err(Kind::Limit { what, found, bound });
    }
    Ok(())
}

pub struct Builder {
    output: Writer,
    count_at: usize,
    count: u16,
    header: Result<(), Refusal>,
}

impl Builder {
    pub fn new(params: &[Type], codes: u8) -> Self {
        let mut output = Writer(Vec::new());
        let header = limit(Limit::Params, params.len(), MAX_PARAMS).map_err(Kind::header);
        let count_at = if header.is_ok() {
            write_header(params, codes, &mut output)
        } else {
            0
        };
        Self {
            output,
            count_at,
            count: 0,
            header,
        }
    }

    pub fn push(&mut self, instruction: Instruction<'_>) -> Result<(), Refusal> {
        self.header?;
        let at = |kind: Kind| kind.at(self.count);
        limit(
            Limit::Instructions,
            usize::from(self.count) + 1,
            MAX_INSTRUCTIONS,
        )
        .map_err(at)?;
        match instruction {
            Instruction::Text(text) => {
                limit(Limit::LiteralBytes, text.len(), MAX_LITERAL_BYTES).map_err(at)?
            }
            Instruction::Set { fields, .. } => {
                limit(Limit::Fields, fields.len(), MAX_FIELDS).map_err(at)?
            }
            _ => {}
        }
        instruction.write(&mut self.output);
        self.count += 1;
        Ok(())
    }

    pub fn finish(mut self) -> Result<Vec<u8>, Refusal> {
        self.header?;
        let count = self.count.to_le_bytes();
        self.output.0[self.count_at..self.count_at + count.len()].copy_from_slice(&count);
        Form::decode(&self.output.0)?;
        Ok(self.output.0)
    }
}

#[derive(Clone, Copy)]
pub struct Fields<'a>(FieldWords<'a>);

#[derive(Clone, Copy)]
enum FieldWords<'a> {
    Native(&'a [u32]),
    Encoded(&'a [u8]),
}

impl<'a> Fields<'a> {
    pub const fn new(numbers: &'a [u32]) -> Self {
        Self(FieldWords::Native(numbers))
    }

    fn encoded(bytes: &'a [u8]) -> Self {
        Self(FieldWords::Encoded(bytes))
    }

    pub fn len(self) -> usize {
        match self.0 {
            FieldWords::Native(numbers) => numbers.len(),
            FieldWords::Encoded(bytes) => bytes.len() / size_of::<u32>(),
        }
    }

    pub fn is_empty(self) -> bool {
        self.len() == 0
    }

    pub fn iter(self) -> impl Iterator<Item = u32> + 'a {
        let (numbers, bytes) = match self.0 {
            FieldWords::Native(numbers) => (numbers, &[][..]),
            FieldWords::Encoded(bytes) => (&[][..], bytes),
        };
        numbers.iter().copied().chain(
            bytes
                .as_chunks::<{ size_of::<u32>() }>()
                .0
                .iter()
                .copied()
                .map(u32::from_le_bytes),
        )
    }
}

impl fmt::Debug for Fields<'_> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_list().entries(self.iter()).finish()
    }
}

impl PartialEq for Fields<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.iter().eq(other.iter())
    }
}

impl Eq for Fields<'_> {}

#[derive(Clone, Copy, Debug)]
struct Params {
    types: [Type; MAX_PARAMS],
    count: usize,
}

#[derive(Debug)]
pub struct Form<'a> {
    params: Params,
    codes: u8,
    code: [Instruction<'a>; MAX_INSTRUCTIONS],
    count: usize,
}

impl<'a> Form<'a> {
    pub fn decode(bytes: &'a [u8]) -> Result<Self, Refusal> {
        let mut input = Reader(bytes);
        let (params, codes, count) = read_header(&mut input).map_err(Kind::header)?;
        limit(Limit::Instructions, usize::from(count), MAX_INSTRUCTIONS).map_err(Kind::header)?;
        let mut code = [Instruction::Bytes; MAX_INSTRUCTIONS];
        let mut checker = Checker::new(&params, codes);
        for (index, entry) in code[..usize::from(count)].iter_mut().enumerate() {
            let at = |kind: Kind| kind.at(index as u16);
            *entry = Instruction::read(&mut input).map_err(at)?;
            checker.check(*entry).map_err(at)?;
        }
        checker
            .empty()
            .map_err(|kind| kind.at(count.saturating_sub(1)))?;
        if !input.0.is_empty() {
            return Err(Kind::TrailingBytes.header());
        }
        Ok(Self {
            params,
            codes,
            code,
            count: usize::from(count),
        })
    }

    pub fn params(&self) -> impl Iterator<Item = Type> + '_ {
        self.params.types[..self.params.count].iter().copied()
    }

    pub fn codes(&self) -> u8 {
        self.codes
    }

    pub fn instructions(&self) -> impl Iterator<Item = Instruction<'a>> + '_ {
        self.code[..self.count].iter().copied()
    }
}

/// Owned operation bytes and their validated instructions.
#[derive(Debug)]
pub struct Checked {
    bytes: Vec<u8>,
    params: Params,
    codes: u8,
    code: Vec<Cached>,
    text: String,
}

#[derive(Debug)]
enum Cached {
    Plain(Instruction<'static>),
    Text(Range<usize>),
    Set {
        collection: u16,
        slot: u8,
        fields: Range<usize>,
    },
}

impl Checked {
    pub fn new(bytes: Vec<u8>) -> Result<Self, Refusal> {
        use Instruction::*;
        let form = Form::decode(&bytes)?;
        let mut text = String::new();
        let code = form
            .instructions()
            .map(|instruction| {
                Cached::Plain(match instruction {
                    Param(index) => Param(index),
                    Field { slot, field, ty } => Field { slot, field, ty },
                    Text(value) => {
                        let start = text.len();
                        text.push_str(value);
                        return Cached::Text(start..text.len());
                    }
                    Int(value) => Int(value),
                    Bool(value) => Bool(value),
                    Bytes => Bytes,
                    Compare(value) => Compare(value),
                    And => And,
                    Or => Or,
                    Not => Not,
                    Key {
                        collection,
                        arity,
                        slot,
                        absent,
                    } => Key {
                        collection,
                        arity,
                        slot,
                        absent,
                    },
                    Require { code } => Require { code },
                    Set {
                        collection,
                        slot,
                        fields,
                    } => {
                        let FieldWords::Encoded(words) = fields.0 else {
                            unreachable!("decoded fields borrow operation bytes");
                        };
                        let start = words.as_ptr() as usize - bytes.as_ptr() as usize;
                        return Cached::Set {
                            collection,
                            slot,
                            fields: start..start + words.len(),
                        };
                    }
                })
            })
            .collect();
        Ok(Self {
            params: form.params,
            codes: form.codes,
            code,
            bytes,
            text,
        })
    }

    pub fn form(&self) -> Form<'_> {
        let mut code = [Instruction::Bytes; MAX_INSTRUCTIONS];
        for (dst, cached) in code.iter_mut().zip(&self.code) {
            *dst = match cached {
                Cached::Plain(instruction) => *instruction,
                Cached::Text(range) => Instruction::Text(&self.text[range.clone()]),
                Cached::Set {
                    collection,
                    slot,
                    fields,
                } => Instruction::Set {
                    collection: *collection,
                    slot: *slot,
                    fields: Fields::encoded(&self.bytes[fields.clone()]),
                },
            };
        }
        Form {
            params: self.params,
            codes: self.codes,
            count: self.code.len(),
            code,
        }
    }
}

struct Checker<'a> {
    params: &'a Params,
    codes: u8,
    stack: Stack<Type>,
    slots: [Option<u16>; MAX_SLOTS],
    reads: usize,
    sets: usize,
}

impl<'a> Checker<'a> {
    fn new(params: &'a Params, codes: u8) -> Self {
        Self {
            params,
            codes,
            stack: Stack::new(Type::Bool),
            slots: [None; MAX_SLOTS],
            reads: 0,
            sets: 0,
        }
    }

    fn check(&mut self, instruction: Instruction<'_>) -> Result<(), Kind> {
        use Instruction::*;
        let result = match instruction {
            Param(index) => *self.params.types[..self.params.count]
                .get(usize::from(index))
                .ok_or(Kind::Param)?,
            Text(_) => Type::Text,
            Int(_) => Type::Int,
            Bool(_) => Type::Bool,
            Field { slot, ty, .. } => {
                self.before_sets()?;
                self.binding(slot)?;
                ty
            }
            Bytes => {
                Self::expect(Type::Text, self.stack.one().ok_or(Kind::StackUnderflow)?)?;
                Type::Int
            }
            Compare(comparison) => {
                let (left, right) = self.stack.two().ok_or(Kind::StackUnderflow)?;
                match comparison {
                    self::Compare::Eq | self::Compare::Ne => Self::expect(left, right)?,
                    _ => {
                        Self::expect(Type::Int, left)?;
                        Self::expect(Type::Int, right)?;
                    }
                }
                Type::Bool
            }
            And | Or => {
                let (left, right) = self.stack.two().ok_or(Kind::StackUnderflow)?;
                Self::expect(Type::Bool, left)?;
                Self::expect(Type::Bool, right)?;
                Type::Bool
            }
            Not => {
                Self::expect(Type::Bool, self.stack.one().ok_or(Kind::StackUnderflow)?)?;
                Type::Bool
            }
            Require { code } => {
                self.code(code)?;
                Self::expect(Type::Bool, self.stack.one().ok_or(Kind::StackUnderflow)?)?;
                return self.empty();
            }
            Key {
                collection,
                arity,
                slot,
                absent,
            } => {
                self.before_sets()?;
                self.reads += 1;
                limit(Limit::Reads, self.reads, MAX_READS)?;
                let slot = Self::slot(slot)?;
                if slot + 1 != self.reads {
                    return Err(Kind::SlotOrder);
                }
                self.code(absent)?;
                let arity = usize::from(arity);
                if arity == 0 {
                    return Err(Kind::Arity);
                }
                limit(Limit::KeyArity, arity, MAX_KEY_ARITY)?;
                self.stack.take(arity).ok_or(Kind::StackUnderflow)?;
                self.slots[slot] = Some(collection);
                return self.empty();
            }
            Set {
                collection,
                slot,
                fields,
            } => {
                self.sets += 1;
                limit(Limit::Sets, self.sets, MAX_SETS)?;
                if self.binding(slot)? != collection {
                    return Err(Kind::Collection);
                }
                if fields.is_empty() {
                    return Err(Kind::EmptySet);
                }
                let mut previous = None;
                for field in fields.iter() {
                    if previous.is_some_and(|last| last >= field) {
                        return Err(Kind::FieldOrder);
                    }
                    previous = Some(field);
                }
                self.stack.take(fields.len()).ok_or(Kind::StackUnderflow)?;
                return self.empty();
            }
        };
        let found = self.stack.len() + 1;
        self.stack.push(result).ok_or(Kind::Limit {
            what: Limit::Stack,
            found,
            bound: MAX_STACK,
        })
    }

    fn before_sets(&self) -> Result<(), Kind> {
        if self.sets != 0 {
            return Err(Kind::ReadAfterSet);
        }
        Ok(())
    }

    fn expect(expected: Type, found: Type) -> Result<(), Kind> {
        if expected != found {
            return Err(Kind::Operand { expected, found });
        }
        Ok(())
    }

    fn code(&self, code: u8) -> Result<(), Kind> {
        if code >= self.codes {
            return Err(Kind::Code);
        }
        Ok(())
    }

    fn empty(&self) -> Result<(), Kind> {
        if self.stack.len() != 0 {
            return Err(Kind::StackNotEmpty);
        }
        Ok(())
    }

    fn slot(slot: u8) -> Result<usize, Kind> {
        let index = usize::from(slot);
        limit(Limit::Slots, index + 1, MAX_SLOTS)?;
        Ok(index)
    }

    fn binding(&self, slot: u8) -> Result<u16, Kind> {
        self.slots[Self::slot(slot)?].ok_or(Kind::UnboundSlot)
    }
}

#[cfg(test)]
#[path = "../tests/checks/fault.rs"]
mod tests;
