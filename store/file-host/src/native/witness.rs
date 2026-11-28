//! The witness an acknowledged uncopied strict group owes (LLP 1172.026.004.002.003 §8).
//! It comes before the worker has served eight requests after the group's reply, reads
//! included, or appended 4 MiB of maintenance after it, whichever is first; at the latest
//! when the worker reaches idle; at a freeze, after the fresh log's first write and before
//! the root names it; and at close. A later strict reply's barrier pays it for nothing. A slice writes none of its own.
use super::volume::{opened, Contents, Volume};
use super::*;
#[cfg(any(test, feature = "observe"))]
use crate::debt::ServiceSeed;

/// Requests served after a reply before its group's witness.
const REQUESTS: u64 = 8;
/// Bytes of maintenance appended after a reply before its group's witness.
const MAINTAINED: u64 = 4 << 20;

/// Why a witness was written, in the order of `Witness::counts`.
#[derive(Clone, Copy)]
enum Cause {
    Freeze,
    Deadline,
    Idle,
    /// At the start of a maintenance slice: the seed `FloorEverySlice`.
    Slice,
}

/// The worker's count of what it served and appended while a witness is owed.
#[derive(Default)]
pub(crate) struct Witness {
    window: Option<Window>,
    /// Witnesses written, by cause.
    #[cfg(any(test, feature = "observe"))]
    counts: [u64; 4],
    #[cfg(any(test, feature = "observe"))]
    seed: ServiceSeed,
}

/// One owed witness: the live log and the end its last barrier covered, which name the
/// uncopied group, and the requests served and maintenance appended since its reply.
struct Window {
    debt: (u32, u64),
    requests: u64,
    maintained: u64,
    /// A barrier made the open group's first frame durable: the debt is paid, though the
    /// group stays open.
    paid: bool,
}

impl Volume {
    #[cfg(feature = "observe")]
    pub(crate) fn service_counts(&self) -> (crate::Retired, [u64; 4]) {
        (self.retired().0, self.witness.counts)
    }

    /// The live log's owed witness: the file and the end of the uncopied group.
    fn debt(&self) -> Option<(u32, u64)> {
        let live = self.root.logs[1];
        match self.files.get(&live).map(|e| &e.contents) {
            Some(Contents::Log(l)) if l.stream.owes() => Some((live, l.synced)),
            _ => None,
        }
    }

    /// The window of the owed witness, opened where this debt is first seen; none once paid.
    fn owed(&mut self) -> Option<&mut Window> {
        self.window().filter(|w| !w.paid)
    }

    fn window(&mut self) -> Option<&mut Window> {
        let debt = self.debt();
        let window = &mut self.witness.window;
        if window.as_ref().map(|w| w.debt) != debt {
            *window = debt.map(|debt| Window {
                debt,
                requests: 0,
                maintained: 0,
                paid: false,
            });
        }
        window.as_mut()
    }

    pub(super) fn seeded_with(&self, _seed: &str) -> bool {
        #[cfg(any(test, feature = "observe"))]
        return format!("{:?}", self.witness.seed) == _seed;
        #[cfg(not(any(test, feature = "observe")))]
        false
    }

    /// A request was served: the eighth after a reply pays the witness its group owes. The
    /// reply itself, whose call first sees the debt, is not counted.
    pub fn served(&mut self) -> io::Result<()> {
        let known = self.witness.window.as_ref().map(|w| w.debt);
        let Some(w) = self.owed() else {
            return Ok(());
        };
        w.requests += u64::from(known == Some(w.debt));
        if w.requests >= REQUESTS && !self.seeded_with("FloorAtIdleOnly") {
            return self.witness(Cause::Deadline);
        }
        Ok(())
    }

    /// The engine writes `b` to file `n`. Maintenance appended past 4 MiB pays the witness
    /// first. Answers whether `b` is a freeze's fresh log's first write while a witness is
    /// owed: `frozen` pays it after that write, which a full medium refuses with the writer
    /// as it was.
    pub(super) fn maintaining(&mut self, n: u32, b: &[u8]) -> io::Result<bool> {
        if n == self.root.logs[1] || self.opening {
            return Ok(false);
        }
        let fresh_log = self.pending.contains(&n) && {
            let mut header = b.get(..16).unwrap_or_default().to_vec();
            change_header(&mut header, 1, 2).ok() == Some(2)
        };
        if fresh_log {
            return Ok(self.owed().is_some());
        }
        let seeded = self.seeded_with("DeadlineInSlices") || self.seeded_with("FloorAtIdleOnly");
        match self.owed() {
            Some(w) if w.maintained + b.len() as u64 > MAINTAINED && !seeded => {
                self.witness(Cause::Deadline).map(|()| false)
            }
            Some(w) => Ok(w.maintained += b.len() as u64).map(|()| false),
            None => Ok(false),
        }
    }

    /// A freeze wrote its fresh log's first unit: the witness the old log owes follows,
    /// before the root names the fresh log.
    pub(super) fn frozen(&mut self, fresh: bool) -> io::Result<()> {
        match fresh && self.owed().is_some() {
            true => self.witness(Cause::Freeze),
            false => Ok(()),
        }
    }

    /// A maintenance slice begins and writes no witness. The seeds count it as a request
    /// in place of its bytes, or write the floor at every slice as an earlier design did.
    pub(super) fn slicing(&mut self) -> io::Result<()> {
        if self.seeded_with("FloorEverySlice") && self.owed().is_some() {
            return self.witness(Cause::Slice);
        }
        let in_slices = self.seeded_with("DeadlineInSlices");
        match self.owed() {
            Some(w) if in_slices => {
                w.requests += 1;
                match w.requests >= REQUESTS {
                    true => self.witness(Cause::Deadline),
                    false => Ok(()),
                }
            }
            _ => Ok(()),
        }
    }

    /// The worker reached idle: nothing queued and nothing owed. An owed witness is
    /// written, and an outstanding unlink carried.
    pub fn idle(&mut self) -> io::Result<()> {
        let owed = self.owed().is_some();
        owed.then(|| self.witness(Cause::Idle)).unwrap_or(Ok(()))?;
        self.idle_unlinked()
    }

    /// One barrier on the live log that witnesses its owed group.
    fn witness(&mut self, _cause: Cause) -> io::Result<()> {
        if let Some(e) = self.files.get_mut(&self.root.logs[1]) {
            if let Contents::Log(l) = &mut e.contents {
                l.witness(opened(&e.file, &e.path)?, &mut self.names)?;
                e.synced = true;
            }
        }
        #[cfg(any(test, feature = "observe"))]
        {
            self.witness.counts[_cause as usize] += 1;
        }
        // A floor pays the debt; a barrier inside the open group pays it while the group stays
        // open.
        if let Some(w) = self.window() {
            w.paid = true;
        }
        Ok(())
    }

    /// Seeds the deadline; answers each log's number, durable end and whether it owes a
    /// witness, and the witnesses written by cause.
    #[cfg(any(test, feature = "observe"))]
    pub fn witnesses(&mut self, seed: Option<ServiceSeed>) -> crate::Witnesses {
        self.witness.seed = seed.unwrap_or(self.witness.seed);
        let logs = self.files.iter().filter_map(|(&n, e)| match &e.contents {
            Contents::Log(l) => Some((n, l.durable, l.stream.owes())),
            _ => None,
        });
        let (retired, unlinked) = self.retired();
        crate::Witnesses {
            live: self.root.logs[1],
            logs: logs.collect(),
            counts: self.witness.counts,
            retired,
            unlinked,
        }
    }
}
