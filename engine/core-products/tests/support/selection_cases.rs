// Each pair differs in the one capability its added binding or declaration needs.
// The first source includes the fragment, the second omits or replaces it.
pub const CASES: &[(&str, &str, &str, &str)] = &[
    (
        "route-colour",
        r#"routes nav:
  tab home "/"
  tab cart "/cart"
  notfound

component App:
  action cart:
    nav = select(nav, "cart")
  action home:
    nav = select(nav, "home")
  view:
    column:
      text (top(nav).name) color=(top(nav).name == "home" ? "light-dark(#111, #eee)" : "light-dark(#222, #ddd)") testId="name"
      button "Cart" press=cart testId="cart"
      button "Home" press=home testId="home"
"#,
        r#"top(nav).name == "home""#,
        "true",
    ),
    (
        "prefix-rows",
        include_str!("../../../core-plan/tests/fixtures/prefix-rows.contract"),
        "code.startsWith(typed)",
        "code == typed",
    ),
    ("caption", "component App:\n  view:\n    view direction=\"rtl\":\n      button:\n        text \"Save\" text-align=\"center\"\n", " direction=\"rtl\"", ""),
    ("columns", "component App\n  view\n    text \"A\" testId=\"a\" disabled=true\n", " disabled=true", ""),
    ("schedule", "component App\n  mutation answer as shape number queue\n  action ask\n    send answer = read(7)\n  view\n    button \"Ask\" press=ask testId=\"apply\"\n", " queue", ""),
    ("state", "component App\n  state a = \"A\"\n  view\n    text a\n", "  state a = \"A\"\n  view\n    text a", "  view\n    text \"A\""),
    ("styles", "component App\n  view\n    text \"A\" width=80\n", " width=80", ""),
    ("hidden-text", "component App\n  view\n    text \"A\" font-size=16 visibility=\"hidden\"\n", " visibility=\"hidden\"", ""),
    ("binding", "component App\n  state a = 40\n  action resize\n    a = 50\n  view\n    button \"Size\" press=resize testId=\"apply\" width=a\n", "width=a", "width=40"),
    (
        "display-toggle",
        include_str!("../../../core-plan/tests/fixtures/display-toggle.contract"),
        r#"(shown == "flex" ? "none" : "flex")"#,
        r#""none""#,
    ),
    ("paint", "component App\n  view\n    view width=80 background-color=\"red\"\n", " background-color=\"red\"", ""),
    ("root-font", "component App\n  state on = false\n  action size\n    on = !on\n    setRootFontSize(\"135%\")\n  view\n    column font-size=10\n      text \"Label\" width=\"2rem\"\n      button \"Size\" press=size testId=\"apply\"\n", "    setRootFontSize(\"135%\")\n", ""),
    ("borders", "component App\n  view\n    view width=80 border-top-width=2 border-top-style=\"solid\"\n", " border-top-style=\"solid\"", ""),
    ("words", "component App\n  view\n    text \"A\" testId=\"a\" role=\"status\"\n", " role=\"status\"", ""),
    ("lists", "component App\n  view\n    list listStyle=\"none\" height=64 testId=\"port\"\n      text \"A\" role=\"status\"\n", "list listStyle=\"none\"", "scroll appearance=\"none\""),
    ("button-frame", "component App\n  state a = \"x\"\n  action go\n    a = a\n  view\n    view\n      button \"Go\" press=go\n      button press=go appearance=\"none\"\n        text \"go\"\n", "      button press=go appearance=\"none\"\n        text \"go\"\n", ""),
    // Keep literal order so only the display expression changes its bytecode.
    (
        "optional-display",
        include_str!("../../../core-plan/tests/fixtures/optional-display.contract"),
        r#"(match fixed { case some(h) => "flex", case none => "none" })"#,
        r#"(fixed != none ? "flex" : "none")"#,
    ),
    ("flex", "component App\n  view\n    view display=\"flex\" width=80\n      view height=4\n", "flex", "block"),
    ("grid", "component App\n  view\n    view display=\"grid\" width=80\n      view height=4\n", "grid", "block"),
    (
        "grid-choice-only",
        "component App:\n  state wide = false\n  view:\n    view display=\"grid\" grid-template-columns=(wide ? \"1fr 1fr\" : \"1fr\"):\n      view height=4\n",
        "1fr 1fr",
        "2fr 1fr",
    ),
    (
        "grid-between",
        r#"component App:
  state shown = true
  state wide = false
  state panel = "flex"
  action flip:
    panel = (panel == "flex" ? "none" : "flex")
  action toggle:
    wide = !wide
  view:
    view:
      if shown:
        view height=2
      view display=panel height=24
      view:
        view display="grid" width=100 grid-template-columns=(wide ? "1fr 1fr" : "1fr"):
          view height=4
          view height=4
      if shown:
        view height=2
      button "Flip" press=flip testId="flip"
      button "Move" press=toggle testId="apply"
"#,
        "!wide",
        "wide",
    ),
    (
        "grid-region",
        r#"component App:
  state shown = true
  state wide = false
  action toggle:
    wide = !wide
  view:
    view:
      if shown:
        view display="grid" width=100 grid-template-columns=(wide ? "1fr 1fr" : "1fr"):
          view height=4
          view height=4
      button "Move" press=toggle testId="apply"
"#,
        "!wide",
        "wide",
    ),
    (
        "grid-columns",
        include_str!("../../../core-plan/tests/fixtures/grid-columns.contract"),
        "100px 60px",
        "80px 80px",
    ),
    (
        "grid-lines",
        include_str!("../../../core-plan/tests/fixtures/grid-lines.contract"),
        "grid-column=(right ? 2 : 1)",
        "grid-column=(right ? 3 : 1)",
    ),
    (
        "viewport-minima",
        "component App\n  view\n    view width=\"100%\" height=\"100%\" min-width=0 min-height=0\n      view position=\"absolute\" right=0 bottom=0 width=20 height=20\n",
        " min-width=0 min-height=0",
        "",
    ),
    ("style-value", "component App\n  view\n    view background-color=\"blue\"\n", "blue", "red"),
    ("body", "component App\n  state a = \"x\"\n  action go\n    a = a\n  view\n    text a.toUpperCase()\n", "toUpperCase", "toLowerCase"),
    (
        "display-prefix-suffix",
        include_str!("../../../core-plan/tests/fixtures/display-prefix-suffix.contract"),
        "startsWith",
        "endsWith",
    ),
    (
        "display-includes",
        r#"component App:
  state filter = "friends"
  action toggle:
    filter = (filter == "friends" ? "work" : "friends")
  view:
    column:
      view height=24 display=(filter.includes("friend") ? "flex" : "none")
      button "Toggle" press=toggle testId="apply"
"#,
        "filter.includes",
        "!filter.includes",
    ),
    ("routes", "routes nav\n  tab home \"/\" render=build\n\ncomponent App\n  state a = \"x\"\n  action go\n    a = a\n  view\n    text a\n", "routes nav\n  tab home \"/\" render=build\n\n", ""),
    ("clips", "component App\n  view\n    scroll height=40\n      view height=100\n", "scroll", "view"),
    ("theme", "component App\n  view\n    text \"A\" color=\"ink\"\n", "color=\"ink\"", "color=\"#123456\""),
    ("regions", "component App:\n  state on = true\n  action flip:\n    on = !on\n  view:\n    view:\n      if on:\n        text \"shown\"\n", "      if on:\n        text", "      text"),
    ("kept", "component App\n  state rows = [\"a\", \"b\"]\n  action add\n    rows = [\"c\", \"a\", \"b\"]\n  view\n    view\n      for row in rows key=row\n        text row\n", "      for row in rows key=row\n        text row", "      if true\n        text \"a\""),
    ("data", "component App\n  resource answer = read() as shape number\n  state a = \"x\"\n  action go\n    a = a\n  view\n    text a\n", "  resource answer = read() as shape number\n", ""),
    ("fetch", "source read() -> number:\n  url \"https://source.example/answer\"\n\ncomponent App:\n  resource answer = read() as shape number\n  view:\n    text \"${answer}\"\n", "source read() -> number:\n  url \"https://source.example/answer\"\n\n", ""),
    ("send", "component App\n  state sent = false\n  resource item = load() as shape number\n  mutation answer as shape number\n  action ask\n    send answer = read(7)\n  view\n    column\n      button \"Send\" press=ask testId=\"apply\"\n      text \"${item}\"\n", "    send answer = read(7)", "    sent = true"),
    ("call-send", "component App\n  mutation answer as shape number\n  action ask\n    send answer = read(7)\n  view\n    column\n      button \"Send\" press=ask testId=\"apply\"\n      text \"go\"\n", "component App", "source read(n: number) as shape number\n  url \"https://source.example/{n}\"\n\ncomponent App"),
    ("baked", "component App\n  view\n    view width=\"0.875em\" background-color=\"red\"\n", "width=\"0.875em\"", "width=40"),
    ("bound-paint", "component App\n  state a = \"x\"\n  action go\n    a = (a == \"x\" ? \"y\" : \"x\")\n  view\n    column\n      button \"Edit\" press=go testId=\"apply\"\n      view width=(a == \"x\" ? 20 : 40) background-color=(a == \"x\" ? \"red\" : \"blue\")\n", "background-color=(a == \"x\" ? \"red\" : \"blue\")", "background-color=\"red\""),
    ("bound-box", "component App\n  state a = \"x\"\n  action go\n    a = (a == \"x\" ? \"y\" : \"x\")\n  view\n    column\n      button \"Edit\" press=go testId=\"apply\"\n      view width=(a == \"x\" ? 20 : 40) background-color=(a == \"x\" ? \"red\" : \"blue\")\n", "width=(a == \"x\" ? 20 : 40)", "width=20"),
    ("bound-value", "component App\n  state a = \"x\"\n  action go\n    a = (a == \"x\" ? \"y\" : \"x\")\n  view\n    column\n      button \"Edit\" press=go testId=\"apply\"\n      view background-color=(a == \"x\" ? \"red\" : \"blue\")\n", "\"blue\"", "\"green\""),
    (
        "display-empty",
        r#"component App:
  state query = " "
  action edit:
    query = (query == " " ? "train" : " ")
  view:
    column:
      view height=24 display=(query.trim().isEmpty() ? "flex" : "none")
      button "Edit" press=edit testId="apply"
"#,
        "query.trim()",
        "query",
    ),
    ("metric", "component App\n  view\n    view width=\"1.125em\" margin-left=\"0.875em\"\n", "margin-left=\"0.875em\"", "margin-left=3"),
    ("edge-binding", "component App:\n  state a = true\n  action flip:\n    a = !a\n  view:\n    column:\n      button \"Edit\" press=flip testId=\"apply\"\n      view width=(a ? 20 : 40) border-top-width=(a ? 2 : 4) border-top-style=\"solid\"\n", "border-top-width=(a ? 2 : 4)", "border-top-width=2"),
    ("named", "component App\n  view\n    text \"A\" font-size=\"-exact-title1\"\n", "\"-exact-title1\"", "27"),
    ("fixed-paint", "component App\n  view\n    view width=\"0.875em\" background-color=\"red\"\n", " background-color=\"red\"", ""),
];
