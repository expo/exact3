//! The same four operation rows on an app copy, using structured CLI answers.
use super::{aimed, run, Wrong};
use serde_json::{json, Value};
use std::path::Path;

pub struct App {
    pub token_target: &'static str,
    pub target: &'static str,
    pub token: &'static str,
    pub declaration: &'static str,
    pub inner: &'static str,
}
pub const FEED: App = App {
    target: "entry",
    token_target: "row-1",
    token: "feed.ink",
    declaration: "column gap=8 opacity=0.9 background-color=\"feed.wash\" testId=\"entry\"",
    inner: "              \"Feed entry\"",
};
pub const NOTES: App = App {
    target: "not-found",
    token_target: "not-found-title",
    token: "note.ink",
    declaration: "column position=\"absolute\" inset=0 gap=8 testId=\"not-found\"",
    inner: "    column position=\"absolute\" inset=0 gap=8 testId=\"not-found\"",
};

#[path = "walk-fixtures.rs"]
pub mod fixtures;
#[allow(unused_imports)]
pub use fixtures::{feed, notes};

fn pixels(value: &Value, expected: f64) -> bool {
    value
        .as_str()
        .and_then(|v| v.strip_suffix("px"))
        .and_then(|v| v.parse::<f64>().ok())
        .is_some_and(|v| (v - expected).abs() < 0.0001)
}

fn require(name: &str, yes: bool, seen: &Value) -> Result<(), Wrong> {
    yes.then_some(())
        .ok_or_else(|| (name.into(), seen.to_string()))
}

pub fn walk(
    app: &Path,
    host: Option<&str>,
    spec: &App,
    mut call: impl FnMut(&str, &[&str]) -> Result<Value, Wrong>,
) -> Result<usize, Wrong> {
    let mut count = 0;
    let mut at = |name: &str, words: &[&str]| {
        count += 1;
        let e = call(name, &aimed(host, words))?;
        if !name.starts_with("lookup no ") {
            require(name, e["verdict"] == "pass", &e)?;
        }
        Ok::<Value, Wrong>(e)
    };
    let url = if spec.token == "note.ink" {
        "/nowhere"
    } else {
        "/"
    };
    at("open the entry", &["open", url])?;
    if spec.token == "feed.ink" {
        let e = at("list requests", &["requests"])?;
        let ticket = e["result"]["outstanding"][0]["ticket"].to_string();
        at(
            "answer the list",
            &["answer", &ticket, "--body", "walk.json"],
        )?;
    }
    let source_path = app.join("app.contract");
    let source = std::fs::read_to_string(&source_path).unwrap();
    if spec.token == "feed.ink" {
        lookups(&source, &mut at)?;
        style_whys(app, &source, &mut at)?;
    }
    let design = std::fs::read(app.join("app.forma")).unwrap();
    let e = at("inspect origins", &["inspect", spec.token_target])?;
    let r = &e["result"];
    let styles = r["styles"].as_array().cloned().unwrap_or_default();
    let token = styles.iter().find(|s| s["property"] == "text_color");
    require(
        "inspect origins",
        token.is_some_and(|s| {
            s["value"] == "#1d4ed8ff"
                && s["origin"]["kind"] == "token"
                && s["origin"]["name"] == spec.token
                && s["origin"]["place"]["file"] == "app.forma"
        }),
        &e,
    )?;
    let e = at("inspect literal", &["inspect", spec.target])?;
    let r = &e["result"];
    require(
        "inspect literal",
        r["styles"].as_array().into_iter().flatten().any(|s| {
            s["property"] == "row_gap"
                && pixels(&s["value"], 8.0)
                && s["origin"]["kind"] == "literal"
        }),
        &e,
    )?;
    require(
        "inspect declaration",
        r["file"] == "app.contract"
            && r["text"]
                .as_str()
                .is_some_and(|s| s.starts_with(spec.declaration)),
        &e,
    )?;
    let start = source.find(spec.declaration).unwrap();
    let inner = source.find(spec.inner).unwrap();
    let line = source[..inner].bytes().filter(|b| *b == b'\n').count() + 1;
    let col = spec.inner.len() - spec.inner.trim_start().len() + 1;
    let place = format!("app.contract:{line}:{col}");
    let e = at("lookup inner line", &["provenance", &place])?;
    let nodes = e["result"]["nodes"].as_array().cloned().unwrap_or_default();
    require(
        "lookup inner line",
        !nodes.is_empty()
            && nodes.iter().all(|n| {
                n["place"]["start"] == start
                    && n["place"]["end"].as_u64().unwrap_or(0) > inner as u64
            }),
        &e,
    )?;
    let e = at("lookup node", &["provenance", spec.target])?;
    require("lookup node", e["result"]["nodes"] == json!(nodes), &e)?;
    // Refusals use the same table row, but are not accepted by `at`.
    let e = at("lookup no node", &["provenance", "app.contract:1:1"])?;
    require(
        "lookup no node",
        e["verdict"] != "pass" && e["findings"][0]["id"] == "session.no-target",
        &e,
    )?;
    let style = |property| {
        [
            "style",
            if property == "text_color" {
                spec.token_target
            } else {
                spec.target
            },
            "--property",
            property,
        ]
    };
    let e = at(
        "set token",
        &["set-token", spec.token, "--value", "#b91c1c"],
    )?;
    let token_at = e["result"]["checkpoint"].as_str().unwrap().to_owned();
    let e = at("token shown", &style("text_color"))?;
    require("token shown", e["result"]["value"] == "#b91c1cff", &e)?;
    if spec.token == "feed.ink" {
        let e = at(
            "every token row",
            &["style", "row-2", "--property", "text_color"],
        )?;
        require("every token row", e["result"]["value"] == "#b91c1cff", &e)?;
    }
    at("reopen token", &["reopen", &token_at])?;
    let e = at("token kept on reopen", &style("text_color"))?;
    require(
        "token kept on reopen",
        e["result"]["value"] == "#b91c1cff",
        &e,
    )?;
    if spec.token == "feed.ink" {
        let e = at(
            "every token row replayed",
            &["style", "row-2", "--property", "text_color"],
        )?;
        require(
            "every token row replayed",
            e["result"]["value"] == "#b91c1cff",
            &e,
        )?;
    }
    at(
        "restore token",
        &["set-token", spec.token, "--value", "#1d4ed8"],
    )?;
    require(
        "token file restored",
        std::fs::read(app.join("app.forma")).unwrap() == design,
        &json!(null),
    )?;
    let e = at(
        "set typed style",
        &[
            "set-style",
            spec.target,
            "--property",
            "gap",
            "--value",
            "16",
        ],
    )?;
    let typed_at = e["result"]["checkpoint"].as_str().unwrap().to_owned();
    let old_line = source
        .lines()
        .find(|s| s.contains(&format!("testId=\"{}\"", spec.target)))
        .unwrap();
    let new_line = old_line.replace("gap=8", "gap=16");
    let edited = source.replacen(old_line, &new_line, 1);
    require(
        "typed source diff",
        std::fs::read_to_string(&source_path).unwrap() == edited
            && e["result"]["diff"] == json!([format!("-{old_line}"), format!("+{new_line}")]),
        &e,
    )?;
    let e = at("typed style shown", &style("row_gap"))?;
    require("typed style shown", pixels(&e["result"]["value"], 16.0), &e)?;
    at("reopen typed style", &["reopen", &typed_at])?;
    let e = at("typed style replayed", &style("row_gap"))?;
    require(
        "typed style replayed",
        pixels(&e["result"]["value"], 16.0)
            && std::fs::read_to_string(&source_path).unwrap() == edited,
        &e,
    )?;
    at(
        "restore typed style",
        &[
            "set-style",
            spec.target,
            "--property",
            "gap",
            "--value",
            "8",
        ],
    )?;
    require(
        "source restored",
        std::fs::read_to_string(source_path).unwrap() == source,
        &json!(null),
    )?;
    Ok(count)
}

/// `lookup`, inspect's inverse, on the loaded list: each test id shown is among what its own
/// declaration looks up, a row's under its key, and no answer holds one test id twice under
/// one key, so the two rows are told apart; a place that is no declaration is refused, and
/// one whose node is not mounted now answers none.
type Lookup<'a> = dyn FnMut(&str, &[&str]) -> Result<Value, Wrong> + 'a;

fn lookups(source: &str, at: &mut Lookup<'_>) -> Result<(), Wrong> {
    let mut ids: Vec<&str> = source
        .split("testId=\"")
        .skip(1)
        .filter_map(|s| Some(s.split_once('"')?.0))
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids.extend(["row-1", "row-2", "id-1", "id-2"]);
    let key = |k: &str| json!([format!("\"{k}\"")]);
    for id in ids {
        let name = format!("lookup {id}");
        let e = at(&name, &["inspect", id])?;
        let p = e["result"]["place"].clone();
        let place = format!("app.contract:{}:{}", p["line"], p["col"]);
        let e = at(&name, &["lookup", &place])?;
        let nodes = e["result"]["nodes"].as_array().cloned().unwrap_or_default();
        let seen = |n: &&Value| n["test_id"] == id;
        let keys: Vec<_> = nodes
            .iter()
            .filter(seen)
            .map(|n| n["keys"].clone())
            .collect();
        let expected = match id.rsplit_once('-') {
            _ if id == "entry" => vec![key("1"), key("2")],
            Some(("row" | "id", k)) => vec![key(k)],
            _ => vec![json!([])],
        };
        let mut told: Vec<_> = nodes
            .iter()
            .map(|n| (n["test_id"].to_string(), n["keys"].to_string()))
            .collect();
        told.sort_unstable();
        told.dedup();
        let apart = told.len() == nodes.len();
        require(
            &name,
            e["result"]["declaration"] == p && keys == expected && apart,
            &e,
        )?;
    }
    let e = at("lookup no declaration", &["lookup", "app.contract:1:1"])?;
    require(
        "lookup no declaration",
        e["verdict"] != "pass" && e["findings"][0]["id"] == "session.no-target",
        &e,
    )?;
    let error = source
        .find("text f.code opacity=0.9 background-color=\"feed.wash\" testId=\"error\"")
        .unwrap();
    let line = source[..error].matches('\n').count() + 1;
    let e = at(
        "lookup not mounted",
        &["lookup", &format!("app.contract:{line}")],
    )?;
    require(
        "lookup not mounted",
        e["verdict"] == "pass" && e["result"]["nodes"] == json!([]),
        &e,
    )
}

pub fn run_walk(app: &Path, host: Option<&str>, spec: &App) -> Result<usize, Wrong> {
    walk(app, host, spec, |name, words| run(app, name, words))
}

fn style_whys(
    app: &Path,
    source: &str,
    at: &mut impl FnMut(&str, &[&str]) -> Result<Value, Wrong>,
) -> Result<(), Wrong> {
    let mut ids: Vec<_> = source
        .split("testId=\"")
        .skip(1)
        .filter_map(|s| s.split_once('"').map(|(id, _)| id))
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids.extend(["row-1", "row-2", "id-1", "id-2"]);
    for id in ids {
        for property in ["opacity", "background_color", "direction"] {
            let name = format!("why {id} {property}");
            let e = at(&name, &["why", id, property])?;
            check_style_trace(app, id, property, &e).map_err(|why| (name, why))?;
            if id == "row-1" {
                let style = at(&format!("style {id} {property}"), &["style", id, property])?;
                require(
                    "style and why share a record",
                    style["result"]["chain"] == e["result"]["why"]["style"],
                    &style,
                )?;
                let node = e["result"]["why"]["style"][0]["node"].to_string();
                for target in [format!("node {node}"), node] {
                    let numeric = at("why numeric node", &["why", &target, property])?;
                    require(
                        "numeric node and test id share a record",
                        numeric["result"]["why"]["style"] == e["result"]["why"]["style"],
                        &numeric,
                    )?;
                }
            }
        }
    }
    Ok(())
}

pub fn check_style_trace(app: &Path, id: &str, property: &str, e: &Value) -> Result<(), String> {
    let trace = e["result"]["why"]["style"]
        .as_array()
        .ok_or("no style trace")?;
    let first = trace.first().ok_or("empty style trace")?;
    let o = &first["origin"];
    let expected = match property {
        "opacity" => "authored",
        "background_color" => "token",
        _ => "inherited",
    };
    if o["kind"] != expected {
        return Err(format!("{id} {property}: expected {expected}: {e}"));
    }
    let mut ranges = vec![];
    match property {
        "opacity" => {
            ranges.push((&o["range"], "opacity"));
        }
        "background_color" => {
            let links = o["links"].as_array().ok_or("no token links")?;
            if o["name"] != "feed.wash" || links.len() != 2 {
                return Err(format!("incomplete token chain: {e}"));
            }
            let printed = e["result"]["text"].as_str().ok_or("no printed trace")?;
            for name in ["feed.wash", "feed.base"] {
                if !printed.contains(&format!("token {name} at ")) {
                    return Err(format!("missing printed token {name}: {e}"));
                }
            }
            ranges.push((&o["binding"]["range"], "feed.wash"));
            ranges.push((&links[0], "feed.wash"));
            ranges.push((&links[1], "feed.base"));
        }
        _ => {
            let ancestor = trace.get(1).ok_or("no ancestor record")?;
            if o["node"] != ancestor["node"]
                || o["property"] != property
                || ancestor["origin"]["kind"] != "authored"
            {
                return Err(format!("bad ancestor reference: {e}"));
            }
            ranges.push((&ancestor["origin"]["range"], property));
        }
    }
    for (range, needle) in ranges {
        let file = range["file"].as_str().ok_or("no file")?;
        let text = std::fs::read_to_string(app.join(file)).map_err(|e| e.to_string())?;
        let start = range["start"].as_u64().ok_or("no start")? as usize;
        let end = range["end"].as_u64().ok_or("no end")? as usize;
        if !text.get(start..end).is_some_and(|s| s.contains(needle)) {
            return Err(format!(
                "{id} {property}: {file}:{start}..{end} does not set {needle}"
            ));
        }
        if range["line"].as_u64().unwrap_or(0) == 0 || range["col"].as_u64().unwrap_or(0) == 0 {
            return Err("no printed location".into());
        }
    }
    Ok(())
}
