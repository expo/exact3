//! Sandboxed preview frames for standalone web documents (LLP 1241).
use crate::plan::Plan;
use crate::projection::props;
use exact_kernel_style::{NodeType, PropId};
use exact_plan::{BindingKind, EventKind, NodesRow};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
use url::Url;

pub struct Previews {
    origins: BTreeSet<String>,
    live: bool,
}

fn url_origin(source: &str) -> Option<String> {
    let url = Url::parse(source).ok()?;
    let loopback = match url.host()? {
        url::Host::Domain(name) => {
            if !name.split('.').all(|label| {
                !label.is_empty()
                    && label
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            }) {
                return None;
            }
            name == "localhost"
        }
        url::Host::Ipv4(ip) => ip.is_loopback(),
        url::Host::Ipv6(_) => return None,
    };
    (url.username().is_empty()
        && url.password().is_none()
        && (url.scheme() == "https" || (url.scheme() == "http" && loopback)))
        .then(|| url.origin().ascii_serialization())
}

fn value<'a>(plan: &'a Plan, node: &NodesRow, prop: PropId) -> Option<&'a str> {
    let row = node
        .bindings
        .iter()
        .map(|id| plan.binding(id))
        .find(|b| b.kind == BindingKind::Prop && b.id == prop as u16)?;
    crate::routes::split::literal_value(plan, row.expr)
}

pub fn managed(plan: &Plan, node: &NodesRow) -> bool {
    node.node_type == NodeType::WebView as u8
        && (node.handlers.len != 0
            || value(plan, node, PropId::Src).is_none()
            || value(plan, node, PropId::Sandbox)
                .is_some_and(|s| s.split_ascii_whitespace().any(|w| w == "allow-same-origin")))
}

fn declared_origins(policy: &serde_json::Value) -> Result<BTreeSet<String>, &'static str> {
    const FIELDS: &str =
        "Set exactly one of web_previews.origin or a nonempty web_previews.origins list.";
    const CANONICAL: &str = "Each web_previews origin must be a canonical HTTPS or loopback HTTP origin without a path.";
    let entries = match (policy.get("origin"), policy.get("origins")) {
        (Some(origin), None) => std::slice::from_ref(origin),
        (None, Some(serde_json::Value::Array(origins))) if !origins.is_empty() => {
            origins.as_slice()
        }
        _ => return Err(FIELDS),
    };
    entries
        .iter()
        .map(|entry| {
            let text = entry.as_str().ok_or(CANONICAL)?;
            url_origin(text)
                .filter(|origin| origin == text)
                .ok_or(CANONICAL)
        })
        .collect()
}

fn frame_origin(
    plan: &Plan,
    site: usize,
    node: &NodesRow,
    declared: Option<&BTreeSet<String>>,
    standalone: bool,
) -> Result<Option<String>, &'static str> {
    if !standalone {
        return Err("A preview needs a standalone document to set its frame navigation policy.");
    }
    if props::binding(plan, site, PropId::Partition).is_some() {
        return Err("A partitioned browser tab requires a native browser host. Use a sandboxed preview on web.");
    }
    if props::binding(plan, site, PropId::Src).is_none() {
        return Err("A preview needs a src URL.");
    }
    let sandbox = value(plan, node, PropId::Sandbox).ok_or(
        "A preview needs a literal sandbox policy. Use sandbox=\"\" for a passive document.",
    )?;
    let tokens = sandbox.split_ascii_whitespace().collect::<BTreeSet<_>>();
    if !tokens
        .iter()
        .all(|w| matches!(*w, "allow-scripts" | "allow-forms" | "allow-same-origin"))
    {
        return Err("Preview sandbox tokens may allow scripts, forms and an isolated origin.");
    }
    for id in node.handlers.iter() {
        match plan.handler(id).event {
            EventKind::Load => {}
            EventKind::Message if tokens.contains("allow-scripts") && tokens.contains("allow-same-origin") => {}
            EventKind::Message => return Err("Preview readiness messages need allow-scripts and allow-same-origin on a separately hosted preview."),
            _ => return Err("A preview frame delivers load and message handlers."),
        }
    }
    let literal = value(plan, node, PropId::Src)
        .map(|s| {
            url_origin(s).ok_or(
                "A preview src must be an absolute HTTPS or loopback HTTP URL without credentials.",
            )
        })
        .transpose()?;
    match declared {
        Some(origins) if literal.as_ref().is_some_and(|s| !origins.contains(s)) => {
            Err("The preview src must use an origin declared in web_previews.")
        }
        None if literal.is_none() || tokens.contains("allow-same-origin") => {
            Err("Set web_previews.origin or web_previews.origins in app.json for bound URLs and allow-same-origin frames.")
        }
        _ => Ok(literal),
    }
}

impl Previews {
    pub fn admit(
        plan: &Plan,
        manifest: &serde_json::Value,
        map: &contract::SourceMap,
        app: &Path,
        standalone: bool,
    ) -> Result<Self, Box<exact_diag::Diagnostic>> {
        let declared = manifest
            .get("web_previews")
            .map(declared_origins)
            .transpose()
            .map_err(|message| {
                let mut error = crate::diagnostic::refusal(
                    crate::diagnostic::INPUT,
                    message,
                    "Check web_previews in app.json.",
                );
                if let Some((_, bytes)) = map.admitted_manifest() {
                    let text = String::from_utf8_lossy(bytes);
                    error.range =
                        Some(exact_diag::Range::in_text("app.json", &text, 0, text.len()));
                }
                Box::new(error)
            })?;
        let mut has_bound_src = false;
        let mut frames = Self {
            origins: BTreeSet::new(),
            live: false,
        };
        for (site, node) in plan
            .view_nodes()
            .filter(|(_, n)| n.node_type == NodeType::WebView as u8)
        {
            let result = frame_origin(plan, site, &node, declared.as_ref(), standalone);
            let origin = result.map_err(|message| {
                let mut error = crate::diagnostic::refusal(
                    crate::diagnostic::STATIC,
                    message,
                    "Use an isolated sandboxed preview or open the URL as a link.",
                );
                error.range = crate::provenance::range(map, site, app).ok();
                Box::new(error)
            })?;
            match origin {
                Some(origin) => {
                    frames.origins.insert(origin);
                }
                None => has_bound_src = true,
            }
            frames.live |= managed(plan, &node);
        }
        if has_bound_src {
            frames.origins.extend(declared.into_iter().flatten());
        }
        Ok(frames)
    }

    pub fn document_head(&self, assets: &mut BTreeMap<String, Vec<u8>>) -> String {
        if self.origins.is_empty() {
            return String::new();
        }
        let origins = self
            .origins
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(" ");
        let mut head =
            format!(r#"<meta http-equiv="Content-Security-Policy" content="frame-src {origins}">"#);
        if self.live {
            assets.insert(
                "exact-preview.mjs".into(),
                include_bytes!("preview.js").to_vec(),
            );
            head.push_str(&format!(r#"<style>:where(exact-preview[data-exact-preview]){{display:inline-block}}</style><script type="module" src="/exact-preview.mjs" data-preview-origins="{origins}"></script>"#));
        }
        head
    }
}
