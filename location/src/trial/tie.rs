use super::*;
use alloc::collections::BTreeSet;
#[allow(unused_imports)]
use alloc::{
    borrow::ToOwned,
    boxed::Box,
    format,
    string::{String, ToString},
    vec,
    vec::Vec,
};

fn paths_intersecting(table: &Routes) -> (bool, bool) {
    // Add an ordinary route at an already derived context/resource path.
    let Some(row) = table.rows().iter().find(|r| !r.contexts.is_empty()) else {
        return (false, false);
    };
    let mut alias = row.clone();
    alias.name = "collision";
    alias.pattern = Box::leak(
        format!(
            "{}{}",
            table.row(row.contexts[0]).unwrap().pattern,
            row.pattern
        )
        .into_boxed_str(),
    );
    alias.contexts = &[];
    alias.default_context = None;
    let mut rows = table.rows().to_vec();
    let mut params = alias.params.to_vec();
    for p in table.row(row.contexts[0]).unwrap().params {
        if !params.iter().any(|q| q.name == p.name) {
            params.push(*p);
        }
    }
    alias.params = Box::leak(params.into_boxed_slice());
    rows.push(alias);
    let table = Routes::new(Box::leak(rows.into_boxed_slice())).unwrap();
    assert_eq!(
        nested::Nested::patterns(&table).unwrap_err().reason,
        Reason::Table
    );
    // Both ordinary paths remain unambiguous for the query spelling.
    (true, nested::Nested::patterns(&table).is_err())
}
fn shared_key(table: &Routes<'static>) -> Option<Routes<'static>> {
    let mut rows = table.rows().to_vec();
    let i = rows.iter().position(|r| !r.contexts.is_empty())?;
    let context = rows[i].contexts[0];
    let j = rows.iter().position(|r| r.name == context).unwrap();
    for n in [i, j] {
        let mut params = rows[n].params.to_vec();
        params.push(Param {
            name: "shared",
            kind: Kind::Text,
            required: false,
        });
        rows[n].params = Box::leak(params.into_boxed_slice());
    }
    Some(Routes::new(Box::leak(rows.into_boxed_slice())).unwrap())
}

pub fn measurements(out: &mut String) {
    writeln!(out,"\n### Context tie-break measurements\n\nThe static catalogue contains the ordinary page paths for the tested resources; it ignores queries and has no fallback or context aliases. The expanded matcher uses the derived patterns.\n\n| Candidate | Case | Authored rows | Routing patterns | Resource path stable | Static page lookup (bare / contextual) | Expanded path matcher | Same query key on context and resource | Added intersecting path |\n| --- | --- | --- | --- | --- | --- | --- | --- | --- |").unwrap();
    for case in cases() {
        let mut samples: Vec<_> = case.states.iter().map(|(_, v)| v.clone()).collect();
        // Exercise every declared context, including ones omitted in canonical URLs.
        for row in case.table.rows().iter().filter(|r| !r.contexts.is_empty()) {
            let primary = samples
                .iter()
                .find(|v| v.destination().route() == row.name)
                .unwrap()
                .destination()
                .clone();
            for context in row.contexts {
                let c = case.table.row(context).unwrap();
                let params = c
                    .params
                    .iter()
                    .filter(|p| p.required)
                    .map(|p| {
                        (
                            p.name.into(),
                            match p.kind {
                                Kind::Text => text("sample"),
                                Kind::Uint => Parameter::Uint(1),
                                Kind::SafeUint => Parameter::SafeUint(1),
                                Kind::SafeInt => Parameter::SafeInt(1),
                                Kind::Bool => Parameter::Bool(true),
                            },
                        )
                    })
                    .collect();
                samples.push(loc(
                    &case.table,
                    primary.clone(),
                    Some(case.table.destination(context, params).unwrap()),
                    &[],
                ));
            }
        }
        let shared = shared_key(&case.table);
        let collision = paths_intersecting(&case.table);
        let bare_paths: BTreeSet<_> = samples
            .iter()
            .map(|v| {
                crate::codec::encode_destination(&case.table, v.destination())
                    .unwrap()
                    .0
            })
            .collect();
        for codec in [
            Box::new(Query) as Box<dyn Spelling>,
            Box::new(nested::Nested),
        ] {
            let mut stable = true;
            let mut bare = (0, 0);
            let mut contextual = (0, 0);
            for v in &samples {
                let url = codec.encode(&case.table, v).unwrap();
                let path = url.split('?').next().unwrap();
                let expected = crate::codec::encode_destination(&case.table, v.destination())
                    .unwrap()
                    .0;
                stable &= path == expected;
                let count = if v.context().is_some() {
                    &mut contextual
                } else {
                    &mut bare
                };
                count.1 += 1;
                count.0 += usize::from(bare_paths.contains(path));
                let route = if codec.name() == "nested" {
                    nested::Nested::route_path(&case.table, path)
                        .unwrap()
                        .route
                        .to_owned()
                } else {
                    // Find by path with no query-value requirement: reuse the nested matcher's bare rows.
                    let p = nested::Nested::route_path(&case.table, path).unwrap();
                    assert!(p.context.is_none());
                    p.route.to_owned()
                };
                assert_eq!(route, v.destination().route());
            }
            let patterns = if codec.name() == "nested" {
                nested::Nested::patterns(&case.table).unwrap().len()
            } else {
                case.table.rows().len()
            };
            let sharing = shared
                .as_ref()
                .map(|t| {
                    let row = t.rows().iter().find(|r| !r.contexts.is_empty()).unwrap();
                    let original = samples
                        .iter()
                        .find(|v| v.destination().route() == row.name)
                        .unwrap();
                    let mut context = dest(t, row.contexts[0], &[]);
                    context.params.insert("shared".into(), text("context"));
                    let mut d = original.destination().clone();
                    d.params.insert("shared".into(), text("resource"));
                    let value = loc(t, d, Some(context), &[]);
                    if codec.name() == "nested" {
                        assert_eq!(codec.encode(t, &value).unwrap_err().reason, Reason::Table);
                        "refused: Table"
                    } else {
                        round_trip(codec.as_ref(), t, &value);
                        "yes"
                    }
                })
                .unwrap_or("n/a");
            let ambiguity = if !collision.0 {
                "n/a"
            } else if codec.name() == "nested" {
                "refused: Table"
            } else {
                "accepted"
            };
            writeln!(out,"| {} | {} | {} | {patterns} | {} | {}/{} / {}/{} | yes | {sharing} | {ambiguity} |",codec.name(),case.name,case.table.rows().len(),if stable {"yes"} else {"no"},bare.0,bare.1,contextual.0,contextual.1).unwrap();
        }
    }
    writeln!(out,"\n| Candidate | Hardest product bytes | Percent escapes | Context visible as path segments | Ordinary query keys editable without decoding a containing URL |\n| --- | --- | --- | --- | --- |").unwrap();
    let product = &cases()[1];
    for codec in [
        Box::new(Query) as Box<dyn Spelling>,
        Box::new(nested::Nested),
    ] {
        let url = product
            .states
            .iter()
            .map(|(_, v)| codec.encode(&product.table, v).unwrap())
            .max_by_key(String::len)
            .unwrap();
        let nested = codec.name() == "nested";
        writeln!(
            out,
            "| {} | {} | {} | {} | {} |",
            codec.name(),
            url.len(),
            url.matches('%').count(),
            if nested { "yes" } else { "no" },
            if nested { "q, variant" } else { "variant" }
        )
        .unwrap();
    }
    writeln!(out,"\n| Contexts × resources | Authored rows | Query routing patterns | Nested routing patterns |\n| --- | --- | --- | --- |").unwrap();
    for n in [1, 2, 4] {
        let table = scaled(n);
        let patterns = nested::Nested::patterns(&table).unwrap();
        assert_eq!(patterns.len(), 2 * n + n * n);
        writeln!(
            out,
            "| {n} × {n} | {} | {} | {} |",
            table.rows().len(),
            table.rows().len(),
            patterns.len()
        )
        .unwrap();
    }
}
fn scaled(n: usize) -> Routes<'static> {
    let name = |s: String| -> &'static str { Box::leak(s.into_boxed_str()) };
    let contexts: &'static [&'static str] = (0..n)
        .map(|i| name(format!("context{i}")))
        .collect::<Vec<_>>()
        .leak();
    let template = design().rows()[0].clone();
    let mut rows = Vec::new();
    for c in contexts {
        let mut r = template.clone();
        r.name = c;
        r.pattern = name(format!("/{c}"));
        rows.push(r);
    }
    for i in 0..n {
        let mut r = template.clone();
        r.name = name(format!("resource{i}"));
        r.pattern = name(format!("/{}", r.name));
        r.contexts = contexts;
        rows.push(r);
    }
    let table = Routes::new(Box::leak(rows.into_boxed_slice())).unwrap();
    for row in table.rows().iter().filter(|r| !r.contexts.is_empty()) {
        for c in row.contexts {
            let value = loc(
                &table,
                dest(&table, row.name, &[]),
                Some(dest(&table, c, &[])),
                &[],
            );
            round_trip(&nested::Nested, &table, &value);
        }
    }
    table
}
#[test]
fn nested_path_examples_and_refusals() {
    let table = product();
    let v = nested::Nested
        .parse(&table, "/search/products/42?q=desk%20lamp&variant=3")
        .unwrap();
    assert_eq!(v, cases()[1].states[1].1);
    assert_eq!(
        nested::Nested.encode(&table, &v).unwrap(),
        "/search/products/42?q=desk%20lamp&variant=3"
    );
    let v = nested::Nested.parse(&table, "/shop/products/42").unwrap();
    assert_eq!(nested::Nested.encode(&table, &v).unwrap(), "/products/42");
    for (url, reason) in [
        ("/search/products/42?q=a&q=b", Reason::Duplicate),
        ("/search/products/42", Reason::Missing),
        ("/search/products/42?q=a&other=b", Reason::UnknownParameter),
    ] {
        assert_eq!(
            nested::Nested.parse(&table, url).unwrap_err().reason,
            reason
        );
    }
    for case in cases() {
        paths_intersecting(&case.table);
    }
}
