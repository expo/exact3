#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    Source,
    Call,
    Fetch,
    Graphql,
    Route,
    Mutation,
    CatalogueFetch,
    CatalogueRoute,
    CatalogueMutation,
    /// Notes and the plans shaped like it: a list at `/`, a note at `/notes/:id`.
    CatalogueNotes,
    CatalogueNotesMutation,
}

impl Kind {
    pub fn calls(self) -> bool {
        matches!(self, Self::Source | Self::Call)
    }
}

pub(super) struct Fixture {
    pub name: String,
    pub plan: Plan,
    pub kind: Kind,
}

const CALL: &str = r#"
component App
  state q = "start"
  state showing = true
  resource first = readFirst(q) when showing as shape number else empty()
  resource second = readSecond() as shape number
  action edit
    q = "next"
  action hide
    showing = false
  action refreshFirst
    refresh first
  view
    column
      text `${first} ${pending(first)} ${failed(first)}` testId="first"
      text `${second} ${pending(second)}` testId="second"
      button "Edit" press=edit testId="edit"
      button "Hide" press=hide testId="hide"
      button "Refresh" press=refreshFirst testId="refresh"
"#;

const SHAPE: &str = r#"shape Item
  name: string
  note: option<string>

shape Answer
  item: Item
  count: number

source readFirst(q: string) as shape Answer
  url "https://data.example.test/items/{q}"
  header "X-Query" "read-{q}"

source readSecond() as shape Answer
  url "https://data.example.test/items"
"#;

const FETCH: &str = r#"
component App
  state q = "start / +"
  state showing = true
  resource first = readFirst(q) when showing as shape Answer else empty(count=8)
  resource second = readSecond() as shape Answer
  action edit
    q = "next / +"
  action hide
    showing = false
  action refreshFirst
    refresh first
  view
    column
      text `${first.item.name} ${first.count} ${pending(first)} ${failed(first)}` testId="first"
      text `${second.count} ${pending(second)}` testId="second"
      button "Edit" press=edit testId="edit"
      button "Hide" press=hide testId="hide"
      button "Refresh" press=refreshFirst testId="refresh"
"#;

fn fixture(name: &str, source: &str, kind: Kind) -> Fixture {
    let source = source
        .lines()
        .map(|line| {
            if line.trim_start().starts_with("button ") && !line.contains(" width=") {
                format!("{line} width=96")
            } else {
                line.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    let plan = contract::compile(&source).unwrap_or_else(|e| panic!("{name}: {e:?}\n{source}"));
    let plan = Plan::decode(&plan.encode()).unwrap();
    assert_eq!(
        plan.resources.len(),
        if kind == Kind::Route { 3 } else { 2 }
    );
    Fixture {
        name: name.into(),
        plan,
        kind,
    }
}

pub(super) fn fixtures() -> Vec<Fixture> {
    let mut out = vec![
        fixture(
            "source-slice",
            &CALL
                .replace("  action refreshFirst\n    refresh first\n", "")
                .replace(
                    "      button \"Refresh\" press=refreshFirst testId=\"refresh\"\n",
                    "",
                )
                .replace(" testId=\"edit\"", " testId=\"edit\" width=96")
                .replace(" testId=\"hide\"", " testId=\"hide\" width=96"),
            Kind::Source,
        ),
        fixture("app-source", CALL, Kind::Call),
        fixture("state-arguments", &format!("{SHAPE}{FETCH}"), Kind::Fetch),
        fixture(
            "declared-graphql",
            include_str!("../../../../core-plan/tests/fixtures/declared-source.contract"),
            Kind::Graphql,
        ),
        fixture(
            "same-http-request",
            &format!("{SHAPE}{FETCH}")
                .replace("items/{q}", "items/shared")
                .replace("read-{q}", "read-shared"),
            Kind::Fetch,
        ),
    ];
    let routed = FETCH
        .replacen(
            "component App\n",
            r#"component App
  derive routeId = top(nav).name == "item" ? top(nav).params.id : ""
  resource routed = readFirst(routeId) when routeId != "" as shape Answer
"#,
            1,
        )
        .replace(
            "      text `${second.count}",
            "      text `${routed.count}` testId=\"route\"\n      text `${second.count}",
        );
    out.push(fixture(
        "route-arguments",
        &format!("routes nav\n  home \"/\"\n    item \"/item/:id\"\n\n{SHAPE}{routed}"),
        Kind::Route,
    ));
    for (method, body) in [
        ("GET", ""),
        ("POST", "  body json\n"),
        ("PUT", "  body json\n"),
        ("PATCH", "  body json\n"),
        ("DELETE", ""),
    ] {
        for (mode, clause) in [
            ("newest", ""),
            ("queue", " queue"),
            ("parallel", " parallel"),
        ] {
            for refresh in ["", " refreshes first, second"] {
                let (twice, twice_button) = if mode == "newest" {
                    ("", "")
                } else {
                    (
                        r#"  action sendTwice
    send saved = save(q)
    send saved = save("second /")
"#,
                        r#"      button "Send twice" press=sendTwice testId="send-twice"
"#,
                    )
                };
                let source = format!(
                    "{SHAPE}\nsource save(q: string) as shape Answer\n  url \"https://data.example.test/saved/{{q}}\"\n  method \"{method}\"\n{body}\n{}",
                    FETCH.replacen("  action edit\n", &format!(
                        "  mutation saved as shape Answer{clause}{refresh}\n  action sendOne\n    send saved = save(q)\n{twice}  action edit\n"
                    ), 1).replace("      button \"Edit\"", &format!("      button \"Send\" press=sendOne testId=\"send\"\n{twice_button}      text `${{pending(saved)}} ${{failed(saved)}}` testId=\"saved\"\n      button \"Edit\""))
                );
                let name = format!(
                    "{}/{mode}/{}",
                    method.to_ascii_lowercase(),
                    if refresh.is_empty() {
                        "keep"
                    } else {
                        "refresh"
                    }
                );
                out.push(fixture(&name, &source, Kind::Mutation));
                if method == "POST" && mode == "parallel" && !refresh.is_empty() {
                    let shared = source
                        .replace("  action sendOne\n", "  mutation secondSave as shape Answer refreshes second\n  action sendOther\n    send secondSave = save(q)\n  action sendOne\n")
                        .replace("      button \"Send\"", "      button \"Send other\" press=sendOther testId=\"send-other\"\n      button \"Send\"");
                    out.push(fixture(
                        "mutations-sharing-a-refresh",
                        &shared,
                        Kind::Mutation,
                    ));
                }
            }
        }
    }
    out
}

pub(super) fn catalogue() -> Vec<Fixture> {
    let apps = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps");
    super::ledger::plan_census()
        .lines()
        .filter_map(|line| {
            let mut fields = line.split('\t');
            if fields.next()? != "plan" {
                return None;
            }
            let (app, entry) = (fields.next()?, fields.next()?);
            if fields.next()? != "0" {
                return None;
            }
            let plan = super::ledger::compile_entry(&apps, app, entry);
            if plan.routes.is_empty()
                && (plan.sources.is_empty()
                    || (plan.fetches.is_empty()
                        && plan
                            .sources
                            .iter()
                            .all(|s| plan.str(s.name) == "exactViewport")))
            {
                return None;
            }
            let notes = plan
                .routes
                .iter()
                .any(|r| plan.str(r.pattern) == "/notes/:id");
            let kind = if notes && plan.mutations.is_empty() {
                Kind::CatalogueNotes
            } else if notes {
                Kind::CatalogueNotesMutation
            } else if !plan.mutations.is_empty() {
                Kind::CatalogueMutation
            } else if plan.routes.is_empty() {
                Kind::CatalogueFetch
            } else {
                Kind::CatalogueRoute
            };
            Some(Fixture {
                name: format!("{app}/{entry}"),
                plan,
                kind,
            })
        })
        .collect()
}
