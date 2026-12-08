//! What `why` asks the engine about a node (LLP 1172.025 A3): the scene's nodes, a plan
//! site's or region's place, and, for a test id the plan declares and the scene lacks, the
//! region that keeps it out. Read only, and only where the development source map is
//! installed: a host's engine never calls it.
use super::*;
use contract::resolved_use::{EnclosingArm, ResolvedNode, UseViews};
use exact_kernel::PropId;
use exact_plan::{NodesId, Opcode, RegionKind};
use exact_runner::instance::InstanceStep;
use exact_runner::vm::instructions;
use std::collections::BTreeSet;

/// A presented mount and its nearest ancestor with a mount identity.
pub type SelectionMount = (Mounted, Option<Node>);

/// A region that keeps a declared node out of the scene now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Exclusion {
    /// The plan site of the node it excludes.
    pub site: u64,
    /// The compiled use of the declaration, if it is shared.
    pub use_id: Option<u32>,
    /// Public source file and byte extent of that caller, when retained.
    pub caller: Option<(String, std::ops::Range<u32>)>,
    /// The region, as the development table numbers it.
    pub region: u64,
    /// `condition` for an `if`, `list` for a `for`, `match` for a `match`.
    pub kind: &'static str,
    /// What the subject is now: `false` or `true` for a condition whose other arm is
    /// taken, `empty` for a list, `none` or `some` for a match.
    pub now: &'static str,
    /// The state paths the subject reads, through derives and the lists it is inside.
    pub reads: Vec<String>,
}

impl<S: Answering> Interim<S> {
    /// Every node of the current scene, in tree order; none without the source map.
    pub fn scene(&self) -> Vec<Mounted> {
        self.mounts::<false, _>(|_| true, |mount, _| mount)
    }

    /// The current scene's mounts in tree order with their mounted ancestry.
    pub fn selection_scene(&self) -> Vec<SelectionMount> {
        self.mounts::<true, _>(|_| true, |mount, parent| (mount, parent))
    }

    /// Every node of the current scene that one of the plan sites `sites` made, in tree
    /// order, each with the keys of the rows it is in; none without the source map.
    pub fn mounted(&self, sites: &[u64]) -> Vec<Mounted> {
        self.mounts::<false, _>(|site| sites.contains(&site), |mount, _| mount)
    }

    /// The declarations and mounted nodes made by a public source position.
    pub fn mounted_at(
        &self,
        file: &str,
        line: u32,
        col: u32,
    ) -> Option<(contract::DevelopmentLocation, Vec<u64>, Vec<Mounted>)> {
        let declared = self.map.as_ref()?.table()?.nodes_at(file, line, col);
        let location = declared.first()?.1.clone();
        let sites: Vec<_> = declared.into_iter().map(|(site, _)| site).collect();
        let nodes = self.mounted(&sites);
        Some((location, sites, nodes))
    }

    /// The plain mount identities for a plan without shared uses.
    pub fn plain_mounts(&self) -> Option<Vec<(u64, Vec<String>)>> {
        if !self.plan.component_uses.is_empty() {
            return None;
        }
        let plain =
            |_, _, site, steps: &[InstanceStep], _: Option<&str>, ()| Some((site, row_keys(steps)));
        Some(self.plain_sites::<false, _>(plain))
    }

    fn mounts<const ANCESTRY: bool, T>(
        &self,
        keep: impl Fn(u64) -> bool,
        read: impl Fn(Mounted, Option<Node>) -> T,
    ) -> Vec<T> {
        let project =
            |node, parent, site, steps: &[InstanceStep], test_id: Option<&str>, use_id| {
                keep(site).then(|| {
                    read(
                        Mounted {
                            use_id,
                            site,
                            keys: Some(row_keys(steps)),
                            node: Some(node),
                            test_id: test_id.map(str::to_owned),
                        },
                        parent,
                    )
                })
            };
        if self.plan.component_uses.is_empty() {
            return self.plain_sites::<ANCESTRY, _>(|node, parent, site, steps, id, ()| {
                project(node, parent, site, steps, id, None)
            });
        }
        let Some(runner) = self.runner.as_ref().filter(|_| self.map.is_some()) else {
            return vec![];
        };
        let sites = runner
            .sites_with_uses()
            .into_iter()
            .map(|(site, id)| (site, id.map(|id| id.0)));
        self.walk_sites::<ANCESTRY, _, _>(runner, sites, project)
    }

    fn plain_sites<const ANCESTRY: bool, T>(
        &self,
        project: impl FnMut(Node, Option<Node>, u64, &[InstanceStep], Option<&str>, ()) -> Option<T>,
    ) -> Vec<T> {
        let Some(runner) = self.runner.as_ref().filter(|_| self.map.is_some()) else {
            return vec![];
        };
        self.walk_sites::<ANCESTRY, _, _>(
            runner,
            runner.sites_all().into_iter().map(|site| (site, ())),
            project,
        )
    }

    fn walk_sites<const ANCESTRY: bool, C, T>(
        &self,
        runner: &Runner<S>,
        sites: impl Iterator<Item = ((Node, NodesId, Vec<InstanceStep>), C)>,
        mut project: impl FnMut(Node, Option<Node>, u64, &[InstanceStep], Option<&str>, C) -> Option<T>,
    ) -> Vec<T> {
        #[cfg(debug_assertions)]
        let visits = self.map.as_ref().and_then(|map| map.visits());
        let mut by_view = std::collections::HashMap::new();
        for ((view, site, steps), caller) in sites {
            #[cfg(debug_assertions)]
            if let Some(visits) = visits {
                visits.set(visits.get() + 1);
            }
            by_view.entry(view).or_insert((site, steps, caller));
        }
        let kernel = runner.kernel();
        let (mut stack, mut out) = (kernel.roots(), vec![]);
        stack.reverse();
        let mut parents = Vec::new();
        if ANCESTRY {
            parents.resize(stack.len(), None);
        }
        while let Some(node) = stack.pop() {
            let mut parent = if ANCESTRY {
                parents
                    .pop()
                    .expect("each queued node carries its mounted parent")
            } else {
                None
            };
            #[cfg(debug_assertions)]
            if let Some(visits) = visits {
                visits.set(visits.get() + 1);
            }
            let Some(shown) = kernel.node(node) else {
                continue;
            };
            if let Some((site, steps, caller)) = by_view.remove(&node) {
                let id = shown.props.str(PropId::TestId);
                out.extend(project(node, parent, site.0.into(), &steps, id, caller));
                parent = Some(node);
            }
            let children = shown.children();
            if ANCESTRY {
                parents.resize(parents.len() + children.len(), parent);
            }
            stack.extend(children.into_iter().rev());
        }
        out
    }

    /// Read and reset the work counted by development scene and site reads.
    #[cfg(debug_assertions)]
    pub fn take_development_visits(&self) -> usize {
        self.map
            .as_ref()
            .and_then(|map| map.visits())
            .map_or(0, |visits| visits.replace(0))
    }

    /// The place of plan node `id` (kind 0) or plan region `id` (kind 2).
    pub fn located(&self, kind: u8, id: u64) -> Option<Place> {
        let site = self.map.as_ref()?.table()?.get(kind, id)?;
        let [line, col, ..] = site.position;
        Some(Place {
            file: site.path.clone(),
            line,
            col,
        })
    }

    /// For each plan node whose test id is the literal `test_id`, the outermost region on
    /// its path whose arm is inactive; none when the plan declares no such node.
    pub fn excluded(&self, test_id: &str) -> Option<Vec<Exclusion>> {
        let map = self.map.as_ref()?;
        let plan = &self.plan;
        let views = UseViews::new(plan);
        let declared: Vec<_> = views
            .nodes()
            .filter(|n| n.test_id().as_deref() == Some(test_id))
            .collect();
        if declared.is_empty() {
            return None;
        }
        let live = self
            .runner
            .as_ref()
            .map_or_else(Default::default, Runner::active_regions);
        let view = exact_plan::PlanView::new(plan);
        let mut out = vec![];
        let mut files = Vec::new();
        for node in declared {
            let mut frame_reads = vec![];
            for (depth, scope) in node.arms().iter().enumerate() {
                let arm = scope.id;
                let region = plan.arm(arm).region;
                let r = plan.region(region);
                let index = view
                    .region_arms(region)
                    .iter()
                    .position(|&a| a == arm)
                    .unwrap_or(0);
                let reads = reads(plan, &node, r.subject, &node.arms()[..depth], &frame_reads);
                if live.contains(&(region, index, scope.use_id)) {
                    frame_reads.push(match r.kind {
                        RegionKind::Each | RegionKind::CollectionEach | RegionKind::Match => reads,
                        RegionKind::When | RegionKind::WithContext => Vec::new(),
                    });
                    continue;
                }
                let (kind, now) = match (r.kind, index) {
                    (RegionKind::When, 0) => ("condition", "false"),
                    (RegionKind::When, _) => ("condition", "true"),
                    (RegionKind::Each | RegionKind::CollectionEach, _) => ("list", "empty"),
                    (RegionKind::Match, 0) => ("match", "none"),
                    (RegionKind::Match, _) => ("match", "some"),
                    (RegionKind::WithContext, _) => ("context", "inactive"),
                };
                let (site, region) = (u64::from(node.node.0), u64::from(region.0));
                let caller = node.use_id.and_then(|id| {
                    let source = map.at(build::At::ComponentUse(id), &mut files)?;
                    let file = files.get(source.file as usize)?.to_str()?;
                    Some((file.to_owned(), source.start..source.end))
                });
                out.push(Exclusion {
                    site,
                    use_id: node.use_id.map(|id| id.0),
                    caller,
                    region,
                    kind,
                    now,
                    reads,
                });
                break;
            }
        }
        Some(out)
    }
}

fn row_keys(steps: &[InstanceStep]) -> Vec<String> {
    steps
        .iter()
        .filter_map(|step| match step {
            InstanceStep::Row { key, .. } => Some(json(key)),
            InstanceStep::Arm { .. } => None,
        })
        .collect()
}

/// State paths read by a subject, including the sources of its lexical bindings.
fn reads(
    plan: &Plan,
    node: &ResolvedNode<'_, '_>,
    code: exact_plan::Code,
    scopes: &[EnclosingArm],
    frames: &[Vec<String>],
) -> Vec<String> {
    let caller_depth = scopes
        .iter()
        .take_while(|scope| scope.use_id.is_none())
        .count();
    let (mut out, mut seen, mut todo) =
        (BTreeSet::new(), BTreeSet::new(), vec![(code, frames.len())]);
    while let Some((code, depth)) = todo.pop() {
        let Ok(code) = instructions(plan.code(code)).collect::<Result<Vec<_>, _>>() else {
            continue;
        };
        for i in code {
            let at = i.args[0] as usize;
            match i.op {
                Opcode::LoadSlot => {
                    out.extend(plan.slots.get(at).map(|s| plan.str(s.name).to_string()))
                }
                Opcode::LoadResource
                | Opcode::PendingResource
                | Opcode::FailedResource
                | Opcode::FailureResource
                | Opcode::CurrentResource
                | Opcode::ResourcePhase
                | Opcode::LoadResourceCurrent => {
                    out.extend(plan.resources.get(at).map(|r| plan.str(r.name).to_string()))
                }
                Opcode::PendingMutation
                | Opcode::FailedMutation
                | Opcode::FailureMutation
                | Opcode::MutationPhase
                | Opcode::MutationPhaseKeyed => {
                    out.extend(plan.mutations.get(at).map(|m| plan.str(m.name).to_string()))
                }
                Opcode::LoadDerive if seen.insert(at) => {
                    if let Some((_, code)) = node.argument(at as u32) {
                        todo.push((code, caller_depth));
                    } else if let Some(derive) = plan.derives.get(at) {
                        let owner = scopes
                            .iter()
                            .position(|scope| Some(scope.id) == derive.owner);
                        todo.push((derive.body, owner.map_or(0, |index| index + 1)));
                    }
                }
                Opcode::LoadItem | Opcode::LoadIndex | Opcode::LoadBound => {
                    if let Some(frame) = depth.checked_sub(at + 1).and_then(|i| frames.get(i)) {
                        out.extend(frame.iter().cloned());
                    }
                }
                _ => {}
            }
        }
    }
    out.into_iter().collect()
}
