//! Carried columns: a property a node holds only while its plan sets it (LLP 1190 C4).
//!
//! A column is a property ordinal of the kernel schema and a value of the property's
//! kind. A node's set is one immutable allocation ordered by ordinal, shared by every
//! reader that holds the node; a write builds the next set from the last, and a set
//! that loses its last column is no set. Everything here is reached through a [`Link`],
//! which a product names only when its plan sets such a property: a plan that sets none
//! links none of this module.
use super::{Operand, Text};
use crate::CoreFault;
use alloc::{rc::Rc, string::String, vec::Vec};

/// The kernel schema's property kinds, in its order.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Kind {
    Str,
    Bool,
    Int,
    Float,
}

/// One column's value. A float is its bits, so that a set compares exactly.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Value {
    Str(Text),
    Bool(bool),
    Int(i64),
    Float(u64),
}

/// One node's columns behind an erased pointer: what a product without the link holds
/// of a set is a pointer it never follows.
pub trait Set {
    /// Each column's ordinal and value, in ordinal order.
    fn rows(&self) -> &[(u16, Value)];
    fn get(&self, column: u16) -> Option<&Value>;
    fn same(&self, other: &dyn Set) -> bool;
    /// The bytes [`Set::encode`] appends.
    fn bytes(&self) -> usize;
    /// The count, then each column's ordinal, kind and value, little-endian.
    fn encode(&self, bytes: &mut Vec<u8>);
}

struct Rows(Vec<(u16, Value)>);

impl Set for Rows {
    fn rows(&self) -> &[(u16, Value)] {
        &self.0
    }
    fn get(&self, column: u16) -> Option<&Value> {
        let at = self.0.binary_search_by_key(&column, |row| row.0).ok()?;
        Some(&self.0[at].1)
    }
    fn same(&self, other: &dyn Set) -> bool {
        self.0 == other.rows()
    }
    fn bytes(&self) -> usize {
        let value = |v: &Value| match v {
            Value::Str(s) => 4 + s.len(),
            Value::Bool(_) => 1,
            Value::Int(_) | Value::Float(_) => 8,
        };
        2 + self.0.iter().map(|(_, v)| 3 + value(v)).sum::<usize>()
    }
    fn encode(&self, bytes: &mut Vec<u8>) {
        bytes.extend((self.0.len() as u16).to_le_bytes());
        for (column, value) in &self.0 {
            bytes.extend(column.to_le_bytes());
            match value {
                Value::Str(s) => {
                    bytes.push(Kind::Str as u8);
                    bytes.extend((s.len() as u32).to_le_bytes());
                    s.0.read(|s| bytes.extend_from_slice(s.as_bytes()));
                }
                Value::Bool(b) => bytes.extend([Kind::Bool as u8, u8::from(*b)]),
                Value::Int(n) => {
                    bytes.push(Kind::Int as u8);
                    bytes.extend(n.to_le_bytes());
                }
                Value::Float(bits) => {
                    bytes.push(Kind::Float as u8);
                    bytes.extend(bits.to_le_bytes());
                }
            }
        }
    }
}

/// A session's shared text for a string column.
pub type Intern<'a> = &'a mut dyn FnMut(&str) -> Result<Text, CoreFault>;

/// One staged write of a column, erased in the write that holds it: the link that wrote
/// it, the column, its value or none, and its journal line where it is cleared because
/// its value was of another kind. A write is no larger than it is without the columns,
/// and a product without them holds none of a staged write's code.
pub(crate) struct Staged {
    pub(crate) link: &'static Link,
    pub(crate) column: u16,
    pub(crate) value: Option<Value>,
    pub(crate) refused: bool,
}
struct Carried(Rc<dyn Set>);
impl core::fmt::Debug for Carried {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_list().entries(self.0.rows()).finish()
    }
}
impl super::properties::Part for Carried {
    fn bit(&self) -> u8 {
        2
    }
    fn bytes(&self) -> usize {
        self.0.bytes()
    }
    fn encode(&self, bytes: &mut Vec<u8>) {
        self.0.encode(bytes);
    }
    fn same(&self, other: &dyn super::properties::Part) -> bool {
        (other as &dyn core::any::Any)
            .downcast_ref::<Self>()
            .is_some_and(|rhs| Rc::ptr_eq(&self.0, &rhs.0) || self.0.same(&*rhs.0))
    }
}
pub(super) fn held(record: &super::properties::Retained) -> Option<Rc<dyn Set>> {
    record.part::<Carried>().map(|c| c.0.clone())
}
impl super::properties::Change for Staged {
    fn apply(&self, record: &mut super::properties::Retained) -> Result<(), CoreFault> {
        let mut set = held(record);
        (self.link.write)(&mut set, self.column, self.value.as_ref())?;
        record.replace(2, set.map(|s| Rc::new(Carried(s)) as _))
    }
    fn refused(&self) -> Option<String> {
        self.refused.then(|| (self.link.line)(self.column))
    }
    fn column(&self) -> Option<(u16, Option<&Value>)> {
        Some((self.column, self.value.as_ref()))
    }
}

/// The entries a product with a carried column runs. A session holds no link: each write
/// of a column names it. A committed section retains only its immutable set.
#[derive(Clone, Copy)]
pub struct Link {
    /// The value a column of `kind` holds for an evaluated operand, by the current
    /// engine's rule for a property of that kind; any other operand is a type mismatch,
    /// which unsets the column as the current engine unsets the property.
    pub value: fn(&Link, Kind, Operand<'_>, Intern<'_>) -> Result<Value, CoreFault>,
    /// The node's next set, in place: `column` set to the value, or cleared.
    pub write: Write,
    /// A number as a string property shows it.
    pub number: fn(f64, &mut String),
    /// The journal line for a column given a value of another kind, which the plan's
    /// link words with the property's name.
    pub line: fn(u16) -> String,
    /// That line for each column an open turn's writes cleared for such a value.
    pub lines: fn(&crate::Turn<'_>, &mut Vec<String>),
}
pub type Write = fn(&mut Option<Rc<dyn Set>>, u16, Option<&Value>) -> Result<(), CoreFault>;

/// The link, with the formatter of a number bound to a string property.
pub const fn link(number: fn(f64, &mut String)) -> Link {
    Link {
        value,
        write,
        number,
        line: |_| String::new(),
        lines: |turn, lines| turn.unset_lines(lines),
    }
}

fn value(
    link: &Link,
    kind: Kind,
    operand: Operand<'_>,
    intern: Intern<'_>,
) -> Result<Value, CoreFault> {
    Ok(match (kind, operand) {
        (Kind::Str, Operand::Text(s)) => Value::Str(intern(s)?),
        (Kind::Str, Operand::Number(n)) => {
            let mut text = String::new();
            (link.number)(n, &mut text);
            Value::Str(intern(&text)?)
        }
        (Kind::Bool, Operand::Bool(b)) => Value::Bool(b),
        // An integer the property's 64 bits hold exactly.
        (Kind::Int, Operand::Number(n))
            if n.is_finite()
                && n == (n as i64) as f64
                && n >= i64::MIN as f64
                && n < -(i64::MIN as f64) =>
        {
            Value::Int(n as i64)
        }
        (Kind::Float, Operand::Number(n)) => Value::Float(crate::vm::action::held_bits(n)),
        _ => return Err(CoreFault::TypeMismatch),
    })
}

fn write(
    held: &mut Option<Rc<dyn Set>>,
    column: u16,
    value: Option<&Value>,
) -> Result<(), CoreFault> {
    let old = held.as_ref().map_or(&[][..], |set| set.rows());
    let at = old.binary_search_by_key(&column, |row| row.0);
    let unchanged = match (at, value) {
        (Ok(i), Some(v)) => old[i].1 == *v,
        (Err(_), None) => true,
        _ => false,
    };
    if unchanged {
        return Ok(());
    }
    let mut rows = Vec::new();
    rows.try_reserve_exact(old.len() + 1)?;
    rows.extend_from_slice(old);
    match (at, value) {
        (Ok(i), Some(v)) => rows[i].1 = v.clone(),
        (Ok(i), None) => drop(rows.remove(i)),
        (Err(i), Some(v)) => rows.insert(i, (column, v.clone())),
        (Err(_), None) => {}
    }
    *held = (!rows.is_empty()).then(|| Rc::new(Rows(rows)) as Rc<dyn Set>);
    Ok(())
}
