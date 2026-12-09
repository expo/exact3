//! Contract Slate v1 Web runtime (`LLP 1229.005` D2–D4):
//! - 6-row load phase truth table, `else F` vs `.current: T?`, separate `keep` cache, `reqGen` fencing;
//! - 2-axis send truth table, `exclusive`/`queue(cap, key)`/`latest`/`parallel(cap)` admission,
//!   in-place keyed waiting replacement at cap, and single-turn 5-step `L0 -> L1 -> Step 3 -> L2`
//!   settlement with nested L1 snapshot rollback (`faulted = true` on semantic error, `false` on
//!   `TurnAborted`) and `conclude == false` Step 1 short-circuit;
//! - `persist_keys` (`localStorage` under `exact.state.<key>`) and `mount_hooks` (`on mount:` once).
//!
//! Emits **`0 B`** on plans that use none of these Slate tables or phase opcodes (`P9`), keeping
//! `apps/hello`, `saves.rs`, `feed.rs`, `form.rs`, and all legacy plans byte-identical.

use crate::census::Census;
use crate::plan::Plan;
use crate::resource::{expr, quote};
use exact_plan::{ActionsId, MutationsId, Opcode, ResourcesId};
use exact_runner::vm::instructions;

type Checked<T> = Result<T, String>;

/// Whether `plan` uses Slate v1 async tables, persist keys, mount hooks, or phase opcodes.
pub(crate) fn uses_slate(plan: &Plan) -> bool {
    !plan.mutation_policies.is_empty()
        || !plan.load_settlements.is_empty()
        || !plan.mount_hooks.is_empty()
        || !plan.persist_keys.is_empty()
        || uses_slate_phase_opcodes(plan)
}

/// Whether `plan` requires the transactional `mutation.js` Slate runtime rather than the
/// lightweight `resource.js` carrier (`P9`: simple `load ... else ...` apps stay on `resource.js`).
pub(crate) fn needs_transactional(plan: &Plan) -> bool {
    if !plan.mutation_policies.is_empty()
        || !plan.mount_hooks.is_empty()
        || !plan.persist_keys.is_empty()
        || plan
            .load_settlements
            .iter()
            .any(|r| r.keep || r.on_ok.is_some() || r.on_err.is_some() || r.on_settled.is_some())
    {
        return true;
    }
    let written = crate::active::writable(plan);
    if plan.resources.iter().any(|r| {
        r.args.iter().any(|a| {
            crate::active::access(plan, plan.arg(a).expr, Opcode::LoadSlot)
                .iter()
                .any(|s| written.contains(s))
        })
    }) {
        return true;
    }
    let mut has_mut_phase = false;
    plan.each_code(&mut |code| {
        if has_mut_phase {
            return;
        }
        for ins in instructions(plan.code(code)).flatten() {
            if matches!(ins.op, Opcode::MutationPhase | Opcode::MutationPhaseKeyed) {
                has_mut_phase = true;
                break;
            }
        }
    });
    has_mut_phase
}

fn uses_slate_phase_opcodes(plan: &Plan) -> bool {
    let mut found = false;
    plan.each_code(&mut |code| {
        if found {
            return;
        }
        for ins in instructions(plan.code(code)).flatten() {
            if matches!(
                ins.op,
                Opcode::ResourcePhase
                    | Opcode::LoadResourceCurrent
                    | Opcode::MutationPhase
                    | Opcode::MutationPhaseKeyed
            ) {
                found = true;
                break;
            }
        }
    });
    found
}

fn replace_inclusive(
    src: &str,
    start_pat: &str,
    end_pat: &str,
    replacement: &str,
) -> Checked<String> {
    let start = src
        .find(start_pat)
        .ok_or_else(|| format!("slate_settlement: missing start marker `{start_pat}`"))?;
    let rest = &src[start..];
    let rel_end = rest
        .find(end_pat)
        .ok_or_else(|| format!("slate_settlement: missing end marker `{end_pat}`"))?;
    let end = start + rel_end + end_pat.len();
    let mut out = String::with_capacity(src.len() + replacement.len());
    out.push_str(&src[..start]);
    out.push_str(replacement);
    out.push_str(&src[end..]);
    Ok(out)
}

fn lower_action_fn(
    plan: &Plan,
    aid: ActionsId,
    params: &str,
    census: &mut Census,
    label: &str,
) -> String {
    let body = census.expression(
        plan,
        plan.action(aid).body,
        &crate::expr::Scope::default(),
        label,
    );
    format!("({params})=>{{{body}}}")
}

/// Wire Slate v1 async runtime overrides into the transactional `mutation.js` runtime.
/// Returns `runtime` untouched (`0 B` overhead) when `!uses_slate(plan)`.
pub(crate) fn wire(
    plan: &Plan,
    mut runtime: String,
    reached: &[u32],
    census: &mut Census,
    delivery: bool,
) -> Checked<String> {
    if !uses_slate(plan) {
        return Ok(runtime);
    }

    // 1. Preserve `held` array in `snapshot()`.
    if runtime.contains("active:[...m.active],waiting:[...m.waiting]") {
        runtime = runtime.replace(
            "active:[...m.active],waiting:[...m.waiting]",
            "active:[...m.active],held:m.held?[...m.held]:[],waiting:[...m.waiting]",
        );
    }

    // 2. Build Slate metadata initializer for loads and sends.
    let mut init = String::from("let $slateNI=false;");
    if !plan.resources.is_empty() {
        for i in 0..plan.resources.len() {
            let row = plan.load_settlement_for(0, ResourcesId(i as u32));
            let keep = row.is_some_and(|r| r.keep);
            let on_ok = row
                .and_then(|r| r.on_ok)
                .map(|aid| lower_action_fn(plan, aid, "p0", census, &format!("slate:load_ok:{i}")))
                .unwrap_or_else(|| "null".into());
            let on_err = row
                .and_then(|r| r.on_err)
                .map(|aid| lower_action_fn(plan, aid, "p0", census, &format!("slate:load_err:{i}")))
                .unwrap_or_else(|| "null".into());
            let on_settled = row
                .and_then(|r| r.on_settled)
                .map(|aid| {
                    lower_action_fn(plan, aid, "", census, &format!("slate:load_settled:{i}"))
                })
                .unwrap_or_else(|| "null".into());
            init.push_str(&format!(
                "Object.assign(resources[{i}],{{slate:true,enabled:false,hasCurrent:false,payload:null,faulted:false,sgen:0,keep:{keep},keepKey:null,keepVal:null,reqGen:0,onOk:{on_ok},onErr:{on_err},onSettled:{on_settled}}});"
            ));
        }
    }
    if !plan.mutations.is_empty() {
        for i in 0..plan.mutations.len() {
            let row = plan.mutation_policy_for(0, MutationsId(i as u32));
            let policy = row.map_or(0u8, |r| r.policy);
            let cap = row.map_or(0u8, |r| r.cap);
            let key_fn = match row.filter(|r| r.key.len > 0) {
                Some(r) => {
                    let ke = expr(plan, r.key)?;
                    format!("(...$a)=>{{const [p0,p1,p2,p3,p4,p5]=$a;return {ke};}}")
                }
                None => "null".into(),
            };
            let on_ok = row
                .and_then(|r| r.on_ok)
                .map(|aid| {
                    lower_action_fn(plan, aid, "p0,p1", census, &format!("slate:send_ok:{i}"))
                })
                .unwrap_or_else(|| "null".into());
            let on_err = row
                .and_then(|r| r.on_err)
                .map(|aid| {
                    lower_action_fn(plan, aid, "p0,p1", census, &format!("slate:send_err:{i}"))
                })
                .unwrap_or_else(|| "null".into());
            let on_settled = row
                .and_then(|r| r.on_settled)
                .map(|aid| {
                    lower_action_fn(plan, aid, "p0", census, &format!("slate:send_settled:{i}"))
                })
                .unwrap_or_else(|| "null".into());
            init.push_str(&format!(
                "Object.assign(mutations[{i}],{{slate:true,policy:{policy},cap:{cap},settled:null,faulted:false,settledKey:null,sgen:0,held:[],keyFn:{key_fn},onOk:{on_ok},onErr:{on_err},onSettled:{on_settled}}});"
            ));
        }
        init.push_str(concat!(
            "for(const m of mutations){if(!m.slate)continue;",
            "m.atCap=()=>{const a=m.active.length+m.held.length,w=m.waiting.length;",
            "return m.policy===0?a>0||w>0:m.policy===1?w>=m.cap:m.policy===3?a>=m.cap:false;};",
            "m.kPending=k=>{const s=String(k);return m.active.some(e=>e.key===s)||m.waiting.some(e=>e.key===s)||m.held.some(e=>e.key===s);};",
            "m.kOk=k=>m.settled==='ok'&&m.settledKey===String(k);",
            "m.kAtCap=k=>{const s=String(k),a=m.active.length+m.held.length,w=m.waiting.length;",
            "return m.policy===1?w>=m.cap&&!m.waiting.some(e=>e.key===s):m.policy===0?a>0||w>0:m.policy===3?a>=m.cap:false;};}",
        ));
    }

    // 3. Patch delivery functions (`sync`, `send`, `gates`, `deliver`) when delivery is active.
    if delivery {
        if runtime.contains(
            "function sync(){for(const m of mutations){m.pending=!!(m.active.length||m.waiting.length);if(m.active.some(e=>!e.capability))m.failure=null;}}",
        ) {
            runtime = runtime.replace(
                "function sync(){for(const m of mutations){m.pending=!!(m.active.length||m.waiting.length);if(m.active.some(e=>!e.capability))m.failure=null;}}",
                concat!(
                    "function sync(){for(const m of mutations){",
                    "m.pending=!!(m.active.length||m.waiting.length||(m.held&&m.held.length));",
                    "if(!m.slate&&m.active.some(e=>!e.capability))m.failure=null;",
                    "if(m.slate)m.sgen++;}}",
                ),
            );
        }

        if runtime.contains("function scan(stood){const now=sample();for(const m of mutations){") {
            runtime = runtime.replace(
                "function scan(stood){const now=sample();for(const m of mutations){",
                "function scan(stood){const now=sample();for(const m of mutations){if(m.slate)continue;",
            );
        }

        let send_end = "mutation.active.push(head);}}";
        if runtime.contains("function send(index,source,args){") && runtime.contains(send_end) {
            let finite_check = if runtime.contains("args.forEach(finite);") {
                "args.forEach(finite);"
            } else {
                ""
            };
            let new_send = format!(
                concat!(
                    "function send(index,source,args){{{finite}",
                    "const m=mutations[index],key=m.keyFn?String(m.keyFn(...args)):null,",
                    "head={{mutation:index,source,args:[...args],key,number:++sequence}},",
                    "b=!idle(m)||m.waiting.length>0||(m.held&&m.held.length>0);",
                    "if(m.slate){{",
                    "if(m.policy===0&&b)throw Error($slateNI?'QueueFull':'TurnAborted');",
                    "if(m.policy===1&&b){{",
                    "if(key!==null){{const pos=m.waiting.findIndex(w=>w.key===key);if(pos>=0){{m.waiting[pos]=head;m.sgen++;return;}}}}",
                    "if(m.waiting.length>=m.cap)throw Error($slateNI?'QueueFull':'TurnAborted');",
                    "m.waiting.push(head);m.sgen++;return;}}",
                    "if(m.policy===2&&b){{m.waiting=[head];m.sgen++;return;}}",
                    "if(m.policy===3&&m.active.length+(m.held?m.held.length:0)>=m.cap)throw Error($slateNI?'QueueFull':'TurnAborted');",
                    "head.request=requestFor(source,args);m.active.push(head);m.sgen++;return;}}",
                    "if(m.mode==='newest'&&b)m.waiting=[head];",
                    "else if(m.mode==='queue'&&b){{if(m.waiting.length>=64)throw Error('queue full');m.waiting.push(head);}}",
                    "else{{if(m.mode==='parallel'&&m.active.length>=64)throw Error('parallel full');head.request=requestFor(source,args);m.active.push(head);}}}}",
                ),
                finite = finite_check,
            );
            runtime = replace_inclusive(
                &runtime,
                "function send(index,source,args){",
                send_end,
                &new_send,
            )?;
        }

        let gates_end = "forced.clear();}";
        if !crate::resource::sources::keyed(plan)
            && runtime.contains("function gates(){const before=resources.map(r=>r.enabled);")
            && runtime.contains(gates_end)
        {
            let new_gates = concat!(
                "function gates(){const before=resources.map(r=>r.enabled);let changed;",
                "do{changed=false;for(const r of resources){if(typeof r.gate!=='function')continue;",
                "const enabled=!!r.gate();if(enabled!==r.enabled){r.enabled=enabled;",
                "if(!enabled){r.reqGen=(r.reqGen||0)+1;r.pending=false;r.failed=false;r.failure=null;r.active=null;",
                "r.hasCurrent=false;r.payload=null;if(r.i)r.value=r.i();r.k='';r.current=false;",
                "if(!r.keep){r.keepKey=null;r.keepVal=null;}r.sgen=(r.sgen||0)+1;}",
                "else{r.pending=true;r.failed=false;r.failure=null;r.sgen=(r.sgen||0)+1;}changed=true;}}}while(changed);",
                "resources.forEach((r,index)=>{if(typeof r.gate!=='function')return;",
                "if(!r.enabled){r.pending=r.failed=false;r.failure=r.active=null;return;}",
                "const q=r.request(),k=q.method+'\\0'+q.url+'\\0'+q.body,reopened=before[index]===false,d=!!(r.k&&r.k!==k);",
                "if(reopened){if(r.keep&&r.keepKey===k){r.hasCurrent=true;r.payload=r.keepVal;r.value=r.keepVal;r.current=true;}",
                "else{r.keepKey=null;r.keepVal=null;r.hasCurrent=false;r.payload=null;if(r.i)r.value=r.i();r.current=false;}}",
                "else if(d){r.keepKey=null;r.keepVal=null;r.hasCurrent=false;r.payload=null;if(r.i)r.value=r.i();r.current=false;}",
                "if(reopened||forced.has(index)||d){r.reqGen=(r.reqGen||0)+1;r.pending=true;r.failed=false;r.failure=null;r.k=k;",
                "r.active={resource:index,request:q,forced:forced.has(index)||reopened,reqGen:r.reqGen};r.sgen=(r.sgen||0)+1;}});forced.clear();}",
            );
            runtime = replace_inclusive(
                &runtime,
                "function gates(){const before=resources.map(r=>r.enabled);",
                gates_end,
                new_gates,
            )?;
        }

        // Single-turn 5-step Slate settlement inside `deliver`:
        // replaces the `const apply=answer=>()=>{...};` body while preserving all surrounding
        // door checks, `dialogBusy`, `reply.recovery`, and `complete` wrappers!
        let apply_start = "const apply=answer=>()=>{";
        let apply_end = "const result=turn(apply(decodeReply(entry,reply)));";
        if runtime.contains(apply_start) && runtime.contains(apply_end) {
            let guard_settled = if runtime.contains("routeSettled.add(entry.resource);") {
                "routeSettled.add(entry.resource);"
            } else {
                ""
            };
            let new_apply = format!(
                concat!(
                    "const $runSlateL1=(target,primary,settled,a0,a1)=>{{",
                    "if(!primary&&!settled)return;",
                    "const l1Saved=snapshot(),l1Forced=new Set(forced),l1Edits=edits.length,prevNI=$slateNI;",
                    "$slateNI=true;",
                    "try{{",
                    "if(primary)primary(a0,a1);",
                    "for(const [i,v]of edits.splice(l1Edits))applyWrite(i,v);",
                    "if(settled)settled(a1);",
                    "for(const [i,v]of edits.splice(l1Edits))applyWrite(i,v);",
                    "view();",
                    "}}catch(err){{",
                    "putBack(l1Saved);forced=l1Forced;edits.length=l1Edits;",
                    "if(!err||err.message!=='TurnAborted'){{target.faulted=true;target.sgen=(target.sgen||0)+1;}}",
                    "}}finally{{$slateNI=prevNI;}}}};",
                    "const apply=answer=>()=>{{const success=!answer.failure;",
                    "if(entry.mutation===undefined){{",
                    "const row=resources[entry.resource];",
                    "if(entry.reqGen!==undefined&&entry.reqGen!==row.reqGen)return;",
                    "row.active=null;row.pending=false;row.failed=!success;row.failure=answer.failure||null;row.faulted=false;",
                    "if(success){{row.value=answer.value;row.payload=answer.value;row.hasCurrent=true;row.current=true;",
                    "if(row.keep){{row.keepKey=row.k;row.keepVal=answer.value;}}}}",
                    "{guard_settled}",
                    "row.sgen=(row.sgen||0)+1;",
                    "$runSlateL1(row,success?row.onOk:row.onErr,row.onSettled,success?answer.value:answer.failure,undefined);",
                    "}}else{{",
                    "const m=mutations[entry.mutation];",
                    "m.active=m.active.filter(e=>e!==entry);",
                    "if(m.slate){{",
                    "const newest=m.policy===3?(entry.number>=m.concluded?(m.concluded=entry.number,true):false):(m.concluded=entry.number,true);",
                    "m.sgen++;if(!newest)return;",
                    "m.settled=success?'ok':'failed';m.failure=answer.failure||null;m.faulted=false;m.settledKey=entry.key??null;",
                    "if(success)m.value=answer.value;",
                    "const sentRec=entry.args&&entry.args.length?entry.args:[true];",
                    "$runSlateL1(m,success?m.onOk:m.onErr,m.onSettled,success?answer.value:answer.failure,sentRec);",
                    "if(success)for(const ri of m.refresh)forced.add(ri);",
                    "if(m.waiting.length&&!m.active.length){{const head=m.waiting.shift();head.request=requestFor(head.source,head.args);m.active.push(head);}}",
                    "m.sgen++;",
                    "}}else{{",
                    "const newest=conclude(m,entry.number);",
                    "if(newest){{m.failure=answer.failure||null;if(success){{m.value=answer.value;for(const ri of m.refresh)forced.add(ri);if(m.then)m.due=sample();}}}}",
                    "}}}}}};",
                ),
                guard_settled = guard_settled,
            );
            let start = runtime
                .find(apply_start)
                .ok_or_else(|| "slate_settlement: missing deliver apply".to_owned())?;
            let rel_end = runtime[start..]
                .find(apply_end)
                .ok_or_else(|| "slate_settlement: missing deliver result".to_owned())?;
            let mut next_rt = String::with_capacity(runtime.len() + new_apply.len());
            next_rt.push_str(&runtime[..start]);
            next_rt.push_str(&new_apply);
            next_rt.push_str(&runtime[start + rel_end..]);
            runtime = next_rt;
        }
    }

    // 4. Persist keys: restore before boot + save on every committed view update.
    if !plan.persist_keys.is_empty() {
        let mut persist_restore = String::from("try{");
        let mut persist_save = String::from("function $slatePersist(){try{");
        let mut any_persist = false;
        for pk in &plan.persist_keys {
            if pk.owner_def != 0 {
                continue;
            }
            if let Ok(idx) = reached.binary_search(&pk.slot.0) {
                any_persist = true;
                let storage_key = quote(&format!("exact.state.{}", plan.str(pk.key)));
                persist_restore.push_str(&format!(
                    "{{const $raw=localStorage.getItem({storage_key});if($raw!==null)s{idx}=JSON.parse($raw);}}"
                ));
                persist_save.push_str(&format!(
                    "localStorage.setItem({storage_key},JSON.stringify(s{idx}));"
                ));
            }
        }
        persist_restore.push_str("}catch{}");
        persist_save.push_str("}catch{}}");
        if any_persist {
            init.push_str(&persist_restore);
            init.push_str(&persist_save);
            if runtime.contains("function commitView(){") {
                runtime = runtime.replace(
                    "function commitView(){patch(r,prepared);}",
                    "function commitView(){patch(r,prepared);$slatePersist();}",
                );
            }
        }
    }

    // Prepend Slate state initialization at the start of `runtime` (right after `resources`/`mutations` are declared).
    let mut out = String::with_capacity(init.len() + runtime.len());
    out.push_str(&init);
    out.push_str(&runtime);
    Ok(out)
}

/// Append one-shot `on mount:` hooks right before the IIFE closing `})();</script>`.
/// Emits `0 B` when `plan.mount_hooks.is_empty()`.
pub(crate) fn append_boot(plan: &Plan, js: &mut String, census: &mut Census) -> Checked<()> {
    let hooks: Vec<ActionsId> = plan
        .mount_hooks
        .iter()
        .filter(|h| h.owner_def == 0 && h.owner.is_none())
        .map(|h| h.action)
        .collect();
    if hooks.is_empty() {
        return Ok(());
    }
    for (idx, aid) in hooks.into_iter().enumerate() {
        let body = census.expression(
            plan,
            plan.action(aid).body,
            &crate::expr::Scope::default(),
            &format!("slate:mount:{idx}"),
        );
        js.push_str(&format!(
            "turn(()=>{{const $p=$slateNI;$slateNI=true;try{{{body}}}finally{{$slateNI=$p;}}}});"
        ));
    }
    Ok(())
}
