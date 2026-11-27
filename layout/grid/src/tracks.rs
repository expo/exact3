use crate::style::{reads_basis, TrackSize};
use exact_layout::*;
use std::ops::Range;

pub(crate) const ONE_FR: i128 = 1 << 43;

pub(crate) fn share(total: i64, weight: i128, denominator: i128) -> i64 {
    if total <= i64::from(i32::MAX)
        && denominator <= i128::from(i64::MAX)
        && weight <= i128::from(i64::MAX)
    {
        return i64::from(
            mul_div(
                LayoutUnit::from_raw(total as i32),
                weight as i64,
                denominator as i64,
                Rounding::Floor,
            )
            .0
            .raw(),
        );
    }
    (i128::from(total) * weight / denominator) as i64
}

pub(crate) fn unit(raw: i64) -> LayoutUnit {
    LayoutSum::from_raw(raw).saturate_to_unit()
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Breadth {
    Fixed(LayoutUnit),
    Auto,
    MinContent,
    MaxContent,
    Fit(LayoutUnit),
    Flex(i128),
}

#[derive(Clone, Copy)]
enum TrackValue<'a> {
    Shared(&'a GridTrackSize),
    Local(&'a TrackSize),
}

impl TrackValue<'_> {
    fn breadth(
        self,
        basis: Option<LayoutUnit>,
        calc: &CalcTable,
    ) -> Result<Breadth, UnitDiagnostic> {
        use Breadth::*;
        use GridTrackSize as G;
        use TrackSize as T;
        let length = match self {
            Self::Shared(G::Auto) | Self::Local(T::Auto) => return Ok(Auto),
            Self::Shared(G::MinContent) | Self::Local(T::MinContent) => return Ok(MinContent),
            Self::Shared(G::MaxContent) | Self::Local(T::MaxContent) => return Ok(MaxContent),
            Self::Shared(G::Fr(f)) | Self::Local(T::Flex(f)) => {
                if f.is_nan() {
                    return Err(UnitDiagnostic::NanInput);
                }
                if f.is_infinite() {
                    return Err(UnitDiagnostic::Saturated);
                }
                let factor = if *f > 0. {
                    f.clamp(1. / 1048576., 1048576.)
                } else {
                    0.
                };
                return Ok(Flex((f64::from(factor) * ONE_FR as f64) as i128));
            }
            Self::Shared(G::Length(v)) => *v,
            Self::Local(T::Px(v)) => LengthValue::Px(*v),
            Self::Local(T::Percent(v)) => LengthValue::Percent(*v),
            Self::Local(T::FitContent(v)) => {
                return Ok(
                    resolve_length(*v, basis, calc)?.map_or(Auto, |v| Fit(v.max(LayoutUnit::ZERO)))
                );
            }
            Self::Shared(G::MinMax(_)) | Self::Local(T::MinMax(_)) => return Ok(Auto),
        };
        Ok(resolve_length(length, basis, calc)?.map_or(Auto, |v| Fixed(v.max(LayoutUnit::ZERO))))
    }

    fn reads_basis(self, calc: &CalcTable) -> bool {
        use GridTrackSize as G;
        use TrackSize as T;
        let length_reads_basis = |value| match value {
            TrackValue::Shared(G::Length(v)) | TrackValue::Local(T::FitContent(v)) => {
                reads_basis(*v, calc)
            }
            TrackValue::Local(T::Percent(_)) => true,
            _ => false,
        };
        match self {
            Self::Shared(G::MinMax(pair)) => {
                length_reads_basis(Self::Shared(&pair.0))
                    || length_reads_basis(Self::Shared(&pair.1))
            }
            Self::Local(T::MinMax(pair)) => {
                length_reads_basis(Self::Local(&pair.0)) || length_reads_basis(Self::Local(&pair.1))
            }
            _ => length_reads_basis(self),
        }
    }

    fn bounds(
        self,
        basis: Option<LayoutUnit>,
        calc: &CalcTable,
    ) -> Result<(Breadth, Breadth), UnitDiagnostic> {
        let (mut min, max) = match self {
            Self::Shared(GridTrackSize::MinMax(pair)) => (
                Self::Shared(&pair.0).breadth(basis, calc)?,
                Self::Shared(&pair.1).breadth(basis, calc)?,
            ),
            Self::Local(TrackSize::MinMax(pair)) => (
                Self::Local(&pair.0).breadth(basis, calc)?,
                Self::Local(&pair.1).breadth(basis, calc)?,
            ),
            _ => {
                let breadth = self.breadth(basis, calc)?;
                (breadth, breadth)
            }
        };
        if matches!(min, Breadth::Flex(_) | Breadth::Fit(_)) {
            min = Breadth::Auto;
        }
        Ok((min, max))
    }
}

pub(crate) struct Track {
    pub min: Breadth,
    pub max: Breadth,
    pub base: LayoutUnit,
    pub limit: Option<LayoutUnit>,
    pub start: i64,
    growing_limit_group: usize,
}

impl Track {
    pub fn new(
        index: i64,
        shared: &[GridTrackSize],
        local: Option<&[TrackSize]>,
        implicit: &TrackSize,
        basis: Option<LayoutUnit>,
        calc: &CalcTable,
    ) -> Result<(Self, bool), UnitDiagnostic> {
        let value = usize::try_from(index)
            .ok()
            .and_then(|i| match local {
                Some(tracks) => tracks.get(i).map(TrackValue::Local),
                None => shared.get(i).map(TrackValue::Shared),
            })
            .unwrap_or(TrackValue::Local(implicit));
        let (min, max) = value.bounds(basis, calc)?;
        let base = if let Breadth::Fixed(v) = min {
            v
        } else {
            LayoutUnit::ZERO
        };
        let limit = if let Breadth::Fixed(v) = max {
            Some(v.max(base))
        } else {
            None
        };
        Ok((
            Self {
                min,
                max,
                base,
                limit,
                start: 0,
                growing_limit_group: 0,
            },
            basis.is_none() && value.reads_basis(calc),
        ))
    }

    pub fn weight(&self) -> i128 {
        if let Breadth::Flex(w) = self.max {
            w
        } else {
            0
        }
    }

    pub fn limit(&self) -> LayoutUnit {
        self.limit.unwrap_or(self.base).max(self.base)
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Contribution {
    pub minimum: LayoutUnit,
    pub explicit_minimum: LayoutUnit,
    pub min_content: LayoutUnit,
    pub max_content: LayoutUnit,
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum IntrinsicStage {
    Minimum,
    MinContent,
    MaxAuto,
    MaxContent,
    MinLimit,
    MaxLimit,
}

impl IntrinsicStage {
    pub fn next(self) -> Option<Self> {
        match self {
            Self::Minimum => Some(Self::MinContent),
            Self::MinContent => Some(Self::MaxAuto),
            Self::MaxAuto => Some(Self::MaxContent),
            Self::MaxContent => Some(Self::MinLimit),
            Self::MinLimit => Some(Self::MaxLimit),
            Self::MaxLimit => None,
        }
    }

    fn grows_base(self) -> bool {
        !matches!(self, Self::MinLimit | Self::MaxLimit)
    }

    fn affected(self, t: &Track, flexible: bool, spanning: bool) -> bool {
        use Breadth::*;
        if flexible && !matches!(t.max, Flex(_)) {
            return false;
        }
        match self {
            Self::Minimum => {
                t.min == Auto || (spanning && matches!(t.min, MinContent | MaxContent))
            }
            Self::MinContent => matches!(t.min, MinContent | MaxContent),
            Self::MaxAuto => matches!(t.min, Auto | MaxContent),
            Self::MaxContent => t.min == MaxContent,
            Self::MinLimit => {
                !flexible
                    && (t.max == MinContent
                        || (spanning && matches!(t.max, Auto | MaxContent | Fit(_))))
            }
            Self::MaxLimit => !flexible && matches!(t.max, Auto | MaxContent | Fit(_)),
        }
    }

    pub fn value(
        self,
        c: Contribution,
        constrained: bool,
        max_content: bool,
        spanning: bool,
        flexible: bool,
    ) -> LayoutUnit {
        match self {
            Self::Minimum if spanning && flexible => c.explicit_minimum,
            Self::Minimum if constrained && !flexible => c.min_content,
            Self::Minimum => c.minimum,
            Self::MinContent | Self::MinLimit => c.min_content,
            Self::MaxAuto if !(max_content && spanning && !flexible) => LayoutUnit::ZERO,
            Self::MaxAuto | Self::MaxContent | Self::MaxLimit => c.max_content,
        }
    }

    pub fn apply(self, track: &mut Track, proposed: i64, group: usize) {
        if self.grows_base() {
            track.base = unit(proposed);
        } else {
            if self == Self::MinLimit && track.limit.is_none() {
                track.growing_limit_group = group;
            }
            track.limit = Some(unit(proposed));
        }
    }

    fn size(self, track: &Track) -> LayoutUnit {
        if self.grows_base() {
            track.base
        } else {
            track.limit()
        }
    }

    fn preferred(self, max: Breadth) -> bool {
        match self {
            Self::MaxAuto | Self::MaxContent => {
                matches!(max, Breadth::Auto | Breadth::MaxContent | Breadth::Fit(_))
            }
            _ => !matches!(max, Breadth::Fixed(_)),
        }
    }
}

#[derive(Clone, Copy)]
enum Targets {
    Affected,
    Other,
    Preferred,
    Beyond,
}

impl Targets {
    fn next(self) -> Option<Self> {
        match self {
            Self::Affected => Some(Self::Other),
            Self::Other => Some(Self::Preferred),
            Self::Preferred => Some(Self::Beyond),
            Self::Beyond => None,
        }
    }
}

struct SpreadEntry {
    size: LayoutUnit,
    cap: LayoutUnit,
    beyond: LayoutUnit,
    weight: i128,
    room: i64,
    increase: i64,
    affected: bool,
    preferred: bool,
}

pub(crate) struct Spread {
    first: usize,
    end: usize,
    cursor: usize,
    entries: Vec<SpreadEntry>,
    stage: IntrinsicStage,
    flexible: bool,
    group: usize,
    space: i64,
    affected: usize,
    factor_sum: i128,
    weight: i128,
    next_weight: i128,
    prefix: i128,
    distributed: i64,
    applied: i64,
    targets: Targets,
    phase: SpreadPhase,
}

enum SpreadPhase {
    Scan,
    Prepare,
    Distribute,
}

impl Spread {
    pub fn new(
        range: Range<usize>,
        stage: IntrinsicStage,
        target: LayoutUnit,
        gap: LayoutUnit,
        flexible: bool,
        group: usize,
    ) -> Self {
        let space =
            i64::from(target.raw()) - i64::from(gap.raw()) * range.len().saturating_sub(1) as i64;
        Self {
            first: range.start,
            end: range.end,
            cursor: 0,
            entries: Vec::new(),
            stage,
            flexible,
            group,
            space,
            affected: 0,
            factor_sum: 0,
            weight: 0,
            next_weight: 0,
            prefix: 0,
            distributed: 0,
            applied: 0,
            targets: Targets::Affected,
            phase: SpreadPhase::Scan,
        }
    }

    // Each scan or allocation touches one track. Planned increases are committed
    // only after every item in this span group has proposed its increase.
    pub fn step(
        &mut self,
        tracks: &[Track],
        planned: &mut std::collections::BTreeMap<usize, i64>,
    ) -> bool {
        if self.space <= 0 {
            return true;
        }
        if self.first + self.cursor == self.end {
            return self.finish_round();
        }
        match self.phase {
            SpreadPhase::Scan => self.scan(&tracks[self.first + self.cursor]),
            SpreadPhase::Prepare => self.prepare(),
            SpreadPhase::Distribute => self.distribute(planned),
        }
        self.cursor += 1;
        false
    }

    fn scan(&mut self, track: &Track) {
        let size = self.stage.size(track);
        self.space -= i64::from(size.raw());
        let spanning = self.end - self.first > 1;
        let affected = self.stage.affected(track, self.flexible, spanning);
        let fit = if let Breadth::Fit(cap) = track.max {
            cap
        } else {
            LayoutUnit::MAX
        };
        let cap =
            if self.stage.grows_base() || (spanning && track.growing_limit_group != self.group) {
                track.limit.unwrap_or(LayoutUnit::MAX).min(fit)
            } else {
                fit
            };
        let beyond = if matches!(
            self.stage,
            IntrinsicStage::Minimum | IntrinsicStage::MinContent | IntrinsicStage::MaxContent
        ) {
            LayoutUnit::MAX
        } else {
            fit
        };
        let weight = if self.flexible { track.weight() } else { 1 };
        if affected {
            self.affected += 1;
            self.factor_sum += weight;
        }
        self.entries.push(SpreadEntry {
            size,
            cap,
            beyond,
            weight,
            room: 0,
            increase: 0,
            affected,
            preferred: self.stage.preferred(track.max),
        });
    }

    fn prepare(&mut self) {
        let entry = &mut self.entries[self.cursor];
        let cap = match self.targets {
            Targets::Affected if entry.affected => entry.cap,
            Targets::Other if !entry.affected && !self.flexible => entry.cap,
            Targets::Preferred if entry.affected && entry.preferred => entry.beyond,
            Targets::Beyond if entry.affected => entry.beyond,
            _ => LayoutUnit::ZERO,
        };
        entry.room = (i64::from(cap.raw()) - i64::from(entry.size.raw()) - entry.increase).max(0);
        if entry.room > 0 {
            self.next_weight += self.weight_for(self.cursor);
        }
    }

    fn weight_for(&self, index: usize) -> i128 {
        let weight = self.entries[index].weight;
        if self.flexible && self.factor_sum < ONE_FR {
            weight * self.affected as i128 + ONE_FR - self.factor_sum
        } else {
            weight
        }
    }

    fn distribute(&mut self, planned: &mut std::collections::BTreeMap<usize, i64>) {
        let weight = self.weight_for(self.cursor);
        let entry = &mut self.entries[self.cursor];
        if entry.room == 0 || weight == 0 {
            return;
        }
        self.prefix += weight;
        let end = share(self.space, self.prefix, self.weight);
        let increase = (end - self.distributed).min(entry.room);
        self.distributed = end;
        entry.room -= increase;
        entry.increase += increase;
        self.applied += increase;
        if entry.room > 0 {
            self.next_weight += weight;
        }
        if increase > 0 {
            let proposed = i64::from(entry.size.raw()) + entry.increase;
            planned
                .entry(self.first + self.cursor)
                .and_modify(|value| *value = (*value).max(proposed))
                .or_insert(proposed);
        }
    }

    fn finish_round(&mut self) -> bool {
        self.space -= std::mem::take(&mut self.applied);
        if self.space <= 0 || self.affected == 0 {
            return true;
        }
        self.cursor = 0;
        self.prefix = 0;
        self.distributed = 0;
        self.weight = std::mem::take(&mut self.next_weight);
        if matches!(self.phase, SpreadPhase::Scan) {
            self.phase = SpreadPhase::Prepare;
        } else if self.weight > 0 {
            self.phase = SpreadPhase::Distribute;
        } else if let Some(targets) = self.targets.next() {
            self.targets = targets;
            self.phase = SpreadPhase::Prepare;
        } else {
            return true;
        }
        false
    }
}
