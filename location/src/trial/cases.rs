use crate::*;
use alloc::collections::BTreeMap;
#[allow(unused_imports)]
use alloc::{
    borrow::ToOwned,
    boxed::Box,
    format,
    string::{String, ToString},
    vec,
    vec::Vec,
};

const DOC: Param = Param {
    name: "document",
    kind: Kind::Text,
    required: true,
};
const SELECTION: Param = Param {
    name: "selection",
    kind: Kind::Uint,
    required: false,
};
const LIST: Param = Param {
    name: "list",
    kind: Kind::Text,
    required: true,
};
const ITEM: Param = Param {
    name: "item",
    kind: Kind::Uint,
    required: true,
};
const FILTER: Param = Param {
    name: "filter",
    kind: Kind::Text,
    required: false,
};

static DESIGN: &[Route] = &[
    Route {
        name: "workbench",
        pattern: "/workbench",
        params: &[],
        places: &[Place::Main, Place::Context],
        contexts: &[],
        default_context: None,
        outlets: &[],
        parent: None,
        presentation: Presentation::Column,
    },
    Route {
        name: "document",
        pattern: "/documents/:document",
        params: &[
            DOC,
            SELECTION,
            Param {
                name: "preview",
                kind: Kind::Bool,
                required: false,
            },
        ],
        places: &[Place::Main, Place::Outlet("secondary")],
        contexts: &["workbench"],
        default_context: None,
        outlets: &["secondary", "inspector"],
        parent: None,
        presentation: Presentation::Column,
    },
    Route {
        name: "inspector",
        pattern: "/documents/:document/inspect",
        params: &[DOC, SELECTION],
        places: &[Place::Main, Place::Outlet("inspector")],
        contexts: &[],
        default_context: None,
        outlets: &[],
        parent: Some("document"),
        presentation: Presentation::ModalOnPhone,
    },
];
static PRODUCT: &[Route] = &[
    Route {
        name: "shop",
        pattern: "/shop",
        params: &[],
        places: &[Place::Main, Place::Context],
        contexts: &[],
        default_context: None,
        outlets: &[],
        parent: None,
        presentation: Presentation::Column,
    },
    Route {
        name: "search",
        pattern: "/search",
        params: &[Param {
            name: "q",
            kind: Kind::Text,
            required: true,
        }],
        places: &[Place::Main, Place::Context],
        contexts: &[],
        default_context: None,
        outlets: &[],
        parent: None,
        presentation: Presentation::Column,
    },
    Route {
        name: "category",
        pattern: "/categories/:category",
        params: &[Param {
            name: "category",
            kind: Kind::Text,
            required: true,
        }],
        places: &[Place::Main, Place::Context],
        contexts: &[],
        default_context: None,
        outlets: &[],
        parent: None,
        presentation: Presentation::Column,
    },
    Route {
        name: "product",
        pattern: "/products/:product",
        params: &[
            Param {
                name: "product",
                kind: Kind::Uint,
                required: true,
            },
            Param {
                name: "variant",
                kind: Kind::Uint,
                required: false,
            },
        ],
        places: &[Place::Main],
        contexts: &["shop", "search", "category"],
        default_context: Some("shop"),
        outlets: &[],
        parent: Some("shop"),
        presentation: Presentation::Column,
    },
];
static SPLIT: &[Route] = &[
    Route {
        name: "list",
        pattern: "/lists/:list",
        params: &[LIST, FILTER],
        places: &[Place::Main],
        contexts: &[],
        default_context: None,
        outlets: &[],
        parent: None,
        presentation: Presentation::Column,
    },
    Route {
        name: "detail",
        pattern: "/lists/:list/items/:item",
        params: &[LIST, ITEM, FILTER],
        places: &[Place::Main],
        contexts: &[],
        default_context: None,
        outlets: &[],
        parent: Some("list"),
        presentation: Presentation::Column,
    },
    Route {
        name: "supplementary",
        pattern: "/lists/:list/items/:item/info",
        params: &[
            LIST,
            ITEM,
            FILTER,
            Param {
                name: "section",
                kind: Kind::Text,
                required: false,
            },
        ],
        places: &[Place::Main],
        contexts: &[],
        default_context: None,
        outlets: &[],
        parent: Some("detail"),
        presentation: Presentation::Column,
    },
];
pub fn text(s: &str) -> Parameter {
    Parameter::Text(s.into())
}
pub fn dest(table: &Routes, name: &str, params: &[(&str, Parameter)]) -> Destination {
    table
        .destination(
            name,
            params
                .iter()
                .map(|(k, v)| ((*k).to_owned(), v.clone()))
                .collect(),
        )
        .unwrap()
}
pub fn loc(
    table: &Routes,
    d: Destination,
    context: Option<Destination>,
    outlets: &[(&str, Location)],
) -> Location {
    table
        .location(
            d,
            context,
            outlets
                .iter()
                .map(|(k, v)| ((*k).to_owned(), v.clone()))
                .collect(),
        )
        .unwrap()
}
pub fn leaf(table: &Routes, name: &str, params: &[(&str, Parameter)]) -> Location {
    loc(table, dest(table, name, params), None, &[])
}
pub fn design() -> Routes<'static> {
    Routes::new(DESIGN).unwrap()
}
pub fn product() -> Routes<'static> {
    Routes::new(PRODUCT).unwrap()
}
pub fn split() -> Routes<'static> {
    Routes::new(SPLIT).unwrap()
}

pub struct Case {
    pub name: &'static str,
    pub table: Routes<'static>,
    /// Explicit acceptance states; the exhaustive and seeded domains are additional.
    pub states: Vec<(&'static str, Location)>,
}
pub fn cases() -> Vec<Case> {
    let d = design();
    let first = leaf(
        &d,
        "document",
        &[
            ("document", text("landing")),
            ("selection", Parameter::Uint(7)),
        ],
    );
    let second = leaf(
        &d,
        "document",
        &[
            ("document", text("checkout")),
            ("selection", Parameter::Uint(12)),
        ],
    );
    let inspector = leaf(
        &d,
        "inspector",
        &[
            ("document", text("checkout")),
            ("selection", Parameter::Uint(19)),
        ],
    );
    let pair = loc(
        &d,
        first.destination.clone(),
        None,
        &[("secondary", second.clone())],
    );
    let hardest = loc(
        &d,
        first.destination.clone(),
        None,
        &[("secondary", second), ("inspector", inspector.clone())],
    );
    let design_states = vec![
        ("workbench", leaf(&d, "workbench", &[])),
        ("one document", first.clone()),
        ("two documents", pair),
        (
            "inspector",
            loc(
                &d,
                first.destination.clone(),
                None,
                &[("inspector", inspector)],
            ),
        ),
        ("two documents and inspector", hardest),
    ];
    let p = product();
    let item = dest(
        &p,
        "product",
        &[
            ("product", Parameter::Uint(42)),
            ("variant", Parameter::Uint(3)),
        ],
    );
    let search = dest(&p, "search", &[("q", text("desk lamp"))]);
    let category = dest(&p, "category", &[("category", text("lighting"))]);
    let product_states = vec![
        ("declared shop", loc(&p, item.clone(), None, &[])),
        ("search results", loc(&p, item.clone(), Some(search), &[])),
        ("category grid", loc(&p, item, Some(category), &[])),
    ];
    let s = split();
    let split_states = vec![
        (
            "list",
            leaf(
                &s,
                "list",
                &[("list", text("inbox")), ("filter", text("unread"))],
            ),
        ),
        (
            "detail",
            leaf(
                &s,
                "detail",
                &[
                    ("list", text("inbox")),
                    ("item", Parameter::Uint(42)),
                    ("filter", text("unread")),
                ],
            ),
        ),
        (
            "three columns",
            leaf(
                &s,
                "supplementary",
                &[
                    ("list", text("inbox")),
                    ("item", Parameter::Uint(42)),
                    ("filter", text("unread")),
                    ("section", text("activity")),
                ],
            ),
        ),
    ];
    vec![
        Case {
            name: "design",
            table: d,
            states: design_states,
        },
        Case {
            name: "product",
            table: p,
            states: product_states,
        },
        Case {
            name: "split",
            table: s,
            states: split_states,
        },
    ]
}

/// Complete product of a declared small domain, including every outlet subset.
pub fn exhaustive() -> Vec<(Routes<'static>, Location)> {
    let mut result = Vec::new();
    let d = design();
    let mut docs = Vec::new();
    let mut inspectors = Vec::new();
    for id in ["a", "b"] {
        for selection in [None, Some(0), Some(1)] {
            let mut params = vec![("document", text(id))];
            if let Some(n) = selection {
                params.push(("selection", Parameter::Uint(n)));
            }
            docs.push(leaf(&d, "document", &params));
            inspectors.push(leaf(&d, "inspector", &params));
        }
    }
    for primary in &docs {
        for secondary in core::iter::once(None).chain(docs.iter().map(Some)) {
            for inspector in core::iter::once(None).chain(inspectors.iter().map(Some)) {
                for preview in [None, Some(false), Some(true)] {
                    for context in [None, Some(dest(&d, "workbench", &[]))] {
                        let mut outlets = Vec::new();
                        if let Some(s) = secondary {
                            outlets.push(("secondary", s.clone()));
                        }
                        if let Some(i) = inspector {
                            outlets.push(("inspector", i.clone()));
                        }
                        let mut params = primary.destination.params.clone();
                        if let Some(b) = preview {
                            params.insert("preview".into(), Parameter::Bool(b));
                        }
                        let value = loc(
                            &d,
                            d.destination("document", params).unwrap(),
                            context,
                            &outlets,
                        );
                        result.push((d.clone(), value));
                    }
                }
            }
        }
    }
    let p = product();
    for id in [0, 1] {
        for variant in [None, Some(0), Some(1)] {
            for context in [
                None,
                Some(dest(&p, "search", &[("q", text(""))])),
                Some(dest(&p, "search", &[("q", text("a"))])),
                Some(dest(&p, "category", &[("category", text("a"))])),
                Some(dest(&p, "category", &[("category", text("b"))])),
            ] {
                let mut params = BTreeMap::from([("product".into(), Parameter::Uint(id))]);
                if let Some(n) = variant {
                    params.insert("variant".into(), Parameter::Uint(n));
                }
                result.push((
                    p.clone(),
                    loc(&p, p.destination("product", params).unwrap(), context, &[]),
                ));
            }
        }
    }
    let s = split();
    for list in ["a", "b"] {
        for filter in [None, Some(""), Some("a")] {
            let mut params = vec![("list", text(list))];
            if let Some(f) = filter {
                params.push(("filter", text(f)));
            }
            result.push((s.clone(), leaf(&s, "list", &params)));
            for item in [0, 1] {
                let mut params = params.clone();
                params.push(("item", Parameter::Uint(item)));
                result.push((s.clone(), leaf(&s, "detail", &params)));
                for section in [None, Some(""), Some("a")] {
                    let mut params = params.clone();
                    if let Some(x) = section {
                        params.push(("section", text(x)));
                    }
                    result.push((s.clone(), leaf(&s, "supplementary", &params)));
                }
            }
        }
    }
    result
}
