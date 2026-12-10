#![cfg_attr(exact_core_no_std, no_std)]
#![forbid(unsafe_code)]
//! The format's positional Router, Tab, Entry and Params values at the
//! boundary to the pure route operations.
extern crate alloc;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
pub(crate) mod no_std_prelude {
    pub use alloc::{
        borrow::ToOwned,
        boxed::Box,
        format,
        string::{String, ToString},
        vec,
        vec::Vec,
    };
}
use alloc::collections::BTreeSet;
use core::cell::RefCell;
use exact_plan::{Plan, RoutePresentation, Value};
use exact_route::Tab;
pub use exact_route::{
    active_split_layout, compute_column_rects, encode_uri_component, open,
    project_stacks_for_viewport, replace_entity, reset, top, ActiveSplitLayout, ColumnRect, Entry,
    HingeRect, Router, SplitSpec, StackPresentation, Table, ViewportGeometry, WidthClass,
    PLACEHOLDER_VISIT_BIT,
};
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use no_std_prelude::*;

/// Admit a document load or restore from outside the app on the web.
/// A fragment belongs to the browser and is not passed here; supply the path and query.
pub fn web_entry_url(plan: &Plan, raw: &str) -> Result<String, exact_location::Refusal> {
    let filtered = exact_location::web_entry_query(raw, |name| {
        plan.query_params.iter().any(|q| plan.str(q.name) == name)
    })?;
    canonical_url(plan, Some(&filtered))
}

/// Canonicalize a route URL against the plan's declared router table.
/// `None` validates the plan's table at construction; `Some` opens a URL.
pub fn canonical_url(plan: &Plan, raw: Option<&str>) -> Result<String, exact_location::Refusal> {
    use exact_location::{canonical_resolved, undeclared, Declared, DeclaredParam, Kind, Redirect};
    let mut ty = plan.slot(plan.router.ok_or_else(undeclared)?).ty;
    for name in ["tabs", "stack", "params"] {
        let fields = plan.type_(ty).fields;
        let field = fields
            .iter()
            .map(|id| plan.field(id))
            .find(|f| plan.str(f.name) == name);
        ty = field.ok_or_else(undeclared)?.ty;
        if name != "params" {
            ty = plan.type_(ty).elem.ok_or_else(undeclared)?;
        }
    }
    let declared = plan.type_(ty).fields;
    let params: Vec<_> = declared
        .iter()
        .map(|f| plan.str(plan.field(f).name))
        .collect();
    let queries: Vec<_> = plan.query_params.iter().map(|q| plan.str(q.name)).collect();
    let rows: Vec<_> = plan
        .routes
        .iter()
        .map(|r| Declared {
            name: plan.str(r.name),
            pattern: plan.str(r.pattern),
            parent: r.parent.map(|p| p.0 as usize),
            tab: r.tab,
            notfound: r.notfound,
        })
        .collect();
    let enum_lists: Vec<Vec<&str>> = plan
        .route_params
        .iter()
        .map(|p| {
            let raw = plan.str(p.enum_values);
            if raw.is_empty() {
                Vec::new()
            } else {
                raw.split(',').collect()
            }
        })
        .collect();
    let typed_params: Vec<DeclaredParam<'_>> = plan
        .route_params
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let kind = match p.kind {
                exact_plan::RouteParamKind::Text => Kind::Text,
                exact_plan::RouteParamKind::SafeUint => Kind::SafeUint,
                exact_plan::RouteParamKind::SafeInt => Kind::SafeInt,
                exact_plan::RouteParamKind::Bool => Kind::Bool,
                exact_plan::RouteParamKind::Enum => Kind::Enum(enum_lists[i].as_slice()),
            };
            let raw_default = plan.str(p.default_value);
            DeclaredParam {
                route_index: p.route.0 as usize,
                name: plan.str(p.name),
                kind,
                required: p.required,
                identity: p.identity,
                default_value: (!raw_default.is_empty()).then_some(raw_default),
            }
        })
        .collect();
    let redirect_maps: Vec<Vec<(&str, &str)>> = plan
        .redirects
        .iter()
        .map(|rd| {
            plan.str(rd.param_map)
                .split(',')
                .filter(|s| !s.is_empty())
                .filter_map(|pair| pair.split_once('='))
                .collect()
        })
        .collect();
    let redirects: Vec<Redirect<'_>> = plan
        .redirects
        .iter()
        .enumerate()
        .filter_map(|(i, rd)| {
            let target = plan.routes.get(rd.to_route.0 as usize)?;
            Some(Redirect {
                from_pattern: plan.str(rd.from_pattern),
                to_route: plan.str(target.name),
                param_map: &redirect_maps[i],
                status: rd.status as u16,
            })
        })
        .collect();
    canonical_resolved(
        &rows,
        &params,
        &queries,
        &typed_params,
        &redirects,
        true,
        raw,
    )
}

#[derive(Clone, Debug)]
struct StoredRedirect {
    from_pattern: String,
    to_route: String,
    param_map: Vec<(String, String)>,
    status: u16,
}

#[derive(Clone, Debug)]
struct StoredTypedParam {
    route_index: usize,
    name: String,
    kind: exact_plan::RouteParamKind,
    enum_values: Vec<String>,
    required: bool,
    identity: bool,
    default_value: Option<String>,
}

pub struct Routes {
    pub table: Table,
    names: Vec<String>,
    queries: Vec<String>,
    typed_params: Vec<StoredTypedParam>,
    presentations: Vec<StackPresentation>,
    splits: Vec<SplitSpec>,
    window_policies: Vec<exact_route::loc::WindowPolicy>,
    detents: Vec<String>,
    identity_queries: Vec<String>,
    redirects: Vec<StoredRedirect>,
    refused: Option<String>,
    rooted: bool,
    /// The router value last read, one allocation, and what it read as. A turn reads its
    /// router once for the step, once for each admission, once for each `top` or `stack`
    /// a binding calls and once for the projection, and matches every visit each time.
    last: RefCell<Option<Read>>,
}
/// The selected tab's stack, and how many visits the tabs before it hold.
pub struct Selected<'a> {
    before: usize,
    stack: &'a [Value],
}
impl<'a> Selected<'a> {
    /// The visits over the one that `order` numbers among the visits of every tab, or none
    /// where it is not on this stack.
    pub fn over(&self, order: u32) -> Option<impl Iterator<Item = u64> + 'a> {
        let at = (order as usize).checked_sub(self.before)?;
        let over = self.stack.get(at + 1..)?;
        Some(
            over.iter()
                .filter_map(|visit| integer(fields(visit)?.first()?)),
        )
    }
}
/// A router value's reading and, once a caller has asked, its top visit's spelling.
struct Read {
    value: Value,
    router: Option<Router>,
    spelling: Option<Option<String>>,
}
/// One record allocation: what it holds cannot have changed.
fn same(a: &Value, b: &Value) -> bool {
    matches!((a, b), (Value::Record(a), Value::Record(b)) if exact_plan::Items::ptr_eq(a, b))
}
impl Routes {
    pub fn new(p: &Plan) -> Result<Self, String> {
        let table = Table {
            routes: p
                .routes
                .iter()
                .map(|r| exact_route::Route {
                    name: p.str(r.name).into(),
                    pattern: p.str(r.pattern).into(),
                    parent: r.parent.map(|id| id.0 as usize),
                    tab: r.tab,
                    notfound: r.notfound,
                    allowed_values: p.route_static_pages(r),
                })
                .collect(),
        };
        table.check().map_err(|e| e.message)?;
        let names = table.param_names().into_iter().map(str::to_owned).collect();
        let queries = p
            .query_params
            .iter()
            .map(|q| p.str(q.name).to_owned())
            .collect();
        let typed_params = p
            .route_params
            .iter()
            .map(|rp| {
                let raw_enum = p.str(rp.enum_values);
                let enum_values = if raw_enum.is_empty() {
                    Vec::new()
                } else {
                    raw_enum.split(',').map(str::to_owned).collect()
                };
                let raw_default = p.str(rp.default_value);
                StoredTypedParam {
                    route_index: rp.route.0 as usize,
                    name: p.str(rp.name).to_owned(),
                    kind: rp.kind,
                    enum_values,
                    required: rp.required,
                    identity: rp.identity,
                    default_value: (!raw_default.is_empty()).then(|| raw_default.to_owned()),
                }
            })
            .collect();
        let presentations = p
            .routes
            .iter()
            .map(|r| match r.presentation {
                RoutePresentation::Push => StackPresentation::Push,
                RoutePresentation::Sheet => StackPresentation::Sheet,
                RoutePresentation::FullScreen => StackPresentation::FullScreen,
                RoutePresentation::ModalOnCompact => StackPresentation::ModalOnCompact,
            })
            .collect();
        let splits: Vec<SplitSpec> = p
            .route_splits
            .iter()
            .map(|s| SplitSpec {
                route: s.route.0 as usize,
                width: s.width,
                min_width: s.min_width,
            })
            .collect();
        let mut window_policies =
            alloc::vec![exact_route::loc::WindowPolicy::Current; p.routes.len()];
        for w in &p.route_windows {
            if let Some(slot) = window_policies.get_mut(w.route.0 as usize) {
                *slot = exact_route::loc::WindowPolicy::from_u32(w.policy);
            }
        }
        let detents = p
            .routes
            .iter()
            .map(|r| p.str(r.detents).to_owned())
            .collect();
        let mut identity_queries = Vec::new();
        for rp in &p.route_params {
            if rp.is_query && rp.identity {
                let name = p.str(rp.name).to_owned();
                if !identity_queries.contains(&name) {
                    identity_queries.push(name);
                }
            }
        }
        let redirects = p
            .redirects
            .iter()
            .filter_map(|rd| {
                let target = p.routes.get(rd.to_route.0 as usize)?;
                let param_map = p
                    .str(rd.param_map)
                    .split(',')
                    .filter(|s| !s.is_empty())
                    .filter_map(|pair| {
                        let (dst, src) = pair.split_once('=')?;
                        Some((dst.to_owned(), src.to_owned()))
                    })
                    .collect();
                Some(StoredRedirect {
                    from_pattern: p.str(rd.from_pattern).to_owned(),
                    to_route: p.str(target.name).to_owned(),
                    param_map,
                    status: rd.status as u16,
                })
            })
            .collect();
        let routes = Self {
            table,
            names,
            queries,
            typed_params,
            presentations,
            splits,
            window_policies,
            detents,
            identity_queries,
            redirects,
            refused: None,
            rooted: false,
            last: RefCell::new(None),
        };
        routes.check_shape(p)?;
        Ok(routes)
    }

    /// Declared route stack presentations in `table.routes` order (`LLP 1209` D2/D3).
    pub fn presentations(&self) -> &[StackPresentation] {
        &self.presentations
    }

    /// Static adaptive split definitions declared on parent routes (`LLP 1212.000` D2).
    pub fn splits(&self) -> &[SplitSpec] {
        &self.splits
    }

    /// Per-route inbound window targeting policies aligned with `table.routes` (`LLP 1212.000` D3).
    pub fn window_policies(&self) -> &[exact_route::loc::WindowPolicy] {
        &self.window_policies
    }

    fn with_declared<T>(
        &self,
        f: impl FnOnce(
            &[exact_route::loc::Declared<'_>],
            &[&str],
            &[&str],
            &[exact_route::loc::DeclaredParam<'_>],
            &[exact_route::loc::Redirect<'_>],
        ) -> T,
    ) -> T {
        let rows: Vec<exact_route::loc::Declared<'_>> = self
            .table
            .routes
            .iter()
            .map(|r| exact_route::loc::Declared {
                name: &r.name,
                pattern: &r.pattern,
                parent: r.parent,
                tab: r.tab,
                notfound: r.notfound,
            })
            .collect();
        let param_refs: Vec<&str> = self.names.iter().map(String::as_str).collect();
        let query_refs: Vec<&str> = self.queries.iter().map(String::as_str).collect();
        let enum_slices: Vec<Vec<&str>> = self
            .typed_params
            .iter()
            .map(|tp| tp.enum_values.iter().map(String::as_str).collect())
            .collect();
        let typed_params: Vec<exact_route::loc::DeclaredParam<'_>> = self
            .typed_params
            .iter()
            .enumerate()
            .map(|(i, tp)| {
                let kind = match tp.kind {
                    exact_plan::RouteParamKind::Text => exact_route::loc::Kind::Text,
                    exact_plan::RouteParamKind::SafeUint => exact_route::loc::Kind::SafeUint,
                    exact_plan::RouteParamKind::SafeInt => exact_route::loc::Kind::SafeInt,
                    exact_plan::RouteParamKind::Bool => exact_route::loc::Kind::Bool,
                    exact_plan::RouteParamKind::Enum => {
                        exact_route::loc::Kind::Enum(enum_slices[i].as_slice())
                    }
                };
                exact_route::loc::DeclaredParam {
                    route_index: tp.route_index,
                    name: &tp.name,
                    kind,
                    required: tp.required,
                    identity: tp.identity,
                    default_value: tp.default_value.as_deref(),
                }
            })
            .collect();
        let param_maps: Vec<Vec<(&str, &str)>> = self
            .redirects
            .iter()
            .map(|rd| {
                rd.param_map
                    .iter()
                    .map(|(d, s)| (d.as_str(), s.as_str()))
                    .collect()
            })
            .collect();
        let redirects: Vec<exact_route::loc::Redirect<'_>> = self
            .redirects
            .iter()
            .enumerate()
            .map(|(i, rd)| exact_route::loc::Redirect {
                from_pattern: &rd.from_pattern,
                to_route: &rd.to_route,
                param_map: param_maps[i].as_slice(),
                status: rd.status,
            })
            .collect();
        f(&rows, &param_refs, &query_refs, &typed_params, &redirects)
    }

    /// Resolve static redirects and validate/canonicalize `raw` (`LLP 1212.000` D3 pre-commit check).
    pub fn canonical_url(&self, raw: &str) -> Result<String, String> {
        self.with_declared(|rows, params, queries, typed_params, redirects| {
            exact_route::loc::canonical_resolved(
                rows,
                params,
                queries,
                typed_params,
                redirects,
                true,
                Some(raw),
            )
            .map_err(|e| e.to_string())
        })
    }

    /// Compute canonical `targetContentIdentifier` for `raw` using the route's declared
    /// `window=` policy or an explicit `reuse_override` (`LLP 1212.000` D3).
    pub fn entity_key(
        &self,
        raw: &str,
        reuse_override: Option<bool>,
        webpage_origin: Option<&str>,
    ) -> Result<Option<String>, String> {
        self.with_declared(|rows, params, queries, typed_params, redirects| {
            let res = match reuse_override {
                Some(true) => exact_route::loc::canonical_entity_key_for_policy(
                    rows,
                    params,
                    queries,
                    typed_params,
                    redirects,
                    exact_route::loc::WindowPolicy::Reuse,
                    webpage_origin,
                    raw,
                ),
                Some(false) => Ok(None),
                None => exact_route::loc::canonical_entity_key(
                    rows,
                    params,
                    queries,
                    typed_params,
                    redirects,
                    &self.window_policies,
                    webpage_origin,
                    raw,
                ),
            };
            res.map_err(|e| e.to_string())
        })
    }

    /// Declared static sheet detents string for route index `route_idx` (`LLP 1209` D3).
    pub fn detents(&self, route_idx: usize) -> &str {
        self.detents.get(route_idx).map_or("", String::as_str)
    }

    /// Query parameter names declared as entity-identity keys for `replace_entity` (`LLP 1209` D1/D2).
    pub fn identity_queries(&self) -> &[String] {
        &self.identity_queries
    }

    /// Resolve single-hop static redirects through `exact_location::RedirectTable`
    /// (decoding, `.`/`..` refusal, escaping, and typed canonicalization; LLP 1212 D1).
    pub fn resolve_redirect(&self, raw: &str) -> String {
        if self.redirects.is_empty() {
            return raw.to_owned();
        }
        // Check literal redirects reclaiming a retired slug from a closed-domain
        // `pages="@static"` route first (`LLP 1235` D2), since `exact_location::RedirectTable`
        // treats parameterized patterns as open.
        let canon = exact_route::canonical(raw);
        let (path, query) = canon
            .split_once('?')
            .map_or((canon.as_str(), ""), |(p, q)| (p, q));
        for rd in &self.redirects {
            if !rd.from_pattern.contains(':') && exact_route::canonical(&rd.from_pattern) == path {
                if let Some(target) = self
                    .table
                    .routes
                    .iter()
                    .find(|r| !r.notfound && r.name == rd.to_route)
                {
                    let mut dest = exact_route::canonical(&target.pattern);
                    if !query.is_empty() {
                        dest.push('?');
                        dest.push_str(query);
                    }
                    return dest;
                }
            }
        }
        let rows: Vec<exact_route::loc::Declared<'_>> = self
            .table
            .routes
            .iter()
            .map(|r| exact_route::loc::Declared {
                name: &r.name,
                pattern: &r.pattern,
                parent: r.parent,
                tab: r.tab,
                notfound: r.notfound,
            })
            .collect();
        let param_refs: Vec<&str> = self.names.iter().map(String::as_str).collect();
        let query_refs: Vec<&str> = self.queries.iter().map(String::as_str).collect();
        let enum_slices: Vec<Vec<&str>> = self
            .typed_params
            .iter()
            .map(|tp| tp.enum_values.iter().map(String::as_str).collect())
            .collect();
        let typed_params: Vec<exact_route::loc::DeclaredParam<'_>> = self
            .typed_params
            .iter()
            .enumerate()
            .map(|(i, tp)| {
                let kind = match tp.kind {
                    exact_plan::RouteParamKind::Text => exact_route::loc::Kind::Text,
                    exact_plan::RouteParamKind::SafeUint => exact_route::loc::Kind::SafeUint,
                    exact_plan::RouteParamKind::SafeInt => exact_route::loc::Kind::SafeInt,
                    exact_plan::RouteParamKind::Bool => exact_route::loc::Kind::Bool,
                    exact_plan::RouteParamKind::Enum => {
                        exact_route::loc::Kind::Enum(enum_slices[i].as_slice())
                    }
                };
                exact_route::loc::DeclaredParam {
                    route_index: tp.route_index,
                    name: &tp.name,
                    kind,
                    required: tp.required,
                    identity: tp.identity,
                    default_value: tp.default_value.as_deref(),
                }
            })
            .collect();
        let param_maps: Vec<Vec<(&str, &str)>> = self
            .redirects
            .iter()
            .map(|rd| {
                rd.param_map
                    .iter()
                    .map(|(d, s)| (d.as_str(), s.as_str()))
                    .collect()
            })
            .collect();
        let redirects: Vec<exact_route::loc::Redirect<'_>> = self
            .redirects
            .iter()
            .enumerate()
            .map(|(i, rd)| exact_route::loc::Redirect {
                from_pattern: &rd.from_pattern,
                to_route: &rd.to_route,
                param_map: &param_maps[i],
                status: rd.status,
            })
            .collect();
        exact_route::loc::canonical_resolved(
            &rows,
            &param_refs,
            &query_refs,
            &typed_params,
            &redirects,
            true,
            Some(raw),
        )
        .unwrap_or_else(|_| raw.to_owned())
    }
    fn check_shape(&self, p: &Plan) -> Result<(), String> {
        use exact_plan::{TypeKind, TypesId};
        let check = || -> Option<()> {
            let fields = |id, name: &str, keys: &[&str]| -> Option<Vec<TypesId>> {
                let row = p.type_(id);
                if row.kind != TypeKind::Record
                    || p.str(row.name) != name
                    || row.fields.len as usize != keys.len()
                {
                    return None;
                }
                row.fields
                    .iter()
                    .zip(keys)
                    .map(|(id, key)| {
                        let f = p.field(id);
                        (p.str(f.name) == *key).then_some(f.ty)
                    })
                    .collect()
            };
            let element = |id| {
                let row = p.type_(id);
                (row.kind == TypeKind::List).then_some(row.elem).flatten()
            };
            let router = fields(p.slot(p.router?).ty, "Router", &["tab", "tabs", "next"])?;
            let tab = fields(element(router[1])?, "Tab", &["name", "stack"])?;
            let e = fields(
                element(tab[1])?,
                "Entry",
                &["id", "name", "url", "tab", "params", "fragment"],
            )?;
            let keys: Vec<_> = self.names.iter().map(String::as_str).collect();
            let params = fields(e[4], "Params", &keys)?;
            let strings = [router[0], tab[0], e[1], e[2], e[3], e[5]];
            (p.type_(router[2]).kind == TypeKind::Number
                && p.type_(e[0]).kind == TypeKind::Number
                && strings
                    .iter()
                    .chain(&params)
                    .all(|id| p.type_(*id).kind == TypeKind::String))
            .then_some(())
        };
        check().ok_or_else(|| {
            "router slot requires the declared Router, Tab, Entry and Params shapes".into()
        })
    }
    /// A refused location boots `/` and is journaled, as the runner does.
    pub fn from_launch(p: &Plan, location: &str) -> Result<(Self, Value), String> {
        let mut routes = Self::new(p)?;
        let initial = routes.launch(location).or_else(|message| {
            routes.refused = Some(format!("router launch refused: {message}"));
            routes.launch("/")
        })?;
        Ok((routes, initial))
    }
    /// Boot a secondary window rooted solely at `location`, without ancestor or sibling
    /// tab history (`LLP 1212.000` D3, `LLP 1212.003` D1).
    pub fn from_launch_rooted(p: &Plan, location: &str) -> Result<(Self, Value), String> {
        let mut routes = Self::new(p)?;
        routes.rooted = true;
        let initial = routes.launch_rooted(location).or_else(|message| {
            routes.refused = Some(format!("router launch refused: {message}"));
            routes.launch_rooted("/")
        })?;
        Ok((routes, initial))
    }
    pub fn launch_refusal(&self) -> Option<&str> {
        self.refused.as_deref()
    }
    pub fn launch(&self, location: &str) -> Result<Value, String> {
        let resolved = self.resolve_redirect(location);
        let (router, refusal) = Router::launch(&self.table, &resolved);
        match refusal {
            None => Ok(self.value(&router)),
            Some(e) => Err(e.message),
        }
    }
    pub fn launch_rooted(&self, location: &str) -> Result<Value, String> {
        let resolved = self.resolve_redirect(location);
        let (router, refusal) = Router::launch_rooted(&self.table, &resolved);
        match refusal {
            None => Ok(self.value(&router)),
            Some(e) => Err(e.message),
        }
    }
    pub fn value(&self, r: &Router) -> Value {
        Value::record(vec![
            Value::str(&r.tab),
            Value::list(
                r.tabs
                    .iter()
                    .map(|t| {
                        Value::record(vec![
                            Value::str(&t.name),
                            Value::list(t.stack.iter().map(|e| self.entry_value(e)).collect()),
                        ])
                    })
                    .collect(),
            ),
            Value::Number(r.next as f64),
        ])
    }
    pub fn entry_value(&self, e: &Entry) -> Value {
        let params = self
            .names
            .iter()
            .map(|n| Value::str(e.params.get(n).map_or("", String::as_str)))
            .collect();
        Value::record(vec![
            Value::Number(e.id as f64),
            Value::str(&e.name),
            Value::str(&e.url),
            Value::str(&e.tab),
            Value::record(params),
            Value::str(&e.fragment),
        ])
    }
    pub fn entry(&self, value: &Value) -> Option<Entry> {
        let [id, name, url, tab, params, fragment] = fields(value)? else {
            return None;
        };
        let values = fields(params)?;
        if values.len() != self.names.len() {
            return None;
        }
        Some(Entry {
            id: integer(id)?,
            name: name.as_str()?.into(),
            url: url.as_str()?.into(),
            tab: tab.as_str()?.into(),
            params: self
                .names
                .iter()
                .zip(values)
                .map(|(n, v)| Some((n.clone(), v.as_str()?.into())))
                .collect::<Option<_>>()?,
            fragment: fragment.as_str()?.into(),
        })
    }
    pub fn router(&self, value: &Value) -> Option<Router> {
        if let Some(read) = self
            .last
            .borrow()
            .as_ref()
            .filter(|r| same(&r.value, value))
        {
            return read.router.clone();
        }
        let router = self.read(value);
        if matches!(value, Value::Record(_)) {
            *self.last.borrow_mut() = Some(Read {
                value: value.clone(),
                router: router.clone(),
                spelling: None,
            });
        }
        router
    }
    /// A router value's selected tab, read where the value holds it: none where the tab is
    /// not a declared one. `read` is told each declaration read.
    pub fn selected<'a>(&self, value: &'a Value, read: impl Fn()) -> Option<Selected<'a>> {
        let [tab, Value::List(tabs), _] = fields(value)? else {
            return None;
        };
        let tab = tab.as_str()?;
        let declared = |route: &exact_route::Route| {
            read();
            route.tab && route.name == tab
        };
        self.table.routes.iter().any(declared).then_some(())?;
        let mut before = 0;
        for held in tabs.iter() {
            let [name, Value::List(stack)] = fields(held)? else {
                return None;
            };
            if name.as_str()? == tab {
                return Some(Selected { before, stack });
            }
            before += stack.len();
        }
        None
    }
    /// The spelling `spell` gives a router value's reading, `None` for a value that reads
    /// as no router. `spell` is a function of the router alone, so the value last read
    /// keeps what it gave.
    pub fn spelled(
        &self,
        value: &Value,
        spell: impl FnOnce(&Router) -> Option<String>,
    ) -> Option<Option<String>> {
        let router = self.router(value)?;
        let held = |r: &&Read| same(&r.value, value);
        if let Some(spelling) = self.last.borrow().as_ref().filter(held) {
            if let Some(spelling) = &spelling.spelling {
                return Some(spelling.clone());
            }
        }
        let spelling = spell(&router);
        if let Some(read) = self
            .last
            .borrow_mut()
            .as_mut()
            .filter(|r| same(&r.value, value))
        {
            read.spelling = Some(spelling.clone());
        }
        Some(spelling)
    }
    fn read(&self, value: &Value) -> Option<Router> {
        let [tab, Value::List(tabs), next] = fields(value)? else {
            return None;
        };
        let next = integer(next)?;
        let mut names = BTreeSet::new();
        let mut ids = BTreeSet::new();
        let tabs = tabs
            .iter()
            .map(|value| {
                let [name, Value::List(entries)] = fields(value)? else {
                    return None;
                };
                let name = name.as_str()?;
                if !names.insert(name) {
                    return None;
                }
                let stack: Vec<_> = entries
                    .iter()
                    .map(|v| {
                        let e = self.entry(v)?;
                        let m = self.table.matches(&e.url)?;
                        (e.tab == name
                            && e.id < next
                            && ids.len() < 1 << 31
                            && ids.insert(e.id)
                            && exact_route::canonical(&e.url) == e.url
                            && m.name == e.name
                            && m.params == e.params)
                            .then_some(e)
                    })
                    .collect::<Option<_>>()?;
                stack
                    .first()
                    .is_some_and(|e| e.name == name || self.rooted)
                    .then(|| Tab {
                        name: name.into(),
                        stack,
                    })
            })
            .collect::<Option<_>>()?;
        let r = Router {
            tab: tab.as_str()?.into(),
            tabs,
            next,
        };
        exact_route::top(&r).is_some().then_some(r)
    }
}
fn fields(value: &Value) -> Option<&[Value]> {
    if let Value::Record(v) = value {
        Some(v)
    } else {
        None
    }
}
fn integer(value: &Value) -> Option<u64> {
    let n = value.as_number()?;
    ((0.0..=9_007_199_254_740_991.).contains(&n) && (n as u64) as f64 == n).then_some(n as u64)
}
