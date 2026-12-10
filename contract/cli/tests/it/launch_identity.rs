//! A resource whose identifying arguments change every launch (LLP 1027.005):
//! its kept answer can never be shown, and the warning names the `with` repair.

use super::warnings::warned;

#[test]
fn an_identifying_argument_of_the_launch_is_named_with_with() {
    let library = |call: &str| {
        format!("shape Time\n  epochAtZero: number\n  seed: number\n  utcOffset: number\nshape Library\n  ready: bool\nfn start(t: Time): number = t.epochAtZero\ncomponent App\n  resource time = exactTime() as shape Time\n  resource recording = saved() as shape Time\n  derive origin = time.epochAtZero\n  derive clock = time\n  state minute = 0\n  derive now = time.epochAtZero + minute * 60000\n  state since = 0\n  resource lib = {call} as shape Library\n  action begin\n    if minute > 0\n      since = time.epochAtZero\n  view\n    button \"x\" press=begin\n")
    };
    const KEPT: &str = "the source receives it where it did";
    const MOVED: &str = "so change `library`'s parameters to that order too";
    for (call, said, declaration, order) in [
        (
            "library(time.epochAtZero)",
            "time.epochAtZero",
            "library() with time.epochAtZero",
            KEPT,
        ),
        (
            "library(time.seed)",
            "time.seed",
            "library() with time.seed",
            KEPT,
        ),
        ("library(origin)", "origin", "library() with origin", KEPT),
        (
            "library(start(time))",
            "start(time)",
            "library() with start(time)",
            KEPT,
        ),
        ("library(since)", "since", "library() with since", KEPT),
        // Equal to the epoch at launch, as the runner finds it: `minute`
        // starts at 0 (the Linear Port's `now`).
        ("library(now)", "now", "library() with now", KEPT),
        (
            "library(time.epochAtZero + minute)",
            "…",
            "library() with …",
            KEPT,
        ),
        ("library([time.seed])", "…", "library() with …", KEPT),
        (
            "library(clock.seed)",
            "clock.seed",
            "library() with clock.seed",
            KEPT,
        ),
        (
            "library(minute, time.epochAtZero)",
            "time.epochAtZero",
            "library(minute) with time.epochAtZero",
            KEPT,
        ),
        (
            "library(time.epochAtZero) with minute",
            "time.epochAtZero",
            "library() with time.epochAtZero, minute",
            KEPT,
        ),
        (
            "library(time.epochAtZero, minute, \"all\")",
            "time.epochAtZero",
            "library(minute, \"all\") with time.epochAtZero",
            MOVED,
        ),
    ] {
        let (result, warnings) = contract::compile_warned(&library(call));
        result.unwrap();
        let ids: Vec<_> = warnings
            .iter()
            .map(|w| (w.id.as_str(), w.span.line))
            .collect();
        assert_eq!(ids, [("lower-resource-launch-identity", 16)], "{call}");
        let message = &warnings[0].message;
        assert!(
            message.contains(&format!("because `{said}` changes every launch"))
                && message.contains(&format!("(`resource lib = {declaration}`)"))
                && message.contains(order),
            "{message}"
        );
    }
    // After `with`; a time made from the epoch that differs from it at
    // launch; what stays from one launch to the next; and a field of that
    // name on the app's own record.
    for call in [
        "library() with time.epochAtZero, time.seed",
        "library(time.epochAtZero + 60000)",
        "library(time.epochAtZero - minute * 0 + 1)",
        "library(time.utcOffset)",
        "library(minute)",
        "library(recording.epochAtZero)",
        "library(recording.seed)",
        "library(start(recording))",
    ] {
        assert_eq!(warned(&library(call)), [], "{call}");
    }
}

#[test]
fn keep_resource_gated_by_is_ok_or_not_pending_warns_1240_002() {
    let with_is_ok = "shape Item {
  title: string
}
api a {
  url \"https://api.example/items\"
  source list() -> Item[] {}
}
component App {
  resource items = a.list() else empty() keep
  view {
    column {
      if items is Ok {
        text(\"ready\")
      }
    }
  }
}
";
    let (res, warnings) = contract::compile_warned(with_is_ok);
    res.unwrap();
    assert!(
        warnings
            .iter()
            .any(|w| w.id == "lower-keep-gated-by-pending"),
        "expected lower-keep-gated-by-pending warning for `items is Ok`, got {warnings:?}"
    );

    let with_data_check = "shape Item {
  title: string
}
api a {
  url \"https://api.example/items\"
  source list() -> Item[] {}
}
component App {
  resource items = a.list() else empty() keep
  view {
    column {
      if items.length > 0 {
        text(\"ready\")
      }
    }
  }
}
";
    let (res, warnings) = contract::compile_warned(with_data_check);
    res.unwrap();
    assert!(
        !warnings
            .iter()
            .any(|w| w.id == "lower-keep-gated-by-pending"),
        "unexpected warning when rendering from kept data directly: {warnings:?}"
    );
}
