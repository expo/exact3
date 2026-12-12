//! Platform turns retain list regions as DOM ranges; no element wraps their rows.
use crate::{expr::Scope, plan::Plan};
use exact_plan::RegionKind;
type Checked<T> = Result<T, String>;
pub(crate) fn enabled(plan: &Plan) -> bool {
    crate::resource::sources::platforms(plan)
        && plan
            .regions
            .iter()
            .enumerate()
            .any(|(id, _)| retained_region(plan, id))
}
fn retained_region(plan: &Plan, id: usize) -> bool {
    plan.regions[id].kind == RegionKind::Each && !crate::list_window::contains_region(plan, id)
}
pub(crate) fn retained(plan: &Plan, id: usize) -> bool {
    crate::resource::sources::platforms(plan) && retained_region(plan, id)
}
pub(crate) const TOP: &str = "row.group?row.top:row.attrs['data-route-top']===true";

pub(crate) fn region(
    plan: &Plan,
    id: usize,
    scope: &Scope,
    value: String,
    census: &mut crate::census::Census,
) -> Checked<String> {
    if !retained(plan, id) {
        return Ok(value);
    }
    let r = &plan.regions[id];
    let mut codes = vec![r.subject, r.key];
    let mut navigation = false;
    for arm in r.arms.iter() {
        let (child, pane) = crate::bindings::codes(plan, None, Some(arm));
        codes.extend(child);
        navigation |= pane;
    }
    // A tab stack can change the pane even when the captured visit stays equal.
    let deps = crate::bindings::subtree_inputs(plan, codes, scope, navigation)?;
    let inputs = crate::shapes::inputs(plan, scope, deps);
    let rows = value
        .strip_prefix("...")
        .ok_or("viewport list needs its declared spread")?;
    let inert = if plan.facts.development {
        "($work.patchRows++,row.inert===true)"
    } else {
        "row.inert===true"
    };
    let top = if crate::routes::split::active(plan, census) {
        format!(",top:children.some(row=>{TOP})")
    } else {
        String::new()
    };
    let compute = format!("const children={rows};return {{group:true,key:'viewport-list:{id}'+k,inert:children.every(row=>{inert}){top},children}};");
    if scope.flat {
        let name = census.view_functions.compute(plan, scope, &compute);
        Ok(format!("viewportList({id},k,{inputs},{name})"))
    } else {
        Ok(format!("viewportList({id},k,{inputs},()=>{{{compute}}})"))
    }
}
pub(crate) const STABLE_CURSOR: &str = "let cursor=parent.firstElementChild,focus;";
const DOM_HOOKS:&[(&str,&str)]=&[
        ("const old=new Map();for(const n of parent.children)old.set(old.has(n.dataset.k)?Symbol():n.dataset.k,n);", "const old=viewportOld(parent),next=new Map();parent._slots=next;"),
        ("let cursor=parent.firstElementChild;", "let cursor=viewportCursor(parent,parent.firstChild);"),
        ("for(const row of rows){", "for(const row of rows){if(row.group){let unit=old.get(row.key);const fresh=!unit;old.delete(row.key);if(!unit)unit=viewportRange(parent,row,old,cursor);next.set(row.key,unit);patch(unit,row.children);if(!fresh&&unit.start!==cursor)viewportMove(parent,unit,cursor);cursor=viewportCursor(parent,unit.end.nextSibling);continue;}"),
        ("let node=old.get(row.key);", "let node=old.get(row.key);if(node)next.set(row.key,node);"),
        ("node.dataset.k=row.key;}", "node.dataset.k=row.key;}next.set(row.key,node);"),
    ];
pub(crate) fn dom(plan: &Plan, mut source: String, retire: &str) -> Checked<String> {
    if !enabled(plan) {
        return Ok(source);
    }
    let hook = crate::active::events::replace_once;
    for &(from, to) in DOM_HOOKS {
        source = hook(&source, from, to)?;
    }
    let anchor = "cursor=cursor.nextElementSibling";
    if source.matches(anchor).count() != 2 {
        return Err("viewport list needs both DOM cursor advances".into());
    }
    source = source.replace(anchor, "cursor=viewportCursor(parent,cursor.nextSibling)");
    let mut runtime = if plan.facts.flat_view.get() {
        hook(RUNTIME, "inputs.length===old.inputs.length&&inputs.every((value,i)=>cacheEqual(value,old.inputs[i]))", "shapeSameInputs(inputs,old.inputs)")?
    } else {
        RUNTIME.to_owned()
    };
    let remove = if retire.is_empty() {
        "node=>node.remove()".into()
    } else {
        format!("node=>{{{retire}node.remove();}}")
    };
    runtime = hook(&runtime, "/*viewport.remove*/", &remove)?;
    for (from, to) in [
        ("/*viewport.copy*/", "$work.domScans+=parent._slots.size;"),
        ("/*viewport.foreign*/", "$work.domScans++;"),
        ("/*viewport.scan*/", "$work.domScans++;"),
        ("/*viewport.range*/", "$work.domScans++;"),
        ("/*viewport.transfer*/", "$work.domScans++;"),
        ("/*viewport.flatten*/", "$work.patchRows+=rows.length;"),
    ] {
        runtime = hook(&runtime, from, if plan.facts.development { to } else { "" })?;
    }
    source.push_str(&runtime);
    if crate::list_window::containment(plan) {
        source.push_str(&hook(
            STYLE_RUNTIME,
            "/*viewport.style*/",
            if plan.facts.development {
                "$work.patchRows+=rows.length;"
            } else {
                ""
            },
        )?);
    }
    Ok(source)
}
const TURN_HOOKS: &[(&str, &str)] = &[
    (
        "const saved=snapshot();",
        "const saved=snapshot();viewportBegin();",
    ),
    (
        "function cacheRefuse(){",
        "function cacheRefuse(){viewportRollback();",
    ),
];
const TURN_END: (&str, &str) = (
    "turn.error=error;}return verdict;}",
    "turn.error=error;}viewportEnd();return verdict;}",
);
pub(crate) fn finish(plan: &Plan, mut source: String) -> Checked<String> {
    if !enabled(plan) {
        return Ok(source);
    }
    let hook = crate::active::events::replace_once;
    for &(from, to) in TURN_HOOKS {
        source = hook(&source, from, to)?;
    }
    if !plan.facts.drawings.enabled() {
        source = hook(&source, TURN_END.0, TURN_END.1)?;
    }
    if crate::bindings::scoped(plan) {
        source=hook(&source,"cache.delete(key.slice(2));","cache.delete(key.slice(2));if(key.startsWith('b|viewport-list:'))viewportForget(key.slice(2));")?;
    }
    Ok(source)
}
pub(crate) fn preserve(plan: &Plan, source: String, retire: &str, window: bool) -> Checked<String> {
    let platforms = crate::resource::sources::platforms(plan);
    if !platforms && !window {
        return Ok(source);
    }
    let anchor = if enabled(plan) {
        "let cursor=viewportCursor(parent,parent.firstChild);"
    } else if source.contains(STABLE_CURSOR) {
        // The patcher that leaves a focused row in place declares its focus
        // beside the cursor.
        STABLE_CURSOR
    } else {
        "let cursor=parent.firstElementChild;"
    };
    let keys = if enabled(plan) {
        "rows.flatMap(row=>row.group&&!old.has(row.key)?[row.key,...viewportFlatten(row.children).map(child=>child.key)]:[row.key])"
    } else {
        "rows.map(row=>row.key)"
    };
    let count = if plan.facts.development && platforms {
        "$work.patchRows+=rows.length;$work.domScans+=old.size;"
    } else {
        ""
    };
    let (open, close) = if platforms {
        ("", "")
    } else {
        ("if(parent._windowRail){", "}")
    };
    crate::active::events::replace_once(
        &source,
        anchor,
        &format!(
            "{open}{count}const wanted=new Set({keys});for(const [key,node]of old)if(!wanted.has(key)){{{retire}node.remove();old.delete(key);}}{close}{anchor}"
        ),
    )
}
pub(crate) fn adopt_rows(plan: &Plan, development: bool, startup: bool) -> &'static str {
    if startup {
        if development {
            "const children=parent===r?Array.from(parent.children).filter(n=>n.dataset.k!==undefined):parent.children;if(children.length!==rows.length){hostAdoptionAgrees=false;return;}rows.forEach((row,i)=>{const node=children[i];"
        } else {
            "const children=parent===r?Array.from(parent.children).filter(n=>n.dataset.k!==undefined):parent.children;if(children.length!==rows.length)return;rows.forEach((row,i)=>{const node=children[i];"
        }
    } else if enabled(plan) && development {
        "rows=viewportFlatten(rows);if(parent.children.length!==rows.length)hostAdoptionAgrees=false;let cursor=parent.firstElementChild;rows.forEach(row=>{while(cursor&&(!cursor.dataset.k||cursor.localName!==row.tag))cursor=cursor.nextElementSibling;const node=cursor;if(!node){hostAdoptionAgrees=false;return;}cursor=node.nextElementSibling;"
    } else if enabled(plan) {
        "rows=viewportFlatten(rows);let cursor=parent.firstElementChild;rows.forEach(row=>{while(cursor&&(!cursor.dataset.k||cursor.localName!==row.tag))cursor=cursor.nextElementSibling;const node=cursor;if(!node)return;cursor=node.nextElementSibling;"
    } else if development {
        "let children=parent.children;if(parent===r&&globalThis.exactSessionCold&&children.length!==rows.length)children=Array.from(children).filter(node=>!['script','style','template'].includes(node.localName));if(children.length!==rows.length){hostAdoptionAgrees=false;return;}rows.forEach((row,i)=>{const node=children[i];"
    } else if plan.facts.tx_split {
        "let children=parent.children;if(parent===r&&children.length!==rows.length)children=Array.from(children).filter(n=>n.localName!=='script');if(children.length!==rows.length)return;rows.forEach((row,i)=>{const node=children[i];"
    } else {
        "if(parent.children.length!==rows.length)return;rows.forEach((row,i)=>{const node=parent.children[i];"
    }
}
const RUNTIME: &str = r#"
const viewportRegions=new Map(),viewportJournals=[];
function viewportBegin(){viewportJournals.push(new Map());}
function viewportRemember(identity){const journal=viewportJournals.at(-1);if(journal&&!journal.has(identity))journal.set(identity,viewportRegions.get(identity));}
function viewportRollback(){const journal=viewportJournals.at(-1);if(!journal)return;for(const [identity,entry]of journal)if(entry)viewportRegions.set(identity,entry);else viewportRegions.delete(identity);journal.clear();}
function viewportEnd(){const journal=viewportJournals.pop(),parent=viewportJournals.at(-1);if(parent)for(const [identity,entry]of journal)if(!parent.has(identity))parent.set(identity,entry);}
function viewportForget(identity){viewportRemember(identity);viewportRegions.delete(identity);}
function viewportList(id,key,inputs,compute){const identity='viewport-list:'+id+'|'+key,old=viewportRegions.get(identity);if(old&&inputs.length===old.inputs.length&&inputs.every((value,i)=>cacheEqual(value,old.inputs[i])))bindingCache.set(identity,old);const value=kept('viewport-list:'+id,key,inputs,compute),entry=bindingCache.get(identity);if(entry!==old){viewportRemember(identity);viewportRegions.set(identity,entry);}return value;}

function viewportFlatten(rows){/*viewport.flatten*/return rows.flatMap(row=>row.group?viewportFlatten(row.children):[row]);}
function viewportCursor(parent,node){while(node&&node!==parent.end&&!node._viewportEdge&&!node.dataset?.k){/*viewport.foreign*/node=node.nextSibling;}return node===parent.end?null:node;}
function viewportOld(parent){if(parent._slots){/*viewport.copy*/return new Map(parent._slots);}const old=new Map();for(const node of parent.children){/*viewport.scan*/if(!node.dataset.k)continue;old.set(old.has(node.dataset.k)?Symbol():node.dataset.k,node);}return old;}
function viewportMove(parent,unit,cursor){viewportNodes(unit,node=>parent.insertBefore(node,cursor));}
function viewportNodes(unit,visit){let node=unit.start;while(node){const next=node===unit.end?null:node.nextSibling;/*viewport.range*/visit(node);node=next;}}
function viewportRange(parent,row,old,cursor){const start=document.createComment(''),end=document.createComment(''),physical=parent.physical||parent;start._viewportEdge=end._viewportEdge=true;const slots=new Map();for(const child of viewportFlatten(row.children)){/*viewport.transfer*/const node=old.get(child.key);if(node){slots.set(child.key,node);old.delete(child.key);}}const first=slots.values().next().value,last=Array.from(slots.values()).at(-1);parent.insertBefore(start,first||cursor);parent.insertBefore(end,last?last.nextSibling:cursor);return {start,end,physical,_slots:slots,get firstChild(){const node=start.nextSibling;return node===end?null:node;},insertBefore(node,before){physical.insertBefore(node,before||end);},remove(){viewportNodes(this,/*viewport.remove*/);}};}
"#;
const STYLE_RUNTIME: &str = r#"
const viewportStyles=new WeakMap();
function viewportStyleRows(rows,style){/*viewport.style*/return rows.map(row=>{if(!row.group)return {...row,attrs:{...row.attrs,style:(row.attrs.style||'')+style}};const old=viewportStyles.get(row);if(old?.style===style)return old.value;const value={...row,children:viewportStyleRows(row.children,style)};viewportStyles.set(row,{style,value});return value;});}
"#;
#[cfg(test)]
mod tests {
    use super::*;
    fn contained_plan() -> exact_plan::Plan {
        let source = crate::events::replace_once(
            include_str!("../tests/fixtures/viewport/paged.contract"),
            "text item height=40",
            "text item height=40 min-height=0",
        )
        .unwrap();
        contract::compile(&source).unwrap()
    }
    #[test]
    fn seeded_list_hooks_refuse_missing_or_duplicate_anchors() {
        let compiled = contained_plan();
        let plan = Plan::new(&compiled);
        let runtime = crate::control_emission::row_runtime();
        let source = crate::bindings::dom(
            &runtime,
            false,
            "",
            false,
            crate::control_emission::ROW_PLACEMENT,
        )
        .unwrap();
        assert!(dom(&plan, source.clone(), "").is_ok());
        for &(anchor, _) in DOM_HOOKS {
            for value in [String::new(), anchor.repeat(2)] {
                assert!(dom(&plan, source.replace(anchor, &value), "").is_err());
            }
        }
        let generated = dom(&plan, source.clone(), "").unwrap();
        assert!(preserve(&plan, generated.clone(), "", false).is_ok());
        for value in [
            String::new(),
            "let cursor=viewportCursor(parent,parent.firstChild);".repeat(2),
        ] {
            assert!(preserve(
                &plan,
                generated.replace(
                    "let cursor=viewportCursor(parent,parent.firstChild);",
                    &value
                ),
                "",
                false,
            )
            .is_err());
        }
        let source = include_str!("mutation.js");
        let hooks = &[("adopt-rows", adopt_rows(&plan, false, false))];
        let marker = "/*control.adopt-rows*/";
        assert!(crate::control_emission::parts(source, hooks).is_ok());
        for replacement in [String::new(), marker.repeat(2)] {
            assert!(
                crate::control_emission::parts(&source.replace(marker, &replacement), hooks)
                    .is_err()
            );
        }
    }
    #[test]
    fn retained_list_journals_restore_reused_versions_and_nested_publications() {
        for seed in ["", "rollback", "nested"] {
            let runtime = match seed {
                "rollback" => RUNTIME.replace(
                    "for(const [identity,entry]of journal)if(entry)",
                    "for(const [identity,entry]of [])if(entry)",
                ),
                "nested" => RUNTIME.replace(
                    "if(parent)for(const [identity,entry]of journal)",
                    "if(false)for(const [identity,entry]of journal)",
                ),
                _ => RUNTIME.into(),
            };
            let check = r#"
const assert=Object.assign(value=>{if(!value)throw Error('cache assertion');},{equal:(actual,expected)=>{if(!Object.is(actual,expected))throw Error('cache assertion '+actual+' != '+expected);}});let version=0,value=0,calls=0;
const read=id=>viewportList(id,'k',[version],()=>({value,calls:++calls}));read(0);read(1);
viewportBegin();version=1;value=1;read(0);viewportBegin();read(1);viewportEnd();
viewportRollback();cacheRefuse();version=0;value=0;viewportEnd();
const before=calls;assert.equal(read(0).value,0);assert.equal(read(1).value,0);assert.equal(calls,before);
viewportBegin();version=1;value=2;read(0);viewportRollback();cacheRefuse();viewportEnd();
version=0;value=0;viewportBegin();version=1;value=3;assert.equal(read(0).value,3);viewportEnd();
viewportBegin();viewportForget('viewport-list:0|k');viewportRollback();viewportEnd();assert(viewportRegions.has('viewport-list:0|k'));
viewportForget('viewport-list:0|k');viewportForget('viewport-list:1|k');assert.equal(viewportRegions.size,0);
"#;
            let script = format!(
                "{}{}{}{}",
                crate::bindings::EQUALITY,
                crate::bindings::RUNTIME,
                runtime,
                check
            );
            let output = std::process::Command::new("bun")
                .args(["-e", &script])
                .output()
                .unwrap();
            assert_eq!(
                output.status.success(),
                seed.is_empty(),
                "{seed}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
    #[test]
    fn seeded_publication_hooks_require_every_anchor() {
        let compiled = contained_plan();
        let plan = Plan::new(&compiled);
        plan.facts.binding_graph.set(true);
        let anchors = TURN_HOOKS
            .iter()
            .map(|(from, _)| *from)
            .chain([TURN_END.0, "cache.delete(key.slice(2));"])
            .collect::<Vec<_>>();
        let source = anchors.join(";");
        assert!(finish(&plan, source.clone()).is_ok());
        for anchor in anchors {
            for replacement in [String::new(), anchor.repeat(2)] {
                assert!(finish(&plan, source.replace(anchor, &replacement)).is_err());
            }
        }
    }
}
