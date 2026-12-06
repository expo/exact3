//! Compiled per-app typed URL, static-redirect, and synchronous-guard codec (LLP 1212 D4).
//!
//! Replaces the legacy comment-macro `route-url.js` template by emitting one compact JavaScript
//! codec directly from the validated route IR. Supports `#fragment` (aligned with
//! `exact_location::url::encode_fragment`), typed path/query parameters (`Text`, `SafeUint`,
//! `SafeInt`, `Bool`, `Enum`), route-scoped query parameters, single-hop static redirects, and
//! server/client-agreed synchronous `when` guards, paying zero bytes for unused features (P9).

use crate::plan::Plan;
use crate::resource::quote;
use serde_json::{json, Value as Json};

/// Declared parameter value kind for typed route path/query codecs.
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub(crate) enum ParamType {
    Text,
    SafeUint,
    SafeInt,
    Bool,
    Enum(Vec<String>),
}

/// One typed parameter declared on a route (either a `:name` path capture or a route-scoped query).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ParamSpec {
    pub name: String,
    pub ty: ParamType,
    pub required: bool,
}

/// Pure synchronous guard expression evaluated identically in Rust and emitted JS.
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub(crate) enum GuardExpr {
    ParamEq { name: String, value: String },
    ParamNe { name: String, value: String },
    QueryEq { name: String, value: String },
    QueryNe { name: String, value: String },
    QueryPresent { name: String },
    StateSlot { slot: usize },
    Not(Box<GuardExpr>),
    And(Vec<GuardExpr>),
    Or(Vec<GuardExpr>),
}

/// Synchronous `when` guard on a route redirecting to `redirect_to` when `allow` evaluates false.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SyncGuard {
    pub route: String,
    pub allow: GuardExpr,
    pub redirect_to: String,
    pub status: u16,
}

/// Single-hop static redirect from a disjoint source pattern to a declared target route.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct StaticRedirect {
    pub from_pattern: String,
    pub to_route: String,
    pub param_map: Vec<(String, String)>,
    pub status: u16,
}

/// One route row in the compiled codec IR.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RouteSpec {
    pub name: String,
    pub pattern: String,
    pub parent: Option<u32>,
    pub tab: bool,
    pub notfound: bool,
    pub presentation: exact_plan::RoutePresentation,
    pub path_params: Vec<ParamSpec>,
    pub query_params: Vec<ParamSpec>,
}

/// Full per-app codec specification compiled to JavaScript from the validated route IR.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct CodecSpec {
    pub routes: Vec<RouteSpec>,
    pub shared_queries: Vec<String>,
    pub identity_queries: Vec<String>,
    pub redirects: Vec<StaticRedirect>,
    pub guards: Vec<SyncGuard>,
}

impl CodecSpec {
    /// Build a codec specification from a compiled [`Plan`].
    pub(crate) fn from_plan(plan: &Plan) -> Self {
        let shared_queries: Vec<String> = plan
            .query_params
            .iter()
            .map(|q| plan.str(q.name).to_owned())
            .collect();
        let mut identity_queries = Vec::new();
        for p in &plan.route_params {
            if p.is_query && p.identity {
                let name = plan.str(p.name).to_owned();
                if !identity_queries.contains(&name) {
                    identity_queries.push(name);
                }
            }
        }
        let param_ty = |p: &exact_plan::RouteParamsRow| match p.kind {
            exact_plan::RouteParamKind::Text => ParamType::Text,
            exact_plan::RouteParamKind::SafeUint => ParamType::SafeUint,
            exact_plan::RouteParamKind::SafeInt => ParamType::SafeInt,
            exact_plan::RouteParamKind::Bool => ParamType::Bool,
            exact_plan::RouteParamKind::Enum => ParamType::Enum(
                plan.str(p.enum_values)
                    .split(',')
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect(),
            ),
        };
        let routes = plan
            .routes
            .iter()
            .enumerate()
            .map(|(route_idx, r)| {
                let pattern = plan.str(r.pattern);
                let path_params = if r.notfound {
                    Vec::new()
                } else {
                    pattern
                        .split('/')
                        .filter_map(|seg| seg.strip_prefix(':'))
                        .map(|name| {
                            let declared = plan.route_params.iter().find(|p| {
                                p.route.0 as usize == route_idx
                                    && !p.is_query
                                    && plan.str(p.name) == name
                            });
                            ParamSpec {
                                name: name.to_owned(),
                                ty: declared.map_or(ParamType::Text, param_ty),
                                required: true,
                            }
                        })
                        .collect()
                };
                let query_params: Vec<ParamSpec> = plan
                    .route_params
                    .iter()
                    .filter(|p| p.route.0 as usize == route_idx && p.is_query)
                    .map(|p| ParamSpec {
                        name: plan.str(p.name).to_owned(),
                        ty: param_ty(p),
                        required: p.required,
                    })
                    .collect();
                RouteSpec {
                    name: plan.str(r.name).to_owned(),
                    pattern: pattern.to_owned(),
                    parent: r.parent.map(|p| p.0),
                    tab: r.tab,
                    notfound: r.notfound,
                    presentation: r.presentation,
                    path_params,
                    query_params,
                }
            })
            .collect();
        let redirects = plan
            .redirects
            .iter()
            .filter_map(|rd| {
                let target = plan.routes.get(rd.to_route.0 as usize)?;
                let param_map = plan
                    .str(rd.param_map)
                    .split(',')
                    .filter(|s| !s.is_empty())
                    .filter_map(|pair| pair.split_once('='))
                    .map(|(d, s)| (d.to_owned(), s.to_owned()))
                    .collect();
                Some(StaticRedirect {
                    from_pattern: plan.str(rd.from_pattern).to_owned(),
                    to_route: plan.str(target.name).to_owned(),
                    param_map,
                    status: rd.status as u16,
                })
            })
            .collect();
        let guards = plan
            .route_guards
            .iter()
            .filter_map(|g| {
                let route = plan.routes.get(g.route.0 as usize)?;
                let target = plan.routes.get(g.redirect_to.0 as usize)?;
                let slot_name = plan.str(g.slot_name);
                let slot = plan
                    .slots
                    .iter()
                    .position(|s| plan.str(s.name) == slot_name)?;
                Some(SyncGuard {
                    route: plan.str(route.name).to_owned(),
                    allow: GuardExpr::StateSlot { slot },
                    redirect_to: plan.str(target.pattern).to_owned(),
                    status: 302,
                })
            })
            .collect();
        Self {
            routes,
            shared_queries,
            identity_queries,
            redirects,
            guards,
        }
    }

    pub(crate) fn param_names(&self) -> Vec<String> {
        let mut names = Vec::new();
        for r in &self.routes {
            for seg in split_parts(&r.pattern, r.notfound) {
                if let Some(name) = seg.strip_prefix(':') {
                    if !names.iter().any(|n| n == name) {
                        names.push(name.to_owned());
                    }
                }
            }
        }
        names
    }

    pub(crate) fn all_query_names(&self) -> Vec<String> {
        let mut names = self.shared_queries.clone();
        for r in &self.routes {
            for q in &r.query_params {
                if !names.iter().any(|n| n == &q.name) {
                    names.push(q.name.clone());
                }
            }
        }
        names
    }

    pub(crate) fn has_route_scoped_queries(&self) -> bool {
        self.routes.iter().any(|r| !r.query_params.is_empty())
    }

    pub(crate) fn has_typed_params(&self) -> bool {
        self.routes.iter().any(|r| {
            r.path_params
                .iter()
                .chain(&r.query_params)
                .any(|p| p.ty != ParamType::Text)
        })
    }

    pub(crate) fn needs_encoder(&self) -> bool {
        !self.all_query_names().is_empty()
            || !self.redirects.is_empty()
            || !self.guards.is_empty()
            || self.routes.iter().filter(|r| !r.notfound && r.tab).count() >= 2
            || self
                .routes
                .iter()
                .any(|r| r.notfound || r.pattern.split('/').any(|p| p.starts_with(':')))
    }
}

pub(crate) fn plan_needs_encoder(plan: &Plan) -> bool {
    !plan.query_params.is_empty()
        || !plan.redirects.is_empty()
        || !plan.route_guards.is_empty()
        || plan.routes.iter().filter(|r| !r.notfound && r.tab).count() >= 2
        || plan.routes.iter().any(|route| {
            route.notfound
                || plan
                    .str(route.pattern)
                    .split('/')
                    .any(|p| p.starts_with(':'))
        })
}

#[cfg(test)]
impl GuardExpr {
    fn emit_js(&self) -> String {
        match self {
            Self::ParamEq { name, value } => {
                format!("(p[{}]==={})", quote(name), quote(value))
            }
            Self::ParamNe { name, value } => {
                format!("(p[{}]!=={})", quote(name), quote(value))
            }
            Self::QueryEq { name, value } => {
                format!("(q.get({})==={})", quote(name), quote(value))
            }
            Self::QueryNe { name, value } => {
                format!("(q.get({})!=={})", quote(name), quote(value))
            }
            Self::QueryPresent { name } => format!("q.has({})", quote(name)),
            Self::StateSlot { slot } => {
                format!("(typeof s{slot}!=='undefined'&&Boolean(s{slot}))")
            }
            Self::Not(inner) => format!("(!{})", inner.emit_js()),
            Self::And(items) => {
                if items.is_empty() {
                    "true".into()
                } else {
                    format!(
                        "({})",
                        items
                            .iter()
                            .map(Self::emit_js)
                            .collect::<Vec<_>>()
                            .join("&&")
                    )
                }
            }
            Self::Or(items) => {
                if items.is_empty() {
                    "false".into()
                } else {
                    format!(
                        "({})",
                        items
                            .iter()
                            .map(Self::emit_js)
                            .collect::<Vec<_>>()
                            .join("||")
                    )
                }
            }
        }
    }
}

pub(crate) fn split_parts(pattern: &str, notfound: bool) -> Vec<&str> {
    if notfound || pattern == "/" {
        Vec::new()
    } else {
        pattern.trim_start_matches('/').split('/').collect()
    }
}

fn emit_type_descriptor(ty: &ParamType) -> Json {
    match ty {
        ParamType::Text => json!("s"),
        ParamType::SafeUint => json!("u"),
        ParamType::SafeInt => json!("i"),
        ParamType::Bool => json!("b"),
        ParamType::Enum(variants) => json!(variants),
    }
}

/// Emit standalone guard admission (`routeGuards` + `routeAdmit`) compiled from
/// full plan predicate bytecode (`plan.route_guards[].predicate`), placed after
/// slot declarations in `mutation.rs` so `routeURL` stays 100% pure and free of TDZ
/// or slot-index drift (LLP 1212 D1/D4).
pub(crate) fn emit_guards(plan: &Plan) -> Result<String, String> {
    if plan.route_guards.is_empty() {
        return Ok(String::new());
    }
    let mut js = String::from("const routeGuards={");
    let mut first = true;
    for g in &plan.route_guards {
        let Some(route) = plan.routes.get(g.route.0 as usize) else {
            continue;
        };
        let Some(target) = plan.routes.get(g.redirect_to.0 as usize) else {
            continue;
        };
        let target_idx = g.redirect_to.0 as usize;
        let accepts_next = plan.route_params.iter().any(|rp| {
            rp.route.0 as usize == target_idx && rp.is_query && plan.str(rp.name) == "next"
        }) || plan.query_params.iter().any(|q| plan.str(q.name) == "next");
        let pred_js = crate::expr::expr(plan, g.predicate)?;
        if !first {
            js.push(',');
        }
        first = false;
        js.push_str(&format!(
            "{}:[()=>Boolean({pred_js}),{},{}]",
            quote(plan.str(route.name)),
            quote(plan.str(target.pattern)),
            if accepts_next { "1" } else { "0" },
        ));
    }
    js.push_str("};function routeAdmit(d){const g=routeGuards[d.row.name];if(!g||g[0]())return d;let t=g[1];if(g[2]&&!t.includes('next='))t+=(t.includes('?')?'&':'?')+'next='+urlEncode(d.url);const next=routeURL(t+(d.fragment&&!t.includes('#')?'#'+d.fragment:''),true);next.redirected=true;next.status=302;return next;}");
    Ok(js)
}

/// Emit the complete per-app compiled URL prelude directly from `plan`.
pub(crate) fn emit_for_plan(plan: &Plan) -> String {
    let spec = CodecSpec::from_plan(plan);
    emit_codec(&spec)
}

/// Compile a [`CodecSpec`] directly into a compact JavaScript route codec module.
pub(crate) fn emit_codec(spec: &CodecSpec) -> String {
    let param_names = spec.param_names();
    let query_names = spec.all_query_names();
    let has_path_params = !param_names.is_empty();
    let has_queries = !query_names.is_empty();
    let has_fallback = spec.routes.iter().any(|r| r.notfound);
    let has_scoped_queries = spec.has_route_scoped_queries();
    let has_typed = spec.has_typed_params();
    let has_redirects = !spec.redirects.is_empty();
    let has_identity_queries = !spec.identity_queries.is_empty();

    let tab_contexts: Vec<&str> = spec
        .routes
        .iter()
        .filter(|r| {
            !r.notfound
                && r.tab
                && r.path_params.is_empty()
                && !r.query_params.iter().any(|q| q.required)
        })
        .map(|r| r.name.as_str())
        .collect();
    let has_tab_contexts = tab_contexts.len() >= 2;
    let ancestor_tab = |start: usize| -> Option<&str> {
        let mut current = spec.routes.get(start)?.parent;
        for _ in 0..spec.routes.len() {
            let idx = current? as usize;
            let row = spec.routes.get(idx)?;
            if row.tab && tab_contexts.contains(&row.name.as_str()) {
                return Some(row.name.as_str());
            }
            current = row.parent;
        }
        tab_contexts.first().copied()
    };

    let rows: Vec<Json> = spec
        .routes
        .iter()
        .enumerate()
        .map(|(idx, r)| {
            let parts = split_parts(&r.pattern, r.notfound);
            let spell: Vec<String> = parts
                .iter()
                .map(|p| {
                    if p.starts_with(':')
                        || (!p.is_empty()
                            && *p != "."
                            && *p != ".."
                            && p.bytes().all(|b| {
                                b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~')
                            }))
                    {
                        (*p).to_owned()
                    } else {
                        exact_location::url::canonical(&format!("/{p}"))[1..].to_owned()
                    }
                })
                .collect();
            let mut row = json!({
                "name": r.name,
                "parts": parts,
                "parent": r.parent,
                "notfound": r.notfound,
            });
            if has_tab_contexts && !r.notfound && !r.tab {
                row["contexts"] = json!(tab_contexts);
                if let Some(def_ctx) = ancestor_tab(idx) {
                    row["defaultContext"] = json!(def_ctx);
                }
            }
            match r.presentation {
                exact_plan::RoutePresentation::Push => {}
                exact_plan::RoutePresentation::Sheet => {
                    row["presentation"] = json!("sheet");
                }
                exact_plan::RoutePresentation::FullScreen => {
                    row["presentation"] = json!("fullscreen");
                }
                exact_plan::RoutePresentation::ModalOnCompact => {
                    row["presentation"] = json!("modalOnCompact");
                }
            }
            if spell.iter().zip(&parts).any(|(a, b)| a != b) {
                row["spell"] = json!(spell);
            }
            if has_scoped_queries {
                let mut qlist: Vec<&str> = r
                    .query_params
                    .iter()
                    .map(|q| q.name.as_str())
                    .chain(spec.shared_queries.iter().map(String::as_str))
                    .collect();
                qlist.sort_unstable();
                qlist.dedup();
                row["queries"] = json!(qlist);
                let req: Vec<&str> = r
                    .query_params
                    .iter()
                    .filter(|q| q.required)
                    .map(|q| q.name.as_str())
                    .collect();
                if !req.is_empty() {
                    row["req"] = json!(req);
                }
            }
            if has_typed {
                let mut types = serde_json::Map::new();
                for p in r.path_params.iter().chain(&r.query_params) {
                    if p.ty != ParamType::Text {
                        types.insert(p.name.clone(), emit_type_descriptor(&p.ty));
                    }
                }
                if !types.is_empty() {
                    row["types"] = Json::Object(types);
                }
            }
            row
        })
        .collect();
    let has_spelling = rows.iter().any(|row| row.get("spell").is_some());

    let mut data = json!({
        "routeRows": rows,
        "paramNames": param_names,
        "queryNames": query_names,
    });
    if has_redirects {
        let redirect_rows: Vec<Json> = spec
            .redirects
            .iter()
            .map(|rd| {
                let parts = split_parts(&rd.from_pattern, false);
                let map: Vec<[&str; 2]> = rd
                    .param_map
                    .iter()
                    .map(|(d, s)| [d.as_str(), s.as_str()])
                    .collect();
                json!([parts, rd.to_route, map, rd.status])
            })
            .collect();
        data["routeRedirects"] = json!(redirect_rows);
    }

    if has_identity_queries {
        data["identityQueries"] = json!(spec.identity_queries);
    }

    let mut js = String::new();
    let mut keys = vec!["routeRows", "paramNames", "queryNames"];
    if has_redirects {
        keys.push("routeRedirects");
    }
    if has_identity_queries {
        keys.push("identityQueries");
    }
    js.push_str(&format!("const {{{}}}=", keys.join(",")));
    js.push_str(&crate::sanitize::escape_inline_script(&data.to_string()));
    js.push(';');
    js.extend(include_str!("route-url-input.js").lines().map(str::trim));
    if spec.needs_encoder() {
        js.push_str(super::ROUTE_ENCODER.trim_end());
    }

    let parts_expr = if has_spelling {
        "(row.spell||row.parts)"
    } else {
        "row.parts"
    };
    if has_path_params {
        js.push_str(&format!(
            "const routePathname=(row,params)=>'/'+{parts_expr}.map(p=>params&&p.startsWith(':')?urlEncode(params[p.slice(1)]):p).join('/');"
        ));
        js.push_str("function routeParams(row,read){const params=Object.fromEntries(paramNames.map(n=>[n,'']));row.parts.forEach((p,i)=>{if(p.startsWith(':')){const name=p.slice(1);params[name]=read(name,i);}});return params;}");
    } else {
        js.push_str(&format!(
            "const routePathname=row=>'/'+{parts_expr}.join('/');"
        ));
    }

    if has_typed {
        js.push_str(concat!(
            "function routeCheckType(row,name,v){",
            "const t=row.types?.[name];if(!t)return;",
            "if(t==='u'){if(!/^(0|[1-9]\\d*)$/.test(v)||Number(v)>9007199254740991)urlRefuse('Type',name,'use an exact binary64 unsigned integer (0..=9007199254740991)');}",
            "else if(t==='i'){if(!/^(0|-?[1-9]\\d*)$/.test(v)||Math.abs(Number(v))>9007199254740991)urlRefuse('Type',name,'use an exact binary64 signed integer (-9007199254740991..=9007199254740991)');}",
            "else if(t==='b'){if(v!=='true'&&v!=='false')urlRefuse('Type',name,'use true or false');}",
            "else if(Array.isArray(t)&&!t.includes(v))urlRefuse('Type',name,'use a declared enum variant');",
            "}",
        ));
    }

    js.push_str("function routeURL(raw,external=false){");
    js.push_str("const hash=raw.indexOf('#'),fragment=hash<0?'':new URL('http://x/'+raw.slice(hash)).hash.slice(1);if(hash>=0)raw=raw.slice(0,hash);");
    js.push_str(
        "const q=raw.indexOf('?'),path=q<0?raw:raw.slice(0,q),query=q<0?'':raw.slice(q+1);",
    );
    js.push_str("let values=new Map();");
    js.push_str("for(const pair of query?query.split('&'):[]){");
    js.push_str(
        "const equal=pair.indexOf('='),name=equal<0?pair:pair.slice(0,equal);let key,keyError;",
    );
    js.push_str("try{key=urlDecode(name);}catch(error){if(external)continue;keyError=error;}");
    if has_queries {
        js.push_str(
            "if(external&&(!key||!key.startsWith('_')&&!queryNames.includes(key)))continue;",
        );
    } else {
        js.push_str("if(external&&(!key||!key.startsWith('_')))continue;");
    }
    js.push_str("if(equal<0)urlRefuse('Syntax',pair,'write each query parameter as name=value');");
    js.push_str("if(keyError)throw keyError;const value=urlDecode(pair.slice(equal+1));");
    js.push_str("if(values.has(key))urlRefuse('Duplicate',key,'supply each parameter exactly once');values.set(key,value);}");

    if has_fallback {
        js.push_str("const originalValues=new Map(values),context=values.get('_context'),outlets=[...values].filter(([k])=>k.startsWith('_outlet.'));values.delete('_context');");
    } else {
        js.push_str("const context=values.get('_context'),outlets=[...values].filter(([k])=>k.startsWith('_outlet.'));values.delete('_context');");
    }
    js.push_str("for(const [name]of outlets){if(!/^[A-Za-z_$][A-Za-z0-9_$]*$/.test(name.slice(8)))urlRefuse('Syntax',name,'use a declared outlet name');values.delete(name);}");
    js.push_str("if(!path.startsWith('/')||path[1]==='/'||/[?#\\\\]/.test(path))urlRefuse('Syntax','path','use an origin-relative path without a fragment or backslash');");
    js.push_str("let segments=path==='/'?[]:path.slice(1).split('/').map(urlDecode);");

    if has_redirects {
        js.push_str(concat!(
            "let redirected=false,status;",
            "for(const [rParts,toRoute,pMap,rStatus]of routeRedirects){",
            "if(rParts.length!==segments.length)continue;",
            "const bound=Object.create(null);let ok=true;",
            "for(let i=0;i<rParts.length;i++){const rp=rParts[i],sv=segments[i];",
            "if(rp.startsWith(':')){if(!sv||sv==='.'||sv==='..'||/[\\/\\\\]/.test(sv)){ok=false;break;}bound[rp.slice(1)]=sv;}",
            "else if(rp!==sv){ok=false;break;}}",
            "if(ok){const target=routeRows.find(r=>!r.notfound&&r.name===toRoute);",
            "segments=target.parts.map(tp=>tp.startsWith(':')?bound[pMap.find(([d])=>d===tp.slice(1))[1]]:tp);",
            "redirected=true;status=rStatus;break;}}",
        ));
    }

    let notfound_filter = if has_fallback { "!r.notfound&&" } else { "" };
    if has_typed && has_path_params {
        js.push_str(&format!(
            "let row=routeRows.find(r=>{notfound_filter}r.parts.length===segments.length&&r.parts.every((p,i)=>!p.startsWith(':')&&p===segments[i]))||routeRows.find(r=>{notfound_filter}r.parts.length===segments.length&&r.parts.every((p,i)=>p.startsWith(':')?!!segments[i]:p===segments[i]));"
        ));
    } else {
        let seg_match = if has_path_params {
            "p.startsWith(':')?!!segments[i]:p===segments[i]"
        } else {
            "p===segments[i]"
        };
        js.push_str(&format!(
            "let row=routeRows.find(r=>{notfound_filter}r.parts.length===segments.length&&r.parts.every((p,i)=>{seg_match}));"
        ));
    }
    if has_fallback {
        js.push_str("const unmatched=!row;if(unmatched){row=routeRows.find(r=>r.notfound);values=originalValues;}");
    } else {
        js.push_str("if(!row)urlRefuse('UnknownRoute',path,'open a URL the app declares');");
    }

    if has_path_params {
        js.push_str("const params=routeParams(row,(name,i)=>{if(values.has(name))urlRefuse('Duplicate',name,'put a path parameter only in the path');values.set(name,segments[i]);return segments[i];});");
    } else {
        js.push_str("const params={};");
    }

    js.push_str("const ordered=[...values].sort(([a],[b])=>a<b?-1:a>b?1:0);");
    if has_scoped_queries {
        let is_path = if has_path_params {
            "row.parts.includes(':'+name)"
        } else {
            "false"
        };
        js.push_str(&format!(
            "const allowed=row.queries||queryNames,kept=[];for(const [name,value]of ordered){{if({is_path}){{kept.push([name,value]);continue;}}if(!allowed.includes(name)){{if(external)continue;urlRefuse('UnknownParameter',name,'use a parameter declared on this destination');}}kept.push([name,value]);}}"
        ));
    } else {
        let query_ok = if has_queries {
            "!queryNames.includes(name)"
        } else {
            "true"
        };
        let path_ok = if has_path_params {
            "&&!row.parts.includes(':'+name)"
        } else {
            ""
        };
        js.push_str(&format!(
            "for(const [name]of ordered)if({query_ok}{path_ok})urlRefuse('UnknownParameter',name,'use a parameter declared on this destination');"
        ));
    }

    if has_path_params {
        js.push_str("for(const [name,value]of ordered)if(row.parts.includes(':'+name)&&(!value||value==='.'||value==='..'||/[\\/\\\\]/.test(value)))urlRefuse('Type',name,'use a non-empty, non-dot path segment without separators');");
    }
    if has_typed {
        let iter = if has_scoped_queries {
            "kept"
        } else {
            "ordered"
        };
        js.push_str(&format!(
            "for(const [name,value]of {iter})routeCheckType(row,name,value);"
        ));
    }
    if has_scoped_queries {
        js.push_str("if(row.req)for(const req of row.req)if(!kept.some(([n])=>n===req))urlRefuse('Missing',req,'supply the required query parameter');");
    }

    if has_tab_contexts {
        js.push_str("let ctxUrl,ctxParsed;if(context!==undefined){const child=routeURL(context);if(!row.contexts||!row.contexts.includes(child.row.name))urlRefuse('Placement',child.row.name,'choose a context allowed by the destination');if(!(child.row.name===row.defaultContext&&!child.url.includes('?'))){ctxUrl=child.url;ctxParsed=child;}}");
    } else {
        js.push_str("if(context!==undefined){const child=routeURL(context);urlRefuse('Placement',child.row.name,'choose a context allowed by the destination');}");
    }
    js.push_str("for(const [name,value]of outlets){routeURL(value);urlRefuse('Placement',name.slice(8),'declare this outlet on its owning destination');}");

    let query_list = if has_scoped_queries {
        "kept"
    } else {
        "ordered"
    };
    if has_queries || has_tab_contexts {
        let filter = if has_path_params {
            ".filter(([n])=>!row.parts.includes(':'+n))"
        } else {
            ""
        };
        if has_tab_contexts {
            js.push_str(&format!(
                "const qPairs={query_list}{filter}.slice();if(ctxUrl!==undefined){{qPairs.push(['_context',ctxUrl]);qPairs.sort((a,b)=>a[0]<b[0]?-1:a[0]>b[0]?1:0);}}const suffix=qPairs.map(([n,v])=>urlEncode(n)+'='+urlEncode(v)).join('&');"
            ));
        } else {
            js.push_str(&format!(
                "const suffix={query_list}{filter}.map(([n,v])=>urlEncode(n)+'='+urlEncode(v)).join('&');"
            ));
        }
    }
    let path_expr = if has_fallback {
        "unmatched?new URL('http://x/'+segments.map(urlEncode).join('/')).pathname:routePathname(row,params)"
    } else {
        "routePathname(row,params)"
    };
    let url_expr = if has_queries || has_tab_contexts {
        format!("({path_expr})+(suffix?'?'+suffix:'')")
    } else {
        path_expr.to_owned()
    };
    let extra = if has_redirects {
        ",fragment,redirected,status"
    } else {
        ",fragment"
    };
    let ctx_extra = if has_tab_contexts {
        ",ctx:ctxParsed"
    } else {
        ""
    };
    js.push_str(&format!(
        "return {{row,params,url:{url_expr}{extra}{ctx_extra}}};}}"
    ));
    js
}

#[cfg(test)]
#[path = "route_codec_tests.rs"]
mod tests;
