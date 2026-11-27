use crate::{repeat::RepeatPlan, style::ContentAlign, tracks::*};
use exact_layout::*;
use std::{collections::BTreeMap, ops::Range};

type GroupKey = (bool, usize);
type Group = Vec<(Range<usize>, Contribution)>;

enum Phase {
    Initialize,
    Collect,
    BaselineContributions,
    BeginGroup,
    Intrinsic,
    Commit,
    Summarize,
    Maximize,
    Flex,
    IntrinsicFlex,
    Expand,
    Align,
    Done,
}

#[derive(Clone, Copy, Default)]
struct Fraction {
    numerator: i64,
    denominator: i128,
}

impl Fraction {
    fn new(numerator: i64, denominator: i128) -> Self {
        Self {
            numerator,
            denominator,
        }
    }

    fn include(&mut self, other: Self) {
        if i128::from(other.numerator) * self.denominator
            > i128::from(self.numerator) * other.denominator
        {
            *self = other;
        }
    }
}

struct FindFr {
    range: Range<usize>,
    index: usize,
    remaining: i64,
    weights: i128,
    fraction: Option<Fraction>,
    frozen: std::collections::BTreeSet<usize>,
    changed: bool,
}

impl FindFr {
    fn new(range: Range<usize>, target: i64, gaps: i64) -> Self {
        let remaining = target - gaps;
        Self {
            index: range.start,
            range,
            remaining,
            weights: 0,
            fraction: None,
            frozen: Default::default(),
            changed: false,
        }
    }

    fn step(&mut self, tracks: &[Track]) -> Option<Fraction> {
        if self.index == self.range.end {
            if let Some(fraction) = self.fraction {
                if !self.changed {
                    return Some(fraction);
                }
            }
            if self.weights == 0 || self.remaining <= 0 {
                return Some(Fraction::new(0, ONE_FR));
            }
            self.fraction = Some(Fraction::new(self.remaining, self.weights.max(ONE_FR)));
            self.index = self.range.start;
            self.changed = false;
            return None;
        }
        let index = self.index;
        self.index += 1;
        let track = &tracks[index];
        let weight = track.weight();
        let base = i64::from(track.base.raw());
        if let Some(fraction) = self.fraction {
            if weight != 0
                && !self.frozen.contains(&index)
                && i128::from(base) * fraction.denominator > i128::from(fraction.numerator) * weight
            {
                self.frozen.insert(index);
                self.remaining -= base;
                self.weights -= weight;
                self.changed = true;
            }
        } else if weight != 0 {
            self.weights += weight;
        } else {
            self.remaining -= base;
        }
        None
    }
}

pub(crate) enum Progress {
    Refused(LayoutRefusal),
    Continue,
    Collect(usize),
    Done,
}

pub(crate) struct AxisSizing {
    phase: Phase,
    first: i64,
    count: usize,
    pub tracks: Vec<Track>,
    // Prefix counts let contribution collection skip fixed spans without walking them.
    counts: Vec<[usize; 2]>,
    groups: BTreeMap<GroupKey, Group>,
    baselines: BTreeMap<usize, (LayoutUnit, LayoutUnit)>,
    group_key: GroupKey,
    group_serial: usize,
    group: Group,
    group_index: usize,
    intrinsic_stage: IntrinsicStage,
    spread: Option<Spread>,
    planned: BTreeMap<usize, i64>,
    flex_items: Vec<(Range<usize>, LayoutUnit)>,
    find_fr: Option<FindFr>,
    fraction: Fraction,
    fraction_prefix: i128,
    fraction_distributed: i64,
    index: usize,
    base_sum: LayoutSum,
    growth_count: usize,
    next_growth_count: usize,
    auto_count: usize,
    free: i64,
    distributed: i64,
    prefix: i128,
    grown: i64,
    offset: i64,
    pub gap: LayoutUnit,
    basis: Option<LayoutUnit>,
    min: LayoutUnit,
    max: LayoutUnit,
    min_content: bool,
    align: ContentAlign,
    pub ratio_minimum: bool,
    pub fit_range: Option<Range<i64>>,
    covered: i64,
    active_count: usize,
    active_index: usize,
    gap_count: usize,
    pub inner: LayoutUnit,
    pub cyclic_percentages: bool,
}

impl AxisSizing {
    pub fn new(
        bounds: Range<i64>,
        gap: LayoutUnit,
        basis: Option<LayoutUnit>,
        limits: [LayoutUnit; 2],
        min_content: bool,
        align: ContentAlign,
    ) -> Self {
        let count = (bounds.end - bounds.start) as usize;
        Self {
            phase: Phase::Initialize,
            first: bounds.start,
            count,
            tracks: Vec::with_capacity(count),
            counts: Vec::with_capacity(count + 1),
            groups: BTreeMap::new(),
            baselines: BTreeMap::new(),
            group_key: (false, 0),
            group_serial: 0,
            group: Vec::new(),
            group_index: 0,
            intrinsic_stage: IntrinsicStage::Minimum,
            spread: None,
            planned: BTreeMap::new(),
            flex_items: Vec::new(),
            find_fr: None,
            fraction: Fraction::new(0, ONE_FR),
            fraction_prefix: 0,
            fraction_distributed: 0,
            index: 0,
            base_sum: LayoutSum::ZERO,
            growth_count: 0,
            next_growth_count: 0,
            auto_count: 0,
            free: 0,
            distributed: 0,
            prefix: 0,
            grown: 0,
            offset: 0,
            gap,
            basis,
            min: limits[0],
            max: limits[1],
            min_content,
            align,
            inner: LayoutUnit::ZERO,
            ratio_minimum: false,
            fit_range: None,
            covered: 0,
            active_count: 0,
            active_index: 0,
            gap_count: 0,
            cyclic_percentages: false,
        }
    }

    pub fn needs_contribution(&self, span: &Range<usize>) -> bool {
        self.counts[span.start][0] != self.counts[span.end][0]
    }

    pub fn contribution(&mut self, span: Range<usize>, contribution: Contribution) {
        let flexible = self.counts[span.start][1] != self.counts[span.end][1];
        if flexible && !self.min_content && self.basis.is_none() {
            self.flex_items
                .push((span.clone(), contribution.max_content));
        }
        self.groups
            .entry((flexible, if flexible { 0 } else { span.len() }))
            .or_default()
            .push((span, contribution));
    }

    pub fn include_baseline(&mut self, row: usize, ascent: LayoutUnit, descent: LayoutUnit) {
        let entry = self.baselines.entry(row).or_default();
        entry.0 = entry.0.max(ascent);
        entry.1 = entry.1.max(descent);
    }

    pub fn needs_definite_pass(&self) -> bool {
        self.basis.is_none() && (self.cyclic_percentages || unit(self.total()) != self.inner)
    }

    pub fn area(&self, range: Range<usize>) -> (i64, LayoutUnit) {
        let start = self.tracks[range.start].start;
        let last = &self.tracks[range.end - 1];
        (start, unit(last.start - start + i64::from(last.base.raw())))
    }

    pub fn positioned_edge(&self, line: i64, start: bool) -> Option<LayoutUnit> {
        let index = usize::try_from(line - self.first).ok()?;
        let end = |track: &Track| track.start + i64::from(track.base.raw());
        let offset = if start {
            self.tracks
                .get(index)
                .map(|track| track.start)
                .or_else(|| self.tracks.last().map(end))
        } else {
            match index.checked_sub(1) {
                Some(track) => self.tracks.get(track).map(end),
                None => self.tracks.first().map(|track| track.start),
            }
        };
        offset.map(unit)
    }

    fn gap_sum(&self) -> i64 {
        i64::from(self.gap.raw()) * self.gap_count as i64
    }

    fn total(&self) -> i64 {
        self.base_sum.raw() + self.gap_sum()
    }

    pub fn step(
        &mut self,
        ctx: &StepContext<'_>,
        axis: usize,
        item_count: usize,
        repeat: &RepeatPlan,
        coverage: Option<&BTreeMap<i64, i64>>,
    ) -> Progress {
        match self.phase {
            Phase::Initialize => {
                if self.counts.is_empty() {
                    self.counts.push([0, 0]);
                }
                if self.index == self.count {
                    self.index = 0;
                    self.phase = Phase::Collect;
                    return Progress::Continue;
                }
                let style = ctx.tree.style(ctx.node);
                let shared = [&style.grid.columns, &style.grid.rows][axis];
                let index = self.first + self.index as i64;
                if let Some(coverage) = coverage {
                    self.covered += coverage.get(&index).copied().unwrap_or_default();
                }
                let explicit = repeat.track(
                    index,
                    shared,
                    style.grid_container.auto_repeat[axis].as_ref(),
                );
                let track = Track::new(
                    index,
                    (repeat.count(shared.len()), explicit),
                    &style.grid_container.auto_tracks[axis],
                    self.basis,
                    ctx.tree.calc_table(),
                );
                let (mut track, mut cyclic_percentage) = match track {
                    Ok(track) => track,
                    Err(error) => return Progress::Refused(LayoutRefusal::InvalidLength(error)),
                };
                if self.covered == 0 && self.fit_range.as_ref().is_some_and(|r| r.contains(&index))
                {
                    track = Track::collapsed();
                    cyclic_percentage = false;
                } else {
                    self.gap_count += usize::from(self.active_count > 0);
                    self.active_count += 1;
                }
                self.cyclic_percentages |= cyclic_percentage;
                let [intrinsic, flex] = self.counts[self.index];
                let fixed = matches!(track.min, Breadth::Fixed(_))
                    && matches!(track.max, Breadth::Fixed(_));
                self.counts.push([
                    intrinsic + usize::from(!fixed),
                    flex + usize::from(matches!(track.max, Breadth::Flex(_))),
                ]);
                self.tracks.push(track);
                self.index += 1;
            }
            Phase::Collect => {
                if self.index < item_count {
                    let index = self.index;
                    self.index += 1;
                    return Progress::Collect(index);
                }
                self.phase = Phase::BaselineContributions;
            }
            Phase::BaselineContributions => {
                if let Some((row, (ascent, descent))) = self.baselines.pop_first() {
                    let size = ascent + descent;
                    self.contribution(
                        row..row + 1,
                        Contribution {
                            minimum: size,
                            explicit_minimum: size,
                            min_content: size,
                            max_content: size,
                        },
                    );
                } else {
                    self.phase = Phase::BeginGroup;
                }
            }
            Phase::BeginGroup => {
                if let Some((key, group)) = self.groups.pop_first() {
                    self.group_key = key;
                    self.group_serial += 1;
                    self.group = group;
                    self.group_index = 0;
                    self.intrinsic_stage = IntrinsicStage::Minimum;
                    self.phase = Phase::Intrinsic;
                } else {
                    self.index = 0;
                    self.phase = Phase::Summarize;
                }
            }
            Phase::Intrinsic => {
                if let Some(spread) = &mut self.spread {
                    if spread.step(&self.tracks, &mut self.planned) {
                        self.spread = None;
                    }
                } else if let Some((range, c)) = self.group.get(self.group_index) {
                    self.group_index += 1;
                    let flexible = self.group_key.0;
                    let target = self.intrinsic_stage.value(
                        *c,
                        self.basis.is_none(),
                        self.basis.is_none() && !self.min_content,
                        range.len() > 1,
                        flexible,
                    );
                    if target > LayoutUnit::ZERO {
                        self.spread = Some(Spread::new(
                            range.clone(),
                            self.intrinsic_stage,
                            target,
                            self.gap,
                            flexible,
                            self.group_serial,
                        ));
                    }
                } else {
                    self.phase = Phase::Commit;
                }
            }
            Phase::Commit => {
                if let Some((index, increase)) = self.planned.pop_first() {
                    self.intrinsic_stage.apply(
                        &mut self.tracks[index],
                        increase,
                        self.group_serial,
                    );
                } else if let Some(stage) = self.intrinsic_stage.next() {
                    self.intrinsic_stage = stage;
                    self.group_index = 0;
                    self.phase = Phase::Intrinsic;
                } else {
                    self.phase = Phase::BeginGroup;
                }
            }
            Phase::Summarize => self.summarize(),
            Phase::Maximize => self.maximize(),
            Phase::Flex => self.flex(),
            Phase::IntrinsicFlex => self.intrinsic_flex(),
            Phase::Expand => self.expand(),
            Phase::Align => {
                if self.index == self.count {
                    self.phase = Phase::Done;
                    return Progress::Done;
                }
                self.position();
            }
            Phase::Done => return Progress::Done,
        }
        Progress::Continue
    }

    fn summarize(&mut self) {
        if let Some(t) = self.tracks.get_mut(self.index) {
            if self.basis.is_none() && !self.min_content {
                t.base = t.limit();
            }
            self.base_sum = self.base_sum.add_unit(t.base);
            self.growth_count += usize::from(t.limit() > t.base);
            self.auto_count += usize::from(t.max == Breadth::Auto);
            if t.weight() > 0 {
                self.fraction.include(Fraction::new(
                    i64::from(t.base.raw()),
                    t.weight().max(ONE_FR),
                ));
            }
            self.index += 1;
            return;
        }
        self.free = self
            .basis
            .map_or(0, |basis| (i64::from(basis.raw()) - self.total()).max(0));
        self.index = 0;
        self.phase = Phase::Maximize;
    }

    fn maximize(&mut self) {
        if self.free == 0 || self.growth_count == 0 {
            self.index = 0;
            if let Some(basis) = self.basis {
                self.find_fr = Some(FindFr::new(
                    0..self.count,
                    i64::from(basis.raw()),
                    self.gap_sum(),
                ));
                self.phase = Phase::Flex;
            } else if self.min_content {
                self.fraction = Fraction::new(0, ONE_FR);
                self.phase = Phase::Expand;
            } else {
                self.phase = Phase::IntrinsicFlex;
            }
            return;
        }
        if self.index == self.count {
            self.free -= self.grown;
            self.grown = 0;
            self.prefix = 0;
            self.distributed = 0;
            self.index = 0;
            self.growth_count = std::mem::take(&mut self.next_growth_count);
            return;
        }
        let t = &mut self.tracks[self.index];
        self.index += 1;
        let room = t.limit() - t.base;
        if room > LayoutUnit::ZERO {
            self.prefix += 1;
            let end = share(self.free, self.prefix, self.growth_count as i128);
            let increase = unit(end - self.distributed).min(room);
            self.distributed = end;
            t.base = t.base + increase;
            self.base_sum = self.base_sum.add_unit(increase);
            self.grown += i64::from(increase.raw());
            self.next_growth_count += usize::from(t.limit() > t.base);
        }
    }

    fn flex(&mut self) {
        let search = self.find_fr.as_mut().unwrap();
        if let Some(fraction) = search.step(&self.tracks) {
            self.find_fr = None;
            self.fraction = fraction;
            self.phase = Phase::Expand;
        }
    }

    fn intrinsic_flex(&mut self) {
        if let Some(search) = &mut self.find_fr {
            if let Some(fraction) = search.step(&self.tracks) {
                self.fraction.include(fraction);
                self.find_fr = None;
            }
        } else if let Some((span, target)) = self.flex_items.pop() {
            let gaps = i64::from(self.gap.raw()) * span.len().saturating_sub(1) as i64;
            self.find_fr = Some(FindFr::new(span, i64::from(target.raw()), gaps));
        } else {
            self.phase = Phase::Expand;
        }
    }

    fn expand(&mut self) {
        if let Some(t) = self.tracks.get_mut(self.index) {
            let weight = t.weight();
            let fraction = self.fraction;
            if weight > 0
                && i128::from(fraction.numerator) * weight
                    >= i128::from(t.base.raw()) * fraction.denominator
            {
                let (prefix, previous) = if self.basis.is_some() {
                    self.fraction_prefix += weight;
                    (self.fraction_prefix, self.fraction_distributed)
                } else {
                    (weight, 0)
                };
                let end = share(fraction.numerator, prefix, fraction.denominator);
                self.fraction_distributed = end;
                let base = unit(end - previous).max(t.base);
                self.base_sum = self.base_sum.add_unit(base - t.base);
                t.base = base;
            }
            self.index += 1;
            return;
        }
        let used = unit(self.total());
        let preferred = self.basis.unwrap_or(used);
        self.inner = if self.ratio_minimum {
            preferred.max(used)
        } else {
            preferred
        }
        .max(self.min)
        .min(self.max);
        self.free = i64::from(self.inner.raw()) - self.total();
        self.index = 0;
        self.offset = 0;
        self.prefix = 0;
        self.distributed = 0;
        self.phase = Phase::Align;
    }

    fn position(&mut self) {
        let index = self.active_index as i128;
        let count = self.active_count as i128;
        let active = !self.tracks[self.index].collapsed;
        if active && self.active_index > 0 {
            self.offset += i64::from(self.gap.raw());
        }
        let positive = self.free.max(0);
        let spacing = match self.align {
            ContentAlign::End => self.free,
            ContentAlign::Center => self.free.div_euclid(2),
            ContentAlign::Between if count > 1 => share(positive, index, count - 1),
            ContentAlign::Around if count > 0 => share(positive, index * 2 + 1, count * 2),
            ContentAlign::Evenly => share(positive, index + 1, count + 1),
            _ => 0,
        };
        let track = &mut self.tracks[self.index];
        track.start = self.offset + spacing;
        if self.align == ContentAlign::Stretch && track.max == Breadth::Auto && positive > 0 {
            self.prefix += 1;
            let end = share(positive, self.prefix, self.auto_count as i128);
            track.base = track.base + unit(end - self.distributed);
            self.distributed = end;
        }
        self.offset += i64::from(track.base.raw());
        self.active_index += usize::from(active);
        self.index += 1;
    }
}
