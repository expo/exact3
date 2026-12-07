//! Each served form opens through the constructors a product calls, with the links its build
//! emits (`exact_core_link::emit_collection`): `Collecting::new_selected`, and the styled
//! `Collecting::from_styled_selected` the Apple origin host calls. Each takes the source's
//! reply, has its one replace acknowledged, reads the stored rows back and presents them in
//! the collection's order. `Collecting::new`, which opens with the flat links, refuses each by
//! name, as the styled constructor does given the flat links.
#![allow(dead_code)]
include!("fixtures/served_host.rs");

use exact_engine_api::{Measurement, StyledPlatform};
use exact_engine_interim::{Links, ReplyEntry, SelectedLinks};
use exact_engine_origin::{CollectionLinks, OriginSource};

/// The links a test opens with, beside the expression that names them.
macro_rules! emitted {
    ($links:expr) => {
        (stringify!($links), $links)
    };
}

struct Styled;
impl StyledPlatform for Styled {
    fn measure(&self, request: &Measurement<'_>) -> Metrics {
        let size = request.runs.first().map_or(17., |run| run.style.font_size);
        Metrics {
            width: 40.,
            height: size,
            baseline: size,
        }
    }
}

fn registry() -> SelectedLinks<OriginSource> {
    SelectedLinks::from_registry(
        Links::ALL.into(),
        Some(ReplyEntry::LINKED),
        Some(SelectedLinks::SEEK),
        Some(SelectedLinks::LIST_FEEDBACK),
    )
}

const VIEW: &str = r#"component Products
  view
    column
      list virtualized=true height=384 estimated-item-height=48 testId="items"
        for item in items
          row height=48 testId=`row-${item.id}`
            text item.title
"#;

const PRODUCTS: &str = r#"shape Product
  id: number
  title: string
source products() as shape Product[]
  url "https://products.example/items"
collection items: Product key id from products()
"#;

#[test]
fn each_served_form_opens_and_presents_its_rows_through_the_product_constructors() {
    let mapped = format!("{PRODUCTS}  order (id)\n  title from \"/name\"\n{VIEW}");
    let served = format!("{PRODUCTS}  order served\n{VIEW}");
    let composite = r#"shape Item
  org: string
  id: number
  title: string
source items() as shape Item[]
  url "https://items.example/feed"
collection items: Item key (org, id) from items()
  order (org, id)
component Items
  view
    column
      list virtualized=true height=384 estimated-item-height=48 testId="items"
        for item in items
          row height=48 testId=`row-${item.org}-${item.id}`
            text item.title
"#;
    let by_org = br#"[{"org":"b","id":1,"title":"b1"},{"org":"a","id":1e1,"title":"a10"},{"org":"a","id":9,"title":"a9"},{"org":"a","id":1.0,"title":"a1"}]"#;
    let cases = [
        (
            mapped,
            emitted!(exact_engine_origin::CollectionLinks::FLAT.with_mapped_fields()),
            BODY,
            1,
            vec![("row-1", "one"), ("row-2", "two")],
        ),
        (
            composite.to_owned(),
            emitted!(exact_engine_origin::CollectionLinks::FLAT.with_composite_window()),
            by_org.as_slice(),
            2,
            vec![
                ("row-a-1", "a1"),
                ("row-a-9", "a9"),
                ("row-a-10", "a10"),
                ("row-b-1", "b1"),
            ],
        ),
        (
            served,
            emitted!(exact_engine_origin::CollectionLinks::FLAT.with_served_order()),
            BODY,
            1,
            vec![("row-2", "second"), ("row-1", "first")],
        ),
    ];
    for (source, (expression, collection), body, title, shown) in cases {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.contract");
        std::fs::write(&path, &source).unwrap();
        let compiled = contract::compile_path_collection_mapped(&path).unwrap();
        let generated = exact_core_link::emit_collection(&compiled.plan);
        let spaced = |text: &str| text.split_whitespace().collect::<String>();
        assert_eq!(spaced(&generated), spaced(expression), "{source}");
        let envelope = &compiled.envelope;
        let read = CollectionPlan::decode_extended;
        let plain = Collecting::new_selected(
            envelope,
            7,
            Box::new(Fixed),
            DEFAULT_VIEWPORT,
            links().into(),
            collection,
            origin(),
        );
        run(plain, envelope, read, body, title, &shown);
        let styled = |collection| {
            Collecting::from_styled_selected::<true>(
                envelope,
                7,
                Box::new(Styled),
                DEFAULT_VIEWPORT,
                registry(),
                collection,
                origin(),
            )
        };
        run(styled(collection), envelope, read, body, title, &shown);
        let named = "regenerate its product links from the admitted plan";
        let flat = Collecting::new(
            envelope,
            7,
            Box::new(Fixed),
            DEFAULT_VIEWPORT,
            links(),
            origin(),
        );
        assert!(
            flat.as_ref().is_err_and(|why| why.contains(named)),
            "{:?}",
            flat.as_ref().err()
        );
        let flat = styled(CollectionLinks::FLAT);
        assert!(
            flat.as_ref().is_err_and(|why| why.contains(named)),
            "{:?}",
            flat.as_ref().err()
        );
    }
}

fn check_integer_order(
    seed: impl Fn(&mut exact_collection_api::origin::OriginWindow),
) -> Result<(), String> {
    use exact_collection_door::CollectionReply;

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("app.contract");
    std::fs::write(&path, format!("{PRODUCTS}  order (id)\n{VIEW}")).unwrap();
    let compiled = contract::compile_path_collection_mapped(&path).unwrap();
    let mut engine = Collecting::new(
        &compiled.envelope,
        7,
        Box::new(Fixed),
        DEFAULT_VIEWPORT,
        links(),
        origin(),
    )
    .unwrap();
    let mut port = ServedPort::new(&compiled.plan, APP);
    engine.open("/").unwrap();
    present(&mut engine);
    serve(&mut engine, &mut port);
    let [work] = <[_; 1]>::try_from(engine.take_work()).expect("one source request");
    let body = br#"[{"id":1e1,"title":"ten"},{"id":9,"title":"nine"},{"id":1.0,"title":"one"}]"#;
    assert_eq!(
        engine.deliver(
            &work.capability,
            Reply::Response {
                status: 200,
                headers: vec![],
                body: body.to_vec(),
            }
        ),
        Verdict::Accepted
    );
    present(&mut engine);
    loop {
        let work = engine.take_collection_work();
        if work.is_empty() {
            break;
        }
        for item in work {
            let mut answer = port.answer(item.op);
            if let CollectionReply::Read(Ok(window)) = &mut answer {
                seed(window);
                let keys: Vec<_> = window
                    .rows
                    .iter()
                    .map(|row| match row.at.identity.key.as_slice() {
                        [exact_collection_api::Value::Signed(key)] => *key,
                        other => panic!("expected a signed key, got {other:?}"),
                    })
                    .collect();
                let verdict = engine.deliver_collection(&item.capability, answer);
                if verdict != Verdict::Accepted {
                    return Err(format!("{verdict:?} for integer keys {keys:?}"));
                }
            } else {
                assert_eq!(
                    engine.deliver_collection(&item.capability, answer),
                    Verdict::Accepted
                );
            }
            present(&mut engine);
        }
    }
    let Some(exact_plan::Value::List(rows)) = engine.runner().unwrap().slot("items") else {
        panic!("the rendered window");
    };
    let titles: Vec<_> = rows
        .iter()
        .map(|row| match row {
            exact_plan::Value::Record(fields) => fields[1].as_str().unwrap(),
            other => panic!("expected a row, got {other:?}"),
        })
        .collect();
    if titles == ["one", "nine", "ten"] {
        Ok(())
    } else {
        Err(format!("expected numeric key order, got {titles:?}"))
    }
}

#[test]
fn flat_integer_keys_keep_numeric_order_in_the_rendered_window() {
    assert_eq!(check_integer_order(|_| {}), Ok(()));
}

#[test]
fn seeded_integer_keys_compared_as_text_fail_the_order_check() {
    let result = check_integer_order(|window| {
        window
            .rows
            .sort_by_cached_key(|row| match row.at.identity.key.as_slice() {
                [exact_collection_api::Value::Signed(key)] => key.to_string(),
                other => panic!("expected a signed key, got {other:?}"),
            });
    });
    assert_eq!(
        result,
        Err("ReplyRefused for integer keys [1, 10, 9]".into())
    );
}

/// The links an emitted expression names, built as the product's generated code builds
/// them: the base, then each entry in order.
fn links_of(expression: &str) -> CollectionLinks {
    let mut calls = expression.split('.');
    let base = calls.next().unwrap_or_default();
    let mut links = match base.rsplit("::").next() {
        Some("FLAT") => CollectionLinks::FLAT,
        Some("NOTEBOOK") => CollectionLinks::NOTEBOOK,
        other => panic!("an emitted base {other:?}"),
    };
    for call in calls {
        links = match call {
            "with_mapped_fields()" => links.with_mapped_fields(),
            "with_served_order()" => links.with_served_order(),
            "with_composite_window()" => links.with_composite_window(),
            "with_projected_order()" => links.with_projected_order(),
            "with_paging()" => links.with_paging(),
            other => panic!("an emitted entry {other:?}"),
        };
    }
    links
}

/// The links check a product's selection runs, over what `emit` names for `plan`.
fn emitted_links_check(
    emit: impl Fn(&CollectionPlan) -> String,
    plan: CollectionPlan,
) -> Result<(), String> {
    links_of(&emit(&plan)).select(plan).map(|_| ())
}

fn compiled_paged() -> (tempfile::TempDir, contract::CompiledCollection) {
    let source = include_str!("fixtures/paged_served.contract");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("app.contract");
    std::fs::write(&path, source).unwrap();
    let compiled = contract::compile_path_collection_mapped(&path).unwrap();
    (dir, compiled)
}

/// The emitter names the page loop from the admitted plan's own paging, and the selection
/// checks it: the real emitter passes for a paged and an unpaged plan, and a seeded emitter
/// that adds the page loop to the unpaged plan, or drops it from the paged one, is refused
/// by the links check by name.
#[test]
fn the_links_check_refuses_an_emitter_that_misnames_the_page_loop() {
    let (_paged_dir, paged) = compiled_paged();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("app.contract");
    std::fs::write(&path, format!("{PRODUCTS}  order (id)\n{VIEW}")).unwrap();
    let flat = contract::compile_path_collection_mapped(&path).unwrap();
    let read = |compiled: &contract::CompiledCollection| {
        exact_engine_origin::development_plan(&compiled.envelope, Admission::Open).unwrap()
    };
    let emit = exact_core_link::emit_collection;
    assert_eq!(emitted_links_check(emit, read(&paged)), Ok(()));
    assert_eq!(emitted_links_check(emit, read(&flat)), Ok(()));
    let named = "regenerate its product links from the admitted plan";
    let adds = |plan: &CollectionPlan| format!("{}.with_paging()", emit(plan));
    let drops = |plan: &CollectionPlan| emit(plan).replace(".with_paging()", "");
    for (seed, plan) in [
        (&adds as &dyn Fn(&_) -> _, read(&flat)),
        (&drops, read(&paged)),
    ] {
        let refused = emitted_links_check(seed, plan).unwrap_err();
        assert!(refused.contains(named), "{refused}");
    }
}

/// A paged form opens through the styled constructor with the links its build emits: the
/// selection carries the envelope's paging, the first page's rows are released as page 1's
/// commit with the next place, and once that commit is answered the next page is asked
/// there. The flat links refuse the paged envelope.
#[test]
fn a_paged_form_opens_through_the_styled_constructor_and_asks_its_next_page() {
    use exact_collection_door::{CollectionOp, CollectionReply, OriginHead, PageAck};
    let (_dir, compiled) = compiled_paged();
    let envelope = &compiled.envelope;
    assert_eq!(
        compiled.plan.paging().map(|paging| paging.max_pages),
        Some(4)
    );
    let collection = links_of(&exact_core_link::emit_collection(&compiled.plan));
    let plan = collection.decode(envelope, Admission::Open).unwrap();
    let selection = collection.select(plan).unwrap();
    assert_eq!(selection.paging(), compiled.plan.paging());
    let styled = |collection| {
        Collecting::from_styled_selected::<true>(
            envelope,
            7,
            Box::new(Styled),
            DEFAULT_VIEWPORT,
            registry(),
            collection,
            origin(),
        )
    };
    assert!(styled(CollectionLinks::FLAT).is_err());
    let mut engine = styled(collection).unwrap();
    let read =
        |bytes: &[u8], admission| CollectionPlan::decode_paged(bytes, admission).map(|p| p.0);
    let mut port = ServedPort::new(&read(envelope, Admission::Open).unwrap(), APP);
    engine.open("/").unwrap();
    present(&mut engine);
    serve(&mut engine, &mut port);
    let [work] = <[_; 1]>::try_from(engine.take_work()).expect("page 1's request");
    assert_eq!(work.url, "https://products.example/items");
    let body = br#"{"items":[{"id":1,"title":"one"}],"next":"a/b"}"#.to_vec();
    let reply = Reply::Response {
        status: 200,
        headers: vec![],
        body,
    };
    assert_eq!(engine.deliver(&work.capability, reply), Verdict::Accepted);
    present(&mut engine);
    let mut committed = 0;
    loop {
        let work = engine.take_collection_work();
        if work.is_empty() {
            break;
        }
        for item in work {
            let reply = match item.op {
                CollectionOp::CommitPage(page) => {
                    assert_eq!((page.page, page.final_page, page.rows.len()), (1, false, 1));
                    assert!(page.next_token.is_some());
                    committed += 1;
                    let head = OriginHead {
                        seq: 1,
                        last_op: None,
                    };
                    CollectionReply::Paged(Box::new(Ok(PageAck {
                        head,
                        load_id: 1,
                        page: 1,
                        final_page: false,
                    })))
                }
                op => port.answer(op),
            };
            let verdict = engine.deliver_collection(&item.capability, reply);
            assert_eq!(verdict, Verdict::Accepted);
            present(&mut engine);
        }
    }
    assert_eq!(committed, 1);
    let [next] = <[_; 1]>::try_from(engine.take_work()).expect("page 2's request");
    assert!(
        next.url
            .starts_with("https://products.example/items?cursor="),
        "{}",
        next.url
    );
    assert_eq!(engine.page_counts().map(|counts| counts.commits), Some(1));
}
