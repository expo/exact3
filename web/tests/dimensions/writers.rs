pub(super) fn fixtures() -> impl Iterator<Item = (&'static str, String)> {
    let endpoints = r#"source reply() -> bool[]:
  url "https://dimensions.example/reply"
source sendReply() -> bool:
  url "https://dimensions.example/reply"
  method "POST"

"#;
    [
        ("handler", "", "  state wide = false\n  action start:\n    wide = true\n", "wide"),
        (
            "timer", "",
            "  state wide = false\n  state armed = false\n  action start:\n    armed = true\n  action widen:\n    wide = true\n  task reveal when armed:\n    after(20, widen)\n",
            "wide",
        ),
        (
            "continuation", endpoints,
            "  state wide = false\n  mutation saved as shape bool then widen\n  action start:\n    send saved = sendReply()\n  action widen:\n    wide = true\n",
            "wide",
        ),
        (
            "result", endpoints,
            "  mutation saved as shape bool\n  action start:\n    send saved = sendReply()\n",
            "(match saved { case some(value) => value, case none => false })",
        ),
        (
            "resource", endpoints,
            "  state armed = false\n  resource answer = reply() when armed as shape bool[] else empty()\n  action start:\n    armed = true\n",
            "(answer.length > 0)",
        ),
    ]
    .into_iter()
    .map(|(kind, sources, program, read)| {
        let source = format!(
            r#"{sources}component Dimensions:
{program}  view:
    column testId="holder":
      button press=start testId="start":
        text "Start"
      text `${{{read}}}` testId="state"
      box testId="length" width=({read} ? "60px" : "30px")
"#
        );
        (kind, source)
    })
}
