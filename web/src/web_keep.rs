//! Opt-in `localStorage` repeat-visit hydration for declared `keep` resources (`LLP 1240.006` D3).
//!
//! Emits zero bytes on non-`keep`, `--embed`, `--fragment`, or auth-bearing publications (`P9`, `P13`),
//! verifies raw JSON through `row.decode(JSON.parse(raw))` fail-closed, hashes full canonical request
//! payloads with a synchronous 128-bit `Math.imul` digest (never truncating GraphQL bodies), scrubs
//! `Cache-Control: no-store` and `Vary: *` entries, and bounds storage at `256 KiB` per entry and
//! `512 KiB` total across `exact:kept:v1:*` with stale-plan and oldest-entry eviction.
use crate::{census::Census, plan::Plan};
use sha2::{Digest, Sha256};

/// Indices of root declared-source resources eligible for browser `localStorage` `keep` hydration.
/// Strictly excludes embed, fragment, auth, per-item `each`, transient, secret/templated/auth-header,
/// or non-declared-source resources.
pub(crate) fn eligible_indices(plan: &Plan, census: &Census) -> Vec<usize> {
    if census.embed.is_some()
        || census.fragment.is_some()
        || crate::admission::auth::declared(plan)
        || plan.facts.cold_region.is_some()
    {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (i, row) in plan.resources.iter().enumerate() {
        if !row.keep || row.transient || row.placeholder.is_some() || !row.each.is_empty() {
            continue;
        }
        if crate::resource::sources::platform(plan, row)
            || crate::world::resource(plan, row)
            || crate::app_data::esm::resource(plan, row)
        {
            continue;
        }
        let Some(fetch) = plan
            .fetches
            .iter()
            .find(|f| plan.str(plan.sources[f.source.0 as usize].name) == plan.str(row.source))
        else {
            continue;
        };
        let forbidden_header = plan.fetch_parts(fetch.headers).any(|(k, v)| {
            v.contains('{')
                || k.eq_ignore_ascii_case("authorization")
                || k.eq_ignore_ascii_case("cookie")
        });
        if forbidden_header {
            continue;
        }
        out.push(i);
    }
    out
}

/// Stable 12-hex prefix identifying this plan's resource/shape layout for `exact:kept:v1:<digest>:`.
pub(crate) fn plan_digest12(plan: &Plan) -> String {
    let mut h = Sha256::new();
    h.update(b"exact-web-kept-v1\0");
    h.update(plan.encode());
    format!("{:x}", h.finalize())[..12].to_owned()
}

/// Inject `keptHydrate` and `keptPersist` into `runtime` and routed `head` when `has_kept`.
pub(crate) fn wire_runtime(
    plan: &Plan,
    indices: &[usize],
    routed: bool,
    runtime: String,
    head: &mut String,
) -> String {
    if indices.is_empty() {
        return runtime;
    }
    let mut rt = self::runtime(plan, indices) + &runtime;
    rt = rt.replace(
        "r.active={resource:index,request:r.request(),forced:forced.has(index)||before[index]===false};",
        "const req=r.request();r.active={resource:index,request:req,forced:forced.has(index)||before[index]===false};keptHydrate(index,r,req);",
    );
    rt = rt.replace(
        "row.active=enabled?{resource:index,request:f.request(args),forced:force}:null;changed=true;",
        "const req=enabled?f.request(args):null;row.active=enabled?{resource:index,request:req,forced:force}:null;if(req)keptHydrate(family,row,req);changed=true;",
    );
    rt = rt.replace(
        "if(success)row.value=answer.value;",
        "if(success){row.value=answer.value;keptPersist(row.family??entry.resource,entry.request,reply);}",
    );
    if routed {
        *head = head.replace(
            "row.active={resource:index,request:row.request(),forced:!!row.force||row.enabled===false};",
            "const req=row.request();row.active={resource:index,request:req,forced:!!row.force||row.enabled===false};keptHydrate(index,row,req);",
        );
    }
    rt
}

/// Compact `localStorage` `keep` runtime injected ONLY when `eligible_indices` is non-empty (`P9`).
/// Exposes:
/// - `keptHasAny()` — O(localStorage.length) check for any entry matching this plan's prefix
/// - `keptHydrate(index, row, req)` — synchronously hydrates `row.value` via `row.decode(JSON.parse(b))`
/// - `keptPersist(index, req, reply)` — scrubs on `no-store`/`Vary: *`, else writes raw JSON under
///   256 KiB entry / 512 KiB total cap with stale-plan and oldest-entry eviction.
pub(crate) fn runtime(plan: &Plan, indices: &[usize]) -> String {
    let digest = plan_digest12(plan);
    let set = indices
        .iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(",");
    format!(
        r#"const KEPT_ALL='exact:kept:v1:',KEPT_PRE='{prefix}',KEPT_IDS=new Set([{set}]),KEPT_ONE=262144,KEPT_MAX=524288;
function keptHash(s){{let a=0x243f6a88,b=0x85a308d3,c=0x13198a2e,d=0x03707344;for(let i=0;i<s.length;i++){{const x=s.charCodeAt(i);a=Math.imul(a^x,0x9e3779b1);b=Math.imul(b^(x+1),0x85ebca6b);c=Math.imul(c^(x+2),0xc2b2ae35);d=Math.imul(d^(x+3),0x27d4eb2f);a^=b>>>13;b^=c>>>15;c^=d>>>11;d^=a>>>16;}}return [a,b,c,d].map(v=>(v>>>0).toString(16).padStart(8,'0')).join('');}}
function keptKey(i,req){{const h=(req.headers||[]).map(([k,v])=>[String(k).toLowerCase(),String(v)]).sort((x,y)=>x[0]<y[0]?-1:x[0]>y[0]?1:x[1]<y[1]?-1:x[1]>y[1]?1:0);return KEPT_PRE+i+':'+keptHash(JSON.stringify([req.method,req.url,h,req.body||'']));}}
function keptHasAny(){{try{{const s=globalThis.localStorage;if(!s)return false;for(let i=0;i<s.length;i++)if(s.key(i)?.startsWith(KEPT_PRE))return true;}}catch{{}}return false;}}
function keptForbids(reply){{const cc=String(reply.cc||'').toLowerCase(),v=String(reply.vary||'');return /(?:^|,)\s*no-store(?:\s*,|$)/.test(cc)||v.split(',').some(t=>t.trim()==='*');}}
function keptHydrate(i,row,req){{if(!KEPT_IDS.has(i)||row._kh)return;row._kh=1;try{{const raw=globalThis.localStorage?.getItem(keptKey(i,req));if(!raw)return;const env=JSON.parse(raw);if(env&&typeof env.b==='string')row.value=row.decode(JSON.parse(env.b));}}catch{{}}}}
function keptPersist(i,req,reply){{if(!KEPT_IDS.has(i)||typeof reply?.body!=='string')return;try{{const s=globalThis.localStorage;if(!s)return;const k=keptKey(i,req);if(keptForbids(reply)){{s.removeItem(k);return;}}if(reply.body.length>KEPT_ONE){{s.removeItem(k);return;}}const val=JSON.stringify({{t:Date.now(),b:reply.body}});const items=[];let total=val.length;for(let j=s.length-1;j>=0;j--){{const x=s.key(j);if(!x||!x.startsWith(KEPT_ALL))continue;if(!x.startsWith(KEPT_PRE)){{s.removeItem(x);continue;}}if(x===k)continue;const v=s.getItem(x)||'';let t=0;try{{t=JSON.parse(v)?.t||0;}}catch{{}}items.push([x,t,v.length]);total+=v.length;}}if(total>KEPT_MAX){{items.sort((a,b)=>a[1]-b[1]);for(const [x,,len]of items){{if(total<=KEPT_MAX)break;s.removeItem(x);total-=len;}}}}if(total<=KEPT_MAX)s.setItem(k,val);}}catch{{}}}}"#,
        prefix = format!("exact:kept:v1:{digest}:"),
    )
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::process::Command;

    #[test]
    fn web_keep_and_serve_immutable_assets_verified_in_bun_1240_006() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let temp = tempfile::tempdir().unwrap();

        // 1. Verify apps/hello emits 0 bytes of kept runtime and keeps exact 0 B delta.
        let hello_out = temp.path().join("hello");
        let hello_res = crate::build(&crate::Build {
            app: root.join("apps/hello"),
            out: hello_out.clone(),
            development: false,
            fragment: None,
        });
        assert_eq!(hello_res.exit_code, 0, "{:?}", hello_res.findings);
        let hello_html = std::fs::read_to_string(hello_out.join("index.html")).unwrap();
        assert!(
            !hello_html.contains("keptPersist"),
            "hello must not emit kept JS"
        );
        assert!(
            !hello_html.contains("exact:kept:v1:"),
            "hello must not emit kept keys"
        );

        // 2. Build apps/notes (uses `keep`, adopt() path) and apps/shop (uses `keep`, coldPatch + tx_lazy path).
        let notes_out = temp.path().join("notes");
        let notes_res = crate::build(&crate::Build {
            app: root.join("apps/notes"),
            out: notes_out.clone(),
            development: false,
            fragment: None,
        });
        assert_eq!(notes_res.exit_code, 0, "{:?}", notes_res.findings);

        let shop_out = temp.path().join("shop");
        let shop_res = crate::build_unmeasured(&crate::Build {
            app: root.join("apps/shop"),
            out: shop_out.clone(),
            development: false,
            fragment: None,
        });
        assert_eq!(shop_res.exit_code, 0, "{:?}", shop_res.findings);
        let shop_html = std::fs::read_to_string(shop_out.join("index.html")).unwrap();
        let shop_regions: Vec<String> = std::fs::read_dir(shop_out.join("regions"))
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|e| e == "js"))
            .map(|p| std::fs::read_to_string(p).unwrap())
            .collect();
        let shop_all = format!("{shop_html}\n{}", shop_regions.join("\n"));
        assert!(
            !shop_html.contains("exact:kept:v1:"),
            "tx_lazy / data_split must keep the repeat-visit localStorage wake out of inline HTML (0 B inline HTML)"
        );
        assert!(
            shop_all.contains("exact:kept:v1:") && shop_all.contains("keptPersist(") && shop_all.contains("keptHydrate("),
            "apps/shop must emit Web keep hydration runtime in its external module: regions_count={}",
            shop_regions.len()
        );
        assert!(
            shop_all.contains("fetchpriority:\"high\"") && shop_all.contains("loading:\"eager\""),
            "apps/shop featured hero banner must emit loading:'eager' and fetchpriority:'high'"
        );

        // 3. Verify --embed build emits 0 bytes of kept runtime even on apps/notes!
        let embed_out = temp.path().join("notes-embed");
        let embed_res = crate::build_embed(
            &crate::Build {
                app: root.join("apps/notes"),
                out: embed_out.clone(),
                development: false,
                fragment: None,
            },
            &crate::EmbedBuild {
                history: crate::route_embed::HistoryMode::Memory,
                custom_element: None,
            },
        );
        assert_eq!(embed_res.exit_code, 0, "{:?}", embed_res.findings);
        let embed_js = std::fs::read_to_string(embed_out.join("index.js")).unwrap();
        assert!(
            !embed_js.contains("keptPersist") && !embed_js.contains("exact:kept:v1:"),
            "--embed build must emit 0 B of localStorage kept JS"
        );

        // 4. Run Bun runtime check covering:
        //    - web/serve/serve.mjs webCacheControl SHA-256 verification (matching hash -> immutable,
        //      tampered bytes W1 seed -> no-cache, base64url digest fast path, .avif/.gif MIME types)
        //    - Web keep runtime: 128-bit non-truncating hash (>1 KiB GraphQL queries with identical prefix),
        //      no-store & Vary: * refusal + stale scrubbing, 256 KiB entry / 512 KiB total quota pruning
        //      + stale plan prefix eviction, corrupt JSON fail-closed via row.decode, and full cold->warm
        //      coldPatch hydration check.
        let serve_mjs = root.join("web/serve/serve.mjs");
        let comp_mjs = root.join("web/serve/compression.mjs");
        let (plan_notes, _) =
            contract::compile_path_mapped(&root.join("apps/notes/app.contract")).unwrap();
        let notes_plan = crate::plan::Plan::new(&plan_notes);
        let kept_js = super::runtime(&notes_plan, &[0]);
        let script_path = temp.path().join("check_1240_006.mjs");
        let script = format!(
            r#"
import {{ createHash }} from 'node:crypto';
import {{ webCacheControl, webContentType }} from {serve};
import {{ bodyDigest }} from {comp};

// Part A: serve.mjs immutable asset verification & MIME types.
if (webContentType('/assets/photo.avif') !== 'image/avif') throw Error('missing .avif MIME');
if (webContentType('/assets/anim.gif') !== 'image/gif') throw Error('missing .gif MIME');

const body = Buffer.from('<svg><rect/></svg>');
const hex12 = createHash('sha256').update(body).digest('hex').slice(0, 12);
const b64url = bodyDigest(body);
const route = `/assets/hero.${{hex12}}.svg`;
const imm = 'public, max-age=31536000, immutable';
if (webCacheControl({{ route, body, immutable: false }}, body, b64url) !== imm) {{
  throw Error('valid hashed asset with base64url digest did not get immutable');
}}
if (webCacheControl({{ route, body, immutable: false }}, body) !== imm) {{
  throw Error('valid hashed asset with 2-arg call did not get immutable');
}}
// W1 tamper seed: altered bytes under same hashed filename must fail closed to no-cache.
const tampered = Buffer.from('<svg><circle/></svg>');
const tamperedDigest = bodyDigest(tampered);
if (webCacheControl({{ route, body: tampered, immutable: false }}, tampered, tamperedDigest) !== 'no-cache') {{
  throw Error('tampered hashed asset escaped to immutable');
}}
if (webCacheControl({{ route: '/assets/unhashed.svg', body, immutable: false }}, body, b64url) !== 'no-cache') {{
  throw Error('unhashed asset escaped to immutable');
}}

// Part B: Web keep runtime semantics.
const store = new Map();
globalThis.localStorage = {{
  get length() {{ return store.size; }},
  key(i) {{ return Array.from(store.keys())[i] ?? null; }},
  getItem(k) {{ return store.has(k) ? store.get(k) : null; }},
  setItem(k, v) {{ store.set(k, String(v)); }},
  removeItem(k) {{ store.delete(k); }},
}};

{kept_js}

// B1: Non-truncating 128-bit hash on >1 KiB GraphQL bodies with identical prefixes.
const bigPrefix = 'query CollectionProducts($handle:String!){{collection(handle:$handle){{' + 'a '.repeat(600) + '}}}}';
const req1 = {{ method: 'POST', url: 'https://shop.example/graphql', headers: [['Content-Type', 'application/json']], body: JSON.stringify({{ query: bigPrefix, variables: {{ handle: 'mens' }} }}) }};
const req2 = {{ method: 'POST', url: 'https://shop.example/graphql', headers: [['content-type', 'application/json']], body: JSON.stringify({{ query: bigPrefix, variables: {{ handle: 'womens' }} }}) }};
const req1DiffCase = {{ method: 'POST', url: 'https://shop.example/graphql', headers: [['content-type', 'application/json']], body: req1.body }};
if (keptKey(0, req1) === keptKey(0, req2)) throw Error('128-bit hash collided on >1 KiB GraphQL trailing variables');
if (keptKey(0, req1) !== keptKey(0, req1DiffCase)) throw Error('header casing broke canonical key');

// B2: Cold persist -> repeat hydrate -> decode fail-closed on corrupt JSON.
if (keptHasAny()) throw Error('expected empty store initially');
keptPersist(0, req1, {{ status: 200, body: JSON.stringify({{ title: 'Mens' }}), cc: 'max-age=60', vary: 'Accept-Encoding' }});
if (!keptHasAny()) throw Error('keptHasAny false after persist');
const row = {{ value: null, decode: (v) => {{ if (typeof v?.title !== 'string') throw Error('bad'); return [v.title]; }} }};
keptHydrate(0, row, req1);
if (JSON.stringify(row.value) !== '["Mens"]') throw Error('hydrate failed: ' + JSON.stringify(row.value));

// Corrupt stored payload fails closed without throwing.
store.set(keptKey(0, req1), JSON.stringify({{ t: Date.now(), b: '{{"wrong":123}}' }}));
const rowBad = {{ value: ['fallback'], decode: (v) => {{ if (typeof v?.title !== 'string') throw Error('bad'); return [v.title]; }} }};
keptHydrate(0, rowBad, req1);
if (JSON.stringify(rowBad.value) !== '["fallback"]') throw Error('corrupt payload mutated row.value');

// B3: no-store and Vary: * scrub pre-existing entry and refuse storage.
keptPersist(0, req1, {{ status: 200, body: JSON.stringify({{ title: 'A' }}), cc: '', vary: '' }});
keptPersist(0, req1, {{ status: 200, body: JSON.stringify({{ title: 'Secret' }}), cc: 'private, no-store', vary: '' }});
if (store.has(keptKey(0, req1))) throw Error('no-store failed to scrub stale entry');
keptPersist(0, req1, {{ status: 200, body: JSON.stringify({{ title: 'A' }}), cc: '', vary: '' }});
keptPersist(0, req1, {{ status: 200, body: JSON.stringify({{ title: 'Star' }}), cc: 'max-age=60', vary: 'Accept, *' }});
if (store.has(keptKey(0, req1))) throw Error('Vary: * failed to scrub stale entry');

// B4: Stale plan digest eviction & 512 KiB total quota cap + 256 KiB single-entry cap.
store.set('exact:kept:v1:000000000000:0:deadbeef', JSON.stringify({{ t: 1, b: '{{}}' }}));
keptPersist(0, req1, {{ status: 200, body: 'x'.repeat(262145), cc: '', vary: '' }});
if (store.has(keptKey(0, req1))) throw Error('>256 KiB entry was stored');
for (let i = 0; i < 6; i++) {{
  const r = {{ method: 'GET', url: 'https://api.example/' + i, headers: [], body: '' }};
  keptPersist(0, r, {{ status: 200, body: JSON.stringify({{ d: 'a'.repeat(150000), i }}), cc: '', vary: '' }});
}}
if (store.has('exact:kept:v1:000000000000:0:deadbeef')) throw Error('stale plan digest was not pruned');
let totalChars = 0;
for (const [k, v] of store.entries()) if (k.startsWith('exact:kept:v1:')) totalChars += v.length;
if (totalChars > 524288) throw Error('total kept storage exceeded 512 KiB: ' + totalChars);

console.log('OK_1240_006');
"#,
            serve = serde_json::to_string(serve_mjs.to_str().unwrap()).unwrap(),
            comp = serde_json::to_string(comp_mjs.to_str().unwrap()).unwrap(),
            kept_js = kept_js,
        );
        std::fs::write(&script_path, script).unwrap();
        let output = Command::new("bun")
            .arg(&script_path)
            .output()
            .expect("invoke bun for 1240.006 check");
        assert!(
            output.status.success()
                && String::from_utf8_lossy(&output.stdout).contains("OK_1240_006"),
            "1240.006 bun verification failed:\nstdout={}\nstderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}
