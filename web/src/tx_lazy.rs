//! In-memory lazy cold activation for interactive release documents.
//!
//! Large interactive single-session documents that stay 0-RTT inline (rather than extracting
//! an external `tx_wake` module) previously executed their full activation script and cold
//! `turn(()=>{})` synchronously inside the HTML parser, blocking `DOMContentLoaded` and
//! contending with early taps right after first paint.
//!
//! Wrapping the inline runtime inside a lazy-parsed `function _boot(_s){...}` behind a
//! compact synchronous capture-phase Wake-Up Door preserves 0-RTT inline delivery (zero extra
//! HTTP requests on Safari/4G) while eliminating cold load JS execution and waking
//! synchronously on the first user gesture (or settled pre-launched route request).
use crate::{census::Census, plan::Plan};
use std::collections::{BTreeMap, BTreeSet};

/// Minimum raw script body size (bytes) where in-memory lazy boot pays for the ~900 B door
/// under P9 ("pay for what you use"), keeping tiny apps and small fixtures at 0 B overhead.
const MIN_LAZY_SCRIPT_BYTES: usize = 24_000;

/// Wrap eligible large interactive release documents in an in-memory synchronous Wake-Up Door.
pub(crate) fn maybe_wrap_documents(
    plan: &Plan,
    options: &crate::Build,
    census: &Census,
    document_files: &BTreeSet<String>,
    files: &mut BTreeMap<String, Vec<u8>>,
) {
    if !eligible_plan(plan, options, census) {
        return;
    }
    let mut pending: Vec<(String, Vec<u8>)> = Vec::new();
    for file in document_files {
        let Some(bytes) = files.get(file) else {
            continue;
        };
        let Ok(html) = std::str::from_utf8(bytes) else {
            continue;
        };
        if let Some((wrapped, external)) = wrap_document(plan, html) {
            pending.push((file.clone(), wrapped.into_bytes()));
            if let Some((path, js_bytes)) = external {
                pending.push((path, js_bytes));
            }
        }
    }
    for (path, bytes) in pending {
        files.insert(path, bytes);
    }
}

fn eligible_plan(plan: &Plan, options: &crate::Build, census: &Census) -> bool {
    !options.development
        && options.fragment.is_none()
        && census.embed.is_none()
        && !census.edit_only
        && !census.split_regions
        && !crate::routes::visit_state(plan)
        && all_timers_cold_off(plan)
        && plan.module_events.is_empty()
        && plan.tools.is_empty()
        && plan.sequences.is_empty()
        && !plan.facts.drawings.enabled()
        && !crate::window_mode::enabled(plan)
        && !crate::resource::sources::platforms(plan)
}

/// True when the plan has zero timers, or every timer is statically proven off at cold load
/// (gated solely by a boolean state slot initialized to `false` and never reading `performance.now()`).
fn all_timers_cold_off(plan: &Plan) -> bool {
    use exact_plan::{Opcode, Stdlib};
    plan.timers.iter().all(|t| {
        let body = plan.action(t.action).body;
        if crate::active::walk(plan, vec![body])
            .iter()
            .any(|op| op.op == Opcode::Call && op.args[0] == Stdlib::PerformanceNow as u64)
        {
            return false;
        }
        let Ok(ops) =
            exact_plan::bytecode::instructions(plan.code(t.gate)).collect::<Result<Vec<_>, _>>()
        else {
            return false;
        };
        if ops.len() == 2 && ops[0].op == Opcode::LoadSlot && ops[1].op == Opcode::Return {
            if let Some(slot) = plan.slots.get(ops[0].args[0] as usize) {
                let Ok(init_ops) = exact_plan::bytecode::instructions(plan.code(slot.init))
                    .collect::<Result<Vec<_>, _>>()
                else {
                    return false;
                };
                return init_ops.len() == 2
                    && init_ops[0].op == Opcode::Bool
                    && init_ops[0].args[0] == 0
                    && init_ops[1].op == Opcode::Return;
            }
        }
        false
    })
}

pub(crate) fn wrap_document(
    plan: &Plan,
    html: &str,
) -> Option<(String, Option<(String, Vec<u8>)>)> {
    let (script_start, body_start, body_end, script_end) = find_main_iife_span(html)?;
    let raw_body = &html[body_start..body_end];
    if raw_body.len() < MIN_LAZY_SCRIPT_BYTES
        || !raw_body.contains("coldPatch=true")
        || !raw_body.contains("const r=document.currentScript.parentElement;")
        || html.contains("data-exact-height-target")
        || raw_body.contains("r._focus")
        || html.contains("data-exact-viewport")
    {
        return None;
    }

    let is_startup = raw_body.contains("!startupBoundary(activate))activate();");
    if !plan.resources.is_empty() && !(is_startup && html.contains("data-exact-route-requests")) {
        return None;
    }

    let mut boot_body = raw_body
        .replacen("const r=document.currentScript.parentElement;", "", 1)
        .replacen("document.currentScript.remove();", "", 1)
        .replacen("routeAddress()", "initUrl", 1)
        .replacen("===routeAddress()", "===initUrl", 1);
    if boot_body.contains("document.currentScript") {
        return None;
    }

    if is_startup {
        boot_body = boot_body.replacen(
            "!startupBoundary(activate))activate();",
            "_s||!startupBoundary(activate))activate();",
            1,
        );
    }

    let ret_tail = if boot_body.contains("function regionRunLink(")
        && boot_body.contains("function regionEntryChange(")
    {
        "return {rl:regionRunLink,ec:regionEntryChange};"
    } else if boot_body.contains("function routeInput(") && boot_body.contains("function routePop(")
    {
        "return {nav(e,u,a){let o=a;while(o&&!o._navigateRun)o=o.parentElement;o??=r.querySelector('[data-route-navigate]');traversing='link';try{routeInput(u.pathname+u.search+u.hash,o);}finally{traversing=false;routeScrollRestore?.(false);}},ec(){routePop();}};"
    } else {
        "return {};"
    };
    boot_body.push_str(ret_tail);

    if is_startup {
        // Route-request documents already issue parallel network fetches at load; extracting the
        // large lazy boot payload to a content-hashed, SRI-verified external `<script defer>`
        // keeps the HTML document tiny (1 TCP packet -> fast FCP & early-tap stability) and
        // deduplicates the boot JS across all sibling/parameterized pages of the site.
        let settle_hook =
            "r._eac?.abort();const eq=r._eq?.splice(0)||[];delete r._eq;delete r._eac;\
for(const[t,e]of eq)q.push([0,t,e]);if(eq.length)wake();\
else r.exactLaunchScript?.exactLaunch?.onSettled?.(wake);";
        let ext_body = build_lazy_door_body(
            "const r=document.body,iu=location.pathname+location.search;",
            &boot_body,
            settle_hook,
        );
        let ext_src = format!("(()=>{{{ext_body}}})();");
        let boot_path = format!(
            "regions/{}.js",
            crate::chunk_api::digest(ext_src.as_bytes())
        );
        let sri = crate::regions::sri_of(&boot_path);
        let capture_door = "const s=document.currentScript,r=s.parentElement;s.remove();\
const q=r._eq=[],ac=r._eac=new AbortController();\
r.addEventListener('click',e=>{const t=e.target?.closest?.('button,[role=\"button\"],[role=\"tab\"]');\
if(!t||t.disabled||t.closest('a'))return;e.preventDefault();e.stopPropagation();q.push([t,e]);},{capture:1,signal:ac.signal});";
        let mut out = String::with_capacity(html.len() - (script_end - script_start) + 640);
        let head_prefix = &html[..body_start];
        if let Some(head_close) = head_prefix.rfind("</head>") {
            out.push_str(&head_prefix[..head_close]);
            out.push_str("<link rel=\"preload\" as=\"script\" fetchpriority=\"high\" href=\"/");
            out.push_str(&boot_path);
            out.push_str("\" integrity=\"");
            out.push_str(&sri);
            out.push_str("\">");
            out.push_str(&head_prefix[head_close..]);
        } else {
            out.push_str(head_prefix);
        }
        out.push_str(capture_door);
        out.push_str(&html[body_end..script_end]);
        out.push_str("<script defer src=\"/");
        out.push_str(&boot_path);
        out.push_str("\" integrity=\"");
        out.push_str(&sri);
        out.push_str("\"></script>");
        out.push_str(&html[script_end..]);
        return Some((out, Some((boot_path, ext_src.into_bytes()))));
    }

    let door_body = build_lazy_door_body(
        "const s=document.currentScript,r=s.parentElement,iu=location.pathname+location.search;s.remove();",
        &boot_body,
        "",
    );
    let mut out = String::with_capacity(html.len() + 1024);
    out.push_str(&html[..body_start]);
    out.push_str(&door_body);
    out.push_str(&html[body_end..]);
    Some((out, None))
}

fn find_main_iife_span(html: &str) -> Option<(usize, usize, usize, usize)> {
    const OPEN: &str = "<script>(()=>{";
    const CLOSE: &str = "})();</script>";
    let mut best: Option<(usize, usize, usize, usize)> = None;
    let mut cursor = 0usize;
    while let Some(rel_open) = html[cursor..].find(OPEN) {
        let script_start = cursor + rel_open;
        let body_start = script_start + OPEN.len();
        let Some(rel_close) = html[body_start..].find(CLOSE) else {
            break;
        };
        let body_end = body_start + rel_close;
        let script_end = body_end + CLOSE.len();
        if best.is_none_or(|(_, bs, be, _)| (body_end - body_start) > (be - bs)) {
            best = Some((script_start, body_start, body_end, script_end));
        }
        cursor = script_end;
    }
    best
}

fn build_lazy_door_body(root_init: &str, boot_body: &str, settle_hook: &str) -> String {
    let head = format!("{root_init}function _boot(_s,initUrl){{");
    let tail = format!(
        "}}let api,aw=0;const dirty=new Set(),q=[],ac=new AbortController(),sig={{capture:1,signal:ac.signal}},\
on=(t,e,f)=>t.addEventListener(e,f,sig),\
inp='input,textarea,select',btn='button,[role=\"button\"],[role=\"tab\"],[role=\"checkbox\"],[role=\"switch\"],[role=\"radio\"]',\
ev=(n,t)=>n.dispatchEvent(new Event(t,{{bubbles:1,cancelable:1}}));\
function wake(){{if(aw)return api;aw=1;ac.abort();\
const vs=[...dirty].map(n=>[n,n.type==='checkbox'?n.checked:n.value]);dirty.clear();\
api=_boot(1,iu);\
for(const[n,v]of vs){{if(!r.contains(n))continue;\
if(n.type==='checkbox'){{if(n.checked!==v)n.checked=v;if(n.model!==v)ev(n,'change');}}\
else{{if(n.value!==v)n.value=v;if(n.model!==v)ev(n,n.localName==='select'?'change':'input');}}}}\
for(const[k,t,e]of q.splice(0)){{if(!r.contains(t))continue;\
if(k)ev(t,'submit');else if(t._door&&t._press)t._door(e);else t.click();}}\
return api;}}\
on(r,'pointerdown',e=>{{if(e.target?.closest?.('a,'+btn+','+inp+',label'))wake();}});\
on(r,'focusin',e=>{{if(e.target?.matches?.(inp))wake();}});\
on(r,'keydown',e=>{{if(e.key==='Enter'||e.key===' '||e.key.startsWith('Arrow'))wake();}});\
const mk=e=>{{const t=e.target;if(t?.matches?.(inp)){{dirty.add(t);wake();}}}};\
on(r,'input',mk);on(r,'change',mk);\
on(r,'click',e=>{{const t=e.target?.closest?.(btn);if(!t||t.disabled||t.closest('a'))return;e.preventDefault();e.stopPropagation();q.push([0,t,e]);wake();}});\
on(r,'submit',e=>{{if(!e.target)return;e.preventDefault();e.stopPropagation();q.push([1,e.target,e]);wake();}});\
const nv=globalThis.navigation;\
if(nv){{\
on(nv,'navigate',e=>{{if(aw||!r.isConnected||!e.canIntercept||e.hashChange||e.downloadRequest!==null||!/^push|replace$/.test(e.navigationType))return;\
const a=e.sourceElement?.closest('a');if(a?.matches('[target],[download]'))return;\
const u=new URL(e.destination.url);if(u.origin!==location.origin)return;\
e.intercept({{focusReset:'manual',scroll:'manual',handler(){{const b=wake();return b.rl?b.rl(e,u,a):b.nav?.(e,u,a);}}}});}});\
on(nv,'currententrychange',e=>{{if(!aw&&e.navigationType==='traverse')wake().ec?.(e);}});\
}}else on(self,'popstate',()=>{{if(!aw)wake().ec?.({{navigationType:'traverse'}});}});\
{settle_hook}"
    );
    let mut out = String::with_capacity(head.len() + boot_body.len() + tail.len());
    out.push_str(&head);
    out.push_str(boot_body);
    out.push_str(&tail);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{build, Build};

    #[test]
    fn seeded_tx_lazy_door_wraps_large_cold_patch_and_skips_small_apps() {
        let compiled = contract::compile("component App\n  state n = 0\n  action inc\n    n = n + 1\n  view\n    button press=inc\n      text `${n}`\n").unwrap();
        let plan = Plan::new(&compiled);
        let pad = " ".repeat(MIN_LAZY_SCRIPT_BYTES);
        let mut big_html = String::from(
            "<!doctype html><html><body><div><button>0</button><script>(()=>{const r=document.currentScript.parentElement;document.currentScript.remove();let coldPatch=false;coldPatch=true;",
        );
        big_html.push_str(&pad);
        big_html.push_str("})();</script></div></body></html>");
        let (wrapped, ext) =
            wrap_document(&plan, &big_html).expect("large coldPatch script must wrap");
        assert!(ext.is_none());
        assert!(wrapped.contains("function _boot(_s,initUrl){"));
        assert!(wrapped.contains("on(r,'pointerdown'"));
        assert!(!wrapped.contains("const r=document.currentScript.parentElement;"));

        // Startup route-request documents extract to SRI-verified external `<script defer>`.
        let mut startup_html = String::from(
            "<!doctype html><html><body><script data-exact-route-requests></script><div><button>0</button><script>(()=>{const r=document.currentScript.parentElement;document.currentScript.remove();let coldPatch=false;coldPatch=true;if(!startupBoundary(activate))activate();",
        );
        startup_html.push_str(&pad);
        startup_html.push_str("})();</script></div></body></html>");
        let (swrapped, sext) =
            wrap_document(&plan, &startup_html).expect("large startup script must externalize");
        let (path, js_bytes) = sext.expect("startup doc must emit external boot module");
        assert!(path.starts_with("regions/") && path.ends_with(".js"));
        assert!(swrapped.contains(&format!(
            "<script defer src=\"/{path}\" integrity=\"sha256-"
        )));
        assert!(swrapped.contains("r._eq=[]"));
        let js_str = std::str::from_utf8(&js_bytes).unwrap();
        assert!(js_str.contains(
            "const r=document.body,iu=location.pathname+location.search;function _boot(_s,initUrl){"
        ));
        assert!(js_str.contains("_s||!startupBoundary(activate))activate();"));

        // Seeded small script (< MIN_LAZY_SCRIPT_BYTES) stays eager inline (P9).
        let small_html = "<!doctype html><html><body><div><button>0</button><script>(()=>{const r=document.currentScript.parentElement;let coldPatch=false;coldPatch=true;})();</script></div></body></html>";
        assert!(wrap_document(&plan, small_html).is_none());
    }

    #[test]
    fn seeded_tx_dynamic_style_declaration_order_matches_ssr_and_js() {
        // Declare color (higher StyleId) BEFORE border-color and background-color (lower StyleId)
        // in Contract source; both SSR HTML and JS row.attrs.style must emit in canonical StyleId order.
        let src = r##"routes nav
  home "/" render=build
  notfound render=build

component App
  state active = false
  action toggle
    active = !active
  view
    column
      button testId="btn" press=toggle padding=8 color=(active ? "#ffffff" : "#111111") border-color=(active ? "#b45309" : "#e5ddd0") background-color=(active ? "#b45309" : "#ffffff")
        text "Toggle"
"##;
        let dir = std::env::temp_dir().join(format!("exact-tx-style-order-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let out_dir = dir.join("out");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("app.json"),
            r#"{"app":{"name":"StyleOrder","id":"style.order"}}"#,
        )
        .unwrap();
        std::fs::write(dir.join("app.contract"), src).unwrap();
        let built = build(&Build {
            app: dir.clone(),
            out: out_dir.clone(),
            development: false,
            fragment: None,
        });
        assert_eq!(built.exit_code, 0, "{:?}", built.findings);
        let html = std::fs::read_to_string(out_dir.join("index.html")).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let ssr_pos_bg = html.find("background-color:#ffffffff;").expect("SSR bg");
        let ssr_pos_border = html
            .find("border-top-color:#e5ddd0ff;")
            .expect("SSR border");
        let ssr_pos_color = html.find("color:#111111ff;").expect("SSR color");
        assert!(
            ssr_pos_bg < ssr_pos_border && ssr_pos_border < ssr_pos_color,
            "SSR dynamic styles must be in StyleId order"
        );
        let script = html.split("<script>").nth(1).unwrap();
        let js_pos_bg = script.find("background-color:#ffffffff;").expect("JS bg");
        let js_pos_border = script
            .find("border-top-color:#e5ddd0ff;")
            .expect("JS border");
        let js_pos_color = script.find("color:#111111ff;").expect("JS color");
        assert!(
            js_pos_bg < js_pos_border && js_pos_border < js_pos_color,
            "JS dynamic styles must match SSR canonical StyleId order (bg={js_pos_bg}, border={js_pos_border}, color={js_pos_color})"
        );
    }

    #[test]
    fn seeded_tx_wire_cold_patch_removes_doomed_before_place_and_aligns_heads() {
        let dom = "function patch(parent,rows){if(parent._rows===rows)return;parent._rows=rows;const old=new Map();for(const n of parent.children)old.set(old.has(n.dataset.k)?Symbol():n.dataset.k,n);let cursor=parent.firstElementChild;for(const row of rows){let node=old.get(row.key);const fresh=!node;old.delete(row.key);if(node&&node._row===row){if(node!==cursor)parent.insertBefore(node,cursor);else cursor=cursor.nextElementSibling;continue;}if(!node){node=document.createElement(row.tag);node.dataset.k=row.key;}if(!node._door){node._door=e=>e;}for(const [name,value]of Object.entries(row.attrs)){if(node.getAttribute(name)!==String(value))node.setAttribute(name,value);}if(row.text!==undefined){node.textContent=row.text;}else patch(node,row.children);node._row=row;node._press=row.press;if(node!==cursor)parent.insertBefore(node,cursor);else cursor=cursor.nextElementSibling;}for(const node of old.values()){controlDrop(node);node.remove();}if(parent===r)documentHead();}";
        let wired = crate::tx_patch::wire_cold_patch(
            dom.to_owned(),
            true,
            "if(node!==cursor)parent.insertBefore(node,cursor);else cursor=cursor.nextElementSibling;",
            "for(const node of old.values()){controlDrop(node);node.remove();}",
            "if(parent===r)documentHead();",
        )
        .unwrap();
        let dead_pos = wired
            .find("const keep=new Set();")
            .expect("dead-before-place");
        let loop_pos = wired
            .find("for(const row of rows){let node,fresh;")
            .unwrap();
        assert!(
            dead_pos < loop_pos,
            "doomed children must be removed before the placement loop"
        );
        assert!(
            wired.contains("controlDrop(node);node.remove();"),
            "controlDrop must run during dead-before-place removal"
        );
        assert!(
            wired.contains("parent.insertBefore(node,anchors[i])"),
            "coldHeads must insert at exact index via captured anchors"
        );
    }

    #[test]
    fn external_startup_lazy_boot_emits_high_priority_head_preload() {
        let mut html = String::from(
            "<!doctype html><html><head><title>T</title></head><body>\
<script data-exact-route-requests></script>\
<script>(()=>{const r=document.currentScript.parentElement;document.currentScript.remove();\
let coldPatch=true;",
        );
        html.push_str(&" ".repeat(25_000));
        html.push_str("if(!startupBoundary(activate))activate();})();</script></body></html>");
        let compiled = contract::compile("component App\n  view\n    text \"ok\"\n").unwrap();
        let plan = Plan::new(&compiled);
        let (wrapped, ext) = wrap_document(&plan, &html).expect("wrapped external defer");
        let (boot_path, _) = ext.expect("external defer module");
        let preload = format!(
            "<link rel=\"preload\" as=\"script\" fetchpriority=\"high\" href=\"/{boot_path}\""
        );
        let preload_pos = wrapped.find(&preload).expect("head preload link");
        let head_end = wrapped.find("</head>").expect("closing head");
        assert!(
            preload_pos < head_end,
            "preload link must appear inside <head>"
        );
        assert!(
            wrapped.contains(&format!("<script defer src=\"/{boot_path}\"")),
            "matching defer script must be emitted"
        );
    }
}
