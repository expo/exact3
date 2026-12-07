//! Embedded Web history modes (`"document"`, `"memory"`, `"hash"`), ShadowRoot &
//! light-DOM `@scope` isolation, and `AbortController` teardown (`LLP 1212.000` D5,
//! `LLP 1212.002` D4).
//!
//! Zero bytes emitted for default standalone `"document"` publications (`P9`).

/// Browser history adapter selected for a mounted Exact3 Web root (`LLP 1212.000` D5).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HistoryMode {
    /// Default standalone document: uses `window.navigation` / `window.history`.
    #[default]
    Document,
    /// Isolated in-memory stack (multi-instance / ShadowRoot / micro-frontend):
    /// never touches `window.history`, `location`, `globalThis.navigation`, or host `window.scrollTo`.
    Memory,
    /// Hash-backed history (`location.hash`): isolates path routing from host page paths.
    Hash,
}

/// First-class `--embed` Web build options (`LLP 1212.002` D4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmbedBuild {
    /// History adapter used by `mount(host, opts)`. Defaults to `HistoryMode::Memory`.
    pub history: HistoryMode,
    /// Optional custom element tag name (`--element <tag-name>`) registered around `mount()`.
    pub custom_element: Option<String>,
}

impl Default for EmbedBuild {
    fn default() -> Self {
        Self {
            history: HistoryMode::Memory,
            custom_element: None,
        }
    }
}

/// Emits the closure-local history adapter and `AbortController` teardown for non-`Document`
/// embedded mounts (`LLP 1212.000` D5, `LLP 1212.002` D4).
///
/// - `HistoryMode::Memory` stores canonical `origin + path` URLs so `routeTarget()` Back
///   traversal matches cleanly without ever touching host `window.history` or `location`.
/// - `HistoryMode::Hash` enforces a single active hash mount per window via
///   `Symbol.for('exact.hash')`, preserves inner `#fragment`, guards async `hashchange`
///   re-entry with `lastStampedHash`, and never calls host `history.replaceState`.
pub fn embed_adapter(mode: HistoryMode, initial_url: &str) -> String {
    let initial = serde_json::to_string(initial_url).unwrap_or_else(|_| "\"/\"".into());
    match mode {
        HistoryMode::Document => String::new(),
        HistoryMode::Memory => format!(
            "const routeEmbedAc=new AbortController(),routeEmbedRoot=()=>r.getRootNode();\
const routeMemOrigin=(typeof location==='object'&&location.origin&&location.origin!=='null')?location.origin:'https://exact.invalid';\
const routeMemNorm=u=>{{const s=String(u||'/');return s.startsWith('/')?s:'/'+s;}};\
const routeMemEntries=[{{key:'m0',index:0,url:routeMemOrigin+routeMemNorm(typeof routeEmbedInitUrl==='string'?routeEmbedInitUrl:{initial}),state:null,getState(){{return this.state;}}}}];\
let routeMemIdx=0;\
const routeMemListeners=new Map();\
const routeNavApi={{get currentEntry(){{return routeMemEntries[routeMemIdx];}},entries(){{return routeMemEntries.slice();}},\
updateCurrentEntry(o){{routeMemEntries[routeMemIdx].state=o?.state??null;}},\
addEventListener(t,f){{if(!routeMemListeners.has(t))routeMemListeners.set(t,new Set());routeMemListeners.get(t).add(f);}},\
removeEventListener(t,f){{routeMemListeners.get(t)?.delete(f);}},\
traverseTo(k){{const i=routeMemEntries.findIndex(e=>e.key===k);if(i<0)return;const from=routeMemEntries[routeMemIdx];routeMemIdx=i;for(const f of routeMemListeners.get('currententrychange')||[])f({{navigationType:'traverse',from}});return{{committed:Promise.resolve(routeMemEntries[i]),finished:Promise.resolve(routeMemEntries[i])}};}}}};\
const routeEmbedAddress=()=>{{try{{const u=new URL(routeMemEntries[routeMemIdx].url);return u.pathname+u.search;}}catch{{return '/';}}}};\
function routeEmbedStamp(url,push){{const f=typeof routeTop==='function'?routeTop()?.[5]:'';const full=routeMemOrigin+routeMemNorm(url)+(f?'#'+f:'');if(push){{routeMemEntries.splice(routeMemIdx+1);const k='m'+routeMemEntries.length;routeMemEntries.push({{key:k,index:routeMemEntries.length,url:full,state:null,getState(){{return this.state;}}}});routeMemIdx=routeMemEntries.length-1;}}else{{routeMemEntries[routeMemIdx].url=full;}}}}\
r.exactDestroy=()=>{{routeEmbedAc.abort();routeMemListeners.clear();}};"
        ),
        HistoryMode::Hash => format!(
            "const routeEmbedAc=new AbortController(),routeEmbedRoot=()=>r.getRootNode();\
const routeHashLockSym=Symbol.for('exact.hash');\
if(globalThis[routeHashLockSym])throw new Error('Only one active Exact hash-history mount is allowed per window; call destroy() on the existing mount first.');\
globalThis[routeHashLockSym]=routeEmbedAc;\
routeEmbedAc.signal.addEventListener('abort',()=>{{if(globalThis[routeHashLockSym]===routeEmbedAc)delete globalThis[routeHashLockSym];}},{{once:true}});\
const routeHashInit=typeof routeEmbedInitUrl==='string'?routeEmbedInitUrl:{initial};\
let routeHashState=null,routeLastStampedHash=null;\
const routeHashFull=()=>{{const h=location.hash.slice(1);return h.startsWith('/')?h:routeHashInit;}};\
const routeHashRead=()=>routeHashFull().split('#',1)[0];\
const routeNavApi={{currentEntry:{{key:'h0',index:0,getState:()=>routeHashState}},entries(){{return[this.currentEntry];}},\
updateCurrentEntry(o){{routeHashState=o?.state??null;}},\
addEventListener(t,f){{if(t==='currententrychange')window.addEventListener('hashchange',()=>{{if(location.hash===routeLastStampedHash){{routeLastStampedHash=null;return;}}routeLastStampedHash=null;f({{navigationType:'traverse'}});}},{{signal:routeEmbedAc.signal}});}},\
removeEventListener(){{}},traverseTo(){{}}}};\
const routeEmbedAddress=routeHashRead;\
function routeEmbedStamp(url,push){{const f=typeof routeTop==='function'?routeTop()?.[5]:'';const full=url+(f?'#'+f:'');const target='#'+full;if(location.hash!==target){{routeLastStampedHash=target;if(push)location.hash=target;else try{{location.replace(location.pathname+location.search+target);}}catch{{location.hash=target;}}}}}}\
r.exactDestroy=()=>{{routeEmbedAc.abort();}};"
        ),
    }
}

/// Adapts stylesheet root rules for ShadowRoot container-scoped embeds (`LLP 1212.002` D4).
/// Leaves `container: exact-split / inline-size` exclusively on the split outlet wrapper
/// (never on `:host`, so sibling rails never skew container width).
pub fn shadow_css(css: &str) -> String {
    let scoped = css
        .replace("html,body", ":host")
        .replace(":root", ":host")
        .replace("@media (min-width:", "@container (min-width:");
    format!(":host{{display:block}}{scoped}")
}

/// Wraps stylesheet rules in `@scope ([data-exact-app="<hash>"]) to ([data-exact-app])`
/// for concurrent light-DOM (`shadow: false`) mounts (`LLP 1212.002` D4).
pub fn light_scope_css(app_hash: &str, css: &str) -> String {
    let scoped = css
        .replace("html,body", ":scope")
        .replace(":root", ":scope")
        .replace("@media (min-width:", "@container (min-width:");
    format!("@scope ([data-exact-app=\"{app_hash}\"]) to ([data-exact-app]){{{scoped}}}")
}
