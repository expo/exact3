use super::*;

pub(super) const WORK_PER_FUEL: u64 = 4;
pub(super) const BATCH: usize = 4096;

#[cfg(debug_assertions)]
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Reading {
    pub(super) start: u64,
    pub(super) work: u64,
    pub(super) unpaid: u64,
    pub(super) batch: usize,
    /// Units an instruction reported at the site that does them.
    pub(super) done: u64,
    /// The most words of host memory an instruction reported holding.
    pub(super) held: usize,
}

#[cfg(debug_assertions)]
pub(super) fn observe(observer: &Cell<Option<Reading>>, fuel: u64, units: usize) {
    if let Some(mut reading) = observer.get() {
        reading.work += units as u64;
        reading.batch = reading.batch.max(units);
        let credit = (fuel - reading.start).saturating_mul(WORK_PER_FUEL);
        reading.unpaid = reading.unpaid.max(reading.work.saturating_sub(credit));
        observer.set(Some(reading));
    }
}

/// Development only: the work law's reading inside a run of the loop,
/// which debits its fuel where it ends: `spent` is the lifetime counter
/// with the fuel the run has taken so far.
#[cfg(debug_assertions)]
#[derive(Clone, Copy)]
pub(super) struct Pending<'a> {
    pub(super) reading: &'a Cell<Option<Reading>>,
    pub(super) spent: u64,
}

#[cfg(debug_assertions)]
impl Pending<'_> {
    /// `units` of work paid for by `fuel` more, then done.
    pub(super) fn paid(self, fuel: u64, units: usize) {
        let spent = self.spent.saturating_add(fuel);
        observe(self.reading, spent, units);
        done(self.reading, spent, units);
    }

    /// `units` of work done before anything more is paid.
    #[cfg(test)]
    pub(super) fn doing(self, units: usize) {
        done(self.reading, self.spent, units);
    }
}

/// Development only: `units` of work done with `fuel` spent on the
/// lifetime counter. The law counts them, holds them against the fuel
/// spent before this point, and takes them as one batch between checks.
#[cfg(debug_assertions)]
fn done(observer: &Cell<Option<Reading>>, fuel: u64, units: usize) {
    if let Some(mut reading) = observer.get() {
        reading.done += units as u64;
        reading.batch = reading.batch.max(units);
        let credit = (fuel - reading.start).saturating_mul(WORK_PER_FUEL);
        reading.unpaid = reading.unpaid.max(reading.done.saturating_sub(credit));
        observer.set(Some(reading));
    }
}

/// The fuel that pays for `units` of work in the run loop's string step.
/// The general path's meter computes it itself, so the loop's reference
/// shares no price with the loop.
#[inline(always)]
pub(super) fn fuel(units: usize) -> u64 {
    (units as u64).div_ceil(WORK_PER_FUEL)
}

pub(super) struct Meter<'a> {
    pub(super) remaining: &'a mut u64,
    pub(super) fuel: &'a mut u64,
    #[cfg(debug_assertions)]
    pub(super) reading: &'a Cell<Option<Reading>>,
}

impl Meter<'_> {
    #[inline]
    pub(super) fn pay(&mut self, units: usize) -> Run<()> {
        debit(
            self.remaining,
            self.fuel,
            (units as u64).div_ceil(WORK_PER_FUEL),
        )?;
        #[cfg(debug_assertions)]
        observe(self.reading, *self.fuel, units);
        Ok(())
    }

    pub(super) fn equal_bytes(&mut self, a: &[u8], b: &[u8]) -> Run<bool> {
        if a.len() != b.len() {
            return Ok(false);
        }
        for (left, right) in a.chunks(BATCH).zip(b.chunks(BATCH)) {
            self.pay(left.len())?;
            if left != right {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

impl Realm {
    #[inline]
    pub(super) fn pay_work(&mut self, units: usize) -> Run<()> {
        meter!(self).pay(units)
    }

    /// Pays for the work of an instruction the size law reads
    /// (`work::tests`); the unsound seed does the work unpaid.
    #[inline]
    pub(super) fn pay_sized(&mut self, units: usize) -> Run<()> {
        if self.seeded(counts::Seed::WorkUnpaid) {
            return Ok(());
        }
        self.pay_work(units)
    }

    /// Development only: `units` of work are done here. The law counts
    /// them, holds them against the fuel spent before this point, and takes
    /// them as one batch between fuel checks.
    #[inline(always)]
    pub(super) fn doing(&self, units: usize) {
        #[cfg(debug_assertions)]
        done(&self.work_reading, self.state.fuel, units);
        #[cfg(not(debug_assertions))]
        let _ = units;
    }

    /// Development only: the instruction holds `words` of host memory here.
    #[inline(always)]
    pub(super) fn holding(&self, words: usize) {
        #[cfg(debug_assertions)]
        if let Some(mut reading) = self.work_reading.get() {
            reading.held = reading.held.max(words);
            self.work_reading.set(Some(reading));
        }
        #[cfg(not(debug_assertions))]
        let _ = words;
    }
}

// Borrow fuel separately from a source slice in the heap or shape table.
macro_rules! meter {
    ($realm:expr) => {
        crate::work::Meter {
            remaining: &mut $realm.remaining,
            fuel: &mut $realm.state.fuel,
            #[cfg(debug_assertions)]
            reading: &$realm.work_reading,
        }
    };
}
pub(super) use meter;

#[cfg(all(test, debug_assertions))]
mod tests;
