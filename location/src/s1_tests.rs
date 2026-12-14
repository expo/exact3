use crate::*;
use std::collections::BTreeMap;

fn notes_routes() -> &'static [Route<'static>] {
    const ID_SAFE_UINT: &[Param<'static>] = &[
        Param {
            name: "id",
            kind: Kind::SafeUint,
            required: true,
        },
        Param {
            name: "offset",
            kind: Kind::SafeInt,
            required: false,
        },
    ];
    const ROWS: &[Route<'static>] = &[
        Route {
            name: "notes",
            pattern: "/",
            params: &[],
            places: &[Place::Main],
            contexts: &[],
            default_context: None,
            outlets: &[],
            parent: None,
            presentation: Presentation::Column,
        },
        Route {
            name: "note",
            pattern: "/notes/:id",
            params: ID_SAFE_UINT,
            places: &[Place::Main],
            contexts: &[],
            default_context: None,
            outlets: &[],
            parent: Some("notes"),
            presentation: Presentation::Column,
        },
        Route {
            name: "newNote",
            pattern: "/compose",
            params: &[],
            places: &[Place::Main],
            contexts: &[],
            default_context: None,
            outlets: &[],
            parent: Some("notes"),
            presentation: Presentation::Modal,
        },
    ];
    ROWS
}

#[test]
fn seeded_safe_integer_bounds_refuse_binary64_aliasing() {
    let table = Routes::new(notes_routes()).unwrap();
    // Exact boundary values round-trip cleanly through URL and binary restore.
    let max_url = format!("/notes/{SAFE_INT_MAX}?offset={SAFE_INT_MIN}");
    let loc = table.open(&max_url).unwrap();
    assert_eq!(
        loc.destination().params().get("id"),
        Some(&Parameter::SafeUint(SAFE_INT_MAX))
    );
    assert_eq!(
        loc.destination().params().get("offset"),
        Some(&Parameter::SafeInt(SAFE_INT_MIN))
    );
    assert_eq!(table.url(&loc).unwrap(), max_url);
    let bytes = loc.serialize(&table).unwrap();
    assert!(bytes.starts_with(b"ELV\x01"));
    assert_eq!(table.restore(&bytes).unwrap(), loc);

    // 2^53 (9007199254740992) aliases with 2^53+1 in f64 and MUST be refused.
    let overflow_uint = format!("/notes/{}", SAFE_INT_MAX + 1);
    assert_eq!(table.open(&overflow_uint).unwrap_err().reason, Reason::Type);
    let overflow_int = format!("/notes/1?offset={}", SAFE_INT_MIN - 1);
    assert_eq!(table.open(&overflow_int).unwrap_err().reason, Reason::Type);

    // Seeded fault: a parser that skipped the SAFE_INT_MAX check would accept 2^53.
    let seeded_accepts_overflow = (SAFE_INT_MAX + 1).to_string().parse::<u64>().is_ok();
    assert!(seeded_accepts_overflow);
    assert!(table
        .destination(
            "note",
            BTreeMap::from([("id".into(), Parameter::SafeUint(SAFE_INT_MAX + 1))])
        )
        .is_err());
}

#[test]
fn seeded_fragment_round_trip_and_identity() {
    let table = Routes::new(notes_routes()).unwrap();
    // Strict `open` continues to refuse fragments so existing trials stay strict.
    assert_eq!(
        table.open("/notes/7#sec").unwrap_err().reason,
        Reason::Syntax
    );

    // Leading spaces after `#` are preserved (matching WHATWG `fragment_of`), trailing trimmed.
    let leading = table.open_with_fragment("/notes/7# section ").unwrap();
    assert_eq!(leading.fragment(), Some("%20section"));
    assert_eq!(
        leading.fragment(),
        Some(fragment_of("/notes/7# section ").as_str())
    );

    // Fragment-aware `open_with_fragment` round-trips through both URL and ELV v2 restore.
    let a = table.open_with_fragment("/notes/7#section 1").unwrap();
    let b = table.open_with_fragment("/notes/7#section%202").unwrap();
    let empty = table.open_with_fragment("/notes/7#").unwrap();
    assert_eq!(a.fragment(), Some("section%201"));
    assert_eq!(b.fragment(), Some("section%202"));
    assert_eq!(empty.fragment(), None);
    assert_eq!(table.url_with_fragment(&a).unwrap(), "/notes/7#section%201");
    assert_eq!(table.url_with_fragment(&empty).unwrap(), "/notes/7");

    let bytes = a.serialize(&table).unwrap();
    assert!(bytes.starts_with(b"ELV\x02"));
    assert_eq!(table.restore(&bytes).unwrap(), a);

    // Identity ignores fragment; full struct equality preserves it.
    assert!(a.same_identity(&b));
    assert!(a.same_identity(&empty));
    assert_ne!(a, b);
    // Seeded check: different path param breaks identity even with equal fragment.
    let c = table.open_with_fragment("/notes/8#section 1").unwrap();
    assert!(!a.same_identity(&c));
}

#[test]
fn seeded_static_redirects_validate_target_and_refuse_invalid() {
    let table = Routes::new(notes_routes()).unwrap();
    let rules = [Redirect {
        from_pattern: "/n/:old",
        to_route: "note",
        param_map: &[("id", "old")],
        status: 301,
    }];
    let redirects = RedirectTable::new(&table, &rules).unwrap();

    // Valid redirect canonicalizes path, typed query, and fragment through the codec.
    let resolved = redirects.resolve("/n/42?offset=-3#section 1").unwrap();
    assert_eq!(resolved.url, "/notes/42?offset=-3#section%201");
    assert!(resolved.redirected);
    assert_eq!(resolved.status, Some(301));
    assert_eq!(
        resolved.location.destination().params().get("id"),
        Some(&Parameter::SafeUint(42))
    );

    let passthrough = redirects.resolve("/notes/42").unwrap();
    assert_eq!(passthrough.url, "/notes/42");
    assert!(!passthrough.redirected);
    assert_eq!(passthrough.status, None);

    // Invalid target parameter type fails closed instead of emitting a broken 301.
    assert_eq!(
        redirects.resolve("/n/nope").unwrap_err().reason,
        Reason::Type
    );

    // Raw spaces or CRLF header-splitting payloads in query fail closed.
    assert_eq!(
        redirects
            .resolve("/n/42?offset=1\r\nLocation: https://evil.example")
            .unwrap_err()
            .reason,
        Reason::Syntax
    );
    assert_eq!(
        redirects.resolve("/n/42?offset=1 2").unwrap_err().reason,
        Reason::Syntax
    );

    // Intersecting an existing route pattern is refused at table construction (acyclic by construction).
    let shadow = [Redirect {
        from_pattern: "/notes/:old",
        to_route: "note",
        param_map: &[("id", "old")],
        status: 301,
    }];
    assert_eq!(
        RedirectTable::new(&table, &shadow).unwrap_err().reason,
        Reason::Table
    );

    // Missing required parameter mapping is refused.
    let missing_map = [Redirect {
        from_pattern: "/old-note",
        to_route: "note",
        param_map: &[],
        status: 301,
    }];
    assert_eq!(
        RedirectTable::new(&table, &missing_map).unwrap_err().reason,
        Reason::Table
    );

    // Invalid HTTP status is refused.
    let bad_status = [Redirect {
        from_pattern: "/n/:old",
        to_route: "note",
        param_map: &[("id", "old")],
        status: 200,
    }];
    assert_eq!(
        RedirectTable::new(&table, &bad_status).unwrap_err().reason,
        Reason::Table
    );

    // Seeded: extra param_map entry targeting a non-path param is refused.
    let extra_dst = [Redirect {
        from_pattern: "/n/:old/:extra",
        to_route: "note",
        param_map: &[("id", "old"), ("bogus", "extra")],
        status: 301,
    }];
    assert_eq!(
        RedirectTable::new(&table, &extra_dst).unwrap_err().reason,
        Reason::Table
    );
}

#[test]
fn enum_params_without_fragment_and_canonical_typed_work_end_to_end() {
    const SORT_VALUES: &[&str] = &["relevance", "price", "newest"];
    let routes = [Route {
        name: "search",
        pattern: "/search/:sort",
        params: &[
            Param {
                name: "sort",
                kind: Kind::Enum(SORT_VALUES),
                required: true,
            },
            Param {
                name: "page",
                kind: Kind::SafeUint,
                required: false,
            },
        ],
        places: &[Place::Main],
        contexts: &[],
        default_context: None,
        outlets: &[],
        parent: None,
        presentation: Presentation::Column,
    }];
    let table = Routes::new(&routes).unwrap();
    let loc = table
        .open_with_fragment("/search/price?page=2#top")
        .unwrap();
    assert_eq!(
        loc.destination().params().get("sort"),
        Some(&Parameter::Enum("price".into()))
    );
    assert_eq!(loc.fragment(), Some("top"));
    let stripped = loc.without_fragment();
    assert_eq!(stripped.fragment(), None);
    assert!(loc.same_identity(&stripped));
    // Restore round-trips Parameter::Enum.
    let bytes = loc.serialize(&table).unwrap();
    let restored = table.restore(&bytes).unwrap();
    assert_eq!(restored, loc);

    // Seeded: unknown enum variant is refused.
    assert_eq!(
        table
            .open_with_fragment("/search/invalid")
            .unwrap_err()
            .reason,
        Reason::Type
    );

    // Seeded: empty or duplicate enum variants are refused at table construction.
    let bad_routes = [Route {
        name: "bad",
        pattern: "/bad/:v",
        params: &[Param {
            name: "v",
            kind: Kind::Enum(&["a", "a"]),
            required: true,
        }],
        places: &[Place::Main],
        contexts: &[],
        default_context: None,
        outlets: &[],
        parent: None,
        presentation: Presentation::Column,
    }];
    assert_eq!(Routes::new(&bad_routes).unwrap_err().reason, Reason::Table);

    // Typed declared canonicalization with fragment preservation.
    let declared = [Declared {
        name: "search",
        pattern: "/search/:sort",
        parent: None,
        tab: false,
        notfound: false,
        pages: None,
    }];
    let typed = [
        DeclaredParam {
            route_index: 0,
            name: "sort",
            kind: Kind::Enum(SORT_VALUES),
            required: true,
            identity: true,
            default_value: None,
        },
        DeclaredParam {
            route_index: 0,
            name: "page",
            kind: Kind::SafeUint,
            required: false,
            identity: false,
            default_value: None,
        },
    ];
    assert_eq!(
        canonical_typed(
            &declared,
            &["sort"],
            &[],
            &typed,
            true,
            Some("/search/newest?page=3#results")
        )
        .unwrap(),
        "/search/newest?page=3#results"
    );
    // Leading zeros are refused consistently with the compiled web codec.
    assert_eq!(
        canonical_typed(
            &declared,
            &["sort"],
            &[],
            &typed,
            true,
            Some("/search/newest?page=01")
        )
        .unwrap_err()
        .reason,
        Reason::Type
    );
    assert_eq!(
        canonical_typed(
            &declared,
            &["sort"],
            &[],
            &typed,
            true,
            Some("/search/unknown?page=3")
        )
        .unwrap_err()
        .reason,
        Reason::Type
    );
}

#[test]
fn declared_tab_contexts_and_redirects_resolve_in_one_table() {
    let rows = [
        Declared {
            name: "home",
            pattern: "/",
            parent: None,
            tab: true,
            notfound: false,
            pages: None,
        },
        Declared {
            name: "product",
            pattern: "/product/:id",
            parent: Some(0),
            tab: false,
            notfound: false,
            pages: None,
        },
        Declared {
            name: "search",
            pattern: "/search",
            parent: None,
            tab: true,
            notfound: false,
            pages: None,
        },
    ];
    let typed = [DeclaredParam {
        route_index: 1,
        name: "id",
        kind: Kind::SafeUint,
        required: true,
        identity: true,
        default_value: None,
    }];
    let redirects = [Redirect {
        from_pattern: "/p/:id",
        to_route: "product",
        param_map: &[("id", "id")],
        status: 308,
    }];
    // Default context (`home` -> `/`) is elided; non-default context (`search`) is preserved.
    assert_eq!(
        canonical_resolved(
            &rows,
            &["id"],
            &["q"],
            &typed,
            &redirects,
            true,
            Some("/product/42?_context=%2F")
        )
        .unwrap(),
        "/product/42"
    );
    assert_eq!(
        canonical_resolved(
            &rows,
            &["id"],
            &["q"],
            &typed,
            &redirects,
            true,
            Some("/product/42?_context=%2Fsearch%3Fq%3Dchair#specs")
        )
        .unwrap(),
        "/product/42?_context=%2Fsearch%3Fq%3Dchair#specs"
    );
    // Static redirect validates typed params and preserves context + fragment.
    assert_eq!(
        canonical_resolved(
            &rows,
            &["id"],
            &["q"],
            &typed,
            &redirects,
            true,
            Some("/p/42?_context=%2Fsearch#top")
        )
        .unwrap(),
        "/product/42?_context=%2Fsearch#top"
    );
    // Non-tab route cannot serve as `_context`.
    assert_eq!(
        canonical_resolved(
            &rows,
            &["id"],
            &["q"],
            &typed,
            &redirects,
            true,
            Some("/product/42?_context=%2Fproduct%2F1")
        )
        .unwrap_err()
        .reason,
        Reason::Placement
    );
    // Redirect rejects invalid typed param and leading zeros.
    assert_eq!(
        canonical_resolved(
            &rows,
            &["id"],
            &["q"],
            &typed,
            &redirects,
            true,
            Some("/p/01")
        )
        .unwrap_err()
        .reason,
        Reason::Type
    );
}
