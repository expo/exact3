use super::{Design, SourceEdit, TokenEdit};
use crate::{census::Census, census_tests::collections, Build, ColdEntries};
use contract_syntax::{Expr, Lexer, Node, TokenKind};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

#[path = "ranges.rs"]
mod ranges;
use ranges::sites_after;

fn apps(dir: &Path, out: &mut Vec<PathBuf>) {
    if dir.join("app.json").is_file() && dir.join("app.contract").is_file() {
        out.push(dir.into());
    }
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() && path.file_name().unwrap() != ".exact" {
            apps(&path, out);
        }
    }
}

fn copy(dir: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        if path.is_dir() {
            if entry.file_name() != ".exact" {
                copy(&path, &to.join(entry.file_name()));
            }
        } else if path.is_file() {
            fs::copy(path, to.join(entry.file_name())).unwrap();
        }
    }
}

#[derive(Clone, Copy)]
struct Kind {
    name: &'static str,
    property: &'static str,
    first: &'static str,
    second: &'static str,
    token: Option<&'static str>,
}

const KINDS: [Kind; 5] = [
    Kind {
        name: "opacity",
        property: "opacity",
        first: "0.97",
        second: "0.73",
        token: None,
    },
    Kind {
        name: "colour literal",
        property: "color",
        first: "#225588",
        second: "#a33528",
        token: None,
    },
    Kind {
        name: "shadow literal",
        property: "box-shadow",
        first: "0 2px 4px #225588",
        second: "0 3px 5px #a33528",
        token: None,
    },
    Kind {
        name: "fixed colour token",
        property: "color",
        first: "#225588",
        second: "#a33528",
        token: Some("color"),
    },
    Kind {
        name: "fixed shadow token",
        property: "box-shadow",
        first: "0 2px 4px #225588",
        second: "0 3px 5px #a33528",
        token: Some("box-shadow"),
    },
];
const TOKEN: &str = "paint.corpus-probe";
const TARGET: &str = "generated-paint";

impl Kind {
    fn value(self, text: &str) -> String {
        if self.property == "opacity" {
            text.into()
        } else {
            format!("\"{text}\"")
        }
    }

    fn design(self, before: Option<&str>) -> Result<Option<String>, String> {
        let Some(kind) = self.token else {
            return Ok(before.map(str::to_owned));
        };
        let added = exact_forma::apply_all(
            before.unwrap_or("forma paint\n"),
            &[exact_forma::Op::AddToken {
                name: TOKEN.into(),
                kind: Some(kind.into()),
                value: self.first.into(),
                meta: if kind == "color" {
                    vec!["scheme=fixed".into()]
                } else {
                    vec![]
                },
                whens: vec![],
                comment: None,
                before: None,
            }],
            &contract_lower::forma_vocab(),
        )
        .map_err(|findings| format!("Add a fixed {kind} probe: {findings:?}"))?;
        Ok(Some(added.text))
    }
}

struct Paint {
    before: String,
    after: String,
    target: String,
}

fn candidates(source: &str, kind: Kind) -> Vec<Paint> {
    let Ok(file) = contract_syntax::parse(source) else {
        return Vec::new();
    };
    let mut view: Vec<_> = file
        .components
        .iter()
        .chain(&file.members)
        .flat_map(|c| Node::walk(&c.view))
        .collect();
    let mut ids = BTreeMap::new();
    for node in &view {
        if let Node::Element { attrs, .. } = node {
            for attr in attrs.iter().filter(|attr| attr.name == "testId") {
                if let Expr::Str(id, _) = &attr.value {
                    *ids.entry(id.as_str()).or_insert(0) += 1;
                }
            }
        }
    }
    assert!(!ids.contains_key(TARGET));
    view.sort_by_key(|node| !matches!(node, Node::Element { tag, .. } if tag == "text"));
    let offsets: Vec<_> = std::iter::once(0)
        .chain(source.match_indices('\n').map(|(index, _)| index + 1))
        .collect();
    view.into_iter()
        .filter_map(|node| {
            let Node::Element {
                tag, attrs, span, ..
            } = node
            else {
                return None;
            };
            if !matches!(
                tag.as_str(),
                "column" | "row" | "main" | "text" | "view" | "section" | "button"
            ) {
                return None;
            }
            let id = match attrs.iter().find(|a| a.name == "testId").map(|a| &a.value) {
                Some(Expr::Str(id, _)) if ids[id.as_str()] == 1 => Some(id.as_str()),
                Some(_) => return None,
                None => None,
            };
            let start = offsets[span.line as usize - 1];
            let line = source[start..].lines().next()?;
            let trimmed = line.trim_start();
            let tokens = Lexer::tokenize(trimmed, span.line).ok()?;
            if !matches!(&tokens.first()?.kind, TokenKind::Ident(name) if name == tag) {
                return None;
            }
            let last = tokens
                .iter()
                .rev()
                .find(|t| !matches!(t.kind, TokenKind::Newline | TokenKind::Eof))?;
            let header = &trimmed[..last.span.end_col as usize - 1];
            let head = header.strip_suffix(':').unwrap_or(header).trim_end();
            // Keep a block's colon and any trailing comment outside the attribute list.
            let (head, prefix, separator, suffix) = if head[tag.len()..].starts_with('(') {
                let list = head.strip_suffix(')')?.trim_end();
                let prefix = if list.ends_with(['(', ',']) { "" } else { ", " };
                (list, prefix, ", ", "")
            } else if header.ends_with(':') && head == tag {
                (head, "(", ", ", ")")
            } else {
                (head, " ", " ", "")
            };
            let at = start + line.len() - trimmed.len() + head.len();
            let row = attrs.iter().find(|a| a.name == kind.property);
            let start_value = kind.value(kind.token.map_or(kind.first, |_| TOKEN));
            let end_value = if kind.token.is_some() {
                start_value.clone()
            } else {
                kind.value(kind.second)
            };
            let write = |value: &str| {
                let mut result = source.to_owned();
                let mut add = Vec::new();
                if row.is_none() {
                    add.push(format!("{}={value}", kind.property));
                }
                if id.is_none() {
                    add.push(format!("testId=\"{TARGET}\""));
                }
                if !add.is_empty() {
                    result.insert_str(at, &format!("{prefix}{}{suffix}", add.join(separator)));
                }
                if let Some(row) = row {
                    let span = match &row.value {
                        Expr::Number(_, span) | Expr::Str(_, span) => span,
                        _ => return None,
                    };
                    let offset = offsets[span.line as usize - 1];
                    let end = offset + span.end_col as usize - 1;
                    if end > at {
                        return None;
                    }
                    result.replace_range(offset + span.col as usize - 1..end, value);
                }
                Some(result)
            };
            Some(Paint {
                before: write(&start_value)?,
                after: write(&end_value)?,
                target: id.unwrap_or(TARGET).into(),
            })
        })
        .take(16)
        .collect()
}

#[test]
fn paint_probes_fit_grouped_headers_and_bare_blocks() {
    let cases = candidates(
        "component App:\n  view:\n    column:\n      text(\"Shop\", opacity=0.5) // price\n",
        KINDS[0],
    );
    assert_eq!(cases.len(), 2);
    for case in cases {
        for s in [case.before, case.after] {
            contract::compile(&s).unwrap();
            assert!(s.contains(TARGET) && s.ends_with(" // price\n"));
        }
    }
}

enum Edit {
    Source(SourceEdit),
    Token(TokenEdit),
}

impl Edit {
    fn table(&self) -> &Value {
        match self {
            Self::Source(edit) => &edit.table,
            Self::Token(edit) => &edit.table,
        }
    }

    fn accept(self, design: &mut Design) -> Result<(), String> {
        match self {
            Self::Source(edit) => design.accept_source(edit),
            Self::Token(edit) => design.accept_token_edit(edit),
        }
    }

    fn fallback(&self) -> Option<&'static str> {
        match self {
            Self::Source(edit) => edit.fallback,
            Self::Token(edit) => edit.fallback,
        }
    }
}

fn build(census: &mut Census, app: &Path, out: &Path, development: bool) -> Result<Value, String> {
    let result = crate::build_for(
        &Build {
            app: app.into(),
            out: out.into(),
            development,
            fragment: None,
        },
        None,
        ColdEntries::Automatic,
        crate::drawing::Transport::Worker,
        // The probe reads inputs and compares files without using compressed sizes.
        crate::Measure::RawOnly,
        census,
    );
    if result.exit_code != 0 {
        return Err(result
            .findings
            .iter()
            .map(|d| d.message.as_str())
            .collect::<Vec<_>>()
            .join("; "));
    }
    Ok(result.receipt.input)
}

fn edit(design: &Design, kind: Kind, candidate: &Paint) -> Result<Edit, String> {
    if kind.token.is_some() {
        design
            .prepare_token_edit(TOKEN, kind.second)
            .map(Edit::Token)
    } else {
        design
            .prepare_source_edit(candidate.after.clone())
            .map(Edit::Source)
    }
}

fn styles_changed(before: &Value, after: &Value) -> Value {
    let before = before.as_object().unwrap();
    Value::Object(
        after
            .as_object()
            .unwrap()
            .iter()
            .filter(|(site, css)| before.get(*site) != Some(*css))
            .map(|(site, css)| (site.clone(), css.clone()))
            .collect(),
    )
}

fn compare(before: &Value, actual: &Value, full: &Value) -> Result<bool, &'static str> {
    let short = actual["sites"].is_object();
    let expected = if short {
        styles_changed(&before["styles"], &full["styles"])
    } else {
        full["styles"].clone()
    };
    if actual["styles"] != expected {
        return Err("node-style records differ");
    }
    let mut applied = before["styles"].as_object().unwrap().clone();
    applied.extend(actual["styles"].as_object().unwrap().clone());
    if Value::Object(applied) != full["styles"] {
        return Err("applied node-style records differ");
    }
    if sites_after(&before["sites"], &actual["sites"]) != full["sites"] {
        return Err("development site tables differ");
    }
    if actual["inputs_sha256"] != full["inputs_sha256"] {
        return Err("publication keys differ");
    }
    Ok(short)
}

fn trial(app: &Path, out: &Path, kind: Kind, candidate: &Paint) -> Result<Value, String> {
    let input = app.join("app.contract");
    fs::write(&input, &candidate.before).unwrap();
    let mut release = Census::default();
    build(&mut release, app, &out.join("release-before"), false)?;
    let target = format!(r#"data-testid="{}""#, candidate.target);
    if !release.route_cases.iter().any(|(_, file)| {
        fs::read_to_string(out.join("release-before").join(file))
            .is_ok_and(|html| html.contains(&target))
    }) {
        return Err("the generated declaration does not mount in any cold release document".into());
    }
    let mut fast = Design::read(app)?;
    let started = fast.publish(&out.join("live"));
    if started.exit_code != 0 {
        return Err(started
            .findings
            .iter()
            .map(|d| d.message.as_str())
            .collect::<Vec<_>>()
            .join("; "));
    }
    let mut full = fast.clone();
    full.paint = None;
    let before = full.prepare_source(&candidate.before)?;
    let oracle = edit(&full, kind, candidate);
    let actual = edit(&fast, kind, candidate);
    if let Err(error) = oracle {
        assert_eq!(
            actual.err().as_deref(),
            Some(error.as_str()),
            "full preparation refused but the short path disagreed"
        );
        return Err(error);
    }
    let oracle = oracle.unwrap();
    let actual = actual.unwrap_or_else(|reason| {
        panic!("full preparation accepted but the short path refused: {reason}")
    });
    let table = actual.table().clone();
    let fallback = actual.fallback();
    let full_table = oracle.table().clone();
    let short = compare(&before, &table, &full_table).unwrap();
    if styles_changed(&before["styles"], &full_table["styles"])
        .as_object()
        .unwrap()
        .is_empty()
    {
        return Err("the generated declaration has no development style reader".into());
    }
    actual.accept(&mut fast)?;
    oracle.accept(&mut full)?;
    assert_eq!(fast.source, full.source, "accepted Contract source");
    assert_eq!(fast.current, full.current, "accepted Forma source");
    let revision = |copy: &Design| {
        exact_session_host::revision_of(copy.current.as_bytes(), copy.source.as_bytes())
    };
    assert_eq!(
        revision(&fast),
        revision(&full),
        "accepted authoring revision"
    );
    match (fast.paint.as_deref(), full.paint.as_deref()) {
        (Some(fast), Some(full)) => fast.assert_same(full),
        (None, None) => assert!(
            !short,
            "short preparation requires an accepted paint publication"
        ),
        _ => panic!("short and full accepted different paint publications"),
    }

    fs::write(&input, &fast.source).unwrap();
    if kind.token.is_some() {
        fs::write(app.join("app.forma"), &fast.current).unwrap();
    }
    let mut dev = Census::design();
    dev.edit_only = false;
    dev.paint = Some(crate::paint_edit::Preparation {
        install_ranges: true,
        ..Default::default()
    });
    let receipt = build(&mut dev, app, &out.join("fresh"), true)?;
    assert_eq!(
        receipt["inputs_sha256"], table["inputs_sha256"],
        "fresh receipt and kept key"
    );
    assert_eq!(
        receipt["inputs_sha256"], full_table["inputs_sha256"],
        "fresh receipt and full key"
    );
    assert_eq!(
        revision(&fast),
        exact_session_host::revision(app)?,
        "fresh authoring revision"
    );
    assert_eq!(
        json!(dev.sites),
        full_table["sites"],
        "fresh development sites"
    );
    assert_eq!(
        json!(dev.styles),
        full_table["styles"],
        "fresh development styles"
    );

    let mut ended = Census::default();
    build(&mut ended, app, &out.join("release"), false)?;
    assert_eq!(
        release.route_cases, ended.route_cases,
        "release route table"
    );
    let read_routes = |dir: &str| fs::read(out.join(dir).join("routes.json")).ok();
    assert_eq!(
        read_routes("live"),
        read_routes("fresh"),
        "development route table"
    );
    assert_eq!(
        read_routes("release-before"),
        read_routes("release"),
        "release route table bytes"
    );
    let record = json!({
        "styles":table["styles"],"sites":table["sites"],
        "fullStyles":full_table["styles"],"fullSites":full_table["sites"],
    });
    fs::write(out.join("edit.json"), serde_json::to_vec(&record).unwrap()).unwrap();
    Ok(
        json!({"kind":kind.name, "property":kind.property, "short":short, "fallback":fallback, "target":candidate.target,
        "development":dev.route_cases, "release":release.route_cases}),
    )
}

fn selection_trials(dest: &Path) -> Vec<Value> {
    let source = r#"routes visit:
  tab home "/"
  tab away "/away"
component App:
  state choice = false
  action toggle:
    choice = !choice
  view:
    main navigationKey=`${top(visit).id}`:
      text "Paint" testId="paint" opacity=0.61
      button "Toggle" press=toggle testId="toggle"
      column testId="selected" class=(choice ? Dim : Bright):
        text "Selected"

style Dim:
  opacity=0.4
style Bright:
  opacity=1
"#;
    [
        ("selection-attribute", ""),
        (
            "selection-retained",
            " -exact-mode=(choice ? \"density=roomy\" : \"density=compact\")",
        ),
    ]
    .into_iter()
    .map(|(id, mode)| {
        let app = tempfile::tempdir().unwrap();
        fs::write(
            app.path().join("app.json"),
            include_str!("../../../apps/hello/app.json"),
        )
        .unwrap();
        if !mode.is_empty() {
            fs::write(
                app.path().join("app.forma"),
                include_str!("../fixtures/mode-viewport/app.forma"),
            )
            .unwrap();
        }
        let before = source.replace(
            "navigationKey=`${top(visit).id}`",
            &format!("navigationKey=`${{top(visit).id}}`{mode}"),
        );
        let candidate = Paint {
            after: before.replace("opacity=0.61", "opacity=0.625"),
            before,
            target: "paint".into(),
        };
        let mut row = trial(app.path(), &dest.join(id), KINDS[0], &candidate).unwrap();
        assert_eq!(
            row["short"], true,
            "the installed selection uses the retained sites"
        );
        row["id"] = id.into();
        row["app"] = id.into();
        row
    })
    .collect()
}

#[test]
fn a_length_change_before_selection_programs_matches_full_preparation() {
    assert_eq!(
        selection_trials(tempfile::tempdir().unwrap().path()).len(),
        2
    );
}

#[test]
#[ignore = "hourly: compare all paint edit kinds on the publishing app corpus"]
fn publishing_corpus() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps");
    let scratch = tempfile::tempdir().unwrap();
    let dest = std::env::var_os("EXACT_PAINT_CORPUS")
        .map(PathBuf::from)
        .unwrap_or_else(|| scratch.path().join("publications"));
    fs::create_dir_all(&dest).unwrap();
    let mut offered = Vec::new();
    apps(&root, &mut offered);
    offered.sort();
    let mut published = 0;
    let mut rows = Vec::new();
    let mut declined = Vec::new();
    for (id, path) in offered.iter().enumerate() {
        let name = path.strip_prefix(&root).unwrap().to_string_lossy();
        let original = scratch.path().join(format!("original-{id}"));
        let source = path.strip_prefix(root.parent().unwrap()).unwrap();
        let named = collections::unpublished(&source.join("app.contract"));
        match (build(&mut Census::default(), path, &original, false), named) {
            (Ok(_), None) => {}
            (Ok(_), Some(_)) => declined.push(format!("{name}: named unpublished, published")),
            (Err(why), named) => {
                let port = why.starts_with(collections::PORT);
                match (named, port) {
                    (Some(reason), true) => eprintln!("{name}: not published, {reason}"),
                    (Some(_), false) => declined.push(format!("{name}: refused, not by the port")),
                    (None, true) => declined.push(format!("{name}: name it in UNPUBLISHED")),
                    (None, false) => {}
                }
                continue;
            }
        }
        published += 1;
        fs::remove_dir_all(original).unwrap();
        let app = scratch.path().join("app");
        copy(path, &app);
        let source = fs::read_to_string(app.join("app.contract")).unwrap();
        let forma = app.join("app.forma");
        let original_design = fs::read_to_string(&forma).ok();
        for (index, kind) in KINDS.into_iter().enumerate() {
            let text = kind.design(original_design.as_deref()).unwrap();
            let cases = candidates(&source, kind);
            let mut reasons = std::collections::BTreeSet::new();
            let mut accepted = None;
            for (attempt, candidate) in cases.iter().enumerate() {
                if let Some(text) = &text {
                    fs::write(&forma, text).unwrap();
                } else if forma.exists() {
                    fs::remove_file(&forma).unwrap();
                }
                let key = format!("{id}/{index}/{attempt}");
                let output = dest.join(&key);
                eprintln!("{name} {} candidate {attempt}", kind.name);
                match trial(&app, &output, kind, candidate) {
                    Ok(mut row) => {
                        row["id"] = key.into();
                        row["app"] = name.as_ref().into();
                        accepted = Some(row);
                        break;
                    }
                    Err(reason) => {
                        eprintln!("{name} {} candidate {attempt} refused: {reason}", kind.name);
                        reasons.insert(reason);
                    }
                }
            }
            if let Some(row) = accepted {
                rows.push(row)
            } else {
                declined.push(format!("{name} {}: {reasons:?}", kind.name));
            }
        }
        fs::remove_dir_all(&app).unwrap();
    }
    for kind in KINDS {
        let mut reasons = BTreeMap::new();
        let mut short = 0;
        let mut full = 0;
        for row in rows.iter().filter(|row| row["kind"] == kind.name) {
            if row["short"] == true {
                short += 1
            } else {
                full += 1;
                *reasons
                    .entry(row["fallback"].as_str().expect("full path reason"))
                    .or_insert(0) += 1;
            }
        }
        eprintln!(
            "{}: {short} short, {full} full, {} declined; {reasons:?}",
            kind.name,
            published - short - full
        );
        assert!(short >= 20, "short path floor for {}", kind.name);
    }
    eprintln!(
        "{published}/{} publishing apps; declined: {declined:?}",
        offered.len()
    );
    rows.extend(selection_trials(&dest));
    rows.push(omitted_style_trial(&dest));
    fs::write(dest.join("corpus.json"), serde_json::to_vec(&rows).unwrap()).unwrap();
    assert!(published >= 51, "publishing corpus floor");
    assert!(
        declined.is_empty(),
        "every publishing app has each kind of paint probe"
    );
}

fn published_fixture(source: &str, design: Option<&str>) -> (tempfile::TempDir, Design) {
    let app = tempfile::tempdir().unwrap();
    fs::write(app.path().join("app.contract"), source).unwrap();
    fs::write(
        app.path().join("app.json"),
        include_str!("../../../apps/hello/app.json"),
    )
    .unwrap();
    if let Some(design) = design {
        fs::write(app.path().join("app.forma"), design).unwrap();
    }
    let mut copy = Design::read(app.path()).unwrap();
    let published = copy.publish(&app.path().join("live"));
    assert_eq!(published.exit_code, 0, "{:?}", published.findings);
    (app, copy)
}

#[test]
fn seeded_short_preparation_drops_an_actual_reader_set() {
    use crate::paint_edit::Seed;
    let source = r#"component App
  view
    column
      text "First" color="paint.corpus-probe"
      text "Second" color="paint.corpus-probe"
"#;
    let design = "forma paint\n\ntheme\n  paint.corpus-probe = #225588  scheme=fixed\n";
    let (_app, mut fast) = published_fixture(source, Some(design));
    let mut full = fast.clone();
    full.paint = None;
    let before = full.prepare_source(source).unwrap();
    let full = full.prepare_token_edit(TOKEN, "#a33528").unwrap().table;
    let actual = fast.prepare_token_edit(TOKEN, "#a33528").unwrap().table;
    assert_eq!(compare(&before, &actual, &full), Ok(true));
    assert_eq!(actual["styles"].as_object().unwrap().len(), 2);
    fast.seed = Seed::DropReaderSet;
    let seeded = fast.prepare_token_edit(TOKEN, "#a33528").unwrap().table;
    assert!(seeded["sites"].is_object());
    assert_eq!(seeded["styles"].as_object().unwrap().len(), 1);
    let failure = compare(&before, &seeded, &full).unwrap_err();
    assert_eq!(failure, "node-style records differ");
    eprintln!("dropped reader set refused: {failure}");
}

#[test]
fn seeded_short_preparation_skips_a_changed_node_table() {
    use crate::paint_edit::Seed;
    let source = r#"component App
  view
    column
      text "First" opacity=1
      text "Second"
"#;
    let (_app, mut fast) = published_fixture(source, None);
    let candidate = source.replace("opacity=1", "opacity=0.8");
    let entry = fast.app.join("app.contract").canonicalize().unwrap();
    let mut checked = {
        let mut census = Census::default();
        census.development = true;
        let mut session = contract::CompileSession::new();
        session.set_contract_overlay(entry.clone(), candidate.clone());
        census.compile_session = Some(session);
        crate::compile_publication(&entry, &mut census)
    }
    .unwrap();
    let nodes = checked.0.nodes.to_mut();
    let first = nodes[1].order;
    nodes[1].order = nodes[2].order;
    nodes[2].order = first;
    let checked = exact_session_host::CompiledStyle::new(entry.canonicalize().unwrap(), checked);
    let mut full = fast.clone();
    full.paint = None;
    let why = full
        .prepare_checked_source_edit(candidate.clone(), Some(&checked))
        .err()
        .unwrap();
    assert!(why.contains("differs beyond its styles"), "{why}");
    assert_eq!(
        fast.prepare_checked_source_edit(candidate.clone(), Some(&checked))
            .err()
            .as_deref(),
        Some(why.as_str())
    );
    fast.seed = Seed::SkipNodes;
    let seeded = fast
        .prepare_checked_source_edit(candidate, Some(&checked))
        .unwrap();
    assert!(
        seeded.table["sites"].is_object(),
        "the seed reaches the short publisher"
    );
    assert_eq!(seeded.table["styles"].as_object().unwrap().len(), 1);
    eprintln!("skipped node-table comparison refused: {why}");
}

#[test]
fn seeded_inserted_paint_literals_retain_their_short_replacement() {
    use crate::paint_edit::Seed;
    let source = "component App\n  view\n    column\n      text \"First\"\n      text \"Second\"\n";
    let kind = KINDS[0];
    for count in [8, 64, 512] {
        let source = source.to_string()
            + &(0..count)
                .map(|_| "      text \"Retained\"\n")
                .collect::<String>();
        let (_app, mut actual) = published_fixture(&source, None);
        let node = "text \"First\"";
        assert_eq!(source.matches(node).count(), 1);
        let from = kind.value(kind.first);
        let inserted = source.replace(node, &format!("{node} {}={from}", kind.property));
        let first = actual.prepare_source_edit(inserted.clone()).unwrap();
        assert!(
            first.table["sites"].is_array(),
            "insertion prepares a full table"
        );
        let prior = first.table.clone();
        actual.accept_source(first).unwrap();
        assert_eq!(inserted.matches(&from).count(), 1);
        let candidate = inserted.replace(&from, &kind.value(kind.second));
        let mut full = actual.clone();
        full.paint = None;
        let expected = full.prepare_source(&candidate).unwrap();
        let edited = actual.prepare_source(&candidate).unwrap();
        assert_eq!(compare(&prior, &edited, &expected), Ok(true));
        assert_eq!(edited["styles"].as_object().unwrap().len(), 1);
        actual.seed = Seed::DropReaderSet;
        let seeded = actual.prepare_source_edit(candidate).unwrap();
        assert_eq!(seeded.fallback, Some("paint declarations did not change"));
        assert_eq!(compare(&prior, &seeded.table, &expected), Ok(false));
        eprintln!(
            "{} at {count} retained rows: one style record; seed needed full preparation",
            kind.name
        );
    }
}

fn omitted_style_trial(dest: &Path) -> Value {
    let source = r##"component App
  view
    column color="#123456"
      text "Inherited paint" testId="paint" opacity=0.61 color="control.accent"
"##;
    let design = include_str!("../../../apps/forma-starter/app.forma");
    let (app, installed) = published_fixture(source, Some(design));
    let deployed = installed.prepare_source(source).unwrap();
    assert!(
        deployed["sites"]
            .as_array()
            .unwrap()
            .iter()
            .any(|site| site["origins"]["omitted"]["text_color"].is_object()),
        "the installed page contains an omitted style record"
    );
    let candidate = Paint {
        before: source.into(),
        after: source.replace("opacity=0.61", "opacity=0.625"),
        target: "paint".into(),
    };
    let mut row = trial(
        app.path(),
        &dest.join("omitted-style"),
        KINDS[0],
        &candidate,
    )
    .unwrap();
    row["id"] = "omitted-style".into();
    row["app"] = "omitted-style".into();
    row
}

#[test]
fn source_paint_edit_with_omitted_provenance_matches_full_preparation() {
    omitted_style_trial(tempfile::tempdir().unwrap().path());
}

#[test]
fn non_paint_token_compares_sixteen_routes_without_storing_candidate_scripts() {
    for routes in [2, 16] {
        let mut source = "routes nav\n  tab home \"/\"\n".to_owned();
        for route in 1..routes {
            source.push_str(&format!("  tab route{route} \"/route{route}\"\n"));
        }
        source.push_str("component App\n  view\n    main navigationKey=`${top(nav).id}` gap=\"space\"\n      text \"Reader\"\n");
        let before = "forma space\n\ntheme\n  space = 12px\n";
        let (_app, installed) = published_fixture(&source, Some(before));
        let after = before.replace("12px", "16px");
        let mut candidate = Census::design();
        let started = std::time::Instant::now();
        super::prepare_design(
            &installed,
            &after,
            &source,
            &installed.imported,
            &mut candidate,
            None,
        )
        .unwrap();
        let elapsed = started.elapsed().as_secs_f64() * 1000.0;
        let (compared, bytes, stored) = candidate.edit_scripts.as_ref().unwrap().work();
        eprintln!(
            "Non-paint token, {routes} routes: compared {compared}, read {bytes}, stored {stored} script bytes, {elapsed:.3} ms"
        );
        let accepts = |compared, stored| compared == routes && stored == 0;
        assert!(bytes > 0);
        assert!(
            accepts(compared, stored),
            "compare each route once and retain no candidate script"
        );
        let (count, _, stored_by_seed) = installed.shape.as_ref().unwrap().scripts.work();
        assert!(
            !accepts(count, stored_by_seed),
            "retaining route scripts exceeds the candidate bound"
        );
        let checked = installed.prepare_token_edit("space", "16px").unwrap();
        assert!(!checked.reopen);
    }
}
#[test]
fn a_kept_edit_reuses_the_installed_fingerprint_of_a_twenty_megabyte_asset() {
    for size in [2_000_000, 20_000_000] {
        let app = tempfile::tempdir().unwrap();
        let source = r#"component App
  view
    column
      text "Paint" testId="paint" opacity=1
      image "assets/picture.png" alt="Picture" width=16 height=16
"#;
        fs::write(
            app.path().join("app.json"),
            include_str!("../../../apps/hello/app.json"),
        )
        .unwrap();
        fs::write(app.path().join("app.contract"), source).unwrap();
        fs::create_dir(app.path().join("assets")).unwrap();
        let asset = app.path().join("assets/picture.png");
        let mut bytes = vec![0_u8; size];
        fs::write(&asset, &bytes).unwrap();
        let mut design = Design::read(app.path()).unwrap();
        let built = design.publish(&app.path().join("live"));
        assert_eq!(built.exit_code, 0, "{:?}", built.findings);
        let after = source.replace("opacity=1", "opacity=0.5");

        let started = std::time::Instant::now();
        let (retained, _) = super::rebuilt(&design, &after, &design.imported, true, None).unwrap();
        let elapsed = started.elapsed().as_secs_f64() * 1000.0;
        eprintln!(
            "{size} image bytes, unchanged edit: {:?} read/hash, {elapsed:.3} ms",
            retained.asset_work
        );
        assert_eq!(retained.asset_work, (0, 0));
        #[cfg(unix)]
        let permissions = {
            use std::os::unix::fs::PermissionsExt;
            let original = fs::metadata(&asset).unwrap().permissions();
            fs::set_permissions(&asset, fs::Permissions::from_mode(0o0)).unwrap();
            original
        };
        #[cfg(windows)]
        let exclusive = {
            use std::os::windows::fs::OpenOptionsExt;
            let file = fs::File::options()
                .read(true)
                .share_mode(0)
                .open(&asset)
                .unwrap();
            assert!(fs::File::open(&asset).is_err());
            file
        };
        let reused = design.prepare_source_edit(after.clone());
        let fork = design.launch_copy().publish(&app.path().join("fork"));
        #[cfg(unix)]
        fs::set_permissions(&asset, permissions).unwrap();
        #[cfg(windows)]
        drop(exclusive);
        assert!(
            reused.is_ok(),
            "an unchanged asset is fingerprinted without opening it"
        );
        assert_eq!(fork.exit_code, 0, "{:?}", fork.findings);
        let expected_asset = crate::assets::hashed_path(
            "assets/picture.png",
            &format!("{:x}", <sha2::Sha256 as sha2::Digest>::digest(&bytes)),
        );
        assert_eq!(
            fs::read(app.path().join("fork").join(&expected_asset)).unwrap(),
            bytes
        );
        // A normal dev rebuild can reuse an unchanged published asset too.
        let mut dev = crate::DevSession::default();
        let mut publish = |name: &str| {
            let build = Build {
                app: app.path().into(),
                out: app.path().join(name),
                development: true,
                fragment: None,
            };
            let result = crate::build_dev(&build, &mut dev);
            assert_eq!(result.exit_code, 0, "{:?}", result.findings);
            build.out.join(&expected_asset)
        };
        let first = publish("first");
        let next = publish("next");
        let identity = |path| exact_filesystem::identity(&fs::File::open(path).unwrap()).unwrap();
        assert_eq!(identity(first), identity(next));
        bytes.push(1);
        fs::write(&asset, bytes).unwrap();
        assert!(!publish("changed").exists());
        let started = std::time::Instant::now();
        let (changed, _) = super::rebuilt(&design, &after, &design.imported, true, None).unwrap();
        eprintln!(
            "{size} image bytes, changed edit: {:?} read/hash, {:.3} ms",
            changed.asset_work,
            started.elapsed().as_secs_f64() * 1000.0
        );
        assert_eq!(changed.asset_work, (1, size + 1));
        let refused = design
            .prepare_source_edit(after)
            .err()
            .expect("a changed asset must refuse a kept edit");
        assert!(refused.contains("cannot be kept"), "{refused}");
    }
}

#[test]
fn the_publication_fingerprints_the_import_bytes_that_were_compiled() {
    let tmp = tempfile::tempdir().unwrap();
    let app = tmp.path().canonicalize().unwrap();
    let entry = app.join("app.contract");
    let import = app.join("other.contract");
    let source = r#"use Other from "./other.contract"
component App
  view
    column
      text "Paint" testId="paint" opacity=1
      Other()
"#;
    fs::write(
        app.join("app.json"),
        include_str!("../../../apps/hello/app.json"),
    )
    .unwrap();
    fs::write(&entry, source).unwrap();
    let before = "component Other\n  view\n    text \"Old\"\n";
    fs::write(&import, before).unwrap();

    let mut installed = Design::read(&app).unwrap();
    let published = installed.publish(&app.join("live"));
    assert_eq!(published.exit_code, 0, "{:?}", published.findings);
    let candidate = source.replace("opacity=1", "opacity=0.5");
    let mut session = contract::CompileSession::new();
    session.set_contract_overlay(entry.clone(), candidate.clone());
    let compiled = session
        .compile_path_mapped_with_omissions(&app.join("app.contract"), true)
        .unwrap();
    let compiled = exact_session_host::CompiledStyle::new(entry, compiled);
    let expected = installed
        .prepare_checked_source_edit(candidate.clone(), Some(&compiled))
        .unwrap();

    fs::write(&import, before.replace("Old", "New")).unwrap();
    let checked = installed
        .prepare_checked_source_edit(candidate.clone(), Some(&compiled))
        .expect("fingerprint the import from the checked compilation");
    assert_eq!(
        checked.table, expected.table,
        "the kept key and tables describe the checked bytes"
    );
    assert!(
        installed.prepare_source_edit(candidate).is_err(),
        "compiling the new import changes the publication"
    );
}
#[test]
fn inherited_paint_dial_lowers_only_its_readers_in_candidate_order() {
    use crate::paint_edit::Seed;

    let starter = include_str!("../../../apps/forma-starter/app.contract");
    let form = include_str!("../../../apps/forma-starter/app.forma").to_owned()
        + "  ui.tint = accent\n  ui.width = 20px\n";
    let starter =
        starter.to_owned() + "      text \"Reader\" color=\"ui.tint\" width=\"ui.width\"\n";
    let value = "#245f93";
    let counts = |edit: &TokenEdit| {
        (
            edit.table["styles"].as_object().unwrap().len(),
            edit.table["dial_sites"].as_array().map(Vec::len),
        )
    };
    let check = |edit: &TokenEdit| {
        if counts(edit) != (4, Some(4)) || !edit.table["sites"].is_object() {
            return Err("only and all four readers need declarations and origins");
        }
        Ok(())
    };
    let (routes, unrouted) = starter.split_once("\n\n").expect("starter has a route");
    let routed = format!("{routes}\n  other \"/other\" render=build\n\n{unrouted}");
    let scroller = "testId=\"starter-rows\" gap=12";
    assert_eq!(routed.matches(scroller).count(), 1);
    let scrolled = routed.replace(
        scroller,
        &format!("{scroller} height=64 overflow-y=\"scroll\""),
    );
    for (selection, fixture) in [
        ("unrouted", unrouted),
        ("one route", starter.as_str()),
        ("two routes", routed.as_str()),
        ("two routes and scrolling", scrolled.as_str()),
    ] {
        for retained in [8, 64] {
            let source = fixture.to_owned() + &"      text \"Unrelated\"\n".repeat(retained);
            let (_app, mut host) = published_fixture(&source, Some(&form));
            let mut full = host.clone();
            full.paint = None;
            let expected = full.prepare_token_edit("accent", value).unwrap();

            let start = std::time::Instant::now();
            let edit = host.prepare_token_edit("accent", value).unwrap();
            check(&edit).unwrap_or_else(|message| panic!("{message}: {:?}", counts(&edit)));
            assert_eq!(edit.design, expected.design);
            assert_eq!(edit.table["inputs_sha256"], expected.table["inputs_sha256"]);
            let ordered = |edit: &TokenEdit| {
                edit.table["styles"]
                    .as_object()
                    .unwrap()
                    .iter()
                    .all(|(site, style)| style == &expected.table["styles"][site])
            };
            assert!(ordered(&edit), "kept CSS differs from the candidate order");
            host.seed = Seed::AppendColor;
            let append = host.prepare_token_edit("accent", value).unwrap();
            assert_eq!(counts(&append), (4, Some(4)));
            assert!(
                !ordered(&append),
                "appending colour bypassed the CSS comparison"
            );
            eprintln!(
                "{selection}, {retained} retained rows: 4 declarations, 4 origin patches, {:?}",
                start.elapsed()
            );

            host.seed = Seed::DropReaderSet;
            let seed = host.prepare_token_edit("accent", value).unwrap();
            assert_eq!(counts(&seed), (3, Some(3)));
            eprintln!("paint dial seed refused: {}", check(&seed).unwrap_err());
        }
    }
}
