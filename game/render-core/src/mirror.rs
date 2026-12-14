//! What a GPU buffer holds, kept on the CPU: fixed-size elements, and the runs of
//! them written since the last upload. A report reads the same bytes a shader does,
//! and a rebuilt device is given them whole.

/// Runs of elements written and not yet uploaded.
#[derive(Clone, Default)]
pub(crate) struct Dirty {
    runs: Vec<(u32, u32)>,
    sort: exact_game_core::data::SortScratch,
}

impl Dirty {
    /// Marks the elements `start..end`.
    pub fn mark(&mut self, start: u32, end: u32) {
        if start >= end {
            return;
        }
        match self.runs.last_mut() {
            Some(last) if last.0 <= end && start <= last.1 => {
                last.0 = last.0.min(start);
                last.1 = last.1.max(end);
                return;
            }
            _ => self.runs.push((start, end)),
        }
        // A renderer that syncs and draws no frame keeps merging, so the list is
        // bounded by the elements there are and not by the syncs there were.
        if self.runs.len() >= 4096 && self.runs.len().is_power_of_two() {
            self.merge();
        }
    }

    fn merge(&mut self) {
        if self.runs.len() < 2 {
            return;
        }
        exact_game_core::data::shared_sort_by_key_with(
            &mut self.runs,
            &mut self.sort,
            |&(a, b)| ((a as u64) << 32) | b as u64,
        );
        self.runs.dedup_by(|next, previous| {
            if next.0 > previous.1 {
                return false;
            }
            previous.1 = previous.1.max(next.1);
            true
        });
    }
}

/// The elements of one buffer.
#[derive(Clone)]
pub(crate) struct Mirror {
    bytes: Vec<u8>,
    /// What an element holds before it is first written.
    fill: Vec<u8>,
    dirty: Dirty,
}

impl Mirror {
    /// A buffer of elements that each start as `fill`.
    pub fn new(fill: &[u8]) -> Mirror {
        assert!(
            !fill.is_empty() && fill.len().is_multiple_of(4),
            "an element is a positive multiple of four bytes"
        );
        Mirror {
            bytes: Vec::new(),
            fill: fill.to_vec(),
            dirty: Dirty::default(),
        }
    }

    /// Fixed geometry. The device allocation marks what has arrived for upload.
    pub fn of(stride: usize, bytes: Vec<u8>) -> Mirror {
        Mirror {
            bytes,
            fill: vec![0; stride],
            dirty: Dirty::default(),
        }
    }

    /// Makes the buffer at least `len` elements long. The new ones hold the fill
    /// and are not marked: nothing reads an element before it is written.
    pub fn reserve(&mut self, len: u32) {
        let end = len as usize * self.stride();
        while self.bytes.len() < end {
            self.bytes.extend_from_slice(&self.fill);
        }
    }

    /// The bytes of one element.
    pub fn stride(&self) -> usize {
        self.fill.len()
    }

    pub fn byte_len(&self) -> u64 {
        self.bytes.len() as u64
    }

    /// How many elements there are.
    pub fn len(&self) -> u32 {
        (self.bytes.len() / self.stride()) as u32
    }

    /// Writes an element and marks it. Elements below it that were never written
    /// are filled, and marked too. Returns the bytes marked.
    pub fn set(&mut self, index: u32, element: &[u8]) -> u64 {
        assert_eq!(element.len(), self.stride(), "an element of another size");
        self.write_run(index, 1, |dst| dst.copy_from_slice(element))
    }

    /// Writes `count` contiguous elements from `start` in place and marks one dirty
    /// run; unwritten elements below `start` are filled and marked too.
    pub fn write_run(&mut self, start: u32, count: u32, write: impl FnOnce(&mut [u8])) -> u64 {
        let end = start + count;
        let first = self.len().min(start);
        write(self.run(start, end));
        self.dirty.mark(first, end);
        (end - first) as u64 * self.stride() as u64
    }

    fn run(&mut self, start: u32, end: u32) -> &mut [u8] {
        let stride = self.stride();
        let range = start as usize * stride..end as usize * stride;
        if range.end > self.bytes.len() {
            self.bytes.reserve(range.end - self.bytes.len());
            self.reserve(start);
            self.bytes.resize(range.end, 0);
        }
        &mut self.bytes[range]
    }

    /// Writes a contiguous slice of elements from `start` and marks one dirty run.
    pub fn set_slice(&mut self, start: u32, data: &[u8]) -> u64 {
        self.write_run(start, (data.len() / self.stride()) as u32, |d| {
            d.copy_from_slice(data)
        })
    }

    /// An element, or the fill when it was never written.
    pub fn get(&self, index: u32) -> &[u8] {
        let at = index as usize * self.stride();
        self.bytes.get(at..at + self.stride()).unwrap_or(&self.fill)
    }

    /// The bytes of the elements `start..end`.
    pub fn bytes(&self, start: u32, end: u32) -> &[u8] {
        &self.bytes[start as usize * self.stride()..end as usize * self.stride()]
    }

    /// Drops the elements from `len` up.
    pub fn truncate(&mut self, len: u32) {
        self.bytes.truncate(len as usize * self.stride());
    }

    /// Drain in order, clipping runs that outlived a shrink. Keep the scratch
    /// and borrow the bytes so that uploading a buffer needs no copy of its runs.
    #[inline]
    pub fn drain(&mut self, mut upload: impl FnMut(u32, &[u8])) {
        if self.dirty.runs.is_empty() {
            return;
        }
        let len = self.len();
        self.dirty.merge();
        for &(start, end) in &self.dirty.runs {
            let end = end.min(len);
            if start < end {
                upload(start, self.bytes(start, end));
            }
        }
        self.dirty.runs.clear();
    }

    /// Marks every element, for a buffer that was made again.
    pub fn mark_all(&mut self) {
        self.dirty.runs.clear();
        self.dirty.mark(0, self.len());
    }

    pub fn replay(&mut self, arrived: Option<&Dirty>) {
        match arrived {
            Some(ranges) => self.dirty.runs.clone_from(&ranges.runs),
            None => self.mark_all(),
        }
    }
}

/// The capacity, in elements, of a buffer that must hold `needed`: a power of two,
/// so a buffer that grows is made again a logarithmic number of times.
pub(crate) fn capacity(needed: u32) -> u32 {
    needed.max(64).next_power_of_two()
}
