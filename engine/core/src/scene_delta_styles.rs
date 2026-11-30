//! A scene reader holds the chosen alternative of each bound host style. Choices
//! participate in the same snapshot and pending-delta equality as text and layout.
use super::{CoreFault, Fields};
use alloc::{boxed::Box, vec::Vec};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Retained {
    Plain(Fields),
    Styled(Box<(Fields, Vec<(u16, u32)>)>),
}

// An ordinary property row occupies exactly its original pool slot.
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
            Self::Styled(row) => &row.0,
        }
    }
}
impl core::ops::DerefMut for Retained {
    fn deref_mut(&mut self) -> &mut Fields {
        match self {
            Self::Plain(f) => f,
            Self::Styled(row) => &mut row.0,
        }
    }
}
impl Retained {
    pub(super) fn choices(&self) -> &[(u16, u32)] {
        match self {
            Self::Plain(_) => &[],
            Self::Styled(row) => &row.1,
        }
    }
    pub(super) fn choose(&mut self, field: u16, choice: u32) -> Result<(), CoreFault> {
        if let Self::Plain(fields) = self {
            let mut choices = Vec::new();
            choices.try_reserve_exact(1)?;
            choices.push((field, choice));
            *self = Self::Styled(Box::new((core::mem::take(fields), choices)));
        } else if let Self::Styled(row) = self {
            match row.1.binary_search_by_key(&field, |p| p.0) {
                Ok(i) => row.1[i].1 = choice,
                Err(i) => {
                    row.1.try_reserve(1)?;
                    row.1.insert(i, (field, choice));
                }
            }
        }
        Ok(())
    }
}
