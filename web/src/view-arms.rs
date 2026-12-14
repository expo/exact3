//! Route, conditional and keyed arms share the lexical layout used by the view.
use crate::{
    census::Census,
    expr::Scope,
    plan::Plan,
    shapes::{capture, environment},
};
use exact_plan::{ArmsId, RegionKind, RegionsId};

// A sibling push replaces the tab's stack. A visit that reads no tab item
// can keep its descriptor and membership inputs on the same lexical values.
fn unused_tab(plan: &Plan, scope: &Scope, visit: RegionsId) -> bool {
    let Some(tab) = crate::route_scroll::entry_tabs(plan, visit).flatten() else {
        return false;
    };
    if !scope.only_item_frame(tab) || plan.facts.outer_item_reads.borrow().contains(&(tab, visit)) {
        return false;
    }
    // A surrounding declaration can read the tab from its own scope even
    // when the visit only reads the declaration's result.
    let inherited = |owner: Option<ArmsId>| {
        owner.is_some_and(|arm| scope.in_region_scope(plan.arm(arm).region))
    };
    !plan.slots.iter().any(|slot| inherited(slot.owner))
        && !plan.derives.iter().any(|derive| inherited(derive.owner))
}

#[allow(clippy::too_many_arguments, reason = "Grouping adds a one-use type.")]
pub(super) fn emit(
    plan: &Plan,
    census: &mut Census,
    scope: &Scope,
    id: usize,
    kind: RegionKind,
    subject: &str,
    key: impl FnOnce(&Scope) -> Result<String, String>,
    item: &str,
    index: Option<&str>,
    arms: &[(Option<String>, Scope)],
    lazy: Option<crate::list_window::Window>,
) -> Result<String, String> {
    let joined = scope.uses_route_frames(plan);
    let env = environment(plan, scope);
    let params: String = env.iter().map(|name| format!(",{name}")).collect();
    let frame = |value: &str, row_index: &str| {
        if joined {
            let indices = index.map_or_else(String::new, |_| format!(",[{row_index},...indices]"));
            format!(",[{value},...items]{indices}")
        } else {
            params.clone()
        }
    };
    let mut render = |expr: &Option<String>, arm: &Scope, args: &str| {
        let Some(expr) = expr else {
            return "[]".to_owned();
        };
        let names = environment(plan, arm);
        let mut params = vec!["k".to_owned()];
        params.extend(names);
        let name = census
            .view_functions
            .declare(&params.join(","), &format!("return {expr}"));
        format!("{name}(k{args})")
    };
    // A conditional that selects a route by name is recorded, so the data split moves the
    // arm it calls, and only that, with the route.
    let selects = |census: &mut Census, yes: &str| {
        if !census.data_regions {
            return;
        }
        let route = crate::regions::route_test(plan, id);
        if let (Some(route), Some((arm, _))) = (route, yes.split_once('(')) {
            let test = (subject.to_owned(), arm.to_owned());
            census.route_selectors.insert(test, route.to_owned());
        }
    };
    let got = match (kind, arms) {
        (RegionKind::When, [(yes, yes_scope)]) => {
            let yes = render(yes, yes_scope, &frame("undefined", "undefined"));
            selects(census, &yes);
            format!("({subject}?{yes}:[])")
        }
        (RegionKind::When, [(yes, yes_scope), (no, no_scope)]) => {
            let args = frame("undefined", "undefined");
            let yes = render(yes, yes_scope, &args);
            let no = render(no, no_scope, &args);
            selects(census, &yes);
            format!("({subject}?{yes}:{no})")
        }
        (RegionKind::Match, [(some, some_scope), (none, none_scope)]) => {
            let some_args = if joined {
                frame(item, "undefined")
            } else {
                format!("{params},{item}")
            };
            let none_args = frame("undefined", "undefined");
            let some = render(some, some_scope, &some_args);
            let none = render(none, none_scope, &none_args);
            let select = census.view_functions.declare(
                &format!("k{params},{item}"),
                &format!("return {item}===null?{none}:{some}"),
            );
            format!("{select}(k{params},{subject})")
        }
        (RegionKind::Each, [(arm, _)]) => {
            let item_scope = scope
                .with(Some(item.into()), index.map(str::to_owned), false)
                .in_region(id as u32);
            let key_expr = key(&item_scope)?;
            let parent =
                if joined && scope.instances && unused_tab(plan, scope, RegionsId(id as u32)) {
                    if index.is_some() {
                        ",[[],indices]"
                    } else {
                        ",[],"
                    }
                    .into()
                } else {
                    capture(plan, scope)
                };
            let pattern = index.map_or_else(|| item.into(), |i| format!("[{item},{i}]"));
            let layout = match (joined, env.as_slice()) {
                (true, [_, _]) => ",[a,b]".into(),
                (true, _) => ",a".into(),
                (false, []) => String::new(),
                (false, [one]) => format!(",{one}"),
                (false, many) => format!(",[{}]", many.join(",")),
            };
            let frames = if joined {
                let indices = index.map_or_else(String::new, |i| format!(",indices=[{i},...b]"));
                format!("const items=[{item},...a]{indices};")
            } else {
                String::new()
            };
            let key = census.view_functions.declare(
                &format!("{pattern},[k{layout}]"),
                &format!("{frames}return {key_expr}"),
            );
            let instance = if scope.qualified_keys {
                if plan.facts.tx_split || plan.facts.release_single_session {
                    format!(
                        "(parentKey?parentKey.slice(0,-1)+',':'[')+'[{id},'+JSON.stringify(key)+']]'"
                    )
                } else {
                    format!("JSON.stringify([...JSON.parse(parentKey||'[]'),[{id},key]])")
                }
            } else {
                format!("'r{id}:'+key")
            };
            let arm = arm.as_deref().unwrap_or("[]");
            let row = census.view_functions.declare(
                &format!("{pattern},key,[parentKey{layout}]"),
                &format!("const k={instance};{frames}return {arm}"),
            );
            if let Some(window) = lazy {
                census.list_windows.include_lazy(window);
                return Ok(format!(
                    "windowEach({subject},{key},{row},[k{parent}],'n{}',{id},{})",
                    window.row_root,
                    usize::from(window.item_only_key)
                ));
            }
            let list_expr = if census.data_regions {
                if let Some(gate) = crate::regions::data_split::tab_panel_active_expr(
                    plan,
                    RegionsId(id as u32),
                    scope,
                    joined,
                ) {
                    format!("(({gate})?{subject}:[])")
                } else {
                    subject.to_owned()
                }
            } else {
                subject.to_owned()
            };
            format!("each({list_expr},{key},{row},[k{parent}])")
        }
        _ => return Err("resource region beyond keyed each and option match".into()),
    };
    Ok(format!("...{got}"))
}
