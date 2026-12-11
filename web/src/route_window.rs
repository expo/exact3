//! Imperative `openWindow` runtime helper and `window=` policy table for Web
//! (`LLP 1212.000` D3, `LLP 1212.001` D3).
//!
//! Emitted ONLY when the compiled plan invokes `openWindow(...)` (`P9`: zero bytes otherwise).
//! Uses UTF-8 FNV-1a 64-bit hashed `exact_<16-hex>` `window.name` tokens so entity URLs/PII
//! never leak into cross-origin-observable `window.name`, RFC 3986 query decoding/encoding
//! matching `location::canonical_entity_key`, and `BroadcastChannel` in-place reuse navigation
//! with ACK fallback.

use crate::plan::Plan;
use serde_json::json;
use sha2::{Digest, Sha256};

/// Deploy-stable 16-hex key identifying an app on an origin (`LLP 1212.001` D3):
/// SHA-256 of `app.id` when declared in `app.json`, falling back to a canonical
/// digest of the route table so cross-tab channels survive asset rebuilds.
pub(crate) fn app_id_hash(plan: &Plan, app_id: Option<&str>) -> String {
    let mut hasher = Sha256::new();
    if let Some(id) = app_id.filter(|s| !s.is_empty()) {
        hasher.update(b"app:");
        hasher.update(id.as_bytes());
    } else {
        hasher.update(b"routes:");
        for r in &plan.routes {
            hasher.update(plan.str(r.name).as_bytes());
            hasher.update(b"\0");
            hasher.update(plan.str(r.pattern).as_bytes());
            hasher.update(b"\0");
            hasher.update(r.parent.map_or(u32::MAX, |p| p.0).to_le_bytes());
        }
    }
    let hex = format!("{:x}", hasher.finalize());
    hex[..16].to_owned()
}

/// Returns `true` when any link carries a lowered `link window=` sentinel on `PropId::Target`.
pub(crate) fn has_link_window(plan: &Plan) -> bool {
    plan.bindings.iter().any(|b| {
        b.kind == exact_plan::BindingKind::Prop
            && b.id == exact_kernel_style::PropId::Target as u16
            && crate::routes::split::literal_value(plan, b.expr)
                .and_then(crate::projection::props::exact_link_window)
                .is_some()
    })
}

/// Returns `true` when the plan reaches an `openWindow(...)` command or declarative `link window=`.
pub(crate) fn enabled(plan: &Plan) -> bool {
    plan.router.is_some() && (crate::commands::selected(plan).open_window || has_link_window(plan))
}

/// Emits the `routeOpenWindow(raw, reuseOpt)` helper and sparse policy/identity tables.
pub(crate) fn runtime(plan: &Plan, app_id: Option<&str>, webpage_origin: Option<&str>) -> String {
    if !enabled(plan) {
        return String::new();
    }
    let mut policies = serde_json::Map::new();
    for w in &plan.route_windows {
        if let Some(row) = plan.routes.get(w.route.0 as usize) {
            policies.insert(plan.str(row.name).to_owned(), json!(w.policy));
        }
    }
    let mut id_queries: serde_json::Map<String, serde_json::Value> = serde_json::Map::new();
    for rp in &plan.route_params {
        if rp.is_query && rp.identity {
            if let Some(row) = plan.routes.get(rp.route.0 as usize) {
                let entry = id_queries
                    .entry(plan.str(row.name).to_owned())
                    .or_insert_with(|| json!([]));
                if let Some(arr) = entry.as_array_mut() {
                    arr.push(json!([plan.str(rp.name), plan.str(rp.default_value)]));
                }
            }
        }
    }
    let app_key = app_id_hash(plan, app_id);
    let origin = webpage_origin
        .map(|s| s.trim_end_matches('/'))
        .filter(|s| !s.is_empty())
        .unwrap_or("");
    let has_guards = !plan.route_guards.is_empty();
    let send_auth = if has_guards {
        ",authGen:routeAuthGen"
    } else {
        ""
    };
    let check_auth = if has_guards {
        "if(m.authGen!==routeAuthGen)return;"
    } else {
        ""
    };
    let admit_nav = if has_guards {
        "if(typeof routeAdmit==='function')nd=routeAdmit(nd);"
    } else {
        ""
    };
    let link_click = if has_link_window(plan) {
        "r.addEventListener('click',e=>{if(e.defaultPrevented||e.button!==0||e.metaKey||e.ctrlKey||e.shiftKey||e.altKey)return;const a=(e.composedPath?e.composedPath():[e.target]).find(n=>n&&n.nodeType===1&&n.tagName==='A'&&n.dataset&&n.dataset.routeWindow);if(!a)return;const m=a.dataset.routeWindow,h=a.getAttribute('href');if(!h)return;e.preventDefault();routeOpenWindow(h,m==='reuse'?true:m==='new'?false:undefined);});"
    } else {
        ""
    };
    format!(
        "const routeWinPolicies={policies},routeWinIdQ={id_q},routeWinOrigin={origin_js},routeWins=new Map(),routeWinAcks=new Map();\
const routeWinEnc=typeof TextEncoder==='function'?new TextEncoder():null;\
function routeWinHash(s){{let h=0xcbf29ce484222325n;const b=routeWinEnc?routeWinEnc.encode(s):Array.from(s,c=>c.charCodeAt(0)&255);for(let i=0;i<b.length;i++){{h^=BigInt(b[i]);h=(h*0x100000001b3n)&0xffffffffffffffffn;}}return 'exact_'+h.toString(16).padStart(16,'0');}}\
function routeWinKey(d,p){{if(p===2)return 'exact:route:'+d.row.name;const u=d.url.split('#',1)[0],qi=u.indexOf('?'),path=qi<0?u:u.slice(0,qi),qs=qi<0?'':u.slice(qi+1),defs=routeWinIdQ[d.row.name];let q='';if(defs&&qs){{const map=new Map();for(const pair of qs.split('&')){{const eq=pair.indexOf('=');if(eq>=0)try{{map.set(urlDecode(pair.slice(0,eq)),urlDecode(pair.slice(eq+1)));}}catch{{}}}}const kept=[];for(const [k,def]of [...defs].sort((a,b)=>a[0]<b[0]?-1:a[0]>b[0]?1:0)){{const v=map.get(k);if(v!==undefined&&v!==def)kept.push(urlEncode(k)+'='+urlEncode(v));}}if(kept.length)q='?'+kept.join('&');}}return routeWinOrigin?routeWinOrigin+path+q:'exact:entity:'+d.row.name+':'+path+q;}}\
function routeWinOpenBc(){{try{{const c=new BroadcastChannel('exact:win:{app_key}');c.unref?.();c.onmessage=e=>{{const m=e.data;if(!m||!m.key)return;if(m.type==='ack'&&m.reqId){{const fn=routeWinAcks.get(m.reqId);if(fn){{routeWinAcks.delete(m.reqId);fn();}}return;}}if(window.name!==m.key)return;if(m.type==='focus')try{{window.focus();}}catch{{}}else if(m.type==='nav'&&typeof m.url==='string'){{{check_auth}try{{let nd=routeURL(m.url,false);{admit_nav}if(typeof turn==='function'){{const top=routeTop();const op=top&&top[1]===nd.row.name?'replace':'open';turn(()=>{{nav=routeMove(op,nav,nd.url+(nd.fragment?'#'+nd.fragment:''),nd);}});}}try{{window.focus();}}catch{{}}if(m.reqId)c.postMessage({{type:'ack',key:m.key,reqId:m.reqId}});}}catch{{}}}}}};return c;}}catch{{return null;}}}}\
let routeWinBc=routeWinOpenBc();\
if(typeof addEventListener==='function'){{addEventListener('pagehide',()=>{{try{{routeWinBc?.close();}}catch{{}}routeWinBc=null;}});addEventListener('pageshow',e=>{{if(e.persisted&&!routeWinBc)routeWinBc=routeWinOpenBc();}});}}\
function routeOpenWindow(raw,reuseOpt){{for(const [k,v]of routeWins){{let dead=true;try{{dead=!v||!!v.closed;}}catch{{}}if(dead)routeWins.delete(k);}}const d=routeURL(String(raw),false),pol=routeWinPolicies[d.row.name]||0,reuse=typeof reuseOpt==='boolean'?reuseOpt:(pol===1||pol===2),full=d.url+(d.fragment?'#'+d.fragment:'');if(!reuse){{try{{window.open(full,'_blank','noopener');}}catch{{}}return;}}const name=routeWinHash(routeWinKey(d,pol));const held=routeWins.get(name);if(held&&!held.closed){{try{{held.focus();}}catch{{}}if(routeWinBc){{const reqId=Math.random().toString(36).slice(2);let done=false;const timer=setTimeout(()=>{{if(done)return;routeWinAcks.delete(reqId);try{{if(held&&!held.closed&&held.location.pathname+held.location.search!==d.url)held.location.assign(full);}}catch{{}}}},250);timer.unref?.();routeWinAcks.set(reqId,()=>{{done=true;clearTimeout(timer);}});try{{routeWinBc.postMessage({{type:'nav',key:name,url:full,reqId{send_auth}}});}}catch{{}}}}else{{try{{if(held.location.pathname+held.location.search!==d.url)held.location.assign(full);}}catch{{}}}}return;}}try{{const w=window.open(full,name);if(w){{routeWins.set(name,w);try{{w.focus();}}catch{{}}}}}}catch{{}}try{{routeWinBc?.postMessage({{type:'focus',key:name}});}}catch{{}}}}{link_click}",
        policies = crate::sanitize::escape_inline_script(
            &serde_json::Value::Object(policies).to_string()
        ),
        id_q = crate::sanitize::escape_inline_script(
            &serde_json::Value::Object(id_queries).to_string()
        ),
        origin_js = crate::resource::quote(origin),
    )
}
