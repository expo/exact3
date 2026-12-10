use crate::{decode_bound_paged, DecodedPage, PageFailure, PageReply};
use exact_plan::collection::Paging;
use exact_plan::{Plan, Value};

const FIRST: &str = "https://example.com/feed/items?filter=recent";
const CURRENT: &str = "https://example.com/feed/pages/two?filter=recent";

fn plan_at(pointer: &str) -> Plan {
    let source = r#"type Item = {
  id: number,
  title: string,
}
source feed() -> Item[]:
  url "https://example.com/feed/items?filter=recent"
  pointer "ITEMS_POINTER"
component App:
  resource items = feed() as shape Item[] else empty()
  view:
    text "items"
"#;
    assert_eq!(source.matches("ITEMS_POINTER").count(), 1);
    contract::compile(&source.replacen("ITEMS_POINTER", pointer, 1)).unwrap()
}

fn plan() -> Plan {
    plan_at("/data/items")
}

fn decode(
    plan: &Plan,
    field_pointers: &[String],
    paging: Paging,
    body: &str,
    headers: &[(&str, &str)],
    first_url: &str,
    current_url: &str,
) -> (Result<DecodedPage, PageFailure>, super::Counts) {
    let row = &plan.fetches[0];
    let ty = plan.sources[row.source.0 as usize].ty;
    let headers: Vec<_> = headers
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    decode_bound_paged(
        plan,
        row,
        ty,
        field_pointers,
        &paging,
        PageReply {
            body: body.as_bytes(),
            headers: &headers,
            first_url,
            current_url,
        },
    )
}

fn cursor() -> Paging {
    Paging::new(50, Some(("/data/nextCursor".into(), "cursor".into())))
}

#[derive(Clone, Copy)]
enum Seed {
    #[cfg(debug_assertions)]
    ReadCursorInSecondPass,
    AllowCrossOriginLink,
}

#[test]
fn paged_cursor_and_rows_are_selected_in_one_pass() {
    let plan = plan();
    let mapped = [String::new(), "/meta/title".into()];
    for (fields, row) in [
        (&[][..], r#"{"id":9007199254740993,"title":"x"}"#),
        (
            &mapped[..],
            r#"{"id":9007199254740993,"meta":{"title":"x"}}"#,
        ),
    ] {
        for size in [8, 128] {
            let rows = vec![row; size].join(",");
            for before in [true, false] {
                let items = format!(r#""items":[{rows}]"#);
                let marker = r#""nextCursor":"a b&c=d""#;
                let payload = if before {
                    format!("{marker},{items}")
                } else {
                    format!("{items},{marker}")
                };
                let body = format!(" {{\"data\":{{{payload}}}}} \n");
                let start = std::time::Instant::now();
                let (decoded, work) = decode(&plan, fields, cursor(), &body, &[], FIRST, CURRENT);
                let elapsed = start.elapsed();
                let page = decoded.unwrap();
                let wanted = Value::record(vec![Value::str("9007199254740993"), Value::str("x")]);
                assert_eq!(page.0, Value::list(vec![wanted; size]));
                let next = page.1.unwrap();
                assert_eq!(next.token, "a b&c=d");
                assert_eq!(next.url, format!("{FIRST}&cursor=a%20b%26c%3Dd"));
                #[cfg(debug_assertions)]
                {
                    let law = |bytes| {
                        (bytes == body.len() as u64)
                            .then_some(())
                            .ok_or("body traversed again")
                    };
                    assert_eq!(law(work.bytes), Ok(()));
                    assert_eq!(work.numbers, size as u64);
                    let measured = |seed| match seed {
                        Seed::ReadCursorInSecondPass => {
                            let (_, extra) =
                                decode(&plan, fields, cursor(), &body, &[], FIRST, CURRENT);
                            work.bytes + extra.bytes
                        }
                        Seed::AllowCrossOriginLink => work.bytes,
                    };
                    assert_eq!(
                        law(measured(Seed::ReadCursorInSecondPass)),
                        Err("body traversed again")
                    );
                }
                println!("mapped={} cursor-first={before} rows={size} body={} read={} elapsed={elapsed:?}", !fields.is_empty(), body.len(), work.bytes);
            }
        }
    }
}

#[test]
fn paged_cursor_end_and_shape() {
    let plan = plan();
    for end in ["", ",\"nextCursor\":null", ",\"nextCursor\":\"\""] {
        let body = format!("{{\"data\":{{\"items\":[]{end}}}}}");
        assert!(decode(&plan, &[], cursor(), &body, &[], FIRST, CURRENT)
            .0
            .unwrap()
            .1
            .is_none());
    }
    let long = format!("\"{}\"", "é".repeat(2049));
    for (value, actual) in [
        ("2", "number"),
        ("1e400", "number"),
        ("-1.25e+400", "number"),
        ("false", "boolean"),
        ("[]", "array"),
        ("{}", "object"),
        (&long, "string over 4096 bytes"),
    ] {
        let body = format!("{{\"data\":{{\"items\":[],\"nextCursor\":{value}}}}}");
        assert!(
            matches!(
                decode(&plan, &[], cursor(), &body, &[], FIRST, CURRENT).0,
                Err(PageFailure::CursorShape(pointer, got)) if pointer == "/data/nextCursor" && got == actual
            ),
            "{value}: expected {actual}"
        );
    }
    let body = r#"{"data":{"items":[],"nextCursor":false},"data":{"items":[],"nextCursor":"go"}}"#;
    assert_eq!(
        decode(&plan, &[], cursor(), body, &[], FIRST, CURRENT)
            .0
            .unwrap()
            .1
            .unwrap()
            .token,
        "go"
    );
    let broken = r#"{"data":{"items":[],"nextCursor":"go"}} trailing"#;
    assert!(matches!(
        decode(&plan, &[], cursor(), broken, &[], FIRST, CURRENT).0,
        Err(PageFailure::Rows(_))
    ));
    let malformed_number = r#"{"data":{"items":[],"nextCursor":1e+}}"#;
    assert!(matches!(
        decode(&plan, &[], cursor(), malformed_number, &[], FIRST, CURRENT).0,
        Err(PageFailure::Rows(_))
    ));
    let largest = format!(
        r#"{{"data":{{"items":[],"nextCursor":"{}"}}}}"#,
        "é".repeat(2048)
    );
    let next = decode(&plan, &[], cursor(), &largest, &[], FIRST, CURRENT)
        .0
        .unwrap()
        .1
        .unwrap();
    assert_eq!(next.token.len(), 4096);
    let next = decode(
        &plan,
        &[],
        cursor(),
        &largest,
        &[],
        "https://example.com/&",
        CURRENT,
    )
    .0
    .unwrap()
    .1
    .unwrap();
    assert!(next.url.starts_with("https://example.com/&?cursor="));
}

#[test]
fn paged_link_and_cursor_visit_array_paths_and_preserve_rows() {
    let plan = plan_at("/data/1");
    let paging = || Paging::new(50, Some(("/data/0/c~1d".into(), "next".into())));
    let mapped = [String::new(), "/meta/title".into()];
    for (fields, row) in [
        (&[][..], r#"{"id":7,"title":"ok"}"#),
        (&mapped[..], r#"{"id":7,"meta":{"title":"ok"}}"#),
    ] {
        for size in [8, 128] {
            let rows = vec![row; size].join(",");
            let body = format!(r#"{{"data":[{{"c/d":"new"}},[{rows}]]}}"#);
            let link = format!(
                r#"</items?p=2>; rel=next; anchor="./two?filter=recent"; note="é\",b;c{}""#,
                "x".repeat(32 * size)
            );
            let previous = "</items?p=0>; rel=prev";
            let headers = [("Link", previous), ("LINK", &link), ("Date", "other")];
            let wanted = Value::list(vec![
                Value::record(vec![Value::str("7"), Value::str("ok")]);
                size
            ]);
            for (paging, href) in [
                (
                    paging(),
                    "https://example.com/feed/items?filter=recent&next=new",
                ),
                (Paging::new(50, None), "https://example.com/items?p=2"),
            ] {
                let start = std::time::Instant::now();
                let link_mode = paging.body_cursor().is_none();
                let (result, work) = decode(
                    &plan,
                    fields,
                    paging.clone(),
                    &body,
                    &headers,
                    FIRST,
                    CURRENT,
                );
                let elapsed = start.elapsed();
                let (rows, next) = result.unwrap();
                assert_eq!(rows, wanted);
                assert_eq!(next.unwrap().url, href);
                #[cfg(debug_assertions)]
                {
                    assert_eq!(work.bytes, body.len() as u64);
                    let wanted = if link_mode {
                        (2, previous.len() + link.len())
                    } else {
                        (0, 0)
                    };
                    let check = |fields, bytes| {
                        (fields == wanted.0 && bytes == wanted.1)
                            .then_some(())
                            .ok_or("Link fields traversed again")
                    };
                    assert_eq!(check(work.link_fields, work.link_bytes), Ok(()));
                    if link_mode {
                        let headers =
                            headers.map(|(key, value)| (key.to_owned(), value.to_owned()));
                        let reply = PageReply {
                            body: body.as_bytes(),
                            headers: &headers,
                            first_url: FIRST,
                            current_url: CURRENT,
                        };
                        let mut seeded = super::Counts::default();
                        assert_eq!(
                            super::paged::link::next(&reply, &mut seeded, true)
                                .unwrap()
                                .as_deref(),
                            Some(href)
                        );
                        assert_eq!(
                            (seeded.link_fields, seeded.link_bytes),
                            (wanted.0, 2 * wanted.1)
                        );
                        assert_eq!(
                            check(seeded.link_fields, seeded.link_bytes),
                            Err("Link fields traversed again"),
                        );
                    }
                    println!(
                        "link fields={} link bytes={}",
                        work.link_fields, work.link_bytes
                    );
                }
                println!(
                    "mapped={} link={link_mode} rows={size} body={} read={} elapsed={:?}",
                    !fields.is_empty(),
                    body.len(),
                    work.bytes,
                    elapsed
                );
            }
        }
    }
}

#[test]
fn paged_link_resolves_current_path_and_compares_first_origin() {
    let plan = plan();
    let body = r#"{"data":{"items":[]}}"#;
    let follow = |headers: &[(&str, &str)], first, current| {
        decode(
            &plan,
            &[],
            Paging::new(50, None),
            body,
            headers,
            first,
            current,
        )
        .0
    };
    let headers = [
        ("link", "</old>; rel=prev"),
        (
            "Link",
            r#"<three>; title="a,b;c"; rel="LAST NeXt", </end>; rel=last"#,
        ),
    ];
    let page = follow(&headers, FIRST, CURRENT).unwrap();
    assert_eq!(page.0, Value::list(vec![]));
    assert_eq!(page.1.unwrap().url, "https://example.com/feed/pages/three");
    assert!(follow(&headers[..1], FIRST, CURRENT).unwrap().1.is_none());
    for (link, url) in [
        (
            "<https://EXAMPLE.com:443/next>; rel=next",
            "https://example.com/next",
        ),
        (
            "<https://%65Xample.com/next>; rel=next",
            "https://example.com/next",
        ),
        ("<?p=3>; rel=next", "https://example.com/feed/pages/two?p=3"),
        ("<../other>; rel=next", "https://example.com/feed/other"),
        (
            "<//example.com/other>; rel=next",
            "https://example.com/other",
        ),
    ] {
        let next = follow(&[("Link", link)], FIRST, CURRENT)
            .unwrap()
            .1
            .unwrap();
        assert_eq!(next.url, url);
        assert_eq!(next.token, url);
    }
    for link in [
        "<http://example.com/next>; rel=next",
        "<ftp://example.com/next>; rel=next",
        "<https://sub.example.com/next>; rel=next",
        "<https://example.com:444/next>; rel=next",
    ] {
        assert!(
            matches!(
                follow(&[("Link", link)], FIRST, CURRENT),
                Err(PageFailure::CrossOriginNext(..))
            ),
            "{link}"
        );
    }
    let refusal = |first, current, seed| {
        let first = match seed {
            Some(Seed::AllowCrossOriginLink) => current,
            _ => first,
        };
        matches!(
            follow(&[("Link", "<three>; rel=next")], first, current),
            Err(PageFailure::CrossOriginNext(..))
        )
    };
    assert!(refusal(FIRST, "https://other.example/path/two", None));
    assert!(!refusal(
        FIRST,
        "https://other.example/path/two",
        Some(Seed::AllowCrossOriginLink)
    ));
    assert!(matches!(
        follow(
            &[("Link", "</a>; rel=next"), ("link", "</b>; rel=next")],
            FIRST,
            CURRENT
        ),
        Err(PageFailure::Link("MultipleNextLinks", _))
    ));
    assert!(matches!(
        follow(
            &[("Link", "</a>; rel=next, </b>; rel=next")],
            FIRST,
            CURRENT
        ),
        Err(PageFailure::Link("MultipleNextLinks", _))
    ));
    assert!(matches!(
        follow(&[("Link", "</a#fragment>; rel=next")], FIRST, CURRENT),
        Err(PageFailure::Link("FragmentNext", _))
    ));
    for bad in [
        "</a; rel=next",
        "</a>; rel=\"next",
        "</a>; rel=",
        "</a%XZ>; rel=next",
        "</a> rel=next",
        "<https://example.com:+443/next>; rel=next",
        "<https://example.com:/next>; rel=next",
        "<https://@example.com/next>; rel=next",
    ] {
        assert!(
            matches!(
                follow(&[("Link", bad)], FIRST, CURRENT),
                Err(PageFailure::Link("MalformedLink", _))
            ),
            "{bad}"
        );
    }
}

#[test]
fn paged_link_ignores_next_relations_anchored_elsewhere() {
    let plan = plan();
    let body = r#"{"data":{"items":[]}}"#;
    let follow = |headers: &[(&str, &str)]| {
        decode(
            &plan,
            &[],
            Paging::new(50, None),
            body,
            headers,
            FIRST,
            CURRENT,
        )
        .0
    };
    let other = r#"<https://other.example/other/2>; rel=next; anchor="/other/1""#;
    assert!(follow(&[("Link", other)]).unwrap().1.is_none());
    let own = r#"<three>; rel=next; anchor="./two?filter=recent""#;
    for (first, second) in [(other, own), (own, other)] {
        let next = follow(&[("Link", first), ("Link", second)])
            .unwrap()
            .1
            .unwrap();
        assert_eq!(next.url, "https://example.com/feed/pages/three");
    }
}
