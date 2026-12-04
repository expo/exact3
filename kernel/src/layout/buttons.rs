//! Native button measurement before publication.

#[path = "buttons_index.rs"]
mod index;
use super::*;
use crate::{ButtonMeasure, ButtonMeasureRequest, PropId};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u32)]
pub(super) enum ButtonCheck {
    Retry,
    Compare,
    Refresh,
}

type Checks = IdMap<NodeId, u32>;
const UNMEASURED: u32 = u32::MAX;

#[derive(Clone, Default)]
pub(super) struct ButtonWork {
    controls: IdMap<NodeId, u32>,
    pending: Checks,
    index: index::Index,
    pub(super) dirty: IdSet<NodeId>,
    // A hidden ancestor or a separate engine root owns work until it is laid out.
    parked: Checks,
    groups: Vec<(NodeId, Checks)>,
    parked_on: IdMap<NodeId, NodeId>,
    context: Option<RequestContext>,
    epoch: Option<u64>,
    records: Vec<(NodeId, ButtonRecord)>,
    widths_changed: IdSet<NodeId>,
}

impl ButtonWork {
    fn remove(&mut self, node: NodeId, slot: u32) {
        if let Some(index) = self.controls.remove(&node) {
            self.index.remove(node, slot);
            self.unpark(node);
            self.pending.remove(&node);
            self.widths_changed.remove(&node);
            if index != UNMEASURED {
                self.records.swap_remove(index as usize);
                if let Some((moved, _)) = self.records.get(index as usize) {
                    *self
                        .controls
                        .get_mut(moved)
                        .expect("button record has an index") = index;
                }
            }
        }
        self.dirty.remove(&node);
        self.wake(node);
    }

    #[cold]
    #[inline(never)]
    fn register(&mut self, arena: &NodeArena, slot: u32, node: NodeId) {
        if let std::collections::hash_map::Entry::Vacant(entry) = self.controls.entry(node) {
            entry.insert(UNMEASURED);
            self.index.insert(node, arena, slot);
            self.queue(node, ButtonCheck::Refresh);
        }
    }

    fn record(&self, node: NodeId) -> Option<&ButtonRecord> {
        let index = *self.controls.get(&node)?;
        self.records.get(index as usize).map(|(_, r)| r)
    }

    fn place_record(&mut self, node: NodeId, index: &mut u32, record: ButtonRecord) {
        if let Some((_, held)) = self.records.get_mut(*index as usize) {
            *held = record;
        } else {
            *index = u32::try_from(self.records.len()).expect("button records fit in u32");
            self.records.push((node, record));
            *self
                .controls
                .get_mut(&node)
                .expect("button record has an index") = *index;
        }
    }

    #[cold]
    #[inline(never)]
    fn wake(&mut self, scope: NodeId) {
        let Some(index) = self.parked.remove(&scope) else {
            return;
        };
        let (_, checks) = self.groups.swap_remove(index as usize);
        if let Some((moved, _)) = self.groups.get(index as usize) {
            *self
                .parked
                .get_mut(moved)
                .expect("parked scope has an index") = index;
        }
        for (node, check) in checks {
            self.parked_on.remove(&node);
            merge_check(&mut self.pending, node, check);
        }
    }

    fn park(&mut self, scope: NodeId, node: NodeId, check: u32) {
        let index = *self.parked.entry(scope).or_insert_with(|| {
            let index = u32::try_from(self.groups.len()).expect("parked scopes fit in u32");
            self.groups.push((scope, Checks::default()));
            index
        });
        self.parked_on.insert(node, scope);
        merge_check(&mut self.groups[index as usize].1, node, check);
    }

    #[cold]
    #[inline(never)]
    fn unpark(&mut self, node: NodeId) -> Option<u32> {
        let scope = self.parked_on.remove(&node)?;
        let index = self.parked[&scope] as usize;
        let checks = &mut self.groups[index].1;
        let check = checks.remove(&node);
        if checks.is_empty() {
            self.wake(scope);
        }
        check
    }

    #[cfg(test)]
    pub(super) fn record_count(&self) -> usize {
        self.records.len()
    }

    #[cfg(test)]
    pub(super) fn scratch_capacity(&self) -> usize {
        self.dirty.capacity() + self.widths_changed.capacity()
    }

    fn queue(&mut self, node: NodeId, check: ButtonCheck) {
        merge_check(&mut self.pending, node, check as u32);
    }

    pub(super) fn layout_leaf(
        &mut self,
        node: NodeId,
        inputs: LayoutInput,
        arena: &NodeArena,
        slot: Option<u32>,
    ) -> Option<(&mut ButtonRecord, &mut Checks)> {
        let index = *self.controls.get(&node)?;
        let (_, record) = self.records.get_mut(index as usize)?;
        if !slot.is_some_and(|slot| arena.is_native_button(slot)) {
            return None;
        }
        // A size probe can run even when the final layout is a cache hit.
        if inputs.run_mode == crate::solver::tree::RunMode::PerformLayout
            && record.parent_width != inputs.parent_size.width
        {
            record.parent_width = inputs.parent_size.width;
            self.widths_changed.insert(node);
        }
        Some((record, &mut self.pending))
    }
}

pub(super) fn merge_check(pending: &mut Checks, node: NodeId, check: u32) {
    let held = pending.entry(node).or_insert(check);
    *held = (*held).max(check);
}

#[derive(Clone)]
struct RequestContext {
    env: crate::Env,
    revision: u64,
    root_font: f32,
    bold: bool,
    language: String,
    system_stacks: Vec<bool>,
}

impl RequestContext {
    fn new(arena: &NodeArena, revision: u64) -> Self {
        Self {
            env: arena.env().clone(),
            revision,
            root_font: arena.root_font_size(),
            bold: arena.bold_text,
            language: arena.document_language.clone(),
            system_stacks: arena.system_stacks.clone(),
        }
    }

    fn matches(&self, arena: &NodeArena, revision: u64) -> bool {
        self.revision == revision
            && self.env == *arena.env()
            && self.root_font == arena.root_font_size()
            && self.bold == arena.bold_text
            && self.language == arena.document_language
            && (!arena.bold_text || self.system_stacks == arena.system_stacks)
    }
}

#[derive(Clone)]
pub(super) struct ButtonRecord {
    env: crate::Env,
    request: ButtonMeasureRequest,
    // The face/style is held once. Offers retain only resolved geometry and size.
    answers: Vec<(ButtonOffer, Option<ButtonMeasure>)>,
    parent_width: Option<f32>,
    evicted: bool,
    pub(super) provisional: bool,
    supported: bool,
}

#[derive(Clone, Copy, PartialEq)]
struct ButtonOffer {
    width: AxisOffer,
    parent_width: Option<f32>,
    width_basis: f32,
    height_basis: f32,
}

impl ButtonOffer {
    fn natural(parent_width: Option<f32>) -> Self {
        Self {
            width: AxisOffer::MaxContent,
            parent_width,
            width_basis: 0.0,
            height_basis: 0.0,
        }
    }
}

fn request(arena: &NodeArena, slot: u32) -> ButtonMeasureRequest {
    ButtonMeasureRequest {
        face: arena.press_face(slot).expect("button"),
        style: arena.button_face_style_unresolved(slot).expect("button"),
        button_style: arena
            .props(slot)
            .str(PropId::ButtonStyle)
            .map(str::to_owned),
        width: AxisOffer::MaxContent,
    }
}

impl ButtonRecord {
    #[inline(never)]
    fn answer(
        &mut self,
        measurer: &mut dyn TextMeasurer,
        offer: ButtonOffer,
    ) -> Option<ButtonMeasure> {
        if let Some((_, answer)) = self.answers.iter().find(|(held, _)| *held == offer) {
            return *answer;
        }
        let mut request = self.request.clone();
        request.width = offer.width;
        request.style.resolve_geometry(
            &self.env,
            offer.parent_width,
            Frame {
                width: offer.width_basis,
                height: offer.height_basis,
                ..Frame::default()
            },
        );
        let answer = measurer.button_measure(&request);
        self.provisional |= answer.is_some_and(|a| a.provisional);
        if answer.is_none_or(|a| a.is_valid() && !a.provisional) {
            if self.answers.len() == LEAF_OFFERS {
                self.answers.remove(0);
                self.evicted = true;
            }
            self.answers.push((offer, answer));
        }
        answer
    }
}

impl LayoutTree {
    pub(crate) fn button_containing_width(&self, node: NodeId) -> Option<Option<f32>> {
        self.button_work
            .as_ref()?
            .record(node)
            .map(|r| r.parent_width)
    }

    pub(super) fn index_mapped_buttons(&mut self, arena: &NodeArena) {
        if self.button_work.is_some() || !arena.has_type(NodeType::Control) {
            return;
        }
        let mut work = None;
        for (&node, &slot) in &self.slots {
            if arena.is_native_button(slot) {
                let work: &mut Box<ButtonWork> = work.get_or_insert_with(Default::default);
                work.register(arena, slot, node);
            }
        }
        self.button_work = work;
    }

    pub(super) fn observe_button_kind(&mut self, arena: &NodeArena, slot: u32, node: NodeId) {
        if arena.is_native_button(slot) {
            self.button_work
                .get_or_insert_with(Default::default)
                .register(arena, slot, node);
        } else if self
            .button_work
            .as_ref()
            .is_some_and(|w| w.controls.contains_key(&node))
        {
            self.remove_button(node);
            self.mark_dirty(node);
        }
    }

    pub(super) fn remove_button(&mut self, node: NodeId) {
        if let Some(work) = &mut self.button_work {
            if let Some(&slot) = self.slots.get(&node) {
                work.remove(node, slot);
            }
            if work.controls.is_empty() {
                self.button_work = None;
            }
        }
    }

    pub(crate) fn button_epoch(&self) -> Option<u64> {
        self.button_work.as_ref()?.epoch
    }

    pub(crate) fn replace_button_epoch(&mut self, epoch: u64) -> Option<u64> {
        self.button_work.as_mut()?.epoch.replace(epoch)
    }

    pub(crate) fn invalidate_button_inputs(&mut self) {
        if let Some(work) = &mut self.button_work {
            work.context = None;
        }
    }

    pub(crate) fn observe_button_edit(&mut self, arena: &NodeArena, slot: u32) {
        let Some(work) = &mut self.button_work else {
            return;
        };
        let own = arena.taffy(slot);
        for node in work
            .index
            .observe(arena, slot)
            .into_iter()
            .flatten()
            .copied()
            .filter(|node| Some(*node) != own)
        {
            merge_check(&mut work.pending, node, ButtonCheck::Compare as u32);
        }
        compare_button_ancestors(&mut work.pending, arena, slot);
    }

    pub(crate) fn button_reads_edit(&self, arena: &NodeArena, slot: u32) -> bool {
        self.button_work.as_ref().is_some_and(|work| {
            work.index.source_changed(arena, slot)
                || std::iter::successors(Some(slot), |&s| arena.parent(s))
                    .any(|s| arena.is_native_button(s))
        })
    }

    pub(super) fn wake_button_scope(&mut self, node: NodeId, display: crate::solver::Display) {
        if let Some(work) = self
            .button_work
            .as_mut()
            .filter(|work| !work.parked.is_empty())
        {
            if display != crate::solver::Display::None
                && self
                    .taffy
                    .style(node)
                    .is_ok_and(|before| before.display == crate::solver::Display::None)
            {
                work.wake(node);
            }
        }
    }

    #[cold]
    #[inline(never)]
    pub(super) fn button_children_changing(
        &mut self,
        arena: &NodeArena,
        slot: u32,
        parent: NodeId,
        children: &[NodeId],
    ) {
        let Some(work) = &mut self.button_work else {
            return;
        };
        let incoming = children
            .iter()
            .copied()
            .filter(|&n| self.taffy.parent(n) != Some(parent));
        let outgoing = work.index.has(slot).then(|| self.taffy.child_ids(parent));
        let outgoing = outgoing.into_iter().flatten().filter(|n| {
            self.slots
                .get(n)
                .is_some_and(|&s| arena.parent(s) != Some(slot) || arena.blocks.holds(s))
        });
        for child in incoming.chain(outgoing) {
            if let Some(&source) = self.slots.get(&child) {
                for node in work.index.moved(arena, source) {
                    work.unpark(node);
                    work.queue(node, ButtonCheck::Compare);
                }
            }
        }
    }

    pub(crate) fn button_measure_changed(
        &self,
        root: NodeId,
        arena: &NodeArena,
        measurer: &dyn TextMeasurer,
    ) -> bool {
        self.button_work.as_ref().is_some_and(|work| {
            !work.pending.is_empty()
                || !work.dirty.is_empty()
                || work
                    .context
                    .as_ref()
                    .is_none_or(|ctx| !ctx.matches(arena, measurer.measure_revision()))
                || work.parked.contains_key(&root)
                    && self
                        .taffy
                        .style(root)
                        .is_ok_and(|style| style.display != crate::solver::Display::None)
        })
    }

    pub(super) fn prepare_buttons(
        &mut self,
        root: NodeId,
        arena: &NodeArena,
        measurer: &mut dyn TextMeasurer,
    ) -> Result<(), LayoutError> {
        #[cfg(test)]
        {
            self.probes.button_probes = 0;
            self.probes.button_slots = 0;
            self.probes.button_matches = 0;
            self.probes.button_clears = 0;
        }
        let Some(work) = &mut self.button_work else {
            return Ok(());
        };
        let root_visible = self
            .taffy
            .style(root)
            .is_ok_and(|style| style.display != crate::solver::Display::None);
        if root_visible {
            work.wake(root);
        }
        let mut pending = std::mem::take(&mut work.pending);
        for node in std::mem::take(&mut work.dirty) {
            if let Some(&slot) = self.slots.get(&node) {
                compare_button_ancestors(&mut pending, arena, slot);
            }
        }
        let revision = measurer.measure_revision();
        let refresh = work
            .context
            .as_ref()
            .is_none_or(|ctx| !ctx.matches(arena, revision));
        if refresh {
            work.context = Some(RequestContext::new(arena, revision));
            work.parked_on.clear();
            work.parked.clear();
            work.groups.clear();
            pending.clear();
            pending.extend(
                work.controls
                    .keys()
                    .map(|&node| (node, ButtonCheck::Refresh as u32)),
            );
        }
        #[cfg(test)]
        if self.probes.clear_all_buttons || self.probes.always_retry_declined {
            for &node in work.controls.keys() {
                merge_check(&mut pending, node, ButtonCheck::Retry as u32);
            }
        }
        for (node, check) in pending {
            let work = self.button_work.as_ref().unwrap();
            let Some(&index) = work.controls.get(&node) else {
                continue;
            };
            #[cfg(test)]
            {
                self.probes.button_slots += 1;
                if self.probes.forget_touched_button && check >= ButtonCheck::Compare as u32 {
                    continue;
                }
            }
            let slot = self.slots[&node];
            let mut scope = node;
            while scope != root
                && self
                    .taffy
                    .style(scope)
                    .is_ok_and(|s| s.display != crate::solver::Display::None)
            {
                let Some(parent) = self.taffy.parent(scope) else {
                    break;
                };
                scope = parent;
            }
            let check = if work.parked_on.contains_key(&node) {
                let work = self.button_work.as_mut().unwrap();
                check.max(work.unpark(node).expect("parked button has a check"))
            } else {
                check
            };
            if scope != root || !root_visible {
                self.button_work.as_mut().unwrap().park(scope, node, check);
                continue;
            }
            let work = self.button_work.as_ref().unwrap();
            let previous = work.records.get(index as usize).map(|(_, record)| record);
            let inputs = if check >= ButtonCheck::Compare as u32 || previous.is_none() {
                let next = request(arena, slot);
                let env = arena.env_of(slot);
                #[cfg(test)]
                if check == ButtonCheck::Compare as u32 {
                    self.probes.button_matches += usize::from(previous.is_some());
                }
                (check == ButtonCheck::Refresh as u32
                    || previous.is_none_or(|record| record.request != next || record.env != *env))
                .then(|| (next, env.into_owned()))
            } else {
                None
            };
            #[cfg(test)]
            let force = self.probes.clear_all_buttons
                || self.probes.always_retry_declined && previous.is_some_and(|r| !r.supported);
            #[cfg(not(test))]
            let force = false;
            if inputs.is_some() || force || previous.is_some_and(|r| r.provisional) {
                self.prepare_button(arena, measurer, node, slot, index, inputs)?;
            }
        }
        Ok(())
    }

    #[cold]
    #[inline(never)]
    fn prepare_button(
        &mut self,
        arena: &NodeArena,
        measurer: &mut dyn TextMeasurer,
        node: NodeId,
        slot: u32,
        mut index: u32,
        inputs: Option<(ButtonMeasureRequest, crate::Env)>,
    ) -> Result<(), LayoutError> {
        let work = self.button_work.as_mut().unwrap();
        let previous = work.records.get(index as usize).map(|(_, record)| record);
        let was_supported = previous.is_some_and(|r| r.supported);
        let was_provisional = previous.is_some_and(|r| r.provisional);
        let was_evicted = previous.is_some_and(|r| r.evicted);
        let first_request = previous.is_none();
        #[cfg(test)]
        if self.probes.never_retry_declined && previous.is_some() && !was_supported {
            return Ok(());
        }
        let previous_width = previous
            .map(|r| r.parent_width)
            .or_else(|| arena.button_bases.get(&slot).copied());
        let parent_width = previous_width.flatten();
        let natural = ButtonOffer::natural(parent_width);
        let mut prior = [None; LEAF_OFFERS];
        if let Some((_, previous)) = work.records.get_mut(index as usize) {
            if !was_supported && !was_evicted {
                for (copy, &(offer, _)) in prior.iter_mut().zip(&previous.answers) {
                    *copy = Some(offer);
                }
            }
            previous.answers.clear();
            previous.evicted = false;
            previous.provisional = false;
            previous.supported = false;
            if let Some((request, env)) = inputs {
                previous.request = request;
                previous.env = env;
            }
        } else {
            let (request, env) = inputs.expect("new button has measure inputs");
            work.place_record(
                node,
                &mut index,
                ButtonRecord {
                    env,
                    request,
                    answers: Vec::with_capacity(LEAF_OFFERS),
                    parent_width,
                    evicted: false,
                    provisional: false,
                    supported: false,
                },
            );
            if previous_width.is_none() {
                work.widths_changed.insert(node);
            }
        }
        let record = &mut work.records[index as usize].1;
        #[cfg(test)]
        {
            self.probes.button_probes += 1;
        }
        for offer in std::iter::once(natural)
            .chain(prior.into_iter().flatten().filter(|&old| old != natural))
        {
            let answer = record.answer(measurer, offer);
            if answer.is_some_and(|a| !a.is_valid()) {
                return Err(LayoutError::InvalidButtonMeasure(arena.local_id(slot)));
            }
            record.supported |= answer.is_some();
        }
        self.provisional_chrome |= record.provisional;
        record.provisional |= was_provisional && !record.supported;
        // Only repeated declines with complete offer coverage prove the
        // existing intrinsic fallback still holds.
        let clear = first_request || was_supported || was_evicted || record.supported;
        if record.provisional {
            work.queue(node, ButtonCheck::Retry);
        }
        #[cfg(test)]
        let clear = (clear && !self.probes.skip_button_clear) || self.probes.clear_all_buttons;
        if clear {
            #[cfg(test)]
            {
                self.probes.button_clears += 1;
            }
            self.mark_dirty(node);
        }
        Ok(())
    }

    pub(super) fn publish_button_widths(&mut self, arena: &mut NodeArena) {
        #[cfg(test)]
        {
            self.probes.button_width_writes = 0;
        }
        let Some(work) = &mut self.button_work else {
            return;
        };
        for node in std::mem::take(&mut work.widths_changed) {
            let slot = self.slots[&node];
            let index = work.controls[&node];
            let width = work.records[index as usize].1.parent_width;
            if arena.button_bases.get(&slot) == Some(&width) {
                continue;
            }
            #[cfg(test)]
            if self.probes.skip_button_width_write && arena.button_bases.contains_key(&slot) {
                continue;
            }
            #[cfg(test)]
            {
                self.probes.button_width_writes += 1;
            }
            arena.button_bases.insert(slot, width);
        }
    }
}

#[inline(never)]
fn compare_button_ancestors(pending: &mut Checks, arena: &NodeArena, slot: u32) {
    let mut at = Some(slot);
    while let Some(slot) = at {
        if arena.is_native_button(slot) {
            if let Some(node) = arena.taffy(slot) {
                merge_check(pending, node, ButtonCheck::Compare as u32);
            }
        }
        at = arena.parent(slot);
    }
}

/// The host sizes a border box; Taffy's callback sizes its content box.
/// Geometry is resolved against the containing block, never the button offer.
pub(super) fn measure(
    record: &mut ButtonRecord,
    parent_width: Option<f32>,
    measurer: &mut dyn TextMeasurer,
    known: Size<Option<f32>>,
    space: Size<AvailableSpace>,
    inset: crate::solver::Rect<f32>,
) -> Option<ButtonMeasure> {
    let horizontal = inset.left + inset.right;
    let width = known.width.map_or_else(
        || match space.width {
            AvailableSpace::Definite(w) => AxisOffer::Definite(w + horizontal),
            AvailableSpace::MinContent => AxisOffer::MinContent,
            AvailableSpace::MaxContent => AxisOffer::MaxContent,
        },
        |w| AxisOffer::Definite(w + horizontal),
    );
    let offer = ButtonOffer {
        width,
        parent_width,
        width_basis: known.width.map_or(0.0, |w| w + horizontal),
        height_basis: known.height.map_or(0.0, |h| h + inset.top + inset.bottom),
    };
    let answer = record.answer(measurer, offer);
    record.supported |= answer.is_some();
    answer
}

impl crate::style::wide::Colors for ButtonRecord {
    fn colors(&self, m: &mut crate::style::wide::WideMark) {
        let style = &self.request.style;
        style.title.colors(m);
        style.subtitle.colors(m);
        style.symbol.colors(m);
        style.button.colors(m);
    }
}

impl LayoutTree {
    /// Mark the colours its button records hold.
    pub(crate) fn wide_colors(&self, m: &mut crate::style::wide::WideMark) {
        use crate::style::wide::Colors;
        if let Some(work) = &self.button_work {
            for (_, record) in &work.records {
                record.colors(m);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Host(usize);
    impl TextMeasurer for Host {
        fn measure(&mut self, _: &crate::TextMeasureRequest<'_>) -> TextMetrics {
            TextMetrics::default()
        }
        fn button_measure(&mut self, r: &ButtonMeasureRequest) -> Option<ButtonMeasure> {
            self.0 += 1;
            Some(ButtonMeasure {
                width: match r.width {
                    AxisOffer::Definite(w) => w,
                    _ => 100.0,
                },
                height: 30.0,
                provisional: false,
            })
        }
    }
    #[test]
    fn cached_offers_keep_constant_allocation_and_compact_storage() {
        let mut kernel = crate::Kernel::with_monospace();
        kernel
            .apply(
                0,
                1,
                &[
                    crate::Op::CreateView {
                        id: 1,
                        node_type: NodeType::Control,
                    },
                    crate::Op::SetProp {
                        id: 1,
                        prop: PropId::Type,
                        value: crate::PropValue::Str("button".into()),
                    },
                ],
            )
            .unwrap();
        let arena = kernel.node(1).unwrap().arena;
        let slot = arena.slot_of(1).unwrap();
        let mut record = ButtonRecord {
            env: arena.env_of(slot).into_owned(),
            request: request(arena, slot),
            answers: Vec::with_capacity(LEAF_OFFERS),
            parent_width: None,
            evicted: false,
            provisional: false,
            supported: true,
        };
        let mut host = Host(0);
        let offer = ButtonOffer::natural(None);
        let first = record.answer(&mut host, offer);
        assert!(first.is_some());
        assert_eq!(host.0, 1);
        assert_eq!(record.answer(&mut host, offer), first);
        assert_eq!(host.0, 1, "an unchanged offer does not call the host again");
        let capacity = record.answers.capacity();
        for width in 1..=LEAF_OFFERS * 2 {
            record.answer(
                &mut host,
                ButtonOffer {
                    width: AxisOffer::Definite(width as f32),
                    ..offer
                },
            );
        }
        assert!(
            std::mem::size_of_val(record.answers.as_slice()) <= LEAF_OFFERS * 64,
            "offers must not retain a full face/style record: {} bytes",
            std::mem::size_of_val(record.answers.as_slice())
        );
        assert_eq!(
            record.answers.capacity(),
            capacity,
            "offers must not grow the allocation"
        );
    }
}
