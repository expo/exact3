use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use core::ops::Range;

#[derive(Default)]
pub(crate) struct RepeatPlan {
    index: usize,
    explicit_size: i64,
    repeat_size: i64,
    expanded: usize,
}

impl RepeatPlan {
    pub fn step(
        &mut self,
        fixed: &[GridTrackSize],
        repeat: &GridAutoRepeat,
        basis: Option<LayoutUnit>,
        limits: [LayoutUnit; 2],
        gap: LengthValue,
        calc: &CalcTable,
    ) -> Result<bool, LayoutRefusal> {
        if repeat.at > fixed.len() || repeat.tracks.is_empty() {
            return Err(LayoutRefusal::UnsupportedSpace);
        }
        let room = MAX_GRID_TRACKS
            .checked_sub(fixed.len())
            .ok_or_else(placement::track_limit)?;
        if repeat.tracks.len() > room {
            return Err(placement::track_limit());
        }
        let [min, max] = limits;
        let ceiling = basis.or((max != LayoutUnit::MAX).then_some(max));
        let limit = ceiling.or((min != LayoutUnit::ZERO).then_some(min));
        let gap = resolve_length(gap, limit, calc)
            .map_err(LayoutRefusal::InvalidLength)?
            .unwrap_or_default()
            .max(LayoutUnit::ZERO);
        let Some(limit) = limit else {
            self.expanded = repeat.tracks.len();
            return Ok(true);
        };
        let gap = i64::from(gap.raw());
        if let Some(track) = fixed.get(self.index) {
            self.explicit_size += tracks::counting_breadth(track, Some(limit), calc)
                .map_err(LayoutRefusal::InvalidLength)?
                + gap;
        } else if let Some(track) = repeat.tracks.get(self.index - fixed.len()) {
            let pixels = tracks::counting_breadth(track, Some(limit), calc)
                .map_err(LayoutRefusal::InvalidLength)?;
            self.repeat_size += pixels.max(64) + gap;
        } else {
            let free = i64::from(limit.raw()) + gap - self.explicit_size;
            let repetitions = if ceiling.is_some() {
                free / self.repeat_size
            } else {
                (free + self.repeat_size - 1) / self.repeat_size
            };
            let repetitions = repetitions.max(1) as usize;
            if repetitions > room / repeat.tracks.len() {
                return Err(placement::track_limit());
            }
            self.expanded = repetitions * repeat.tracks.len();
            return Ok(true);
        }
        self.index += 1;
        Ok(false)
    }

    pub fn count(&self, fixed: usize) -> usize {
        fixed + self.expanded
    }

    pub fn fit_range(&self, repeat: Option<&GridAutoRepeat>) -> Option<Range<i64>> {
        let repeat = repeat.filter(|r| r.fit)?;
        Some(repeat.at as i64..(repeat.at + self.expanded) as i64)
    }

    pub fn track<'a>(
        &self,
        index: i64,
        fixed: &'a [GridTrackSize],
        repeat: Option<&'a GridAutoRepeat>,
    ) -> Option<&'a GridTrackSize> {
        let index = usize::try_from(index).ok()?;
        if let Some(repeat) = repeat.filter(|r| index >= r.at) {
            let repeated = index - repeat.at;
            if repeated < self.expanded {
                return repeat.tracks.get(repeated % repeat.tracks.len());
            }
            fixed.get(index - self.expanded)
        } else {
            fixed.get(index)
        }
    }
}
