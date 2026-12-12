use super::*;
use std::time::Instant;

#[test]
fn seeded_state_observation_refuses_a_nonmember() {
    let plan = contract::compile(
        r#"type Choice = {
  direction: enum<"north", "south">,
}
component App:
  state choice = Choice(direction="north")
  derive north = choice.direction == "north"
  view:
    text choice.direction
"#,
    )
    .unwrap();
    let paths = vec!["choice".into()];
    let names = vec!["north".into()];
    let read = |text: &str| observed(&plan.encode(), &names, &paths, &[text.into()]);
    assert_eq!(read(r#"["north"]"#).unwrap(), ["true"]);
    let rejected = read(r#"["west"]"#).unwrap_err();
    assert!(
        rejected.contains("for `choice` does not decode"),
        "{rejected}"
    );
}

#[test]
fn seeded_record_observation_refuses_an_omitted_field() {
    let plan = contract::compile(include_str!("../tests/support/state-records.contract")).unwrap();
    let path = vec!["rows".into()];
    let names = vec!["ready".into()];
    let read = |row: &str| observed(&plan.encode(), &names, &path, &[format!("[{row}]")]);
    assert_eq!(read(r#"["Ready",1,["start"]]"#).unwrap(), ["true"],);
    let refused = read(r#"["Ready",1]"#).unwrap_err();
    assert!(refused.contains("for `rows` does not decode"), "{refused}");
    eprintln!("omitted record field seed refused: {refused}");
}

#[test]
fn seeded_record_observation_refuses_redecoding() {
    let plan = contract::compile(include_str!("../tests/support/state-records.contract")).unwrap();
    let ty = plan
        .slots
        .iter()
        .find(|s| plan.str(s.name) == "rows")
        .unwrap()
        .ty;
    let row = r#"["Ready",1,["start"]]"#;
    for count in [8, 64] {
        let input = format!("[{}]", vec![row; count].join(","));
        let limit = input.len();
        let read = |passes| {
            let mut bytes = 0;
            let started = Instant::now();
            for _ in 0..passes {
                let value = persist::decode_observed(&plan, ty, &input, |n| bytes += n).unwrap();
                let Value::List(items) = value else {
                    panic!("expected list")
                };
                assert_eq!(items.len(), count);
                assert!(items.iter().all(|item| matches!(item, Value::Record(_))));
            }
            eprintln!(
                "{count} rows, {passes} reads: {bytes}/{limit} bytes, {:?}",
                started.elapsed()
            );
            if bytes <= limit {
                Ok(bytes)
            } else {
                Err(bytes)
            }
        };
        assert_eq!(read(1), Ok(limit));
        assert_eq!(read(2), Err(2 * limit));
    }
}

#[test]
fn the_cursor_refuses_bytes_values_and_depth_over_the_observation_limits() {
    use exact_plan::{builder::PlanBuilder, TypeKind};

    let mut builder = PlanBuilder::new(0, 0);
    let string = builder.primitive(TypeKind::String);
    let number = builder.primitive(TypeKind::Number);
    let list = builder.list(number);
    let nested = (0..32).fold(number, |ty, _| builder.option(ty));
    let deeper = builder.option(nested);
    let plan = builder.finish().unwrap();
    let decode = |ty, text: &str| persist::decode_observed(&plan, ty, text, |_| {});
    let bytes = 2 * 1024 * 1024;
    let text = |length: usize| format!("\"{}\"", "x".repeat(length - 2));
    assert!(decode(string, &text(bytes)).is_some());
    assert!(decode(string, &text(bytes + 1)).is_none());
    let numbers = |length: usize| format!("[{}0]", "0,".repeat(length - 1));
    assert!(decode(list, &numbers(65_535)).is_some());
    assert!(decode(list, &numbers(65_536)).is_none());
    assert!(decode(nested, "1").is_some());
    assert!(decode(deeper, "1").is_none());
}

#[test]
fn observed_state_refuses_a_list_above_its_declared_maximum() {
    let plan = contract::compile(
        r#"type Group = {
  items: number[2],
}
component App:
  state rows: Group[2] = []
  derive ready = sum(rows.map(row => row.items.map(x => 0).length)) == 2
  view:
    text ready.toString()
"#,
    )
    .unwrap()
    .encode();
    let names = vec!["ready".into()];
    let paths = vec!["rows".into()];
    let read = |text: &str| observed(&plan, &names, &paths, &[text.into()]);
    assert_eq!(read("[[[1,2]]]").unwrap(), ["true"]);
    for oversized in ["[[[1,2,3]]]", "[[[1]],[[2]],[[3]]]"] {
        assert!(read(oversized)
            .unwrap_err()
            .contains("for `rows` does not decode"));
    }
}

#[test]
fn state_waits_name_the_resource_behind_a_page_status() {
    let bytes = contract::compile(
        r#"component App:
  resource feed = read(cursor)
    pages cursor: string
    next page => some(page)
    limit 3
    as shape string
  derive available = hasMore(feed)
  derive full = capped(feed)
  derive loading = pendingMore(feed)
  derive error = failedMore(feed)
  derive detail = failureMore(feed)
  view:
    text feed.length.toString()
"#,
    )
    .unwrap()
    .encode();
    for name in ["available", "full", "loading", "error", "detail"] {
        let reason = paths(&bytes, &[name.into()]).unwrap_err();
        assert!(reason.contains("`feed` is a resource"), "{name}: {reason}");
    }
}
