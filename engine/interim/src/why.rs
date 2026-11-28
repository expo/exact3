//! What `why` asks the engine about a node (LLP 1172.025 A3): the scene's nodes, a plan
//! site's or region's place, and, for a test id the plan declares and the scene lacks, the
//! region that keeps it out. Read only, and only where the development source map is
//! installed: a host's engine never calls it.
use super::*;
use exact_kernel::PropId;
use exact_plan::{ArmsId, BindingKind, NodesId, Opcode, RegionKind, StrId};
use exact_runner::instance::InstanceStep;
use exact_runner::vm::instructions;
use std::collections::BTreeSet;

/// A region that keeps a declared node out of the scene now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Exclusion {
    /// The plan site of the node it excludes.
    pub site: u64,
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
        self.mounts(|_| true)
    }

    /// Every node of the current scene that one of the plan sites `sites` made, in tree
    /// order, each with the keys of the rows it is in; none without the source map.
    pub fn mounted(&self, sites: &[u64]) -> Vec<Mounted> {
        self.mounts(|site| sites.contains(&site))
    }

    fn mounts(&self, keep: impl Fn(u64) -> bool) -> Vec<Mounted> {
        let keys = |steps: &[InstanceStep]| {
            let rows = steps.iter().filter_map(|s| match s {
                InstanceStep::Row { key, .. } => Some(json(key)),
                InstanceStep::Arm { .. } => None,
            });
            Some(rows.collect())
        };
        let shown = self.shown().into_iter().filter(|(_, site, ..)| keep(*site));
        let mounted = |(node, site, steps, test_id): Shown| Mounted {
            site,
            keys: keys(&steps),
            node: Some(node),
            test_id,
        };
        shown.map(mounted).collect()
    }

    /// Each node of the kernel's tree in order: its number, plan site, instance path and
    /// test id.
    fn shown(&self) -> Vec<Shown> {
        let Some(runner) = self.runner.as_ref().filter(|_| self.map.is_some()) else {
            return vec![];
        };
        // One traversal of the instance tree, so the walk is linear in the scene.
        let mut sites = std::collections::HashMap::new();
        for (view, site, steps) in runner.sites_all() {
            sites.entry(view).or_insert((site, steps));
        }
        let kernel = runner.kernel();
        let (mut stack, mut out) = (kernel.roots(), vec![]);
        stack.reverse();
        while let Some(node) = stack.pop() {
            let Some(shown) = kernel.node(node) else {
                continue;
            };
            stack.extend(shown.children().into_iter().rev());
            if let Some((site, steps)) = sites.remove(&node) {
                let test_id = shown.props.str(PropId::TestId).map(String::from);
                out.push((node, u64::from(site.0), steps, test_id));
            }
        }
        out
    }

    /// The place of plan node `id` (kind 0) or plan region `id` (kind 2).
    pub fn located(&mut self, kind: u8, id: u64) -> Option<Place> {
        let at = match kind {
            0 => build::At::Node(id as usize),
            _ => build::At::Region(id as usize),
        };
        let source = self.map.as_ref()?.at(at, &mut self.at.files)?;
        self.place(source)
    }

    /// For each plan node whose test id is the literal `test_id`, the outermost region on
    /// its path whose arm has no node in the scene now; none when the plan declares no such
    /// node. A declared node whose every arm is in the scene has no exclusion.
    pub fn excluded(&self, test_id: &str) -> Option<Vec<Exclusion>> {
        let plan = &self.plan;
        let declared = (0..plan.nodes.len() as u32).map(NodesId);
        let declared: Vec<_> = declared
            .filter(|n| literal(plan, *n) == Some(test_id))
            .collect();
        if declared.is_empty() || self.map.is_none() {
            return None;
        }
        let mut live = BTreeSet::new();
        for (_, _, steps, _) in self.shown() {
            for step in steps {
                live.insert(match step {
                    InstanceStep::Row { region, .. } => (region.0, 0),
                    InstanceStep::Arm { region, arm } => (region.0, arm.unwrap_or(usize::MAX)),
                });
            }
        }
        let mut out = vec![];
        for node in declared {
            let chain = arms(plan, node);
            let mut lists = vec![];
            for arm in chain {
                let region = plan.arm(arm).region;
                let r = plan.region(region);
                let index = r.arms.iter().position(|a| a == arm).unwrap_or(0);
                let (mut reads, item) = reads(plan, r.subject);
                if item {
                    reads.extend(lists.iter().cloned());
                }
                if r.kind == RegionKind::Each {
                    lists.extend(reads.iter().cloned());
                }
                if live.contains(&(region.0, index)) {
                    continue;
                }
                let (kind, now) = match (r.kind, index) {
                    (RegionKind::When, 0) => ("condition", "false"),
                    (RegionKind::When, _) => ("condition", "true"),
                    (RegionKind::Each, _) => ("list", "empty"),
                    (RegionKind::Match, 0) => ("match", "none"),
                    (RegionKind::Match, _) => ("match", "some"),
                };
                reads.sort();
                reads.dedup();
                let (site, region) = (u64::from(node.0), u64::from(region.0));
                out.push(Exclusion {
                    site,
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

type Shown = (Node, u64, Vec<InstanceStep>, Option<String>);

/// The arms on the path from the root to `node`, outermost first.
fn arms(plan: &Plan, node: NodesId) -> Vec<ArmsId> {
    let n = plan.node(node);
    let (mut parent, mut arm, mut out) = (n.parent, n.arm, vec![]);
    loop {
        if let Some(a) = arm {
            out.push(a);
            let r = plan.region(plan.arm(a).region);
            (parent, arm) = (r.parent, r.arm);
        } else if let Some(p) = parent {
            let n = plan.node(p);
            (parent, arm) = (n.parent, n.arm);
        } else {
            break;
        }
    }
    out.reverse();
    out
}

/// The test id node `n` is bound to, when that binding is one string.
fn literal(plan: &Plan, n: NodesId) -> Option<&str> {
    plan.node(n).bindings.iter().find_map(|b| {
        let b = plan.binding(b);
        if b.kind != BindingKind::Prop || b.id != PropId::TestId as u16 {
            return None;
        }
        let code = instructions(plan.read_code(plan.code(b.expr)).0).collect::<Result<Vec<_>, _>>();
        match code.ok()?.as_slice() {
            [v, r] if v.op == Opcode::Str && r.op == Opcode::Return => {
                Some(plan.str(StrId(v.args[0] as u32)))
            }
            _ => None,
        }
    })
}

/// The state paths code reads, through the derives it reads, and whether it reads a list's
/// item, index or bound value.
fn reads(plan: &Plan, code: exact_plan::Code) -> (Vec<String>, bool) {
    let (mut out, mut item, mut seen, mut todo) = (vec![], false, BTreeSet::new(), vec![code]);
    while let Some(code) = todo.pop() {
        let Ok(code) =
            instructions(plan.read_code(plan.code(code)).0).collect::<Result<Vec<_>, _>>()
        else {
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
                | Opcode::CurrentResource => {
                    out.extend(plan.resources.get(at).map(|r| plan.str(r.name).to_string()))
                }
                Opcode::PendingMutation | Opcode::FailedMutation | Opcode::FailureMutation => {
                    out.extend(plan.mutations.get(at).map(|m| plan.str(m.name).to_string()))
                }
                Opcode::LoadDerive if seen.insert(at) => {
                    todo.extend(plan.derives.get(at).map(|d| d.body))
                }
                Opcode::LoadItem | Opcode::LoadIndex | Opcode::LoadBound => item = true,
                _ => {}
            }
        }
    }
    (out, item)
}
