use super::WriteSite;
use alloc::sync::Arc;
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicUsize, Ordering::Relaxed};

#[derive(Debug, Default)]
struct Work {
    visits: AtomicUsize,
    encodes: AtomicUsize,
}

/// The write sites in a collection declaration.
#[derive(Debug, Default)]
pub struct WriteSites {
    rows: Vec<WriteSite>,
    work: Arc<Work>,
}

impl WriteSites {
    /// Number of sites, without accessing any site.
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// Whether there are any write sites.
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Visits charged at slice access, with one visit for every site exposed.
    #[doc(hidden)]
    pub fn visits(&self) -> usize {
        self.work.visits.load(Relaxed)
    }

    pub(super) fn encodes(&self) -> usize {
        self.work.encodes.load(Relaxed)
    }

    pub(super) fn charge_encode(&self) {
        self.work.encodes.fetch_add(1, Relaxed);
    }

    fn charge_access(&self) {
        self.work.visits.fetch_add(self.rows.len(), Relaxed);
    }
}

impl From<Vec<WriteSite>> for WriteSites {
    fn from(rows: Vec<WriteSite>) -> Self {
        Self {
            rows,
            work: Arc::default(),
        }
    }
}

impl Clone for WriteSites {
    fn clone(&self) -> Self {
        self.charge_access();
        Self {
            rows: self.rows.clone(),
            work: self.work.clone(),
        }
    }
}

impl PartialEq for WriteSites {
    fn eq(&self, other: &Self) -> bool {
        self.charge_access();
        other.charge_access();
        self.rows == other.rows
    }
}

impl Deref for WriteSites {
    type Target = Vec<WriteSite>;

    fn deref(&self) -> &Self::Target {
        self.charge_access();
        &self.rows
    }
}

impl DerefMut for WriteSites {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.charge_access();
        &mut self.rows
    }
}

impl<'a> IntoIterator for &'a WriteSites {
    type Item = &'a WriteSite;
    type IntoIter = core::slice::Iter<'a, WriteSite>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl IntoIterator for WriteSites {
    type Item = WriteSite;
    type IntoIter = alloc::vec::IntoIter<WriteSite>;

    fn into_iter(self) -> Self::IntoIter {
        self.charge_access();
        self.rows.into_iter()
    }
}
