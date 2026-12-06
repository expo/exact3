//! The host seam over the kernel (LLP 1172.023.000 R13, R14).
#![cfg_attr(exact_core_no_std, no_std)]
#![forbid(unsafe_code)]
extern crate alloc;
#[cfg(exact_core_no_std)]
use alloc::{string::String, vec::Vec};
#[cfg(not(exact_core_no_std))]
mod canonical;
#[cfg(not(exact_core_no_std))]
pub use canonical::CanonicalHost;
#[cfg(not(exact_core_no_std))]
mod web_entry;
use exact_engine_api::*;
#[cfg(not(exact_core_no_std))]
use exact_kernel::{AxisOffer, Kernel, TextMeasureRequest, TextMeasurer, TextMetrics};
#[cfg(not(exact_core_no_std))]
use exact_scene::{
    live_target, AdmissionCheck, Facts, InputBindings, LiveCoverage, LiveInput, Observed, Phase,
    Producer, Revision, Tables, Target,
};
#[cfg(not(exact_core_no_std))]
use std::{cell::RefCell, collections::BTreeMap, rc::Rc, sync::Arc};

pub fn valid(v: Viewport) -> bool {
    [v.width, v.height, v.font]
        .into_iter()
        .all(|n| n.is_finite() && n > 0.)
}
#[cfg(not(exact_core_no_std))]
pub struct Measure(pub Rc<dyn Platform>);
#[cfg(not(exact_core_no_std))]
impl TextMeasurer for Measure {
    fn measure(&mut self, r: &TextMeasureRequest<'_>) -> TextMetrics {
        let text: String = r.runs.iter().map(|r| r.text.as_ref()).collect();
        let width = match r.width {
            AxisOffer::Definite(w) => w,
            AxisOffer::MinContent => 0.,
            AxisOffer::MaxContent => f32::INFINITY,
        };
        let m = self.0.measure(&text, r.runs[0].style.font_size, width);
        TextMetrics {
            width: m.width,
            height: m.height,
            first_baseline: Some(m.baseline),
            pending: false,
        }
    }
}
/// How a host makes its next revision. Each is linked only where it is named, so an app pays
/// for the one its registry selects (LLP 1172.023.000 R11).
#[cfg(not(exact_core_no_std))]
pub type Publish = fn(&mut Host, &Kernel, &Facts) -> Result<Option<Revision>, String>;
/// From the kernel's change receipts, at a cost that follows the change (R7).
#[cfg(not(exact_core_no_std))]
pub const RECEIPTS: Publish = |h, k, f| h.scene.publish_keeping(k, f, &h.composing);
/// The settled kernel's walk, compared with what the consumer acknowledged (R6): the same
/// revisions, at a cost that follows the screen.
#[cfg(not(exact_core_no_std))]
pub const WALK: Publish = |h, k, f| h.walk(k, f).and_then(|t| h.scene.walked(t));
/// [`RECEIPTS`], with the list row roots the engine paired (LLP 1078): installing it turns
/// pairing on, and a product without a list links none of the pairing.
#[cfg(not(exact_core_no_std))]
pub const ROW_PAIRS: Publish = |h, k, f| h.scene.publish_paired(k.ask_pairs(), f, &h.composing);
#[cfg(not(exact_core_no_std))]
type ScrollProjection =
    fn(&Admission, &exact_scene::Snapshot, Node, Option<u32>, &Kernel, &Facts) -> bool;

#[cfg(not(exact_core_no_std))]
#[derive(Debug)]
pub struct Host {
    session: u64,
    scene: Producer,
    publish: Publish,
    flight: bool,
    composing: BTreeMap<Node, (u32, u32, String)>,
    input: RefCell<Admission>,
    scroll_projection: Option<ScrollProjection>,
    walk_coverage: bool,
    #[cfg(exact_native)]
    dialog_popovers: Option<fn(&Kernel, &exact_kernel::NodeRef<'_>) -> (bool, Option<u32>)>,
    #[cfg(debug_assertions)]
    stamp_checks: std::cell::Cell<usize>,
    #[cfg(all(exact_native, debug_assertions))]
    input_work: std::cell::Cell<[usize; 2]>,
}
#[cfg(not(exact_core_no_std))]
#[derive(Debug, Default)]
struct Admission {
    stamp: Option<(Arc<()>, u64, u64)>,
    published_epoch: Option<u64>,
    publishable: bool,
    authored_inert: bool,
    mounted_only: bool,
    native_scroll_headers: bool,
    #[cfg(all(exact_native, debug_assertions))]
    authored_reads: usize,
    bindings: Option<Box<dyn LiveCoverage>>,
}

#[cfg(not(exact_core_no_std))]
impl Admission {
    fn since(&self, kernel: &Kernel) -> Option<u64> {
        self.kernel_epoch(kernel).and(self.published_epoch)
    }

    fn kernel_epoch(&self, kernel: &Kernel) -> Option<u64> {
        let (domain, incarnation, epoch) = self.stamp.as_ref()?;
        (*incarnation == kernel.incarnation()
            && Arc::ptr_eq(domain, kernel.arena().allocation_stamp().0))
        .then_some(*epoch)
    }

    fn authored(&mut self, kernel: &Kernel) -> bool {
        let before = self.kernel_epoch(kernel);
        if before != Some(kernel.epoch()) {
            if before.is_none() {
                self.published_epoch = None;
            }
            self.authored_inert = kernel.has_prop(exact_kernel::PropId::Inert);
            #[cfg(all(exact_native, debug_assertions))]
            {
                self.authored_reads += 1;
            }
            self.stamp = Some((
                kernel.arena().allocation_stamp().0.clone(),
                kernel.incarnation(),
                kernel.epoch(),
            ));
        }
        self.authored_inert
    }

    fn live_bindings(&self) -> Option<&dyn LiveCoverage> {
        self.bindings.as_deref().filter(|_| !self.mounted_only)
    }

    #[inline]
    fn retain(&mut self, kernel: &Kernel, facts: &Facts, check: AdmissionCheck) {
        let mounted = matches!(check, AdmissionCheck::Mounted);
        let first = matches!(check, AdmissionCheck::Published { .. });
        let kernel_since = self.kernel_epoch(kernel);
        let since = if mounted || first {
            kernel_since
        } else {
            self.since(kernel)
        };
        let epoch = kernel.epoch();
        let authored_inert = self.authored(kernel);
        let refresh = since != Some(epoch) || first;
        if !refresh && !facts.routes_changed {
            return;
        }
        let facts = Facts {
            authored_inert: Some(authored_inert),
            ..*facts
        };
        if let Some(bindings) = &mut self.bindings {
            let publishable = if !refresh {
                None
            } else if mounted || self.mounted_only {
                if kernel_since != Some(epoch) {
                    bindings.retain(kernel, &facts, kernel_since, AdmissionCheck::Mounted);
                }
                None
            } else {
                Some(bindings.retain(kernel, &facts, since, check))
            };
            bindings.retain_scroll_coverage(&facts);
            if let Some(publishable) = publishable {
                self.remember(epoch, publishable);
                return;
            }
        }
        match check {
            AdmissionCheck::Committed | AdmissionCheck::Mounted => {}
            AdmissionCheck::Published { .. } => self.remember(epoch, true),
            AdmissionCheck::Walked { publishable } => self.remember(epoch, publishable),
        }
    }

    fn remember(&mut self, epoch: u64, publishable: bool) {
        self.publishable = publishable;
        self.published_epoch = Some(epoch);
    }
}

#[cfg(not(exact_core_no_std))]
impl Host {
    pub fn new(session: u64) -> Result<Self, String> {
        let mut host = Self::unrouted(session, RECEIPTS)?;
        host.use_walk_coverage();
        Ok(host)
    }
    pub fn publishing(session: u64, publish: Publish) -> Result<Self, String> {
        let mut host = Self::unrouted(session, publish)?;
        host.select_input_bindings();
        Ok(host)
    }
    #[doc(hidden)]
    pub fn unrouted(session: u64, publish: Publish) -> Result<Self, String> {
        Ok(Self {
            session,
            scene: Producer::new(session, 1)?,
            publish,
            flight: false,
            composing: BTreeMap::new(),
            input: Default::default(),
            scroll_projection: None,
            walk_coverage: false,
            #[cfg(exact_native)]
            dialog_popovers: None,
            #[cfg(debug_assertions)]
            stamp_checks: Default::default(),
            #[cfg(all(exact_native, debug_assertions))]
            input_work: Default::default(),
        })
    }
    #[doc(hidden)]
    pub fn select_input_bindings(&mut self) {
        let admission = self.input.get_mut();
        admission.bindings = Some(Box::<InputBindings>::default());
        admission.published_epoch = None;
        admission.mounted_only = false;
        self.walk_coverage = false;
    }
    #[doc(hidden)]
    /// A scroll-only entry reader supplied by the checked router.
    pub fn select_scroll_bindings(&mut self) {
        let state = self.input.get_mut();
        if state.bindings.is_none() {
            state.bindings = Some(Box::<InputBindings>::default());
            state.mounted_only = true;
        }
    }
    #[doc(hidden)]
    /// Install scroll admission with local header reads for a routerless native plan.
    pub fn select_scroll_admission(&mut self, native_headers: bool) {
        self.scroll_projection = Some(Self::mounted_scroll);
        let state = self.input.get_mut();
        state.native_scroll_headers = native_headers && state.bindings.is_none();
        if let Some(bindings) = &mut state.bindings {
            bindings.select_scroll_coverage();
        }
    }
    #[doc(hidden)]
    pub fn use_walk_coverage(&mut self) {
        self.walk_coverage = true;
    }

    /// Retain live input facts after a settled kernel commit.
    pub fn retain(&mut self, kernel: &Kernel) {
        self.retain_with(kernel, &Facts::default());
    }

    pub fn retain_with(&mut self, kernel: &Kernel, facts: &Facts) {
        #[cfg(exact_native)]
        let facts = &self.dialog_facts(*facts);
        self.composing
            .retain(|&node, (g, ..)| kernel.node(node).is_some_and(|n| n.key.generation == *g));
        let check =
            if self.scene.snapshot().header.revision == 0 || self.input.get_mut().mounted_only {
                AdmissionCheck::Mounted
            } else {
                AdmissionCheck::Committed
            };
        self.input.get_mut().retain(kernel, facts, check);
    }

    /// A later phase can refuse after changing the kernel without a receipt.
    #[doc(hidden)]
    pub fn forget_input_stamp(&mut self) {
        let admission = self.input.get_mut();
        admission.stamp = None;
        admission.published_epoch = None;
    }

    fn stale(&self, state: &Admission, kernel: &Kernel, _facts: &Facts) -> bool {
        let stale = state.since(kernel) != Some(kernel.epoch());
        #[cfg(debug_assertions)]
        if state.live_bindings().is_some() {
            if _facts.input_seed == Facts::STALE_BINDINGS {
                return false;
            }
            if !stale {
                self.stamp_checks.update(|count| count + 1);
            }
        }
        stale
    }

    #[cold]
    fn current(&self, kernel: &Kernel, facts: &Facts, refresh: bool) -> Result<Producer, String> {
        #[cfg(exact_native)]
        let facts = &self.dialog_facts(*facts);
        let mut current = Producer::new(self.session, 1)?;
        #[cfg(debug_assertions)]
        let previous = self.input.borrow().authored_inert;
        let authored = self.input.borrow_mut().authored(kernel);
        let facts = Facts {
            authored_inert: Some(authored),
            ..*facts
        };
        let result = self.walk(kernel, &facts).and_then(|tables| {
            #[cfg(all(exact_native, debug_assertions))]
            let tables = self.count_temporary_build(tables);
            current.walked(tables)
        });
        if refresh {
            let mut state = self.input.borrow_mut();
            state.retain(
                kernel,
                &facts,
                AdmissionCheck::Walked {
                    publishable: result.is_ok(),
                },
            );
            #[cfg(debug_assertions)]
            if facts.input_seed == Facts::STALE_AUTHORED_INERT {
                state.authored_inert = previous;
            }
        }
        result.map(|_| current)
    }

    #[cfg(debug_assertions)]
    pub fn binding_stamp_checks(&self) -> usize {
        self.stamp_checks.get()
    }
    pub fn walk(&self, kernel: &Kernel, facts: &Facts) -> Result<Tables, String> {
        #[cfg(exact_native)]
        let facts = &self.dialog_facts(*facts);
        #[cfg(all(exact_native, debug_assertions))]
        self.count_walk();
        let mut tables = exact_scene::walk(kernel, facts)?;
        for (&node, (generation, _, text)) in &self.composing {
            if tables
                .items
                .iter()
                .any(|item| item.node.node == node && item.node.generation == *generation)
            {
                if text.is_empty() {
                    tables.sides.texts.remove(&u64::from(node));
                } else {
                    tables.sides.texts.insert(
                        u64::from(node),
                        (exact_scene::Text::new(node), text.clone()),
                    );
                }
            }
        }
        Ok(tables)
    }
    #[cfg(all(exact_native, debug_assertions))]
    #[doc(hidden)]
    pub fn counted_input_oracle(
        &self,
        kernel: &Kernel,
        facts: &Facts,
    ) -> Result<exact_scene::Snapshot, String> {
        let mut current = exact_scene::Snapshot::default();
        let r = Producer::new(self.session, 1)?
            .next(self.count_temporary_build(self.walk(kernel, facts)?))?
            .expect("fresh scene");
        current.apply(&r)?;
        Ok(current)
    }
    pub fn shown(
        &self,
        revision: u64,
        generation: u32,
        input: Event,
        kernel: &Kernel,
        facts: &Facts,
    ) -> Result<Event, Verdict> {
        let (node, gate) = match &input {
            Event::Press { node } => (*node, LiveInput::Press),
            Event::Text { node, .. } => (*node, LiveInput::Text),
            _ => return Err(Verdict::Dropped),
        };
        let target = Target::new(revision, node, generation);
        let state = self.input.borrow();
        let reader = self
            .scene
            .snapshot()
            .admission(kernel, facts, state.authored_inert);
        if !reader.held_target(&target, None) || !visible(kernel, node, facts) {
            return Err(Verdict::Dropped);
        }
        let stale = self.stale(&state, kernel, facts);
        let walked = self.walk_coverage
            && (!facts.visits.is_empty()
                || (cfg!(exact_native)
                    && [
                        exact_kernel::PropId::NavigationKey,
                        exact_kernel::PropId::NavigationBar,
                        exact_kernel::PropId::NavigationScroll,
                    ]
                    .into_iter()
                    .any(|id| kernel.has_prop(id))));
        let live = if stale || walked {
            drop(state);
            self.current(kernel, facts, stale).is_ok_and(|current| {
                current
                    .snapshot()
                    .accepts_target(&Target::new(0, node, generation))
            })
        } else {
            state.publishable && live_target(&reader, target, gate, state.live_bindings())
        };
        if !live {
            return Err(Verdict::Dropped);
        }
        Ok(input)
    }
    /// The live half of a native callback, after its held record was checked.
    #[cfg(exact_native)]
    pub fn live_control(
        &self,
        kernel: &Kernel,
        facts: &Facts,
        target: Target,
        input: LiveInput,
    ) -> bool {
        let state = self.input.borrow();
        let stale = state.since(kernel) != Some(kernel.epoch());
        if stale || (state.live_bindings().is_none() && !facts.visits.is_empty()) {
            drop(state);
            return self.current(kernel, facts, stale).is_ok_and(|current| {
                let snapshot = current.snapshot();
                let blocked = match input {
                    LiveInput::Control {
                        authored: false, ..
                    } => snapshot.navigation_covered(target.node),
                    _ => snapshot.inert(target.node),
                };
                !blocked
                    && snapshot
                        .item(target.node)
                        .is_some_and(|item| item.node.generation == target.generation)
            });
        }
        let reader = self
            .scene
            .snapshot()
            .admission(kernel, facts, state.authored_inert);
        state.publishable && live_target(&reader, target, input, state.live_bindings())
    }

    /// Admit a posted scroll against the mounted input target.
    pub fn scroll_input(&self, node: Node, kernel: &Kernel, facts: &Facts) -> bool {
        self.scroll_projection.is_none_or(|project| {
            if self.input.borrow().kernel_epoch(kernel) != Some(kernel.epoch()) {
                #[cfg(exact_native)]
                let refresh_facts = self.dialog_facts(*facts);
                #[cfg(exact_native)]
                let refresh_facts = &refresh_facts;
                #[cfg(not(exact_native))]
                let refresh_facts = facts;
                self.input
                    .borrow_mut()
                    .retain(kernel, refresh_facts, AdmissionCheck::Mounted);
            }
            project(
                &self.input.borrow(),
                self.scene.snapshot(),
                node,
                None,
                kernel,
                facts,
            )
        })
    }

    #[inline(never)]
    fn mounted_scroll(
        state: &Admission,
        held: &exact_scene::Snapshot,
        node: Node,
        generation: Option<u32>,
        kernel: &Kernel,
        facts: &Facts,
    ) -> bool {
        let coverage = state
            .bindings
            .as_deref()
            .filter(|bindings| bindings.has_scroll_coverage(state.authored_inert));
        let arena = kernel.arena();
        let Some(slot) = arena.slot_of(node).filter(|&slot| {
            matches!(
                arena.node_type(slot),
                exact_kernel::NodeType::List | exact_kernel::NodeType::ScrollView
            )
        }) else {
            // The posted scroll's geometry reports invalid IDs and kinds.
            return generation.is_none();
        };
        if generation.is_some_and(|generation| generation != arena.key(slot).generation) {
            return false;
        }
        held.admission(kernel, facts, state.authored_inert)
            .mounted_scroll(slot, coverage, state.native_scroll_headers)
    }

    #[cfg(exact_native)]
    #[doc(hidden)]
    pub fn has_authored_inert(&self, kernel: &Kernel) -> bool {
        self.input.borrow_mut().authored(kernel)
    }

    /// On consumption, the stamp matches this publisher's current revision and the node's live generation.
    #[inline(never)]
    pub fn observed(
        &mut self,
        o: Observation,
        value: &[u8],
        kernel: &Kernel,
        facts: &Facts,
    ) -> Result<Option<Event>, Verdict> {
        if o.session != self.session {
            return Err(Verdict::WrongSession);
        }
        #[cfg(exact_native)]
        let publication_generation = self.scene.generation();
        #[cfg(not(exact_native))]
        let publication_generation = 1;
        if o.generation != publication_generation {
            return Err(Verdict::StaleGeneration);
        }
        let target = Target::new(o.revision, o.node, o.node_generation);
        let state = self.input.borrow();
        let authored = state.authored_inert;
        let reader = self.scene.snapshot().admission(kernel, facts, authored);
        let (Some(kind), Some(phase)) = (Observed::of(o.kind), Phase::of(o.phase)) else {
            return Err(Verdict::Dropped);
        };
        let text = observation_text(o, value)?;
        let edit = matches!(kind, Observed::Composition | Observed::Value);
        let retire = kind == Observed::Composition
            && matches!(phase, Phase::Completed | Phase::Cancelled)
            && self
                .composing
                .get(&o.node)
                .is_some_and(|(generation, interaction, _)| {
                    (*generation, *interaction) == (o.node_generation, o.interaction)
                });
        #[cfg(debug_assertions)]
        let retire = retire && facts.input_seed != Facts::KEEP_BLOCKED_COMPOSITION;
        let held_revision = reader.revision();
        if o.revision != held_revision {
            if retire && o.revision != 0 && o.revision < held_revision {
                self.composing.remove(&o.node);
            }
            return Err(Verdict::Dropped);
        }
        let held = match kind {
            Observed::Composition | Observed::Value => reader.held_target(&target, Some(kind)),
            Observed::Scroll if phase != Phase::Cancelled => {
                reader.held_target(&target, Some(kind))
            }
            _ => reader.held_generation(o.node) == Some(o.node_generation),
        };
        if !held {
            if retire {
                self.composing.remove(&o.node);
            }
            return Err(Verdict::Dropped);
        }
        let moving = phase != Phase::Cancelled;
        let scrolling = kind == Observed::Scroll && moving;
        if let Some(project) = self.scroll_projection.filter(|_| scrolling) {
            let state = if state.native_scroll_headers {
                if state.since(kernel) == Some(kernel.epoch()) && !state.publishable {
                    return Err(Verdict::Dropped);
                }
                if state.kernel_epoch(kernel) != Some(kernel.epoch()) {
                    drop(state);
                    #[cfg(exact_native)]
                    let refresh_facts = self.dialog_facts(*facts);
                    #[cfg(exact_native)]
                    let refresh_facts = &refresh_facts;
                    #[cfg(not(exact_native))]
                    let refresh_facts = facts;
                    self.input
                        .borrow_mut()
                        .retain(kernel, refresh_facts, AdmissionCheck::Mounted);
                    self.input.borrow()
                } else {
                    state
                }
            } else {
                let stale = self.stale(&state, kernel, facts);
                let state = if stale {
                    let live_bindings = state.live_bindings().is_some();
                    drop(state);
                    #[cfg(exact_native)]
                    let refresh_facts = self.dialog_facts(*facts);
                    #[cfg(exact_native)]
                    let refresh_facts = &refresh_facts;
                    #[cfg(not(exact_native))]
                    let refresh_facts = facts;
                    if live_bindings {
                        self.input.borrow_mut().retain(
                            kernel,
                            refresh_facts,
                            AdmissionCheck::Committed,
                        );
                    } else {
                        let _ = self.current(kernel, refresh_facts, true);
                    }
                    self.input.borrow()
                } else {
                    state
                };
                if !state.publishable {
                    return Err(Verdict::Dropped);
                }
                state
            };
            if !project(
                &state,
                self.scene.snapshot(),
                o.node,
                Some(o.node_generation),
                kernel,
                facts,
            ) {
                return Err(Verdict::Dropped);
            }
            return scroll_event(o.node, text);
        }
        let input = match kind {
            Observed::Scroll if scrolling => LiveInput::Scroll,
            Observed::Value | Observed::Composition if moving && authored => LiveInput::Value,
            _ => LiveInput::Observation,
        };
        let stale = self.stale(&state, kernel, facts);
        let walk = stale
            || (input != LiveInput::Observation
                && state.live_bindings().is_none()
                && !facts.visits.is_empty());
        let live = if walk {
            drop(state);
            self.current(kernel, facts, stale).is_ok_and(|current| {
                let snapshot = current.snapshot();
                let attached = snapshot
                    .item(o.node)
                    .is_some_and(|item| item.node.generation == o.node_generation);
                let inert = (scrolling || (moving && edit && snapshot.has_authored_inert()))
                    && snapshot.inert(o.node);
                attached && !inert
            })
        } else {
            state.publishable && live_target(&reader, target, input, state.live_bindings())
        };
        if !live {
            if retire {
                self.composing.remove(&o.node);
            }
            return Err(Verdict::Dropped);
        }
        match kind {
            Observed::Composition | Observed::Value => {
                if let Some((g, interaction, _)) = self.composing.get(&o.node) {
                    if (*g, *interaction) != (o.node_generation, o.interaction) {
                        return Err(Verdict::Dropped);
                    }
                }
                if kind == Observed::Composition && matches!(phase, Phase::Began | Phase::Changed) {
                    let held = reader.held_text(o.node).unwrap_or_default().to_owned();
                    self.composing.entry(o.node).or_insert((
                        o.node_generation,
                        o.interaction,
                        held,
                    ));
                } else {
                    if kind == Observed::Composition {
                        self.composing.remove(&o.node);
                    }
                    if phase != Phase::Cancelled {
                        return Ok(Some(Event::Text {
                            node: o.node,
                            text: text.into(),
                        }));
                    }
                }
            }
            Observed::Navigation if phase == Phase::Completed => return Ok(Some(Event::Back)),
            Observed::Scroll if scrolling => return scroll_event(o.node, text),
            _ => {}
        }
        Ok(None)
    }
    fn identity(&self, shown: Acknowledgement) -> Result<(), Verdict> {
        if shown.session != self.session {
            return Err(Verdict::WrongSession);
        }
        #[cfg(exact_native)]
        let generation = self.scene.generation();
        #[cfg(not(exact_native))]
        let generation = 1;
        if shown.generation != generation {
            return Err(Verdict::StaleGeneration);
        }
        Ok(())
    }
    pub fn acknowledge(&mut self, shown: Acknowledgement) -> Verdict {
        if let Err(v) = self.identity(shown) {
            return v;
        }
        if self.scene.acknowledge(&shown).is_err() {
            return Verdict::OutOfOrder;
        }
        self.flight = shown.revision != self.scene.snapshot().header.revision;
        Verdict::Accepted
    }
    pub fn refuse(&mut self, shown: Acknowledgement) -> Verdict {
        if let Err(v) = self.identity(shown) {
            return v;
        }
        if !self.flight || shown.revision != self.scene.snapshot().header.revision {
            return Verdict::OutOfOrder;
        }
        self.scene.refused();
        self.flight = false;
        Verdict::Accepted
    }
    pub fn in_flight(&self) -> bool {
        self.flight
    }
    pub fn next(&mut self, kernel: &Kernel, facts: &Facts) -> Result<Option<Revision>, String> {
        #[cfg(exact_native)]
        let facts = &self.dialog_facts(*facts);
        if self.flight {
            return Ok(None);
        }
        let state = self.input.get_mut();
        let first = state.live_bindings().is_some() && self.scene.snapshot().header.revision == 0;
        #[cfg(all(exact_native, debug_assertions))]
        if facts.input_seed == Facts::REREAD_AUTHORED_INERT {
            state.authored_reads += 1;
            std::hint::black_box(kernel.has_prop(exact_kernel::PropId::Inert));
        }
        let facts = Facts {
            authored_inert: Some(state.authored(kernel)),
            ..*facts
        };
        let revision = (self.publish)(self, kernel, &facts)?;
        if let Some(published) = &revision {
            self.flight = true;
            let admission = self.input.get_mut();
            if first {
                let all_records =
                    published.header.whole != 0 && published.nodes.len() == kernel.live_count();
                admission.retain(kernel, &facts, AdmissionCheck::Published { all_records });
            } else if admission.live_bindings().is_none() {
                admission.remember(kernel.epoch(), true);
            }
        }
        Ok(revision)
    }

    pub fn session(&self) -> u64 {
        self.session
    }

    #[cfg(all(exact_native, debug_assertions))]
    fn count_walk(&self) {
        self.input_work
            .update(|[walks, builds]| [walks + 1, builds]);
    }

    #[cfg(all(exact_native, debug_assertions))]
    fn count_temporary_build(&self, tables: Tables) -> Tables {
        self.input_work
            .update(|[walks, builds]| [walks, builds + 1]);
        tables
    }

    #[cfg(all(exact_native, debug_assertions))]
    pub fn input_work(&self) -> [usize; 2] {
        self.input_work.get()
    }

    #[cfg(all(exact_native, debug_assertions))]
    pub fn input_authored_reads(&self) -> usize {
        self.input.borrow().authored_reads
    }

    /// The newest publication held by the producer, including an in-flight revision.
    pub fn snapshot(&self) -> &exact_scene::Snapshot {
        self.scene.snapshot()
    }
}

#[cfg(not(exact_core_no_std))]
fn scroll_event(node: Node, text: &str) -> Result<Option<Event>, Verdict> {
    let offset = text.parse::<f64>().map_err(|_| Verdict::Dropped)?;
    if !offset.is_finite() {
        return Err(Verdict::Dropped);
    }
    Ok(Some(Event::Scroll {
        node,
        motion: ScrollMotion::Offset(offset),
        position: None,
    }))
}

#[cfg(not(exact_core_no_std))]
pub use web_entry::web_entry_url;

/// Whether the page shows the control `node`: a native page takes no input on a control its
/// computed `visibility` hides, as a browser does not.
#[cfg(not(exact_core_no_std))]
fn visible(_kernel: &Kernel, _node: Node, _facts: &Facts) -> bool {
    #[cfg(debug_assertions)]
    if _facts.input_seed == Facts::ACCEPT_HIDDEN {
        return true;
    }
    #[cfg(exact_native)]
    return _kernel.node(_node).is_none_or(|n| {
        n.computed_row(exact_kernel::StyleId::Visibility, |s| s.visibility)
            == exact_kernel::Visibility::Visible
    });
    #[cfg(not(exact_native))]
    true
}

/// Selected with the router link so a core host links no URL codec.
pub type Url = fn(&exact_plan::Plan, Option<&str>) -> Result<String, Refusal>;
/// `None` validates the plan's table at construction; `Some` opens a URL.
pub fn canonical_url(plan: &exact_plan::Plan, raw: Option<&str>) -> Result<String, Refusal> {
    use exact_location::{canonical_resolved, undeclared, Declared, DeclaredParam, Kind, Redirect};
    let mut ty = plan.slot(plan.router.ok_or_else(undeclared)?).ty;
    for name in ["tabs", "stack", "params"] {
        let fields = plan.type_(ty).fields;
        let field = fields
            .iter()
            .map(|id| plan.field(id))
            .find(|f| plan.str(f.name) == name);
        ty = field.ok_or_else(undeclared)?.ty;
        if name != "params" {
            ty = plan.type_(ty).elem.ok_or_else(undeclared)?;
        }
    }
    let declared = plan.type_(ty).fields;
    let params: Vec<_> = declared
        .iter()
        .map(|f| plan.str(plan.field(f).name))
        .collect();
    let queries: Vec<_> = plan.query_params.iter().map(|q| plan.str(q.name)).collect();
    let rows: Vec<_> = plan
        .routes
        .iter()
        .map(|r| Declared {
            name: plan.str(r.name),
            pattern: plan.str(r.pattern),
            parent: r.parent.map(|p| p.0 as usize),
            tab: r.tab,
            notfound: r.notfound,
        })
        .collect();
    let enum_lists: Vec<Vec<&str>> = plan
        .route_params
        .iter()
        .map(|p| {
            let raw = plan.str(p.enum_values);
            if raw.is_empty() {
                Vec::new()
            } else {
                raw.split(',').collect()
            }
        })
        .collect();
    let typed_params: Vec<DeclaredParam<'_>> = plan
        .route_params
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let kind = match p.kind {
                exact_plan::RouteParamKind::Text => Kind::Text,
                exact_plan::RouteParamKind::SafeUint => Kind::SafeUint,
                exact_plan::RouteParamKind::SafeInt => Kind::SafeInt,
                exact_plan::RouteParamKind::Bool => Kind::Bool,
                exact_plan::RouteParamKind::Enum => Kind::Enum(enum_lists[i].as_slice()),
            };
            DeclaredParam {
                route_index: p.route.0 as usize,
                name: plan.str(p.name),
                kind,
                required: p.required,
            }
        })
        .collect();
    let redirect_maps: Vec<Vec<(&str, &str)>> = plan
        .redirects
        .iter()
        .map(|rd| {
            plan.str(rd.param_map)
                .split(',')
                .filter(|s| !s.is_empty())
                .filter_map(|pair| pair.split_once('='))
                .collect()
        })
        .collect();
    let redirects: Vec<Redirect<'_>> = plan
        .redirects
        .iter()
        .enumerate()
        .filter_map(|(i, rd)| {
            let target = plan.routes.get(rd.to_route.0 as usize)?;
            Some(Redirect {
                from_pattern: plan.str(rd.from_pattern),
                to_route: plan.str(target.name),
                param_map: &redirect_maps[i],
                status: rd.status as u16,
            })
        })
        .collect();
    canonical_resolved(
        &rows,
        &params,
        &queries,
        &typed_params,
        &redirects,
        true,
        raw,
    )
}

/// A styled host receives the complete kernel request without flattening its runs.
#[cfg(not(exact_core_no_std))]
pub struct StyledMeasure(pub Rc<dyn StyledPlatform>);
#[cfg(not(exact_core_no_std))]
impl TextMeasurer for StyledMeasure {
    fn measure(&mut self, request: &TextMeasureRequest<'_>) -> TextMetrics {
        let m = self.0.measure(request);
        TextMetrics {
            width: m.width,
            height: m.height,
            first_baseline: Some(m.baseline),
            pending: false,
        }
    }
}

/// A visit's binding, and the navigation coverage read from the same entries.
#[cfg(not(exact_core_no_std))]
pub type GuardNavigation = (
    Option<(u32, u32)>,
    (
        std::collections::BTreeSet<u32>,
        std::collections::BTreeSet<u32>,
    ),
);

#[cfg(not(exact_core_no_std))]
impl Host {
    /// Follow an unchanged scene with a revision that orders a presentation effect.
    #[doc(hidden)]
    pub fn effect_revision(&mut self) -> Result<Revision, String> {
        let revision = self.scene.effect_revision()?;
        self.flight = true;
        Ok(revision)
    }

    #[cfg(exact_native)]
    fn dialog_facts<'a>(&self, facts: Facts<'a>) -> Facts<'a> {
        Facts {
            dialog_popovers: self.dialog_popovers,
            ..facts
        }
    }

    #[doc(hidden)]
    #[cfg(exact_native)]
    pub fn enable_dialog_popovers(&mut self) {
        self.dialog_popovers = Some(exact_scene::read_dialog_popover);
    }

    #[doc(hidden)]
    pub fn has_live_input_bindings(&self) -> bool {
        self.input.borrow().live_bindings().is_some()
    }

    /// The first live entry and its outlet for a committed visit.
    #[doc(hidden)]
    pub fn live_navigation_binding(
        &self,
        visit: u64,
        kernel: &Kernel,
        facts: &Facts,
    ) -> Option<(u32, u32)> {
        self.with_navigation_bindings(kernel, facts, |bindings| bindings.visit_binding(visit))?
    }

    /// Read coverage and the current binding from the same settled entries.
    #[doc(hidden)]
    pub fn navigation_for_guards(
        &self,
        visit: u64,
        kernel: &Kernel,
        facts: &Facts,
    ) -> Option<GuardNavigation> {
        self.with_navigation_bindings(kernel, facts, |bindings| {
            (
                bindings.visit_binding(visit),
                exact_scene::navigation_coverage(facts, |visit| bindings.visit_binding(visit)),
            )
        })
    }

    fn with_navigation_bindings<R>(
        &self,
        kernel: &Kernel,
        facts: &Facts,
        read: impl FnOnce(&dyn LiveCoverage) -> R,
    ) -> Option<R> {
        let mut admission = self.input.borrow_mut();
        #[cfg(exact_native)]
        let facts = &self.dialog_facts(*facts);
        admission.retain(kernel, facts, AdmissionCheck::Committed);
        admission.bindings.as_deref().map(read)
    }

    /// A new presenter starts without the candidate's replayed presentation.
    #[doc(hidden)]
    pub fn republish_after_replay(&mut self) {
        self.scene.refused();
        self.flight = false;
        self.composing.clear();
    }

    #[doc(hidden)]
    #[cfg(exact_native)]
    pub fn restart_generation(&mut self, generation: u32) {
        self.scene.restart_generation(generation);
    }

    /// Select a construction-scoped generation before publishing a scene.
    #[doc(hidden)]
    #[cfg(exact_native)]
    pub fn select_generation(&mut self, generation: u32) -> Result<(), String> {
        if self.scene.snapshot().header.revision != 0 || self.flight {
            return Err("select a scene generation before the first publication".into());
        }
        self.scene = Producer::new(self.session, generation)?;
        Ok(())
    }

    #[doc(hidden)]
    #[cfg(exact_native)]
    pub fn acknowledged_observation(&self) -> Acknowledgement {
        Acknowledgement::new(
            self.session,
            self.scene.acknowledged_revision(),
            self.scene.generation(),
        )
    }
}

/// Read the checked UTF-8 range of an observation.
#[doc(hidden)]
#[inline(always)]
pub fn observation_text(record: Observation, value: &[u8]) -> Result<&str, Verdict> {
    value
        .get(record.value_offset as usize..)
        .and_then(|v| v.get(..record.value_count as usize))
        .and_then(|v| core::str::from_utf8(v).ok())
        .ok_or(Verdict::Dropped)
}
