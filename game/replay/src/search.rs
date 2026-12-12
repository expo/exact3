use crate::{cause, fault, refusal, Capsule, Error, Frame, Replay};
use exact_game_core::{first_difference, Difference, Game, Identity, Section, Tick};

/// A run whose stored prefix chain and boundary saves can be inspected. Work
/// includes every playback tick used to obtain a save, including index creation.
pub trait Probe {
    #[cfg(test)]
    fn ignore_cadence(&self) -> bool {
        false
    }
    /// Hash interval and chain version; both must agree before a search.
    fn cadence(&self) -> (u64, u64);
    fn fold(&mut self, tick: Tick, previous: u64) -> Result<u64, Error>;
    fn ticks_folded(&self) -> u64;
    fn range(&self) -> (Tick, Tick);
    fn chain(&mut self, tick: Tick) -> Result<u64, Error>;
    fn save(&mut self, boundary: Tick) -> Result<Vec<u8>, Error>;
    fn frames(&self, tick: Tick) -> Vec<Frame>;
    fn ticks_stepped(&self) -> u64;
    #[cfg(test)]
    fn skip_start(&self) -> bool {
        false
    }
    #[cfg(test)]
    fn all_frames(&self) -> bool {
        false
    }
}
impl Probe for Replay {
    #[cfg(test)]
    fn ignore_cadence(&self) -> bool {
        fault!(self, IgnoreCadence)
    }
    #[cfg(test)]
    fn all_frames(&self) -> bool {
        fault!(self, AllFrames)
    }
    #[cfg(test)]
    fn skip_start(&self) -> bool {
        fault!(self, SkipStart)
    }
    fn range(&self) -> (Tick, Tick) {
        (self.capsule.header.start_tick, self.capsule.end_tick())
    }
    fn cadence(&self) -> (u64, u64) {
        (
            self.capsule.header.hash_every,
            self.capsule.header.chain_version,
        )
    }
    fn ticks_folded(&self) -> u64 {
        self.ticks_folded
    }
    fn fold(&mut self, tick: Tick, previous: u64) -> Result<u64, Error> {
        let repeats = if fault!(self, ExcessFold) { 2 } else { 1 };
        let mut chain = 0;
        for _ in 0..repeats {
            self.ticks_folded += 1;
            chain = self.capsule.record(tick).chained(previous);
        }
        Ok(chain)
    }
    fn chain(&mut self, tick: Tick) -> Result<u64, Error> {
        let r = self.capsule.record(tick);
        if r.hash.is_none() {
            return Err(refusal::probe_boundary());
        }
        if fault!(self, RawHashes) {
            return Ok(r.hash.unwrap());
        }
        Ok(r.chain)
    }
    fn save(&mut self, boundary: Tick) -> Result<Vec<u8>, Error> {
        self.save_at(boundary)
    }
    fn frames(&self, tick: Tick) -> Vec<Frame> {
        self.capsule.record(tick).frames
    }
    fn ticks_stepped(&self) -> u64 {
        self.ticks_stepped
    }
}

/// The first differing prefix and its post-tick save difference. Include the
/// changed frames when saved input differs first or state reconverged. A starting-save
/// difference names the start tick.
#[derive(Clone, Debug, PartialEq)]
pub struct Divergence {
    pub tick: Tick,
    pub difference: Option<Difference>,
    pub frames: Option<(Vec<Frame>, Vec<Frame>)>,
    pub chain_comparisons: u64,
    pub ticks_stepped: u64,
    pub ticks_folded: u64,
}

/// Bisects boundary chains and folds at most one interval per side before playback.
/// For N equal-range ticks: at most 1 + ceil(log2(N)) chain comparisons and at
/// most 64 steps per recorded run with complete 64-tick saved checkpoints.
/// Without optional saves the exact bound is the distance to each nearest kept
/// checkpoint; all such playback is counted, with no uncounted index build.
pub fn first_divergence<G: Game>(
    a: &Capsule,
    b: &Capsule,
    identity: Identity,
) -> Result<Option<Divergence>, Error> {
    let mut a = Replay::open::<G>(a, identity)?;
    let mut b = Replay::open::<G>(b, identity)?;
    search(&mut a, &mut b)
}
pub fn first_divergence_against<G: Game>(
    capsule: &Capsule,
    other: &mut dyn Probe,
    identity: Identity,
) -> Result<Option<Divergence>, Error> {
    search(&mut Replay::open::<G>(capsule, identity)?, other)
}
pub(crate) fn search(a: &mut dyn Probe, b: &mut dyn Probe) -> Result<Option<Divergence>, Error> {
    let (start, end) = a.range();
    if b.range() != (start, end) {
        return Err(refusal::search_range());
    }
    let (interval, version) = a.cadence();
    let compare = true;
    #[cfg(test)]
    let compare = compare && !a.ignore_cadence();
    if interval == 0 || (compare && b.cadence().0 != interval) {
        return Err(refusal::search_interval());
    }
    if compare && b.cadence().1 != version {
        return Err(refusal::search_version());
    }
    let folded_before = a.ticks_folded() + b.ticks_folded();
    let before = a.ticks_stepped() + b.ticks_stepped();
    let difference = first_difference(&a.save(start)?, &b.save(start)?)
        .map_err(|e| refusal::load(cause::load(e)))?;
    let use_start = difference.is_some();
    #[cfg(test)]
    let use_start = use_start && !a.skip_start();
    if use_start {
        return Ok(Some(Divergence {
            tick: start,
            difference,
            frames: None,
            chain_comparisons: 0,
            ticks_folded: 0,
            ticks_stepped: a.ticks_stepped() + b.ticks_stepped() - before,
        }));
    }
    if start == end {
        return Ok(None);
    }
    let boundaries = (end.0 - start.0) / interval;
    let anchor = |i| Tick(start.0 + (i + 1) * interval - 1);
    let mut comparisons = 0;
    let mut gap = boundaries;
    if boundaries > 0 {
        comparisons += 1;
        if a.chain(anchor(boundaries - 1))? != b.chain(anchor(boundaries - 1))? {
            let (mut low, mut high) = (0, boundaries - 1);
            while low < high {
                let mid = low + (high - low) / 2;
                comparisons += 1;
                if a.chain(anchor(mid))? == b.chain(anchor(mid))? {
                    low = mid + 1;
                } else {
                    high = mid;
                }
            }
            gap = low;
        }
    }
    let (mut ac, mut bc) = if gap == 0 {
        (0, 0)
    } else {
        (a.chain(anchor(gap - 1))?, b.chain(anchor(gap - 1))?)
    };
    let begin = start.0 + gap * interval;
    let mut found = None;
    for tick in begin..end.0.min(begin.saturating_add(interval)) {
        ac = a.fold(Tick(tick), ac)?;
        bc = b.fold(Tick(tick), bc)?;
        if ac != bc {
            found = Some(tick);
            break;
        }
    }
    let Some(low) = found else {
        return Ok(None);
    };
    let tick = Tick(low);
    let difference = first_difference(&a.save(Tick(low + 1))?, &b.save(Tick(low + 1))?)
        .map_err(|e| refusal::load(cause::load(e)))?;
    let show_inputs = difference
        .as_ref()
        .is_none_or(|d| d.section == Section::Input);
    let frames = show_inputs.then(|| {
        let (left, right) = (a.frames(tick), b.frames(tick));
        #[cfg(test)]
        if a.all_frames() {
            return (left, right);
        }
        changed_frames(left, right, |x, y| {
            x.tag() == y.tag() && x.bytes() == y.bytes()
        })
    });
    Ok(Some(Divergence {
        tick,
        difference,
        frames,
        chain_comparisons: comparisons,
        ticks_folded: a.ticks_folded() + b.ticks_folded() - folded_before,
        ticks_stepped: a.ticks_stepped() + b.ticks_stepped() - before,
    }))
}

pub(crate) fn changed_frames(
    left: Vec<Frame>,
    mut right: Vec<Frame>,
    mut same: impl FnMut(&Frame, &Frame) -> bool,
) -> (Vec<Frame>, Vec<Frame>) {
    // Capsules validate ordinal order. An external probe can supply the other side.
    if !right.is_sorted_by_key(Frame::ordinal) {
        right.sort_unstable_by_key(Frame::ordinal);
    }
    let mut other = right.into_iter().peekable();
    let (mut a, mut b) = (Vec::new(), Vec::new());
    for frame in left {
        while let Some(earlier) = other.next_if(|r| r.ordinal() < frame.ordinal()) {
            b.push(earlier);
        }
        if let Some(peer) = other.next_if(|r| r.ordinal() == frame.ordinal()) {
            if same(&frame, &peer) {
                continue;
            }
            b.push(peer);
        }
        a.push(frame);
    }
    b.extend(other);
    (a, b)
}
