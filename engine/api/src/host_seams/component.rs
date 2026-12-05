//! Compiled-once component instance frames, pure indexing and derive lookup (LLP 1191 S4a).
use super::deps::{self, ReadsTable};
use super::site_index::{Site, SiteEntry};
use super::vm::{Frame, Trap};
use exact_plan::{ArgsId, ArmsId, Code, ComponentUsesId, Plan, RegionsId};

/// Component frame evaluator entries for the expression VM.
#[derive(Debug)]
pub struct ComponentLinks {
    /// Look up a component prop derive from the active frame stack.
    pub derive: fn(&Plan, &[Frame], u32, usize) -> Result<Option<(Code, usize)>, Trap>,
}

/// Linked component frame evaluator.
pub static COMPONENTS: ComponentLinks = ComponentLinks { derive };

pub fn index(plan: &Plan, entries: &mut Vec<SiteEntry>) {
    entries.retain(|(_, _, site)| !matches!(site, Site::Region(r) if plan.is_component_region(*r)));
    entries.extend(plan.component_uses.iter().enumerate().map(|(i, u)| {
        let site = Site::Component(ComponentUsesId(i as u32));
        ((u.parent, u.arm), u.order, site)
    }));
}

pub fn prop_reads(plan: &Plan, derive: u32) -> Option<deps::Reads> {
    plan.component_prop(derive)?;
    let mut reads = deps::Reads::default();
    reads.frames = 1;
    reads.fields = !0;
    Some(reads)
}

pub fn use_reads(
    plan: &Plan,
    scan: &dyn Fn(Code, Option<ArmsId>) -> deps::Reads,
) -> (ReadsTable, Vec<deps::Reads>) {
    let uses = &plan.component_uses;
    let args = uses
        .iter()
        .map(|u| {
            let mut reads = deps::Reads::default();
            for a in u.args.iter() {
                reads.union(&scan(plan.arg(a).expr, u.arm), 0);
            }
            reads
        })
        .collect();
    (args, vec![deps::Reads::default(); uses.len()])
}

pub fn dependency_site(plan: &Plan, id: ComponentUsesId) -> Site {
    Site::Region(plan.arm(arm(plan, id)).region)
}

pub fn fold(
    plan: &Plan,
    id: ComponentUsesId,
    args: &ReadsTable,
    regions: &[deps::Reads],
) -> deps::Reads {
    let mut reads = args[id.0 as usize].clone();
    reads.union(&regions[plan.arm(arm(plan, id)).region.0 as usize], 0);
    reads
}

pub fn arm(plan: &Plan, id: ComponentUsesId) -> ArmsId {
    plan.component_def(plan.component_use(id).def).arm
}

fn use_of(f: &Frame) -> Option<(ComponentUsesId, u64)> {
    let (u, owner) = f
        .item
        .is_none()
        .then(|| f.key.as_deref()?.as_str())??
        .split_once(':')?;
    Some((
        ComponentUsesId(u32::from_str_radix(u, 16).ok()?),
        u64::from_str_radix(owner, 16).ok()?,
    ))
}

fn derive(
    plan: &Plan,
    frames: &[Frame],
    derive: u32,
    pc: usize,
) -> Result<Option<(Code, usize)>, Trap> {
    let Some((def_id, prop_idx)) = plan.component_prop(derive) else {
        return Ok(None);
    };
    let target = plan.arm(plan.component_def(def_id).arm).region.0;
    let Some((depth, use_id)) = frames
        .iter()
        .enumerate()
        .rev()
        .filter(|(_, f)| f.region == Some(target))
        .find_map(|(i, f)| Some((i, use_of(f)?.0)))
    else {
        return Err(Trap::BadScope { pc, depth: 0 });
    };
    Ok(Some((
        plan.arg(ArgsId(plan.component_use(use_id).args.start + prop_idx))
            .expr,
        depth,
    )))
}
