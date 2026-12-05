use super::*;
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

fn refused<T: core::fmt::Debug>(result: Result<T, Refusal>, reason: Reason) {
    assert_eq!(result.unwrap_err().reason, reason);
}

struct Generator(u64);
impl Generator {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn coin(&mut self) -> bool {
        self.next() & 1 == 1
    }
    fn text(&mut self) -> Parameter {
        let atoms = ["alpha", "é", "a?b", "a#b", "100%", "a+b", "(x)", "🧭"];
        let a = self.next() as usize % atoms.len();
        let b = self.next() as usize % atoms.len();
        text(&format!("{}{}", atoms[a], atoms[b]))
    }
    fn document(&mut self, table: &Routes, depth: usize) -> Location {
        let mut params = vec![("document", self.text())];
        if self.coin() {
            params.push(("selection", Parameter::Uint(self.next())));
        }
        if self.coin() {
            params.push(("preview", Parameter::Bool(self.coin())));
        }
        let mut outlets = Vec::new();
        if depth < 3 && self.coin() {
            outlets.push(("secondary", self.document(table, depth + 1)));
        }
        if self.coin() {
            let id = self.text();
            let selection = self.next();
            outlets.push((
                "inspector",
                leaf(
                    table,
                    "inspector",
                    &[("document", id), ("selection", Parameter::Uint(selection))],
                ),
            ));
        }
        let context = self.coin().then(|| dest(table, "workbench", &[]));
        loc(table, dest(table, "document", &params), context, &outlets)
    }
    fn value(&mut self, case: &Case) -> Location {
        let t = &case.table;
        match case.name {
            "design" => self.document(t, 0),
            "product" => {
                let mut params = vec![("product", Parameter::Uint(self.next()))];
                if self.coin() {
                    params.push(("variant", Parameter::Uint(self.next())));
                }
                let context = match self.next() % 3 {
                    0 => None,
                    1 => Some(dest(t, "search", &[("q", self.text())])),
                    _ => Some(dest(t, "category", &[("category", self.text())])),
                };
                loc(t, dest(t, "product", &params), context, &[])
            }
            "split" => {
                let level = self.next() % 3;
                let mut params = vec![("list", self.text())];
                if self.coin() {
                    params.push(("filter", self.text()));
                }
                if level > 0 {
                    params.push(("item", Parameter::Uint(self.next())));
                }
                if level == 2 && self.coin() {
                    params.push(("section", self.text()));
                }
                leaf(
                    t,
                    ["list", "detail", "supplementary"][level as usize],
                    &params,
                )
            }
            _ => unreachable!(),
        }
    }
}

#[test]
fn exhaustive_small_domain() {
    let values = exhaustive();
    assert_eq!(values.len(), 1848);
    for codec in candidates() {
        for (table, value) in &values {
            round_trip(codec.as_ref(), table, value);
        }
    }
}

#[test]
fn seeded_round_trips_and_total_parsers() {
    let mut generator = Generator(0x8a17_9c42_1b37_ee91);
    for case in cases() {
        for _ in 0..1024 {
            let value = generator.value(&case);
            for codec in candidates() {
                round_trip(codec.as_ref(), &case.table, &value);
                let url = codec.encode(&case.table, &value).unwrap();
                let cut = generator.next() as usize % (url.len() + 1);
                for altered in [
                    url[..cut].to_owned(),
                    format!("{}%", &url[..cut]),
                    format!("{url}&unknown=1"),
                ] {
                    if let Ok(v) = codec.parse(&case.table, &altered) {
                        for width in [Width::Phone, Width::Wide] {
                            case.table.project(&v, width).unwrap();
                        }
                        let canonical = codec.encode(&case.table, &v).unwrap();
                        assert_eq!(codec.parse(&case.table, &canonical).unwrap(), v);
                    }
                }
            }
        }
    }
    for codec in candidates() {
        let table = design();
        for _ in 0..4096 {
            let length = generator.next() % 96;
            let s: String = (0..length)
                .map(|_| char::from_u32((generator.next() % 0x110000) as u32).unwrap_or('\0'))
                .collect();
            if let Ok(v) = codec.parse(&table, &s) {
                round_trip(codec.as_ref(), &table, &v);
            }
        }
    }
}

#[test]
fn canonicalization_and_named_refusals() {
    let table = product();
    for (url, canonical) in [
        ("/products/00042?variant=0003", "/products/42?variant=3"),
        ("/%70roducts/%34%32?%76ariant=3", "/products/42?variant=3"),
        ("/products/42?_context=%2fshop", "/products/42"),
        ("/products/42?", "/products/42"),
        (
            "/products/42?variant=3&_context=%2Fsearch%3Fq%3Da%2Bb",
            "/products/42?_context=%2Fsearch%3Fq%3Da%252Bb&variant=3",
        ),
    ] {
        let value = Query.parse(&table, url).unwrap();
        assert_eq!(Query.encode(&table, &value).unwrap(), canonical);
    }
    for (url, reason) in [
        ("/products/-1", Reason::Type),
        ("/products/18446744073709551616", Reason::Type),
        ("/products/42?variant=1&variant=2", Reason::Duplicate),
        ("/products/42?variant=1&%76ariant=2", Reason::Duplicate),
        ("/products/42?product=42", Reason::Duplicate),
        ("/products/42?unknown=1", Reason::UnknownParameter),
        ("/products/42?variant", Reason::Syntax),
        ("/products/42#section", Reason::Syntax),
        ("/products/%", Reason::Escape),
        ("/products/%+1", Reason::Escape),
        ("/products/%FF", Reason::Utf8),
        ("/products/42?_context=%2Fsearch", Reason::Missing),
        ("/products/42?_context=%2Fproducts%2F1", Reason::Placement),
        (
            "/products/42?_outlet.secondary=%2Fproducts%2F1",
            Reason::Placement,
        ),
        ("/products/42?_other=1", Reason::UnknownParameter),
        ("https://example.test/products/42", Reason::Syntax),
        ("//products/42", Reason::Syntax),
        ("/missing", Reason::UnknownRoute),
    ] {
        let error = Query.parse(&table, url).unwrap_err();
        assert_eq!(error.reason, reason, "{url}: {error}");
        assert!(!error.fix.is_empty());
    }
    let d = design();
    for url in [
        "/documents/.",
        "/documents/..",
        "/documents/a%2Fb",
        "/documents/a%5Cb",
        "/documents/a?preview=1",
    ] {
        refused(Query.parse(&d, url), Reason::Type);
    }
    let explicit = loc(
        &table,
        dest(&table, "product", &[("product", Parameter::Uint(42))]),
        Some(dest(&table, "shop", &[])),
        &[],
    );
    assert_eq!(explicit.context(), None);
}

#[test]
fn limits_and_restore_corruption() {
    let table = design();
    let leaf = leaf(&table, "document", &[("document", text("a"))]);
    let mut value = leaf.clone();
    for _ in 1..MAX_DEPTH {
        value = loc(
            &table,
            leaf.destination.clone(),
            None,
            &[("secondary", value)],
        );
    }
    for codec in candidates() {
        round_trip(codec.as_ref(), &table, &value);
        let mut wire = codec
            .read(&table, &codec.encode(&table, &value).unwrap())
            .unwrap();
        wire.outlets
            .insert("secondary".into(), codec.encode(&table, &value).unwrap());
        let encoded = codec.write(&table, wire).unwrap();
        refused(codec.parse(&table, &encoded), Reason::Limit);
    }
    let outlets = BTreeMap::from([("secondary".into(), value)]);
    refused(
        table.location(leaf.destination.clone(), None, outlets),
        Reason::Limit,
    );

    let bytes = leaf.serialize(&table).unwrap();
    for end in 0..bytes.len() {
        assert!(table.restore(&bytes[..end]).is_err());
    }
    let mut trailing = bytes.clone();
    trailing.push(0);
    assert!(table.restore(&trailing).is_err());
    let mut wrong_version = bytes.clone();
    wrong_version[3] = 2;
    assert!(table.restore(&wrong_version).is_err());
    for i in 0..bytes.len() {
        let mut corrupt = bytes.clone();
        corrupt[i] ^= 0xff;
        if let Ok(restored) = table.restore(&corrupt) {
            round_trip(&Query, &table, &restored);
        }
    }
}

#[test]
fn route_table_rejects_ambiguity_and_invalid_parents() {
    let baseline = design().rows().to_vec();
    assert!(Routes::new(Box::leak(baseline.clone().into_boxed_slice())).is_ok());
    let check = |rows: Vec<Route>| {
        refused(
            Routes::new(Box::leak(rows.into_boxed_slice())),
            Reason::Table,
        )
    };
    let mut ambiguous = baseline.clone();
    let mut duplicate = ambiguous[1].clone();
    duplicate.name = "other";
    ambiguous.push(duplicate);
    check(ambiguous);
    let mut cycle = baseline.clone();
    cycle[1].parent = Some("document");
    check(cycle);
    let mut missing = baseline;
    missing[1].pattern = "/documents/:missing";
    check(missing);
}
