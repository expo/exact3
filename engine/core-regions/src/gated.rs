//! A render in which a gate decides, at each node, whether the node's children render: a
//! navigation tab's panel holds its contents back until its first selection (LLP 1190 C4).
//! It renders as [`Forest::render`] and [`Forest::occurrence`] do. An occurrence hands a
//! keyed region that is a node's only content to its caller's hook to keep, as the forest
//! does, where no node of the gate's encloses it: a region inside a panel renders with the
//! panel's occurrence. Only the panel link renders through it. Every item here is generic over the gate and
//! reaches the forest through its fields and its public entries alone, so a product without
//! the link holds none of it and the forest's own traversal is compiled as without it.
use super::{
    within_tracking, CallerScope, Enclosing, Forest, Fresh, Hook, Keyed, Rendered, SlotLink, Sole,
    SoleSite,
};
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use alloc::collections::BTreeMap;
use core::marker::PhantomData;
use exact_core::keyed::instances::{Context, Instances, LocalWrites};
use exact_core::keyed::schedule::{Group, Site};
use exact_core::keyed::tree::Node;
use exact_core_eval::{run, ReadSite, ResourcePart, Scope, Step, Trap};
use exact_plan::{NodesId, Opcode, Plan, RegionKind, SlotsId, Value};

/// How a node stands at a gate.
#[derive(Clone, Copy, PartialEq)]
pub enum Stand {
    /// No node of the gate's.
    Free,
    /// The gate's node, its children rendered.
    Open,
    /// The gate's node, its children held back.
    Held,
}

/// Whether a node's children render where it stands.
pub trait Gate {
    /// How the node declared `id` stands at `path`.
    fn holds(
        &mut self,
        id: u32,
        path: &str,
        previous: &Instances<Value>,
        writes: &LocalWrites<Value>,
        live: &mut Instances<Value>,
    ) -> Stand;
}

/// What a render through `G` carries down the forest.
struct Walk<'a, 'h, G> {
    forest: &'a Forest,
    p: &'a Plan,
    previous: &'a Instances<Value>,
    writes: &'a LocalWrites<Value>,
    gate: &'a mut G,
    /// The bytes the render's rows charge, together.
    charged: usize,
    /// Keeps a keyed region that is a node's only content, where the caller keeps them.
    keep: Option<&'a mut (dyn Sole + 'h)>,
    /// The frames entered, outermost first, for a region `keep` renders.
    frames: Vec<Enclosing>,
    /// How many open nodes of the gate's enclose the node being rendered.
    inside: usize,
    track_owned: bool,
}

/// A whole render, as [`Forest::render`], through `gate`.
pub fn render<G: Gate>(
    forest: &Forest,
    p: &Plan,
    scope: &mut dyn Scope,
    previous: &Instances<Value>,
    writes: &LocalWrites<Value>,
    gate: &mut G,
    hook: &mut Hook<'_>,
) -> Result<(Vec<Node<Value>>, Instances<Value>), Trap> {
    let mut walk = Walk {
        forest,
        p,
        previous,
        writes,
        gate,
        charged: 0,
        track_owned: hook.as_deref().is_some_and(Sole::tracks_owned),
        keep: hook.as_deref_mut(),
        frames: Vec::new(),
        inside: 0,
    };
    let (mut live, mut rows) = (Instances::default(), Vec::new());
    let at = (forest.tree.root, "");
    walk.append(at, scope, &Context::default(), &mut live, &mut rows, None)?;
    Ok((rows, live))
}

/// One occurrence of the keyed region `region`, as [`Forest::occurrence`] renders it,
/// through `gate`: a keyed region that is a node's only content outside the gate's nodes
/// renders through `hook`.
#[allow(clippy::too_many_arguments)]
pub fn occurrence<G: Gate>(
    forest: &Forest,
    (region, path): (u32, &str),
    context: &Context<Value>,
    p: &Plan,
    scope: &mut dyn Scope,
    (previous, writes): (&Instances<Value>, &LocalWrites<Value>),
    live: &mut Instances<Value>,
    (keyed, index): (&Keyed, usize),
    gate: &mut G,
    hook: &mut Hook<'_>,
) -> Result<Rendered, Trap> {
    let earlier = scope.reads().map(core::mem::take);
    let mut walk = Walk {
        forest,
        p,
        previous,
        writes,
        gate,
        charged: 0,
        track_owned: hook.as_deref().is_some_and(Sole::tracks_owned),
        keep: hook.as_deref_mut(),
        frames: Vec::new(),
        inside: 0,
    };
    let mut rows = Vec::new();
    let frame = Enclosing {
        region,
        value: Some(keyed.item.clone()),
        index: Some(index),
        context: Default::default(),
    };
    let at = (region, 0, path, keyed.identity.as_str());
    let result = (|| {
        if let Some(keep) = walk.keep.as_deref_mut() {
            keep.charge_outer(p, keyed.bytes)?;
        }
        walk.arm(at, frame, scope, context, live, &mut rows, None)
    })();
    let reads = match (scope.reads(), earlier) {
        (Some(now), Some(mut earlier)) => {
            let mine = core::mem::take(now);
            earlier.extend(mine.iter().copied());
            *now = earlier;
            mine
        }
        _ => Default::default(),
    };
    result.map_err(|e| e.at(ReadSite::Region(region)))?;
    Ok(Rendered {
        nodes: rows,
        reads,
        bytes: walk.charged + keyed.bytes,
    })
}

impl<G: Gate> Walk<'_, '_, G> {
    fn outer(&mut self, bytes: usize, body: &[Step]) -> Result<(), Trap> {
        self.charge(bytes, body)?;
        if let Some(keep) = self.keep.as_deref_mut() {
            keep.charge_outer(self.p, bytes)?;
        }
        Ok(())
    }

    fn charge(&mut self, bytes: usize, body: &[Step]) -> Result<(), Trap> {
        self.charged = self.charged.saturating_add(bytes);
        if self.charged > exact_plan::strings::MAX_STRING {
            return Err(Trap::ValueTooLarge {
                pc: body.last().map_or(0, |s| s.pc),
            });
        }
        Ok(())
    }

    /// A text or test-id binding the reference refuses is unset, not a failure.
    fn text(&mut self, body: &[Step], scope: &mut dyn Scope) -> Result<Option<Value>, Trap> {
        let value = match run(body, self.p, scope) {
            Err(e) if e.refused() => return Ok(None),
            value => value?,
        };
        if !value.is_str() {
            return Err(Trap::TypeMismatch {
                pc: body.last().map_or(0, |s| s.pc),
                op: Opcode::Return,
            });
        }
        self.outer(value.text_len(), body)?;
        Ok(Some(value))
    }

    /// One branch of a region: `(region, branch, path, key)`, in the frame `frame` encloses,
    /// its state entered and its nodes appended to `rows`.
    #[allow(clippy::too_many_arguments)]
    fn arm(
        &mut self,
        (region, branch, path, key): (u32, usize, &str, &str),
        frame: Enclosing,
        scope: &mut dyn Scope,
        context: &Context<Value>,
        live: &mut Instances<Value>,
        rows: &mut Vec<Node<Value>>,
        slot_chain: Option<&SlotLink<'_>>,
    ) -> Result<(), Trap> {
        let i = region as usize;
        let Some(arm) = self.p.regions[i].arms.iter().nth(branch) else {
            return Ok(());
        };
        let prefix = format!("{path}:{}:{key}", key.len());
        self.outer(prefix.len(), &self.forest.regions[i].subject)?;
        let next = arm.0 as usize;
        let mut inner = Context::default();
        if self.forest.scoped {
            let (p, previous, writes) = (self.p, self.previous, self.writes);
            let initializers = &self.forest.initializers[next];
            let (value, index) = (frame.value.clone(), frame.index);
            within_tracking(
                core::slice::from_ref(&frame),
                scope,
                self.track_owned,
                |frame| {
                    let entered = live.enter_in(
                        previous,
                        writes,
                        context,
                        prefix.clone(),
                        value.clone(),
                        index,
                        Some(region),
                        || {
                            let mut init = Init::<G> {
                                initializing: BTreeMap::new(),
                                frame: &mut *frame,
                                gate: PhantomData,
                            };
                            for (slot, body) in initializers {
                                let value = run(body, p, &mut init)?;
                                let ty = p.slot(*slot).ty;
                                if !value.conforms(p, ty) {
                                    return Err(Trap::SlotValue {
                                        slot: slot.0 as usize,
                                        typed: value.typed(p, ty),
                                    });
                                }
                                init.initializing.insert(slot.0, value);
                            }
                            Ok(init.initializing)
                        },
                    )?;
                    inner = entered;
                    Ok(())
                },
            )?;
        }
        let frame = Enclosing {
            context: inner.clone(),
            ..frame
        };
        let kept = self.keep.is_some();
        if kept {
            self.frames.push(frame.clone());
        }
        let result = within_tracking(
            core::slice::from_ref(&frame),
            scope,
            self.track_owned,
            |scope| {
                let at = (Group::Arm(arm.0), prefix.as_str());
                self.append(at, scope, &inner, live, rows, slot_chain)
            },
        );
        if kept {
            self.frames.pop();
        }
        result
    }

    /// The children of `group` at `prefix`, appended to `rows`.
    fn append(
        &mut self,
        (group, prefix): (Group, &str),
        scope: &mut dyn Scope,
        context: &Context<Value>,
        live: &mut Instances<Value>,
        rows: &mut Vec<Node<Value>>,
        slot_chain: Option<&SlotLink<'_>>,
    ) -> Result<(), Trap> {
        let forest = self.forest;
        for (position, (_, site)) in forest.tree.children(group).iter().enumerate() {
            let path = format!("{prefix}/{position}");
            match site {
                Site::Node(id) => {
                    if !self.p.node(NodesId(*id)).handlers.is_empty() {
                        live.bind(path.clone(), *id, context);
                    }
                    self.outer(path.len(), &[])?;
                    let p = self.p;
                    let mut node =
                        forest
                            .nodes
                            .evaluate(*id, path.clone(), |field, (id, body)| {
                                let value = if field.unsets_on_refusal() {
                                    self.text(body, scope)
                                } else {
                                    run(body, p, scope).and_then(|v| {
                                        self.outer(v.text_len(), body)?;
                                        Ok(Some(exact_core_eval::one_nan(v)))
                                    })
                                };
                                value.map_err(|e| e.at(ReadSite::Binding(*id)))
                            })?;
                    let stand = (self.gate).holds(*id, &path, self.previous, self.writes, live);
                    let sole = match forest.tree.children(Group::Node(*id)) {
                        [(_, Site::Branch(i))] if forest.regions[*i as usize].key.is_some() => {
                            Some(*i)
                        }
                        _ => None,
                    };
                    match (sole, self.keep.as_deref_mut()) {
                        _ if stand == Stand::Held => {}
                        (Some(region), Some(keep))
                            if keep.keeps(p, region, stand != Stand::Free || self.inside != 0) =>
                        {
                            let site = SoleSite {
                                region,
                                path: format!("{path}/0"),
                                node: path,
                                frames: self.frames.clone(),
                                context: context.clone(),
                            };
                            let (children, bytes) =
                                keep.render(forest, site, p, scope, self.writes, live)?;
                            self.charge(bytes, &[])
                                .map_err(|e| e.at(ReadSite::Region(region)))?;
                            node.children = children;
                        }
                        _ => {
                            let open = usize::from(stand == Stand::Open);
                            self.inside += open;
                            let at = (Group::Node(*id), path.as_str());
                            let below = self.append(
                                at,
                                scope,
                                context,
                                live,
                                &mut node.children,
                                slot_chain,
                            );
                            self.inside -= open;
                            below?;
                        }
                    }
                    rows.push(node);
                }
                Site::Branch(i) => self
                    .branch(*i, &path, scope, context, live, rows, slot_chain)
                    .map_err(|e| e.at(ReadSite::Region(*i)))?,
                Site::Use(use_idx) => {
                    let u = &self.p.component_uses[*use_idx as usize];
                    let def = self.p.component_def(u.def);
                    let carrier_region = self.p.arm(def.arm).region.0;
                    let args = &forest.use_args[*use_idx as usize];
                    let use_tag = format!("u{use_idx}");
                    let use_path = format!("{path}:{}:{use_tag}", use_tag.len());
                    let use_frame = self.p.use_frame(exact_plan::ComponentUsesId(*use_idx));
                    let def_frame = self.p.def_frame(u.def);
                    let framed = def_frame.is_some() || use_frame.is_some();
                    let (cache, prop_vals) = if framed {
                        let mut vals = Vec::with_capacity(args.len());
                        let mut cached = Vec::with_capacity(args.len());
                        for body in args {
                            let v = run(body, self.p, scope)?;
                            vals.push(v.clone());
                            cached.push(Some(v));
                        }
                        (cached, alloc::rc::Rc::<[Value]>::from(vals))
                    } else {
                        (
                            vec![None; args.len()],
                            alloc::rc::Rc::<[Value]>::from(&[][..]),
                        )
                    };
                    let mut frame = crate::ComponentFrame {
                        carrier_region,
                        props_start: def.props.start,
                        args,
                        cache,
                        context: context.clone(),
                        initializing: BTreeMap::new(),
                        outer: scope,
                    };
                    let next_context = if framed {
                        let p = self.p;
                        let initializers = &forest.initializers[def.arm.0 as usize];
                        let entered = live.enter_component(
                            self.previous,
                            self.writes,
                            context,
                            use_path.clone(),
                            carrier_region,
                            *use_idx,
                            def.props.start,
                            prop_vals,
                            || {
                                for (slot, body) in initializers {
                                    let value = run(body, p, &mut frame)?;
                                    let ty = p.slot(*slot).ty;
                                    if !value.conforms(p, ty) {
                                        return Err(Trap::SlotValue {
                                            slot: slot.0 as usize,
                                            typed: value.typed(p, ty),
                                        });
                                    }
                                    frame.initializing.insert(slot.0, value);
                                }
                                Ok(core::mem::take(&mut frame.initializing))
                            },
                        )?;
                        frame.context = entered.clone();
                        entered
                    } else {
                        context.clone()
                    };
                    let next_slot = SlotLink {
                        def: u.def.0,
                        slot_arm: use_frame.and_then(|uf| uf.slot_arm.map(|a| a.0)),
                        caller_context: context.clone(),
                        up: slot_chain,
                    };
                    let at = (Group::Arm(def.arm.0), use_path.as_str());
                    self.append(at, &mut frame, &next_context, live, rows, Some(&next_slot))?;
                }
                Site::Slot(slot_idx) => {
                    let sl = &self.p.component_slots[*slot_idx as usize];
                    let mut cur = slot_chain;
                    let found = loop {
                        match cur {
                            Some(link) if link.def == sl.def.0 => break Some(link),
                            Some(link) => cur = link.up,
                            None => break None,
                        }
                    };
                    if let Some(link) = found {
                        if let Some(fill_arm) = link.slot_arm {
                            let slot_tag = format!("s{slot_idx}");
                            let slot_path = format!("{path}:{}:{slot_tag}", slot_tag.len());
                            let mut caller = CallerScope {
                                context: &link.caller_context,
                                base: scope,
                            };
                            let at = (Group::Arm(fill_arm), slot_path.as_str());
                            self.append(
                                at,
                                &mut caller,
                                &link.caller_context,
                                live,
                                rows,
                                link.up,
                            )?;
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// The region `region` at `path`: the branch its subject takes, or each item of a keyed
    /// one, as the region's visit renders them.
    #[allow(clippy::too_many_arguments)]
    fn branch(
        &mut self,
        region: u32,
        path: &str,
        scope: &mut dyn Scope,
        context: &Context<Value>,
        live: &mut Instances<Value>,
        rows: &mut Vec<Node<Value>>,
        slot_chain: Option<&SlotLink<'_>>,
    ) -> Result<(), Trap> {
        let row = &self.forest.regions[region as usize];
        if let Some(key) = &row.key {
            // Every key is charged to the shared budget before any item renders, as
            // `Region::visit` charges them.
            let (forest, p) = (self.forest, self.p);
            let charge = |bytes| self.outer(bytes, key);
            let items = forest.charged_occurrences(region, p, scope, &Fresh, charge)?;
            for (index, keyed) in items.keyed {
                let frame = Enclosing {
                    region,
                    value: Some(keyed.item),
                    index: Some(index),
                    context: Default::default(),
                };
                let at = (region, 0, path, keyed.identity.as_str());
                self.arm(at, frame, scope, context, live, rows, slot_chain)?;
            }
            return Ok(());
        }
        let subject = run(&row.subject, self.p, scope)?;
        let mismatch = Trap::TypeMismatch {
            pc: row.subject.last().map_or(0, |s| s.pc),
            op: Opcode::Return,
        };
        let (branch, value) = match self.p.regions[region as usize].kind {
            RegionKind::Match => match &subject {
                Value::Option(some) => (usize::from(some.is_none()), some.as_deref().cloned()),
                _ => return Err(mismatch),
            },
            _ => (usize::from(!subject.as_bool().ok_or(mismatch)?), None),
        };
        let frame = Enclosing {
            region,
            value,
            index: None,
            context: Default::default(),
        };
        let key = branch.to_string();
        self.arm(
            (region, branch, path, &key),
            frame,
            scope,
            context,
            live,
            rows,
            slot_chain,
        )
    }
}

/// An arm's frame while its initializers run: each sees the values of those before it.
struct Init<'a, G> {
    initializing: BTreeMap<u32, Value>,
    frame: &'a mut dyn Scope,
    gate: PhantomData<G>,
}

impl<G> Scope for Init<'_, G> {
    fn component_prop(
        &mut self,
        plan: &Plan,
        derive: u32,
        pc: usize,
        depth: usize,
    ) -> Result<Option<Value>, Trap> {
        self.frame.component_prop(plan, derive, pc, depth)
    }
    fn slot(&mut self, id: SlotsId, pc: usize) -> Result<Value, Trap> {
        match self.initializing.get(&id.0) {
            Some(v) => Ok(v.clone()),
            None => self.frame.slot(id, pc),
        }
    }
    fn derive(&mut self, id: u32, pc: usize) -> Result<Value, Trap> {
        self.frame.derive(id, pc)
    }
    fn resource(&mut self, index: u32, part: ResourcePart, pc: usize) -> Result<Value, Trap> {
        self.frame.resource(index, part, pc)
    }
    fn mutation(&mut self, index: usize, failed: bool, pc: usize) -> Result<Value, Trap> {
        self.frame.mutation(index, failed, pc)
    }
    fn resource_failure(&mut self, index: usize, pc: usize) -> Result<Value, Trap> {
        self.frame.resource_failure(index, pc)
    }
    fn mutation_failure(&mut self, index: usize, pc: usize) -> Result<Value, Trap> {
        self.frame.mutation_failure(index, pc)
    }
    fn executable(&self, id: u32) -> Option<alloc::rc::Rc<[Step]>> {
        self.frame.executable(id)
    }
    fn cut(&self, region: Option<u32>) -> Option<u16> {
        self.frame.cut(region)
    }
    fn clock(&mut self) -> Option<f64> {
        self.frame.clock()
    }
    fn routes(&self) -> Option<&exact_core_eval::routes::Routes> {
        self.frame.routes()
    }
    fn refuse(&mut self, intent: &str, message: &str) {
        self.frame.refuse(intent, message)
    }
    fn bound(&self, depth: u16, pc: usize) -> Result<Value, Trap> {
        self.frame.bound(depth, pc)
    }
    fn item(&self, depth: u16, pc: usize) -> Result<Value, Trap> {
        self.frame.item(depth, pc)
    }
    fn reads(&mut self) -> Option<&mut alloc::collections::BTreeSet<usize>> {
        self.frame.reads()
    }
    fn index(&self, depth: u16, pc: usize) -> Result<Value, Trap> {
        self.frame.index(depth, pc)
    }
}
