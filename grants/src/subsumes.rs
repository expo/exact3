//! Monotone grant subsumption lattice (`Ibex design record 0013` §3.5).
//!
//! `grant_set_subsumes(wider, narrower)` answers whether every operation admitted by
//! `narrower` is also admitted by `wider`, without false positives (sound ceiling
//! check) and decomposing finite method / operation / scheme disjunctions cleanly.

use crate::{is_local_network, FetchTarget, Grant, GrantSet, HttpMethod, Origin};

pub(crate) fn host_has_empty_label(host: &str) -> bool {
    let trimmed = host.strip_suffix('.').unwrap_or(host);
    trimmed.is_empty() || trimmed.split('.').any(str::is_empty)
}

/// True when `host` is a strict subdomain of `suffix` (at least one label before `.suffix`).
pub(crate) fn host_strictly_under(host: &str, suffix: &str) -> bool {
    if host_has_empty_label(host) || host_has_empty_label(suffix) {
        return false;
    }
    host.strip_suffix(suffix)
        .is_some_and(|head| head.len() > 1 && head.ends_with('.'))
}

fn is_local_domain_suffix(host: &str) -> bool {
    if host_has_empty_label(host) {
        return false;
    }
    let trimmed = host.strip_suffix('.').unwrap_or(host);
    trimmed == "local" || trimmed.ends_with(".local")
}

/// True when every origin admitted by `narrower` is admitted by `wider` for HTTP fetch.
pub fn fetch_target_subsumes(wider: &FetchTarget, narrower: &FetchTarget) -> bool {
    match (wider, narrower) {
        (FetchTarget::Origin(w), FetchTarget::Origin(n)) => w == n,
        (FetchTarget::Subdomains(w), FetchTarget::Origin(n)) => {
            n.scheme == w.scheme && n.port == w.port && host_strictly_under(&n.host, &w.host)
        }
        (FetchTarget::Subdomains(w), FetchTarget::Subdomains(n)) => {
            n.scheme == w.scheme
                && n.port == w.port
                && (n.host == w.host || host_strictly_under(&n.host, &w.host))
        }
        (FetchTarget::Scheme(ws), FetchTarget::Origin(n)) => n.scheme == *ws,
        (FetchTarget::Scheme(ws), FetchTarget::Subdomains(n)) => n.scheme == *ws,
        (FetchTarget::Scheme(ws), FetchTarget::Scheme(ns)) => ws == ns,
        // `LocalNetwork` spans both `http` and `https`; a single scheme cannot cover it alone.
        (FetchTarget::Scheme(_), FetchTarget::LocalNetwork { .. }) => false,
        (FetchTarget::LocalNetwork { loopback: w }, FetchTarget::Origin(n)) => {
            matches!(n.scheme.as_str(), "http" | "https") && is_local_network(&n.host, *w)
        }
        (FetchTarget::LocalNetwork { .. }, FetchTarget::Subdomains(n)) => {
            matches!(n.scheme.as_str(), "http" | "https") && is_local_domain_suffix(&n.host)
        }
        (FetchTarget::LocalNetwork { loopback: w }, FetchTarget::LocalNetwork { loopback: n }) => {
            *w || !*n
        }
        _ => false,
    }
}

fn ws_target_of(grant: &Grant) -> Option<FetchTarget> {
    match grant {
        Grant::WebSocket(o) => Some(FetchTarget::Origin(o.clone())),
        Grant::WebSocketSubdomains(o) => Some(FetchTarget::Subdomains(o.clone())),
        Grant::WebSocketScheme(s) => Some(FetchTarget::Scheme(s.clone())),
        Grant::WebSocketLocalNetwork { loopback } => Some(FetchTarget::LocalNetwork {
            loopback: *loopback,
        }),
        _ => None,
    }
}

fn ws_target_subsumes(wider: &FetchTarget, narrower: &FetchTarget) -> bool {
    match (wider, narrower) {
        (FetchTarget::Origin(w), FetchTarget::Origin(n)) => w == n,
        (FetchTarget::Subdomains(w), FetchTarget::Origin(n)) => {
            n.scheme == w.scheme && n.port == w.port && host_strictly_under(&n.host, &w.host)
        }
        (FetchTarget::Subdomains(w), FetchTarget::Subdomains(n)) => {
            n.scheme == w.scheme
                && n.port == w.port
                && (n.host == w.host || host_strictly_under(&n.host, &w.host))
        }
        (FetchTarget::Scheme(ws), FetchTarget::Origin(n)) => n.scheme == *ws,
        (FetchTarget::Scheme(ws), FetchTarget::Subdomains(n)) => n.scheme == *ws,
        (FetchTarget::Scheme(ws), FetchTarget::Scheme(ns)) => ws == ns,
        (FetchTarget::Scheme(_), FetchTarget::LocalNetwork { .. }) => false,
        (FetchTarget::LocalNetwork { loopback: w }, FetchTarget::Origin(n)) => {
            matches!(n.scheme.as_str(), "ws" | "wss") && is_local_network(&n.host, *w)
        }
        (FetchTarget::LocalNetwork { .. }, FetchTarget::Subdomains(n)) => {
            matches!(n.scheme.as_str(), "ws" | "wss") && is_local_domain_suffix(&n.host)
        }
        (FetchTarget::LocalNetwork { loopback: w }, FetchTarget::LocalNetwork { loopback: n }) => {
            *w || !*n
        }
        _ => false,
    }
}

fn fetch_parts(
    grant: &Grant,
) -> Option<(FetchTarget, Option<&std::collections::BTreeSet<HttpMethod>>)> {
    match grant {
        Grant::Fetch(o) => Some((FetchTarget::Origin(o.clone()), None)),
        Grant::FetchSubdomains(o) => Some((FetchTarget::Subdomains(o.clone()), None)),
        Grant::FetchScheme(s) => Some((FetchTarget::Scheme(s.clone()), None)),
        Grant::FetchLocalNetwork { loopback } => Some((
            FetchTarget::LocalNetwork {
                loopback: *loopback,
            },
            None,
        )),
        Grant::FetchMethods { target, methods } => Some((target.clone(), Some(methods))),
        _ => None,
    }
}

fn grant_covers_fetch_method(wider: &Grant, target: &FetchTarget, method: HttpMethod) -> bool {
    let Some((wt, wm)) = fetch_parts(wider) else {
        return false;
    };
    if !fetch_target_subsumes(&wt, target) {
        return false;
    }
    match wm {
        None => true,
        Some(set) => set.contains(&method),
    }
}

fn set_covers_fetch_method(wider: &GrantSet, target: &FetchTarget, method: HttpMethod) -> bool {
    if wider
        .iter()
        .any(|g| grant_covers_fetch_method(g, target, method))
    {
        return true;
    }
    // `LocalNetwork` spans `http` and `https`; two scheme grants covering both schemes for `method`
    // subsume `LocalNetwork` for `method`.
    if matches!(target, FetchTarget::LocalNetwork { .. }) {
        let http = FetchTarget::Scheme("http".into());
        let https = FetchTarget::Scheme("https".into());
        let covers_http = wider
            .iter()
            .any(|g| grant_covers_fetch_method(g, &http, method));
        let covers_https = wider
            .iter()
            .any(|g| grant_covers_fetch_method(g, &https, method));
        return covers_http && covers_https;
    }
    false
}

/// True when single grant `wider` admits every operation admitted by single grant `narrower`.
pub fn grant_subsumes(wider: &Grant, narrower: &Grant) -> bool {
    if let (Some((wt, wm)), Some((nt, nm))) = (fetch_parts(wider), fetch_parts(narrower)) {
        if !fetch_target_subsumes(&wt, &nt) {
            return false;
        }
        return match (wm, nm) {
            (None, _) => true,
            (Some(w_methods), Some(n_methods)) => n_methods.is_subset(w_methods),
            // `Grant::FetchMethods` fails closed for methodless `Operation::Fetch`,
            // so even all 7 HTTP methods never subsume unconstrained `Grant::Fetch*`.
            (Some(_), None) => false,
        };
    }
    if let (Some(wt), Some(nt)) = (ws_target_of(wider), ws_target_of(narrower)) {
        return ws_target_subsumes(&wt, &nt);
    }
    match (wider, narrower) {
        (Grant::FsRead(w), Grant::FsRead(n))
        | (Grant::FsWrite(w), Grant::FsWrite(n))
        | (Grant::SqliteOpen(w), Grant::SqliteOpen(n)) => {
            n.components().starts_with(w.components())
        }
        (Grant::EnvRead(w), Grant::EnvRead(n))
        | (Grant::SecretKeep(w), Grant::SecretKeep(n))
        | (Grant::StorageKv(w), Grant::StorageKv(n)) => w == n,
        (
            Grant::NativeModule {
                module: wm,
                ops: wo,
            },
            Grant::NativeModule {
                module: nm,
                ops: no,
            },
        ) => {
            if wm != nm {
                return false;
            }
            match (wo, no) {
                (None, _) => true,
                (Some(w_ops), Some(n_ops)) => n_ops.is_subset(w_ops),
                (Some(_), None) => false,
            }
        }
        _ => false,
    }
}

/// True when every grant in `narrower` is semantically covered by `wider`.
pub fn grant_set_subsumes(wider: &GrantSet, narrower: &GrantSet) -> bool {
    narrower.iter().all(|n| set_subsumes_grant(wider, n))
}

/// True when `wider` as a set semantically covers single grant `narrower`.
pub fn set_subsumes_grant(wider: &GrantSet, narrower: &Grant) -> bool {
    if wider.iter().any(|w| grant_subsumes(w, narrower)) {
        return true;
    }
    // Decompose finite disjunctions cleanly:
    if let Some((nt, nm)) = fetch_parts(narrower) {
        return match nm {
            Some(methods) => methods
                .iter()
                .all(|&m| set_covers_fetch_method(wider, &nt, m)),
            // Unconstrained `Grant::Fetch*` admits methodless `Operation::Fetch`, which
            // method-restricted grants refuse; only unconstrained `Grant::Fetch*` (or a
            // scheme pair covering `LocalNetwork`) can subsume it.
            None => {
                matches!(nt, FetchTarget::LocalNetwork { .. }) && {
                    let covers_http = wider
                        .iter()
                        .any(|g| matches!(g, Grant::FetchScheme(s) if s == "http"));
                    let covers_https = wider
                        .iter()
                        .any(|g| matches!(g, Grant::FetchScheme(s) if s == "https"));
                    covers_http && covers_https
                }
            }
        };
    }
    if matches!(narrower, Grant::WebSocketLocalNetwork { .. }) {
        let covers_ws = wider
            .iter()
            .any(|g| matches!(g, Grant::WebSocketScheme(s) if s == "ws"));
        let covers_wss = wider
            .iter()
            .any(|g| matches!(g, Grant::WebSocketScheme(s) if s == "wss"));
        return covers_ws && covers_wss;
    }
    if let Grant::NativeModule {
        module,
        ops: Some(n_ops),
    } = narrower
    {
        return n_ops.iter().all(|op| {
            wider.iter().any(|g| match g {
                Grant::NativeModule { module: wm, ops } if wm == module => {
                    ops.as_ref().is_none_or(|w_ops| w_ops.contains(op))
                }
                _ => false,
            })
        });
    }
    false
}

/// Normalize a host-origin pair check for tests and external callers.
pub fn origin_covered_by_subdomains(origin: &Origin, suffix: &Origin) -> bool {
    origin.scheme == suffix.scheme
        && origin.port == suffix.port
        && host_strictly_under(&origin.host, &suffix.host)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PathPrefix;
    use std::collections::BTreeSet;

    fn o(scheme: &str, host: &str, port: u16) -> Origin {
        Origin::new(scheme, host, port)
    }

    fn methods(ms: &[HttpMethod]) -> BTreeSet<HttpMethod> {
        ms.iter().copied().collect()
    }

    #[test]
    fn fetch_origin_subdomain_scheme_and_method_lattice() {
        let app = GrantSet::none()
            .with(Grant::FetchMethods {
                target: FetchTarget::Subdomains(o("https", "example.com", 443)),
                methods: methods(&[HttpMethod::Get, HttpMethod::Post]),
            })
            .with(Grant::FetchLocalNetwork { loopback: true });

        // Narrower host + narrower methods -> subsumed.
        let pkg_ok = GrantSet::none().with(Grant::FetchMethods {
            target: FetchTarget::Origin(o("https", "api.example.com", 443)),
            methods: methods(&[HttpMethod::Get]),
        });
        assert!(app.subsumes(&pkg_ok));

        // Deeper subdomain chain -> subsumed.
        let pkg_sub = GrantSet::none().with(Grant::FetchMethods {
            target: FetchTarget::Subdomains(o("https", "v2.example.com", 443)),
            methods: methods(&[HttpMethod::Post]),
        });
        assert!(app.subsumes(&pkg_sub));

        // LocalNetwork(loopback=true) subsumes loopback=false and RFC1918 origin.
        let pkg_lan = GrantSet::none()
            .with(Grant::FetchLocalNetwork { loopback: false })
            .with(Grant::Fetch(o("http", "192.168.1.5", 8080)));
        assert!(app.subsumes(&pkg_lan));

        // Seeded refusal: wider method (DELETE) rejected.
        let seeded_wide_method = GrantSet::none().with(Grant::FetchMethods {
            target: FetchTarget::Origin(o("https", "api.example.com", 443)),
            methods: methods(&[HttpMethod::Get, HttpMethod::Delete]),
        });
        assert!(!app.subsumes(&seeded_wide_method));

        // Seeded refusal: unconstrained Fetch rejected when app only granted GET/POST.
        let seeded_unconstrained =
            GrantSet::none().with(Grant::Fetch(o("https", "api.example.com", 443)));
        assert!(!app.subsumes(&seeded_unconstrained));

        // Seeded refusal: bare suffix `example.com` is NOT strictly under `*.example.com`.
        let seeded_bare = GrantSet::none().with(Grant::FetchMethods {
            target: FetchTarget::Origin(o("https", "example.com", 443)),
            methods: methods(&[HttpMethod::Get]),
        });
        assert!(!app.subsumes(&seeded_bare));

        // Seeded refusal: cloud metadata IP is NEVER subsumed by LocalNetwork.
        let seeded_metadata = GrantSet::none().with(Grant::Fetch(o("http", "169.254.169.254", 80)));
        assert!(!app.subsumes(&seeded_metadata));

        // Seeded refusal: loopback=false does NOT subsume loopback=true.
        let lan_no_loop = GrantSet::none().with(Grant::FetchLocalNetwork { loopback: false });
        let lan_loop = GrantSet::none().with(Grant::FetchLocalNetwork { loopback: true });
        assert!(!lan_no_loop.subsumes(&lan_loop));
    }

    #[test]
    fn split_method_and_native_op_grants_compose_semantically() {
        let app = GrantSet::none()
            .with(Grant::FetchMethods {
                target: FetchTarget::Origin(o("https", "api.example.com", 443)),
                methods: methods(&[HttpMethod::Get]),
            })
            .with(Grant::FetchMethods {
                target: FetchTarget::Origin(o("https", "api.example.com", 443)),
                methods: methods(&[HttpMethod::Post]),
            })
            .with(Grant::NativeModule {
                module: "haptics".into(),
                ops: Some(["impact".into()].into_iter().collect()),
            })
            .with(Grant::NativeModule {
                module: "haptics".into(),
                ops: Some(["notify".into()].into_iter().collect()),
            });

        let pkg = GrantSet::none()
            .with(Grant::FetchMethods {
                target: FetchTarget::Origin(o("https", "api.example.com", 443)),
                methods: methods(&[HttpMethod::Get, HttpMethod::Post]),
            })
            .with(Grant::NativeModule {
                module: "haptics".into(),
                ops: Some(["impact".into(), "notify".into()].into_iter().collect()),
            });
        assert!(app.subsumes(&pkg));

        // Seeded refusal: unconstrained NativeModule (ops: None) is NOT subsumed by bounded ops.
        let seeded_all_ops = GrantSet::none().with(Grant::NativeModule {
            module: "haptics".into(),
            ops: None,
        });
        assert!(!app.subsumes(&seeded_all_ops));
    }

    #[test]
    fn fs_whole_component_and_cross_family_isolation() {
        let app = GrantSet::none().with(Grant::FsRead(PathPrefix::new("app:/data").unwrap()));
        let child = GrantSet::none().with(Grant::FsRead(PathPrefix::new("app:/data/sub").unwrap()));
        assert!(app.subsumes(&child));

        // Seeded refusal: prefix-boundary sibling `app:/data2` is NOT subsumed.
        let sibling = GrantSet::none().with(Grant::FsRead(PathPrefix::new("app:/data2").unwrap()));
        assert!(!app.subsumes(&sibling));

        // Seeded refusal: FsRead never subsumes FsWrite or SqliteOpen.
        let write = GrantSet::none().with(Grant::FsWrite(PathPrefix::new("app:/data").unwrap()));
        let sqlite = GrantSet::none().with(Grant::SqliteOpen(
            PathPrefix::new("app:/data/a.db").unwrap(),
        ));
        assert!(!app.subsumes(&write));
        assert!(!app.subsumes(&sqlite));
    }

    #[test]
    fn all_seven_fetch_methods_never_subsume_unconstrained_fetch() {
        let origin = o("https", "api.example.com", 443);
        let all_methods = Grant::FetchMethods {
            target: FetchTarget::Origin(origin.clone()),
            methods: methods(&HttpMethod::ALL),
        };
        let unconstrained = Grant::Fetch(origin.clone());

        assert!(!grant_subsumes(&all_methods, &unconstrained));
        assert!(!set_subsumes_grant(
            &GrantSet::none().with(all_methods.clone()),
            &unconstrained,
        ));
        assert!(!GrantSet::none()
            .with(all_methods)
            .subsumes(&GrantSet::none().with(unconstrained.clone())));

        // Even splitting all 7 HTTP methods across separate FetchMethods grants
        // cannot subsume unconstrained Fetch, because FetchMethods fails closed
        // for methodless Operation::Fetch.
        let split_all = HttpMethod::ALL
            .into_iter()
            .fold(GrantSet::none(), |set, m| {
                set.with(Grant::FetchMethods {
                    target: FetchTarget::Origin(origin.clone()),
                    methods: methods(&[m]),
                })
            });
        assert!(!split_all.subsumes(&GrantSet::none().with(unconstrained)));
        assert!(
            split_all.subsumes(&GrantSet::none().with(Grant::FetchMethods {
                target: FetchTarget::Origin(origin.clone()),
                methods: methods(&HttpMethod::ALL),
            }))
        );

        // Unconstrained scheme pair http: + https: still subsumes unconstrained LocalNetwork.
        let both_schemes = GrantSet::none()
            .with(Grant::FetchScheme("http".into()))
            .with(Grant::FetchScheme("https".into()));
        assert!(both_schemes
            .subsumes(&GrantSet::none().with(Grant::FetchLocalNetwork { loopback: false })));
        // But method-restricted http: + https: with all 7 methods does NOT.
        let both_schemes_methods = GrantSet::none()
            .with(Grant::FetchMethods {
                target: FetchTarget::Scheme("http".into()),
                methods: methods(&HttpMethod::ALL),
            })
            .with(Grant::FetchMethods {
                target: FetchTarget::Scheme("https".into()),
                methods: methods(&HttpMethod::ALL),
            });
        assert!(!both_schemes_methods
            .subsumes(&GrantSet::none().with(Grant::FetchLocalNetwork { loopback: false })));
    }

    #[test]
    fn empty_label_hosts_are_rejected_in_subdomain_and_local_matching() {
        assert!(!host_strictly_under("..site.example", "site.example"));
        assert!(!host_strictly_under("a..site.example", "site.example"));
        assert!(!host_strictly_under(".site.example", "site.example"));
        assert!(!host_strictly_under("a.site.example", "..site.example"));

        let local_tld = ["", "", "local"].join(".");
        assert!(!is_local_network(&local_tld, false));
        assert!(!is_local_network(&local_tld, true));
        let inner_empty = ["a", "", "local"].join(".");
        assert!(!is_local_network(&inner_empty, false));
        let leading_empty = ["", "host", "local"].join(".");
        assert!(!is_local_network(&leading_empty, false));
    }
}
