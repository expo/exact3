//! A small allocation carries its validated byte extent for every later read.
use super::heap::PAGE;

#[derive(Clone, Copy)]
pub(super) struct PageRange {
    start: u16,
    len: u16,
}

impl PageRange {
    pub(super) fn new(start: usize, len: usize) -> Self {
        assert!(start <= PAGE && len <= PAGE - start);
        Self {
            start: start as u16,
            len: len as u16,
        }
    }

    pub(super) fn len(self) -> usize {
        self.len as usize
    }

    #[inline(always)]
    pub(super) fn bytes(self, page: &[u8; PAGE]) -> &[u8] {
        let start = self.start as usize;
        let end = start + self.len();
        #[cfg(feature = "unchecked-core")]
        // SAFETY: new checked this interval against the common page extent.
        unsafe {
            page.get_unchecked(start..end)
        }
        #[cfg(not(feature = "unchecked-core"))]
        {
            &page[start..end]
        }
    }

    pub(super) fn bytes_mut(self, page: &mut [u8; PAGE]) -> &mut [u8] {
        let start = self.start as usize;
        let end = start + self.len();
        #[cfg(feature = "unchecked-core")]
        // SAFETY: the same range proof applies to the exclusive page borrow.
        unsafe {
            page.get_unchecked_mut(start..end)
        }
        #[cfg(not(feature = "unchecked-core"))]
        {
            &mut page[start..end]
        }
    }
}
