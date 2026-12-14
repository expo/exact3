//! Bundled, script-free local documents (LLP 1253.002). The resource key is the same
//! one-based declaration number returned by Core for a live frame.
use exact_apple_tool::selection::literal_string;
use exact_pkg_webview::artifact_jail::{ARTIFACT_SANDBOX_CSP, IOS_WK_BLOCK_ALL_RULE_LIST_JSON};
use exact_plan::{BindingKind, Plan};
use exact_schema::{NodeType, PropId};
use std::{fs, path::Path};

pub(crate) fn selected(plan: &Plan) -> bool {
    plan.nodes
        .iter()
        .any(|n| n.node_type == NodeType::WebView as u8)
}

pub(crate) fn documents(
    plan: &Plan,
    app: &Path,
    origin: bool,
) -> Result<Vec<(usize, String)>, String> {
    let mut docs = Vec::new();
    if !selected(plan) {
        return Ok(docs);
    }
    let root = app
        .canonicalize()
        .map_err(|e| format!("macOS iframe app directory: {e}"))?;
    let refuse = |reason: &str| {
        format!(
        "macOS iframe {reason}. Use a bundled HTML file or a data:text/html source with sandbox=\"\" in a native Core app."
    )
    };
    if origin {
        return Err(refuse("requires native Core"));
    }
    if root.join("delivery.json").is_file() {
        return Err("macOS iframe documents must ship with their plan. Remove delivery.json and distribute a new app bundle when the document changes.".into());
    }
    for (index, node) in plan.nodes.iter().enumerate() {
        if node.node_type != NodeType::WebView as u8 {
            continue;
        }
        if node.handlers.iter().next().is_some() {
            return Err(refuse("cannot host guest event handlers"));
        }
        let mut src = None;
        let mut sandbox = None;
        for binding in node.bindings.iter().map(|id| plan.binding(id)) {
            if binding.kind != BindingKind::Prop {
                continue;
            }
            match PropId::from_wire(binding.id) {
                Some(PropId::Src) => src = Some(literal_string(plan, binding.expr)),
                Some(PropId::Sandbox) => sandbox = literal_string(plan, binding.expr),
                Some(prop)
                    if [
                        "partition",
                        "zoom",
                        "name",
                        "appleAllowsBackForwardNavigationGestures",
                        "appleAllowsMagnification",
                        "appleInactiveSchedulingPolicy",
                    ]
                    .iter()
                    .any(|key| PropId::from_name(key) == Some(prop)) =>
                {
                    return Err(refuse("cannot use browser or partition settings"));
                }
                _ => {}
            }
        }
        if sandbox != Some("") {
            return Err(refuse("requires an explicit empty sandbox"));
        }
        let Some(src) = src.ok_or_else(|| refuse("requires a source"))? else {
            // Computed sources can only supply HTML data. They never name bundle files.
            continue;
        };
        if let Some((header, _)) = src.split_once(',') {
            if matches!(
                header.to_ascii_lowercase().as_str(),
                "data:text/html"
                    | "data:text/html;charset=utf-8"
                    | "data:text/html;base64"
                    | "data:text/html;charset=utf-8;base64"
            ) {
                continue;
            }
        }
        let path = src
            .strip_prefix("app:/")
            .or_else(|| src.strip_prefix('/'))
            .unwrap_or(src);
        let path = path.strip_prefix("./").unwrap_or(path);
        if path.contains([':', '?', '#', '\\'])
            || path.split('/').any(|s| matches!(s, "" | "." | ".."))
            || !matches!(
                Path::new(path).extension().and_then(|e| e.to_str()),
                Some("html" | "htm")
            )
        {
            return Err(refuse(
                "requires a local HTML file inside the app directory",
            ));
        }
        let file = root
            .join(path)
            .canonicalize()
            .map_err(|e| refuse(&format!("cannot read {src:?} ({e})")))?;
        if !file.starts_with(&root) || !file.is_file() {
            return Err(refuse("must resolve to a file inside the app directory"));
        }
        let body = fs::read_to_string(file)
            .map_err(|e| refuse(&format!("requires UTF-8 HTML at {src:?} ({e})")))?;
        docs.push((index + 1, body));
    }
    Ok(docs)
}

pub(crate) fn bundle(docs: &[(usize, String)], resources: &Path) -> Result<(), String> {
    let root = resources.join("WebViews");
    fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    for (key, body) in docs {
        fs::write(root.join(format!("{key}.html")), body).map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub(crate) fn emit(selected: &crate::build::SelectedPlan, header: &mut String, swift: &mut String) {
    if !selected.webview {
        swift.push_str(
            r#"
@inline(__always) func macReaderView(_ kind: UInt32, _ old: NSView?) -> NSView? { nil }
@inline(__always) func closeMacReaders(_ host: SessionView) {}
@inline(__always) func configureMacReader(
  _ view: NSView, _ id: UInt32, _ node: ExactSceneNode, _ snapshot: Snapshot, _ host: SessionView,
  _ testId: String?
) -> Bool { false }
"#,
        );
        return;
    }
    let (owner, result, post) = if selected.worker_engine {
        ("exact_worker", "int32_t", "return exact_worker_webview_sizes(current, sessionID, &target, doc, width, height) >= 0")
    } else {
        (
            "exact_session",
            "bool",
            r#"if exact_session_webview_sizes(current, sessionID, &target, doc, width, height) {
        host.take()
      }
      return true"#,
        )
    };
    header.push_str(&format!(
        "uint32_t {owner}_webview_policy(void *, uint64_t, const ExactSceneTarget *);\n\
         {result} {owner}_webview_sizes(void *, uint64_t, const ExactSceneTarget *, uint32_t, float, float);\n"
    ));
    swift.push_str(&format!("let macReaderPolicy = {owner}_webview_policy\n"));
    swift.push_str(r#"
@MainActor func macReaderView(_ kind: UInt32, _ old: NSView?) -> NSView? {
  guard kind == SceneKind.webview.rawValue else { return nil }
  return old as? ExactWebViewReader ?? ExactWebViewReader(frame: .zero)
}
@MainActor func closeMacReaders(_ host: SessionView) {
  for case let reader as ExactWebViewReader in host.views.values { reader.detach() }
}
@MainActor func configureMacReader(
  _ view: NSView, _ id: UInt32, _ node: ExactSceneNode, _ snapshot: Snapshot, _ host: SessionView,
  _ testId: String?
) -> Bool {
  guard let reader = view as? ExactWebViewReader else { return false }
  guard let session = host.session, !host.retired else { reader.detach(); return true }
  let sessionID = snapshot.header.session
  var target = ExactSceneTarget(revision: snapshot.header.revision, node: id, generation: node.generation)
  let doc = macReaderPolicy(session, sessionID, &target)
  reader.setAccessibilityIdentifier(testId ?? "")
  reader.setAccessibilityLabel(snapshot.name(id))
  guard doc != 0 else { reader.detach(); return true }
  let source = stringBytes {
    exact_snapshot_side_text(snapshot.raw, SceneTable.webviewsource.rawValue, UInt64(id), $0)
  }
  reader.present(
    session: sessionID, node: id, generation: node.generation, document: doc,
    source: source, width: node.width,
    policy: { [weak host, weak reader] in
      guard let host, !host.retired, let reader, host.views[id] === reader,
        let current = host.session else { return false }
      return macReaderPolicy(current, sessionID, &target) == doc
    },
    resized: { [weak host, weak reader] width, height in
      guard let host, !host.retired, let reader, host.views[id] === reader,
        let current = host.session else { return true }
      "#);
    swift.push_str(post);
    swift.push_str(
        r#"
    },
"#,
    );
    let csp = ARTIFACT_SANDBOX_CSP.replace("script-src 'unsafe-inline'", "script-src 'none'");
    swift.push_str(&format!(
        "    csp: {csp:?}, rules: {IOS_WK_BLOCK_ALL_RULE_LIST_JSON:?})\n  return true\n}}\n"
    ));
}
