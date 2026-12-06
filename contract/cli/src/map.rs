//! Development-only source locations beside a plan, never inside its bytes.
//! @ref LLP 1035.005 D3; LLP 1035.002 D6.

use crate::{sources::Sources, BakeError, CompileError, RelatedLocation};
use contract_lower::{CaptureSites, Declared, Origin, Profile, Sites};
use contract_syntax::Span;
use sha2::{Digest, Sha256};
use std::io::Write;
use std::path::Path;

#[path = "component_costs.rs"]
mod component_costs;
#[path = "omitted_sites.rs"]
mod omitted_sites;
#[path = "selection_sites.rs"]
mod selection_sites;
#[path = "style_sites.rs"]
mod style_sites;

/// Whether an attribute writes paint rows alone (LLP 1122 D14): `set-row`
/// edits one; a layout row, a prop or a handler is the author's. The source
/// map marks a written row that is not (`layout`).
pub fn paint_row(a: &contract_syntax::Attr) -> bool {
    let rows = contract_lower::tags::rows(a);
    !rows.is_empty() && !rows.iter().any(|r| r.affects_layout())
}

/// Compiler-owned locations for plan nodes and named declarations.
/// Source files resolve through each span's identity, including slot fills and
/// declarations imported separately from their component call sites.
#[derive(Clone)]
pub struct SourceMap {
    sites: std::sync::Arc<Sites>,
    sources: std::sync::Arc<Sources>,
}

/// Compile for web publication with source ranges and surface signatures.
/// Capture omitted style rows only for development provenance.
/// Expand each component use inline for the web runtime.
pub fn compile_path_mapped_with_omissions(
    path: &std::path::Path,
    development_provenance: bool,
) -> Result<(exact_plan::Plan, SourceMap), CompileError> {
    let source = super::read_source(path)?;
    let capture = CaptureSites::Publication {
        omissions: development_provenance,
    };
    super::compile_path_warned_inline(path, &source, capture, true, Profile::Web, None)
        .and_then(|(plan, map)| {
            crate::check_plan_target(&plan, "web", map.as_ref(), path)?;
            Ok((plan, map.expect("map requested")))
        })
        .map_err(super::first)
}

/// SHA-256 of the final encoded plan, matching the development envelope.
pub fn plan_digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Revision of the authored Contract files, in public path order.
pub fn contract_revision<'a>(files: impl IntoIterator<Item = (&'a str, &'a str)>) -> [u8; 32] {
    let files: std::collections::BTreeMap<_, _> = files.into_iter().collect();
    let mut digest = Sha256::new();
    for (path, text) in files {
        for bytes in [path.as_bytes(), text.as_bytes()] {
            digest.update((bytes.len() as u64).to_le_bytes());
            digest.update(bytes);
        }
    }
    digest.finalize().into()
}

/// Wire spelling for a Contract source graph revision on a mounted-site request.
pub fn contract_revision_label(revision: &[u8; 32]) -> String {
    format!(
        "contract:{}",
        revision
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    )
}

impl SourceMap {
    pub(crate) fn parts(&self) -> (&Sites, &Sources) {
        (&self.sites, &self.sources)
    }

    pub(crate) fn new(sites: Sites, sources: Sources) -> Self {
        Self {
            sites: sites.into(),
            sources: sources.into(),
        }
    }

    /// The source files and their bytes as the compiler read them, in load order.
    pub fn compiled_sources(&self) -> impl Iterator<Item = (&std::path::Path, &str)> {
        self.sources
            .paths()
            .iter()
            .zip(&self.sources.texts)
            .map(|(path, text)| (path.as_path(), text.as_ref()))
    }

    /// The selected application design, when one is compiled.
    pub fn compiled_design(&self) -> Option<&std::path::Path> {
        self.sources
            .app_design_source
            .map(|id| self.sources.paths()[id].as_path())
    }

    /// Checked argument types of a surface call in this compilation's plan.
    pub fn surface_signature(
        &self,
        surface: exact_plan::SurfacesId,
    ) -> Option<&[contract_lower::SurfaceType]> {
        self.sites
            .surface_signatures
            .as_ref()?
            .get(&surface.0)
            .map(Vec::as_slice)
    }

    /// A producer compiled a verified copy of the app tree. Restore its original
    /// filenames by relative path, without reading newer source contents. Every
    /// source must belong to the captured tree; a refusal changes no locations.
    pub fn relocate_sources(
        &mut self,
        captured: &std::path::Path,
        original: &std::path::Path,
    ) -> Result<(), String> {
        self.relocate_sources_through(&[(captured.to_path_buf(), original.to_path_buf())])
    }

    /// [`relocate_sources`](Self::relocate_sources) through several captured
    /// directories: each pair maps the sources under its first path to the
    /// second, the first pair that holds a source winning.
    pub fn relocate_sources_through(
        &mut self,
        moves: &[(std::path::PathBuf, std::path::PathBuf)],
    ) -> Result<(), String> {
        std::sync::Arc::make_mut(&mut self.sources).relocate(moves)
    }

    /// Whether the source as compiled says `w` where it says it was
    /// written: its name at its place, then `=`. A row the compiler
    /// composed or renamed (an animation's longhands, a symbol's tint, a
    /// grouped field's `flex` made `flex-grow`) keeps another attribute's
    /// span and says nowhere (LLP 1122 D6, fail closed). `lines` keeps
    /// each source's line starts.
    fn written_there(
        &self,
        lines: &mut std::collections::HashMap<u32, Vec<usize>>,
        w: &contract_lower::Written,
    ) -> bool {
        let id = w.span.source_id;
        let Some(text) = self.sources.texts.get(id as usize) else {
            return false;
        };
        let starts = lines.entry(id).or_insert_with(|| {
            std::iter::once(0)
                .chain(text.match_indices('\n').map(|(i, _)| i + 1))
                .collect()
        });
        let Some(&start) = starts.get((w.span.line as usize).wrapping_sub(1)) else {
            return false;
        };
        let line = text[start..].split('\n').next().unwrap_or("");
        line.get((w.span.col as usize).wrapping_sub(1)..)
            .and_then(|rest| rest.strip_prefix(w.name.as_str()))
            .is_some_and(|rest| rest.trim_start_matches(' ').starts_with('='))
    }

    /// The attribute a base row came from (LLP 1122 D6), `set-row`'s
    /// address, and its name as written (a shorthand's for an expansion:
    /// `padding` for `padding_top`).
    fn written(
        &self,
        out: &mut Vec<u8>,
        lines: &mut std::collections::HashMap<u32, Vec<usize>>,
        origin: &Origin,
    ) {
        let Some(w) = origin.written().filter(|w| self.written_there(lines, w)) else {
            return;
        };
        out.extend_from_slice(b",\"at\":{");
        self.at(out, w.span);
        out.extend_from_slice(b"},\"attr\":");
        quote(out, &w.name);
        // A layout row (LLP 1122 D14), which `set-row` refuses by this same
        // test: said, so a client offers it no edit. The value is empty:
        // `tags::rows` reads it only for `resize`, a handler when an ident
        // or call, never a written row.
        let written = contract_syntax::Attr {
            name: w.name.clone(),
            value: contract_syntax::Expr::Str(String::new(), w.span),
            span: w.span,
            written: true,
        };
        if !crate::paint_row(&written) {
            out.extend_from_slice(b",\"layout\":true");
        }
    }

    fn at(&self, out: &mut Vec<u8>, span: Span) {
        Self::at_file(out, span, &self.sources.path(span).to_string_lossy());
    }

    fn at_file(out: &mut Vec<u8>, span: Span, file: &str) {
        out.extend_from_slice(b"\"file\":");
        quote(out, file);
        write!(
            out,
            ",\"line\":{},\"col\":{},\"end_col\":{}",
            span.line, span.col, span.end_col
        )
        .unwrap();
    }

    /// Site `site`'s chain as the page's walk up its own tree takes it (host/web-js/inspect-dev.js `selectUp`):
    /// from the node, each plan ancestor whose instance is one not yet seen is a step. Each step is
    /// `(call, at, slot)`: a lexical ancestor `at` is reached through the call of its child on the way
    /// (`call`), as the map's `chain` writes it; any other instance is a slot's host, named by its own call.
    /// None when the steps are the chain itself (no fill on the way, no instance without elements).
    fn steps(&self, site: usize, copies: &[usize]) -> Option<Vec<(u32, u32, bool)>> {
        let (nodes, instances) = (&self.sites.nodes, &self.sites.instances);
        let node = &nodes[site];
        let mut lexical = Vec::new();
        let mut at = node.instance;
        while let Some(parent) = instances[at as usize].parent {
            instances[at as usize].span?;
            lexical.push((at, parent, false));
            at = parent;
        }
        let (mut seen, mut from, mut steps) = (
            vec![copies[node.instance as usize]],
            node.instance,
            Vec::new(),
        );
        let mut up = node.parent;
        while let Some(p) = up {
            let x = nodes[p as usize].instance;
            let k = copies[x as usize];
            if !seen.contains(&k) {
                seen.push(k);
                // The child of `x` on `from`'s lexical chain, if `x` is a lexical ancestor of it.
                let mut child = from;
                let lexical_step = loop {
                    match instances[child as usize].parent {
                        Some(parent) if parent == x => break Some(child),
                        Some(parent) => child = parent,
                        None => break None,
                    }
                };
                instances[lexical_step.unwrap_or(x) as usize].span?;
                steps.push(match lexical_step {
                    Some(call) => (call, x, false),
                    None => (x, x, true),
                });
                from = x;
            }
            up = nodes[p as usize].parent;
        }
        (steps != lexical).then_some(steps)
    }

    fn declarations(
        &self,
        out: &mut Vec<u8>,
        declarations: &[Declared],
        public: bool,
    ) -> Result<(), String> {
        out.push(b'{');
        for (i, declaration) in declarations.iter().enumerate() {
            if i != 0 {
                out.push(b',');
            }
            quote(out, &declaration.name);
            out.extend_from_slice(b":{");
            if public {
                Self::at_file(out, declaration.span, self.public_name(declaration.span)?);
            } else {
                self.at(out, declaration.span);
            }
            out.extend_from_slice(b",\"component\":");
            quote(
                out,
                declaration
                    .component
                    .as_deref()
                    .unwrap_or(&self.sites.instances[declaration.instance as usize].component),
            );
            out.push(b'}');
        }
        out.push(b'}');
        Ok(())
    }

    /// The assignment identified by action index and relative StoreSlot offset.
    pub fn write(&self, pc: u64) -> Option<(&std::path::Path, (Span, Span))> {
        let (_, span) = self.sites.writes.iter().find(|(at, _)| *at == pc)?;
        let end = self.sites.extents.get(span).copied().unwrap_or(*span);
        Some((self.sources.path(*span), (*span, end)))
    }

    /// Where plan node `node` was declared: its file, its first token and its last. The
    /// declaration runs through its last authored token, its children's included, so the
    /// range is the text an edit of the declaration replaces.
    pub fn node(&self, node: usize) -> Option<(&std::path::Path, (Span, Span))> {
        let site = self.sites.nodes.get(node)?;
        Some((self.sources.path(site.span), (site.span, site.end)))
    }

    /// The shared definition holding the plan node, when its component was compiled once.
    pub fn node_component(&self, node: usize) -> Option<exact_plan::ComponentDefsId> {
        self.sites.nodes.get(node)?.component_def
    }

    /// The attribute that authored the plan node's base style row.
    pub fn written_style(
        &self,
        node: usize,
        row: exact_kernel::StyleId,
    ) -> Option<&contract_lower::Written> {
        let (_, origin) = self
            .sites
            .nodes
            .get(node)?
            .rows
            .iter()
            .find(|(id, _)| *id == row)?;
        origin
            .written()
            .filter(|w| self.written_there(&mut Default::default(), w))
    }

    /// The source and full authored extent of a compiled use in plan order.
    pub fn component_use(
        &self,
        id: exact_plan::ComponentUsesId,
    ) -> Option<(&std::path::Path, (Span, Span))> {
        let (span, end) = *self.sites.component_uses.get(id.0 as usize)?;
        Some((self.sources.path(span), (span, end)))
    }

    /// Where plan region `region` was declared: its `if`, `for` or `match`, first token and
    /// last.
    pub fn region(&self, region: usize) -> Option<(&std::path::Path, (Span, Span))> {
        let (span, end) = *self.sites.region_spans.get(region)?;
        Some((self.sources.path(span), (span, end)))
    }

    /// Source buttons D9's migration must make explicitly bare. These facts
    /// come from lowering's admission check and merged rows, never source text.
    pub fn button_migrations(&self) -> Vec<(&std::path::Path, Span)> {
        self.sites
            .nodes
            .iter()
            .filter(|node| node.button.as_ref().is_some_and(|b| b.migrate))
            .map(|node| (self.sources.path(node.span), node.span))
            .collect()
    }

    /// Where the plan's slot, derive, resource or action named `name` was declared.
    pub fn declared(&self, name: &str) -> Option<(&std::path::Path, Span)> {
        let d = self
            .sites
            .slots
            .iter()
            .chain(&self.sites.derives)
            .chain(&self.sites.resources)
            .chain(&self.sites.actions)
            .find(|d| d.name == name)?;
        Some((self.sources.path(d.span), d.span))
    }

    /// Resolve a bake refusal through the node the runner actually measured.
    /// Refusals without a node keep an absent file and zero source range.
    pub fn bake_error(&self, error: &BakeError) -> CompileError {
        let (id, message, site) = match error {
            BakeError::Lint { id, message, site } => (*id, message.clone(), *site),
            BakeError::Runner(_) => ("bake-runner", error.to_string(), None),
        };
        let node = site.and_then(|site| self.sites.nodes.get(site.0 as usize));
        let mut related = Vec::new();
        if let Some(node) = node {
            let mut instance = node.instance as usize;
            while let Some((parent, span)) = self.sites.instances[instance]
                .parent
                .zip(self.sites.instances[instance].span)
            {
                let call = &self.sites.instances[instance];
                related.push(RelatedLocation {
                    span,
                    file: Some(self.sources.path(span).to_path_buf()),
                    note: format!("`{}` is instantiated here", call.component),
                });
                instance = parent as usize;
            }
        }
        CompileError {
            pass: "bake",
            id: id.into(),
            message,
            span: node.map_or_else(Span::default, |node| node.span),
            file: node.map(|node| self.sources.path(node.span).into()),
            related: related.into_boxed_slice(),
        }
    }

    /// What each component costs the plan: every use is
    /// inlined, so a component's plan nodes are its instances' nodes,
    /// including those of the components it uses. `(component, instances,
    /// nodes)`, most nodes first; the root is left out.
    pub fn component_costs(&self) -> Vec<(String, usize, usize)> {
        let mut costs: std::collections::BTreeMap<&str, (usize, usize)> = Default::default();
        for inst in self.sites.instances.iter().skip(1) {
            costs.entry(inst.component.as_str()).or_default().0 += 1;
        }
        for node in &self.sites.nodes {
            let mut instance = node.instance as usize;
            let mut seen: Vec<&str> = Vec::new();
            while instance != 0 {
                let name = self.sites.instances[instance].component.as_str();
                if !seen.contains(&name) {
                    seen.push(name);
                    costs.entry(name).or_default().1 += 1;
                }
                match self.sites.instances[instance].parent {
                    Some(parent) => instance = parent as usize,
                    None => break,
                }
            }
        }
        let mut out: Vec<(String, usize, usize)> = costs
            .into_iter()
            .map(|(name, (uses, nodes))| (name.to_string(), uses, nodes))
            .collect();
        out.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));
        out
    }

    /// Values, so the caller supplies the encoded bytes *after* baking.
    /// `nodes[site].bare_reason` is the first default-button refusal (LLP 1104
    /// D2). The agent can join it by plan digest and site, as it joins row
    /// origins, and render `bare: <reason>` in `layout`. Hosts need no new prop.
    pub fn json(&self, plan_bytes: &[u8]) -> String {
        // Serialize directly: no second tree of JSON objects proportional to
        // all nodes and repeated call chains on the edit-to-plan path.
        let mut out = Vec::with_capacity(self.sites.nodes.len() * 256);
        let mut lines = std::collections::HashMap::new();
        out.extend_from_slice(b"{\"digest\":");
        quote(&mut out, &plan_digest(plan_bytes));
        out.extend_from_slice(b",\"nodes\":[");
        let (mut walks, mut walk_index) = (
            Vec::<Vec<usize>>::new(),
            std::collections::HashMap::<Vec<usize>, usize>::new(),
        );
        // Each instance's copy, as `copies` keys one: its call-site chain (one call expanded twice is one copy).
        let mut copies = Vec::with_capacity(self.sites.instances.len());
        let mut copy_ids = std::collections::HashMap::<(Span, usize), usize>::new();
        for instance in &self.sites.instances {
            let id = instance.parent.zip(instance.span).map(|(p, span)| {
                let next = copy_ids.len() + 1;
                *copy_ids.entry((span, copies[p as usize])).or_insert(next)
            });
            copies.push(id.unwrap_or(0));
        }
        let (mut walk_steps, mut step_index) = (
            Vec::<Vec<u8>>::new(),
            std::collections::HashMap::<Vec<u8>, usize>::new(),
        );
        for (i, node) in self.sites.nodes.iter().enumerate() {
            if i != 0 {
                out.push(b',');
            }
            out.push(b'{');
            self.at(&mut out, node.span);
            write!(
                out,
                ",\"end_line\":{},\"extent_col\":{}",
                node.end.line, node.end.end_col
            )
            .unwrap();
            out.extend_from_slice(b",\"component\":");
            quote(
                &mut out,
                &self.sites.instances[node.instance as usize].component,
            );
            // The part its element is named as (LLP 1139 D5).
            if let Some(part) = &node.part {
                out.extend_from_slice(b",\"part\":");
                quote(&mut out, part);
            }
            // The exported library component it is of (LLP 1139 D5).
            if let Some(identity) = &node.library {
                out.extend_from_slice(b",\"library\":");
                quote(&mut out, identity);
            }
            out.extend_from_slice(b",\"chain\":[");
            let mut instance = node.instance as usize;
            let mut first = true;
            while let Some((parent, span)) = self.sites.instances[instance]
                .parent
                .zip(self.sites.instances[instance].span)
                .filter(|_| node.component_def.is_none())
            {
                if !first {
                    out.push(b',');
                }
                first = false;
                out.push(b'{');
                self.at(&mut out, span);
                out.extend_from_slice(b",\"component\":");
                quote(&mut out, &self.sites.instances[parent as usize].component);
                out.push(b'}');
                instance = parent as usize;
            }
            out.push(b']');
            // The chain as a page's walk up its tree meets it, where that differs: a slot's host is a step, a
            // component that only renders another none (stage 15 D3). Written once in `walks`, each node naming
            // its own by index (`walk`): the copies of a component share theirs.
            if let Some(steps) = node
                .component_def
                .is_none()
                .then(|| self.steps(i, &copies))
                .flatten()
            {
                // (Each step once in `walk_steps`, each walk a list of their indices: hosts and calls repeat.)
                let walk: Vec<usize> = steps
                    .into_iter()
                    .map(|(call, at, slot)| {
                        let mut step = Vec::new();
                        step.push(b'{');
                        self.at(
                            &mut step,
                            self.sites.instances[call as usize]
                                .span
                                .expect("walk step has a caller span"),
                        );
                        step.extend_from_slice(b",\"component\":");
                        quote(&mut step, &self.sites.instances[at as usize].component);
                        if slot {
                            step.extend_from_slice(b",\"slot\":true");
                        }
                        step.push(b'}');
                        let next = step_index.len();
                        *step_index.entry(step.clone()).or_insert_with(|| {
                            walk_steps.push(step);
                            next
                        })
                    })
                    .collect();
                let next = walk_index.len();
                let index = *walk_index.entry(walk.clone()).or_insert_with(|| {
                    walks.push(walk);
                    next
                });
                write!(out, ",\"walk\":{index}").unwrap();
            }
            if let Some(reason) = node.button.as_ref().and_then(|b| b.bare_reason.as_deref()) {
                out.extend_from_slice(b",\"bare_reason\":");
                quote(&mut out, reason);
                out.extend_from_slice(b",\"bindings\":[");
            } else {
                out.extend_from_slice(b",\"bindings\":[");
            }
            // Each row once: its base value's origin and place where a base row writes it
            // (none for a row only a state part writes, a press row among them), and each
            // state part that writes it, `:active`'s press paint and the looks' rows, keyed
            // by (row, state), never by row alone.
            let mut rows: Vec<(exact_kernel::StyleId, Option<&Origin>, Vec<&Origin>)> = Vec::new();
            for (row, origin) in &node.rows {
                match origin {
                    Origin::State { .. } => rows.push((*row, None, vec![origin])),
                    Origin::Folded { base, parts } => {
                        rows.push((*row, base.as_deref(), parts.iter().collect()))
                    }
                    _ => rows.push((*row, Some(origin), Vec::new())),
                }
            }
            for (row, origin) in node.looks.iter().flat_map(|(_, rows)| rows) {
                match rows.iter_mut().find(|(r, ..)| r == row) {
                    Some((.., states)) => states.push(origin),
                    None => rows.push((*row, None, vec![origin])),
                }
            }
            for (i, (row, base, states)) in rows.iter().enumerate() {
                if i != 0 {
                    out.push(b',');
                }
                out.extend_from_slice(b"{\"row\":");
                quote(&mut out, row.name());
                if let Some(origin) = base {
                    out.extend_from_slice(b",\"origin\":");
                    quote(&mut out, &origin.label());
                    self.written(&mut out, &mut lines, origin);
                }
                // Each state part's row: its state, origin and where it is written (LLP 1121 D8).
                for (i, part) in states.iter().enumerate() {
                    let Origin::State { of, state, span } = part else {
                        continue;
                    };
                    out.extend_from_slice(if i == 0 { b",\"states\":[" } else { b"," });
                    out.extend_from_slice(b"{\"state\":");
                    quote(&mut out, state);
                    out.extend_from_slice(b",\"origin\":");
                    quote(&mut out, &of.label());
                    // (A conditional class's part is either style's, as its
                    // base row is: it says nowhere.)
                    if !matches!(&**of, Origin::Class(label, _) if label.contains('/')) {
                        out.extend_from_slice(b",\"at\":{");
                        self.at(&mut out, *span);
                        out.push(b'}');
                    }
                    out.push(b'}');
                }
                if !states.is_empty() {
                    out.push(b']');
                }
                out.push(b'}');
            }
            out.extend_from_slice(b"]}");
        }
        // Each source as compiled (LLP 1122 D5): a reader checks a file it
        // joins against its digest, and fails closed on one that moved.
        out.extend_from_slice(b"],\"sources\":[");
        for (i, (path, digest)) in self.sources.digested().enumerate() {
            if i != 0 {
                out.push(b',');
            }
            out.extend_from_slice(b"{\"file\":");
            quote(&mut out, &path.to_string_lossy());
            out.extend_from_slice(b",\"sha256\":");
            quote(&mut out, digest);
            // Its components' identities' home (LLP 1121 D15): a param's full name,
            // `<home>#<component>.<param>`, from the file it is read in (LLP 1122).
            if let Some(home) = self.sources.home(i) {
                out.extend_from_slice(b",\"home\":");
                quote(&mut out, home);
            }
            out.push(b'}');
        }
        out.push(b']');
        if !walks.is_empty() {
            out.extend_from_slice(b",\"walk_steps\":[");
            out.extend_from_slice(&walk_steps.join(&b',')[..]);
            out.extend_from_slice(b"],\"walks\":[");
            for (k, walk) in walks.iter().enumerate() {
                if k != 0 {
                    out.push(b',');
                }
                let list: Vec<String> = walk.iter().map(usize::to_string).collect();
                write!(out, "[{}]", list.join(",")).unwrap();
            }
            out.push(b']');
        }
        self.write_declarations(&mut out, false)
            .expect("the full map retains the compiler's paths");
        if !self.sites.component_uses.is_empty() {
            out.extend_from_slice(b",\"component_uses\":[");
            for (i, &(span, end)) in self.sites.component_uses.iter().enumerate() {
                if i != 0 {
                    out.push(b',');
                }
                out.push(b'{');
                self.at(&mut out, span);
                write!(
                    out,
                    ",\"end_line\":{},\"extent_col\":{}}}",
                    end.line, end.end_col
                )
                .unwrap();
            }
            out.push(b']');
        }
        out.push(b'}');
        String::from_utf8(out).expect("JSON serialization is UTF-8")
    }

    /// Only the declarations an engine's journal needs at open.
    pub fn declarations_json(&self) -> Result<String, String> {
        let mut out = vec![b'{'];
        self.write_declarations(&mut out, true)?;
        out.push(b'}');
        Ok(String::from_utf8(out).expect("JSON serialization is UTF-8"))
    }

    fn write_declarations(&self, out: &mut Vec<u8>, public: bool) -> Result<(), String> {
        let sections = [
            ("slots", &self.sites.slots),
            ("derives", &self.sites.derives),
            ("resources", &self.sites.resources),
            ("actions", &self.sites.actions),
        ];
        for (i, (kind, declarations)) in sections.into_iter().enumerate() {
            if !public || i != 0 {
                out.push(b',');
            }
            quote(out, kind);
            out.push(b':');
            self.declarations(out, declarations, public)?;
        }
        Ok(())
    }
}

fn quote(out: &mut Vec<u8>, value: &str) {
    serde_json::to_writer(out, value).expect("writing JSON into a Vec cannot fail");
}

/// A development location, with byte offsets and one-based printed positions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DevelopmentLocation {
    /// The source's public identity.
    pub path: String,
    /// Byte offsets of the declaration's first token and past its last.
    pub range: [u32; 2],
    /// Line and column of each end: `[line, col, end_line, end_col]`.
    pub position: [u32; 4],
}
/// Byte ranges for compiled uses, sharing one public path per source file.
#[derive(Default)]
pub struct ComponentLocations {
    paths: Vec<std::path::PathBuf>,
    ranges: Vec<UseLocation>,
}

type FileRange = (u32, [u32; 2]);

struct UseLocation {
    call: FileRange,
    enclosing: Option<Box<[FileRange]>>,
}

impl ComponentLocations {
    /// Read the public path and byte offsets of a compiled use.
    pub fn get(&self, id: exact_plan::ComponentUsesId) -> Option<(&Path, [u32; 2])> {
        let (file, range) = self.ranges.get(id.0 as usize)?.call;
        Some((&self.paths[file as usize], range))
    }

    /// The authored extent of each compiled use, in use order.
    pub fn calls(&self) -> impl Iterator<Item = (&Path, [u32; 2])> {
        self.ranges.iter().map(|use_site| {
            let (file, range) = use_site.call;
            (self.paths[file as usize].as_path(), range)
        })
    }

    /// The enclosing callers, innermost first, when the call has one authored expansion.
    pub fn enclosing(
        &self,
        id: exact_plan::ComponentUsesId,
    ) -> Option<impl Iterator<Item = (&Path, [u32; 2])>> {
        let enclosing = self.ranges.get(id.0 as usize)?.enclosing.as_deref()?;
        Some(
            enclosing
                .iter()
                .map(|&(file, range)| (self.paths[file as usize].as_path(), range)),
        )
    }
}

/// One lookup for source-backed and delivered development sessions.
pub struct DevelopmentTable {
    plan_digest: [u8; 32],
    entries: std::collections::BTreeMap<(u8, u64), DevelopmentLocation>,
    contract_revision: Option<String>,
}
const COMPONENT_USE_SITE: u8 = 8;
const CONTRACT_REVISION: u8 = 9;

impl DevelopmentTable {
    /// The plan identity validated when this table was read.
    pub fn plan_digest(&self) -> [u8; 32] {
        self.plan_digest
    }

    /// The location of plan node `id` (kind 0), write `id` (kind 1) or region `id` (kind 2).
    pub fn get(&self, kind: u8, id: u64) -> Option<&DevelopmentLocation> {
        self.entries.get(&(kind, id))
    }

    /// The Contract source revision captured by this development publication.
    pub fn contract_revision(&self) -> Option<&str> {
        self.contract_revision.as_deref()
    }

    /// Every node's authored site, in plan order.
    pub fn node_locations(&self) -> impl Iterator<Item = (u64, &DevelopmentLocation)> {
        self.entries
            .range((0, 0)..(1, 0))
            .map(|(&(_, id), location)| (id, location))
    }

    /// Where this use of a shared component body was authored.
    pub fn component_use(&self, id: exact_plan::ComponentUsesId) -> Option<&DevelopmentLocation> {
        self.get(COMPONENT_USE_SITE, id.0.into())
    }
    /// Nodes whose complete compiler extent contains this one-based source position.
    /// The smallest containing extent wins; an enclosing view is not the producer
    /// of a declaration's inner line. Expanded copies at that same extent all stay.
    pub fn nodes_at(&self, path: &str, line: u32, col: u32) -> Vec<(u64, &DevelopmentLocation)> {
        if line == 0 || col == 0 {
            return Vec::new();
        }
        let matches: Vec<_> = self
            .node_locations()
            .filter_map(|(id, site)| {
                let [first, left, last, right] = site.position;
                (site.path == path && (first, left) <= (line, col) && (line, col) < (last, right))
                    .then_some((id, site))
            })
            .collect();
        let width = matches.iter().map(|(_, s)| s.range[1] - s.range[0]).min();
        matches
            .into_iter()
            .filter(|(_, s)| Some(s.range[1] - s.range[0]) == width)
            .collect()
    }
}
pub(crate) fn public_path(path: &str) -> bool {
    let path = path.strip_prefix("exact:").unwrap_or(path);
    !path.is_empty()
        && !path.contains(['\\', ':', '\0'])
        && path
            .split('/')
            .all(|p| !p.is_empty() && p != "." && p != ".." && p != "~")
}
impl SourceMap {
    /// Build XST version 1 with compiler-recorded public source identities.
    pub fn development_table(
        &self,
        plan: &[u8],
        _app: &std::path::Path,
    ) -> Result<Vec<u8>, String> {
        self.development_table_with_uses(plan, true)
    }

    /// Encode the ordinary development sites, optionally including the component call sites.
    pub fn development_table_with_uses(&self, plan: &[u8], uses: bool) -> Result<Vec<u8>, String> {
        self.encode_sites(plan, uses, true)
    }

    /// Encode declaration provenance for verification without caller or revision records.
    pub fn verification_table(&self, plan: &[u8]) -> Result<Vec<u8>, String> {
        self.encode_sites(plan, false, false)
    }

    fn encode_sites(&self, plan: &[u8], uses: bool, revision: bool) -> Result<Vec<u8>, String> {
        let mut out = b"XST\x01".to_vec();
        out.extend_from_slice(&Sha256::digest(plan));
        let nodes = (0..self.sites.nodes.len()).map(|id| (0, id as u64));
        let writes = self.sites.writes.iter().map(|(pc, _)| (1, *pc));
        let regions = (0..self.sites.region_spans.len()).map(|id| (2, id as u64));
        let count = if uses {
            self.sites.component_uses.len()
        } else {
            0
        };
        let uses = (0..count).map(|id| (COMPONENT_USE_SITE, id as u64));
        let styles = self.style_sites(plan)?;
        let mut line_starts = std::collections::HashMap::<u32, Vec<usize>>::new();
        let ordinary = nodes
            .chain(writes)
            .chain(regions)
            .chain(uses)
            .map(|(kind, id)| (kind, id, None));
        for (kind, id, style) in
            ordinary.chain(styles.into_iter().map(|(k, i, s, e)| (k, i, Some((s, e)))))
        {
            let (span, end) = if let Some(style) = style {
                style
            } else {
                match kind {
                    0 => self.node(id as usize),
                    1 => self.write(id),
                    COMPONENT_USE_SITE => {
                        self.component_use(exact_plan::ComponentUsesId(id as u32))
                    }
                    _ => self.region(id as usize),
                }
                .ok_or("development sites: missing source range; rebuild the mapped plan")?
                .1
            };
            let at = self.development_location(span, end, &mut line_starts)?;
            out.push(kind);
            out.extend_from_slice(&id.to_le_bytes());
            out.extend_from_slice(
                &u32::try_from(at.path.len())
                    .map_err(|_| "development sites: path too long")?
                    .to_le_bytes(),
            );
            out.extend_from_slice(at.path.as_bytes());
            for n in at.range.into_iter().chain(at.position) {
                out.extend_from_slice(&n.to_le_bytes());
            }
        }
        if revision {
            let files = self
                .compiled_sources()
                .enumerate()
                .filter_map(|(i, (path, text))| {
                    if path.extension().is_none_or(|ext| ext != "contract")
                        || matches!(
                            self.sources.origins[i],
                            crate::Origin::Builtin | crate::Origin::Pinned(_)
                        )
                    {
                        return None;
                    }
                    Some((self.sources.home(i)?, text))
                });
            out.push(CONTRACT_REVISION);
            out.extend_from_slice(&contract_revision(files));
        }
        out.extend_from_slice(&Sha256::digest(&out));
        Ok(out)
    }
    /// Whether lowering enabled caller capture, even when the plan has no uses.
    pub fn captures_callers(&self) -> bool {
        self.sites.captures_callers()
    }

    /// The number of caller extents captured during lowering.
    pub fn component_use_count(&self) -> usize {
        self.sites.component_uses.len()
    }

    /// The total caller records in the inline expansion and compiled use tables.
    pub fn caller_record_count(&self) -> usize {
        self.component_use_count()
            + self
                .sites
                .instances
                .iter()
                .filter(|instance| instance.parent.is_some() && instance.span.is_some())
                .count()
    }

    /// Translate caller extents before the compiler's sources are dropped.
    pub fn component_locations(&self) -> Result<ComponentLocations, String> {
        let mut table = ComponentLocations::default();
        if self.sites.component_uses.is_empty() {
            return Ok(table);
        }
        let instances = &self.sites.instances;
        let mut expansions = std::collections::BTreeMap::new();
        for instance in instances {
            if let Some(span) = instance.span {
                expansions
                    .entry(span)
                    .and_modify(|parent| *parent = None)
                    .or_insert(instance.parent);
            }
        }
        let mut files = std::collections::HashMap::new();
        let mut lines = Default::default();
        let mut location = |span: Span, end: Span| -> Result<FileRange, String> {
            let file = match files.entry(span.source_id) {
                std::collections::hash_map::Entry::Occupied(entry) => *entry.get(),
                std::collections::hash_map::Entry::Vacant(entry) => {
                    let path = self.public_name(span)?;
                    let index = table.paths.len() as u32;
                    table.paths.push(path.into());
                    *entry.insert(index)
                }
            };
            let range = self.source_range(span, end, &mut lines)?;
            Ok((file, range))
        };
        for &(span, end) in &self.sites.component_uses {
            let call = location(span, end)?;
            let enclosing = (|| {
                let mut parent = expansions.get(&span).copied().flatten()?;
                let mut enclosing = Vec::new();
                while let Some(outer) = instances[parent as usize].parent {
                    let span = instances[parent as usize].span?;
                    let end = self.sites.extents.get(&span).copied().unwrap_or(span);
                    enclosing.push(location(span, end).ok()?);
                    parent = outer;
                }
                Some(enclosing.into_boxed_slice())
            })();
            table.ranges.push(UseLocation { call, enclosing });
        }
        Ok(table)
    }

    fn public_name(&self, span: Span) -> Result<&str, String> {
        self.sources
            .home(span.source_id as usize)
            .filter(|p| public_path(p))
            .ok_or_else(|| {
                "development sites: source needs a public identity; name its package".into()
            })
    }

    fn development_location(
        &self,
        span: Span,
        end: Span,
        line_starts: &mut std::collections::HashMap<u32, Vec<usize>>,
    ) -> Result<DevelopmentLocation, String> {
        Ok(DevelopmentLocation {
            path: self.public_name(span)?.into(),
            range: self.source_range(span, end, line_starts)?,
            position: [span.line, span.col, end.line, end.end_col],
        })
    }

    fn source_range(
        &self,
        span: Span,
        end: Span,
        line_starts: &mut std::collections::HashMap<u32, Vec<usize>>,
    ) -> Result<[u32; 2], String> {
        let text = &self.sources.texts[span.source_id as usize];
        let starts = line_starts.entry(span.source_id).or_insert_with(|| {
            std::iter::once(0)
                .chain(text.match_indices('\n').map(|(i, _)| i + 1))
                .collect()
        });
        let offset = |line: u32, col: u32| -> Result<u32, String> {
            let start = starts
                .get(
                    line.checked_sub(1)
                        .ok_or("development sites: invalid line")? as usize,
                )
                .ok_or("development sites: invalid line")?;
            let at = start
                .checked_add(
                    col.checked_sub(1)
                        .ok_or("development sites: invalid column")? as usize,
                )
                .filter(|at| *at <= text.len())
                .ok_or("development sites: invalid offset")?;
            u32::try_from(at).map_err(|_| "development sites: source exceeds u32 offsets".into())
        };
        Ok([offset(span.line, span.col)?, offset(end.line, end.end_col)?])
    }

    /// Validate before lookup; the reader needs neither a compiler nor source files.
    #[inline(never)]
    pub fn read_development_table(bytes: &[u8], plan: &[u8]) -> Result<DevelopmentTable, String> {
        let invalid = "development sites: corrupt table; rebuild the development bundle";
        if bytes.len() < 68 || &bytes[..4] != b"XST\x01" {
            return Err(invalid.into());
        }
        let plan_digest: [u8; 32] = bytes[4..36].try_into().map_err(|_| invalid)?;
        if plan_digest[..] != Sha256::digest(plan)[..] {
            return Err(
                "development sites: plan digest mismatch; rebuild the development bundle".into(),
            );
        }
        let (mut input, checksum) = bytes.split_at(bytes.len() - 32);
        if Sha256::digest(input)[..] != *checksum {
            return Err(invalid.into());
        }
        input = &input[36..];
        let mut entries = std::collections::BTreeMap::new();
        fn take<'a>(input: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
            let out = input.get(..n)?;
            *input = &input[n..];
            Some(out)
        }
        let read = |input: &mut &[u8]| -> Option<((u8, u64), DevelopmentLocation)> {
            let kind = take(input, 1)?[0];
            let id = u64::from_le_bytes(take(input, 8)?.try_into().ok()?);
            let len = u32::from_le_bytes(take(input, 4)?.try_into().ok()?) as usize;
            let path = std::str::from_utf8(take(input, len)?).ok()?.to_owned();
            let mut n = [0; 6];
            for value in &mut n {
                *value = u32::from_le_bytes(take(input, 4)?.try_into().ok()?);
            }
            if kind > COMPONENT_USE_SITE
                || !public_path(&path)
                || n[0] > n[1]
                || n[2..].contains(&0)
                || (n[2], n[3]) > (n[4], n[5])
            {
                return None;
            }
            Some((
                (kind, id),
                DevelopmentLocation {
                    path,
                    range: [n[0], n[1]],
                    position: [n[2], n[3], n[4], n[5]],
                },
            ))
        };
        let mut contract_revision = None;
        while let Some(&kind) = input.first() {
            if kind == CONTRACT_REVISION {
                let revision = input[1..].try_into().map_err(|_| invalid)?;
                contract_revision = Some(contract_revision_label(revision));
                break;
            }
            let (key, site) = read(&mut input).ok_or(invalid)?;
            if entries.insert(key, site).is_some() {
                return Err(invalid.into());
            }
        }
        Ok(DevelopmentTable {
            plan_digest,
            entries,
            contract_revision,
        })
    }
}

#[cfg(test)]
mod portable_tests {
    use super::*;
    use std::path::Path;

    fn compare(map: &SourceMap, table: &DevelopmentTable, _root: &Path) -> Result<(), String> {
        let offset = |text: &str, line: u32, col: u32| {
            text.split_inclusive('\n')
                .take(line as usize - 1)
                .map(str::len)
                .sum::<usize>() as u32
                + col
                - 1
        };
        for (kind, id) in (0..map.sites.nodes.len())
            .map(|i| (0, i as u64))
            .chain(map.sites.writes.iter().map(|(pc, _)| (1, *pc)))
        {
            let (_, (start, end)) = if kind == 0 {
                map.node(id as usize)
            } else {
                map.write(id)
            }
            .unwrap();
            let text = &map.sources.texts[start.source_id as usize];
            let site = table.get(kind, id).ok_or("missing site")?;
            if Some(site.path.as_str()) != map.sources.home(start.source_id as usize)
                || site.range
                    != [
                        offset(text, start.line, start.col),
                        offset(text, end.line, end.end_col),
                    ]
                || site.position != [start.line, start.col, end.line, end.end_col]
            {
                return Err("source range differs".into());
            }
        }
        Ok(())
    }

    #[test]
    fn portable_every_compiling_input_constructs_a_matching_table() {
        fn inputs(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    inputs(&path, out);
                } else if path.extension().is_some_and(|e| e == "contract") {
                    out.push(path);
                }
            }
        }
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut files = vec![];
        for dir in ["apps", "contract/corpus", "contract/reference"] {
            inputs(&root.join(dir), &mut files);
        }
        files.sort();
        let (mut compiled, mut constructed, mut style_writes, mut ported) = (0, 0, 0, 0);
        let mut failures = vec![];
        for path in &files {
            // An app with an origin collection is read as its ported envelope's plan.
            let (plan, map) = match crate::compile_path_mapped(path) {
                Ok(compiled) => compiled,
                Err(e) if e.id == "lower-collection-port" => match crate::compile_path_ported(path)
                {
                    Ok(crate::PortCompiled::Collection(app)) => {
                        ported += 1;
                        (app.plan.plan().clone(), app.map)
                    }
                    other => {
                        let other = other.map(|_| "an ordinary plan");
                        failures.push(format!("{}: ported: {other:?}", path.display()));
                        continue;
                    }
                },
                Err(_) => continue,
            };
            compiled += 1;
            let bytes = plan.encode();
            match map.development_table(&bytes, path.parent().unwrap()) {
                Ok(table) => {
                    constructed += 1;
                    let table = SourceMap::read_development_table(&table, &bytes).unwrap();
                    let (writes, missing) = style_writers(&plan, &table);
                    style_writes += writes;
                    failures.extend(
                        missing
                            .into_iter()
                            .map(|e| format!("{}: {e}", path.display())),
                    );

                    if let Err(e) = compare(&map, &table, path.parent().unwrap()) {
                        failures.push(format!("{}: {e}", path.display()));
                    }
                }
                Err(e) => failures.push(format!("{}: {e}", path.display())),
            }
        }
        println!(
            "portable inputs {}, compiled {compiled} ({ported} ported), constructed {constructed}",
            files.len()
        );
        println!(
            "compiler style writers {style_writes}; accepted {compiled}/{} inputs",
            files.len()
        );
        assert!(
            compiled >= 119,
            "the census must accept at least 119 corpus inputs"
        );
        assert!(
            style_writes > 0,
            "the census must observe emitted style writers"
        );
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    fn style_writers(plan: &exact_plan::Plan, table: &DevelopmentTable) -> (usize, Vec<String>) {
        let (mut writes, mut failures) = (0, vec![]);
        for (node, row) in plan.nodes.iter().enumerate() {
            for binding in row.bindings.iter().map(|b| plan.binding(b)) {
                if binding.kind != exact_plan::BindingKind::Style {
                    continue;
                }
                let id = ((node as u64) << 32) | binding.id as u64;
                let count = [3, 4, 5]
                    .into_iter()
                    .filter(|kind| table.get(*kind, id).is_some())
                    .count();
                if count != 1 {
                    failures.push(format!(
                        "node {node} row {} has {count} origins",
                        binding.id
                    ));
                }
                writes += 1;
            }
        }
        (writes, failures)
    }
    #[test]
    fn seeded_style_writer_without_an_origin_is_refused() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/notes");
        let (plan, map) = crate::compile_path_mapped(&root.join("app.contract")).unwrap();
        let bytes = map.development_table(&plan.encode(), &root).unwrap();
        let mut table = SourceMap::read_development_table(&bytes, &plan.encode()).unwrap();
        let (writers, failures) = style_writers(&plan, &table);
        assert!(writers > 0 && failures.is_empty());
        let key = *table
            .entries
            .keys()
            .find(|(kind, _)| (3..=5).contains(kind))
            .unwrap();
        table.entries.remove(&key).unwrap();
        let (seeded_writers, failures) = style_writers(&plan, &table);
        assert_eq!(seeded_writers, writers);
        assert_eq!(failures.len(), 1, "{failures:?}");
        assert!(failures[0].ends_with("has 0 origins"));
        eprintln!("writer census refuses a missing origin: {}", failures[0]);
    }

    fn resign(bytes: &mut [u8]) {
        let end = bytes.len() - 32;
        let checksum = Sha256::digest(&bytes[..end]);
        bytes[end..].copy_from_slice(&checksum);
    }
    #[test]
    fn portable_public_identities_include_builtins_and_linked_packages() {
        assert!(public_path("exact:content"));
        assert!(public_path("@scope/site-kit/card.contract"));
        #[cfg(unix)]
        {
            let dir = std::env::temp_dir().join(format!("sites-linked-{}", std::process::id()));
            let app = dir.join("app");
            let package = dir.join("package");
            std::fs::create_dir_all(app.join("node_modules")).unwrap();
            std::fs::create_dir_all(&package).unwrap();
            std::fs::write(
                package.join("package.json"),
                r#"{"name":"site-kit","version":"1.0.0"}"#,
            )
            .unwrap();
            std::fs::write(
                package.join("index.contract"),
                "component Card\n  view\n    text \"card\"\n",
            )
            .unwrap();
            std::os::unix::fs::symlink(&package, app.join("node_modules/site-kit")).unwrap();
            std::fs::write(
                app.join("app.contract"),
                "use Card from \"site-kit\"\ncomponent App\n  view\n    Card()\n",
            )
            .unwrap();
            let (plan, map) = crate::compile_path_mapped(&app.join("app.contract")).unwrap();
            let bytes = map.development_table(&plan.encode(), &app).unwrap();
            let table = SourceMap::read_development_table(&bytes, &plan.encode()).unwrap();
            assert!(table
                .entries
                .values()
                .any(|s| s.path == "site-kit/index.contract"));
            assert_eq!(compare(&map, &table, &app), Ok(()));
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn portable_paths_refuse_absolute_parent_and_platform_paths() {
        for path in [
            "/app.contract",
            "../app.contract",
            "a/../app.contract",
            "C:/app.contract",
            "a\\app.contract",
            "~",
            "a//app.contract",
            "exact:/app.contract",
            "exact:exact:content",
            "exact:../app.contract",
            "exact:C:/app.contract",
            "a/./b",
            "a/~/b",
            "a\0b",
        ] {
            assert!(!public_path(path));
        }
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/hello");
        let (plan, map) = crate::compile_path_mapped(&root.join("app.contract")).unwrap();
        let plan = plan.encode();
        let mut bytes = map.development_table(&plan, &root).unwrap();
        bytes[49] = b'/';
        resign(&mut bytes);
        assert!(SourceMap::read_development_table(&bytes, &plan).is_err());
    }
    #[test]
    fn portable_sites_match_maps_and_refuse_seeded_shift_and_wrong_digest() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .unwrap();
        for app in ["hello", "notes"] {
            let directory = root.join("apps").join(app);
            let (plan, map) = crate::compile_path_mapped(&directory.join("app.contract")).unwrap();
            assert_eq!(map.sites.nodes.len(), plan.nodes.len());
            let mut writes = 0;
            for (index, action) in plan.actions.iter().enumerate() {
                for instruction in exact_runner::vm::instructions(plan.code(action.body)) {
                    let instruction = instruction.unwrap();
                    if instruction.op == exact_plan::Opcode::StoreSlot {
                        let pc = ((index as u64) << 32) | instruction.pc as u64;
                        assert!(map.write(pc).is_some(), "plan write lacks a source range");
                        writes += 1;
                    }
                }
            }
            assert_eq!(writes, map.sites.writes.len());
            println!("{app}: {} nodes, {writes} writes", plan.nodes.len());
            let plan = plan.encode();
            let bytes = map.development_table(&plan, &directory).unwrap();
            println!("{app}: {} table bytes", bytes.len());
            let table = SourceMap::read_development_table(&bytes, &plan).unwrap();
            assert_eq!(compare(&map, &table, &directory), Ok(()));
            let mut shifted = bytes.clone();
            let locations_end = shifted.len() - 32 - 33;
            assert_eq!(shifted[locations_end], CONTRACT_REVISION);
            let mut at = 36;
            while at < locations_end {
                let len = u32::from_le_bytes(shifted[at + 9..at + 13].try_into().unwrap()) as usize;
                at += 13 + len;
                for start in [at, at + 4] {
                    let n = u32::from_le_bytes(shifted[start..start + 4].try_into().unwrap()) + 1;
                    shifted[start..start + 4].copy_from_slice(&n.to_le_bytes());
                }
                at += 24;
            }
            assert_eq!(at, locations_end);
            resign(&mut shifted);
            let shifted = SourceMap::read_development_table(&shifted, &plan).unwrap();
            assert!(
                compare(&map, &shifted, &directory).is_err(),
                "shift seed escaped oracle"
            );
            let check_digest =
                |reader: &dyn Fn(&[u8]) -> Result<DevelopmentTable, String>| match reader(
                    b"another plan",
                ) {
                    Err(error) if error.contains("digest") => Ok(()),
                    _ => Err("reader accepted the wrong plan"),
                };
            assert_eq!(
                check_digest(&|plan| SourceMap::read_development_table(&bytes, plan)),
                Ok(())
            );
            assert!(check_digest(&|_| SourceMap::read_development_table(&bytes, &plan)).is_err());
            for end in 0..bytes.len() {
                assert!(SourceMap::read_development_table(&bytes[..end], &plan).is_err());
            }
            for index in 0..bytes.len() {
                let mut corrupt = bytes.clone();
                corrupt[index] ^= 1;
                assert!(
                    SourceMap::read_development_table(&corrupt, &plan).is_err(),
                    "corruption {index}"
                );
            }
            assert!(!String::from_utf8_lossy(&bytes).contains(directory.to_str().unwrap()));
        }
    }
}
