//! Explicit chunk-context interface, sibling closure hoisting threshold,
//! per-chunk body-span ratchet, and cross-browser strict CSP builder (LLP 1191 D1.3, D2.3).
//!
//! A split route template and the continuation are ES modules whose default export is a
//! closed function of one context argument, loaded by `import()` and authenticated by the
//! document's import map `integrity` entries. Nothing evaluates text.
use oxc_ast::AstKind;
use oxc_span::GetSpan;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

/// The one context argument of a closed chunk.
pub const CONTEXT: &str = "$c";

/// A chunk's SHA-256 in unpadded base64url: its file name, and after `sha256-` its import
/// map `integrity`, so each map entry repeats text the document already holds.
pub fn digest(bytes: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(bytes))
}

/// The SHA-256 of an inline script in standard base64, as the policy names it.
pub fn inline_digest(bytes: &[u8]) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(Sha256::digest(bytes))
}

/// Parses a chunk as a module, as the browser will, and reads its semantics.
fn module<T>(source: &str, read: impl FnOnce(&oxc_semantic::Semantic) -> T) -> Result<T, String> {
    let allocator = oxc_allocator::Allocator::default();
    let parsed = oxc_parser::Parser::new(&allocator, source, oxc_span::SourceType::mjs()).parse();
    if let Some(error) = parsed.diagnostics.first() {
        return Err(format!("A chunk does not parse as a module: {error:?}"));
    }
    let built = oxc_semantic::SemanticBuilder::new()
        .with_build_nodes(true)
        .build(&parsed.program);
    Ok(read(&built.semantic))
}

/// The names the first function of a session module binds in its own scope, and
/// the subset it writes.
pub fn session_names(session: &str) -> Result<(BTreeSet<String>, BTreeSet<String>), String> {
    module(session, |semantic| {
        let scoping = semantic.scoping();
        let (mut bound, mut written) = (BTreeSet::new(), BTreeSet::new());
        let scope = semantic.nodes().iter().find_map(|node| match node.kind() {
            AstKind::Function(f) => f.scope_id.get(),
            _ => None,
        });
        for (name, &symbol) in
            scoping.get_bindings(scope.ok_or("A session module needs a function")?)
        {
            let refs = scoping.get_resolved_reference_ids(symbol);
            if refs.iter().any(|&r| scoping.get_reference(r).is_write()) {
                written.insert(name.as_str().to_owned());
            }
            bound.insert(name.as_str().to_owned());
        }
        Ok((bound, written))
    })?
}

/// The free names of `chunk` that the session binds, each with whether the chunk writes it
/// and where each reference starts, marked when it is an object shorthand.
type Free = BTreeMap<String, (bool, Vec<(usize, bool)>)>;

/// Reads a chunk's free session names once.
fn analyse(chunk: &str, bound: &BTreeSet<String>) -> Result<Free, String> {
    module(chunk, |semantic| {
        let scoping = semantic.scoping();
        if scoping.symbol_names().any(|name| name == CONTEXT) {
            return Err(format!("A chunk declares the context name {CONTEXT}"));
        }
        let mut free = Free::new();
        for (name, refs) in scoping.root_unresolved_references() {
            let name = name.as_str();
            if !bound.contains(name) {
                continue;
            }
            let (mut written, mut points) = (false, vec![]);
            for &id in refs {
                let reference = scoping.get_reference(id);
                written |= reference.is_write();
                let node = reference.node_id();
                let start = semantic.nodes().kind(node).span().start as usize;
                points.push(match semantic.nodes().parent_kind(node) {
                    AstKind::ObjectProperty(p) if p.shorthand => (start, true),
                    AstKind::AssignmentTargetPropertyIdentifier(_) => {
                        return Err(format!("A chunk destructures into the session name {name}"))
                    }
                    _ => (start, false),
                });
            }
            free.insert(name.to_owned(), (written, points));
        }
        Ok(free)
    })?
}

/// Rewrites each free name of `chunk` that is live (written by the session or by any chunk)
/// or written here to `$c.<name>`. Returns the text, the stable names the chunk reads, and
/// the names it rewrote.
fn close(
    chunk: &str,
    free: Free,
    live: &BTreeSet<String>,
) -> (String, BTreeSet<String>, BTreeSet<String>) {
    let (mut stable, mut rewritten, mut points) = (BTreeSet::new(), BTreeSet::new(), vec![]);
    for (name, (written, refs)) in free {
        if !live.contains(&name) && !written {
            stable.insert(name);
            continue;
        }
        for (start, shorthand) in refs {
            points.push((
                start,
                if shorthand {
                    format!("{name}:{CONTEXT}.")
                } else {
                    format!("{CONTEXT}.")
                },
            ));
        }
        rewritten.insert(name);
    }
    points.sort();
    let (mut text, mut at) = (String::with_capacity(chunk.len() + points.len() * 3), 0);
    for (start, prefix) in points {
        text.push_str(&chunk[at..start]);
        text.push_str(&prefix);
        at = start;
    }
    text.push_str(&chunk[at..]);
    (text, stable, rewritten)
}

/// Closes each route template over the names the session module binds: every template
/// becomes `export default $c=>...`, binding its stable names once. Returns the modules and
/// the context the session hands them: each stable name, and a getter and setter for each
/// live one. Each template is analysed once; it is emitted after every template's writes
/// are known.
pub fn close_templates(
    templates: &BTreeMap<String, String>,
    session: &str,
) -> Result<(BTreeMap<String, String>, String), String> {
    close_with(templates, session, analyse)
}

fn close_with(
    templates: &BTreeMap<String, String>,
    session: &str,
    mut analyse: impl FnMut(&str, &BTreeSet<String>) -> Result<Free, String>,
) -> Result<(BTreeMap<String, String>, String), String> {
    let (bound, mut live) = session_names(session)?;
    let mut analysed = Vec::with_capacity(templates.len());
    for (name, template) in templates {
        let (hoisted, source) = match template.strip_prefix("/*hoist-body*/") {
            Some(inner) => (true, format!("()=>{{{inner}}}")),
            None => (false, template.clone()),
        };
        let free = analyse(&source, &bound)?;
        live.extend(free.iter().filter(|(_, (w, _))| *w).map(|(n, _)| n.clone()));
        analysed.push((name, hoisted, source, free));
    }
    let (mut fields, mut modules) = (BTreeSet::new(), BTreeMap::new());
    for (name, hoisted, source, free) in analysed {
        let (text, stable, rewritten) = close(&source, free, &live);
        let names: Vec<_> = stable.iter().map(String::as_str).collect();
        let module_src = if hoisted {
            let body = text
                .strip_prefix("()=>{")
                .and_then(|s| s.strip_suffix('}'))
                .ok_or("hoisted template body wrapper")?;
            match names.is_empty() {
                true => format!("export default {CONTEXT}=>{{{body}}}"),
                false => format!(
                    "export default {CONTEXT}=>{{const{{{}}}={CONTEXT};{body}}}",
                    names.join(",")
                ),
            }
        } else {
            match names.is_empty() {
                true => format!("export default {CONTEXT}=>{text}"),
                false => format!(
                    "export default {CONTEXT}=>{{const{{{}}}={CONTEXT};return {text}}}",
                    names.join(",")
                ),
            }
        };
        modules.insert(name.clone(), module_src);
        fields.extend(stable);
        fields.extend(
            rewritten
                .iter()
                .map(|n| format!("get {n}(){{return {n}}},set {n}($v){{{n}=$v}}")),
        );
    }
    Ok((
        modules,
        format!("{{{}}}", fields.into_iter().collect::<Vec<_>>().join(",")),
    ))
}

/// Filename of the per-build JSON CSP manifest consumed by `host/web/serve.mjs` and static hosts.
pub const CSP_MANIFEST_FILE: &str = "csp.json";

/// Filename of the portable static-host header manifest (`_headers`).
pub const HEADERS_FILE: &str = "_headers";

/// Scans a finished HTML document for executable inline scripts (in order) and whether any
/// external `<script src=...>` tag is present.
fn scan_scripts(html: &str) -> Result<(Vec<&str>, bool), String> {
    const RAW: [&str; 8] = [
        "script", "style", "textarea", "title", "noscript", "iframe", "xmp", "noembed",
    ];
    let lower = html.to_ascii_lowercase();
    let (mut scripts, mut has_external, mut at) = (Vec::new(), false, 0);
    while let Some(open) = lower[at..].find('<').map(|i| at + i + 1) {
        let rest = &lower[open..];
        if rest.starts_with("!--") {
            at = open + rest.find("-->").ok_or("A comment is not closed")? + 3;
            continue;
        }
        at = open;
        if !rest.starts_with(|c: char| c.is_ascii_alphabetic() || c == '/' || c == '!') {
            continue;
        }
        let mut quote = None;
        let tag = &rest[..rest
            .find(|c: char| match quote {
                Some(q) => {
                    quote = quote.filter(|_| c != q);
                    false
                }
                None if c == '"' || c == '\'' => {
                    quote = Some(c);
                    false
                }
                None => c == '>',
            })
            .ok_or("A tag is not closed")?];
        let (name, attributes) = tag.split_at(tag.find(char::is_whitespace).unwrap_or(tag.len()));
        at = open + tag.len() + 1;
        if !RAW.contains(&name) {
            continue;
        }
        let close = at
            + lower[at..]
                .find(&format!("</{name}"))
                .ok_or("An element is not closed")?;
        let mut read = attributes
            .split_whitespace()
            .map(|a| a.split_once('=').unwrap_or((a, "")));
        let src = read.clone().any(|(key, _)| key == "src");
        let kind = read
            .find(|(key, _)| *key == "type")
            .map(|(_, v)| v.trim_matches(['"', '\'']));
        if name == "script"
            && matches!(
                kind,
                None | Some("module" | "importmap" | "text/javascript")
            )
        {
            if src {
                has_external = true;
            } else {
                scripts.push(&html[at..close]);
            }
        }
        at = close;
    }
    Ok((scripts, has_external))
}

/// The bodies of a finished document's inline scripts the browser runs or reads as its import
/// map, in order. Comments and the text of raw-text elements are passed whole and attribute
/// values are read quoted, so no markup inside them is taken for a tag.
fn inline_scripts(html: &str) -> Result<Vec<&str>, String> {
    scan_scripts(html).map(|(scripts, _)| scripts)
}

/// Each scripted document's policy, read from the finished document: every inline script it
/// runs and its import map are named by digest, and nothing else may run inline.
/// Passes each document's actual `ChunkCapabilities` (LLP 1210.004 D3).
pub(crate) fn policies(
    documents: &[String],
    files: &BTreeMap<String, Vec<u8>>,
    caps: &BTreeMap<String, ChunkCapabilities>,
) -> Result<serde_json::Value, String> {
    let mut policies = serde_json::Map::new();
    for file in documents {
        let html = std::str::from_utf8(&files[file]).map_err(|e| e.to_string())?;
        let digests: Vec<_> = inline_scripts(html)?
            .into_iter()
            .map(|script| inline_digest(script.as_bytes()))
            .collect();
        let digests: Vec<_> = digests.iter().map(String::as_str).collect();
        let doc_caps = caps.get(file).copied().unwrap_or_default();
        let policy = build_document_csp(&digests, doc_caps)
            .map_err(|e| format!("The policy of {file}: {e:?}"))?;
        policies.insert(file.clone(), policy.into());
    }
    Ok(policies.into())
}

/// Filters a Content-Security-Policy string down to directives enforced in
/// `<meta http-equiv="Content-Security-Policy">` (omitting HTTP-only directives such as
/// `frame-ancestors`, `report-uri`, and `sandbox`).
pub fn meta_csp_directives(policy: &str) -> String {
    policy
        .split(';')
        .map(str::trim)
        .filter(|directive| {
            let name = directive
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            !name.is_empty()
                && !matches!(name.as_str(), "frame-ancestors" | "report-uri" | "sandbox")
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// Injects `<meta http-equiv="Content-Security-Policy">` immediately after `<meta charset="utf-8">`
/// so the policy activates before any inline script in `<head>` or `<body>`.
pub fn inject_meta_csp(html: &str, policy: &str) -> Result<String, String> {
    let meta_policy = meta_csp_directives(policy);
    if meta_policy.is_empty() {
        return Ok(html.to_owned());
    }
    let anchor = "<meta charset=\"utf-8\">";
    let Some(pos) = html.find(anchor) else {
        return Err("Document head is missing <meta charset=\"utf-8\"> for CSP injection".into());
    };
    let insert_at = pos + anchor.len();
    let tag = format!(
        r#"<meta http-equiv="Content-Security-Policy" content="{}">"#,
        crate::sanitize::escape_html_attr(&meta_policy)
    );
    let mut out = String::with_capacity(html.len() + tag.len());
    out.push_str(&html[..insert_at]);
    out.push_str(&tag);
    out.push_str(&html[insert_at..]);
    Ok(out)
}

/// Computes per-document CSP policies from each finished HTML document and its real
/// `ChunkCapabilities`, injects matching `<meta http-equiv="Content-Security-Policy">` tags,
/// and emits the per-build `csp.json` manifest and portable `_headers` file (LLP 1210.004 D3).
pub(crate) fn emit_build_csp(
    documents: &BTreeSet<String>,
    files: &mut BTreeMap<String, Vec<u8>>,
    caps: &BTreeMap<String, ChunkCapabilities>,
) -> Result<BTreeMap<String, String>, String> {
    let mut manifest_policies = BTreeMap::new();
    let mut targets: BTreeSet<String> = documents.clone();
    if files.contains_key("404.html") {
        targets.insert("404.html".into());
    }
    let compute = |file: &str, raw: &[u8]| -> Result<(Vec<u8>, String), String> {
        let html = std::str::from_utf8(raw).map_err(|e| e.to_string())?;
        let (scripts, has_external) = scan_scripts(html)?;
        let digests: Vec<_> = scripts
            .into_iter()
            .map(|script| inline_digest(script.as_bytes()))
            .collect();
        let digest_refs: Vec<_> = digests.iter().map(String::as_str).collect();
        let doc_caps = caps.get(file).copied().unwrap_or_default();
        let policy = build_static_document_csp(&digest_refs, has_external, doc_caps)
            .map_err(|e| format!("The policy of {file}: {e:?}"))?;
        let updated = inject_meta_csp(html, &policy)?;
        Ok((updated.into_bytes(), policy))
    };
    let present: Vec<String> = targets
        .into_iter()
        .filter(|file| files.contains_key(file))
        .collect();
    if present.len() >= 16 {
        let workers = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1)
            .min(present.len());
        if workers > 1 {
            let next = std::sync::atomic::AtomicUsize::new(0);
            let files_ref = &*files;
            let present_slice = present.as_slice();
            let mut batches: Vec<Result<Vec<(String, Vec<u8>, String)>, String>> =
                Vec::with_capacity(workers);
            std::thread::scope(|scope| {
                let mut handles = Vec::with_capacity(workers);
                for _ in 0..workers {
                    handles.push(scope.spawn(|| {
                        let mut local = Vec::new();
                        loop {
                            let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            let Some(file) = present_slice.get(i) else {
                                break;
                            };
                            let (bytes, policy) = compute(file, &files_ref[file])?;
                            local.push((file.clone(), bytes, policy));
                        }
                        Ok::<_, String>(local)
                    }));
                }
                for handle in handles {
                    batches.push(handle.join().expect("csp worker panicked"));
                }
            });
            for batch in batches {
                for (file, bytes, policy) in batch? {
                    files.insert(file.clone(), bytes);
                    manifest_policies.insert(file, policy);
                }
            }
        } else {
            for file in present {
                let (bytes, policy) = compute(&file, &files[&file])?;
                files.insert(file.clone(), bytes);
                manifest_policies.insert(file, policy);
            }
        }
    } else {
        for file in present {
            let (bytes, policy) = compute(&file, &files[&file])?;
            files.insert(file.clone(), bytes);
            manifest_policies.insert(file, policy);
        }
    }
    let manifest = serde_json::json!({
        "version": 1,
        "policies": manifest_policies,
    });
    files.insert(
        CSP_MANIFEST_FILE.into(),
        serde_json::to_vec(&manifest).map_err(|e| e.to_string())?,
    );
    let mut headers = String::from(
        "# Generated by Exact static web build (LLP 1210.004 D3).\n\
         # HTTP-only CSP directives (frame-ancestors, report-uri) require HTTP headers.\n",
    );
    for (file, policy) in &manifest_policies {
        let mut paths = Vec::new();
        if file == "index.html" {
            paths.push("/".to_owned());
            paths.push("/index.html".to_owned());
        } else if let Some(dir) = file.strip_suffix("/index.html") {
            paths.push(format!("/{dir}"));
            paths.push(format!("/{dir}/"));
            paths.push(format!("/{file}"));
        } else {
            paths.push(format!("/{file}"));
        }
        for path in paths {
            headers.push_str(&format!("{path}\n  Content-Security-Policy: {policy}\n"));
        }
    }
    files.insert(HEADERS_FILE.into(), headers.into_bytes());
    Ok(manifest_policies)
}

/// Raw emitted UTF-8 JS byte threshold above which route arms, `for` bodies,
/// and component mount factories must emit as sibling top-level functions.
pub const HOIST_THRESHOLD_BYTES: usize = 4_096;

/// Maximum ratio of `sum(nested_function_body_spans) / chunk_utf8_bytes`
/// expressed in integer hundredths (`225 / 100 = 2.25`).
pub const MAX_BODY_SPAN_RATIO_PERCENT: usize = 225;

/// Small literal specialization ceiling per deduplicated `(component_id, prop_tuple)`.
pub const MAX_SPECIALIZED_BODY_BYTES: usize = 512;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChunkCapabilities {
    pub links_wasm: bool,
    pub links_verified_workers: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FunctionSpan {
    pub nested: bool,
    pub bytes: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChunkRatchetError {
    UnHoistedNestedClosure {
        bytes: usize,
        limit: usize,
    },
    BodySpanRatioExceeded {
        nested_bytes: usize,
        chunk_bytes: usize,
        limit_percent: usize,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CspError {
    InvalidDigest,
}

/// Checks both structural hoisting invariants on an emitted JS chunk using
/// exact integer arithmetic:
/// 1. Zero nested closures >= 4,096 raw UTF-8 JS bytes.
/// 2. `sum(nested_body_spans) * 100 <= chunk_utf8_bytes * 225`.
pub fn check_chunk_ratchets(
    chunk_utf8_bytes: usize,
    spans: &[FunctionSpan],
) -> Result<usize, ChunkRatchetError> {
    let mut nested_total = 0u128;
    for span in spans {
        if span.nested {
            if span.bytes >= HOIST_THRESHOLD_BYTES {
                return Err(ChunkRatchetError::UnHoistedNestedClosure {
                    bytes: span.bytes,
                    limit: HOIST_THRESHOLD_BYTES,
                });
            }
            nested_total = nested_total.checked_add(span.bytes as u128).ok_or(
                ChunkRatchetError::BodySpanRatioExceeded {
                    nested_bytes: usize::MAX,
                    chunk_bytes: chunk_utf8_bytes,
                    limit_percent: MAX_BODY_SPAN_RATIO_PERCENT,
                },
            )?;
        }
    }
    let denom = (chunk_utf8_bytes.max(1)) as u128;
    let lhs = nested_total.checked_mul(100);
    let rhs = denom.checked_mul(MAX_BODY_SPAN_RATIO_PERCENT as u128);
    let (Some(lhs), Some(rhs)) = (lhs, rhs) else {
        return Err(ChunkRatchetError::BodySpanRatioExceeded {
            nested_bytes: usize::try_from(nested_total).unwrap_or(usize::MAX),
            chunk_bytes: chunk_utf8_bytes,
            limit_percent: MAX_BODY_SPAN_RATIO_PERCENT,
        });
    };
    if lhs > rhs {
        return Err(ChunkRatchetError::BodySpanRatioExceeded {
            nested_bytes: usize::try_from(nested_total).unwrap_or(usize::MAX),
            chunk_bytes: chunk_utf8_bytes,
            limit_percent: MAX_BODY_SPAN_RATIO_PERCENT,
        });
    }
    Ok(usize::try_from(lhs / denom).unwrap_or(usize::MAX))
}

/// Parses an emitted JS module or script with `oxc_parser` and measures every function and
/// arrow-function body span for `check_chunk_ratchets` (`1191/sibling-closure-hoisting`).
///
/// Depth-0 functions and sibling `FunctionDeclaration`s directly inside a single outer module
/// export or script IIFE wrapper are classified as `nested: false`; all other inner functions
/// and closures are classified as `nested: true`.
pub fn measure_chunk_spans(source: &str) -> Result<Vec<FunctionSpan>, String> {
    module(source, |semantic| {
        let mut spans = Vec::new();
        for node in semantic.nodes().iter() {
            let (body_bytes, is_decl) = match node.kind() {
                AstKind::Function(f) => {
                    let Some(body) = &f.body else { continue };
                    (
                        body.span.end.saturating_sub(body.span.start) as usize,
                        f.is_declaration(),
                    )
                }
                AstKind::ArrowFunctionExpression(a) => {
                    let span = a.body.span();
                    (span.end.saturating_sub(span.start) as usize, false)
                }
                _ => continue,
            };
            let enclosing_fns = semantic
                .nodes()
                .ancestor_kinds(node.id())
                .filter(|k| {
                    matches!(
                        k,
                        AstKind::Function(_) | AstKind::ArrowFunctionExpression(_)
                    )
                })
                .count();
            let nested = match enclosing_fns {
                0 => false,
                1 if is_decl => false,
                _ => true,
            };
            spans.push(FunctionSpan {
                nested,
                bytes: body_bytes,
            });
        }
        spans
    })
}

fn is_strict_sha256_base64(s: &str) -> bool {
    let bytes = s.as_bytes();
    // Standard RFC 4648 base64 of a 32-byte SHA-256 digest is always 44 ASCII chars
    // ending with one `=`, and the 43rd sextet carries 4 data bits + 2 zero padding bits.
    if bytes.len() != 44 || bytes[43] != b'=' {
        return false;
    }
    let sextet = |b: u8| -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };
    for &b in &bytes[..42] {
        if sextet(b).is_none() {
            return false;
        }
    }
    sextet(bytes[42]).is_some_and(|v| (v & 0b11) == 0)
}

/// Builds the exact per-document Content-Security-Policy header (LLP 1191 D2.3,
/// LLP 1177.023 §5.6), validating that each inline digest is a strict canonical
/// 32-byte SHA-256 standard base64 digest so directive injection is impossible:
/// - `script-src 'self' 'sha256-<boot>' 'sha256-<import map>'` (zero `'unsafe-inline'`,
///   zero `'unsafe-eval'`, zero `blob:` in `script-src`; `'wasm-unsafe-eval'` added ONLY
///   when Wasm is linked). A blocked import map is silently ignored, and its chunks then
///   load unauthenticated, so its digest is as necessary as the boot's.
/// - `worker-src blob:` emitted ONLY when pre-verified self-contained workers are linked.
pub fn build_document_csp(
    inline_sha256_b64: &[&str],
    caps: ChunkCapabilities,
) -> Result<String, CspError> {
    if inline_sha256_b64.is_empty()
        || !inline_sha256_b64
            .iter()
            .all(|digest| is_strict_sha256_base64(digest))
    {
        return Err(CspError::InvalidDigest);
    }
    let mut script_src = "script-src 'self'".to_owned();
    for digest in inline_sha256_b64 {
        script_src.push_str(&format!(" 'sha256-{digest}'"));
    }
    if caps.links_wasm {
        script_src.push_str(" 'wasm-unsafe-eval'");
    }
    if caps.links_verified_workers {
        Ok(format!("{script_src}; worker-src blob:"))
    } else {
        Ok(format!("{script_src}; worker-src 'none'"))
    }
}

/// Builds a strict CSP for any static HTML document, including script-free pages (`script-src 'none'`).
pub fn build_static_document_csp(
    inline_sha256_b64: &[&str],
    has_external_script: bool,
    caps: ChunkCapabilities,
) -> Result<String, CspError> {
    if !inline_sha256_b64.is_empty() {
        return build_document_csp(inline_sha256_b64, caps);
    }
    let mut script_src = if has_external_script {
        "script-src 'self'".to_owned()
    } else {
        "script-src 'none'".to_owned()
    };
    if caps.links_wasm {
        script_src.push_str(" 'wasm-unsafe-eval'");
    }
    if caps.links_verified_workers {
        Ok(format!("{script_src}; worker-src blob:"))
    } else {
        Ok(format!("{script_src}; worker-src 'none'"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeded_nested_closure_above_4096_and_body_span_above_225_are_refused() {
        let pct = check_chunk_ratchets(
            10_000,
            &[
                FunctionSpan {
                    nested: false,
                    bytes: 8_000,
                },
                FunctionSpan {
                    nested: true,
                    bytes: 1_500,
                },
            ],
        )
        .unwrap();
        assert!(pct <= MAX_BODY_SPAN_RATIO_PERCENT);

        assert!(matches!(
            check_chunk_ratchets(
                10_000,
                &[FunctionSpan {
                    nested: true,
                    bytes: 4_096
                }]
            ),
            Err(ChunkRatchetError::UnHoistedNestedClosure { bytes: 4_096, .. })
        ));

        assert!(matches!(
            check_chunk_ratchets(
                1_000,
                &[
                    FunctionSpan {
                        nested: true,
                        bytes: 1_200
                    },
                    FunctionSpan {
                        nested: true,
                        bytes: 1_200
                    },
                ]
            ),
            Err(ChunkRatchetError::BodySpanRatioExceeded { .. })
        ));
    }

    /// Closes three templates, one writing a name another reads, counting analyses.
    fn counted(
        close: impl Fn(
            &BTreeMap<String, String>,
            &str,
            &mut dyn FnMut(&str, &BTreeSet<String>) -> Result<Free, String>,
        ) -> Result<(BTreeMap<String, String>, String), String>,
    ) -> (usize, BTreeMap<String, String>, String) {
        let templates: BTreeMap<_, _> = [
            ("a", "()=>[n,k]"),
            ("b", "()=>{n=k+1;return []}"),
            ("c", "()=>({n,k})"),
        ]
        .map(|(name, text)| (name.to_owned(), text.to_owned()))
        .into();
        let mut count = 0;
        let mut analysed = |chunk: &str, bound: &BTreeSet<String>| {
            count += 1;
            analyse(chunk, bound)
        };
        let (modules, context) =
            close(&templates, "function s(){let n=0,k=2}", &mut analysed).unwrap();
        (count, modules, context)
    }

    #[test]
    fn each_template_is_analysed_once_and_closed_over_every_template_s_writes() {
        let (count, modules, context) = counted(|t, s, a| close_with(t, s, a));
        assert_eq!(count, 3, "one analysis per template");
        assert_eq!(
            modules["a"],
            "export default $c=>{const{k}=$c;return ()=>[$c.n,k]}"
        );
        assert_eq!(
            modules["b"],
            "export default $c=>{const{k}=$c;return ()=>{$c.n=k+1;return []}}"
        );
        assert_eq!(
            modules["c"],
            "export default $c=>{const{k}=$c;return ()=>({n:$c.n,k})}"
        );
        assert_eq!(context, "{get n(){return n},set n($v){n=$v},k}");
    }

    #[test]
    fn the_analysis_count_refuses_a_closing_that_analyses_each_template_twice() {
        let (count, ..) = counted(|t, s, a| {
            for template in t.values() {
                a(template, &BTreeSet::new())?;
            }
            close_with(t, s, a)
        });
        assert_ne!(count, 3, "the seed analyses each template twice");
    }

    #[test]
    fn a_policy_names_every_inline_script_of_the_finished_document_and_nothing_else() {
        let html = concat!(
            "<!doctype html><html><head><style>a::after{content:'<script>no</script>'}</style>",
            "<script>scheme()</script><title><script>no</script></title></head><body>",
            "<!-- <script>no</script> --><p title=\"<script>no</script>\">a < b</p>",
            "<script type=\"application/json\">{\"no\":1}</script><script src=\"/x.js\"></script>",
            "<script>boot()</script><script type=\"importmap\">{}</script>",
            "<SCRIPT type='module'>tabs()</SCRIPT></body></html>",
        );
        let found = inline_scripts(html).unwrap();
        assert_eq!(found, ["scheme()", "boot()", "{}", "tabs()"]);
        // A script added after the boot is named too: a policy taken before it was would
        // block it.
        let files = BTreeMap::from([("a.html".to_string(), html.as_bytes().to_vec())]);
        let caps = BTreeMap::new();
        let policy = policies(&["a.html".into()], &files, &caps).unwrap();
        for script in found {
            let digest = inline_digest(script.as_bytes());
            assert!(
                policy["a.html"].as_str().unwrap().contains(&digest),
                "{script}"
            );
        }
        assert!(!policy["a.html"]
            .as_str()
            .unwrap()
            .contains("wasm-unsafe-eval"));
        assert!(policy["a.html"]
            .as_str()
            .unwrap()
            .ends_with("worker-src 'none'"));
        let wasm_caps = BTreeMap::from([(
            "a.html".to_string(),
            ChunkCapabilities {
                links_wasm: true,
                links_verified_workers: true,
            },
        )]);
        let wasm_policy = policies(&["a.html".into()], &files, &wasm_caps).unwrap();
        assert!(wasm_policy["a.html"]
            .as_str()
            .unwrap()
            .contains("'wasm-unsafe-eval'; worker-src blob:"));
        for unclosed in ["<script>x", "<!-- x", "<p title=\"x>"] {
            assert!(inline_scripts(unclosed).is_err(), "{unclosed}");
        }
    }

    #[test]
    fn emit_build_csp_writes_meta_manifest_and_headers_with_real_capabilities() {
        let plain_html = "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>Plain</title></head><body><p>Hi</p></body></html>";
        let wasm_html = "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>Draw</title></head><body><script>draw()</script></body></html>";
        let mut files = BTreeMap::from([
            ("index.html".to_string(), plain_html.as_bytes().to_vec()),
            ("draw/index.html".to_string(), wasm_html.as_bytes().to_vec()),
        ]);
        let docs = BTreeSet::from(["index.html".to_string(), "draw/index.html".to_string()]);
        let caps = BTreeMap::from([(
            "draw/index.html".to_string(),
            ChunkCapabilities {
                links_wasm: true,
                links_verified_workers: true,
            },
        )]);
        let emitted = emit_build_csp(&docs, &mut files, &caps).unwrap();
        assert_eq!(
            emitted["index.html"],
            "script-src 'none'; worker-src 'none'"
        );
        let draw_digest = inline_digest(b"draw()");
        assert_eq!(
            emitted["draw/index.html"],
            format!(
                "script-src 'self' 'sha256-{draw_digest}' 'wasm-unsafe-eval'; worker-src blob:"
            )
        );
        let index_out = std::str::from_utf8(&files["index.html"]).unwrap();
        assert!(index_out.contains(
            r#"<meta http-equiv="Content-Security-Policy" content="script-src 'none'; worker-src 'none'">"#
        ));
        let draw_out = std::str::from_utf8(&files["draw/index.html"]).unwrap();
        assert!(draw_out.contains("http-equiv=\"Content-Security-Policy\""));
        assert!(draw_out.contains("wasm-unsafe-eval"));
        assert!(draw_out.contains("worker-src blob:"));
        // Meta injection must not alter inline script digests.
        assert_eq!(inline_scripts(draw_out).unwrap(), vec!["draw()"]);
        let manifest: serde_json::Value =
            serde_json::from_slice(&files[CSP_MANIFEST_FILE]).unwrap();
        assert_eq!(manifest["version"], 1);
        assert_eq!(manifest["policies"]["index.html"], emitted["index.html"]);
        assert_eq!(
            manifest["policies"]["draw/index.html"],
            emitted["draw/index.html"]
        );
        let headers = std::str::from_utf8(&files[HEADERS_FILE]).unwrap();
        assert!(
            headers.contains("/\n  Content-Security-Policy: script-src 'none'; worker-src 'none'")
        );
        assert!(headers.contains("/draw\n  Content-Security-Policy: "));
        // HTTP-only directives are stripped from <meta> while preserved in HTTP headers.
        assert_eq!(
            meta_csp_directives(
                "script-src 'self'; frame-ancestors 'none'; report-uri /csp; worker-src 'none'"
            ),
            "script-src 'self'; worker-src 'none'"
        );
    }

    #[test]
    fn seeded_csp_forbids_unsafe_eval_blob_and_header_injection() {
        // Canonical base64 of SHA-256("") = 47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=
        let digest = "47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=";
        let plain = build_document_csp(&[digest], ChunkCapabilities::default()).unwrap();
        assert_eq!(
            plain,
            format!("script-src 'self' 'sha256-{digest}'; worker-src 'none'")
        );
        assert!(!plain.contains("unsafe-eval"));
        assert!(!plain.contains("unsafe-inline"));
        assert!(!plain.contains("blob:"));

        // CSP directive injection, short/non-canonical base64, and URL-safe chars must be refused.
        for bad in [
            "abc' 'unsafe-inline",
            "",
            "=",
            "abc123==",
            // Non-zero padding bits in 43rd char ('V' has bit 0 set vs 'U').
            "47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFV=",
            // URL-safe `-` / `_` instead of standard base64 `+` / `/`.
            "47DEQpj8HBSa-_TImW-5JCeuQeRkm5NMpJWZG3hSuFU=",
        ] {
            assert_eq!(
                build_document_csp(&[digest, bad], ChunkCapabilities::default()),
                Err(CspError::InvalidDigest),
                "must refuse invalid SHA-256 base64 digest: {bad}"
            );
        }

        let data_app = build_document_csp(
            &[digest],
            ChunkCapabilities {
                links_wasm: true,
                links_verified_workers: true,
            },
        )
        .unwrap();
        assert_eq!(
            data_app,
            format!("script-src 'self' 'sha256-{digest}' 'wasm-unsafe-eval'; worker-src blob:")
        );
        let script_directive = data_app.split(';').next().unwrap();
        assert!(!script_directive.contains("blob:"));
    }

    #[test]
    fn serve_mjs_delivers_exact_csp_header_for_build_tree_and_static() {
        let dir = tempfile::tempdir().unwrap();
        let mut files = BTreeMap::new();
        files.insert(
            "index.html".into(),
            b"<!doctype html><html><head><meta charset=\"utf-8\"></head><body><script>console.log(1)</script></body></html>".to_vec(),
        );
        files.insert(
            "draw/index.html".into(),
            b"<!doctype html><html><head><meta charset=\"utf-8\"></head><body><script>console.log(2)</script></body></html>".to_vec(),
        );
        files.insert("assets/app.js".into(), b"export const x = 1;".to_vec());
        let docs: BTreeSet<String> = ["index.html".into(), "draw/index.html".into()]
            .into_iter()
            .collect();
        let mut caps = BTreeMap::new();
        caps.insert("index.html".into(), ChunkCapabilities::default());
        caps.insert(
            "draw/index.html".into(),
            ChunkCapabilities {
                links_wasm: true,
                links_verified_workers: true,
            },
        );
        let policies = emit_build_csp(&docs, &mut files, &caps).unwrap();
        for (rel, bytes) in &files {
            let path = dir.path().join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap();
        let serve = root.join("host/web/serve.mjs");
        let probe = format!(
            r#"
import http from 'node:http';
import {{ serveBuildTree, serveStatic }} from {serve:?};
const dist = {dist:?};
const expectedIndex = {idx:?};
const expectedDraw = {draw:?};
async function check(name, handler, cases) {{
  const server = http.createServer(async (req, res) => {{
    await handler(dist, req, res);
    if (!res.writableEnded) {{ res.writeHead(404); res.end(); }}
  }});
  await new Promise(r => server.listen(0, '127.0.0.1', r));
  const port = server.address().port;
  try {{
    for (const [path, wantCsp] of cases) {{
      const resp = await fetch(`http://127.0.0.1:${{port}}${{path}}`);
      if (resp.status !== 200) throw Error(`${{name}} ${{path}} status ${{resp.status}}`);
      const got = resp.headers.get('content-security-policy');
      if (got !== wantCsp) throw Error(`${{name}} ${{path}} CSP mismatch: got ${{JSON.stringify(got)}} want ${{JSON.stringify(wantCsp)}}`);
    }}
  }} finally {{
    server.closeAllConnections?.();
    server.close();
  }}
}}
await check('serveBuildTree', serveBuildTree, [
  ['/', expectedIndex],
  ['/draw', expectedDraw],
  ['/assets/app.js', null],
]);
await check('serveStatic', serveStatic, [
  ['/', expectedIndex],
  ['/index.html', expectedIndex],
  ['/assets/app.js', null],
]);
process.exit(0);
"#,
            serve = serve.to_string_lossy(),
            dist = dir.path().to_string_lossy(),
            idx = policies["index.html"],
            draw = policies["draw/index.html"],
        );
        let out = std::process::Command::new("bun")
            .args(["-e", &probe])
            .output()
            .expect("run bun serve.mjs CSP test");
        assert!(
            out.status.success(),
            "serve.mjs CSP test failed:\n{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}
