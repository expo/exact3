//! Canonical window-targeting entity keys (`targetContentIdentifier`, LLP 1212.000 D3).
//!
//! Derives window deduplication keys once in `location/` using the same path + `identity`
//! query-parameter equivalence relation as `route::replace_entity` (`LLP 1212` D1).
use crate::declared::{with_table_typed, Declared, DeclaredParam};
use crate::{Destination, Location, Redirect, RedirectTable, Refusal};
use alloc::{collections::BTreeMap, format, string::String, vec::Vec};

/// Inbound deep-link / Handoff / `openWindow` window targeting policy (`LLP 1212.000` D3).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WindowPolicy {
    /// Navigate the active window; explicit `openWindow(...)` spawns a new window.
    #[default]
    Current,
    /// Deduplicate by canonical entity identity (path params + `identity` query params).
    Reuse,
    /// Deduplicate singleton utility windows by route name (`exact:route:<name>`).
    Single,
    /// Always spawn a fresh rooted window.
    New,
}

impl WindowPolicy {
    pub const fn from_u32(value: u32) -> Self {
        match value {
            1 => Self::Reuse,
            2 => Self::Single,
            3 => Self::New,
            _ => Self::Current,
        }
    }

    pub const fn as_u32(self) -> u32 {
        match self {
            Self::Current => 0,
            Self::Reuse => 1,
            Self::Single => 2,
            Self::New => 3,
        }
    }
}

/// Resolve static redirects and compute the canonical `targetContentIdentifier` for `raw`
/// using the matched route's declared [`WindowPolicy`] (or `policy_override` when supplied).
#[allow(clippy::too_many_arguments)]
pub fn canonical_entity_key(
    rows: &[Declared<'_>],
    params: &[&str],
    queries: &[&str],
    typed_params: &[DeclaredParam<'_>],
    redirects: &[Redirect<'_>],
    policies: &[WindowPolicy],
    webpage_origin: Option<&str>,
    raw: &str,
) -> Result<Option<String>, Refusal> {
    canonical_entity_key_inner(
        rows,
        params,
        queries,
        typed_params,
        redirects,
        policies,
        None,
        webpage_origin,
        raw,
    )
}

/// Same as [`canonical_entity_key`], overriding the target route's default policy (e.g.
/// `openWindow(path(...), reuse=true)` or `reuse=false`).
#[allow(clippy::too_many_arguments)]
pub fn canonical_entity_key_for_policy(
    rows: &[Declared<'_>],
    params: &[&str],
    queries: &[&str],
    typed_params: &[DeclaredParam<'_>],
    redirects: &[Redirect<'_>],
    policy_override: WindowPolicy,
    webpage_origin: Option<&str>,
    raw: &str,
) -> Result<Option<String>, Refusal> {
    canonical_entity_key_inner(
        rows,
        params,
        queries,
        typed_params,
        redirects,
        &[],
        Some(policy_override),
        webpage_origin,
        raw,
    )
}

#[allow(clippy::too_many_arguments)]
fn canonical_entity_key_inner(
    rows: &[Declared<'_>],
    params: &[&str],
    queries: &[&str],
    typed_params: &[DeclaredParam<'_>],
    redirects: &[Redirect<'_>],
    policies: &[WindowPolicy],
    policy_override: Option<WindowPolicy>,
    webpage_origin: Option<&str>,
    raw: &str,
) -> Result<Option<String>, Refusal> {
    with_table_typed(rows, params, queries, typed_params, |table, _, _| {
        let redirect_table = if redirects.is_empty() {
            None
        } else {
            Some(RedirectTable::new(table, redirects)?)
        };
        let base = raw.split('#').next().unwrap_or(raw);
        let opened = if let Some(rt) = &redirect_table {
            match rt.resolve(base) {
                Ok(resolved) => resolved.location,
                Err(error) if error.reason == crate::Reason::UnknownRoute => table.open(base)?,
                Err(error) => return Err(error),
            }
        } else {
            table.open(base)?
        };
        let route_idx = rows
            .iter()
            .position(|r| !r.notfound && r.name == opened.destination.route)
            .ok_or_else(|| {
                crate::model::refuse(
                    crate::Reason::UnknownRoute,
                    &opened.destination.route,
                    "no route matches this location",
                )
            })?;
        let policy = policy_override.unwrap_or_else(|| {
            policies
                .get(route_idx)
                .copied()
                .unwrap_or(WindowPolicy::Current)
        });
        match policy {
            WindowPolicy::Current | WindowPolicy::New => Ok(None),
            WindowPolicy::Single => Ok(Some(format!("exact:route:{}", rows[route_idx].name))),
            WindowPolicy::Reuse => {
                let pattern = rows[route_idx].pattern;
                let path_names: Vec<&str> = pattern
                    .split('/')
                    .filter_map(|seg| seg.strip_prefix(':'))
                    .collect();
                let mut kept = BTreeMap::new();
                for (name, val) in &opened.destination.params {
                    if path_names.contains(&name.as_str()) {
                        kept.insert(name.clone(), val.clone());
                        continue;
                    }
                    let decl = typed_params
                        .iter()
                        .find(|p| p.route_index == route_idx && p.name == name);
                    if let Some(d) = decl {
                        if d.identity {
                            let is_default =
                                d.default_value.is_some_and(|def| def == val.spelling());
                            if !is_default {
                                kept.insert(name.clone(), val.clone());
                            }
                        }
                    }
                }
                let stripped = Location {
                    destination: Destination {
                        route: opened.destination.route.clone(),
                        params: kept,
                    },
                    context: None,
                    outlets: BTreeMap::new(),
                    fragment: None,
                };
                let spelled = table.url(&stripped)?;
                let key = match webpage_origin
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| s.trim_end_matches('/'))
                {
                    Some(origin) => format!("{origin}{spelled}"),
                    None => format!("exact:entity:{}:{spelled}", rows[route_idx].name),
                };
                Ok(Some(key))
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Kind;

    fn sample_rows() -> [Declared<'static>; 4] {
        [
            Declared {
                name: "home",
                pattern: "/",
                parent: None,
                tab: true,
                notfound: false,
                pages: None,
            },
            Declared {
                name: "note",
                pattern: "/notes/:id",
                parent: Some(0),
                tab: false,
                notfound: false,
                pages: None,
            },
            Declared {
                name: "settings",
                pattern: "/settings",
                parent: None,
                tab: true,
                notfound: false,
                pages: None,
            },
            Declared {
                name: "compose",
                pattern: "/notes/new",
                parent: Some(0),
                tab: false,
                notfound: false,
                pages: None,
            },
        ]
    }

    #[test]
    fn canonical_entity_key_strips_non_identity_defaults_context_fragment_and_resolves_redirects() {
        let rows = sample_rows();
        let typed = [
            DeclaredParam {
                route_index: 1,
                name: "id",
                kind: Kind::SafeUint,
                required: true,
                identity: true,
                default_value: None,
            },
            DeclaredParam {
                route_index: 1,
                name: "view",
                kind: Kind::Text,
                required: false,
                identity: true,
                default_value: Some("overview"),
            },
            DeclaredParam {
                route_index: 1,
                name: "edit",
                kind: Kind::Bool,
                required: false,
                identity: false,
                default_value: Some("false"),
            },
            DeclaredParam {
                route_index: 2,
                name: "section",
                kind: Kind::Text,
                required: false,
                identity: true,
                default_value: None,
            },
        ];
        let redirects = [Redirect {
            from_pattern: "/n/:id",
            to_route: "note",
            param_map: &[("id", "id")],
            status: 308,
        }];
        let policies = [
            WindowPolicy::Current,
            WindowPolicy::Reuse,
            WindowPolicy::Single,
            WindowPolicy::New,
        ];
        let k1 = canonical_entity_key(
            &rows,
            &["id", "section"],
            &[],
            &typed,
            &redirects,
            &policies,
            None,
            "/notes/42?edit=true&view=overview&_context=%2Fsettings#sec2",
        )
        .unwrap();
        let k2 = canonical_entity_key(
            &rows,
            &["id", "section"],
            &[],
            &typed,
            &redirects,
            &policies,
            None,
            "/n/42?edit=false",
        )
        .unwrap();
        assert_eq!(k1.as_deref(), Some("exact:entity:note:/notes/42"));
        assert_eq!(k1, k2);

        // Non-default identity query param distinguishes entity identity.
        let k3 = canonical_entity_key(
            &rows,
            &["id", "section"],
            &[],
            &typed,
            &redirects,
            &policies,
            Some("https://notes.example/"),
            "/notes/42?view=history&edit=true#top",
        )
        .unwrap();
        assert_eq!(
            k3.as_deref(),
            Some("https://notes.example/notes/42?view=history")
        );

        // Singleton policy ignores entity params; Current and New return None.
        let ks1 = canonical_entity_key(
            &rows,
            &["id"],
            &[],
            &typed,
            &redirects,
            &policies,
            None,
            "/settings?section=account",
        )
        .unwrap();
        let ks2 = canonical_entity_key(
            &rows,
            &["id"],
            &[],
            &typed,
            &redirects,
            &policies,
            None,
            "/settings?section=billing",
        )
        .unwrap();
        assert_eq!(ks1.as_deref(), Some("exact:route:settings"));
        assert_eq!(ks1, ks2);
        assert_eq!(
            canonical_entity_key(
                &rows,
                &["id", "section"],
                &[],
                &typed,
                &redirects,
                &policies,
                None,
                "/notes/new",
            )
            .unwrap(),
            None
        );

        // W1 seeded check: mutating a non-identity query param MUST NOT alter the entity key.
        let a = canonical_entity_key(
            &rows,
            &["id", "section"],
            &[],
            &typed,
            &redirects,
            &policies,
            None,
            "/notes/42?edit=true",
        )
        .unwrap();
        let b = canonical_entity_key(
            &rows,
            &["id", "section"],
            &[],
            &typed,
            &redirects,
            &policies,
            None,
            "/notes/42?edit=false",
        )
        .unwrap();
        assert_eq!(a, b);
    }
}
