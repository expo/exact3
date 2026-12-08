use crate::expr::Helper;

fn calls_and_declarations(script: &str, fixture: &str) -> Vec<String> {
    let mut missing = Vec::new();
    for name in Helper::ALL
        .into_iter()
        .filter_map(name)
        .chain(["urlEncode", "$dataObject"])
    {
        if !script.contains(&format!("{name}(")) {
            missing.push(format!("{fixture}: expected a call to {name}"));
        }
        if !script.contains(&format!("const {name}="))
            && !script.contains(&format!("function {name}("))
        {
            missing.push(format!("{fixture}: no definition for {name}"));
        }
    }
    missing
}

fn name(helper: Helper) -> Option<&'static str> {
    Some(match helper {
        Helper::Equal => "equal",
        Helper::Slice => "$slice",
        Helper::Number => "$num",
        Helper::Parsed => "$parsed",
        Helper::Fixed => "$fixed",
        Helper::Range => "$range",
        Helper::Time => "$time",
        Helper::Sort => "$sort",
        Helper::Data => "$dataValue",
        Helper::StringExtent
        | Helper::CheckedConcat
        | Helper::CheckedText
        | Helper::CheckedJoin
        | Helper::CheckedList
        | Helper::RangeLimit
        | Helper::Finite
        | Helper::I53
        | Helper::FloatToInt
        | Helper::ScalarToUtf16
        | Helper::Utf16ToScalar
        | Helper::SliceScalars
        | Helper::Clamp
        | Helper::UnicodeCmp
        | Helper::JsonIntScan => return None,
    })
}

#[test]
fn generated_dataset_expressions_carry_their_helpers() {
    let cases = Helper::ALL
        .into_iter()
        .filter_map(|helper| {
            Some(match helper {
                Helper::Equal => r#"( [count] == [1] ? "one" : "many" )"#,
                Helper::Slice => "slug.slice(0, 1)",
                Helper::Number => "parseNumber(slug)",
                Helper::Parsed => "parseNumber(Row(text=slug).text)",
                Helper::Fixed => "count.toFixed(2)",
                Helper::Range => "range(count).length",
                Helper::Time => r#"formatTime(count, 60, "short")"#,
                Helper::Sort => "sortBy([count, 1], x => x).length",
                Helper::Data => "slug",
                Helper::StringExtent
                | Helper::CheckedConcat
                | Helper::CheckedText
                | Helper::CheckedJoin
                | Helper::CheckedList
                | Helper::RangeLimit
                | Helper::Finite
                | Helper::I53
                | Helper::FloatToInt
                | Helper::ScalarToUtf16
                | Helper::Utf16ToScalar
                | Helper::SliceScalars
                | Helper::Clamp
                | Helper::UnicodeCmp
                | Helper::JsonIntScan => return None,
            })
        })
        .collect::<Vec<_>>();
    let fields = cases
        .iter()
        .enumerate()
        .map(|(index, expression)| format!("data-word{index}={expression}"))
        .collect::<Vec<_>>()
        .join(" ");
    let mut words = (0..cases.len())
        .map(|i| format!("word{i}"))
        .collect::<Vec<_>>();
    words.push("segment".into());
    let source = format!(
        r#"routes nav
  tab home "/" render=build

shape Row
  text: string

component App
  state count = 1
  state slug = "old"
  action change
    count = 2
    slug = "with space"
  view
    main
      button press=change
        text "Change"
      section {fields} data-segment=encodeRouteSegment(slug)
"#
    );
    let mut failures = Vec::new();
    for development in [false, true] {
        let label = format!("development={development}");
        let (_dir, mut request) = crate::regressions_tests::fixture(&source);
        request.development = development;
        let manifest = serde_json::json!({
            "name": "Expression helpers",
            "app": {"id": "dev.exact.fixture.data-helpers", "name": "Expression helpers"},
            "data": words,
        });
        std::fs::write(request.app.join("app.json"), manifest.to_string()).unwrap();
        let result = crate::build(&request);
        assert_eq!(result.exit_code, 0, "{label}: {:?}", result.findings);
        let html = std::fs::read_to_string(request.out.join("index.html")).unwrap();
        let scripts = html
            .split("<script")
            .skip(1)
            .filter_map(|part| {
                let (attributes, rest) = part.split_once('>')?;
                (!attributes.contains("application/json"))
                    .then(|| rest.split_once("</script>").unwrap().0)
            })
            .filter(|script| script.contains("$dataValue("))
            .collect::<Vec<_>>();
        assert_eq!(
            scripts.len(),
            1,
            "{label}: one script evaluates the generated dataset"
        );
        let script = scripts[0];
        failures.extend(calls_and_declarations(script, &label));
        let binding = "const urlEncode=";
        assert_eq!(
            script.matches(binding).count(),
            1,
            "{label}: seed reaches the encoder"
        );
        let seeded = script.replacen(binding, "const unusedEncode=", 1);
        assert!(calls_and_declarations(&seeded, &label)
            .iter()
            .any(|why| why.ends_with("no definition for urlEncode")));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
