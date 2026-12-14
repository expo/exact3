//! Reader pieces lower into the same elements and rows as ordinary text.
#[path = "markup-row.rs"]
pub(crate) mod row;
use crate::{
    lowering::Expr,
    plan::Plan,
    projection::{escape, record_region_link},
    resource::quote,
};
use exact_kernel_style::PropId;
use exact_plan::{BindingKind, NodesId};
use std::collections::BTreeMap;

struct Node {
    tag: &'static str,
    attrs: BTreeMap<String, String>,
    text: Option<String>,
    children: Vec<Node>,
}
impl Node {
    fn new(tag: &'static str) -> Self {
        Self {
            tag,
            attrs: BTreeMap::new(),
            text: None,
            children: vec![],
        }
    }
    fn links_allowed(&self, allowed: &impl Fn(&str) -> bool) -> bool {
        self.attrs.get("href").is_none_or(|href| allowed(href))
            && self
                .children
                .iter()
                .all(|child| child.links_allowed(allowed))
    }
    fn html(
        &self,
        site: Option<usize>,
        serial: &mut usize,
        links: &mut Option<&mut Vec<String>>,
    ) -> String {
        if let Some(links) = links.as_deref_mut() {
            if let Some(href) = self.attrs.get("href") {
                record_region_link(links, href);
            }
        }
        let n = *serial;
        *serial += 1;
        let key = site.map_or(String::new(), |site| format!(" data-k=\"m{site}-{n}\""));
        let attrs = self
            .attrs
            .iter()
            .map(|(k, v)| format!(" {k}=\"{}\"", escape(v)))
            .collect::<String>();
        if self.tag == "br" {
            return format!("<br{key}{attrs}>");
        }
        format!(
            "<{}{key}{attrs}>{}{}</{}>",
            self.tag,
            self.text.as_deref().map(escape).unwrap_or_default(),
            self.children
                .iter()
                .map(|n| n.html(site, serial, links))
                .collect::<String>(),
            self.tag
        )
    }
    fn row(&self, site: usize, serial: &mut usize, suffix: &str) -> String {
        let n = *serial;
        *serial += 1;
        let content = if let Some(text) = &self.text {
            format!("text:{}", quote(text))
        } else {
            format!(
                "children:[{}]",
                self.children
                    .iter()
                    .map(|c| c.row(site, serial, suffix))
                    .collect::<Vec<_>>()
                    .join(",")
            )
        };
        format!(
            "{{tag:{},key:'m{site}-{n}'{suffix},attrs:{},{content}}}",
            quote(self.tag),
            crate::sanitize::escape_inline_script(&serde_json::to_string(&self.attrs).unwrap())
        )
    }
}
pub(crate) struct Content {
    nodes: Vec<Node>,
}
impl Content {
    pub(crate) fn links_allowed(&self, allowed: impl Fn(&str) -> bool) -> bool {
        self.nodes.iter().all(|node| node.links_allowed(&allowed))
    }

    pub(crate) fn html(&self, site: Option<usize>, mut links: Option<&mut Vec<String>>) -> String {
        let mut serial = 0;
        self.nodes
            .iter()
            .map(|n| n.html(site, &mut serial, &mut links))
            .collect()
    }
    pub(crate) fn rows(&self, site: usize) -> String {
        self.descriptors(site, "+k")
    }
    fn data(&self, site: usize) -> String {
        self.descriptors(site, "")
    }
    fn descriptors(&self, site: usize, suffix: &str) -> String {
        let mut serial = 0;
        format!(
            "[{}]",
            self.nodes
                .iter()
                .map(|n| n.row(site, &mut serial, suffix))
                .collect::<Vec<_>>()
                .join(",")
        )
    }
}
fn append(nodes: &mut Vec<Node>, paragraph: Option<usize>) -> &mut Vec<Node> {
    match paragraph {
        Some(i) => &mut nodes[i].children,
        None => nodes,
    }
}
pub(crate) fn content(plan: &Plan, site: usize) -> Result<Option<Content>, String> {
    let Some(text) = text_binding(plan, NodesId(site as u32))? else {
        return Ok(None);
    };
    let Some(source) = fixed_text(plan, text.expr)? else {
        return Err("markup needs constant text; lower its reader pieces before publishing".into());
    };
    parse(&source).map(Some)
}

fn fixed_text(plan: &Plan, code: exact_plan::Code) -> Result<Option<String>, String> {
    match crate::lowering::lower(plan, code) {
        Ok(crate::lowering::Body {
            value: Expr::Text(text),
            ..
        }) => Ok(Some(text)),
        result => match crate::bindings::fixed_value(plan, code) {
            Some(value) => Ok(value.as_str().map(str::to_owned)),
            None => result.map(|_| None),
        },
    }
}

/// Parse settled Markdown text directly on a non-live (`!live`) static document (`LLP 1235` D4).
pub(crate) fn settled_content(
    plan: &Plan,
    site: usize,
    settled_text: &str,
) -> Result<Option<Content>, String> {
    let Some(_) = text_binding(plan, NodesId(site as u32))? else {
        return Ok(None);
    };
    parse(settled_text).map(Some)
}

fn text_binding(plan: &Plan, site: NodesId) -> Result<Option<exact_plan::BindingsRow>, String> {
    let binding = |prop| {
        plan.node(site)
            .bindings
            .iter()
            .map(|b| plan.binding(b))
            .find(|b| b.kind == BindingKind::Prop && b.id == prop as u16)
    };
    let Some(markup) = binding(PropId::Markup) else {
        return Ok(None);
    };
    if !matches!(crate::lowering::lower(plan,markup.expr)?.value,Expr::Text(ref s) if s=="markdown")
    {
        return Err("markup needs the constant markdown reader".into());
    }
    binding(PropId::Text)
        .map(Some)
        .ok_or_else(|| "markup needs text".into())
}

fn parse(source: &str) -> Result<Content, String> {
    let (mut nodes, mut paragraph, mut start) = (vec![], None, true);
    for piece in exact_markdown::pieces(source) {
        let exact_markdown::Piece {
            text,
            scale,
            weight,
            italic,
            mono,
            strike,
            href,
            role,
            source: _,
            indent,
            hang,
            atom,
        } = piece;
        if atom.is_some() {
            return Err("markup atoms need their own reader activation".into());
        }
        let mut style = String::new();
        if scale != 1.0 {
            style.push_str(&format!("font-size:{scale}em;"));
        }
        if weight != 0 {
            style.push_str(&format!("font-weight:{weight};"));
        }
        if italic {
            style.push_str("font-style:italic;");
        }
        if mono {
            style.push_str("font-family:ui-monospace,monospace;");
        }
        if strike {
            style.push_str("text-decoration:line-through;");
        }
        if matches!(
            role,
            exact_markdown::Role::Marker | exact_markdown::Role::Quote
        ) {
            style.push_str("opacity:0.62;");
        }
        let trimmed_href = href.trim();
        let link = !trimmed_href.is_empty()
            && role == exact_markdown::Role::Link
            && crate::sanitize::admit_url_scheme(&href, crate::sanitize::UrlSink::Href, &[])
                .is_ok()
            && url::Url::parse("https://markup.invalid/")
                .and_then(|base| base.join(trimmed_href))
                .is_ok_and(|u| matches!(u.scheme(), "http" | "https" | "mailto" | "tel"));
        let make = || {
            let mut node = Node::new(if link { "a" } else { "span" });
            if !style.is_empty() {
                node.attrs.insert("style".into(), style.clone());
            }
            if link {
                node.attrs.insert("href".into(), trimmed_href.into());
                let lower = trimmed_href.to_ascii_lowercase();
                if lower.starts_with("http:") || lower.starts_with("https:") {
                    node.attrs.insert("target".into(), "_blank".into());
                    node.attrs.insert("rel".into(), "external noopener".into());
                }
            }
            node
        };
        let lines = text.split('\n').collect::<Vec<_>>();
        for (i, line) in lines.iter().enumerate() {
            let newline = i + 1 < lines.len();
            if line.is_empty() && !newline {
                continue;
            }
            if start {
                start = false;
                paragraph = None;
                if indent > 0.0 {
                    let mut node = Node::new("span");
                    node.attrs.insert(
                        "style".into(),
                        format!("display:block;padding-left:{indent}px;"),
                    );
                    paragraph = Some(nodes.len());
                    nodes.push(node);
                }
            }
            let mut node = make();
            if hang {
                node.attrs.entry("style".into()).or_default().push_str("display:inline-flex;justify-content:flex-end;width:40px;white-space:pre;text-indent:0;");
                if let Some(at) = paragraph {
                    nodes[at]
                        .attrs
                        .entry("style".into())
                        .or_default()
                        .push_str("text-indent:-40px;");
                }
            }
            if newline {
                if !line.is_empty() {
                    let mut text = Node::new("span");
                    text.text = Some((*line).into());
                    node.children.push(text);
                }
                node.children.push(Node::new("br"));
            } else {
                node.text = Some((*line).into());
            }
            append(&mut nodes, paragraph).push(node);
            if newline {
                start = true;
            }
        }
    }
    Ok(Content { nodes })
}
