//! The served engine's check (W1, W10), with the real `decode_bound` and the store's source
//! plan: a reply of n rows becomes one replace of n rows, each row's fields in the shape's
//! declared order whatever order the reply's members are in, a number key exact and an
//! absent option null; the body is read once, its numbers scanned once and its rows
//! converted once, at 32, 256 and 2,048 rows. A refused reply releases nothing. Seeds: the
//! converter run twice, a record's fields yielded in another order, a replace per row.
//! Beside it: a source with a kept secret is refused at admission by name, the request is
//! journaled as the runner journals one, and it is cancelled at close.

use super::development_tests::{compiled_from, mapped_at, present};
use super::served::Seed;
use super::*;
use std::time::Instant;

pub(super) const PRODUCTS: &str = r#"shape Product
  id: number
  title: string
  sale: bool
  stock: option<number>
  rating: option<number>
source products() as shape Product[]
  url "https://products.example/items"
collection items: Product key id from products()
  order (id)
component Products
  view
    column
      list virtualized=true height=384 estimated-item-height=48 testId="items"
        for item in items
          row height=48 testId=`row-${item.id}`
            text item.title
"#;

fn origin() -> Origin {
    Origin {
        app_id: "dev.exact.products".into(),
        epoch: 1,
        draws: Draws::Live(Box::new(|| [1; 16])),
    }
}

/// An opened engine over `source`, its served piece seeded with `seed`.
fn opened(source: &str, seed: Seed) -> Result<(tempfile::TempDir, Collecting), String> {
    let (dir, app) = compiled_from(source);
    let mut engine = mapped_at(&app, origin())?;
    engine.served.as_mut().expect("served").seed = seed;
    engine.open("/").map_err(|e| format!("{e:?}"))?;
    present(&mut engine);
    Ok((dir, engine))
}

/// The one request the engine releases: the source's.
fn request(engine: &mut Collecting) -> Work<Capability> {
    let [work] = <[_; 1]>::try_from(engine.take_work()).expect("one request");
    assert!(matches!(work.capability, Capability::Source(_)));
    assert_eq!(
        (work.method.as_str(), work.url.as_str()),
        ("GET", "https://products.example/items")
    );
    work
}

fn ok(body: &[u8]) -> Reply {
    Reply::Response {
        status: 200,
        headers: vec![],
        body: body.to_vec(),
    }
}

/// `n` rows in descending key order, each with its members in another order than the
/// shape declares; every odd row has a stock, and every row a rating unlike its stock.
/// The number lexemes it holds.
fn reply(n: usize) -> (Vec<u8>, u64) {
    let rows: Vec<String> = (1..=n)
        .rev()
        .map(|i| {
            let stock = match i % 2 {
                1 => format!("{}", i * 10),
                _ => "null".into(),
            };
            format!(
                r#"{{"stock":{stock},"rating":{},"title":"Product {i}","sale":{},"id":{i}}}"#,
                i % 7 + 1,
                i % 3 == 0
            )
        })
        .collect();
    let numbers = (2 * n + n.div_ceil(2)) as u64;
    (format!("[{}]", rows.join(",")).into_bytes(), numbers)
}

/// The row the reply's `i`th product must become.
fn row(i: usize) -> Vec<records::Value> {
    use records::Value::*;
    vec![
        Signed(i as i64),
        Text(format!("Product {i}")),
        Boolean(i % 3 == 0),
        match i % 2 {
            1 => Number((i * 10) as f64),
            _ => Null,
        },
        Number((i % 7 + 1) as f64),
    ]
}

/// The check: one reply of `n` rows read, scanned and converted once, released as one
/// replace of its rows in reply order with their fields in declared order. Its counts.
fn law(seed: Seed, n: usize) -> Result<ServedCounts, String> {
    let (_dir, mut engine) = opened(PRODUCTS, seed)?;
    let work = request(&mut engine);
    let (body, numbers) = reply(n);
    let started = Instant::now();
    let verdict = engine.deliver(&work.capability, ok(&body));
    let replaces: Vec<_> = (engine.take_collection_work().into_iter())
        .filter_map(|work| match work.op {
            CollectionOp::Replace { rows } => Some(rows),
            _ => None,
        })
        .collect();
    let elapsed = started.elapsed();
    let counts = engine.served_counts().expect("served");
    println!("n={n} bytes={} {counts:?} {elapsed:?}", body.len());
    let expected = ServedCounts {
        requests: 1,
        bytes: body.len() as u64,
        numbers,
        reread: 0,
        #[cfg(debug_assertions)]
        kind_inspections: 0,
        converted: n,
        replaces: 1,
        replaced_rows: n,
    };
    if verdict != Verdict::Accepted || counts != expected {
        return Err(format!("{verdict:?}: {counts:?}, not {expected:?}"));
    }
    let [rows] = <[_; 1]>::try_from(replaces).map_err(|r| format!("{} replaces", r.len()))?;
    let fields: Vec<_> = rows.into_iter().map(|row| row.fields).collect();
    let wanted: Vec<_> = (1..=n).rev().map(row).collect();
    (fields == wanted)
        .then_some(counts)
        .ok_or_else(|| "the rows are not the reply's in declared field order".into())
}

#[test]
fn a_served_reply_is_read_once_and_released_as_one_replace() {
    for n in [32, 256, 2048] {
        assert_eq!(law(Seed::None, n).map(|c| c.converted), Ok(n));
    }
}

#[test]
fn seeded_conversion_twice_fails_the_law() {
    for n in [32, 256, 2048] {
        assert!(law(Seed::ConvertTwice, n).is_err_and(|e| e.contains("converted")));
    }
}

#[test]
fn seeded_fields_in_another_order_fail_the_law() {
    // The stock and the rating, both `option<number>`, change places: every row converts,
    // and the law fails at the order of its fields.
    let refused = law(Seed::FieldsReordered, 32).unwrap_err();
    assert!(refused.contains("declared field order"), "{refused}");
}

#[test]
fn seeded_replace_per_row_fails_the_law() {
    assert!(law(Seed::ReplacePerRow, 32).is_err_and(|e| e.contains("replaces")));
}

/// The refusal check: a reply whose second row lacks its title releases no replace and
/// converts nothing, and the runner's origin state takes the refusal as its own turn.
fn refused_releases_nothing(seed: Seed) -> Result<(), String> {
    let (_dir, mut engine) = opened(PRODUCTS, seed)?;
    let work = request(&mut engine);
    let body = br#"[{"id":1,"title":"Product 1","sale":false},{"id":2.5,"title":"Product 2","sale":true}]"#;
    let verdict = engine.deliver(&work.capability, ok(body));
    let released = engine.take_collection_work();
    let replaces = (released.iter())
        .filter(|work| matches!(work.op, CollectionOp::Replace { .. }))
        .count();
    let counts = engine.served_counts().unwrap();
    let journal = engine.engine().journal_lines();
    let told = (journal.iter()).any(|line| line.contains("collection source refused"));
    match (verdict, replaces, counts.converted, told) {
        (Verdict::Accepted, 0, 0, true) => Ok(()),
        other => Err(format!("{other:?}")),
    }
}

#[test]
fn a_refused_reply_releases_nothing() {
    assert_eq!(refused_releases_nothing(Seed::None), Ok(()));
}

#[test]
fn seeded_page_staged_before_conversion_fails_the_check() {
    let refused = refused_releases_nothing(Seed::StagedBeforeConvert).unwrap_err();
    assert!(refused.contains("Accepted, 1, 0"), "{refused}");
}

/// The request is journaled as the runner journals a request it enqueues, and a reply to
/// it is taken once.
#[test]
fn the_request_is_journaled_and_its_reply_taken_once() {
    let (_dir, mut engine) = opened(PRODUCTS, Seed::None).unwrap();
    let work = request(&mut engine);
    let ticket = <Collecting as Engine>::info(&work.capability).ticket;
    let line = format!("request {ticket} (items): GET https://products.example/items");
    let journal = engine.engine().journal_lines();
    assert!(journal.iter().any(|l| l.ends_with(&line)), "{journal:?}");
    let (body, _) = reply(2);
    assert_eq!(
        engine.deliver(&work.capability, ok(&body)),
        Verdict::Accepted
    );
    assert_eq!(
        engine.deliver(&work.capability, ok(&body)),
        Verdict::Consumed
    );
    assert!(engine.take_work().is_empty(), "asked once");
}

/// At close the request is cancelled: its ticket is given to the carrier to stop, and a
/// reply after close is answered cancelled and changes nothing.
#[test]
fn the_request_is_cancelled_at_close() {
    let (_dir, mut engine) = opened(PRODUCTS, Seed::None).unwrap();
    let work = request(&mut engine);
    let ticket = <Collecting as Engine>::info(&work.capability).ticket;
    engine.close_served();
    assert_eq!(engine.take_cancelled(), [ticket]);
    let (body, _) = reply(2);
    assert_eq!(
        engine.deliver(&work.capability, ok(&body)),
        Verdict::Cancelled
    );
    assert_eq!(engine.served_counts().unwrap().converted, 0);
    assert!(engine
        .take_collection_work()
        .iter()
        .all(|w| w.op.kind() != CollectionKind::Replace));
}

/// A source that names a kept secret is refused when the engine is built, by the
/// collection's and the source's names.
#[test]
fn a_source_with_a_kept_secret_is_refused_at_admission() {
    let source = PRODUCTS.replace(
        "  url \"https://products.example/items\"\n",
        "  url \"https://products.example/items\"\n  header \"Authorization\" \"Bearer {secret:shop.token}\"\n",
    );
    assert_ne!(source, PRODUCTS, "the header is added");
    let (_dir, app) = compiled_from(&source);
    let refused = mapped_at(&app, origin()).err().expect("refused");
    assert!(
        refused.contains("\"items\"") && refused.contains("`products`"),
        "{refused}"
    );
    assert!(refused.contains("secret"), "{refused}");
}

const NESTED_COMPOSITE: &str = r#"shape Issue
  org: string
  id: number
  author: string
  firstLabel: option<string>
  score: option<number>
source issues() as shape Issue[]
  url "https://issues.example/feed"
  pointer "/data/0/items"
collection items: Issue key (org, id) from issues()
  order served
  author from "/author/name"
  firstLabel from "/labels/0"
  score from "/metrics/score"
component Issues
  view
    column
      list virtualized=true height=384 estimated-item-height=48 testId="items"
        for item in items
          row height=48 testId=`row-${item.org}-${item.id}`
            text item.author
"#;

fn nested_reply(n: usize) -> (Vec<u8>, u64) {
    let rows: Vec<String> = (0..n)
        .map(|i| {
            let id = n - i;
            let org = if i % 2 == 0 { "beta" } else { "alpha" };
            let labels = match i % 2 {
                0 => format!(r#"["tag-{i}","extra"]"#),
                _ => "[]".into(),
            };
            let score = match i % 3 {
                0 => format!(r#"{{"score":{}}}"#, i * 5),
                _ => "null".into(),
            };
            format!(
                r#"{{"org":"{org}","id":{id},"author":{{"name":"Author {i}"}},"labels":{labels},"metrics":{score}}}"#
            )
        })
        .collect();
    let numbers = (n + n.div_ceil(3)) as u64;
    (
        format!(r#"{{"data":[{{"items":[{}]}}]}}"#, rows.join(",")).into_bytes(),
        numbers,
    )
}

fn extended_law(seed: Seed, n: usize) -> Result<ServedCounts, String> {
    let (_dir, mut engine) = opened(NESTED_COMPOSITE, seed)?;
    let [work] = <[_; 1]>::try_from(engine.take_work()).expect("one request");
    let (body, numbers) = nested_reply(n);
    let started = Instant::now();
    let verdict = engine.deliver(&work.capability, ok(&body));
    let replaces: Vec<_> = (engine.take_collection_work().into_iter())
        .filter_map(|work| match work.op {
            CollectionOp::Replace { rows } => Some(rows),
            _ => None,
        })
        .collect();
    let elapsed = started.elapsed();
    let counts = engine.served_counts().expect("served");
    println!("extended n={n} bytes={} {counts:?} {elapsed:?}", body.len());
    let expected = ServedCounts {
        requests: 1,
        bytes: body.len() as u64,
        numbers,
        reread: 0,
        #[cfg(debug_assertions)]
        kind_inspections: 0,
        converted: n,
        replaces: 1,
        replaced_rows: n,
    };
    if verdict != Verdict::Accepted || counts != expected {
        return Err(format!("{verdict:?}: {counts:?}, not {expected:?}"));
    }
    let [rows] = <[_; 1]>::try_from(replaces).map_err(|r| format!("{} replaces", r.len()))?;
    for (i, row) in rows.iter().enumerate() {
        let org = if i % 2 == 0 { "beta" } else { "alpha" };
        let wanted = vec![
            records::Value::Text(org.into()),
            records::Value::Signed((n - i) as i64),
            records::Value::Text(format!("Author {i}")),
            match i % 2 {
                0 => records::Value::Text(format!("tag-{i}")),
                _ => records::Value::Null,
            },
            match i % 3 {
                0 => records::Value::Number((i * 5) as f64),
                _ => records::Value::Null,
            },
            records::Value::Unsigned(i as u64),
        ];
        if row.fields != wanted {
            return Err(format!("row {i}: {:?} != {wanted:?}", row.fields));
        }
    }
    Ok(counts)
}

#[test]
fn nested_composite_served_order_law_holds_at_32_256_2048() {
    for n in [32, 256, 2048] {
        assert_eq!(extended_law(Seed::None, n).map(|c| c.converted), Ok(n));
    }
    assert!(extended_law(Seed::ConvertTwice, 32).is_err_and(|e| e.contains("converted")));
    assert!(extended_law(Seed::ReplacePerRow, 32).is_err_and(|e| e.contains("replaces")));
}

fn duplicate_composite_check(seed: Seed) -> Result<(), String> {
    let (_dir, mut engine) = opened(NESTED_COMPOSITE, seed)?;
    let [work] = <[_; 1]>::try_from(engine.take_work()).expect("one request");
    let body = br#"{"data":[{"items":[{"org":"a","id":1,"author":{"name":"author-1"}},{"org":"a","id":2,"author":{"name":"author-2"}},{"org":"a","id":1,"author":{"name":"author-duplicate"}}]}]}"#;
    let verdict = engine.deliver(&work.capability, ok(body));
    let replaces = (engine.take_collection_work().into_iter())
        .filter(|w| matches!(w.op, CollectionOp::Replace { .. }))
        .count();
    let counts = engine.served_counts().unwrap();
    let journal = engine.engine().journal_lines();
    let refused = journal
        .iter()
        .any(|line| line.contains("collection source refused"));
    match (verdict, replaces, counts.converted, refused) {
        (Verdict::Accepted, 0, 0, true) => Ok(()),
        other => Err(format!("{other:?}")),
    }
}

#[test]
fn duplicate_composite_key_refuses_whole_reply_and_seed_fails_check() {
    assert_eq!(duplicate_composite_check(Seed::None), Ok(()));
    let seeded = duplicate_composite_check(Seed::SkipDuplicateCompositeKey).unwrap_err();
    assert!(seeded.contains("Accepted, 1, 3, false"), "{seeded}");
}

impl super::served::Served {
    pub(super) fn convert_each_row(&mut self, value: &Value) -> Result<Vec<Row>, PortRefusal> {
        let Value::List(items) = value else {
            return Ok(Vec::new());
        };
        let mut rows = Vec::with_capacity(items.len());
        for item in items.iter() {
            let single = Value::list(vec![item.clone()]);
            rows.extend(
                self.convert
                    .convert(super::served::Decoded(&single, self.seed))
                    .map_err(|why| self.convert_refusal(why))?,
            );
        }
        self.counts.converted += rows.len();
        Ok(rows)
    }
}
