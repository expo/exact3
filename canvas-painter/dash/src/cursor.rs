//! The one reader of what an author sizes (LLP 1187 D5).
//!
//! A pattern's entries, a path's verbs, a subpath's pieces and chords and
//! the subpaths themselves are as many as a recording makes them. Nothing
//! in this unit indexes or iterates them: each is held in a [`Held`], whose
//! storage is private to this module, or is a verb of the stroke's path,
//! which only [`Cursor::authored`] reads, and is reached one item at a time
//! through a [`Cursor`], which takes a point from the callback's allowance
//! for every item it arrives at. A loop over an author's length therefore
//! pays for each of its steps, and a loop that does not pay cannot be
//! written outside this file: `source_tests.rs` reads the unit's other
//! sources and fails where one names the path, a slice of any of them, or
//! a call that copies, splits or iterates a sequence.
use exact_canvas_painter::dashes::{Refusal, Stroke};
use exact_gpu_painter::{Allowance, Exhausted, Path, PathVerb};

/// The transitions one stroke may take, over every cut of it.
pub(crate) const CUT_LIMIT: usize = 1 << 18;

/// One stroke's work: the allowance its steps are paid from and the one
/// count of transitions every subpath's cut draws on.
pub(crate) struct Meter {
    pub left: Allowance,
    transitions: usize,
    /// The steps run, counted where each runs and apart from what was paid.
    #[cfg(test)]
    pub work: u64,
    /// The chords a stroke's lookups arrived at.
    #[cfg(test)]
    pub visits: u64,
}

impl Meter {
    pub fn new(left: Allowance) -> Self {
        Self {
            left,
            transitions: CUT_LIMIT,
            #[cfg(test)]
            work: 0,
            #[cfg(test)]
            visits: 0,
        }
    }

    #[cfg(test)]
    pub fn unlimited() -> Self {
        Self::new(Allowance::unlimited())
    }

    /// Pay for `points` of storage before it is made.
    pub fn pay(&mut self, points: usize) -> Result<(), Exhausted> {
        self.left.take(points)
    }

    /// One step of a loop: paid, then counted.
    pub fn step(&mut self) -> Result<(), Exhausted> {
        self.left.take(1)?;
        #[cfg(test)]
        {
            self.work += 1;
        }
        Ok(())
    }

    /// One interval of a pattern laid along a subpath.
    pub fn transition(&mut self) -> Result<(), Refusal> {
        self.transitions = self
            .transitions
            .checked_sub(1)
            .ok_or(Refusal::Transitions)?;
        Ok(())
    }

    /// The transitions the stroke has left.
    pub fn transitions(&self) -> usize {
        self.transitions
    }
}

/// Items the unit holds, read only through a [`Cursor`].
#[derive(Debug)]
pub(crate) struct Held<T>(Vec<T>);

impl<T> Default for Held<T> {
    fn default() -> Self {
        Self(vec![])
    }
}

impl<T> Held<T> {
    /// Hold what `each` makes of every item of `items`, whose number the
    /// caller has paid for.
    pub fn paid<S>(items: impl Iterator<Item = S>, each: impl FnMut(S) -> T) -> Self {
        Self(items.map(each).collect())
    }

    /// Hold `item`, paid for by its size in `points` before it is stored.
    pub fn push(&mut self, item: T, points: usize, meter: &mut Meter) -> Result<(), Exhausted> {
        meter.pay(points)?;
        self.0.push(item);
        Ok(())
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Every item at once, for a test's own arithmetic.
    #[cfg(test)]
    pub fn all(&self) -> &[T] {
        &self.0
    }

    pub fn cursor(&self) -> Cursor<'_, T> {
        Cursor {
            items: &self.0,
            passed: 0,
        }
    }
}

/// A place among items. It moves forward only, one item a step, and each
/// step is paid for; where it stands is read freely.
pub(crate) struct Cursor<'a, T> {
    items: &'a [T],
    passed: usize,
}

impl<T> Clone for Cursor<'_, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for Cursor<'_, T> {}

impl<'a, T> Cursor<'a, T> {
    /// Arrive at the next item, or `None` past the last, where the cursor
    /// stays on the last.
    pub fn next(&mut self, meter: &mut Meter) -> Result<Option<&'a T>, Exhausted> {
        let Some(item) = self.items.get(self.passed) else {
            return Ok(None);
        };
        meter.step()?;
        self.passed += 1;
        Ok(Some(item))
    }

    /// The item the cursor stands on, paid for when it arrived.
    pub fn here(&self) -> Option<&'a T> {
        self.passed.checked_sub(1).and_then(|i| self.items.get(i))
    }

    /// How many items the cursor has arrived at.
    pub fn passed(&self) -> usize {
        self.passed
    }

    /// Arrive at the next item, and at the first after the last: a pattern
    /// repeats. `None` only where there are no items.
    pub fn around(&mut self, meter: &mut Meter) -> Result<Option<&'a T>, Exhausted> {
        if self.passed == self.items.len() {
            self.passed = 0;
        }
        self.next(meter)
    }
}

impl<'a> Cursor<'a, PathVerb> {
    /// The verbs of the path `stroke` is asked for, from the first: the
    /// unit's one read of that path.
    pub fn authored(stroke: &Stroke<'a>) -> Self {
        Self::over(stroke.path)
    }

    /// The verbs of `path`, from the first.
    pub(crate) fn over(path: &'a Path) -> Self {
        Cursor {
            items: path.verbs(),
            passed: 0,
        }
    }
}
