use super::{expr, key_expr, outlet_key, slots, sources, view_arms, Checked};
use crate::expr::Scope;
use crate::{census::Census, plan::Plan};
use exact_plan::{ArmsId, NodesId, RegionKind, RegionsId};

pub(super) fn nested(
    plan: &Plan,
    parent: Option<NodesId>,
    arm: Option<ArmsId>,
    census: &mut Census,
    scope: &Scope,
    split: bool,
) -> Checked<String> {
    let mut rows = vec![];
    let outlet_code = outlet_key(plan);
    let outlet = outlet_code.map_or(Ok(String::new()), |code| expr(plan, code))?;
    super::nodes::emit(
        plan,
        parent,
        arm,
        census,
        scope,
        split,
        outlet_code,
        &outlet,
        &mut rows,
    )?;
    // A sparse selection visits only the route guards its own route can emit here.
    let candidates = census
        .shared_region_url
        .then(|| crate::regions::route_candidates(plan, parent, arm))
        .flatten();
    let regions: Box<dyn Iterator<Item = (usize, &exact_plan::RegionsRow)>> = match &candidates {
        Some(ids) => Box::new(ids.iter().map(|&id| (id, &plan.regions[id]))),
        None => Box::new(plan.regions_at(parent, arm)),
    };
    let lazy_window = scope
        .flat
        .then(|| crate::list_window::lazy_parent(plan, parent, !outlet.is_empty()))
        .flatten();
    for (id, region) in regions {
        #[cfg(test)]
        {
            let count = &plan.facts.publication_work.route_candidates;
            count.set(count.get() + 1);
        }
        let rid = RegionsId(id as u32);
        let region_arms = plan.region_arms(rid);
        let selected = plan.route_arm(id as u32);
        // A selected route's empty arms add no rows. Their guards are pure
        // route-name reads, so other routes add no code to this view.
        if census.shared_region_url
            && selected.is_some_and(|index| {
                region_arms
                    .get(index)
                    .is_none_or(|&arm| plan.children(None, Some(arm)) == (&[][..], &[][..]))
            })
        {
            continue;
        }

        let baked_row = crate::markup::row::subject(census, id as u32);
        let reader = baked_row.is_some();
        let subject = if let Some(subject) = baked_row {
            subject
        } else {
            match plan.baked_arms().get(&rid) {
                Some(&branch) => {
                    let Some(&arm) = region_arms.get(branch) else {
                        continue;
                    };
                    if plan.children(None, Some(arm)) == (&[][..], &[][..]) {
                        continue;
                    }
                    (branch == 0).to_string()
                }
                None => census.expression(plan, region.subject, scope, &format!("region:{id}")),
            }
        };
        // Each arm is one frame; a row binds its item (and its index, where the plan reads one), a match's first arm its value.
        let joined = crate::routes::joined(plan);
        let v = scope.next(joined);
        let indexed = joined && crate::expr::indexed(plan);
        let index = crate::expr::indexed(plan);
        let index = index.then(|| format!("x{}", v.trim_start_matches('v')));
        let key = |scope: &Scope| {
            if reader {
                Ok(format!("{v}[0]"))
            } else {
                key_expr(plan, region.key, scope)
            }
        };
        let (subject, row) = match &index {
            Some(x) if region.kind == RegionKind::Each => {
                (format!("{subject}.map((v,i)=>[v,i])"), format!("[{v},{x}]"))
            }
            _ => (subject, v.clone()),
        };
        let arms = region_arms
            .iter()
            .copied()
            .enumerate()
            .map(|(n, a)| {
                if !plan.baked_arm(a)
                    || crate::bindings::dead_length_arms(plan).contains(&a)
                    || selected.is_some_and(|selected| selected != n)
                {
                    let empty = (!census.literal_regions).then(|| "[]".to_owned());
                    return Ok((empty, scope.clone()));
                }
                if census.literal_regions && plan.children(None, Some(a)) == (&[][..], &[][..]) {
                    return Ok((None, scope.clone()));
                }
                let inner = match region.kind {
                    RegionKind::Each => scope.with(Some(v.clone()), index.clone(), false),
                    RegionKind::Match if n == 0 => {
                        scope.with(Some(v.clone()), None, subject.ends_with(".failure"))
                    }
                    _ => scope.with(None, None, false),
                }
                .in_region(id as u32);
                let body = nested(plan, None, Some(a), census, &inner, split)?;
                Ok((Some(body), inner))
            })
            .collect::<Checked<Vec<_>>>()?;
        if census.literal_regions && arms.iter().all(|(arm, _)| arm.is_none()) {
            continue;
        }
        let value = if scope.flat {
            view_arms::emit(
                plan,
                census,
                scope,
                id,
                region.kind,
                &subject,
                key,
                &v,
                index.as_deref(),
                &arms,
                lazy_window.filter(|_| region.kind == RegionKind::Each),
            )?
        } else {
            let arms = arms
                .into_iter()
                .map(|(body, _)| body.unwrap_or_else(|| "[]".into()))
                .collect::<Vec<_>>();
            let key = || key(&scope.with(Some(v.clone()), index.clone(), false));
            match (region.kind, arms.as_slice()) {
                (RegionKind::When, [a]) if indexed => format!(
                    "...({subject}?((items,indices)=>{a})([undefined,...items],[undefined,...indices]):[])"
                ),
                (RegionKind::When, [a]) if joined => {
                    format!("...({subject}?((items)=>{a})([undefined,...items]):[])")
                }
                (RegionKind::When, [a]) => format!("...({subject}?{a}:[])"),
                (RegionKind::When, [a, b]) if indexed => format!(
                    "...({subject}?((items,indices)=>{a})([undefined,...items],[undefined,...indices]):((items,indices)=>{b})([undefined,...items],[undefined,...indices]))"
                ),
                (RegionKind::When, [a, b]) if joined => format!(
                    "...({subject}?((items)=>{a})([undefined,...items]):((items)=>{b})([undefined,...items]))"
                ),
                (RegionKind::When, [a, b]) => format!("...({subject}?{a}:{b})"),
                (RegionKind::Each, [a]) if indexed && scope.qualified_keys => {
                    format!(
                        "...each({subject},([v,x])=>((items,indices)=>{})([v,...items],[x,...indices]),([v,x],key)=>((items,indices,parentKey)=>{{const k=JSON.stringify([...JSON.parse(parentKey||'[]'),[{id},key]]);return {a}}})([v,...items],[x,...indices],k))",
                        key()?
                    )
                }
                (RegionKind::Each, [a]) if indexed => format!(
                    "...each({subject},([v,x])=>((items,indices)=>{})([v,...items],[x,...indices]),([v,x],key)=>((items,indices)=>{{const k='r{id}:'+key;return {a}}})([v,...items],[x,...indices]))",
                    key()?
                ),
                (RegionKind::Each, [a]) if joined && scope.qualified_keys => format!(
                    "...each({subject},v=>((items)=>{})([v,...items]),(v,key)=>((items,parentKey)=>{{const k=JSON.stringify([...JSON.parse(parentKey||'[]'),[{id},key]]);return {a}}})([v,...items],k))",
                    key()?
                ),
                (RegionKind::Each, [a]) if joined => format!(
                    "...each({subject},v=>((items)=>{})([v,...items]),(v,key)=>((items)=>{{const k='r{id}:'+key;return {a}}})([v,...items]))",
                    key()?
                ),
                (RegionKind::Each, [a]) if scope.qualified_keys => {
                    format!(
                        "...each({subject},{}=>{},({row},key)=>((parentKey)=>{{const k=JSON.stringify([...JSON.parse(parentKey||'[]'),[{id},key]]);return {a}}})(k))",
                        if index.is_some() {
                            format!("({row})")
                        } else {
                            row.clone()
                        },
                        key()?
                    )
                }
                (RegionKind::Each, [a]) => format!(
                    "...each({subject},{}=>{},({row},key)=>{{const k='r{id}:'+key;return {a}}})",
                    if index.is_some() {
                        format!("({row})")
                    } else {
                        row.clone()
                    },
                    key()?
                ),
                (RegionKind::Match, [a, b]) if indexed => format!(
                    "...(({v})=>((items,indices)=>{v}===null?{b}:{a})([{v},...items],[undefined,...indices]))({subject})"
                ),
                (RegionKind::Match, [a, b]) => format!("...(({v})=>{v}===null?{b}:{a})({subject})"),
                _ => return Err("resource region beyond keyed each and option match".into()),
            }
        };
        if region.kind == RegionKind::Each
            && lazy_window.is_none()
            && !crate::viewport_list::retained(plan, id)
        {
            plan.facts.view_each.set(true);
        }
        rows.push((
            plan.region_order(rid),
            crate::viewport_list::region(plan, id, scope, value, census)?,
        ));
    }
    rows.sort_by_key(|r| r.0);
    let root = parent.is_none() && arm.is_none();
    let rows = rows.into_iter().map(|r| r.1).collect::<Vec<_>>().join(",");
    let mut initializers = Vec::new();
    if let Some(owner) = arm.filter(|_| parent.is_none()) {
        let dynamic = plan
            .slots
            .iter()
            .any(|s| s.owner == Some(owner) && sources::delayed(plan, s));
        if dynamic || scope.instances {
            for (i, id) in slots(plan).iter().enumerate() {
                let slot = &plan.slots[*id as usize];
                if slot.owner == Some(owner) {
                    initializers.push(if sources::delayed(plan, slot) {
                        let value = crate::list_maximum::admit(
                            plan,
                            slot.ty,
                            census.expression(plan, slot.init, scope, &format!("slot:{id}")),
                            plan.str(slot.name),
                        );
                        format!("routeLocal({i},k,()=>{value})")
                    } else {
                        format!("routeLocal({i},k)")
                    });
                }
            }
        }
    } else if root
        && plan
            .slots
            .iter()
            .any(|s| s.owner.is_none() && sources::delayed(plan, s))
    {
        initializers.push("initialize()".into());
    }
    if !initializers.is_empty() {
        return Ok(format!("({},[{rows}])", initializers.join(",")));
    }
    Ok(
        if lazy_window.is_some() && rows.starts_with("windowEach(") {
            rows
        } else {
            format!("[{rows}]")
        },
    )
}
