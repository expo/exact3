//! Optional sections of a pooled field record in their wire order. A section
//! supplies its own equality and encoder, selected when its first value is set.
use super::{Change, CoreFault, Fields};
use alloc::{boxed::Box, rc::Rc, string::String, vec::Vec};
use core::{any::Any, fmt};

pub(crate) trait Part: Any + fmt::Debug {
    fn bit(&self) -> u8;
    fn same(&self, other: &dyn Part) -> bool;
    fn bytes(&self) -> usize;
    fn encode(&self, bytes: &mut Vec<u8>);
}
impl PartialEq for dyn Part {
    fn eq(&self, other: &Self) -> bool {
        self.same(other)
    }
}
impl Eq for dyn Part {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Retained {
    Plain(Fields),
    Extended(Box<(Fields, Vec<Rc<dyn Part>>)>),
}

const _: () = assert!(size_of::<Retained>() == size_of::<Fields>());

impl Default for Retained {
    fn default() -> Self {
        Self::Plain(Fields::default())
    }
}
impl core::ops::Deref for Retained {
    type Target = Fields;
    fn deref(&self) -> &Fields {
        match self {
            Self::Plain(f) => f,
            Self::Extended(row) => &row.0,
        }
    }
}
impl core::ops::DerefMut for Retained {
    fn deref_mut(&mut self) -> &mut Fields {
        match self {
            Self::Plain(f) => f,
            Self::Extended(row) => &mut row.0,
        }
    }
}
impl Retained {
    pub(super) fn parts(&self) -> &[Rc<dyn Part>] {
        match self {
            Self::Plain(_) => &[],
            Self::Extended(row) => &row.1,
        }
    }
    pub(crate) fn part<T: Part>(&self) -> Option<&T> {
        self.parts()
            .iter()
            .find_map(|p| (&**p as &dyn Any).downcast_ref())
    }
    pub(crate) fn replace(
        &mut self,
        bit: u8,
        value: Option<Rc<dyn Part>>,
    ) -> Result<(), CoreFault> {
        if let Self::Plain(fields) = self {
            let Some(value) = value else { return Ok(()) };
            let mut parts = Vec::new();
            parts.try_reserve_exact(1)?;
            parts.push(value);
            *self = Self::Extended(Box::new((core::mem::take(fields), parts)));
        } else if let Self::Extended(row) = self {
            match (row.1.binary_search_by_key(&bit, |p| p.bit()), value) {
                (Ok(i), Some(v)) => row.1[i] = v,
                (Err(i), Some(v)) => {
                    row.1.try_reserve_exact(1)?;
                    row.1.insert(i, v);
                }
                (Ok(i), None) => {
                    row.1.remove(i);
                    if row.1.is_empty() {
                        *self = Self::Plain(core::mem::take(&mut row.0));
                    }
                }
                (Err(_), None) => {}
            }
        }
        Ok(())
    }
    pub(super) fn choice(&self, field: u16) -> Option<u32> {
        let rows = &self.part::<Choices>()?.0;
        rows.binary_search_by_key(&field, |p| p.0)
            .ok()
            .map(|i| rows[i].1)
    }
    pub(super) fn choice_pair(&self, field: u16) -> Option<[u32; 2]> {
        let rows = &self.part::<ChoicePairs>()?.0;
        rows.binary_search_by_key(&field, |p| p.0)
            .ok()
            .map(|i| rows[i].1)
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Choices(Vec<(u16, u32)>);

impl Part for Choices {
    fn bit(&self) -> u8 {
        1
    }
    fn same(&self, other: &dyn Part) -> bool {
        (other as &dyn Any).downcast_ref() == Some(self)
    }
    fn bytes(&self) -> usize {
        4 + 6 * self.0.len()
    }
    fn encode(&self, bytes: &mut Vec<u8>) {
        bytes.extend((self.0.len() as u32).to_le_bytes());
        for &(field, choice) in &self.0 {
            bytes.extend(field.to_le_bytes());
            bytes.extend(choice.to_le_bytes());
        }
    }
}

pub(crate) struct Choice(pub u16, pub u32);
impl Change for Choice {
    fn apply(&self, record: &mut Retained) -> Result<(), CoreFault> {
        let old = record.part::<Choices>().map_or(&[][..], |v| &v.0);
        let at = old.binary_search_by_key(&self.0, |p| p.0);
        if at.is_ok_and(|i| old[i].1 == self.1) {
            return Ok(());
        }
        let mut rows = Vec::new();
        rows.try_reserve_exact(old.len() + usize::from(at.is_err()))?;
        rows.extend_from_slice(old);
        match at {
            Ok(i) => rows[i].1 = self.1,
            Err(i) => rows.insert(i, (self.0, self.1)),
        }
        record.replace(1, Some(Rc::new(Choices(rows))))
    }
    fn apply_changed(&self, record: &mut Retained) -> Result<bool, CoreFault> {
        let old = record.part::<Choices>().map_or(&[][..], |v| &v.0);
        let at = old.binary_search_by_key(&self.0, |p| p.0);
        if at.is_ok_and(|i| old[i].1 == self.1) {
            return Ok(false);
        }
        self.apply(record)?;
        Ok(true)
    }
    fn refused(&self) -> Option<String> {
        None
    }
}

pub(crate) struct ClearChoice(pub u16);
impl Change for ClearChoice {
    fn apply(&self, record: &mut Retained) -> Result<(), CoreFault> {
        let old = record.part::<Choices>().map_or(&[][..], |v| &v.0);
        let Ok(i) = old.binary_search_by_key(&self.0, |p| p.0) else {
            return Ok(());
        };
        if old.len() == 1 {
            return record.replace(1, None);
        }
        let mut rows = Vec::new();
        rows.try_reserve_exact(old.len() - 1)?;
        rows.extend_from_slice(&old[..i]);
        rows.extend_from_slice(&old[i + 1..]);
        record.replace(1, Some(Rc::new(Choices(rows))))
    }
    fn apply_changed(&self, record: &mut Retained) -> Result<bool, CoreFault> {
        let old = record.part::<Choices>().map_or(&[][..], |v| &v.0);
        if old.binary_search_by_key(&self.0, |p| p.0).is_err() {
            return Ok(false);
        }
        self.apply(record)?;
        Ok(true)
    }
    fn refused(&self) -> Option<String> {
        None
    }
}

#[derive(Debug, PartialEq, Eq)]
struct ChoicePairs(Vec<(u16, [u32; 2])>);

impl Part for ChoicePairs {
    fn bit(&self) -> u8 {
        3
    }
    fn same(&self, other: &dyn Part) -> bool {
        (other as &dyn Any).downcast_ref() == Some(self)
    }
    fn bytes(&self) -> usize {
        4 + 10 * self.0.len()
    }
    fn encode(&self, bytes: &mut Vec<u8>) {
        bytes.extend((self.0.len() as u32).to_le_bytes());
        for &(field, pair) in &self.0 {
            bytes.extend(field.to_le_bytes());
            bytes.extend(pair[0].to_le_bytes());
            bytes.extend(pair[1].to_le_bytes());
        }
    }
}

pub(crate) struct ChoicePair(pub u16, pub [u32; 2]);
impl Change for ChoicePair {
    fn apply(&self, record: &mut Retained) -> Result<(), CoreFault> {
        let old = record.part::<ChoicePairs>().map_or(&[][..], |v| &v.0);
        let at = old.binary_search_by_key(&self.0, |p| p.0);
        if at.is_ok_and(|i| old[i].1 == self.1) {
            return Ok(());
        }
        let mut rows = Vec::new();
        rows.try_reserve_exact(old.len() + usize::from(at.is_err()))?;
        rows.extend_from_slice(old);
        match at {
            Ok(i) => rows[i].1 = self.1,
            Err(i) => rows.insert(i, (self.0, self.1)),
        }
        record.replace(3, Some(Rc::new(ChoicePairs(rows))))
    }
    fn apply_changed(&self, record: &mut Retained) -> Result<bool, CoreFault> {
        let old = record.part::<ChoicePairs>().map_or(&[][..], |v| &v.0);
        let at = old.binary_search_by_key(&self.0, |p| p.0);
        if at.is_ok_and(|i| old[i].1 == self.1) {
            return Ok(false);
        }
        self.apply(record)?;
        Ok(true)
    }
    fn refused(&self) -> Option<String> {
        None
    }
}

pub(crate) struct ClearChoicePair(pub u16);
impl Change for ClearChoicePair {
    fn apply(&self, record: &mut Retained) -> Result<(), CoreFault> {
        let old = record.part::<ChoicePairs>().map_or(&[][..], |v| &v.0);
        let Ok(i) = old.binary_search_by_key(&self.0, |p| p.0) else {
            return Ok(());
        };
        if old.len() == 1 {
            return record.replace(3, None);
        }
        let mut rows = Vec::new();
        rows.try_reserve_exact(old.len() - 1)?;
        rows.extend_from_slice(&old[..i]);
        rows.extend_from_slice(&old[i + 1..]);
        record.replace(3, Some(Rc::new(ChoicePairs(rows))))
    }
    fn apply_changed(&self, record: &mut Retained) -> Result<bool, CoreFault> {
        let old = record.part::<ChoicePairs>().map_or(&[][..], |v| &v.0);
        if old.binary_search_by_key(&self.0, |p| p.0).is_err() {
            return Ok(false);
        }
        self.apply(record)?;
        Ok(true)
    }
    fn refused(&self) -> Option<String> {
        None
    }
}
