//! The document owns metadata; embedded mounts never write it (LLP 1172.011 E14).
use crate::plan::Plan;
use exact_kernel::PropId;
use std::collections::BTreeSet;

pub(crate) fn field(id: PropId) -> Option<&'static str> {
    Some(match id {
        PropId::HeadTitle => "title",
        PropId::HeadDescription => "description",
        PropId::HeadStatus => "status",
        _ => return None,
    })
}
pub(crate) fn enabled(plan: &Plan) -> bool {
    plan.nodes
        .iter()
        .any(|n| n.node_type == exact_kernel::NodeType::Head as u8)
}
pub(crate) fn helper(plan: &Plan, census: &crate::census::Census) -> String {
    if patch_end(plan, census).is_empty() {
        return String::new();
    }
    format!(
        "const headDefault={};{}",
        crate::resource::quote(&census.title),
        crate::routes::select_template(
            include_str!("head.js"),
            "split-top",
            crate::routes::split::selected(plan),
        )
    )
}

pub(crate) fn patch_end(plan: &Plan, census: &crate::census::Census) -> &'static str {
    if enabled(plan) && census.fragment.is_none() {
        "if(parent===r)documentHead();"
    } else {
        ""
    }
}

pub(crate) fn simple_patch(
    plan: &Plan,
    template: &str,
    census: &crate::census::Census,
) -> Result<String, String> {
    crate::active::events::replace_once(template, "/*head.patch-end*/", patch_end(plan, census))
}
fn query_independent(plan: &Plan) -> bool {
    if !plan.resources.is_empty() || !plan.mutations.is_empty() {
        return false;
    }
    for (i, node) in plan
        .nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| n.node_type == exact_kernel::NodeType::Head as u8)
    {
        let mut codes = node
            .bindings
            .iter()
            .map(|b| plan.binding(b).expr)
            .collect::<Vec<_>>();
        let mut parent = Some(exact_plan::NodesId(i as u32));
        while let Some(id) = parent {
            let node = plan.node(id);
            let mut arm = node.arm;
            while let Some(id) = arm {
                let region = plan.region(plan.arm(id).region);
                codes.extend([region.subject, region.key]);
                arm = region.arm;
            }
            parent = node.parent;
        }
        if codes
            .into_iter()
            .any(|c| crate::url_inputs::reads(plan, c, false).is_some())
        {
            return false;
        }
    }
    true
}

const LIMIT: usize = 64;

pub(crate) struct KnownUrls {
    seen: BTreeSet<String>,
    concrete: usize,
}

impl KnownUrls {
    pub(crate) fn new(
        plan: &Plan,
        documents: &[(String, String)],
        shells: &BTreeSet<String>,
    ) -> Self {
        let static_enumerated = crate::static_pages::enumerated_urls(plan)
            .unwrap_or_default()
            .into_iter()
            .collect::<BTreeSet<_>>();
        let literal_count = documents
            .iter()
            .filter(|(url, file)| {
                file != "404.html" && !shells.contains(file) && !static_enumerated.contains(url)
            })
            .count();
        Self {
            seen: documents.iter().map(|(url, _)| url.clone()).collect(),
            concrete: literal_count,
        }
    }

    fn check(&self, count: usize) -> Result<(), String> {
        (count <= LIMIT).then_some(()).ok_or_else(|| {
            format!("Cold document URL closure exceeds {LIMIT} URLs; reduce its build-time closure")
        })
    }

    fn insert(&mut self, url: &str) -> Result<bool, String> {
        if self.seen.contains(url) {
            return Ok(false);
        }
        self.check(self.concrete + 1)?;
        self.concrete += 1;
        self.seen.insert(url.into());
        Ok(true)
    }
}

/// Explicit cold entries complement URLs discovered from visible links.
pub(crate) fn entry_documents(
    plan: &Plan,
    entries: Option<&serde_json::Value>,
    documents: &mut Vec<(String, String)>,
    table: &mut Vec<u8>,
    known: &mut KnownUrls,
) -> Result<(), String> {
    let Some(entries) = entries else {
        return Ok(());
    };
    let entries = entries
        .as_array()
        .ok_or("web_entries needs an array of URLs")?;
    let mut rows: Vec<serde_json::Value> =
        serde_json::from_slice(table).map_err(|e| e.to_string())?;
    for value in entries {
        let url = value.as_str().ok_or("web_entries needs URL strings")?;
        if crate::routes::address(plan, url)? != url {
            return Err(format!("Noncanonical web entry {url}"));
        }
        if !known.insert(url)? {
            continue;
        }
        let file = format!("head/{}.html", documents.len());
        rows.insert(
            0,
            serde_json::json!({"url":url,"document":file,"head_path":false}),
        );
        documents.push((url.into(), file));
    }
    *table = serde_json::to_vec(&rows).unwrap();
    Ok(())
}

/// Known links are cold entries too; a parameter shell cannot supply their head.
pub(crate) fn cold_documents(
    plan: &Plan,
    documents: &mut Vec<(String, String)>,
    table: &mut Vec<u8>,
    known: &mut KnownUrls,
) -> Result<(), String> {
    if !enabled(plan) {
        return Ok(());
    }
    known.check(known.concrete)?;
    let mut rows: Vec<serde_json::Value> = serde_json::from_slice(table)
        .map_err(|e| format!("Read the route table before publishing heads: {e}"))?;
    let path_heads = query_independent(plan);
    let mut at = 0;
    while at < documents.len() {
        let runner = plan.boot(&documents[at].0).map_err(|d| d.message)?;
        let mut pending = runner.kernel().roots().to_vec();
        let mut targets = std::collections::BTreeSet::new();
        while let Some(id) = pending.pop() {
            if runner.inactive(id) {
                continue;
            }
            let node = runner
                .kernel()
                .node(id)
                .ok_or("A cold document lost its node")?;
            pending.extend(node.child_nodes().map(|n| n.id));
            if let Some(raw) = node.props.str(PropId::Href) {
                let target = raw.split('#').next().unwrap();
                if target.starts_with('/') && !target.starts_with("//") {
                    targets.insert(crate::routes::href(plan, target)?);
                }
            }
        }
        drop(runner);
        for url in targets {
            if known.insert(&url)? {
                let file = format!("head/{}.html", documents.len());
                rows.insert(0, serde_json::json!({"url":url,"document":file,"head_path":path_heads&&!url.contains('?')}));
                documents.push((url, file));
            }
        }
        at += 1;
    }
    *table = serde_json::to_vec(&rows)
        .map_err(|e| format!("Write the cold document route table: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn declared_samples_leave_room_for_explicit_cold_entries() {
        use std::{fmt::Write, fs};
        let dir = tempfile::tempdir().unwrap();
        let mut source = String::from("routes nav\n  home \"/\" render=build\n");
        for i in 0..63 {
            writeln!(source, "  item{i} \"/items{i}/:id\" render=request").unwrap();
        }
        source.push_str("component App\n  view\n    column\n      head title=\"Catalog\"\n      text top(nav).url\n");
        let app = dir.path().join("app");
        fs::create_dir(&app).unwrap();
        fs::write(app.join("app.contract"), source).unwrap();
        fs::write(app.join("app.json"), r#"{"name":"Catalog","app":{"id":"dev.exact.catalog","name":"Catalog"},"web_entries":["/items0/concrete"]}"#).unwrap();
        let out = dir.path().join("out");
        let built = crate::build(&crate::Build {
            app,
            out: out.clone(),
            development: false,
            fragment: None,
        });
        assert_eq!(built.exit_code, 0, "{:?}", built.findings);
        let rows: Vec<serde_json::Value> =
            serde_json::from_slice(&fs::read(out.join("routes.json")).unwrap()).unwrap();
        let entry = rows
            .iter()
            .find(|row| row["url"] == "/items0/concrete")
            .unwrap();
        let html = fs::read_to_string(out.join(entry["document"].as_str().unwrap())).unwrap();
        assert!(html.contains(">/items0/concrete<"));
    }

    #[test]
    fn seeded_head_hooks_refuse_missing_and_duplicate_anchors() {
        let plan = contract::compile_path(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/root-head.contract")
                .as_path(),
        )
        .unwrap();
        let plan = crate::plan::Plan::new(&plan);
        let census = crate::census::Census::default();
        let anchor = "/*head.patch-end*/";
        let template = crate::resource::RUNTIME;
        assert!(simple_patch(&plan, template, &census)
            .unwrap()
            .contains("if(parent===r)documentHead();"));
        for replacement in [String::new(), anchor.repeat(2)] {
            assert!(
                simple_patch(&plan, &template.replace(anchor, &replacement), &census)
                    .unwrap_err()
                    .contains(anchor)
            );
        }
    }
}

#[test]
fn authored_notfound_does_not_spend_a_concrete_url() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("app");
    std::fs::create_dir(&app).unwrap();
    std::fs::write(
        app.join("app.contract"),
        "routes nav\n  home \"/\" render=build\n  item \"/items/:id\" render=request\n  notfound render=build\ncomponent App\n  view\n    text top(nav).name\n",
    )
    .unwrap();
    for (count, development) in [(63, false), (64, false), (63, true)] {
        let entries = (0..count)
            .map(|i| format!("/items/{i}"))
            .collect::<Vec<_>>();
        std::fs::write(
            app.join("app.json"),
            serde_json::json!({
                "name": "Entry budget",
                "app": {"id": "dev.exact.entry-budget", "name": "Entry budget"},
                "web_entries": entries,
            })
            .to_string(),
        )
        .unwrap();
        let out = dir.path().join(format!("{count}-{development}"));
        let result = crate::build(&crate::Build {
            app: app.clone(),
            out: out.clone(),
            development,
            fragment: None,
        });
        if count == 64 {
            assert_ne!(result.exit_code, 0);
            assert!(result
                .findings
                .iter()
                .any(|d| d.message.contains("exceeds 64 URLs")));
            assert!(!out.exists());
        } else {
            assert_eq!(result.exit_code, 0, "{:?}", result.findings);
            let rows: Vec<serde_json::Value> =
                serde_json::from_slice(&std::fs::read(out.join("routes.json")).unwrap()).unwrap();
            assert_eq!(
                rows.iter().filter(|row| row["url"].is_string()).count(),
                count
            );
            assert!(out.join("404.html").is_file());
        }
    }
}

#[test]
fn seeded_cold_entry_declarations_refuse_invalid_urls_and_growth() {
    let compiled=contract::compile("routes nav\n  home \"/\" render=build\n  away \"/away\" render=build\ncomponent App\n  view\n    text top(nav).name\n").unwrap();
    let plan = Plan::new(&compiled);
    let entries = serde_json::json!(["/away"]);
    let mut docs = vec![("/".into(), "index.html".into())];
    let mut table = b"[]".to_vec();
    let mut known = KnownUrls::new(&plan, &docs, &BTreeSet::new());
    entry_documents(&plan, Some(&entries), &mut docs, &mut table, &mut known).unwrap();
    assert_eq!(docs.len(), 2);
    for value in [
        serde_json::json!({}),
        serde_json::json!([false]),
        serde_json::json!(["/%61way"]),
    ] {
        assert!(entry_documents(
            &plan,
            Some(&value),
            &mut docs.clone(),
            &mut table.clone(),
            &mut known
        )
        .is_err());
    }
    let mut full = (0..64)
        .map(|i| (format!("/entry-{i}"), format!("{i}.html")))
        .collect::<Vec<_>>();
    let mut known = KnownUrls::new(&plan, &full, &BTreeSet::new());
    assert!(entry_documents(&plan, Some(&entries), &mut full, &mut table, &mut known).is_err());
}
