//! Compiled-once component instance frames, linked by use (LLP 1191 S4a).

use super::{deps::ReadsTable, index::SiteEntry, *};
use exact_model::InstanceKey;
use exact_plan::{ArgsId, Code, ComponentUsesId};

pub(super) const COMPONENT_REGION_BIT: u32 = 0x4000_0000;

/// Component frame evaluator entries, linked only when `plan.component_defs` is non-empty.
#[derive(Debug)]
pub struct ComponentLinks {
    pub(crate) reader: exact_plan::ComponentPlanLink,
    pub(crate) root_regions: fn(&Plan) -> usize,
    pub(super) sites: fn(&Plan, bridge::KeyframesLink) -> SiteIndex,
    pub(super) arm: fn(&Plan, ComponentUsesId) -> ArmsId,
    pub(super) create:
        fn(&mut Update<'_>, ComponentUsesId, &[Frame]) -> Result<Child, InstanceError>,
    pub(crate) update:
        fn(&mut RegionInst, &mut Update<'_>, &[Frame]) -> Result<bool, InstanceError>,
    pub(crate) derive: fn(&Plan, &[Frame], u32, usize) -> Result<Option<(Code, usize)>, Trap>,
}

/// Linked component frame evaluator.
pub static COMPONENTS: ComponentLinks = ComponentLinks {
    reader: exact_plan::ComponentPlanLink::LINKED,
    root_regions,
    sites: |plan, keyframes| SiteIndex::build::<true>(plan, keyframes, Some(&COMPONENTS)),
    arm,
    create,
    update,
    derive,
};

fn root_regions(plan: &Plan) -> usize {
    let view = exact_plan::PlanView::new(plan);
    (0..plan.regions.len())
        .filter(|&i| {
            let id = RegionsId(i as u32);
            view.region_parent(id).is_none()
                && view.region_arm(id).is_none()
                && !plan.is_component_region(id)
        })
        .count()
}

pub(super) fn index(plan: &Plan, view: &exact_plan::PlanView, entries: &mut Vec<SiteEntry>) {
    entries.retain(|(_, _, site)| !matches!(site, Site::Region(r) if plan.is_component_region(*r)));
    entries.extend((0..plan.component_uses.len()).map(|i| {
        let id = ComponentUsesId(i as u32);
        let site = Site::Component(id);
        (
            (view.component_use_parent(id), view.component_use_arm(id)),
            view.component_use_order(id),
            site,
        )
    }));
}

pub(super) fn prop_reads(plan: &Plan, derive: u32) -> Option<deps::Reads> {
    plan.component_prop(derive)?;
    let mut reads = deps::Reads::default();
    reads.frames = 1;
    reads.fields = !0;
    Some(reads)
}

pub(super) fn use_reads(
    plan: &Plan,
    view: &exact_plan::PlanView,
    scan: &dyn Fn(Code, Option<ArmsId>) -> deps::Reads,
) -> (ReadsTable, Vec<deps::Reads>) {
    let uses = &plan.component_uses;
    let args = uses
        .iter()
        .enumerate()
        .map(|(i, u)| {
            let arm = view.component_use_arm(ComponentUsesId(i as u32));
            let mut reads = deps::Reads::default();
            for a in u.args.iter() {
                reads.union(&scan(plan.arg(a).expr, arm), 0);
            }
            reads
        })
        .collect();
    (args, vec![deps::Reads::default(); uses.len()])
}

pub(super) fn dependency_site(plan: &Plan, id: ComponentUsesId) -> Site {
    Site::Region(plan.arm(arm(plan, id)).region)
}

pub(super) fn fold(
    plan: &Plan,
    id: ComponentUsesId,
    args: &ReadsTable,
    regions: &[deps::Reads],
) -> deps::Reads {
    let mut reads = args[id.0 as usize].clone();
    reads.union(&regions[plan.arm(arm(plan, id)).region.0 as usize], 0);
    reads
}

fn arm(plan: &Plan, id: ComponentUsesId) -> ArmsId {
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

fn create(
    u: &mut Update<'_>,
    use_id: ComponentUsesId,
    frames: &[Frame],
) -> Result<Child, InstanceError> {
    let plan = u.env.plan;
    let arm = arm(plan, use_id);
    let parent = frames
        .iter()
        .rev()
        .find_map(|f| Some(use_of(f)?.1))
        .unwrap_or(0);
    let path = frames
        .iter()
        .filter(|f| f.item.is_some())
        .map(|f| {
            f.key
                .as_deref()
                .and_then(key_text)
                .unwrap_or_else(|| f.index.unwrap_or(0).to_string())
        })
        .collect();
    let key = InstanceKey::new(parent, use_id.0, path, u.ids.next_mount());
    let deps = &u.sites.data.deps.component_uses[use_id.0 as usize];
    let has_slots =
        plan.slots.iter().any(|s| s.owner == Some(arm)) || deps.row_slots || deps.opaque;
    let slots = has_slots.then(|| Rc::new(RefCell::new(BTreeMap::new())));
    let token = Value::str(&format!("{:x}:{:x}", key.use_or_slot_site, key.owner_key()));
    let frame = ArmFrame {
        bound: Some(token),
        row: slots.clone(),
        region: Some(COMPONENT_REGION_BIT | plan.arm(arm).region.0),
    };
    let inner = with_frame(frames, frame.scope());
    if let Some(slots) = slots.as_ref() {
        region::init_owned(u, arm, slots, &inner)?;
    }
    let roots = realize(u, None, Some(arm), &inner)?;
    Ok(Child::Region(RegionInst {
        region: RegionsId(COMPONENT_REGION_BIT | use_id.0),
        subject: None,
        active: Active::Arm {
            arm: Some(0),
            frame,
            roots,
        },
    }))
}

fn update(
    inst: &mut RegionInst,
    u: &mut Update<'_>,
    frames: &[Frame],
) -> Result<bool, InstanceError> {
    u.within(u.recording().then_some(Step::Region(inst.region)), |u| {
        let id = (inst.region.0 & !COMPONENT_REGION_BIT) as usize;
        if !u.stale(&u.sites.data.deps.component_uses[id]) {
            return Ok(false);
        }
        let Active::Arm { frame, roots, .. } = &mut inst.active else {
            unreachable!()
        };
        let dirty = if u.stale(&u.sites.data.deps.use_args[id]) {
            !0
        } else {
            0
        };
        let saved = u.enter(dirty, frame.row.as_ref());
        let scope = frame.scope();
        let res = u.within(u.recording().then_some(Step::Arm), |u| {
            u.with_frame(frames, scope, |u, inner| update_all(u, roots, inner))
        });
        u.leave(saved);
        res
    })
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

pub(crate) fn mounted_use(frames: &[Frame]) -> Option<ComponentUsesId> {
    frames.iter().rev().find_map(|frame| Some(use_of(frame)?.0))
}
