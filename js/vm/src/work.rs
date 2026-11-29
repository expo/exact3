use super::*;

#[cfg(not(feature = "no-fuel"))]
const WORK_PER_FUEL: u64 = 4;
#[cfg(not(feature = "no-fuel"))]
const BATCH: usize = 4096;

#[cfg(debug_assertions)]
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Reading {
    pub(super) start: u64,
    pub(super) work: u64,
    pub(super) unpaid: u64,
    pub(super) batch: usize,
}

#[cfg(debug_assertions)]
fn observe(observer: &Cell<Option<Reading>>, fuel: u64, units: usize) {
    if let Some(mut reading) = observer.get() {
        reading.work += units as u64;
        reading.batch = reading.batch.max(units);
        let credit = (fuel - reading.start).saturating_mul(WORK_PER_FUEL);
        reading.unpaid = reading.unpaid.max(reading.work.saturating_sub(credit));
        observer.set(Some(reading));
    }
}

#[cfg_attr(feature = "no-fuel", allow(dead_code))]
pub(super) struct Meter<'a> {
    pub(super) remaining: &'a mut u64,
    pub(super) fuel: &'a mut u64,
    #[cfg(debug_assertions)]
    pub(super) reading: &'a Cell<Option<Reading>>,
}

impl Meter<'_> {
    #[inline(always)]
    pub(super) fn pay(&mut self, units: usize) -> Run<()> {
        #[cfg(feature = "no-fuel")]
        {
            let _ = units;
            return Ok(());
        }
        #[cfg(not(feature = "no-fuel"))]
        {
            debit(
                self.remaining,
                self.fuel,
                (units as u64).div_ceil(WORK_PER_FUEL),
            )?;
            #[cfg(debug_assertions)]
            observe(self.reading, *self.fuel, units);
            Ok(())
        }
    }

    pub(super) fn equal_bytes(&mut self, a: &[u8], b: &[u8]) -> Run<bool> {
        #[cfg(feature = "no-fuel")]
        {
            return Ok(a == b);
        }
        #[cfg(not(feature = "no-fuel"))]
        {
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
}

impl Realm {
    #[inline]
    pub(super) fn pay_work(&mut self, units: usize) -> Run<()> {
        meter!(self).pay(units)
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
