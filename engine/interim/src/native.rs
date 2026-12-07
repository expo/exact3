//! Optional platform events use the copied runner's existing authored handlers.
use super::*;
use exact_scene::{NativeDecision, NativeEvent, Target};

/// What this session's native pass gave the kernel: the headers it covers whole and the
/// modal targets it gives the viewport's block. A pass finds what the tree asks for now in
/// one walk of the page, or none where the page has no route, popover or `dialog`; it sets
/// that and takes back the rest it gave, so both are a function of the current tree, and
/// the take reads this record, each row one probe of an index, never the page again.
#[derive(Debug, Default)]
pub(super) struct Given {
    pub(super) covers: Vec<u32>,
    pub(super) blocks: Vec<u32>,
    /// What the passes did: each node a discovery walk visited, and each probe of the
    /// tree's ask for a row of this record.
    #[cfg(test)]
    pub(super) work: usize,
    #[cfg(test)]
    pub(super) seed: CoverSeed,
}

/// A seeded fault in keeping covers and host blocks, armed after a session opens.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum CoverSeed {
    #[default]
    None,
    /// A cover or block the tree no longer asks for is kept.
    KeepStale,
    /// A cover or block a node does not have yet is not set.
    SkipNew,
    /// Covers to take back are found by walking the page, not read from the record.
    #[cfg(debug_assertions)]
    Rescan,
    /// A pass writes before it asks the kernel, and a refused one keeps what it wrote and its
    /// record.
    KeepRefused,
    /// A pass writes before it asks the kernel, and a refused one gives back each block it took
    /// as a new one.
    WriteFirst,
    /// A refused resize restores the viewport alone, keeping the tree answered at the
    /// refused one.
    KeepTree,
    /// A page with nothing to cover or block is walked all the same.
    WalkAlways,
    /// A row of the record is looked up by scanning the tree's ask, not in an index.
    #[cfg(debug_assertions)]
    Scan,
    /// The tree check is installed after the boot's first commit, not in the runner's
    /// construction.
    CheckAfterBoot,
}

/// The native host's check of a commit's tree, so a step it refuses is refused before the
/// kernel keeps it: each modal target under a root the batch can change can be given the
/// viewport's block, as the native pass will ask of every one it visits. A batch that
/// writes no tag, role, popover or position, places no node and makes no root changes none
/// (`Kernel::asks_targets`). It reads the tree the batch proposes, so a one-phase commit is
/// refused before it writes.
pub(super) const TREE_CHECK: exact_runner::runner::TreeCheck = exact_runner::runner::TreeCheck {
    asks: |k, ops| k.asks_targets(ops),
    check: |k, pending, ops| k.proposed(pending, |tree| tree.target_refusal(ops))?,
};

impl<S: Answering> Interim<S> {
    /// The check of each commit's tree as the native pass will read it, where this session
    /// gives native covers and blocks: its runner is built with it, so the boot's first
    /// commit is checked as every later one is.
    pub(super) fn native_tree_check(&self) -> Option<exact_runner::runner::TreeCheck> {
        #[cfg(exact_canvas_draw)]
        if self
            .draw_surfaces
            .as_ref()
            .is_some_and(|selection| !selection.native_blocks)
        {
            return None;
        }
        #[cfg(test)]
        if self.native_given.seed == CoverSeed::CheckAfterBoot {
            return None;
        }
        Some(TREE_CHECK)
    }

    /// The seed [`CoverSeed::CheckAfterBoot`]: the check installed once the boot committed.
    #[cfg(test)]
    pub(super) fn seed_late_check(&mut self) {
        if let Some(runner) = self.runner.as_mut() {
            if self.native_given.seed == CoverSeed::CheckAfterBoot {
                runner.set_tree_check(Some(TREE_CHECK));
            }
        }
    }

    pub(super) fn native_blocks(&mut self) -> Result<(), String> {
        #[cfg(exact_canvas_draw)]
        if self
            .draw_surfaces
            .as_ref()
            .is_some_and(|selection| !selection.native_blocks)
        {
            return Ok(());
        }
        let Some(r) = self.runner.as_ref() else {
            return Ok(());
        };
        let k = r.kernel();
        // What the tree asks for, found by one walk of the page. A page with no route, no
        // popover and no `dialog` asks for nothing and is not walked.
        let routes = k.may_hold_routes();
        let candidates = routes || k.has_prop(exact_kernel::PropId::Popover) || k.has_dialog_tag();
        #[cfg(test)]
        let candidates = candidates || self.native_given.seed == CoverSeed::WalkAlways;
        let pressed = match routes {
            true => self.native_pressed(),
            false => Default::default(),
        };
        let (mut covers, mut ids) = (vec![], vec![]);
        let mut stack = if candidates { k.roots() } else { vec![] };
        while let Some(id) = stack.pop() {
            #[cfg(all(exact_canvas_draw, debug_assertions))]
            self.draw_native_visits
                .update(|[nodes, rows]| [nodes + 1, rows]);
            #[cfg(test)]
            {
                self.native_given.work += 1;
            }
            let n = k.node(id).ok_or("native layout node disappeared")?;
            stack.extend(n.children());
            if exact_kernel::invocation::is_modal_target(
                n.props.str(exact_kernel::PropId::SemanticTag),
                n.props.str(exact_kernel::PropId::AccessibilityRole),
                n.props.contains(exact_kernel::PropId::Popover),
            ) {
                ids.push(id);
            }
            if routes {
                if let Some(shape) = k.route_bar(id, &|id| pressed.contains(&id)) {
                    covers.push(shape.header);
                }
            }
        }
        let r = self.runner.as_mut().unwrap();
        let given = &mut self.native_given;
        // What the record gave and the tree no longer asks for: one probe of an index of
        // the tree's ask a row of the record.
        let asked = [
            covers
                .iter()
                .copied()
                .collect::<std::collections::BTreeSet<_>>(),
            ids.iter().copied().collect(),
        ];
        let mut gone = [vec![], vec![]];
        for (at, record) in [&given.covers, &given.blocks].into_iter().enumerate() {
            for &id in record {
                #[cfg(test)]
                {
                    given.work += match given.seed {
                        // A scan of the ask, as `Vec::contains` makes, for each row.
                        #[cfg(debug_assertions)]
                        CoverSeed::Scan => {
                            let ask = [&covers, &ids][at];
                            ask.iter()
                                .position(|&a| a == id)
                                .map_or(ask.len(), |p| p + 1)
                        }
                        _ => 1,
                    };
                }
                if !asked[at].contains(&id) {
                    gone[at].push(id);
                }
            }
        }
        #[cfg(test)]
        let (seed, gone) = match given.seed {
            CoverSeed::KeepStale => (given.seed, [vec![], vec![]]),
            #[cfg(debug_assertions)]
            CoverSeed::Rescan => {
                let [_, blocks] = gone;
                let (k, mut stale) = (r.kernel(), vec![]);
                let mut stack = k.roots();
                while let Some(id) = stack.pop() {
                    given.work += 1;
                    let n = k.node(id).ok_or("native route disappeared")?;
                    stack.extend(n.children());
                    if k.arena().cover(n.key.index).is_some() && !asked[0].contains(&id) {
                        stale.push(id);
                    }
                }
                (given.seed, [stale, blocks])
            }
            seed => (seed, gone),
        };
        let [old_covers, old_blocks] = gone;
        let block = exact_kernel::HostBlock {
            width: exact_kernel::BlockAxis::Is(self.viewport.width),
            height: exact_kernel::BlockAxis::Fit(self.viewport.height),
            tactic: Default::default(),
        };
        // Every block this pass gives is asked of the kernel before anything is written or
        // taken back, so a refused pass leaves the kernel's covers, its blocks with their
        // measured sizes, and the record as they were. A cover is refused for no live node.
        #[cfg(test)]
        let ask = !matches!(seed, CoverSeed::WriteFirst | CoverSeed::KeepRefused);
        #[cfg(not(test))]
        let ask = true;
        if ask {
            for &id in &ids {
                r.kernel()
                    .host_block_refusal(id)
                    .map_err(|e| e.to_string())?;
            }
        }
        // The seed that writes first puts back what the kernel held of each node it wrote.
        #[cfg(test)]
        let held = (seed == CoverSeed::WriteFirst).then(|| {
            let k = r.kernel();
            let covers: Vec<_> = (old_covers.iter().chain(&covers))
                .filter_map(|&id| Some((id, k.arena().cover(k.node(id)?.key.index))))
                .collect();
            let blocks: Vec<_> = (old_blocks.iter().chain(&ids))
                .filter(|&&id| k.node(id).is_some())
                .map(|&id| {
                    let given = (!k.host_block_implied(id)).then(|| k.host_block(id));
                    (id, given.flatten())
                })
                .collect();
            (covers, blocks)
        });
        let k = r.kernel_mut();
        let written = (|| -> Result<(), exact_kernel::KernelError> {
            // A node given a cover or block may have gone since, and what it was given with it.
            for &id in &old_covers {
                let _ = k.set_host_cover(id, None);
            }
            for &id in &old_blocks {
                let _ = k.set_host_block(id, None);
            }
            for &id in &covers {
                #[cfg(test)]
                if seed == CoverSeed::SkipNew
                    && k.node(id)
                        .is_some_and(|n| k.arena().cover(n.key.index).is_none())
                {
                    continue;
                }
                k.set_host_cover(id, Some(exact_kernel::HostCover::Whole))?;
            }
            for &id in &ids {
                #[cfg(test)]
                if seed == CoverSeed::SkipNew
                    && (k.host_block_implied(id) || k.host_block(id).is_none())
                {
                    continue;
                }
                k.set_host_block(id, Some(block))?;
            }
            Ok(())
        })();
        if let Err(e) = written {
            #[cfg(test)]
            if seed == CoverSeed::KeepRefused {
                (given.covers, given.blocks) = (covers, ids);
            } else if let Some((covers, blocks)) = held {
                for (id, cover) in covers {
                    let _ = k.set_host_cover(id, cover);
                }
                for (id, block) in blocks {
                    let _ = k.set_host_block(id, block);
                }
            }
            return Err(e.to_string());
        }
        (given.covers, given.blocks) = (covers, ids);
        Ok(())
    }
    pub fn native_pressed(&self) -> std::collections::BTreeSet<u32> {
        self.runner
            .as_ref()
            .map(|r| {
                #[cfg(all(exact_canvas_draw, debug_assertions))]
                let handlers = {
                    let handlers = r.handlers();
                    self.draw_native_visits
                        .update(|[nodes, rows]| [nodes, rows + handlers.len()]);
                    handlers
                };
                #[cfg(not(all(exact_canvas_draw, debug_assertions)))]
                let handlers = r.handlers();
                handlers
                    .iter()
                    .filter(|(_, h)| h.contains(&exact_plan::EventKind::Press))
                    .map(|(id, _)| *id)
                    .collect()
            })
            .unwrap_or_default()
    }
    /// The last accepted decision, or the zero record before one is accepted.
    pub fn native_decision(&self) -> NativeDecision {
        self.native_decision
    }

    pub(super) fn native_target(&self, target: Target, kind: NativeEvent) -> bool {
        #[cfg(not(exact_canvas_field_events))]
        let _ = kind;
        self.runner
            .as_ref()
            .and_then(|runner| runner.kernel().node(target.node))
            .is_some_and(|node| {
                #[cfg(exact_canvas_field_events)]
                if matches!(kind, NativeEvent::Focus | NativeEvent::Blur)
                    && node.node_type != exact_kernel::NodeType::TextInput
                {
                    return false;
                }
                let generation = node.key.generation == target.generation;
                #[cfg(test)]
                let generation =
                    generation || self.native_seed() == crate::native_tests::Seed::Generation;
                generation && node.props.bool(exact_kernel::PropId::Disabled) != Some(true)
            })
    }

    pub(super) fn check_core_native_target(
        &mut self,
        target: Target,
        kind: NativeEvent,
    ) -> Result<(), Verdict> {
        if target.revision == 0 || !self.native_target(target, kind) {
            return Err(Verdict::Dropped);
        }
        #[cfg(all(test, debug_assertions))]
        if self.native_seed() == crate::native_tests::Seed::Walk
            && target.revision == self.scene.snapshot().header.revision
        {
            let kernel = self.runner.as_ref().unwrap().kernel();
            self.scene
                .counted_input_oracle(kernel, &self.at.scene_facts())
                .map_err(|_| Verdict::Dropped)?;
        }
        let shown = self.scene.snapshot();
        #[cfg(test)]
        if self.native_seed() == crate::native_tests::Seed::Latest
            && target.revision != shown.header.revision
        {
            return Err(Verdict::Dropped);
        }
        let item = shown.item(target.node).ok_or(Verdict::Dropped)?;
        if kind == NativeEvent::Activate
            || item.node.flags & (exact_scene::flag::PRESSABLE | exact_scene::flag::EDITABLE) != 0
        {
            shown.resolve(&target).map_err(|_| Verdict::Dropped)?;
        } else {
            let revision = target.revision <= shown.header.revision;
            #[cfg(test)]
            let revision = revision || self.native_seed() == crate::native_tests::Seed::Revision;
            if !revision
                || target.generation != item.node.generation
                || item.node.flags & exact_scene::flag::DISABLED != 0
                || shown.inert(target.node)
            {
                return Err(Verdict::Dropped);
            }
        }
        let kernel = self.runner.as_ref().ok_or(Verdict::Dropped)?.kernel();
        #[cfg(debug_assertions)]
        if self.at.input_seed == Facts::SKIP_DIALOG_CONTROL
            && item.node.flags & (exact_scene::flag::PRESSABLE | exact_scene::flag::EDITABLE) == 0
        {
            return Ok(());
        }
        if self.scene.has_authored_inert(kernel) {
            if !self.scene.live_control(
                kernel,
                &self.at.scene_facts(),
                target,
                exact_scene::LiveInput::Control {
                    authored: true,
                    host_cover: true,
                },
            ) {
                return Err(Verdict::Dropped);
            }
        }
        Ok(())
    }

    pub(super) fn native_event(
        &mut self,
        publisher: Publisher,
        target: Target,
        kind: NativeEvent,
        request: u64,
        value: String,
    ) -> Verdict {
        if !self.accepts_input_publisher(publisher) {
            return Verdict::OutOfOrder;
        }
        if self.runner.is_none() {
            return Verdict::Ended;
        }
        if !self.native_target(target, kind) {
            return Verdict::Dropped;
        }
        #[cfg(exact_canvas_field_events)]
        if matches!(kind, NativeEvent::Focus | NativeEvent::Blur) {
            return self.native_field_event(target, kind);
        }
        if let Some(carrier) = &self.dialogs {
            return (carrier.hooks().observe)(self, publisher, target, kind, request, value);
        }
        self.dispatch_native(target, kind, request, value)
    }

    pub(super) fn dispatch_native(
        &mut self,
        target: Target,
        kind: NativeEvent,
        request: u64,
        value: String,
    ) -> Verdict {
        let runner = self.runner.as_mut().expect("the live target has a runner");
        let mut allowed = false;
        let mut dispatch = |kind, raw| {
            if runner.handlers_of(target.node).contains(&kind) {
                runner.dispatch(target.node, raw).map(|_| ())
            } else {
                Ok(())
            }
        };
        let result = match kind {
            NativeEvent::Key
            | NativeEvent::HoverEnter
            | NativeEvent::HoverLeave
            | NativeEvent::SwipeRight
            | NativeEvent::SwipeLeft
            | NativeEvent::DetentRelease
            | NativeEvent::HeightRelease
            | NativeEvent::TransformRelease
            | NativeEvent::DoubleTap
            | NativeEvent::LongPress
            | NativeEvent::PanRelease
            | NativeEvent::ReorderDrop => {
                unreachable!("a captured input selects its reader before legacy dispatch")
            }
            NativeEvent::Activate => dispatch(exact_plan::EventKind::Press, Raw::Press),
            NativeEvent::Close => dispatch(exact_plan::EventKind::Close, Raw::Close),
            #[cfg(exact_canvas_field_events)]
            NativeEvent::Focus | NativeEvent::Blur => unreachable!("a field event has no decision"),
            NativeEvent::RequestClose => {
                // A cancellation decision belongs to this input, never an older command.
                if !runner.take_commands().is_empty() {
                    self.at.refusal=Some("native close request has unhandled commands; implement their platform carrier".into());
                    return Verdict::CommitRefused;
                }
                let result = if runner
                    .handlers_of(target.node)
                    .contains(&exact_plan::EventKind::Cancel)
                {
                    #[cfg(exact_canvas_draw)]
                    if self.draw_surfaces.is_some() {
                        runner.dispatch_canvas_cancel(target.node).map(|_| ())
                    } else {
                        runner.dispatch(target.node, Raw::Cancel).map(|_| ())
                    }
                    #[cfg(not(exact_canvas_draw))]
                    runner.dispatch(target.node, Raw::Cancel).map(|_| ())
                } else {
                    Ok(())
                };
                let commands = runner.take_commands();
                if let Some(other) = commands.iter().find(|c| c.name != "preventDefault") {
                    self.at.refusal=Some(format!("native cancel command `{}` needs a platform carrier; remove it or implement that carrier",other.name));
                    #[cfg(test)]
                    if self.native_seed() == crate::native_tests::Seed::CommitVerdict {
                        return Verdict::CommitRefused;
                    }
                }
                allowed = commands.is_empty();
                result
            }
            NativeEvent::Navigate => {
                let mut at = Some(target.node);
                let mut root = None;
                while let Some(id) = at {
                    if runner
                        .handlers_of(id)
                        .contains(&exact_plan::EventKind::Navigate)
                    {
                        root = Some(id);
                        break;
                    }
                    at = runner.kernel().node(id).and_then(|n| n.parent);
                }
                if let Some(root) = root {
                    runner.dispatch(root, Raw::Navigate(value)).map(|_| ())
                } else {
                    runner.host_go(&value).map(|_| ())
                }
            }
        };
        let verdict = committed(&mut self.at.refusal, result);
        if verdict == Verdict::Accepted {
            self.native_decision =
                NativeDecision::new(request, target.node, target.generation, u32::from(allowed));
        }
        verdict
    }

    #[cfg(exact_canvas_field_events)]
    fn native_field_event(&mut self, target: Target, kind: NativeEvent) -> Verdict {
        let runner = self.runner.as_mut().expect("the live field has a runner");
        let (event, input) = if kind == NativeEvent::Focus {
            (exact_plan::EventKind::Focus, Raw::Focus)
        } else {
            (exact_plan::EventKind::Blur, Raw::Blur)
        };
        if !runner.handlers_of(target.node).contains(&event) {
            return Verdict::Accepted;
        }
        committed(&mut self.at.refusal, runner.dispatch(target.node, input))
    }
}
