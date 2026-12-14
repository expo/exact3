//! Bracket the driver calls made by a real publishing or refused core turn.
use super::*;
use exact_core::{
    layout_seam::{DriverStats, LayoutDelta, LayoutDriverFactory, LayoutFlush, LayoutRetirement},
    style_ir::{Selector, StyleIr, StyleOperand, StylePropId as P, StyleRule, StyleSite},
    CoreFault, CoreSession,
};
use exact_layout::{NodeKey, Pages};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    future::Future,
    pin::Pin,
    rc::Rc,
    task::{Context, Poll},
};

type Samples = Rc<RefCell<Pass>>;

struct Observed {
    driver: Box<dyn LayoutDriver>,
    samples: Samples,
    phase: Rc<Cell<&'static str>>,
}

fn call<T>(samples: &Samples, name: &'static str, f: impl FnOnce() -> T) -> T {
    let mut pass = samples.borrow_mut();
    if pass.sites.last().is_none_or(|site| site.0 != name) {
        pass.site(name);
    }
    pass.read(f)
}

/// A host call can call the observed driver before it returns.
fn host_call<T>(samples: &Samples, name: &'static str, f: impl FnOnce() -> T) -> T {
    let (value, cost, system) = counter::marked(f);
    let mut pass = samples.borrow_mut();
    pass.site(name);
    pass.samples.push((cost.instructions, system));
    value
}

struct Flush<'a> {
    cursor: Option<LayoutFlush<'a>>,
    phase: &'static str,
    samples: Samples,
}
impl Future for Flush<'_> {
    type Output = Result<DriverStats, CoreFault>;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        call(&this.samples, this.phase, || {
            this.cursor.as_mut().unwrap().as_mut().poll(cx)
        })
    }
}
impl Drop for Flush<'_> {
    fn drop(&mut self) {
        call(&self.samples, self.phase, || drop(self.cursor.take()));
    }
}

impl LayoutDriver for Observed {
    fn set_root_font(
        &mut self,
        body: exact_core::style_ir::BodyFont,
    ) -> Result<bool, exact_core::CoreFault> {
        self.driver.set_root_font(body)
    }
    fn set_text_source(&mut self, source: &TextSource) {
        self.driver.set_text_source(source);
    }

    fn begin(&mut self) {
        call(&self.samples, "begin", || self.driver.begin())
    }
    fn commit(&mut self) -> bool {
        call(&self.samples, "commit", || self.driver.commit())
    }
    fn rollback(&mut self) -> Option<u64> {
        call(&self.samples, "rollback", || self.driver.rollback())
    }
    fn retire(self: Box<Self>) -> LayoutRetirement {
        let Self {
            driver, samples, ..
        } = *self;
        let mut queue = call(&samples, "end", || driver.retire());
        Box::new(move || call(&samples, "reclamation", &mut queue))
    }
    fn mount(
        &mut self,
        id: SlotId,
        parent: Option<SlotId>,
        kind: LayoutKind,
        style: &ComputedStyle,
        text: &str,
        offer: Option<Constraints>,
    ) -> Result<bool, CoreFault> {
        call(&self.samples, "mount", || {
            self.driver.mount(id, parent, kind, style, text, offer)
        })
    }
    fn unmount(&mut self, id: SlotId) -> Result<bool, CoreFault> {
        call(&self.samples, "unmount", || self.driver.unmount(id))
    }
    fn place_before(
        &mut self,
        id: SlotId,
        parent: SlotId,
        before: Option<SlotId>,
    ) -> Result<(), CoreFault> {
        call(&self.samples, "place", || {
            self.driver.place_before(id, parent, before)
        })
    }
    fn set_style(&mut self, id: SlotId, style: &ComputedStyle) -> Result<(), CoreFault> {
        call(&self.samples, "style", || self.driver.set_style(id, style))
    }
    fn set_text(&mut self, id: SlotId, text: &str) -> Result<bool, CoreFault> {
        call(&self.samples, "text", || self.driver.set_text(id, text))
    }
    fn set_kind(&mut self, id: SlotId, kind: LayoutKind) -> Result<(), CoreFault> {
        call(&self.samples, "kind", || self.driver.set_kind(id, kind))
    }
    fn constrain_root(&mut self, id: SlotId, space: Constraints) -> Result<(), CoreFault> {
        call(&self.samples, "constrain", || {
            self.driver.constrain_root(id, space)
        })
    }
    fn flush<'a>(
        &'a mut self,
        text: &'a TextSource,
        emit: &'a mut dyn FnMut(LayoutDelta) -> Result<(), CoreFault>,
    ) -> LayoutFlush<'a> {
        let phase = self.phase.get();
        let cursor = call(&self.samples, phase, || self.driver.flush(text, emit));
        Box::pin(Flush {
            cursor: Some(cursor),
            phase,
            samples: self.samples.clone(),
        })
    }
}

type Properties = Vec<(P, StyleValue)>;

fn style_site(
    box_style: &BoxStyle,
    weight: u16,
    known: &mut Vec<(Properties, StyleSite)>,
) -> StyleSite {
    let s = computed(box_style, ComputedStyle::default());
    let mut properties = vec![
        (P::DISPLAY, StyleValue::Display(s.display)),
        (
            P::FLEX_DIRECTION,
            StyleValue::FlexDirection(s.flex_direction),
        ),
    ];
    if box_style.flex_grow != 0. {
        properties.push((
            P::FLEX_GROW,
            StyleValue::Factor(box_style.flex_grow.to_bits()),
        ));
    }
    if weight != 400 {
        properties.push((P::WEIGHT, StyleValue::Keyword(weight)));
    }
    for (prop, value) in [
        (P::WIDTH, s.width),
        (P::HEIGHT, s.height),
        (P::ROW_GAP, s.gap[0]),
        (P::COLUMN_GAP, s.gap[1]),
    ]
    .into_iter()
    .chain(
        [P::PAD_TOP, P::PAD_RIGHT, P::PAD_BOTTOM, P::PAD_LEFT]
            .into_iter()
            .zip(s.padding),
    ) {
        if value != StyleValue::Auto {
            properties.push((prop, value));
        }
    }
    if let Some((_, site)) = known.iter().find(|(props, _)| *props == properties) {
        return site.clone();
    }
    let rules: Vec<_> = properties
        .iter()
        .map(|&(property, value)| StyleRule {
            selector: Selector::default(),
            specificity: 1,
            order: 0,
            property,
            operand: StyleOperand::Value(value),
        })
        .collect();
    let site = StyleSite::new(StyleIr::compile(&rules).unwrap());
    known.push((properties, site.clone()));
    site
}

/// Either every driver call of the run is bracketed (`samples`), or every host poll is.
struct Host {
    samples: Option<Samples>,
    pass: Pass,
}
impl Host {
    fn call<T>(&mut self, name: &'static str, f: impl FnOnce() -> T) -> T {
        if self.samples.is_some() {
            return f();
        }
        if self.pass.sites.last().is_none_or(|site| site.0 != name) {
            self.pass.site(name);
        }
        self.pass.read(f)
    }
    fn poll_future<T>(&mut self, name: &'static str, fut: impl Future<Output = T>) -> T {
        let mut fut = core::pin::pin!(fut);
        let mut cx = Context::from_waker(core::task::Waker::noop());
        loop {
            if let Poll::Ready(val) = self.call(name, || fut.as_mut().poll(&mut cx)) {
                return val;
            }
        }
    }
    fn driver(
        &mut self,
        factory: LayoutDriverFactory,
        phase: &Rc<Cell<&'static str>>,
    ) -> Box<dyn LayoutDriver> {
        match &self.samples {
            Some(samples) => Box::new(Observed {
                driver: call(samples, "new", factory),
                samples: samples.clone(),
                phase: phase.clone(),
            }),
            None => self.call("new", factory),
        }
    }
}

/// The polls of one product run, each driver call a sample.
pub(super) fn read(tree: Tree) -> Pass {
    let samples = Samples::default();
    run(tree, Some(samples.clone()));
    Rc::try_unwrap(samples).ok().unwrap().into_inner()
}

/// The host polls of one product run, with no bracket inside any of them.
pub(super) fn turns(tree: Tree) -> Pass {
    run(tree, None)
}

fn run(tree: Tree, samples: Option<Samples>) -> Pass {
    let (data, root, _) = build(tree);
    let viewport = |width| Constraints::new(width * 64, 844 * 64);
    let phase = Rc::new(Cell::new("layout"));
    let observed = samples.clone();
    let mut host = Host {
        samples,
        pass: Pass::default(),
    };
    let mut session = CoreSession::new(1);
    let factory: LayoutDriverFactory = match tree {
        Tree::Grid => exact_core_layout::driver_grid_flex_without_inline,
        Tree::DenseGrid => exact_core_layout::driver_grid_without_inline,
        Tree::List
        | Tree::Release
        | Tree::Paragraph
        | Tree::LongParagraph
        | Tree::NarrowParagraph => exact_core_layout::driver_flex_without_inline,
        _ => exact_core_layout::driver_block_without_inline,
    };
    let driver = host.driver(factory, &phase);
    session.set_layout_driver(Some(driver));
    let mut sites = vec![];
    let mut ids: Pages<SlotId> = Pages::default();
    let mounted = host.poll_future(
        "layout",
        session.turn_async(async |turn| {
            let mut stack = vec![root];
            while let Some(n) = stack.pop() {
                let text = data.text(n);
                let kind = if text.is_empty() {
                    LayoutKind::Container
                } else {
                    LayoutKind::Text
                };
                let parent = data.parent(n).and_then(|p| ids.get(&p).copied());
                let site = style_site(data.style(n), data.text_style(n).font.weight, &mut sites);
                let id = turn.layout_node(text, parent, kind, viewport(390), site)?;
                ids.insert(n, id);
                stack.extend(data.children(n).iter().rev().copied());
                exact_core::stepped::yield_checkpoint().await;
            }
            Ok(())
        }),
    );
    mounted.unwrap();
    phase.set("resize");
    let root_id = *ids.get(&root).unwrap();
    let resized = host.poll_future(
        "resize",
        session.turn_async(async |turn| {
            turn.constrain_root(root_id, viewport(430))?;
            if tree == Tree::Removal {
                turn.remove_async(*ids.get(&data.children(root)[0]).unwrap())
                    .await?;
            }
            Ok(())
        }),
    );
    resized.unwrap();
    phase.set("revalidate");
    let refused = host.poll_future(
        "revalidate",
        session.turn_async::<(), _>(async |turn| {
            turn.constrain_root(root_id, viewport(390))?;
            turn.view_layout_async(root_id).await?;
            Err(CoreFault::StepBudgetExceeded)
        }),
    );
    let expected = Err(exact_core::CoreVerdict::Refused(
        exact_core::RefusalCause::Fault(CoreFault::StepBudgetExceeded),
    ));
    assert_eq!(refused, expected);
    if tree == Tree::Release {
        let cancelled = host.poll_future(
            "cancel",
            session.turn_async::<(), _>(async |turn| {
                turn.constrain_root(root_id, viewport(410))?;
                Err(CoreFault::StepBudgetExceeded)
            }),
        );
        assert_eq!(cancelled, expected);
        let replacement = host.driver(exact_core_layout::driver_block_without_inline, &phase);
        match &observed {
            Some(samples) => host_call(samples, "replace-driver", || {
                session.set_layout_driver(Some(replacement))
            }),
            None => host.call("replace-driver", || {
                session.set_layout_driver(Some(replacement))
            }),
        }
        let start = observed.as_ref().map(|s| s.borrow().samples.len());
        host.poll_future("idle", session.turn_async(async |_| Ok(())))
            .unwrap();
        if let (Some(samples), Some(start)) = (&observed, start) {
            assert!(samples
                .borrow()
                .sites
                .iter()
                .any(|&(site, at)| site == "reclamation" && at >= start));
        }
    }
    let queue = match &observed {
        Some(samples) => host_call(samples, "close-layout", || session.take_layout_retirement()),
        None => host.call("close-layout", || session.take_layout_retirement()),
    };
    let mut queue = queue.unwrap();
    while !host.call("retirement", || queue()) {}
    match &observed {
        Some(samples) => call(samples, "owner-drop", || drop(queue)),
        None => host.call("owner-drop", || drop(queue)),
    }
    host.pass
}

/// Unmount a box with many children through a real resumable `CoreSession::turn_async`,
/// recording every host poll with no bracket inside it.
pub(super) fn core_removal(list: bool) -> Vec<(u64, u64)> {
    use exact_layout::SimpleTree;
    let (data, root, removed) = if list {
        let (data, root, _) = build(Tree::List);
        (data, root, root)
    } else {
        let mut data = SimpleTree::default();
        let root = data.insert(None, trees::block());
        let middle = data.insert(Some(root), trees::block());
        for _ in 0..10_000 {
            let child = BoxStyle {
                size: [LengthValue::Px(3.), LengthValue::Px(4.)],
                ..trees::block()
            };
            data.insert(Some(middle), child);
        }
        (data, root, middle)
    };
    let mut session = CoreSession::new(1);
    session.set_layout_driver(Some(exact_core_layout::driver_all_without_inline()));
    let mut sites = vec![];
    let mut ids = HashMap::new();
    let viewport = Constraints::new(390 * 64, 844 * 64);
    session
        .turn(|turn| {
            let mut stack = vec![root];
            while let Some(n) = stack.pop() {
                let text = data.text(n);
                let kind = if text.is_empty() {
                    LayoutKind::Container
                } else {
                    LayoutKind::Text
                };
                let parent = data.parent(n).map(|p| ids[&p]);
                let site = style_site(data.style(n), data.text_style(n).font.weight, &mut sites);
                ids.insert(n, turn.layout_node(text, parent, kind, viewport, site)?);
                stack.extend(data.children(n).iter().rev().copied());
            }
            Ok(())
        })
        .unwrap();
    let target = ids[&removed];
    let mut host = Host {
        samples: None,
        pass: Pass::default(),
    };
    host.poll_future(
        "unmount",
        session.turn_async(async |turn| turn.remove_async(target).await),
    )
    .unwrap();
    let mut queue = session.take_layout_retirement().unwrap();
    while !queue() {}
    host.pass.samples
}

/// The bytes the process's allocator has in use, by the platform's count.
fn in_use() -> usize {
    #[repr(C)]
    #[derive(Default)]
    struct Statistics {
        blocks_in_use: u32,
        size_in_use: usize,
        max_size_in_use: usize,
        size_allocated: usize,
    }
    extern "C" {
        fn malloc_zone_statistics(zone: *const core::ffi::c_void, stats: *mut Statistics);
    }
    let mut statistics = Statistics::default();
    // SAFETY: a null zone asks for every zone, and the record is the platform's four words.
    unsafe { malloc_zone_statistics(core::ptr::null(), &mut statistics) };
    statistics.size_in_use
}

/// A driver whose retirement says when its queue is empty.
struct Watched {
    driver: Box<dyn LayoutDriver>,
    drained: Rc<Cell<bool>>,
}
impl LayoutDriver for Watched {
    fn set_root_font(
        &mut self,
        body: exact_core::style_ir::BodyFont,
    ) -> Result<bool, exact_core::CoreFault> {
        self.driver.set_root_font(body)
    }
    fn set_text_source(&mut self, source: &TextSource) {
        self.driver.set_text_source(source);
    }

    fn begin(&mut self) {
        self.driver.begin()
    }
    fn commit(&mut self) -> bool {
        self.driver.commit()
    }
    fn rollback(&mut self) -> Option<u64> {
        self.driver.rollback()
    }
    fn retire(self: Box<Self>) -> LayoutRetirement {
        let Self { driver, drained } = *self;
        let mut queue = driver.retire();
        Box::new(move || {
            drained.set(queue());
            drained.get()
        })
    }
    fn mount(
        &mut self,
        id: SlotId,
        parent: Option<SlotId>,
        kind: LayoutKind,
        style: &ComputedStyle,
        text: &str,
        offer: Option<Constraints>,
    ) -> Result<bool, CoreFault> {
        self.driver.mount(id, parent, kind, style, text, offer)
    }
    fn unmount(&mut self, id: SlotId) -> Result<bool, CoreFault> {
        self.driver.unmount(id)
    }
    fn place_before(
        &mut self,
        id: SlotId,
        parent: SlotId,
        before: Option<SlotId>,
    ) -> Result<(), CoreFault> {
        self.driver.place_before(id, parent, before)
    }
    fn set_style(&mut self, id: SlotId, style: &ComputedStyle) -> Result<(), CoreFault> {
        self.driver.set_style(id, style)
    }
    fn set_text(&mut self, id: SlotId, text: &str) -> Result<bool, CoreFault> {
        self.driver.set_text(id, text)
    }
    fn set_kind(&mut self, id: SlotId, kind: LayoutKind) -> Result<(), CoreFault> {
        self.driver.set_kind(id, kind)
    }
    fn constrain_root(&mut self, id: SlotId, space: Constraints) -> Result<(), CoreFault> {
        self.driver.constrain_root(id, space)
    }
    fn flush<'a>(
        &'a mut self,
        text: &'a TextSource,
        emit: &'a mut dyn FnMut(LayoutDelta) -> Result<(), CoreFault>,
    ) -> LayoutFlush<'a> {
        self.driver.flush(text, emit)
    }
}

/// Mounts `data` under a root of its own and lays it out, in one turn; its boxes.
fn plant(session: &mut CoreSession, data: &exact_layout::SimpleTree, root: NodeKey) -> usize {
    let mut sites = vec![];
    let mut ids = HashMap::new();
    let planted = session.turn(|turn| {
        let mut stack = vec![root];
        while let Some(n) = stack.pop() {
            let text = data.text(n);
            let kind = if text.is_empty() {
                LayoutKind::Container
            } else {
                LayoutKind::Text
            };
            let parent = data.parent(n).map(|p| ids[&p]);
            let site = style_site(data.style(n), data.text_style(n).font.weight, &mut sites);
            let offer = Constraints::new(390 * 64, 844 * 64);
            ids.insert(n, turn.layout_node(text, parent, kind, offer, site)?);
            stack.extend(data.children(n).iter().rev().copied());
        }
        Ok(())
    });
    planted.unwrap();
    ids.len()
}

/// The most a displaced driver's queue holds for each box it laid out, in bytes.
const QUEUED_A_BOX: usize = 4096;

/// What the queue of a displaced driver holds, and how it goes: the list, displaced
/// and released a poll a turn; then a driver replaced in each of eight frames, each
/// having laid out 1,001 boxes.
pub(super) fn displaced_queue() {
    let factory = exact_core_layout::driver_flex_without_inline;
    let watched = |drained: &Rc<Cell<bool>>| -> Box<dyn LayoutDriver> {
        Box::new(Watched {
            driver: factory(),
            drained: drained.clone(),
        })
    };
    let drained = Rc::new(Cell::new(false));
    let (data, root, _) = build(Tree::List);
    let mut session = CoreSession::new(1);
    session.set_layout_driver(Some(watched(&drained)));
    let boxes = plant(&mut session, &data, root);
    session.set_layout_driver(Some(factory()));
    let held = in_use();
    let mut turns = 0;
    while !drained.get() {
        session.turn(|_| Ok(())).unwrap();
        turns += 1;
    }
    let queued = held - in_use();
    println!(
        "DISPLACED list: {boxes} boxes, {queued} bytes ({} a box), released in {turns} \
         turns of one poll each; an idle session releases none",
        queued / boxes
    );
    assert!(queued <= boxes * QUEUED_A_BOX, "{queued}");

    let (data, root, _) = trees::wide(exact_layout::Solver::Flex, 1000);
    session.set_layout_driver(Some(watched(&drained)));
    let boxes = plant(&mut session, &data, root);
    session.set_layout_driver(Some(factory()));
    let held = in_use();
    drained.set(false);
    while !drained.get() {
        session.turn(|_| Ok(())).unwrap();
    }
    let one = held - in_use();
    const FRAMES: usize = 8;
    for _ in 0..FRAMES {
        session.set_layout_driver(Some(factory()));
        plant(&mut session, &data, root);
    }
    let held = in_use();
    let mut queue = session.take_layout_retirement().unwrap();
    while !queue() {}
    drop(queue);
    let queued = held - in_use();
    println!(
        "DISPLACED a driver replaced in each of {FRAMES} frames, {boxes} boxes each ({one} bytes): \
         {queued} bytes queued, which no later turn bounds"
    );
    // Each frame queues the driver it displaced and releases one batch of the oldest.
    assert!(queued <= FRAMES * one * 11 / 10, "{queued}");
    assert!(queued >= (FRAMES - 1) * one * 9 / 10, "{queued}");
}
