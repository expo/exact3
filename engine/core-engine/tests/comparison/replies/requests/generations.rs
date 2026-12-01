use super::*;

const STATE: &str = r#"component App
  state mode = "a"
  action set(v: string)
    mode = v
  view
    column
      text "set" input=set testId="set"
"#;
const ARMS: &str = r#"      if mode == "a"
        text "A"
      if mode == "b"
        text "B"
      if mode == "c"
        text "C" testId="last"
"#;
const OPTION: &str = r#"      if mode != "empty"
        match (mode == "a" ? some(mode) : none)
          case some(v)
            text v
          case none
            text "other"
"#;
const KEYED: &str = r#"      for id in (mode == "empty" ? [] : (mode == "both" ? ["a","b"] : [mode])) key=id
        text id
"#;
const ROUTE: &str = r#"routes nav
  home "/"
  item "/b"
  info "/c"
  blank "/empty"
component App
  view
    column
      text "stable"
      if top(nav).name == "home"
        text "A"
      if top(nav).name == "item"
        text "B"
      if top(nav).name == "info"
        text "C"
"#;

fn generations(receipt: &Receipt) -> Vec<(u32, u64)> {
    receipt
        .scene
        .scene
        .properties
        .iter()
        .filter_map(|((id, field), value)| {
            (field == "generation").then(|| (*id, value.as_u64().unwrap()))
        })
        .collect()
}

#[test]
fn consecutive_arm_switches_publish_each_generation() {
    let f = fixture(&format!("{STATE}{ARMS}"));
    let (a, b) = hosts(&f.plan, false).unwrap();
    let mut core = Carrier::new(a, Calls::take_calls);
    let mut current = Carrier::new(b, |_| Vec::new());
    let mut observed = Vec::new();
    for input in [
        Input::Open("/"),
        Input::Type("set", "b"),
        Input::Type("set", "c"),
    ] {
        let a = generations(&step(&mut core, input.clone()));
        let b = generations(&step(&mut current, input.clone()));
        println!("{input:?} core {a:?}, current {b:?}");
        observed.push((a, b));
    }
    assert!(observed.iter().all(|(a, b)| a == b), "{observed:?}");
    assert_eq!(
        observed
            .iter()
            .map(|(a, _)| a.last().unwrap().1)
            .collect::<Vec<_>>(),
        [1, 1, 2]
    );
}

#[test]
fn drawn_mount_sequences_agree_after_every_turn_and_take() {
    let mut failures = Vec::new();
    for (name, source, values) in [
        ("if", format!("{STATE}{ARMS}"), ["a", "b", "c", "empty"]),
        (
            "option",
            format!("{STATE}{OPTION}"),
            ["a", "b", "c", "empty"],
        ),
        (
            "keyed",
            format!("{STATE}{KEYED}"),
            ["a", "b", "both", "empty"],
        ),
        ("route", ROUTE.into(), ["/", "/b", "/c", "/empty"]),
    ] {
        let f = fixture(&source);
        let mut count = 0;
        let mut shortest = None;
        for x in values {
            for y in values {
                for z in values {
                    let (a, b) = hosts(&f.plan, false).unwrap();
                    let mut core = Carrier::new(a, Calls::take_calls);
                    let mut current = Carrier::new(b, |_| Vec::new());
                    let edits = [x, y, z].map(|v| {
                        if name == "route" {
                            Input::Open(v)
                        } else {
                            Input::Type("set", v)
                        }
                    });
                    let mut first = None;
                    for (n, input) in std::iter::once(Input::Open("/")).chain(edits).enumerate() {
                        let a = step(&mut core, input.clone());
                        let b = step(&mut current, input.clone());
                        let left = generations(&a);
                        let right = generations(&b);
                        if (left != right || a.scene.published != b.scene.published)
                            && first.is_none()
                        {
                            first = Some((
                                n,
                                format!("{:?}: core {left:?}, current {right:?}", &[x, y, z][..n]),
                            ));
                        }
                    }
                    if let Some(first) = first {
                        count += 1;
                        if shortest
                            .as_ref()
                            .is_none_or(|s: &(usize, String)| s.0 > first.0)
                        {
                            shortest = Some(first);
                        }
                    }
                }
            }
        }
        println!("{name}: {count}/64 differ, shortest {shortest:?}");
        if count > 0 {
            failures.push((name, count, shortest));
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
}
